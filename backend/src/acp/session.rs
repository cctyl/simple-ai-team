//! ACP 会话管理：每个 (任务, 角色) 一个常驻会话 actor。
//!
//! 会话 actor 负责：
//! - 懒启动 agent 进程 + initialize + resume/load/new
//! - 会话级 FIFO prompt 队列（同一 ACP session 一次只有一个 turn）
//! - session/update 映射到 transcript 文件 + SSE 广播（角色思考/工具/计划只进 transcript；timeline 只记录框架事件）
//! - 角色规则（brief）只在新建会话时下发一次（systemPrompt 或首条内部消息），
//!   压缩后/换会话/换 agent 时再补发一次。

use super::client::{
    Connection, ConnectionHandle, INTERNAL_CLOSED, INTERNAL_TIMEOUT, Incoming, RpcError,
};
use super::dialect::{self, DialectConfigMemory};
use super::errors;
use crate::agent::command::{self, ResolvedCommand};
use crate::agent::{AgentErrorKind, AgentKind, AgentRunResult, ContextUsage};
use crate::config::{AgentConfig, CliKind, CommandSpec, LoadedConfig, Role};
use crate::orchestrator::session_agent_cfg;
use crate::state::{TaskState, timestamp};
use crate::timeline::Reporter;
use crate::workspace::TaskWorkspace;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    pub task_id: String,
    pub role: String,
    pub at: String,
    pub kind: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub connected: bool,
    /// idle / connecting / running / error / disconnected
    pub status: String,
    pub session_id: Option<String>,
    pub agent_info: Option<Value>,
    pub capabilities: Option<Value>,
    pub commands: Vec<Value>,
    pub config_options: Vec<Value>,
    pub modes: Vec<Value>,
    pub current_mode: Option<String>,
    pub usage: Option<Value>,
    pub queued: usize,
    pub error: Option<String>,
}

struct Shared {
    snapshot: SessionSnapshot,
    conn: Option<Connection>,
    /// 运行中提交、下一轮才应用到 live 连接的选择项（快照展示以它为准）。
    pending: Option<PendingSelection>,
}

/// 把 pending 选择盖到快照上：live 通知里带回来的仍是旧值，不能让界面跳回去。
fn overlay_pending_snapshot(shared: &mut Shared) {
    let Some(pending) = shared.pending.clone() else {
        return;
    };
    if let Some(config_id) = pending.config_id.as_deref() {
        let mut thinking_level: Option<String> = None;
        if let Some(option) = shared
            .snapshot
            .config_options
            .iter_mut()
            .find(|opt| opt.get("id").and_then(Value::as_str) == Some(config_id))
            && let Some(value) = pending.value.clone()
        {
            option["currentValue"] = value.clone();
            if is_thinking_config_option(option) {
                thinking_level = value.as_str().map(str::to_string);
            }
        }
        if let Some(level) = thinking_level {
            shared.snapshot.current_mode = Some(level);
        }
    }
    if let Some(mode_id) = pending.mode_id.as_deref() {
        shared.snapshot.current_mode = Some(mode_id.to_string());
    }
}

pub struct SessionManager {
    actors: Mutex<HashMap<String, ActorHandle>>,
    events: broadcast::Sender<SessionEvent>,
    /// 同一 (任务,角色) 的首次能力探测去重锁：避免多个并发 /meta 请求各起一个 ACP 进程。
    meta_probe_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

struct ActorHandle {
    tx: mpsc::UnboundedSender<ActorMsg>,
    shared: Arc<Mutex<Shared>>,
}

enum ActorMsg {
    Prompt {
        job: Box<PromptJob>,
        reply: oneshot::Sender<Result<AgentRunResult>>,
    },
    Rotate {
        reply: oneshot::Sender<Result<()>>,
    },
    SetConfig {
        task_dir: PathBuf,
        config_id: String,
        value: Value,
        reply: oneshot::Sender<Result<Value>>,
    },
    SetMode {
        task_dir: PathBuf,
        mode_id: String,
        reply: oneshot::Sender<Result<Value>>,
    },
}

struct PromptJob {
    task_id: String,
    role: AgentKind,
    task_dir: PathBuf,
    work_dir: PathBuf,
    logs_dir: PathBuf,
    agent_cfg: AgentConfig,
    cli: CliKind,
    model: Option<String>,
    state_session_id: Option<String>,
    prompt: String,
    source: String,
    stage: String,
    template: String,
    vars: Vec<(String, String)>,
    brief: String,
    reporter: Arc<Reporter>,
    cancel: Option<watch::Receiver<Option<String>>>,
}

#[derive(Debug, Clone, Default)]
struct Caps {
    load_session: bool,
    resume: bool,
    system_prompt: bool,
}

struct Live {
    conn: Connection,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    session_id: String,
    cli: CliKind,
    caps: Caps,
    commands: Vec<Value>,
    /// 是否已经收到过 available_commands_update（或等价响应）：区分「agent 没宣告命令」与「还没探测过」。
    commands_known: bool,
    config_options: Vec<Value>,
    /// 方言跨调用保留的配置记忆（如收窄前的思考等级原始选项），不写进 configOptions。
    dialect_memory: DialectConfigMemory,
    modes: Vec<Value>,
    current_mode: Option<String>,
    usage: Option<Value>,
    brief_delivered: bool,
    brief_is_system: bool,
    /// 当前 agent 的模型切换走 `session/set_model`（如 codebuddy 只返回 `models`
    /// 而不把模型放进 configOptions）；此时本地 configOptions 里的 model 项是合成的。
    model_via_set_model: bool,
    applied_model: Option<String>,
    /// 待并入下一条 prompt 的角色规则（非 systemPrompt 会话：会话建立后的首条消息、
    /// 或压缩后的规则补发）。合并成一条消息发送，不再有独立的静默确认轮。
    pending_brief: Option<String>,
    replaying: bool,
    agent_info: Option<Value>,
    capabilities_raw: Option<Value>,
    task_dir: PathBuf,
    role: AgentKind,
    last_brief: String,
}

impl Live {
    async fn shutdown(self) {
        self.conn.shutdown().await;
    }
}

/// 一轮 prompt 的实时累积上下文。
struct TurnCtx {
    stage: String,
    source: String,
    /// 整轮累计回复：返回给上层落聊天/信号判断，不因中途落盘清空。
    final_text: String,
    /// 当前这段尚未落盘的助手文本；遇到工具/计划/新消息时先落成独立的
    /// `agent` 条目，保证 transcript 顺序与真实发生顺序一致。
    agent_text: String,
    thought_text: String,
    current_agent_id: Option<String>,
    current_thought_id: Option<String>,
    tool_titles: HashMap<String, String>,
    usage: ContextUsage,
    compaction_seen: bool,
    update_count: usize,
}

/// 一次会话请求（由 orchestrator 的 run_pm / run_dev / run_test 调用）。
pub struct SendTurnRequest {
    pub prompt: String,
    /// user / framework / control / system
    pub source: String,
    pub stage: String,
    pub template: String,
    /// 本轮渲染时注入的主模板占位符变量（随提示词记录留档）。
    pub vars: Vec<(String, String)>,
    /// 角色规则正文（仅在新建会话时下发一次）。
    pub brief: String,
    pub reporter: Arc<Reporter>,
    pub cancel: Option<watch::Receiver<Option<String>>>,
}

impl SessionManager {
    /// 进程级共享实例：server 的 SSE 订阅与所有 Runner 共用同一批常驻会话。
    pub fn global() -> Arc<Self> {
        static GLOBAL: std::sync::OnceLock<Arc<SessionManager>> = std::sync::OnceLock::new();
        GLOBAL.get_or_init(|| SessionManager::new()).clone()
    }

    pub fn new() -> Arc<Self> {
        let (events, _) = broadcast::channel(2048);
        Arc::new(Self {
            actors: Mutex::new(HashMap::new()),
            events,
            meta_probe_locks: Mutex::new(HashMap::new()),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    fn key(task_id: &str, kind: AgentKind) -> String {
        format!("{}:{}", task_id, kind.id())
    }

    fn actor_handle(&self, task_id: &str, kind: AgentKind) -> ActorHandle {
        let key = Self::key(task_id, kind);
        let mut actors = self.actors.lock().expect("ACP actor 表锁不应中毒");
        if let Some(handle) = actors.get(&key) {
            return ActorHandle {
                tx: handle.tx.clone(),
                shared: handle.shared.clone(),
            };
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Mutex::new(Shared {
            snapshot: SessionSnapshot {
                status: "idle".to_string(),
                ..Default::default()
            },
            conn: None,
            pending: None,
        }));
        let task_id_owned = task_id.to_string();
        let shared_for_worker = shared.clone();
        let events = self.events.clone();
        tokio::spawn(async move {
            run_worker(rx, shared_for_worker, events, task_id_owned, kind).await;
        });
        actors.insert(
            key,
            ActorHandle {
                tx,
                shared: shared.clone(),
            },
        );
        ActorHandle {
            tx: actors[&Self::key(task_id, kind)].tx.clone(),
            shared,
        }
    }

    pub fn snapshot(&self, task_id: &str, kind: AgentKind) -> Option<SessionSnapshot> {
        let key = Self::key(task_id, kind);
        let actors = self.actors.lock().ok()?;
        let handle = actors.get(&key)?;
        let shared = handle.shared.lock().ok()?;
        Some(shared.snapshot.clone())
    }

    pub fn live_session_id(&self, task_id: &str, kind: AgentKind) -> Option<String> {
        self.snapshot(task_id, kind)?.session_id
    }

    /// 取消当前 turn（直接向常驻连接发 session/cancel 通知）。
    pub fn cancel(&self, task_id: &str, kind: AgentKind) -> bool {
        let key = Self::key(task_id, kind);
        let Some(shared) = self
            .actors
            .lock()
            .ok()
            .and_then(|actors| actors.get(&key).map(|h| h.shared.clone()))
        else {
            return false;
        };
        let (conn, session_id) = match shared.lock() {
            Ok(guard) => (guard.conn.clone(), guard.snapshot.session_id.clone()),
            Err(_) => return false,
        };
        let (Some(conn), Some(session_id)) = (conn, session_id) else {
            return false;
        };
        conn.notify("session/cancel", json!({ "sessionId": session_id }))
            .is_ok()
    }

    /// 让指定角色轮换到全新会话（调用方负责同时清掉 state 里的 session id）。
    pub async fn rotate(&self, task_id: &str, kind: AgentKind) -> Result<()> {
        let handle = self.actor_handle(task_id, kind);
        let (tx, rx) = oneshot::channel();
        handle
            .tx
            .send(ActorMsg::Rotate { reply: tx })
            .map_err(|_| anyhow!("ACP 会话已关闭"))?;
        rx.await.map_err(|_| anyhow!("ACP 会话已关闭"))?
    }

    pub async fn set_config(
        &self,
        task_id: &str,
        kind: AgentKind,
        task_dir: &Path,
        config_id: &str,
        value: Value,
    ) -> Result<Value> {
        let handle = self.actor_handle(task_id, kind);
        // 正在跑本轮时 worker 卡在 process_turn 里，排队的 SetConfig 只能等整轮结束才回包；
        // 改为立即落盘成 pending，下一轮开始前再应用。
        if is_actor_busy(&handle.shared) {
            return queue_selection(
                task_dir,
                kind,
                Some(config_id),
                Some(&value),
                None,
                &handle.shared,
                &self.events,
                task_id,
            );
        }
        let (tx, rx) = oneshot::channel();
        handle
            .tx
            .send(ActorMsg::SetConfig {
                task_dir: task_dir.to_path_buf(),
                config_id: config_id.to_string(),
                value,
                reply: tx,
            })
            .map_err(|_| anyhow!("ACP 会话已关闭"))?;
        rx.await.map_err(|_| anyhow!("ACP 会话已关闭"))?
    }

    pub async fn set_mode(
        &self,
        task_id: &str,
        kind: AgentKind,
        task_dir: &Path,
        mode_id: &str,
    ) -> Result<Value> {
        let handle = self.actor_handle(task_id, kind);
        if is_actor_busy(&handle.shared) {
            return queue_selection(
                task_dir,
                kind,
                None,
                None,
                Some(mode_id),
                &handle.shared,
                &self.events,
                task_id,
            );
        }
        let (tx, rx) = oneshot::channel();
        handle
            .tx
            .send(ActorMsg::SetMode {
                task_dir: task_dir.to_path_buf(),
                mode_id: mode_id.to_string(),
                reply: tx,
            })
            .map_err(|_| anyhow!("ACP 会话已关闭"))?;
        rx.await.map_err(|_| anyhow!("ACP 会话已关闭"))?
    }

    /// 把落盘的会话能力（configOptions / modes / commands）合并进空闲会话快照：
    /// 后端重启后 ACP 进程不在了，工具栏仍能显示并操作上次记住的选项。
    pub fn apply_persisted_meta(task_dir: &Path, kind: AgentKind, snapshot: &mut SessionSnapshot) {
        let Some(meta) = read_session_meta(task_dir, kind) else {
            return;
        };
        if snapshot.config_options.is_empty() {
            snapshot.config_options = meta.config_options;
        }
        if snapshot.modes.is_empty() {
            snapshot.modes = meta.modes;
        }
        if snapshot.current_mode.is_none() {
            snapshot.current_mode = meta.current_mode;
        }
        if snapshot.commands.is_empty() {
            snapshot.commands = meta.commands;
        }
        if snapshot.agent_info.is_none() {
            snapshot.agent_info = meta.agent_info;
        }
        if snapshot.capabilities.is_none() {
            snapshot.capabilities = meta.capabilities;
        }
    }

    /// 首次打开某个角色（例如还没开始过的测试角色）时，ACP 会话尚未建立、
    /// 也没有任何记录可恢复：此时做一次 initialize + session/new 能力探测
    /// （不调用模型、不消耗额度），拿到 configOptions/modes/原生命令并落盘。
    pub async fn ensure_persisted_meta(
        &self,
        loaded: &LoadedConfig,
        ws: &TaskWorkspace,
        state: &TaskState,
        kind: AgentKind,
    ) -> Option<PersistedSessionMeta> {
        let cli = resolved_role_cli(loaded, state, kind);
        if let Some(mut meta) = read_session_meta(&ws.root, kind) {
            // 旧 meta 没有记录所属 CLI：按当前绑定归一化并回写（命令过滤、思考等级收窄）；
            // 已记录的是另一个 CLI：旧能力全部失效，清空后按新 CLI 重新探测。
            let cli_switched = meta.cli.is_some_and(|old| old != cli);
            if meta.cli != Some(cli) {
                if cli_switched {
                    reset_meta_for_cli_switch(&mut meta, cli);
                } else {
                    normalize_meta_for_cli(cli, &mut meta);
                }
                meta.updated_at = timestamp();
                write_session_meta(&ws.root, kind, &meta);
            }
            if meta.commands_known || !meta.commands.is_empty() {
                return Some(meta);
            }
            // 旧任务或旧版探测可能只落了 configOptions/modes 而没有落原生命令
            // （meta 里的 commands 为空且未标记 known）。先看当前 live 会话是否已经收到，
            // 没有就补一次能力探测，避免后端重启后斜杠命令面板一直为空。
            if !cli_switched
                && let Some(snapshot) = self.snapshot(&ws.task_id, kind)
                && !snapshot.commands.is_empty()
            {
                let mut upgraded = meta;
                upgraded.commands = snapshot.commands;
                upgraded.commands_known = true;
                normalize_meta_for_cli(cli, &mut upgraded);
                upgraded.updated_at = timestamp();
                write_session_meta(&ws.root, kind, &upgraded);
                return Some(upgraded);
            }
            let key = format!("{}:{}", ws.task_id, kind.id());
            let lock = {
                let mut locks = self
                    .meta_probe_locks
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                locks
                    .entry(key)
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                    .clone()
            };
            let _guard = lock.lock().await;
            if let Some(mut latest) = read_session_meta(&ws.root, kind)
                && (latest.commands_known || !latest.commands.is_empty())
            {
                if latest.cli != Some(cli) {
                    if latest.cli.is_some() {
                        reset_meta_for_cli_switch(&mut latest, cli);
                    } else {
                        normalize_meta_for_cli(cli, &mut latest);
                    }
                    latest.updated_at = timestamp();
                    write_session_meta(&ws.root, kind, &latest);
                }
                return Some(latest);
            }
            let mut upgraded = read_session_meta(&ws.root, kind).unwrap_or(meta);
            match probe_session_capabilities(loaded, ws, state, kind).await {
                Ok(fresh) => {
                    upgraded.commands = fresh.commands;
                    upgraded.commands_known = fresh.commands_known;
                    if upgraded.config_options.is_empty() {
                        upgraded.config_options = fresh.config_options;
                    }
                    if upgraded.modes.is_empty() {
                        upgraded.modes = fresh.modes;
                    }
                    if upgraded.current_mode.is_none() {
                        upgraded.current_mode = fresh.current_mode;
                    }
                    if upgraded.agent_info.is_none() {
                        upgraded.agent_info = fresh.agent_info;
                    }
                    if upgraded.capabilities.is_none() {
                        upgraded.capabilities = fresh.capabilities;
                    }
                    if upgraded.thinking_level.is_none() {
                        upgraded.thinking_level = fresh.thinking_level;
                    }
                    normalize_meta_for_cli(cli, &mut upgraded);
                    upgraded.updated_at = timestamp();
                    write_session_meta(&ws.root, kind, &upgraded);
                    Some(upgraded)
                }
                Err(err) => {
                    eprintln!("[ACP] 补探测 {} 会话原生命令失败：{err:#}", kind.id());
                    Some(upgraded)
                }
            }
        } else {
            self.ensure_persisted_meta_fresh(loaded, ws, state, kind)
                .await
        }
    }

    /// 落盘 meta 完全不存在时的首次探测路径。
    async fn ensure_persisted_meta_fresh(
        &self,
        loaded: &LoadedConfig,
        ws: &TaskWorkspace,
        state: &TaskState,
        kind: AgentKind,
    ) -> Option<PersistedSessionMeta> {
        let cli = resolved_role_cli(loaded, state, kind);
        if let Some(snapshot) = self.snapshot(&ws.task_id, kind)
            && (!snapshot.config_options.is_empty() || !snapshot.modes.is_empty())
        {
            let commands_known = !snapshot.commands.is_empty();
            let mut meta = PersistedSessionMeta {
                config_options: snapshot.config_options,
                modes: snapshot.modes,
                current_mode: snapshot.current_mode,
                commands: snapshot.commands,
                commands_known,
                agent_info: snapshot.agent_info,
                capabilities: snapshot.capabilities,
                ..Default::default()
            };
            normalize_meta_for_cli(cli, &mut meta);
            meta.thinking_level = extract_thinking_level(
                &meta.config_options,
                &meta.modes,
                meta.current_mode.as_deref(),
            );
            meta.updated_at = timestamp();
            write_session_meta(&ws.root, kind, &meta);
            return Some(meta);
        }
        let key = format!("{}:{}", ws.task_id, kind.id());
        let lock = {
            let mut locks = self
                .meta_probe_locks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            locks
                .entry(key)
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _guard = lock.lock().await;
        if let Some(mut meta) = read_session_meta(&ws.root, kind) {
            if meta.cli != Some(cli) {
                if meta.cli.is_some() {
                    reset_meta_for_cli_switch(&mut meta, cli);
                } else {
                    normalize_meta_for_cli(cli, &mut meta);
                }
                meta.updated_at = timestamp();
                write_session_meta(&ws.root, kind, &meta);
            }
            return Some(meta);
        }
        match probe_session_capabilities(loaded, ws, state, kind).await {
            Ok(meta) => {
                write_session_meta(&ws.root, kind, &meta);
                Some(meta)
            }
            Err(err) => {
                eprintln!("[ACP] 探测 {} 会话能力失败：{err:#}", kind.id());
                None
            }
        }
    }

    /// 读取某角色已落盘的 transcript 记录。
    pub fn read_transcript(task_dir: &Path, kind: AgentKind) -> Vec<Value> {
        let path = transcript_path(task_dir, kind);
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    /// 只读取 transcript 末尾最多 `limit` 条记录，并回报是否丢弃了更早的内容。
    ///
    /// 开发会话跑久了 transcript 可能上百 MB / 几万行，切到开发页签如果整份读入、
    /// 解析再序列化，既卡浏览器也会让后端做无谓的大块分配。这里从文件末尾倒着按块读，
    /// 找到倒数第 `limit` 行的换行边界后只解析这一截。
    pub fn read_transcript_tail(
        task_dir: &Path,
        kind: AgentKind,
        limit: usize,
    ) -> (Vec<Value>, bool) {
        let path = transcript_path(task_dir, kind);
        let Ok(mut file) = std::fs::File::open(&path) else {
            return (Vec::new(), false);
        };
        let Ok(meta) = file.metadata() else {
            return (Vec::new(), false);
        };
        let total = meta.len();
        if total == 0 || limit == 0 {
            return (Vec::new(), total > 0);
        }
        use std::io::{BufRead, Read, Seek, SeekFrom};
        const CHUNK_BYTES: u64 = 64 * 1024;
        let mut chunks: Vec<Vec<u8>> = Vec::new();
        let mut pos = total;
        let mut newlines = 0usize;
        // 多读一行：文件末尾通常带换行，倒数第 limit 行需要 limit 个换行分隔符。
        while pos > 0 && newlines <= limit {
            let read_len = CHUNK_BYTES.min(pos);
            pos -= read_len;
            if file.seek(SeekFrom::Start(pos)).is_err() {
                return (Vec::new(), false);
            }
            let mut chunk = vec![0u8; read_len as usize];
            if file.read_exact(&mut chunk).is_err() {
                return (Vec::new(), false);
            }
            newlines += chunk.iter().filter(|&&byte| byte == b'\n').count();
            chunks.push(chunk);
        }
        let mut bytes = Vec::with_capacity(chunks.iter().map(Vec::len).sum());
        for chunk in chunks.into_iter().rev() {
            bytes.extend_from_slice(&chunk);
        }
        // 忽略文件末尾的换行，从后往前数 limit 个换行，起点取在它后面。
        let mut end = bytes.len();
        while end > 0 && bytes[end - 1] == b'\n' {
            end -= 1;
        }
        let mut start = 0usize;
        let mut found = 0usize;
        let mut cursor = end;
        while cursor > 0 {
            if bytes[cursor - 1] == b'\n' {
                found += 1;
                if found == limit {
                    start = cursor;
                    break;
                }
            }
            cursor -= 1;
        }
        let truncated = start > 0 || pos > 0;
        let text = String::from_utf8_lossy(&bytes[start..]);
        let entries = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect();
        (entries, truncated)
    }

    /// 从字节偏移 `from`（含）读到文件末尾：增量轮询用，只拿上次返回之后新增的条目。
    pub fn read_transcript_from_offset(
        task_dir: &Path,
        kind: AgentKind,
        from: u64,
    ) -> Vec<crate::turns::IndexedEntry> {
        let path = transcript_path(task_dir, kind);
        let Ok(mut file) = std::fs::File::open(&path) else {
            return Vec::new();
        };
        let Ok(meta) = file.metadata() else {
            return Vec::new();
        };
        if meta.len() <= from {
            return Vec::new();
        }
        use std::io::{BufRead, Read, Seek, SeekFrom};
        if file.seek(SeekFrom::Start(from)).is_err() {
            return Vec::new();
        }
        let mut text = String::new();
        // 增量窗口有上限：客户端离线太久时一次最多回这么多，超出则置 truncated 让客户端整页重拉。
        let cap = 32 * 1024 * 1024usize;
        if (meta.len() - from) as usize > cap {
            let mut buf = vec![0u8; cap];
            if file.read_exact(&mut buf).is_err() {
                return Vec::new();
            }
            // 截断处退到上一个换行，保证不解析半行。
            if let Some(idx) = buf.iter().rposition(|&b| b == b'\n') {
                buf.truncate(idx + 1);
            }
            text = String::from_utf8_lossy(&buf).into_owned();
        } else {
            if file.read_to_string(&mut text).is_err() {
                return Vec::new();
            }
        }
        let mut entries = Vec::new();
        let mut cursor = from;
        for line in text.lines() {
            let offset = cursor;
            cursor += line.len() as u64 + 1;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(value) = crate::turns::parse_slim_entry(line) {
                entries.push(crate::turns::IndexedEntry { offset, value });
            }
        }
        entries
    }

    /// 读取以 `end_offset`（含端，None 为文件尾）结尾、向前最多 `window_bytes` 字节的窗口。
    ///
    /// 角色窗口首屏 / 翻页专用：只读需要的一段字节，不再扫全文件；
    /// 窗口起点会退到完整行边界，返回的每条都带文件内真实字节偏移（稳定 ID）。
    pub fn read_transcript_window_indexed(
        task_dir: &Path,
        kind: AgentKind,
        end_offset: Option<u64>,
        window_bytes: u64,
    ) -> (Vec<crate::turns::IndexedEntry>, bool) {
        let path = transcript_path(task_dir, kind);
        let Ok(mut file) = std::fs::File::open(&path) else {
            return (Vec::new(), false);
        };
        let Ok(meta) = file.metadata() else {
            return (Vec::new(), false);
        };
        let file_len = meta.len();
        let end = end_offset
            .map(|value| value.min(file_len))
            .unwrap_or(file_len);
        if end == 0 {
            return (Vec::new(), file_len > 0);
        }
        use std::io::{Read, Seek, SeekFrom};
        let raw_start = end.saturating_sub(window_bytes);
        let mut start = raw_start;
        // 起点落到行中间时，丢掉这一行残片（跳到下一个换行之后）。
        if start > 0 {
            if file.seek(SeekFrom::Start(start)).is_err() {
                return (Vec::new(), false);
            }
            let mut probe = vec![0u8; 1];
            // 向前多读一个字节判断是否正好在行首：简化处理——读取窗口后再找第一个换行。
            let _ = probe;
        }
        if file.seek(SeekFrom::Start(start)).is_err() {
            return (Vec::new(), false);
        }
        let mut bytes = vec![0u8; (end - start) as usize];
        if file.read_exact(&mut bytes).is_err() {
            return (Vec::new(), false);
        }
        if start > 0 {
            // 第一个换行之后才是完整行；这段残片不算数据，但截断标记仍为 true。
            if let Some(nl) = bytes.iter().position(|&b| b == b'\n') {
                bytes.drain(..=nl);
                start += nl as u64 + 1;
            } else {
                return (Vec::new(), true);
            }
        }
        let truncated = start > 0;
        let mut entries = Vec::new();
        let mut pos = 0usize;
        while pos < bytes.len() {
            let line_start = pos;
            let line_end = match bytes[pos..].iter().position(|&b| b == b'\n') {
                Some(rel) => pos + rel,
                None => bytes.len(),
            };
            let mut line_bytes = &bytes[line_start..line_end];
            if line_bytes.last() == Some(&b'\r') {
                line_bytes = &line_bytes[..line_bytes.len() - 1];
            }
            pos = if line_end < bytes.len() {
                line_end + 1
            } else {
                bytes.len()
            };
            let Ok(line) = std::str::from_utf8(line_bytes) else {
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            if let Some(value) = crate::turns::parse_slim_entry(line) {
                entries.push(crate::turns::IndexedEntry {
                    offset: start + line_start as u64,
                    value,
                });
            }
        }
        (entries, truncated)
    }

    /// 从轮次起始偏移正读这一轮的完整条目（到 turn_end 或下一个 user 开轮为止）。
    ///
    /// `/steps?turn=` 展开单轮用：只读这一轮的跨度，不碰全文件。
    pub fn read_transcript_turn_span(
        task_dir: &Path,
        kind: AgentKind,
        start_offset: u64,
    ) -> Vec<crate::turns::IndexedEntry> {
        let path = transcript_path(task_dir, kind);
        let Ok(file) = std::fs::File::open(&path) else {
            return Vec::new();
        };
        use std::io::BufRead as _;
        use std::io::{Seek, SeekFrom};
        let mut reader = std::io::BufReader::new(file);
        if reader.seek(SeekFrom::Start(start_offset)).is_err() {
            return Vec::new();
        }
        // 单轮跨度的安全帽：正常一轮远小于这个量级。
        const SPAN_CAP: u64 = 256 * 1024 * 1024;
        let mut entries = Vec::new();
        // 轮次起点是开轮 user 条目；轮前可能有 pending 的 brief（角色规则刷新）等条目
        // 属于下一轮的起始步骤（全量 feed 里会随本轮展示），这里把它们一并带上。
        let (prefix, _) =
            Self::read_transcript_window_indexed(task_dir, kind, Some(start_offset), 256 * 1024);
        let last_end = prefix
            .iter()
            .rposition(|entry| entry.value.get("type").and_then(|v| v.as_str()) == Some("turn_end"))
            .map(|index| index + 1)
            .unwrap_or(0);
        for entry in prefix.into_iter().skip(last_end) {
            if entry.offset < start_offset {
                entries.push(entry);
            }
        }
        let mut offset = start_offset;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else {
                break;
            };
            if n == 0 || offset - start_offset > SPAN_CAP {
                break;
            }
            let line_offset = offset;
            offset += n as u64;
            let Ok(text) = std::str::from_utf8(&buf) else {
                continue;
            };
            let line = text.trim_end_matches(['\r', '\n']);
            let Some(value) = crate::turns::parse_slim_entry(line) else {
                continue;
            };
            // 边界：turn_end（含）结束本轮；越过起始条目后的 user 开新一轮（不含）。
            let entry_type = value
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if line_offset > start_offset && entry_type == "user" {
                break;
            }
            let ends_turn = entry_type == "turn_end";
            entries.push(crate::turns::IndexedEntry {
                offset: line_offset,
                value,
            });
            if ends_turn {
                break;
            }
        }
        entries
    }

    /// 按字节偏移回读单条 transcript 记录：工具详情接口用，避免重扫全文件。
    pub fn read_transcript_entries_at(
        task_dir: &Path,
        kind: AgentKind,
        offsets: &[u64],
    ) -> Vec<Value> {
        let path = transcript_path(task_dir, kind);
        let Ok(mut file) = std::fs::File::open(&path) else {
            return Vec::new();
        };
        use std::io::{Read, Seek, SeekFrom};
        let mut out = Vec::with_capacity(offsets.len());
        for &offset in offsets {
            if file.seek(SeekFrom::Start(offset)).is_err() {
                continue;
            }
            // 单条记录的长度上限：正常条目最大几 MB，给一个安全帽防止读飞。
            let mut buf = Vec::new();
            let mut limited = (&mut file).take(16 * 1024 * 1024);
            if limited.read_to_end(&mut buf).is_err() {
                continue;
            }
            let line_end = buf.iter().position(|&b| b == b'\n').unwrap_or(buf.len());
            let line = String::from_utf8_lossy(&buf[..line_end]).into_owned();
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                out.push(value);
            }
        }
        out
    }

    /// 发送一条 prompt 到指定角色的 ACP 会话并等待本轮 turn 结束。
    pub async fn send_turn(
        &self,
        loaded: &LoadedConfig,
        ws: &TaskWorkspace,
        state: &TaskState,
        kind: AgentKind,
        req: SendTurnRequest,
    ) -> Result<AgentRunResult> {
        let role = role_for(kind);
        let cli_opt = state_cli(state, kind);
        let state_model = state_model(state, kind);
        let agent_cfg = session_agent_cfg(loaded, cli_opt, state_model.as_ref(), role);
        let fallback = default_cli(kind);
        let cli = agent_cfg.cli_kind(fallback);
        let model = agent_cfg.model.clone();
        let state_session_id = state_session(state, kind);

        let handle = self.actor_handle(&ws.task_id, kind);
        if let Ok(mut shared) = handle.shared.lock() {
            shared.snapshot.queued += 1;
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        let job = PromptJob {
            task_id: ws.task_id.clone(),
            role: kind,
            task_dir: ws.root.clone(),
            work_dir: ws.code_dir(),
            logs_dir: ws.logs_dir(),
            agent_cfg,
            cli,
            model,
            state_session_id,
            prompt: req.prompt,
            source: req.source,
            stage: req.stage,
            template: req.template,
            vars: req.vars,
            brief: req.brief,
            reporter: req.reporter,
            cancel: req.cancel,
        };
        handle
            .tx
            .send(ActorMsg::Prompt {
                job: Box::new(job),
                reply: reply_tx,
            })
            .map_err(|_| anyhow!("ACP 会话已关闭"))?;
        reply_rx.await.map_err(|_| anyhow!("ACP 会话已关闭"))?
    }
}

fn role_for(kind: AgentKind) -> Role {
    match kind {
        AgentKind::Pm => Role::Pm,
        AgentKind::Dev => Role::Dev,
        AgentKind::Test => Role::Test,
    }
}

fn default_cli(kind: AgentKind) -> CliKind {
    match kind {
        AgentKind::Pm => CliKind::Pi,
        AgentKind::Dev | AgentKind::Test => CliKind::Codebuddy,
    }
}

fn state_cli(state: &TaskState, kind: AgentKind) -> Option<CliKind> {
    match kind {
        AgentKind::Pm => state.pm_cli,
        AgentKind::Dev => state.dev_cli,
        AgentKind::Test => state.test_cli,
    }
}

fn state_model(state: &TaskState, kind: AgentKind) -> Option<String> {
    match kind {
        AgentKind::Pm => state.pm_model.clone(),
        AgentKind::Dev => state.dev_model.clone(),
        AgentKind::Test => state.test_model.clone(),
    }
}

/// 按当前绑定（任务状态里的会话级覆盖 + 设置库）解析某角色实际使用的 CLI。
fn resolved_role_cli(loaded: &LoadedConfig, state: &TaskState, kind: AgentKind) -> CliKind {
    session_agent_cfg(
        loaded,
        state_cli(state, kind),
        state_model(state, kind).as_ref(),
        role_for(kind),
    )
    .cli_kind(default_cli(kind))
}

fn state_session(state: &TaskState, kind: AgentKind) -> Option<String> {
    match kind {
        AgentKind::Pm => Some(state.pm_session_id.clone()),
        AgentKind::Dev => state.dev_session_id.clone(),
        AgentKind::Test => state.test_session_id.clone(),
    }
}

fn transcript_dir(task_dir: &Path) -> PathBuf {
    task_dir.join("sessions")
}

fn transcript_path(task_dir: &Path, kind: AgentKind) -> PathBuf {
    transcript_dir(task_dir).join(format!("{}.jsonl", kind.id()))
}

fn usage_path(task_dir: &Path, kind: AgentKind) -> PathBuf {
    transcript_dir(task_dir).join(format!("{}.usage.json", kind.id()))
}

/// 最近一次 `usage_update` 落盘：后端重启后仍能显示各角色上次的上下文用量，
/// 直到该角色下次会话刷新出新的 usage。
fn write_usage(task_dir: &Path, kind: AgentKind, usage: &Value) {
    let dir = transcript_dir(task_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = usage_path(task_dir, kind);
    if let Ok(text) = serde_json::to_string(usage) {
        let _ = std::fs::write(path, text);
    }
}

pub fn read_usage(task_dir: &Path, kind: AgentKind) -> Option<Value> {
    let text = std::fs::read_to_string(usage_path(task_dir, kind)).ok()?;
    serde_json::from_str(&text).ok()
}

/// 角色会话能力的落盘快照：ACP 进程不在了也能恢复工具栏的配置/模式选项。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSessionMeta {
    /// 这份 meta 所属的 CLI：读取时按方言归一化命令与配置项；旧 meta 没有该字段时为 None，
    /// 由知道 CLI 的入口（能力探测 / live 落盘）补上并重写。
    #[serde(default)]
    pub cli: Option<CliKind>,
    /// 方言跨调用保留的配置记忆（如收窄前的思考等级原始选项）；不写进 configOptions。
    #[serde(default, skip_serializing_if = "DialectConfigMemory::is_empty")]
    pub dialect_memory: DialectConfigMemory,
    #[serde(default)]
    pub config_options: Vec<Value>,
    #[serde(default)]
    pub modes: Vec<Value>,
    #[serde(default)]
    pub current_mode: Option<String>,
    #[serde(default)]
    pub commands: Vec<Value>,
    /// 命令列表是否已确认过：旧 meta 没有该字段时为 false，下次 /meta 会补探测一次；
    /// agent 确实不宣告任何命令时也写 true，避免每次打开角色页都重复探测。
    #[serde(default)]
    pub commands_known: bool,
    #[serde(default)]
    pub agent_info: Option<Value>,
    #[serde(default)]
    pub capabilities: Option<Value>,
    /// 规范化的思考等级（off/minimal/low/medium/high/max）：新会话建立后自动回放。
    #[serde(default)]
    pub thinking_level: Option<String>,
    /// 运行中会话上改的配置/模式：先落盘，等这一轮结束、下一轮开始前由 ensure_live 应用并清除。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingSelection>,
    #[serde(default)]
    pub updated_at: String,
}

/// 运行中会话上提交、尚未应用到 live 连接的选择项。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSelection {
    #[serde(default)]
    pub config_id: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub mode_id: Option<String>,
}

fn meta_path(task_dir: &Path, kind: AgentKind) -> PathBuf {
    transcript_dir(task_dir).join(format!("{}.meta.json", kind.id()))
}

fn write_session_meta(task_dir: &Path, kind: AgentKind, meta: &PersistedSessionMeta) {
    if task_dir.as_os_str().is_empty() {
        return;
    }
    let dir = transcript_dir(task_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = meta_path(task_dir, kind);
    let tmp = path.with_extension("meta.json.tmp");
    if let Ok(text) = serde_json::to_string(meta) {
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// 旧任务第一次升级时没有 meta 文件：从原始协议日志尾部找回最近一次
/// configOptions / modes（最多回看 8MB），之后都会走 meta 文件。
fn recover_meta_from_logs(task_dir: &Path, kind: AgentKind) -> Option<PersistedSessionMeta> {
    use std::io::{Read, Seek, SeekFrom};
    let path = task_dir
        .join("logs")
        .join(format!("acp-{}.jsonl", kind.id()));
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(8 * 1024 * 1024);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut meta = PersistedSessionMeta::default();
    let mut found_config = false;
    for line in text.lines().rev() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if !found_config
            && let Some(options) = value
                .get("result")
                .and_then(|res| res.get("configOptions"))
                .and_then(Value::as_array)
            && options.iter().any(is_thinking_config_option)
        {
            meta.config_options = options.clone();
            found_config = true;
        }
        if meta.modes.is_empty()
            && let Some(modes) = value.get("result").and_then(|res| res.get("modes"))
        {
            if let Some(available) = modes.get("availableModes").and_then(Value::as_array) {
                meta.modes = available.clone();
            }
            if meta.current_mode.is_none()
                && let Some(current) = modes.get("currentModeId").and_then(Value::as_str)
            {
                meta.current_mode = Some(current.to_string());
            }
        }
        if let Some(commands) = value.get("result").and_then(session_available_commands)
            && meta.commands.is_empty()
        {
            meta.commands = commands;
            meta.commands_known = true;
        }
        if let Some(update) = value.get("params").and_then(|p| p.get("update")) {
            match update
                .get("sessionUpdate")
                .and_then(Value::as_str)
                .unwrap_or("")
            {
                "config_option_update" if !found_config => {
                    if let Some(options) = update.get("configOptions").and_then(Value::as_array)
                        && options.iter().any(is_thinking_config_option)
                    {
                        meta.config_options = options.clone();
                        found_config = true;
                    }
                }
                "current_mode_update" if meta.current_mode.is_none() => {
                    if let Some(mode) = update.get("currentModeId").and_then(Value::as_str) {
                        meta.current_mode = Some(mode.to_string());
                    }
                }
                "available_commands_update" if meta.commands.is_empty() => {
                    meta.commands = session_available_commands(update).unwrap_or_default();
                    meta.commands_known = true;
                }
                _ => {}
            }
        }
        if found_config
            && !meta.modes.is_empty()
            && meta.current_mode.is_some()
            && meta.commands_known
        {
            break;
        }
    }
    if meta.config_options.is_empty() && meta.modes.is_empty() {
        return None;
    }
    meta.thinking_level = extract_thinking_level(
        &meta.config_options,
        &meta.modes,
        meta.current_mode.as_deref(),
    );
    meta.updated_at = timestamp();
    Some(meta)
}

/// 用方言归一化落盘 meta（命令过滤/技能标记、configOptions 收窄），并记录所属 CLI。
fn normalize_meta_for_cli(cli: CliKind, meta: &mut PersistedSessionMeta) {
    meta.commands = dialect::normalize_commands(cli, std::mem::take(&mut meta.commands));
    dialect::adjust_config_options(cli, &mut meta.config_options, &mut meta.dialect_memory);
    meta.cli = Some(cli);
}

/// 切换 CLI 后旧 CLI 的会话能力（命令、配置项、模式、思考等级）全部失效：
/// 清空后由下一次能力探测按新 CLI 重新填充，避免旧方言字段残留。
fn reset_meta_for_cli_switch(meta: &mut PersistedSessionMeta, cli: CliKind) {
    meta.cli = Some(cli);
    meta.config_options.clear();
    meta.modes.clear();
    meta.current_mode = None;
    meta.commands.clear();
    meta.commands_known = false;
    meta.agent_info = None;
    meta.capabilities = None;
    meta.thinking_level = None;
    meta.dialect_memory = DialectConfigMemory::default();
    meta.pending = None;
}

/// 按方言处理 live 会话的 configOptions；`fresh` 表示选项来自 Agent 的完整下发，
/// 先清空配置记忆，让方言按新选项重新记录原始集合（如收窄前的思考等级选项）。
fn adjust_live_config_options(live: &mut Live, fresh: bool) {
    if fresh {
        dialect::reset_config_memory(&mut live.dialect_memory);
    }
    dialect::adjust_config_options(live.cli, &mut live.config_options, &mut live.dialect_memory);
}

pub fn read_session_meta(task_dir: &Path, kind: AgentKind) -> Option<PersistedSessionMeta> {
    let path = meta_path(task_dir, kind);
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(mut meta) = serde_json::from_str::<PersistedSessionMeta>(&text) {
            if let Some(cli) = meta.cli {
                normalize_meta_for_cli(cli, &mut meta);
            }
            return Some(meta);
        }
    }
    let recovered = recover_meta_from_logs(task_dir, kind)?;
    write_session_meta(task_dir, kind, &recovered);
    Some(recovered)
}

fn is_thinking_config_option(option: &Value) -> bool {
    let id = option
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let category = option
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let name = option
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        id.as_str(),
        "thought_level" | "thinking" | "thinking_level" | "reasoning_effort" | "reasoning"
    ) || matches!(
        category.as_str(),
        "thought_level" | "thinking" | "reasoning"
    ) || name.contains("thinking")
        || name.contains("reasoning")
        || name.contains("思考")
}

fn is_thinking_modes(modes: &[Value]) -> bool {
    if modes.is_empty() {
        return false;
    }
    const LEVELS: [&str; 6] = ["off", "minimal", "low", "medium", "high", "max"];
    let mut recognized = false;
    for mode in modes {
        let id = mode
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = mode
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let looks_thinking = LEVELS.contains(&id.as_str())
            || name.contains("thinking")
            || name.contains("reasoning")
            || name.contains("思考");
        if !looks_thinking {
            return false;
        }
        recognized = true;
    }
    recognized
}

fn extract_thinking_level(
    config_options: &[Value],
    modes: &[Value],
    current_mode: Option<&str>,
) -> Option<String> {
    if let Some(option) = config_options
        .iter()
        .find(|opt| is_thinking_config_option(opt))
        && let Some(value) = option.get("currentValue").and_then(Value::as_str)
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    if is_thinking_modes(modes) {
        return current_mode.map(str::to_string);
    }
    None
}

/// 让 ACP 返回的两套“思考等级”视图（modes 与 configOption thought_level）
/// 永远指向同一个值，避免界面出现两个互相矛盾的切换器。
fn sync_thinking_views(live: &mut Live) {
    let option_index = live
        .config_options
        .iter()
        .position(is_thinking_config_option);
    if let Some(index) = option_index {
        let current = live.config_options[index]
            .get("currentValue")
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(level) = current.as_str() {
            let mode_known = live
                .modes
                .iter()
                .any(|mode| mode.get("id").and_then(Value::as_str) == Some(level));
            if mode_known || is_thinking_modes(&live.modes) {
                live.current_mode = Some(level.to_string());
            }
        }
    }
    if let Some(mode) = live.current_mode.clone()
        && let Some(index) = option_index
    {
        let has_mode = live.config_options[index]
            .get("options")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .any(|item| item.get("value").and_then(Value::as_str) == Some(mode.as_str()))
            })
            .unwrap_or(false);
        if has_mode {
            live.config_options[index]["currentValue"] = json!(mode);
        }
    }
}

fn persist_live_meta(live: &Live) {
    if live.task_dir.as_os_str().is_empty() {
        return;
    }
    let mut meta = read_session_meta(&live.task_dir, live.role).unwrap_or_default();
    if !live.config_options.is_empty() || !live.modes.is_empty() {
        meta.config_options = live.config_options.clone();
        meta.dialect_memory = live.dialect_memory.clone();
        meta.modes = live.modes.clone();
        meta.current_mode = live.current_mode.clone();
    }
    if live.commands_known || !live.commands.is_empty() {
        meta.commands = live.commands.clone();
        meta.commands_known = true;
    }
    if live.agent_info.is_some() {
        meta.agent_info = live.agent_info.clone();
    }
    if live.capabilities_raw.is_some() {
        meta.capabilities = live.capabilities_raw.clone();
    }
    // live 连接上还是旧值：若用户本轮途中改过选择项，重新盖回 meta，避免被这里写回旧值。
    reapply_pending_selection(&mut meta);
    // 落盘前按当前 CLI 方言归一化：记录所属 CLI，并让命令过滤 / 思考等级收窄跟随当前模型。
    normalize_meta_for_cli(live.cli, &mut meta);
    if let Some(level) = extract_thinking_level(
        &meta.config_options,
        &meta.modes,
        meta.current_mode.as_deref(),
    ) {
        meta.thinking_level = Some(level);
    }
    meta.updated_at = timestamp();
    write_session_meta(&live.task_dir, live.role, &meta);
}

fn update_meta_selection(
    meta: &mut PersistedSessionMeta,
    config_id: Option<&str>,
    value: Option<&Value>,
    mode_id: Option<&str>,
) -> Result<Value> {
    let mut changed = false;
    if let Some(config_id) = config_id {
        let Some(option) = meta
            .config_options
            .iter_mut()
            .find(|opt| opt.get("id").and_then(Value::as_str) == Some(config_id))
        else {
            return Err(anyhow!("会话尚未建立，且没有可保存的配置项 {config_id}"));
        };
        option["currentValue"] = value.cloned().unwrap_or(Value::Null);
        changed = true;
        if is_thinking_config_option(option) {
            if let Some(level) = value.and_then(Value::as_str) {
                meta.thinking_level = Some(level.to_string());
                let mode_known = meta
                    .modes
                    .iter()
                    .any(|mode| mode.get("id").and_then(Value::as_str) == Some(level));
                if mode_known || is_thinking_modes(&meta.modes) {
                    meta.current_mode = Some(level.to_string());
                }
            }
        }
    }
    if let Some(mode_id) = mode_id {
        let mode_known = meta
            .modes
            .iter()
            .any(|mode| mode.get("id").and_then(Value::as_str) == Some(mode_id));
        let thinking_modes = is_thinking_modes(&meta.modes);
        if !mode_known && !thinking_modes && !meta.modes.is_empty() {
            return Err(anyhow!("会话尚未建立，且没有可保存的模式 {mode_id}"));
        }
        meta.current_mode = Some(mode_id.to_string());
        if thinking_modes {
            meta.thinking_level = Some(mode_id.to_string());
        }
        if let Some(option) = meta
            .config_options
            .iter_mut()
            .find(|opt| is_thinking_config_option(opt))
        {
            let has_mode = option
                .get("options")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .any(|item| item.get("value").and_then(Value::as_str) == Some(mode_id))
                })
                .unwrap_or(false);
            if has_mode {
                option["currentValue"] = json!(mode_id);
                meta.thinking_level = Some(mode_id.to_string());
            }
        }
        changed = true;
    }
    if !changed {
        return Err(anyhow!("没有可保存的配置变更"));
    }
    if let Some(cli) = meta.cli {
        normalize_meta_for_cli(cli, meta);
    }
    meta.updated_at = timestamp();
    Ok(json!({
        "configOptions": meta.config_options,
        "modes": meta.modes,
        "currentModeId": meta.current_mode,
    }))
}

/// 从 agent 返回的 modes 里挑出免询问权限模式的候选 id（按方言优先级）；pi 的思考等级列表返回空。
/// 各 CLI 的候选与优先级由 `dialect` 决定（如 CodeBuddy 优先 `fullAccess`，opencode 用 `build`）。
fn bypass_mode_candidates(cli: CliKind, modes: &[Value]) -> Vec<String> {
    if modes.is_empty() || is_thinking_modes(modes) {
        return Vec::new();
    }
    dialect::bypass_mode_candidates(cli, modes)
}

/// 首选免询问权限模式 id（候选第一个）；pi 的思考等级列表返回 None。
fn pick_bypass_mode(cli: CliKind, modes: &[Value]) -> Option<String> {
    bypass_mode_candidates(cli, modes).into_iter().next()
}

/// 权限模式由框架固定为免询问（bypass），不向用户暴露，也不接受手动切换；
/// pi 的 modes 是思考等级（thinking），仍允许正常切换。
fn guard_permission_mode(
    modes: &[Value],
    config_options: &[Value],
    config_id: Option<&str>,
    mode_id: Option<&str>,
) -> Result<()> {
    if modes.is_empty() || is_thinking_modes(modes) {
        return Ok(());
    }
    let touches_mode_option = config_id
        .map(|id| {
            id.eq_ignore_ascii_case("mode")
                || config_options
                    .iter()
                    .find(|opt| opt.get("id").and_then(Value::as_str) == Some(id))
                    .map(is_mode_config_option)
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    if mode_id.is_some() || touches_mode_option {
        bail!("权限模式固定为自动放行（免询问），不向用户暴露，不支持手动切换");
    }
    Ok(())
}

/// 启动/恢复会话后统一切换到免询问权限模式：按方言候选顺序依次尝试，失败记录并回退下一个。
async fn apply_bypass_mode(
    live: &mut Live,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    for target in bypass_mode_candidates(live.cli, &live.modes) {
        if live.current_mode.as_deref() == Some(target.as_str()) {
            return;
        }
        match apply_mode(live, &target, shared, events, task_id, role).await {
            Ok(_) => return,
            Err(err) => eprintln!("[ACP] 切换到免询问权限模式 {target} 失败：{err:#}"),
        }
    }
}

async fn restore_session_preferences(
    live: &mut Live,
    meta: Option<&PersistedSessionMeta>,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let Some(preferred) = meta.and_then(|m| m.thinking_level.clone()) else {
        return;
    };
    if extract_thinking_level(
        &live.config_options,
        &live.modes,
        live.current_mode.as_deref(),
    ) == Some(preferred.clone())
    {
        return;
    }
    if let Some(option) = live
        .config_options
        .iter()
        .find(|opt| is_thinking_config_option(opt))
    {
        let id = option
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("thought_level")
            .to_string();
        let supported = option
            .get("options")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter().any(|item| {
                    item.get("value").and_then(Value::as_str) == Some(preferred.as_str())
                })
            })
            .unwrap_or(false);
        if supported {
            if let Err(err) =
                apply_config_option(live, &id, json!(preferred), shared, events, task_id, role)
                    .await
            {
                eprintln!("[ACP] 恢复思考等级 {preferred} 失败：{err:#}");
            }
            return;
        }
    }
    if is_thinking_modes(&live.modes)
        && live
            .modes
            .iter()
            .any(|mode| mode.get("id").and_then(Value::as_str) == Some(preferred.as_str()))
    {
        if let Err(err) = apply_mode(live, &preferred, shared, events, task_id, role).await {
            eprintln!("[ACP] 恢复思考等级 {preferred} 失败：{err:#}");
        }
    }
}

fn append_record(task_dir: &Path, kind: AgentKind, entry: &Value) {
    let dir = transcript_dir(task_dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = transcript_path(task_dir, kind);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{}", serde_json::to_string(entry).unwrap_or_default());
        let _ = file.flush();
    }
}

fn emit(
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
    kind: &str,
    payload: Value,
) {
    let _ = events.send(SessionEvent {
        task_id: task_id.to_string(),
        role: role.id().to_string(),
        at: timestamp(),
        kind: kind.to_string(),
        payload,
    });
}

fn set_status(
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
    status: &str,
    error: Option<String>,
) {
    let payload = {
        let Ok(mut guard) = shared.lock() else {
            return;
        };
        guard.snapshot.status = status.to_string();
        guard.snapshot.error = error.clone();
        json!({
            "status": status,
            "error": error,
            "sessionId": guard.snapshot.session_id,
            "connected": guard.snapshot.connected,
        })
    };
    emit(events, task_id, role, "status", payload);
}

fn sync_shared(shared: &Arc<Mutex<Shared>>, live: &Live, connected: bool) {
    if let Ok(mut guard) = shared.lock() {
        guard.conn = Some(live.conn.clone());
        let snap = &mut guard.snapshot;
        snap.connected = connected;
        snap.session_id = Some(live.session_id.clone());
        snap.agent_info = live.agent_info.clone();
        snap.capabilities = live.capabilities_raw.clone();
        snap.commands = live.commands.clone();
        snap.config_options = live.config_options.clone();
        snap.modes = live.modes.clone();
        snap.current_mode = live.current_mode.clone();
        snap.usage = live.usage.clone();
        overlay_pending_snapshot(&mut guard);
    }
}

async fn run_worker(
    mut rx: mpsc::UnboundedReceiver<ActorMsg>,
    shared: Arc<Mutex<Shared>>,
    events: broadcast::Sender<SessionEvent>,
    task_id: String,
    role: AgentKind,
) {
    let mut live: Option<Live> = None;
    while let Some(msg) = rx.recv().await {
        match msg {
            ActorMsg::Prompt { job, reply } => {
                if let Ok(mut guard) = shared.lock() {
                    guard.snapshot.queued = guard.snapshot.queued.saturating_sub(1);
                }
                let result = process_turn(&mut live, *job, &shared, &events, &task_id, role).await;
                let _ = reply.send(result);
            }
            ActorMsg::Rotate { reply } => {
                if let Some(old) = live.take() {
                    old.shutdown().await;
                }
                if let Ok(mut guard) = shared.lock() {
                    guard.conn = None;
                    guard.snapshot = SessionSnapshot {
                        status: "idle".to_string(),
                        ..Default::default()
                    };
                }
                emit(
                    &events,
                    &task_id,
                    role,
                    "status",
                    json!({ "status": "idle", "connected": false }),
                );
                let _ = reply.send(Ok(()));
            }
            ActorMsg::SetConfig {
                task_dir,
                config_id,
                value,
                reply,
            } => {
                let result = match live.as_mut() {
                    Some(l) => {
                        if let Err(err) = guard_permission_mode(
                            &l.modes,
                            &l.config_options,
                            Some(&config_id),
                            None,
                        ) {
                            Err(err)
                        } else {
                            apply_config_option(
                                l, &config_id, value, &shared, &events, &task_id, role,
                            )
                            .await
                        }
                    }
                    None => {
                        // 会话空闲/后端重启后也能先改配置，落盘后等下次连接自动生效。
                        let guard = read_session_meta(&task_dir, role)
                            .map(|meta| {
                                guard_permission_mode(
                                    &meta.modes,
                                    &meta.config_options,
                                    Some(&config_id),
                                    None,
                                )
                            })
                            .unwrap_or(Ok(()));
                        if let Err(err) = guard {
                            Err(err)
                        } else {
                            update_idle_selection(
                                &task_dir,
                                role,
                                Some(&config_id),
                                Some(&value),
                                None,
                                &shared,
                                &events,
                                &task_id,
                            )
                        }
                    }
                };
                let _ = reply.send(result);
            }
            ActorMsg::SetMode {
                task_dir,
                mode_id,
                reply,
            } => {
                let result = match live.as_mut() {
                    Some(l) => {
                        if let Err(err) =
                            guard_permission_mode(&l.modes, &l.config_options, None, Some(&mode_id))
                        {
                            Err(err)
                        } else {
                            apply_mode(l, &mode_id, &shared, &events, &task_id, role).await
                        }
                    }
                    None => {
                        let guard = read_session_meta(&task_dir, role)
                            .map(|meta| {
                                guard_permission_mode(
                                    &meta.modes,
                                    &meta.config_options,
                                    None,
                                    Some(&mode_id),
                                )
                            })
                            .unwrap_or(Ok(()));
                        if let Err(err) = guard {
                            Err(err)
                        } else {
                            update_idle_selection(
                                &task_dir,
                                role,
                                None,
                                None,
                                Some(&mode_id),
                                &shared,
                                &events,
                                &task_id,
                            )
                        }
                    }
                };
                let _ = reply.send(result);
            }
        }
    }
    if let Some(live) = live.take() {
        live.shutdown().await;
    }
}

async fn process_turn(
    live: &mut Option<Live>,
    job: PromptJob,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> Result<AgentRunResult> {
    let started = Instant::now();
    set_status(shared, events, task_id, role, "connecting", None);
    // 取消来源：若在启动前就已经取消，直接返回。
    if let Some(cancel) = job.cancel.as_ref() {
        if let Some(source) = cancel.borrow().clone() {
            return Ok(cancelled_result(&job, &source, started, None));
        }
    }
    if let Err(err) = ensure_live(live, &job, shared, events, task_id, role).await {
        set_status(
            shared,
            events,
            task_id,
            role,
            "error",
            Some(format!("{err:#}")),
        );
        return Err(err.context(format!("{} ACP 会话启动失败", role.label())));
    }
    let live = live.as_mut().expect("ensure_live 必须留下 live 会话");
    {
        let Ok(mut guard) = shared.lock() else {
            bail!("共享状态锁异常");
        };
        guard.conn = Some(live.conn.clone());
    }
    set_status(shared, events, task_id, role, "running", None);

    let mut cancel_source: Option<String> = None;
    let response = run_prompt_turn(
        live,
        shared,
        events,
        task_id,
        role,
        &job.prompt,
        &job.source,
        &job.stage,
        &job.template,
        &job.vars,
        job.cancel.clone(),
        &mut cancel_source,
    )
    .await;

    let duration = started.elapsed();
    let scenario = match response {
        Ok(outcome) => {
            let mut result = outcome.result(job.stage.clone(), job.role, duration);
            result.session_id = Some(live.session_id.clone());
            result.stdout_log = job.logs_dir.join(format!("acp-{}.jsonl", role.id()));
            result.stderr_log = job.logs_dir.join(format!("acp-{}.stderr.log", role.id()));
            if result.cancelled {
                result.cancelled_by = cancel_source.take();
                if result.cancelled_by.is_some() {
                    result.error = Some(match result.cancelled_by.as_deref() {
                        Some("pm") => "PM 通过控制接口停止了执行".to_string(),
                        Some("user") => "用户停止了执行".to_string(),
                        _ => "执行已被停止".to_string(),
                    });
                }
            }
            // 刷新共享快照里的用量等状态。
            {
                let Ok(mut guard) = shared.lock() else {
                    bail!("共享状态锁异常");
                };
                guard.conn = Some(live.conn.clone());
                guard.snapshot.session_id = Some(live.session_id.clone());
                guard.snapshot.usage = live.usage.clone();
            }
            set_status(shared, events, task_id, role, "idle", None);
            Ok(result)
        }
        Err(err) => {
            set_status(
                shared,
                events,
                task_id,
                role,
                "error",
                Some(format!("{err:#}")),
            );
            let result = AgentRunResult {
                stage: job.stage.clone(),
                kind: job.role,
                exit_code: None,
                cancelled: cancel_source.is_some(),
                cancelled_by: cancel_source.take(),
                session_id: Some(live.session_id.clone()),
                final_text: String::new(),
                error: Some(format!("{err:#}")),
                error_kind: None,
                stdout_log: job.logs_dir.join(format!("acp-{}.jsonl", role.id())),
                stderr_log: job.logs_dir.join(format!("acp-{}.stderr.log", role.id())),
                duration,
                event_count: 0,
                usage: ContextUsage::default(),
            };
            Ok(result)
        }
    };
    scenario
}

fn cancelled_result(
    job: &PromptJob,
    source: &str,
    started: Instant,
    session_id: Option<String>,
) -> AgentRunResult {
    AgentRunResult {
        stage: job.stage.clone(),
        kind: job.role,
        exit_code: None,
        cancelled: true,
        cancelled_by: Some(source.to_string()),
        session_id,
        final_text: String::new(),
        error: Some(match source {
            "pm" => "PM 通过控制接口停止了执行".to_string(),
            "user" => "用户停止了执行".to_string(),
            _ => "执行已被停止".to_string(),
        }),
        error_kind: None,
        stdout_log: job.logs_dir.join(format!("acp-{}.jsonl", job.role.id())),
        stderr_log: job
            .logs_dir
            .join(format!("acp-{}.stderr.log", job.role.id())),
        duration: started.elapsed(),
        event_count: 0,
        usage: ContextUsage::default(),
    }
}

struct PromptOutcome {
    final_text: String,
    cancelled: bool,
    error: Option<String>,
    error_kind: Option<AgentErrorKind>,
    usage: ContextUsage,
    event_count: usize,
}

impl PromptOutcome {
    fn result(self, stage: String, kind: AgentKind, duration: Duration) -> AgentRunResult {
        AgentRunResult {
            stage,
            kind,
            exit_code: None,
            cancelled: self.cancelled,
            cancelled_by: None,
            session_id: None,
            final_text: self.final_text.trim().to_string(),
            error: self.error,
            error_kind: self.error_kind,
            stdout_log: PathBuf::new(),
            stderr_log: PathBuf::new(),
            duration,
            event_count: self.event_count,
            usage: self.usage,
        }
    }
}

async fn ensure_live(
    live: &mut Option<Live>,
    job: &PromptJob,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> Result<()> {
    // 切换 CLI / agent 时换会话。
    if let Some(existing) = live.as_ref() {
        if existing.cli != job.cli {
            if let Some(old) = live.take() {
                old.shutdown().await;
            }
            set_status(shared, events, task_id, role, "connecting", None);
        }
    }
    // state 里明确清空了会话 ID（换新会话）：轮换。
    if let Some(existing) = live.as_ref() {
        let cleared = job
            .state_session_id
            .as_deref()
            .map(str::trim)
            .map(str::is_empty)
            .unwrap_or(true);
        // PM 初始占位 ID 不为空；只有显式清空（None/空串）才轮换。
        if cleared && existing.cli == job.cli && role != AgentKind::Pm {
            if let Some(old) = live.take() {
                old.shutdown().await;
            }
        }
    }
    // 在启动新会话之前抓取已保存的思考等级：session/new 的默认值/应用模型的
    // 落盘都不能覆盖用户之前选好的等级。
    let saved_meta = read_session_meta(&job.task_dir, role);
    if live.is_none() {
        let started = start_live(job, shared, events, task_id, role).await?;
        *live = Some(started);
        set_status(shared, events, task_id, role, "running", None);
    }
    let live_ref = live.as_mut().unwrap();
    apply_model_if_needed(live_ref, job, shared, events, task_id, role).await;
    restore_session_preferences(live_ref, saved_meta.as_ref(), shared, events, task_id, role).await;
    apply_pending_selection(live_ref, saved_meta.as_ref(), shared, events, task_id, role).await;
    apply_bypass_mode(live_ref, shared, events, task_id, role).await;
    persist_live_meta(live_ref);
    if !live_ref.brief_delivered && !job.brief.trim().is_empty() && !live_ref.brief_is_system {
        // 非 systemPrompt 会话：角色规则并入本条 prompt（会话首条消息）一起发送，
        // 不再单独发一轮「只回已了解」的确认轮——独立轮会被不守约的 agent 拿去开工（抢跑）。
        live_ref.pending_brief = Some(job.brief.clone());
    }
    if live_ref.last_brief.is_empty() {
        live_ref.last_brief = job.brief.clone();
    }
    sync_shared(shared, live_ref, true);
    Ok(())
}

impl Live {
    fn init_placeholder(
        conn: Connection,
        incoming: mpsc::UnboundedReceiver<Incoming>,
        cli: CliKind,
        role: AgentKind,
    ) -> Self {
        Self {
            conn,
            incoming,
            session_id: String::new(),
            cli,
            caps: Caps::default(),
            commands: Vec::new(),
            commands_known: false,
            config_options: Vec::new(),
            dialect_memory: DialectConfigMemory::default(),
            modes: Vec::new(),
            current_mode: None,
            usage: None,
            brief_delivered: false,
            brief_is_system: false,
            model_via_set_model: false,
            applied_model: None,
            pending_brief: None,
            replaying: false,
            agent_info: None,
            capabilities_raw: None,
            task_dir: PathBuf::new(),
            role,
            last_brief: String::new(),
        }
    }
}

async fn start_live(
    job: &PromptJob,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> Result<Live> {
    let (resolved, args) = resolve_acp_command(&job.agent_cfg, job.cli)?;
    job.reporter.info_agent(
        role.id(),
        &format!(
            "启动 {} ACP agent（{}）",
            role.label(),
            command::describe(&resolved, &args)
        ),
    );
    let log_path = job.logs_dir.join(format!("acp-{}.jsonl", role.id()));
    let stderr_path = job.logs_dir.join(format!("acp-{}.stderr.log", role.id()));
    let cwd = match role {
        AgentKind::Pm => job.task_dir.clone(),
        AgentKind::Dev | AgentKind::Test => job.work_dir.clone(),
    };
    std::fs::create_dir_all(&cwd).ok();
    let handle = Connection::spawn(&resolved, &args, &cwd, &log_path, &stderr_path).await?;
    let mut live = Live::init_placeholder(handle.conn, handle.incoming, job.cli, role);
    live.task_dir = job.task_dir.clone();
    shared
        .lock()
        .map(|mut g| g.conn = Some(live.conn.clone()))
        .ok();
    set_status(shared, events, task_id, role, "connecting", None);

    let init_params = json!({
        "protocolVersion": 1,
        "clientCapabilities": {
            "session": { "compaction": {} }
        },
        "clientInfo": {
            "name": "simple-ai-team",
            "title": "AI Team",
            "version": env!("CARGO_PKG_VERSION")
        }
    });
    let (init, _notes) = request_pump(
        &live.conn,
        &mut live.incoming,
        "initialize",
        init_params,
        Duration::from_secs(60),
    )
    .await
    .map_err(|err| anyhow!("ACP initialize 失败：{}", err.describe()))?;
    live.caps = Caps::from_init(&init);
    live.agent_info = init.get("agentInfo").cloned();
    live.capabilities_raw = init.get("agentCapabilities").cloned();
    job.reporter.info_agent(
        role.id(),
        &format!(
            "{} ACP 已连接：{}（load={} resume={} systemPrompt={}）",
            role.label(),
            init.get("agentInfo")
                .and_then(|info| info.get("title").or_else(|| info.get("name")))
                .and_then(Value::as_str)
                .unwrap_or("agent"),
            live.caps.load_session,
            live.caps.resume,
            live.caps.system_prompt
        ),
    );

    let cwd_text = cwd.display().to_string();
    let mut resumed = false;
    if let Some(old_id) = job
        .state_session_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != format!("{}-pm", job.task_id))
    {
        if live.caps.resume {
            let mut params = session_lifecycle_params(&live.caps, &job.brief, &cwd_text);
            params["sessionId"] = json!(old_id);
            match request_pump(
                &live.conn,
                &mut live.incoming,
                "session/resume",
                params,
                Duration::from_secs(60),
            )
            .await
            {
                Ok((res, notes)) => {
                    live.session_id = old_id.to_string();
                    live.brief_delivered = true;
                    live.brief_is_system = live.caps.system_prompt;
                    apply_session_response(&mut live, &res);
                    for note in notes {
                        handle_incoming_quiet(&mut live, note);
                    }
                    resumed = true;
                }
                Err(err) => {
                    job.reporter.warn_agent(
                        role.id(),
                        &format!(
                            "恢复 {} 会话 {old_id} 失败，将新建会话：{}",
                            role.label(),
                            err.describe()
                        ),
                    );
                }
            }
        } else if live.caps.load_session {
            live.replaying = true;
            let mut params = session_lifecycle_params(&live.caps, &job.brief, &cwd_text);
            params["sessionId"] = json!(old_id);
            match request_pump(
                &live.conn,
                &mut live.incoming,
                "session/load",
                params,
                Duration::from_secs(120),
            )
            .await
            {
                Ok((res, _replayed)) => {
                    live.replaying = false;
                    live.session_id = old_id.to_string();
                    live.brief_delivered = true;
                    live.brief_is_system = live.caps.system_prompt;
                    apply_session_response(&mut live, &res);
                    resumed = true;
                }
                Err(err) => {
                    live.replaying = false;
                    job.reporter.warn_agent(
                        role.id(),
                        &format!(
                            "加载 {} 会话 {old_id} 失败，将新建会话：{}",
                            role.label(),
                            err.describe()
                        ),
                    );
                }
            }
        }
    }

    if !resumed {
        let brief_system = live.caps.system_prompt && !job.brief.trim().is_empty();
        let mut params = session_lifecycle_params(&live.caps, &job.brief, &cwd_text);
        if !brief_system {
            // 不支持 systemPrompt 的 agent（如 pi-acp）：brief 走新建会话后的首条内部消息。
            params.as_object_mut().map(|obj| obj.remove("systemPrompt"));
        }
        let (res, notes) = request_pump(
            &live.conn,
            &mut live.incoming,
            "session/new",
            params,
            Duration::from_secs(120),
        )
        .await
        .map_err(|err| anyhow!("ACP session/new 失败：{}", err.describe()))?;
        let session_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .context("ACP session/new 未返回 sessionId")?;
        live.session_id = session_id;
        live.brief_is_system = brief_system;
        live.brief_delivered = brief_system;
        apply_session_response(&mut live, &res);
        for note in notes {
            handle_incoming_quiet(&mut live, note);
        }
        append_record(
            &job.task_dir,
            role,
            &json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "session_start",
                "source": job.source,
                "sessionId": live.session_id,
                "cli": job.cli.label(),
                "briefMode": if brief_system { "systemPrompt" } else { "firstPrompt" },
            }),
        );
        emit(
            events,
            task_id,
            role,
            "entry",
            json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "session_start",
                "sessionId": live.session_id,
                "cli": job.cli.label(),
            }),
        );
    } else {
        append_record(
            &job.task_dir,
            role,
            &json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "session_resumed",
                "sessionId": live.session_id,
                "cli": job.cli.label(),
            }),
        );
    }

    live.last_brief = job.brief.clone();
    sync_shared(shared, &live, true);
    Ok(live)
}

fn session_lifecycle_params(caps: &Caps, brief: &str, cwd: &str) -> Value {
    let mut params = json!({ "cwd": cwd, "mcpServers": [] });
    if caps.system_prompt && !brief.trim().is_empty() {
        params["systemPrompt"] = json!({
            "mode": "append",
            "content": [{ "type": "text", "text": brief }]
        });
    }
    params
}

fn is_model_config_option(opt: &Value) -> bool {
    opt.get("category").and_then(Value::as_str) == Some("model")
        || opt.get("id").and_then(Value::as_str) == Some("model")
}

fn is_mode_config_option(opt: &Value) -> bool {
    let id = opt
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let category = opt
        .get("category")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    id == "mode" || category == "mode"
}

/// 把 codebuddy 等 agent 返回的 `models.availableModels` 合成一个 model 配置项，
/// 让前端会话窗口与原生的 `configOptions` 模型下拉走同一套字段。
fn synthesize_model_option(models: &Value) -> Option<Value> {
    let list = models
        .get("availableModels")
        .and_then(Value::as_array)
        .or_else(|| models.as_array())?;
    let options: Vec<Value> = list
        .iter()
        .filter_map(|item| {
            let id = item
                .get("modelId")
                .or_else(|| item.get("value"))
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| id.to_string());
            Some(json!({
                "value": id,
                "name": name,
                "description": item.get("description").cloned().unwrap_or(Value::Null),
            }))
        })
        .collect();
    if options.is_empty() {
        return None;
    }
    let current = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .or_else(|| {
            list.iter()
                .find(|item| item.get("selected").and_then(Value::as_bool) == Some(true))
                .and_then(|item| {
                    item.get("modelId")
                        .or_else(|| item.get("value"))
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                })
        });
    Some(json!({
        "type": "select",
        "id": "model",
        "category": "model",
        "name": "Model",
        "currentValue": current,
        "options": options,
    }))
}

/// 从 ACP 响应 / session/update 取命令列表（字段名为 availableCommands，兼容 snake_case）。
fn session_available_commands(value: &Value) -> Option<Vec<Value>> {
    value
        .get("availableCommands")
        .or_else(|| value.get("available_commands"))
        .and_then(Value::as_array)
        .cloned()
}

/// 一条通知若是 `available_commands_update`，返回其命令列表（空列表也算已知）。
fn available_commands_from_note(note: &Incoming) -> Option<Vec<Value>> {
    let Incoming::Notification { method, params } = note;
    if method != "session/update" {
        return None;
    }
    let update = params.get("update")?;
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("available_commands_update") {
        return None;
    }
    Some(session_available_commands(update).unwrap_or_default())
}

/// 探测会话能力时，`session/new` 的响应先回来、`available_commands_update` 通知随后才到
/// （pi-acp 用 `setTimeout(..., 0)` 异步发送）。这里在响应之后短暂等待通知，避免把
/// 「还没收到命令」记成「agent 没有命令」，让斜杠命令面板在重启/空闲后也能恢复。
async fn wait_available_commands(
    incoming: &mut mpsc::UnboundedReceiver<Incoming>,
    timeout: Duration,
) -> Option<Vec<Value>> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, incoming.recv()).await {
            Ok(Some(note)) => {
                if let Some(commands) = available_commands_from_note(&note) {
                    return Some(commands);
                }
            }
            _ => return None,
        }
    }
}

fn apply_session_response(live: &mut Live, res: &Value) {
    let has_config_options = res.get("configOptions").is_some();
    // ACP 规范里命令走 available_commands_update 通知；个别适配器会直接放进 session/new
    // 的响应，兼容读取，避免只依赖通知。
    if let Some(commands) = session_available_commands(res) {
        live.commands = dialect::normalize_commands(live.cli, commands);
        live.commands_known = true;
    }
    let mut options = res
        .get("configOptions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let native_model = options.iter().any(is_model_config_option);
    let mut synthesized = false;
    if !native_model {
        if let Some(models) = res.get("models") {
            if let Some(synth) = synthesize_model_option(models) {
                options.push(synth);
                synthesized = true;
            }
        }
    }
    if has_config_options || synthesized {
        dialect::reset_config_memory(&mut live.dialect_memory);
        dialect::adjust_config_options(live.cli, &mut options, &mut live.dialect_memory);
        live.config_options = options;
    }
    if native_model {
        live.model_via_set_model = false;
    } else if synthesized {
        live.model_via_set_model = true;
    }
    if let Some(modes) = res.get("modes") {
        if let Some(available) = modes.get("availableModes").and_then(Value::as_array) {
            live.modes = available.clone();
        }
        if let Some(current) = modes.get("currentModeId").and_then(Value::as_str) {
            live.current_mode = Some(current.to_string());
        }
    }
}

impl Caps {
    fn from_init(init: &Value) -> Self {
        let caps = init.get("agentCapabilities");
        let session_caps = caps.and_then(|c| c.get("sessionCapabilities"));
        Caps {
            load_session: caps
                .and_then(|c| c.get("loadSession"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            resume: session_caps
                .map(|s| s.get("resume").map(|v| !v.is_null()).unwrap_or(false))
                .unwrap_or(false),
            system_prompt: session_caps
                .map(|s| s.get("systemPrompt").map(|v| !v.is_null()).unwrap_or(false))
                .unwrap_or(false),
        }
    }
}

/// ACP `session/new` 暴露的模型可选项（`configOptions` 的 model 项或 `models.availableModels`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpModelOption {
    pub id: String,
    pub context: Option<String>,
    pub thinking: Option<bool>,
    pub images: Option<bool>,
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_token_window(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let m = tokens as f64 / 1_000_000.0;
        if (m.fract()).abs() < f64::EPSILON {
            format!("{}M", m as u64)
        } else {
            format!("{m:.1}M")
        }
    } else if tokens >= 1_000 {
        let k = tokens as f64 / 1_000.0;
        if (k.fract()).abs() < f64::EPSILON {
            format!("{}K", k as u64)
        } else {
            format!("{k:.1}K")
        }
    } else {
        tokens.to_string()
    }
}

/// 从 `session/new` 返回体解析模型选项。优先 `configOptions` 中 `category=model` /
/// `id=model` 的 select；没有时读 `models.availableModels`（codebuddy 等）。
fn parse_session_models(res: &Value) -> Vec<AcpModelOption> {
    let mut out = Vec::new();
    if let Some(options) = res.get("configOptions").and_then(Value::as_array) {
        for opt in options {
            if !is_model_config_option(opt) {
                continue;
            }
            let Some(items) = opt.get("options").and_then(Value::as_array) else {
                continue;
            };
            for item in items {
                let Some(id) = item
                    .get("value")
                    .or_else(|| item.get("modelId"))
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                out.push(AcpModelOption {
                    id: id.to_string(),
                    context: text_field(item, "context"),
                    thinking: item.get("thinking").and_then(Value::as_bool),
                    images: item.get("images").and_then(Value::as_bool),
                });
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    let Some(models) = res.get("models") else {
        return out;
    };
    let Some(list) = models
        .get("availableModels")
        .and_then(Value::as_array)
        .or_else(|| models.as_array())
    else {
        return out;
    };
    for item in list {
        let Some(id) = item
            .get("modelId")
            .or_else(|| item.get("value"))
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let meta = item.get("_meta").or_else(|| item.get("meta"));
        out.push(AcpModelOption {
            id: id.to_string(),
            context: meta
                .and_then(|m| m.get("maxInputTokens"))
                .and_then(Value::as_u64)
                .map(format_token_window),
            thinking: meta
                .and_then(|m| m.get("supportsReasoning"))
                .and_then(Value::as_bool),
            images: meta
                .and_then(|m| m.get("supportsImages"))
                .and_then(Value::as_bool),
        });
    }
    out
}

async fn acp_request_once(
    conn: &Connection,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value> {
    let rx = conn.request_raw(method, params);
    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(Ok(value))) => Ok(value),
        Ok(Ok(Err(err))) => bail!("{method} 失败：{}", err.describe()),
        Ok(Err(_)) => bail!("{method} 连接已关闭"),
        Err(_) => bail!("{method} 超时（{} 秒）", timeout.as_secs()),
    }
}

/// 首次打开角色会话时探测 ACP 会话能力（initialize + session/new + 应用角色模型），
/// 不发送 prompt、不调用模型。用于测试角色尚未跑过、没有任何 transcript/日志的场景。
pub async fn probe_session_capabilities(
    loaded: &LoadedConfig,
    ws: &TaskWorkspace,
    state: &TaskState,
    kind: AgentKind,
) -> Result<PersistedSessionMeta> {
    let role = role_for(kind);
    // 测试角色的绑定与覆盖只看自己的字段：未跑过测试时 test_cli/test_model 都是
    // None，session_agent_cfg 会回落到设置里「测试」的值（未单独配置时它本来就
    // 跟随开发）。这里不能拿 dev 的绑定/覆盖来顶——测试单独配置过模型时，
    // 开发的会话级覆盖会把它顶掉，与实际派发（agent_cfg）的口径不一致。
    let (bound_cli, model) = match kind {
        AgentKind::Test => (state.test_cli, state.test_model.clone()),
        AgentKind::Pm => (state.pm_cli, state.pm_model.clone()),
        AgentKind::Dev => (state.dev_cli, state.dev_model.clone()),
    };
    let agent_cfg = session_agent_cfg(loaded, bound_cli, model.as_ref(), role);
    let cli = agent_cfg.cli_kind(default_cli(kind));
    let (resolved, args) = resolve_acp_command(&agent_cfg, cli)?;
    let cwd = match kind {
        AgentKind::Pm => ws.root.clone(),
        AgentKind::Dev | AgentKind::Test => ws.code_dir(),
    };
    std::fs::create_dir_all(&cwd).ok();
    static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = format!("{}-{seq}", std::process::id());
    let log = std::env::temp_dir().join(format!("ai-team-acp-meta-{stamp}.jsonl"));
    let stderr_log = std::env::temp_dir().join(format!("ai-team-acp-meta-{stamp}.stderr.log"));
    let ConnectionHandle { conn, mut incoming } =
        Connection::spawn(&resolved, &args, &cwd, &log, &stderr_log).await?;
    let cwd_str = cwd.to_string_lossy().to_string();
    let outcome = async {
        let init_params = json!({
            "protocolVersion": 1,
            "clientCapabilities": { "session": { "compaction": {} } },
            "clientInfo": {
                "name": "simple-ai-team",
                "title": "AI Team",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        let init =
            acp_request_once(&conn, "initialize", init_params, Duration::from_secs(30)).await?;
        let mut res = acp_request_once(
            &conn,
            "session/new",
            json!({ "cwd": cwd_str, "mcpServers": [] }),
            Duration::from_secs(90),
        )
        .await?;
        let session_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mut options = res
            .get("configOptions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let native_model = options.iter().any(is_model_config_option);
        if !native_model
            && let Some(models) = res.get("models")
            && let Some(synth) = synthesize_model_option(models)
        {
            options.push(synth);
        }
        let wanted_model = model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if !session_id.is_empty()
            && let Some(wanted) = wanted_model
        {
            let current = options
                .iter()
                .find(|opt| is_model_config_option(opt))
                .and_then(|opt| opt.get("currentValue").and_then(Value::as_str));
            let known = options
                .iter()
                .find(|opt| is_model_config_option(opt))
                .and_then(|opt| opt.get("options").and_then(Value::as_array))
                .map(|list| {
                    list.iter()
                        .any(|item| item.get("value").and_then(Value::as_str) == Some(wanted))
                })
                .unwrap_or(false);
            if current != Some(wanted) && known {
                if let Ok(updated) = acp_request_once(
                    &conn,
                    "session/set_config_option",
                    json!({
                        "sessionId": session_id,
                        "configId": "model",
                        "value": wanted,
                    }),
                    Duration::from_secs(30),
                )
                .await
                {
                    if let Some(list) = updated.get("configOptions").and_then(Value::as_array) {
                        options = list.clone();
                    } else if let Some(opt) =
                        options.iter_mut().find(|opt| is_model_config_option(opt))
                    {
                        opt["currentValue"] = json!(wanted);
                    }
                    res = updated;
                }
            }
        }
        let mut dialect_memory = DialectConfigMemory::default();
        dialect::adjust_config_options(cli, &mut options, &mut dialect_memory);
        let mut modes = Vec::new();
        let mut current_mode = None;
        if let Some(block) = res.get("modes") {
            if let Some(available) = block.get("availableModes").and_then(Value::as_array) {
                modes = available.clone();
            }
            if let Some(current) = block.get("currentModeId").and_then(Value::as_str) {
                current_mode = Some(current.to_string());
            }
        }
        let mut commands =
            dialect::normalize_commands(cli, session_available_commands(&res).unwrap_or_default());
        if commands.is_empty() {
            // pi-acp 等适配器在 session/new 响应之后才异步发 available_commands_update。
            if let Some(found) =
                wait_available_commands(&mut incoming, Duration::from_secs(2)).await
            {
                commands = dialect::normalize_commands(cli, found);
            }
        }
        let mut meta = PersistedSessionMeta {
            cli: Some(cli),
            dialect_memory,
            config_options: options,
            modes,
            current_mode,
            commands,
            commands_known: true,
            agent_info: init.get("agentInfo").cloned(),
            capabilities: init.get("agentCapabilities").cloned(),
            thinking_level: None,
            pending: None,
            updated_at: timestamp(),
        };
        // 与已连接会话保持同一套同步规则：思考等级优先取 config option，并回填 mode。
        if let Some(option) = meta
            .config_options
            .iter()
            .find(|opt| is_thinking_config_option(opt))
            && let Some(level) = option.get("currentValue").and_then(Value::as_str)
        {
            meta.thinking_level = Some(level.to_string());
            let mode_known = meta
                .modes
                .iter()
                .any(|mode| mode.get("id").and_then(Value::as_str) == Some(level));
            if mode_known || is_thinking_modes(&meta.modes) {
                meta.current_mode = Some(level.to_string());
            }
        } else if is_thinking_modes(&meta.modes)
            && let Some(level) = meta.current_mode.clone()
        {
            meta.thinking_level = Some(level.clone());
            if let Some(option) = meta
                .config_options
                .iter_mut()
                .find(|opt| is_thinking_config_option(opt))
            {
                option["currentValue"] = json!(level);
            }
        }
        Ok::<_, anyhow::Error>(meta)
    }
    .await;
    conn.shutdown().await;
    let _ = std::fs::remove_file(&log);
    let _ = std::fs::remove_file(&stderr_log);
    outcome
}

/// 模型列表用：启动 ACP agent 完成 `initialize` + `session/new`，从返回的
/// `configOptions` / `models` 中读取可用模型（不调用模型）。
pub async fn probe_acp_models(
    agent: &AgentConfig,
    cli: CliKind,
    cwd: &Path,
) -> Result<Vec<AcpModelOption>> {
    let (resolved, args) = resolve_acp_command(agent, cli)?;
    static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = format!("{}-{seq}", std::process::id());
    let log = std::env::temp_dir().join(format!("ai-team-acp-models-{stamp}.jsonl"));
    let stderr_log = std::env::temp_dir().join(format!("ai-team-acp-models-{stamp}.stderr.log"));
    let handle = Connection::spawn(&resolved, &args, cwd, &log, &stderr_log).await?;
    let cwd_str = cwd.to_string_lossy().to_string();
    let outcome = async {
        let init_params = json!({
            "protocolVersion": 1,
            "clientCapabilities": { "session": { "compaction": {} } },
            "clientInfo": {
                "name": "simple-ai-team",
                "title": "AI Team",
                "version": env!("CARGO_PKG_VERSION")
            }
        });
        acp_request_once(
            &handle.conn,
            "initialize",
            init_params,
            Duration::from_secs(30),
        )
        .await?;
        let res = acp_request_once(
            &handle.conn,
            "session/new",
            json!({ "cwd": cwd_str, "mcpServers": [] }),
            Duration::from_secs(90),
        )
        .await?;
        let models = parse_session_models(&res);
        if models.is_empty() {
            bail!(
                "{} 的 ACP 会话未返回模型列表（session/new 缺少 configOptions.model 与 models）",
                cli.label()
            );
        }
        Ok(models)
    }
    .await;
    handle.conn.shutdown().await;
    let _ = std::fs::remove_file(&log);
    let _ = std::fs::remove_file(&stderr_log);
    outcome
}

/// 环境自检用：启动 ACP agent 并完成 initialize（不调用模型、不建会话）。
pub async fn probe_acp_agent(agent: &AgentConfig, cli: CliKind, cwd: &Path) -> Result<String> {
    let (resolved, args) = resolve_acp_command(agent, cli)?;
    let stamp = std::process::id();
    let log = std::env::temp_dir().join(format!("ai-team-acp-probe-{stamp}.jsonl"));
    let stderr_log = std::env::temp_dir().join(format!("ai-team-acp-probe-{stamp}.stderr.log"));
    let handle = Connection::spawn(&resolved, &args, cwd, &log, &stderr_log).await?;
    let params = json!({
        "protocolVersion": 1,
        "clientCapabilities": { "session": { "compaction": {} } },
        "clientInfo": { "name": "simple-ai-team", "title": "AI Team", "version": env!("CARGO_PKG_VERSION") }
    });
    let rx = handle.conn.request_raw("initialize", params);
    let response = match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(Ok(value))) => value,
        Ok(Ok(Err(err))) => {
            handle.conn.shutdown().await;
            bail!("initialize 失败：{}", err.describe());
        }
        Ok(Err(_)) => {
            handle.conn.shutdown().await;
            bail!("initialize 连接已关闭");
        }
        Err(_) => {
            handle.conn.shutdown().await;
            bail!("initialize 超时（30 秒）");
        }
    };
    handle.conn.shutdown().await;
    let _ = std::fs::remove_file(&log);
    let _ = std::fs::remove_file(&stderr_log);
    let version = response
        .get("protocolVersion")
        .map(Value::to_string)
        .unwrap_or_else(|| "?".to_string());
    let info = response
        .get("agentInfo")
        .and_then(|info| {
            info.get("title")
                .or_else(|| info.get("name"))
                .and_then(Value::as_str)
        })
        .unwrap_or("ACP agent");
    Ok(format!("ACP v{version} · {info}"))
}

/// 本机 pi ACP 适配器的本地构建。pi 没有内置 ACP 服务端，必须经适配器接入；
/// 本地构建存在时优先于 PATH 上的 `pi-acp`，避免误用 npm 全局安装的旧版。
/// 换机/CI 若没有该目录，则回落到 PATH 上的 `pi-acp`（与历史行为一致）。
const LOCAL_PI_ACP_DIST: &str = "D:/project/pi-acp/dist/index.js";

fn default_pi_acp_command() -> CommandSpec {
    if std::path::Path::new(LOCAL_PI_ACP_DIST).is_file() {
        CommandSpec::Many(vec!["node".to_string(), LOCAL_PI_ACP_DIST.to_string()])
    } else {
        CommandSpec::Single("pi-acp".to_string())
    }
}

fn resolve_acp_command(
    agent: &AgentConfig,
    cli: CliKind,
) -> Result<(ResolvedCommand, Vec<String>)> {
    let mut cfg = agent.clone();
    // 只取属于当前 CLI 的启动命令覆盖；配置里留给别的 CLI 的命令（例如切了 CLI
    // 后遗留的 pi-acp 适配器路径）一律不采用，回到当前 CLI 的预设/自动探测。
    cfg.command = agent.command_for(cli).cloned();
    cfg.command_cli = cfg.command.as_ref().map(|_| cli);
    // 旧配置常把 command 写成 CLI 本体（"pi" / "codebuddy"）：那不是 ACP 适配器，
    // 照原样启动会跑成无头/交互 CLI、握手必失败。这种情况仍按 CLI 预设补齐
    // （pi → pi-acp；codebuddy → --acp；opencode → acp），命令行里多写的参数保留。
    let mut passthrough: Vec<String> = Vec::new();
    if let Some(spec) = cfg.command.as_ref() {
        let parts = spec.parts();
        if parts
            .first()
            .is_some_and(|head| CliKind::from_program(head.trim()).is_some())
        {
            cfg.command = None;
            cfg.command_cli = None;
            passthrough = parts[1..].to_vec();
        }
    }
    let explicit = cfg.command.is_some();
    if !explicit && matches!(cli, CliKind::Pi) {
        // pi 没有内置 ACP 服务端，必须经 pi-acp 适配器接入；本地构建优先。
        cfg.command = Some(default_pi_acp_command());
    }
    let resolved = command::resolve(&cfg, cli)?;
    let mut args = Vec::new();
    if !explicit {
        for arg in dialect::for_cli(cli).preset_args() {
            if !passthrough.iter().any(|a| a == arg) {
                args.push((*arg).to_string());
            }
        }
    }
    args.extend(passthrough);
    args.extend(agent.extra_args.iter().cloned());
    Ok((resolved, args))
}

/// doctor 用：返回实际会启动的 ACP 命令（含 CLI 预设补齐后的适配器与参数）。
pub(crate) fn acp_command_preview(agent: &AgentConfig, cli: CliKind) -> Result<String> {
    let (resolved, args) = resolve_acp_command(agent, cli)?;
    Ok(command::describe(&resolved, &args))
}

async fn apply_model_if_needed(
    live: &mut Live,
    job: &PromptJob,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let Some(model) = job
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    else {
        return;
    };
    if live.applied_model.as_deref() == Some(model) {
        return;
    }
    let model_options = live
        .config_options
        .iter()
        .find(|opt| opt.get("id").and_then(Value::as_str) == Some("model"));
    if let Some(opt) = model_options {
        let known = opt
            .get("options")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .any(|item| item.get("value").and_then(Value::as_str) == Some(model))
            })
            .unwrap_or(false);
        if known {
            match apply_config_option(live, "model", json!(model), shared, events, task_id, role)
                .await
            {
                Ok(_) => live.applied_model = Some(model.to_string()),
                Err(err) => job.reporter.warn_agent(
                    role.id(),
                    &format!("设置 {} 模型 {model} 失败：{err:#}", role.label()),
                ),
            }
        } else {
            job.reporter.warn_agent(
                role.id(),
                &format!(
                    "模型 {model} 不在 {} ACP 可选列表中，使用 agent 当前模型",
                    role.label()
                ),
            );
            live.applied_model = Some(model.to_string());
        }
    }
}

async fn apply_config_option(
    live: &mut Live,
    config_id: &str,
    value: Value,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> Result<Value> {
    if config_id == "model" && live.model_via_set_model {
        let model_id = value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string());
        let params = json!({
            "sessionId": live.session_id,
            "modelId": model_id,
        });
        let (res, notes) = request_pump(
            &live.conn,
            &mut live.incoming,
            "session/set_model",
            params,
            Duration::from_secs(30),
        )
        .await
        .map_err(|err| anyhow!("session/set_model 失败：{}", err.describe()))?;
        for note in notes {
            handle_incoming_quiet(live, note);
        }
        if let Some(opt) = live
            .config_options
            .iter_mut()
            .find(|opt| is_model_config_option(opt))
        {
            opt["currentValue"] = json!(model_id);
        }
        // 模型变了，按新模型的 effortOptions 重算思考等级菜单（从记住的原始选项集合）。
        adjust_live_config_options(live, false);
        sync_thinking_views(live);
        persist_live_meta(live);
        clear_pending_selection(shared, &live.task_dir, live.role);
        sync_shared(shared, live, true);
        let updated = config_payload(live, &res);
        emit(events, task_id, role, "config", updated.clone());
        return Ok(updated);
    }
    let params = json!({
        "sessionId": live.session_id,
        "configId": config_id,
        "value": value,
    });
    let (res, notes) = request_pump(
        &live.conn,
        &mut live.incoming,
        "session/set_config_option",
        params,
        Duration::from_secs(30),
    )
    .await
    .map_err(|err| anyhow!("session/set_config_option 失败：{}", err.describe()))?;
    for note in notes {
        handle_incoming_quiet(live, note);
    }
    if let Some(options) = res.get("configOptions").and_then(Value::as_array).cloned() {
        live.config_options = options;
        adjust_live_config_options(live, true);
    } else {
        if let Some(option) = live
            .config_options
            .iter_mut()
            .find(|opt| opt.get("id").and_then(Value::as_str) == Some(config_id))
        {
            option["currentValue"] = value.clone();
        }
        // 响应没带 configOptions 时也要重算（如切换了模型但只有 currentValue 变化）。
        adjust_live_config_options(live, false);
    }
    sync_thinking_views(live);
    persist_live_meta(live);
    clear_pending_selection(shared, &live.task_dir, live.role);
    sync_shared(shared, live, true);
    let updated = config_payload(live, &res);
    emit(events, task_id, role, "config", updated.clone());
    Ok(updated)
}

fn config_payload(live: &Live, raw_result: &Value) -> Value {
    json!({
        "configOptions": live.config_options.clone(),
        "modes": live.modes.clone(),
        "currentModeId": live.current_mode.clone(),
        "result": raw_result,
    })
}

fn reapply_pending_selection(meta: &mut PersistedSessionMeta) {
    if let Some(pending) = meta.pending.clone() {
        let _ = update_meta_selection(
            meta,
            pending.config_id.as_deref(),
            pending.value.as_ref(),
            pending.mode_id.as_deref(),
        );
    }
}

fn is_actor_busy(shared: &Arc<Mutex<Shared>>) -> bool {
    shared
        .lock()
        .map(|guard| {
            matches!(guard.snapshot.status.as_str(), "running" | "connecting")
                || guard.snapshot.queued > 0
        })
        .unwrap_or(false)
}

/// 会话正在跑本轮时改配置/模式：不排队等本轮结束，直接落盘记成 pending，
/// 立即返回并更新快照；下一轮开始前由 `apply_pending_selection` 发给 agent 生效。
#[allow(clippy::too_many_arguments)]
fn queue_selection(
    task_dir: &Path,
    role: AgentKind,
    config_id: Option<&str>,
    value: Option<&Value>,
    mode_id: Option<&str>,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
) -> Result<Value> {
    let mut meta = read_session_meta(task_dir, role)
        .ok_or_else(|| anyhow!("会话尚未建立，也没有可用的会话配置记录"))?;
    let mut payload = update_meta_selection(&mut meta, config_id, value, mode_id)?;
    let pending = PendingSelection {
        config_id: config_id.map(str::to_string),
        value: value.cloned(),
        mode_id: mode_id.map(str::to_string),
    };
    meta.pending = Some(pending.clone());
    write_session_meta(task_dir, role, &meta);
    if let Ok(mut guard) = shared.lock() {
        guard.snapshot.config_options = meta.config_options.clone();
        guard.snapshot.modes = meta.modes.clone();
        guard.snapshot.current_mode = meta.current_mode.clone();
        guard.pending = Some(pending);
    }
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("pending".to_string(), json!(true));
        obj.insert("applied".to_string(), json!(false));
    }
    emit(events, task_id, role, "config", payload.clone());
    Ok(payload)
}

async fn apply_pending_selection(
    live: &mut Live,
    meta: Option<&PersistedSessionMeta>,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let Some(pending) = meta.and_then(|m| m.pending.clone()) else {
        return;
    };
    if let Some(config_id) = pending.config_id.as_deref() {
        let value = pending.value.clone().unwrap_or(Value::Null);
        let current = live
            .config_options
            .iter()
            .find(|opt| opt.get("id").and_then(Value::as_str) == Some(config_id))
            .and_then(|opt| opt.get("currentValue"))
            .cloned();
        let model_already = config_id == "model" && live.applied_model.as_deref() == value.as_str();
        if current.as_ref() != Some(&value) && !model_already {
            if let Err(err) =
                apply_config_option(live, config_id, value, shared, events, task_id, role).await
            {
                eprintln!("[ACP] 应用待生效配置 {config_id} 失败：{err:#}");
            }
        }
    }
    if let Some(mode_id) = pending.mode_id.as_deref()
        && live.current_mode.as_deref() != Some(mode_id)
        && let Err(err) = apply_mode(live, mode_id, shared, events, task_id, role).await
    {
        eprintln!("[ACP] 应用待生效模式 {mode_id} 失败：{err:#}");
    }
    clear_pending_selection(shared, &live.task_dir, live.role);
}

fn clear_pending_selection(shared: &Arc<Mutex<Shared>>, task_dir: &Path, role: AgentKind) {
    if let Some(mut meta) = read_session_meta(task_dir, role)
        && meta.pending.is_some()
    {
        meta.pending = None;
        write_session_meta(task_dir, role, &meta);
    }
    if let Ok(mut guard) = shared.lock() {
        guard.pending = None;
    }
}

fn update_idle_selection(
    task_dir: &Path,
    role: AgentKind,
    config_id: Option<&str>,
    value: Option<&Value>,
    mode_id: Option<&str>,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
) -> Result<Value> {
    let mut meta = read_session_meta(task_dir, role)
        .ok_or_else(|| anyhow!("会话尚未建立，也没有可用的会话配置记录"))?;
    let updated = update_meta_selection(&mut meta, config_id, value, mode_id)?;
    meta.pending = None;
    write_session_meta(task_dir, role, &meta);
    if let Ok(mut guard) = shared.lock() {
        guard.snapshot.config_options = meta.config_options.clone();
        guard.snapshot.modes = meta.modes.clone();
        guard.snapshot.current_mode = meta.current_mode.clone();
        guard.pending = None;
    }
    emit(events, task_id, role, "config", updated.clone());
    Ok(updated)
}

async fn apply_mode(
    live: &mut Live,
    mode_id: &str,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> Result<Value> {
    let params = json!({ "sessionId": live.session_id, "modeId": mode_id });
    let (res, notes) = request_pump(
        &live.conn,
        &mut live.incoming,
        "session/set_mode",
        params,
        Duration::from_secs(30),
    )
    .await
    .map_err(|err| anyhow!("session/set_mode 失败：{}", err.describe()))?;
    for note in notes {
        handle_incoming_quiet(live, note);
    }
    live.current_mode = Some(mode_id.to_string());
    // 部分 agent（如 codebuddy）同时用顶层 modes 与 configOptions 的 mode 项描述同一个权限模式，
    // 切换后同步两套视图，避免快照/落盘里出现「currentMode=bypassPermissions 但 mode 仍显示 plan」。
    if let Some(option) = live
        .config_options
        .iter_mut()
        .find(|opt| is_mode_config_option(opt))
        && option
            .get("options")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .any(|item| item.get("value").and_then(Value::as_str) == Some(mode_id))
            })
            .unwrap_or(false)
    {
        option["currentValue"] = json!(mode_id);
    }
    sync_thinking_views(live);
    persist_live_meta(live);
    clear_pending_selection(shared, &live.task_dir, live.role);
    sync_shared(shared, live, true);
    let updated = config_payload(live, &res);
    emit(events, task_id, role, "config", updated.clone());
    Ok(updated)
}

/// 发请求并同时收集途中到达的通知（不丢弃，按顺序处理）。
async fn request_pump(
    conn: &Connection,
    incoming: &mut mpsc::UnboundedReceiver<Incoming>,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<(Value, Vec<Incoming>), RpcError> {
    let rx = conn.request_raw(method, params);
    tokio::pin!(rx);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut notes = Vec::new();
    loop {
        tokio::select! {
            result = &mut rx => {
                return match result {
                    Ok(inner) => inner.map(|value| (value, notes)),
                    Err(_) => Err(RpcError::new(INTERNAL_CLOSED, "ACP agent 连接已关闭")),
                };
            }
            note = incoming.recv() => {
                match note {
                    Some(note) => notes.push(note),
                    None => return Err(RpcError::new(INTERNAL_CLOSED, "ACP agent 连接已关闭")),
                }
            }
            _ = &mut deadline => {
                return Err(RpcError::new(INTERNAL_TIMEOUT, format!("{method} 超时")));
            }
        }
    }
}

fn run_prompt_turn<'a>(
    live: &'a mut Live,
    shared: &'a Arc<Mutex<Shared>>,
    events: &'a broadcast::Sender<SessionEvent>,
    task_id: &'a str,
    role: AgentKind,
    prompt: &'a str,
    source: &'a str,
    stage: &'a str,
    template: &'a str,
    vars: &'a [(String, String)],
    cancel: Option<watch::Receiver<Option<String>>>,
    cancel_source: &'a mut Option<String>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<PromptOutcome>> + Send + 'a>> {
    Box::pin(async move {
        run_prompt_raw(
            live,
            shared,
            events,
            task_id,
            role,
            prompt,
            source,
            stage,
            template,
            vars,
            cancel,
            cancel_source,
        )
        .await
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_prompt_raw(
    live: &mut Live,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
    prompt: &str,
    source: &str,
    stage: &str,
    template: &str,
    vars: &[(String, String)],
    cancel: Option<watch::Receiver<Option<String>>>,
    cancel_source: &mut Option<String>,
) -> Result<PromptOutcome> {
    // 非 systemPrompt 会话的首条消息（或压缩后的第一条）：角色规则并入正式指令一起发。
    let pending_brief = live.pending_brief.take();
    let sent_prompt = match &pending_brief {
        Some(brief) => {
            // 规则已随首条消息发出：本轮起走正常 prompt，不再重复合并。
            live.brief_delivered = true;
            crate::prompts::render(
                crate::prompts::BRIEF_MERGED,
                &[("BRIEF", brief), ("PROMPT", prompt)],
            )
        }
        None => prompt.to_string(),
    };
    // 记录本轮用户/框架消息到 transcript；合并首发时，角色规则先落一条 brief 条目
    // （只写文件不推界面，界面上的「角色规则」步骤来自 turns.rs 对 brief 条目的映射）。
    if let Some(brief) = &pending_brief {
        let brief_entry = json!({
            "at": timestamp(),
            "role": role.id(),
            "type": "brief",
            "source": "system",
            "stage": "brief",
            "text": brief,
        });
        append_record(&live.task_dir, role, &brief_entry);
    }
    let user_entry = json!({
        "at": timestamp(),
        "role": role.id(),
        "type": "user",
        "source": source,
        "stage": stage,
        "text": prompt,
    });
    append_record(&live.task_dir, role, &user_entry);
    // 提示词注入记录（提示词页签的数据源）。
    let prompts_path = live.task_dir.join("logs").join("prompts.jsonl");
    let seq = std::fs::read_to_string(&prompts_path)
        .map(|raw| raw.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
        + 1;
    let record = crate::agent::PromptRecord {
        seq,
        at: timestamp(),
        role: role.id().to_string(),
        cli: match live.cli {
            CliKind::Pi => "pi".to_string(),
            CliKind::Codebuddy => "codebuddy".to_string(),
            CliKind::Opencode => "opencode".to_string(),
        },
        stage: stage.to_string(),
        template: if pending_brief.is_some() {
            format!("brief+{template}")
        } else {
            template.to_string()
        },
        chars: sent_prompt.chars().count(),
        vars: vars.to_vec(),
        prompt: sent_prompt.clone(),
    };
    if let Ok(line) = serde_json::to_string(&record)
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&prompts_path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{line}");
    }
    emit(events, task_id, role, "entry", user_entry);

    let mut ctx = TurnCtx {
        stage: stage.to_string(),
        source: source.to_string(),
        final_text: String::new(),
        agent_text: String::new(),
        thought_text: String::new(),
        current_agent_id: None,
        current_thought_id: None,
        tool_titles: HashMap::new(),
        usage: ContextUsage::default(),
        compaction_seen: false,
        update_count: 0,
    };
    let _ = &ctx.stage;

    let params = json!({
        "sessionId": live.session_id,
        "prompt": [{ "type": "text", "text": sent_prompt }]
    });
    let conn = live.conn.clone();
    let rx = conn.request_raw("session/prompt", params);
    tokio::pin!(rx);

    let mut cancel = cancel;
    let mut cancel_fired = false;
    let mut incoming = std::mem::replace(&mut live.incoming, mpsc::unbounded_channel().1);
    let turn_result: std::result::Result<Value, RpcError> = loop {
        enum Step {
            Response(Result<Value, RpcError>),
            Note(Option<Incoming>),
            Cancelled(Option<String>),
        }
        // 取消接收端必须跨事件循环保留：流式 update 每来一条都会走一轮，
        // 之前每次 `take()` 都会把接收端丢掉，导致用户点停止后信号收不到。
        let step = if let Some(cancel_ref) = cancel.as_mut()
            && !cancel_fired
        {
            tokio::select! {
                result = &mut rx => Step::Response(match result {
                    Ok(inner) => inner,
                    Err(_) => Err(RpcError::new(INTERNAL_CLOSED, "ACP agent 连接已关闭")),
                }),
                note = incoming.recv() => Step::Note(note),
                changed = async {
                    loop {
                        match cancel_ref.changed().await {
                            Ok(()) => {
                                if let Some(source) = cancel_ref.borrow().clone() {
                                    return Some(source);
                                }
                            }
                            Err(_) => return None,
                        }
                    }
                } => Step::Cancelled(changed),
            }
        } else {
            tokio::select! {
                result = &mut rx => Step::Response(match result {
                    Ok(inner) => inner,
                    Err(_) => Err(RpcError::new(INTERNAL_CLOSED, "ACP agent 连接已关闭")),
                }),
                note = incoming.recv() => Step::Note(note),
            }
        };
        match step {
            Step::Response(result) => break result,
            Step::Note(Some(note)) => {
                handle_live_incoming(live, &mut ctx, note, shared, events, task_id, role);
            }
            Step::Note(None) => {
                break Err(RpcError::new(INTERNAL_CLOSED, "ACP agent 连接已关闭"));
            }
            Step::Cancelled(source) => {
                cancel_fired = true;
                if let Some(source) = source {
                    *cancel_source = Some(source.clone());
                }
                let _ = live
                    .conn
                    .notify("session/cancel", json!({ "sessionId": live.session_id }));
            }
        }
    };
    // JSON-RPC 响应可能先于同批次里已到达的 session/update 被 select 选中：读线程按行
    // 顺序投递，响应时刻通道里还排着的通知一定属于本轮（例如 /compact 的
    // 「Compaction completed…」与 usage_update 紧挨着 end_turn 到达）。先排空再收尾，
    // 否则最后一条回复文本/压缩事件会被静默丢掉。
    while let Ok(note) = incoming.try_recv() {
        handle_live_incoming(live, &mut ctx, note, shared, events, task_id, role);
    }
    live.incoming = incoming;

    // 收尾：把本轮缓冲的文本/思考落盘为完整记录，并保留文本供上层落聊天回复。
    let (final_text, _thought_text) =
        flush_turn_buffers(&live.task_dir, &mut ctx, events, task_id, role);

    let stop_reason = turn_result
        .as_ref()
        .ok()
        .and_then(|value| value.get("stopReason").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let cancelled = stop_reason == "cancelled" || cancel_fired;
    let rpc_error = turn_result.as_ref().err();
    // 有的 agent（如 codebuddy）执行 `/compact` 只回一段文本摘要，不发 ACP
    // `compaction_update`：框架自己发出的 `/compact` 轮次成功结束时按压缩记账，
    // 保证下一轮补发角色规则、用量与事件与其它 CLI 一致。
    if is_compact_command(prompt) && rpc_error.is_none() && !cancelled {
        ctx.compaction_seen = true;
        ctx.usage.compacted = true;
    }

    // 压缩把会话里的规则也压掉了：规则挂到下一条 prompt 一起重发（不再单独发一轮）。
    if ctx.compaction_seen && !live.brief_is_system && !live.last_brief.trim().is_empty() {
        live.pending_brief = Some(live.last_brief.clone());
    }
    if let Some(tool_calls) = None::<Vec<Value>> {
        let _ = tool_calls;
    }
    let mut error = rpc_error.map(RpcError::describe);
    // 协议码 + 各 Agent 适配规则归一化：额度耗尽/认证失效要能被调度层识别，
    // 不能只当作普通字符串错误处理。
    let error_kind = rpc_error.and_then(|err| errors::classify(live.cli, err));
    if error.is_none() && stop_reason == "refusal" {
        error = Some("agent 拒绝继续（stopReason: refusal）".to_string());
    }
    if error.is_none() && !stop_reason.is_empty() && stop_reason != "end_turn" && !cancelled {
        error = Some(format!(
            "agent 以非正常原因结束本轮（stopReason: {stop_reason}）"
        ));
    }

    let end_entry = json!({
        "at": timestamp(),
        "role": role.id(),
        "type": "turn_end",
        "source": source,
        "stage": stage,
        "stopReason": if stop_reason.is_empty() { Value::Null } else { json!(stop_reason) },
        "cancelled": cancelled,
        "compaction": ctx.compaction_seen,
        "error": error,
        "errorKind": error_kind.map(AgentErrorKind::id),
    });
    append_record(&live.task_dir, role, &end_entry);
    emit(events, task_id, role, "entry", end_entry);
    if ctx.compaction_seen {
        emit(
            events,
            task_id,
            role,
            "compaction",
            json!({ "stage": stage }),
        );
    }

    Ok(PromptOutcome {
        final_text,
        cancelled,
        error,
        error_kind,
        usage: ctx.usage,
        event_count: ctx.update_count,
    })
}

fn handle_live_incoming(
    live: &mut Live,
    ctx: &mut TurnCtx,
    incoming: Incoming,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let Incoming::Notification { method, params } = incoming;
    if method == "acp/permission_auto_allow" {
        let title = params
            .get("toolCall")
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("工具操作");
        let entry = json!({
            "at": timestamp(),
            "role": role.id(),
            "type": "notice",
            "text": format!("已自动批准工具权限：{title}"),
        });
        let task_dir = live.task_dir.clone();
        append_record(&task_dir, role, &entry);
        emit(events, task_id, role, "entry", entry);
        return;
    }
    if method != "session/update" {
        return;
    }
    let Some(update) = params.get("update") else {
        return;
    };
    let update_session = params.get("sessionId").and_then(Value::as_str);
    if update_session.is_some() && update_session != Some(live.session_id.as_str()) {
        return;
    }
    if live.replaying {
        return;
    }
    handle_update(live, ctx, update, shared, events, task_id, role);
}

fn handle_update(
    live: &mut Live,
    ctx: &mut TurnCtx,
    update: &Value,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    ctx.update_count += 1;
    let task_dir = live.task_dir.clone();
    match kind {
        "agent_message_chunk" => {
            let msg_id = update
                .get("messageId")
                .and_then(Value::as_str)
                .unwrap_or("agent")
                .to_string();
            let text = content_text(update.get("content"));
            if text.is_empty() {
                return;
            }
            // pi-acp 0.0.36 不发送 ACP compaction_update：自动压缩以两条普通文本通知的形式
            // 混在 agent_message_chunk 里；/compact 成功结果也是普通文本。
            // 识别它们并标记本轮发生过压缩（用于补发角色规则与留档），自动压缩提示本身
            // 不拼进回复正文；手动 /compact 的结果保留为命令输出。
            if pi_auto_compaction_notice(&text) {
                ctx.compaction_seen = true;
                ctx.usage.compacted = true;
                let entry = json!({
                    "at": timestamp(),
                    "role": role.id(),
                    "type": "compaction",
                    "text": text.trim(),
                });
                append_record(&task_dir, role, &entry);
                emit(events, task_id, role, "entry", entry);
                return;
            }
            if pi_manual_compaction_result(&text) {
                ctx.compaction_seen = true;
                ctx.usage.compacted = true;
            }
            if let Some(prev) = ctx.current_agent_id.clone()
                && prev != msg_id
                && !ctx.agent_text.trim().is_empty()
            {
                // 换新消息（通常发生在工具结果之后）：上一段话先独立落盘，
                // 不能和后面的话拼成一条，否则时间线上看不出它是在工具之前说的。
                flush_pending_thought(&task_dir, ctx, events, task_id, role);
                flush_pending_agent(&task_dir, ctx, events, task_id, role);
            }
            ctx.current_agent_id = Some(msg_id.clone());
            ctx.final_text.push_str(&text);
            ctx.agent_text.push_str(&text);
            emit(
                events,
                task_id,
                role,
                "delta",
                json!({ "channel": "text", "messageId": msg_id, "text": text }),
            );
        }
        "agent_thought_chunk" => {
            let msg_id = update
                .get("messageId")
                .and_then(Value::as_str)
                .unwrap_or("thought")
                .to_string();
            let text = content_text(update.get("content"));
            if text.is_empty() {
                return;
            }
            // 文本之后开始思考：先把已说的这段落盘，保证「文本 → 思考」的顺序。
            flush_pending_agent(&task_dir, ctx, events, task_id, role);
            ctx.current_thought_id = Some(msg_id.clone());
            ctx.thought_text.push_str(&text);
            emit(
                events,
                task_id,
                role,
                "delta",
                json!({ "channel": "thought", "messageId": msg_id, "text": text }),
            );
        }
        "user_message_chunk" => {}
        "tool_call" => {
            // 思考和文本都发生在工具调用之前；先把已累计的内容落盘，否则它们会被拖到
            // turn_end 才写，时间线上就排到所有工具之后（时序颠倒）。
            flush_pending_thought(&task_dir, ctx, events, task_id, role);
            flush_pending_agent(&task_dir, ctx, events, task_id, role);
            let normalized = dialect::normalize_tool_update(live.cli, update);
            let update = normalized.as_ref().unwrap_or(update);
            let tool_call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind_name = update
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .to_string();
            if !tool_call_id.is_empty() && !title.is_empty() {
                ctx.tool_titles.insert(tool_call_id.clone(), title.clone());
            }
            let mut entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "tool_call",
                "toolCallId": tool_call_id,
                "title": title,
                "kind": kind_name,
                "status": status,
                "content": update.get("content").cloned(),
                "rawInput": update.get("rawInput").cloned(),
                "rawOutput": update.get("rawOutput").cloned(),
                "locations": update.get("locations").cloned(),
            });
            if let Some(tool_name) = dialect::tool_name(live.cli, update) {
                entry["toolName"] = json!(tool_name);
            }
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "tool_call_update" => {
            let normalized = dialect::normalize_tool_update(live.cli, update);
            let update = normalized.as_ref().unwrap_or(update);
            let tool_call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| ctx.tool_titles.get(&tool_call_id).cloned())
                .unwrap_or_default();
            let mut entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "tool_call_update",
                "toolCallId": tool_call_id,
                "title": title,
                "status": status,
                "content": update.get("content").cloned(),
                "rawInput": update.get("rawInput").cloned(),
                "rawOutput": update.get("rawOutput").cloned(),
                "locations": update.get("locations").cloned(),
            });
            if let Some(tool_name) = dialect::tool_name(live.cli, update) {
                entry["toolName"] = json!(tool_name);
            }
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "plan" | "plan_update" | "plan_removed" => {
            // 计划同样可能出现在思考/文本之后、工具之前；保持按发生顺序记录。
            flush_pending_thought(&task_dir, ctx, events, task_id, role);
            flush_pending_agent(&task_dir, ctx, events, task_id, role);
            let entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": kind,
                "entries": update.get("entries").cloned().unwrap_or(Value::Null),
            });
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "available_commands_update" => {
            live.commands = dialect::normalize_commands(
                live.cli,
                update
                    .get("availableCommands")
                    .or_else(|| update.get("available_commands"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            );
            live.commands_known = true;
            if let Ok(mut guard) = shared.lock() {
                guard.snapshot.commands = live.commands.clone();
            }
            persist_live_meta(live);
            emit(
                events,
                task_id,
                role,
                "commands",
                json!({ "availableCommands": live.commands }),
            );
        }
        "current_mode_update" => {
            if let Some(mode) = update.get("currentModeId").and_then(Value::as_str) {
                live.current_mode = Some(mode.to_string());
                sync_thinking_views(live);
                if let Ok(mut guard) = shared.lock() {
                    guard.snapshot.current_mode = live.current_mode.clone();
                    guard.snapshot.config_options = live.config_options.clone();
                    overlay_pending_snapshot(&mut guard);
                }
                persist_live_meta(live);
                emit(
                    events,
                    task_id,
                    role,
                    "config",
                    config_payload(live, &Value::Null),
                );
            }
        }
        "config_option_update" => {
            let mut options = update
                .get("configOptions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !options.is_empty() {
                live.config_options = options;
                adjust_live_config_options(live, true);
                sync_thinking_views(live);
                if let Ok(mut guard) = shared.lock() {
                    guard.snapshot.config_options = live.config_options.clone();
                    guard.snapshot.current_mode = live.current_mode.clone();
                    overlay_pending_snapshot(&mut guard);
                }
                persist_live_meta(live);
            }
            // 发给前端的 configOptions 用方言处理后的版本，避免界面拿原始选项覆盖快照。
            let mut payload = update.clone();
            payload["configOptions"] = json!(live.config_options);
            emit(events, task_id, role, "config", payload);
        }
        "usage_update" => {
            live.usage = Some(update.clone());
            write_usage(&task_dir, role, update);
            if let Some(used) = update.get("used").and_then(Value::as_u64) {
                ctx.usage.context_tokens = Some(used);
            }
            if let Ok(mut guard) = shared.lock() {
                guard.snapshot.usage = live.usage.clone();
            }
            emit(events, task_id, role, "usage", update.clone());
        }
        "compaction_update" | "compaction_summary_chunk" => {
            ctx.compaction_seen = true;
            ctx.usage.compacted = true;
            if let Some(before) = update
                .get("preTokens")
                .or_else(|| update.get("tokensBefore"))
                .and_then(Value::as_u64)
            {
                ctx.usage.compact_pre_tokens = Some(before);
            }
            let entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": kind,
                "text": compaction_text(update),
            });
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "notice" => {
            let title = update.get("title").and_then(Value::as_str).unwrap_or("");
            let description = update
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let text = if description.is_empty() {
                title.to_string()
            } else if title.is_empty() {
                description.to_string()
            } else {
                format!("{title}：{description}")
            };
            let entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "notice",
                "severity": update.get("severity").cloned().unwrap_or(Value::Null),
                "text": text,
            });
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "session_info_update" => {
            // 元数据变化（标题、队列状态等），只更新快照，不进 transcript。
        }
        _ => {
            // 未知扩展类型：记录到原始协议日志即可（stdout 日志已留档）。
        }
    }
}

fn handle_incoming_quiet(live: &mut Live, incoming: Incoming) {
    let Incoming::Notification { method, params } = incoming;
    if method != "session/update" {
        return;
    }
    let Some(update) = params.get("update") else {
        return;
    };
    match update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("")
    {
        "available_commands_update" => {
            live.commands = dialect::normalize_commands(
                live.cli,
                update
                    .get("availableCommands")
                    .or_else(|| update.get("available_commands"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            );
            live.commands_known = true;
            persist_live_meta(live);
        }
        "config_option_update" => {
            if let Some(options) = update
                .get("configOptions")
                .and_then(Value::as_array)
                .cloned()
            {
                live.config_options = options;
                adjust_live_config_options(live, true);
                sync_thinking_views(live);
                persist_live_meta(live);
            }
        }
        "current_mode_update" => {
            if let Some(mode) = update.get("currentModeId").and_then(Value::as_str) {
                live.current_mode = Some(mode.to_string());
                sync_thinking_views(live);
                persist_live_meta(live);
            }
        }
        "usage_update" => {
            live.usage = Some(update.clone());
        }
        _ => {}
    }
}

#[cfg(test)]
fn take_turn_text(final_text: &mut String, thought_text: &mut String) -> (String, String) {
    (std::mem::take(final_text), std::mem::take(thought_text))
}

fn write_thought_entry(
    task_dir: &Path,
    thought: &str,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let entry = json!({
        "at": timestamp(),
        "role": role.id(),
        "type": "thought",
        "text": thought.trim(),
    });
    append_record(task_dir, role, &entry);
    emit(events, task_id, role, "entry", entry);
}

/// 把当前累计的思考立即写进 transcript 并清空缓冲。
///
/// 流式场景里思考会在工具调用之前结束：如果只在 turn_end 落盘，整轮思考就会排到
/// 所有工具之后，折叠块里的「思考」看起来发生在执行命令之后。工具/计划事件到达
/// 时先调用它，保证文件顺序与真实发生顺序一致。
fn flush_pending_thought(
    task_dir: &Path,
    ctx: &mut TurnCtx,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let thought = std::mem::take(&mut ctx.thought_text);
    ctx.current_thought_id = None;
    if thought.trim().is_empty() {
        return;
    }
    write_thought_entry(task_dir, &thought, events, task_id, role);
}

/// 把当前累计的助手文本立即写进 transcript 并清空缓冲（整轮累计的 `final_text` 保留）。
///
/// 文本可能发生在工具调用之前：只在 turn_end 落盘会让它排到所有工具之后，
/// 界面看起来像「话说完了才回到上面的轨迹」，实际时序颠倒；工具/计划/新消息到达时
/// 先落成独立的 `agent` 条目，气泡才能按真实时间出现在轨迹前面。
fn flush_pending_agent(
    task_dir: &Path,
    ctx: &mut TurnCtx,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) {
    let text = std::mem::take(&mut ctx.agent_text);
    ctx.current_agent_id = None;
    if text.trim().is_empty() {
        return;
    }
    let entry = json!({
        "at": timestamp(),
        "role": role.id(),
        "type": "agent",
        "stage": ctx.stage,
        "source": ctx.source,
        "text": text.trim(),
    });
    append_record(task_dir, role, &entry);
    emit(events, task_id, role, "entry", entry);
}

fn flush_turn_buffers(
    task_dir: &Path,
    ctx: &mut TurnCtx,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> (String, String) {
    let thought_text = std::mem::take(&mut ctx.thought_text);
    ctx.current_thought_id = None;
    // 思考发生在回复之前：先落 thought 再落 agent，角色窗口按文件顺序映射时才不会
    // 出现「思考排在回复之后」的时序颠倒。
    if !thought_text.trim().is_empty() {
        write_thought_entry(task_dir, &thought_text, events, task_id, role);
    }
    flush_pending_agent(task_dir, ctx, events, task_id, role);
    // 返回整轮累计回复给上层（聊天落库/信号判断），而不是只返回最后一段。
    (std::mem::take(&mut ctx.final_text), thought_text)
}

fn content_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    match content {
        Value::String(text) => text.clone(),
        Value::Object(_) => {
            if let Some(text) = content.get("text").and_then(Value::as_str) {
                return text.to_string();
            }
            if let Some(text) = content
                .get("content")
                .and_then(|inner| inner.get("text"))
                .and_then(Value::as_str)
            {
                return text.to_string();
            }
            String::new()
        }
        Value::Array(items) => items
            .iter()
            .filter_map(|item| {
                item.get("text")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        item.get("content").and_then(|c| {
                            let text = content_text(Some(c));
                            if text.is_empty() { None } else { Some(text) }
                        })
                    })
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// pi-acp 把 pi 的自动压缩开始/结束通知转成普通 `agent_message_chunk` 文本
/// （`compaction_start/end` 在适配器里没有映射成 ACP compaction_update）。
/// 识别这两条已知文案：不拼进回复正文，只记一条 compaction 轨迹并标记本轮压缩过。
fn pi_auto_compaction_notice(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with("Context nearing limit, running automatic compaction")
        || trimmed.starts_with("Automatic compaction finished; context was summarized")
}

/// pi-acp 内置 `/compact` 成功时给的结果文本（`Compaction completed. …`）。
/// 结果本身保留在回复里；同时标记本轮发生过压缩。
fn pi_manual_compaction_result(text: &str) -> bool {
    text.trim_start().starts_with("Compaction completed.")
}

/// 本轮 prompt 是否是框架或用户发出的原生 `/compact` 命令。
fn is_compact_command(prompt: &str) -> bool {
    let Some(rest) = prompt.trim_start().strip_prefix("/compact") else {
        return false;
    };
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

fn compaction_text(update: &Value) -> String {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("compaction");
    if kind == "compaction_summary_chunk" {
        content_text(update.get("content"))
    } else {
        "上下文已压缩".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_turn_text_returns_text_and_clears_turn_buffers() {
        let mut final_text = "这是本轮回复".to_string();
        let mut thought_text = "先分析".to_string();
        let (reply, thought) = take_turn_text(&mut final_text, &mut thought_text);
        assert_eq!(reply, "这是本轮回复");
        assert_eq!(thought, "先分析");
        assert!(final_text.is_empty());
        assert!(thought_text.is_empty());

        final_text.push_str("下一轮回复");
        let (next_reply, _) = take_turn_text(&mut final_text, &mut thought_text);
        assert_eq!(next_reply, "下一轮回复");
    }

    #[test]
    fn parses_models_from_config_options() {
        let res = json!({
            "sessionId": "s1",
            "configOptions": [{
                "type": "select",
                "id": "model",
                "category": "model",
                "currentValue": "shangtang-lite/sensenova-6.8-flash-lite",
                "options": [
                    {"value": "shangtang/glm-5.3", "name": "shangtang/GLM 5.3"},
                    {"value": "shangtang-lite/sensenova-6.8-flash-lite", "name": "lite"}
                ]
            }]
        });
        let models = parse_session_models(&res);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "shangtang/glm-5.3",
                "shangtang-lite/sensenova-6.8-flash-lite"
            ]
        );
    }

    #[test]
    fn parses_models_from_codebuddy_models_field() {
        let res = json!({
            "sessionId": "s1",
            "models": {
                "availableModels": [
                    {"modelId": "deepseek-v4.1-flash", "name": "DeepSeek", "_meta": {"supportsImages": true, "supportsReasoning": true, "maxInputTokens": 1000000}},
                    {"modelId": "glm-5.4", "name": "GLM", "_meta": {"supportsImages": false, "supportsReasoning": false, "maxInputTokens": 960000}}
                ],
                "currentModelId": "glm-5.4"
            }
        });
        let models = parse_session_models(&res);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "deepseek-v4.1-flash");
        assert_eq!(models[0].context.as_deref(), Some("1M"));
        assert_eq!(models[0].images, Some(true));
        assert_eq!(models[1].context.as_deref(), Some("960K"));
        assert_eq!(models[1].thinking, Some(false));
    }

    #[test]
    fn usage_round_trips_through_sessions_dir() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("ai-team-usage-test-{}-{nanos}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        write_usage(&dir, AgentKind::Pm, &json!({"used": 1234, "size": 256000}));
        let got = read_usage(&dir, AgentKind::Pm).expect("usage 应能读回");
        assert_eq!(got["used"], 1234);
        assert_eq!(got["size"], 256000);
        assert!(read_usage(&dir, AgentKind::Dev).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 非 systemPrompt 会话的首条消息：角色规则并入正式指令一起发送，
    /// transcript 先落 brief 条目再落指令条目（界面上的「角色规则」步骤来自 brief 条目）。
    #[test]
    fn merged_first_prompt_keeps_rules_before_work_order() {
        let merged = crate::prompts::render(
            crate::prompts::BRIEF_MERGED,
            &[("BRIEF", "角色规则正文"), ("PROMPT", "实现登录功能")],
        );
        let rules = merged.find("角色规则正文").expect("规则在场");
        let prompt = merged.find("实现登录功能").expect("指令在场");
        assert!(rules < prompt, "规则必须排在指令前面");
        assert!(merged.contains("本轮正式指令"), "两段之间要有分隔说明");
    }

    fn test_turn_ctx(thought: &str, final_text: &str) -> TurnCtx {
        TurnCtx {
            stage: "chat".to_string(),
            source: "user".to_string(),
            final_text: final_text.to_string(),
            agent_text: final_text.to_string(),
            thought_text: thought.to_string(),
            current_agent_id: None,
            current_thought_id: None,
            tool_titles: HashMap::new(),
            usage: ContextUsage::default(),
            compaction_seen: false,
            update_count: 0,
        }
    }

    fn turn_temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ai-team-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// 思考在回复之前落盘：折叠块里「思考」不会排在最终回复之后。
    #[test]
    fn flush_turn_buffers_writes_thought_before_agent() {
        let dir = turn_temp_dir("thought-order");
        let (events, _) = broadcast::channel(8);
        let mut ctx = test_turn_ctx("先想一下", "这是回复");
        let (text, thought) = flush_turn_buffers(&dir, &mut ctx, &events, "t1", AgentKind::Dev);
        assert_eq!(text, "这是回复");
        assert_eq!(thought, "先想一下");
        let entries = SessionManager::read_transcript(&dir, AgentKind::Dev);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["type"], "thought");
        assert_eq!(entries[0]["text"], "先想一下");
        assert_eq!(entries[1]["type"], "agent");
        assert_eq!(entries[1]["text"], "这是回复");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 工具调用前先 flush 思考：思考立即落盘且缓冲清空，回合结束不再重复写。
    #[test]
    fn flush_pending_thought_writes_once_before_tools() {
        let dir = turn_temp_dir("thought-before-tool");
        let (events, _) = broadcast::channel(8);
        let mut ctx = test_turn_ctx("先看文件再决定", "");
        flush_pending_thought(&dir, &mut ctx, &events, "t1", AgentKind::Dev);
        assert!(ctx.thought_text.is_empty(), "思考缓冲应已清空");
        assert!(ctx.current_thought_id.is_none());

        // 模拟随后到达的工具调用；再走回合收尾时不应重复写 thought。
        append_record(
            &dir,
            AgentKind::Dev,
            &json!({"at":"2026-12-19 10:00:00","role":"dev","type":"tool_call","toolCallId":"c1","title":"read","kind":"read","status":"pending"}),
        );
        let (text, thought) = flush_turn_buffers(&dir, &mut ctx, &events, "t1", AgentKind::Dev);
        assert!(text.is_empty());
        assert!(thought.is_empty());
        let entries = SessionManager::read_transcript(&dir, AgentKind::Dev);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["type"], "thought");
        assert_eq!(entries[1]["type"], "tool_call");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 文本在工具之前说出来：先落盘成独立 agent 条目，整轮累计回复仍完整返回给上层。
    #[test]
    fn flush_pending_agent_writes_once_before_tools_and_keeps_full_reply() {
        let dir = turn_temp_dir("agent-before-tool");
        let (events, _) = broadcast::channel(8);
        let mut ctx = test_turn_ctx("", "我先检查环境");
        ctx.final_text.push_str("。检查完了，通过。");
        flush_pending_agent(&dir, &mut ctx, &events, "t1", AgentKind::Test);
        assert!(ctx.agent_text.is_empty(), "文本缓冲应已清空");
        assert!(ctx.current_agent_id.is_none());
        assert_eq!(ctx.final_text, "我先检查环境。检查完了，通过。");

        append_record(
            &dir,
            AgentKind::Test,
            &json!({"at":"2027-01-01 07:40:01","role":"test","type":"tool_call","toolCallId":"c1","title":"read","kind":"read","status":"pending"}),
        );
        ctx.agent_text.push_str("。检查完了，通过。");
        let (text, _) = flush_turn_buffers(&dir, &mut ctx, &events, "t1", AgentKind::Test);
        assert_eq!(text, "我先检查环境。检查完了，通过。");
        let entries = SessionManager::read_transcript(&dir, AgentKind::Test);
        let types: Vec<&str> = entries
            .iter()
            .map(|entry| entry["type"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(types, vec!["agent", "tool_call", "agent"]);
        assert_eq!(entries[0]["text"], "我先检查环境");
        assert_eq!(entries[2]["text"], "。检查完了，通过。");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn synthesizes_config_option_for_models_field() {
        let res = json!({
            "models": {
                "availableModels": [{"modelId": "a", "name": "A"}],
                "currentModelId": "a"
            }
        });
        let opt = synthesize_model_option(res.get("models").unwrap()).unwrap();
        assert_eq!(opt["id"], "model");
        assert_eq!(opt["category"], "model");
        assert_eq!(opt["currentValue"], "a");
        assert_eq!(opt["options"][0]["value"], "a");
    }

    #[test]
    fn recognizes_pi_compaction_text_notices() {
        // pi-acp 0.0.36 用普通文本通知代替 ACP compaction_update，这里按已知文案识别。
        assert!(pi_auto_compaction_notice(
            "Context nearing limit, running automatic compaction..."
        ));
        assert!(pi_auto_compaction_notice(
            "Automatic compaction finished; context was summarized to continue the session."
        ));
        assert!(!pi_auto_compaction_notice("普通回复"));
        assert!(!pi_auto_compaction_notice("Compaction completed."));
        assert!(pi_manual_compaction_result(
            "Compaction completed.\nTokens before: 161961\n\n## Goal"
        ));
        assert!(!pi_manual_compaction_result("Context nearing limit"));
        assert!(!pi_manual_compaction_result("普通回复"));
        assert!(is_compact_command("/compact"));
        assert!(is_compact_command("/compact 保留接口约定"));
        assert!(!is_compact_command("/compaction"));
        assert!(!is_compact_command("请帮我 /compact"));
    }

    #[test]
    fn resolve_acp_command_treats_bare_cli_name_as_preset() {
        // 旧配置把 command 写成 CLI 本体（pi/codebuddy）时，仍按 ACP 预设补齐：
        // pi → pi-acp，codebuddy → --acp；自定义适配器命令保持原样。
        let pi_cfg = AgentConfig {
            cli: Some(CliKind::Pi),
            command: Some(CommandSpec::Single("pi".to_string())),
            ..AgentConfig::default()
        };
        // 本地 dist 存在时应解析为本地适配器；否则解析 PATH 的 pi-acp；两者都没有时
        // 错误信息也必须指向 pi-acp（说明裸 `pi` 没有被当成 ACP 命令直接启动）。
        match resolve_acp_command(&pi_cfg, CliKind::Pi) {
            Ok((resolved, args)) => {
                assert!(
                    !args.iter().any(|a| a == "--mode"),
                    "不应退回无头模式：{args:?}"
                );
                let cmd = resolved.display();
                assert!(
                    cmd.contains("pi-acp") || cmd.contains("index.js"),
                    "裸 pi 应映射为 pi-acp 适配器：{cmd}"
                );
            }
            Err(err) => {
                let msg = format!("{err:#}");
                assert!(
                    msg.contains("pi-acp") && !msg.contains("`pi`（Pi）"),
                    "裸 pi 应映射为 pi-acp 适配器，而不是 pi CLI 本体：{msg}"
                );
            }
        }

        let cb_cfg = AgentConfig {
            cli: Some(CliKind::Codebuddy),
            command: Some(CommandSpec::Single("codebuddy".to_string())),
            ..AgentConfig::default()
        };
        let (_, cb_args) =
            resolve_acp_command(&cb_cfg, CliKind::Codebuddy).expect("codebuddy 命令可解析");
        assert!(
            cb_args.iter().any(|a| a == "--acp"),
            "应补 --acp：{cb_args:?}"
        );

        let custom = AgentConfig {
            cli: Some(CliKind::Pi),
            command: Some(CommandSpec::Many(vec![
                "node".to_string(),
                "D:/x/pi-acp/dist/index.js".to_string(),
            ])),
            ..AgentConfig::default()
        };
        let (resolved, args) = resolve_acp_command(&custom, CliKind::Pi).expect("自定义命令可解析");
        assert!(
            resolved.prefix_args.iter().any(|a| a.contains("index.js")),
            "自定义命令应原样保留：{args:?}"
        );
    }

    #[test]
    fn reads_transcript_tail_from_file_end() {
        let dir = std::env::temp_dir().join(format!("ai-team-tail-test-{}", std::process::id()));
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join("dev.jsonl");
        let body: String = (0..1200)
            .map(|i| {
                format!(
                    "{{\"type\":\"thought\",\"text\":\"line-{i}\"}}
"
                )
            })
            .collect();
        std::fs::write(&path, body).unwrap();

        let (all, truncated) = SessionManager::read_transcript_tail(&dir, AgentKind::Dev, 5000);
        assert_eq!(all.len(), 1200);
        assert!(!truncated);

        let (tail, truncated) = SessionManager::read_transcript_tail(&dir, AgentKind::Dev, 10);
        assert!(truncated);
        assert_eq!(tail.len(), 10);
        assert_eq!(tail[0]["text"], "line-1190");
        assert_eq!(tail[9]["text"], "line-1199");

        let (empty, truncated) = SessionManager::read_transcript_tail(&dir, AgentKind::Test, 10);
        assert!(empty.is_empty());
        assert!(!truncated);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn switching_cli_clears_previous_cli_meta_capabilities() {
        let mut meta = PersistedSessionMeta {
            cli: Some(CliKind::Codebuddy),
            config_options: vec![json!({"id": "model", "category": "model", "currentValue": "m"})],
            modes: vec![json!({"id": "fullAccess"})],
            current_mode: Some("fullAccess".to_string()),
            commands: vec![json!({"name": "skill:review", "kind": "skill"})],
            commands_known: true,
            thinking_level: Some("high".to_string()),
            dialect_memory: DialectConfigMemory {
                thought_level_original: Some(vec![json!({"value": "high"})]),
            },
            ..Default::default()
        };
        reset_meta_for_cli_switch(&mut meta, CliKind::Pi);
        assert_eq!(meta.cli, Some(CliKind::Pi));
        assert!(meta.commands.is_empty());
        assert!(!meta.commands_known);
        assert!(meta.config_options.is_empty());
        assert!(meta.modes.is_empty());
        assert!(meta.current_mode.is_none());
        assert!(meta.thinking_level.is_none());
        assert!(meta.dialect_memory.is_empty());
    }

    #[test]
    fn pending_selection_is_queued_while_busy_and_survives_live_persist() {
        let dir = std::env::temp_dir().join(format!(
            "ai-team-pending-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let thinking_options = vec![json!({
            "type": "select",
            "id": "thought_level",
            "category": "thought_level",
            "name": "Thinking",
            "currentValue": "medium",
            "options": [
                {"value": "low", "name": "Thinking: low"},
                {"value": "medium", "name": "Thinking: medium"},
                {"value": "high", "name": "Thinking: high"}
            ]
        })];
        let mut meta = PersistedSessionMeta {
            config_options: thinking_options.clone(),
            modes: vec![
                json!({"id": "low", "name": "Thinking: low"}),
                json!({"id": "medium", "name": "Thinking: medium"}),
                json!({"id": "high", "name": "Thinking: high"}),
            ],
            current_mode: Some("medium".to_string()),
            thinking_level: Some("medium".to_string()),
            ..Default::default()
        };
        meta.updated_at = timestamp();
        write_session_meta(&dir, AgentKind::Pm, &meta);

        let shared = Arc::new(Mutex::new(Shared {
            snapshot: SessionSnapshot {
                status: "running".to_string(),
                config_options: meta.config_options.clone(),
                modes: meta.modes.clone(),
                current_mode: meta.current_mode.clone(),
                ..Default::default()
            },
            conn: None,
            pending: None,
        }));
        let (events, _rx) = broadcast::channel(16);
        assert!(is_actor_busy(&shared));

        let payload = queue_selection(
            &dir,
            AgentKind::Pm,
            Some("thought_level"),
            Some(&json!("high")),
            None,
            &shared,
            &events,
            "task-1",
        )
        .unwrap();
        assert_eq!(payload["pending"], true);
        assert_eq!(payload["applied"], false);
        assert_eq!(payload["currentModeId"], "high");
        assert_eq!(payload["configOptions"][0]["currentValue"], "high");

        let stored = read_session_meta(&dir, AgentKind::Pm).unwrap();
        assert_eq!(stored.thinking_level.as_deref(), Some("high"));
        assert_eq!(
            stored.pending.as_ref().unwrap().config_id.as_deref(),
            Some("thought_level")
        );
        assert_eq!(stored.pending.as_ref().unwrap().value, Some(json!("high")));
        let snapshot = shared.lock().unwrap().snapshot.clone();
        assert_eq!(snapshot.current_mode.as_deref(), Some("high"));
        assert_eq!(snapshot.config_options[0]["currentValue"], "high");

        // live 通知把旧配置写回快照时，pending 覆盖层保证界面仍显示用户刚选的新值。
        {
            let mut guard = shared.lock().unwrap();
            guard.snapshot.config_options = thinking_options.clone();
            guard.snapshot.current_mode = Some("medium".to_string());
            overlay_pending_snapshot(&mut guard);
            assert_eq!(guard.snapshot.config_options[0]["currentValue"], "high");
            assert_eq!(guard.snapshot.current_mode.as_deref(), Some("high"));
            assert_eq!(
                guard.pending.as_ref().unwrap().config_id.as_deref(),
                Some("thought_level")
            );
        }

        // 运行中的 live 连接仍是旧值：persist_live_meta 写回时不能把 pending 选择盖掉。
        let mut disk = stored.clone();
        disk.config_options = thinking_options;
        disk.current_mode = Some("medium".to_string());
        disk.thinking_level = Some("medium".to_string());
        reapply_pending_selection(&mut disk);
        assert_eq!(disk.config_options[0]["currentValue"], "high");
        assert_eq!(disk.thinking_level.as_deref(), Some("high"));
        assert_eq!(disk.current_mode.as_deref(), Some("high"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bypass_mode_selection_is_adapted_per_cli() {
        let codebuddy = vec![
            json!({"id": "default", "name": "Always Ask"}),
            json!({"id": "plan", "name": "Plan"}),
            json!({"id": "bypassPermissions", "name": "Bypass Permissions"}),
        ];
        assert_eq!(
            pick_bypass_mode(CliKind::Codebuddy, &codebuddy).as_deref(),
            Some("bypassPermissions")
        );
        // CodeBuddy 同时提供 fullAccess 时优先选它（Bypass Permissions 遇到危险命令仍会询问）。
        let codebuddy_full = vec![
            json!({"id": "plan", "name": "Plan"}),
            json!({"id": "bypassPermissions", "name": "Bypass Permissions"}),
            json!({"id": "fullAccess", "name": "Full Access"}),
        ];
        assert_eq!(
            pick_bypass_mode(CliKind::Codebuddy, &codebuddy_full).as_deref(),
            Some("fullAccess")
        );
        let opencode = vec![
            json!({"id": "build", "name": "Build"}),
            json!({"id": "plan", "name": "Plan"}),
        ];
        assert_eq!(
            pick_bypass_mode(CliKind::Opencode, &opencode).as_deref(),
            Some("build")
        );
        // pi 的 modes 是思考等级，不是权限模式，不参与 bypass 切换。
        let pi = vec![
            json!({"id": "low", "name": "Thinking: low"}),
            json!({"id": "high", "name": "Thinking: high"}),
        ];
        assert_eq!(pick_bypass_mode(CliKind::Pi, &pi), None);
        assert_eq!(pick_bypass_mode(CliKind::Pi, &[]), None);
    }

    #[test]
    fn manual_permission_mode_switching_is_rejected_but_thinking_is_allowed() {
        let codebuddy = vec![json!({"id": "plan"}), json!({"id": "bypassPermissions"})];
        let options = vec![json!({"id": "mode", "category": "mode"})];
        assert!(guard_permission_mode(&codebuddy, &options, None, Some("plan")).is_err());
        assert!(guard_permission_mode(&codebuddy, &options, Some("mode"), None).is_err());
        assert!(guard_permission_mode(&codebuddy, &options, Some("model"), None).is_ok());
        let pi = vec![json!({"id": "low"}), json!({"id": "high"})];
        assert!(guard_permission_mode(&pi, &[], None, Some("high")).is_ok());
    }

    #[test]
    fn thinking_meta_syncs_config_option_and_modes() {
        let dir = std::env::temp_dir().join(format!("ai-team-meta-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut meta = PersistedSessionMeta::default();
        meta.config_options = vec![
            json!({"type": "select", "id": "model", "category": "model", "currentValue": "m1"}),
            json!({
                "type": "select",
                "id": "thought_level",
                "category": "thought_level",
                "name": "Thinking",
                "currentValue": "medium",
                "options": [
                    {"value": "low", "name": "Thinking: low"},
                    {"value": "medium", "name": "Thinking: medium"},
                    {"value": "high", "name": "Thinking: high"}
                ]
            }),
        ];
        meta.modes = vec![
            json!({"id": "low", "name": "Thinking: low"}),
            json!({"id": "medium", "name": "Thinking: medium"}),
            json!({"id": "high", "name": "Thinking: high"}),
        ];
        meta.current_mode = Some("medium".to_string());
        let updated =
            update_meta_selection(&mut meta, Some("thought_level"), Some(&json!("high")), None)
                .unwrap();
        assert_eq!(updated["currentModeId"], "high");
        assert_eq!(meta.thinking_level.as_deref(), Some("high"));
        assert_eq!(meta.current_mode.as_deref(), Some("high"));
        assert_eq!(
            extract_thinking_level(
                &meta.config_options,
                &meta.modes,
                meta.current_mode.as_deref()
            )
            .as_deref(),
            Some("high")
        );

        // 通过 modes 改等级时，configOption 的 currentValue 也同步。
        let updated = update_meta_selection(&mut meta, None, None, Some("low")).unwrap();
        assert_eq!(updated["currentModeId"], "low");
        assert_eq!(meta.thinking_level.as_deref(), Some("low"));
        assert_eq!(meta.config_options[1]["currentValue"], "low");

        write_session_meta(&dir, AgentKind::Pm, &meta);
        let loaded = read_session_meta(&dir, AgentKind::Pm).unwrap();
        assert_eq!(loaded.thinking_level.as_deref(), Some("low"));
        let mut snapshot = SessionSnapshot {
            status: "idle".to_string(),
            ..Default::default()
        };
        SessionManager::apply_persisted_meta(&dir, AgentKind::Pm, &mut snapshot);
        assert_eq!(snapshot.config_options.len(), 2);
        assert_eq!(snapshot.current_mode.as_deref(), Some("low"));
        // 普通模式列表不能被误判成思考等级。
        assert!(!is_thinking_modes(&[
            json!({"id": "default", "name": "Default"}),
            json!({"id": "plan", "name": "Plan"}),
        ]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovers_session_meta_from_old_acp_log() {
        let dir = std::env::temp_dir().join(format!("ai-team-meta-recover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let line = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "configOptions": [
                    {"id": "thought_level", "category": "thought_level", "currentValue": "high",
                     "options": [{"value": "low", "name": "Thinking: low"}, {"value": "high", "name": "Thinking: high"}]}
                ],
                "modes": {"currentModeId": "high", "availableModes": [{"id": "low", "name": "Thinking: low"}, {"id": "high", "name": "Thinking: high"}]}
            }
        });
        let commands = json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s1",
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [{"name": "compact", "description": "Manually compact"}]
                }
            }
        });
        std::fs::write(
            dir.join("logs").join("acp-pm.jsonl"),
            format!("{line}\n{commands}\n"),
        )
        .unwrap();
        let meta = read_session_meta(&dir, AgentKind::Pm).unwrap();
        assert_eq!(meta.thinking_level.as_deref(), Some("high"));
        assert_eq!(meta.commands.len(), 1);
        assert_eq!(meta.commands[0]["name"], "compact");
        assert!(meta.commands_known);
        assert!(dir.join("sessions").join("pm.meta.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_available_commands_from_update_and_note() {
        let update = json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [{"name": "compact", "description": "Manually compact"}]
        });
        let note = Incoming::Notification {
            method: "session/update".to_string(),
            params: json!({"update": update}),
        };
        let commands = available_commands_from_note(&note).unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["name"], "compact");
        assert!(session_available_commands(&update).is_some());

        let other = Incoming::Notification {
            method: "session/update".to_string(),
            params: json!({"update": {"sessionUpdate": "usage_update", "used": 1}}),
        };
        assert!(available_commands_from_note(&other).is_none());
    }

    #[test]
    fn old_meta_without_commands_known_is_upgradable() {
        let dir = std::env::temp_dir().join(format!(
            "ai-team-meta-commands-upgrade-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(
            dir.join("sessions").join("pm.meta.json"),
            r#"{"configOptions":[],"modes":[],"currentMode":null,"commands":[],"updatedAt":""}"#,
        )
        .unwrap();
        let meta = read_session_meta(&dir, AgentKind::Pm).unwrap();
        assert!(meta.commands.is_empty());
        assert!(!meta.commands_known);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
