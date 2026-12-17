//! ACP 会话管理：每个 (任务, 角色) 一个常驻会话 actor。
//!
//! 会话 actor 负责：
//! - 懒启动 agent 进程 + initialize + resume/load/new
//! - 会话级 FIFO prompt 队列（同一 ACP session 一次只有一个 turn）
//! - session/update 映射到 transcript 文件 + SSE 广播 + timeline 动作
//! - 角色规则（brief）只在新建会话时下发一次（systemPrompt 或首条内部消息），
//!   压缩后/换会话/换 agent 时再补发一次。

use super::client::{Connection, Incoming, RpcError};
use crate::agent::command::{self, ResolvedCommand};
use crate::agent::{AgentKind, AgentRunResult, ContextUsage};
use crate::config::{AgentConfig, CliKind, CommandSpec, LoadedConfig, Role};
use crate::orchestrator::session_agent_cfg;
use crate::state::{TaskState, timestamp};
use crate::timeline::Reporter;
use crate::workspace::TaskWorkspace;
use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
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
}

pub struct SessionManager {
    actors: Mutex<HashMap<String, ActorHandle>>,
    events: broadcast::Sender<SessionEvent>,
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
        config_id: String,
        value: Value,
        reply: oneshot::Sender<Result<Value>>,
    },
    SetMode {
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
    config_options: Vec<Value>,
    modes: Vec<Value>,
    current_mode: Option<String>,
    usage: Option<Value>,
    brief_delivered: bool,
    brief_is_system: bool,
    /// 当前 agent 的模型切换走 `session/set_model`（如 codebuddy 只返回 `models`
    /// 而不把模型放进 configOptions）；此时本地 configOptions 里的 model 项是合成的。
    model_via_set_model: bool,
    applied_model: Option<String>,
    needs_brief_refresh: bool,
    replaying: bool,
    agent_info: Option<Value>,
    capabilities_raw: Option<Value>,
    task_dir: PathBuf,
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
    reporter: Arc<Reporter>,
    final_text: String,
    thought_text: String,
    current_agent_id: Option<String>,
    current_thought_id: Option<String>,
    tool_titles: HashMap<String, String>,
    usage: ContextUsage,
    compaction_seen: bool,
    update_count: usize,
    /// 角色规则下发轮：只留给模型，不把模型回复/思考/工具动作写进 transcript 或界面。
    silent: bool,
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
        config_id: &str,
        value: Value,
    ) -> Result<Value> {
        let handle = self.actor_handle(task_id, kind);
        let (tx, rx) = oneshot::channel();
        handle
            .tx
            .send(ActorMsg::SetConfig {
                config_id: config_id.to_string(),
                value,
                reply: tx,
            })
            .map_err(|_| anyhow!("ACP 会话已关闭"))?;
        rx.await.map_err(|_| anyhow!("ACP 会话已关闭"))?
    }

    pub async fn set_mode(&self, task_id: &str, kind: AgentKind, mode_id: &str) -> Result<Value> {
        let handle = self.actor_handle(task_id, kind);
        let (tx, rx) = oneshot::channel();
        handle
            .tx
            .send(ActorMsg::SetMode {
                mode_id: mode_id.to_string(),
                reply: tx,
            })
            .map_err(|_| anyhow!("ACP 会话已关闭"))?;
        rx.await.map_err(|_| anyhow!("ACP 会话已关闭"))?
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
                // 压缩后补发角色规则（非 systemPrompt 会话）。
                let refresh_brief = live
                    .as_ref()
                    .map(|l| l.needs_brief_refresh)
                    .unwrap_or(false);
                if refresh_brief {
                    if let Some(l) = live.as_mut() {
                        l.needs_brief_refresh = false;
                        let brief = l.last_brief.clone();
                        if !brief.trim().is_empty() {
                            let reporter = live_reporter(l);
                            let mut cancel_source: Option<String> = None;
                            if let Err(err) = refresh_brief_turn(
                                l,
                                &reporter,
                                &shared,
                                &events,
                                &task_id,
                                role,
                                &brief,
                                &mut cancel_source,
                            )
                            .await
                            {
                                eprintln!("[ACP] 压缩后补发角色规则失败：{err:#}");
                            }
                        }
                    }
                }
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
                config_id,
                value,
                reply,
            } => {
                let result = match live.as_mut() {
                    Some(l) => {
                        apply_config_option(l, &config_id, value, &shared, &events, &task_id, role)
                            .await
                    }
                    None => Err(anyhow!("会话尚未建立")),
                };
                let _ = reply.send(result);
            }
            ActorMsg::SetMode { mode_id, reply } => {
                let result = match live.as_mut() {
                    Some(l) => apply_mode(l, &mode_id, &shared, &events, &task_id, role).await,
                    None => Err(anyhow!("会话尚未建立")),
                };
                let _ = reply.send(result);
            }
        }
    }
    if let Some(live) = live.take() {
        live.shutdown().await;
    }
}

fn live_reporter(live: &Live) -> Arc<Reporter> {
    // reporter 只用于 transcript/时间线动作；在 refresh 场景用 console-only 兜底。
    let _ = live;
    Reporter::console_only()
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
        &job.reporter,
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
    if live.is_none() {
        let started = start_live(job, shared, events, task_id, role).await?;
        *live = Some(started);
        set_status(shared, events, task_id, role, "running", None);
    }
    let live_ref = live.as_mut().unwrap();
    apply_model_if_needed(live_ref, job, shared, events, task_id, role).await;
    if !live_ref.brief_delivered && !job.brief.trim().is_empty() {
        deliver_brief_via_prompt(
            live_ref,
            &job.brief,
            &job.reporter,
            shared,
            events,
            task_id,
            role,
        )
        .await?;
        live_ref.brief_delivered = true;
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
    ) -> Self {
        Self {
            conn,
            incoming,
            session_id: String::new(),
            cli,
            caps: Caps::default(),
            commands: Vec::new(),
            config_options: Vec::new(),
            modes: Vec::new(),
            current_mode: None,
            usage: None,
            brief_delivered: false,
            brief_is_system: false,
            model_via_set_model: false,
            applied_model: None,
            needs_brief_refresh: false,
            replaying: false,
            agent_info: None,
            capabilities_raw: None,
            task_dir: PathBuf::new(),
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
    job.reporter.info(&format!(
        "启动 {} ACP agent（{}）",
        role.label(),
        command::describe(&resolved, &args)
    ));
    let log_path = job.logs_dir.join(format!("acp-{}.jsonl", role.id()));
    let stderr_path = job.logs_dir.join(format!("acp-{}.stderr.log", role.id()));
    let cwd = match role {
        AgentKind::Pm => job.task_dir.clone(),
        AgentKind::Dev | AgentKind::Test => job.work_dir.clone(),
    };
    std::fs::create_dir_all(&cwd).ok();
    let handle = Connection::spawn(&resolved, &args, &cwd, &log_path, &stderr_path).await?;
    let mut live = Live::init_placeholder(handle.conn, handle.incoming, job.cli);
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
    job.reporter.info(&format!(
        "{} ACP 已连接：{}（load={} resume={} systemPrompt={}）",
        role.label(),
        init.get("agentInfo")
            .and_then(|info| info.get("title").or_else(|| info.get("name")))
            .and_then(Value::as_str)
            .unwrap_or("agent"),
        live.caps.load_session,
        live.caps.resume,
        live.caps.system_prompt
    ));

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
                    job.reporter.warn(&format!(
                        "恢复 {} 会话 {old_id} 失败，将新建会话：{}",
                        role.label(),
                        err.describe()
                    ));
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
                    job.reporter.warn(&format!(
                        "加载 {} 会话 {old_id} 失败，将新建会话：{}",
                        role.label(),
                        err.describe()
                    ));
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

fn apply_session_response(live: &mut Live, res: &Value) {
    let has_config_options = res.get("configOptions").is_some();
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

fn resolve_acp_command(
    agent: &AgentConfig,
    cli: CliKind,
) -> Result<(ResolvedCommand, Vec<String>)> {
    let explicit = agent.command.is_some();
    let mut cfg = agent.clone();
    if !explicit {
        match cli {
            CliKind::Codebuddy | CliKind::Opencode => {
                cfg.command = None;
            }
            CliKind::Pi => {
                cfg.command = Some(CommandSpec::Single("pi-acp".to_string()));
            }
        }
    }
    let resolved = command::resolve(&cfg, cli)?;
    let mut args = Vec::new();
    if !explicit {
        match cli {
            CliKind::Codebuddy => args.push("--acp".to_string()),
            CliKind::Opencode => args.push("acp".to_string()),
            CliKind::Pi => {}
        }
    }
    args.extend(agent.extra_args.iter().cloned());
    Ok((resolved, args))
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
                Err(err) => job
                    .reporter
                    .warn(&format!("设置 {} 模型 {model} 失败：{err:#}", role.label())),
            }
        } else {
            job.reporter.warn(&format!(
                "模型 {model} 不在 {} ACP 可选列表中，使用 agent 当前模型",
                role.label()
            ));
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
        let updated = json!({ "configOptions": live.config_options.clone(), "result": res });
        sync_shared(shared, live, true);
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
    let mut updated = res.clone();
    if let Some(options) = res.get("configOptions").and_then(Value::as_array) {
        live.config_options = options.clone();
        updated = json!({ "configOptions": options });
    }
    sync_shared(shared, live, true);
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
    sync_shared(shared, live, true);
    emit(
        events,
        task_id,
        role,
        "config",
        json!({ "currentModeId": mode_id, "result": res }),
    );
    Ok(res)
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
                    Err(_) => Err(RpcError::new(-32000, "ACP agent 连接已关闭")),
                };
            }
            note = incoming.recv() => {
                match note {
                    Some(note) => notes.push(note),
                    None => return Err(RpcError::new(-32000, "ACP agent 连接已关闭")),
                }
            }
            _ = &mut deadline => {
                return Err(RpcError::new(-32001, format!("{method} 超时")));
            }
        }
    }
}

async fn deliver_brief_via_prompt(
    live: &mut Live,
    brief: &str,
    reporter: &Arc<Reporter>,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> Result<()> {
    let mut cancel_source = None;
    let outcome = run_prompt_raw(
        live,
        reporter,
        shared,
        events,
        task_id,
        role,
        brief,
        "system",
        "brief",
        "BRIEF",
        &[],
        None,
        &mut cancel_source,
    )
    .await;
    match outcome {
        Ok(_) => Ok(()),
        Err(err) => Err(anyhow!("下发角色规则失败：{err:#}")),
    }
}

async fn refresh_brief_turn(
    live: &mut Live,
    reporter: &Arc<Reporter>,
    shared: &Arc<Mutex<Shared>>,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
    brief: &str,
    cancel_source: &mut Option<String>,
) -> Result<()> {
    run_prompt_raw(
        live,
        reporter,
        shared,
        events,
        task_id,
        role,
        brief,
        "system",
        "brief-refresh",
        "BRIEF",
        &[],
        None,
        cancel_source,
    )
    .await
    .map(|_| ())
}

fn run_prompt_turn<'a>(
    live: &'a mut Live,
    reporter: &'a Arc<Reporter>,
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
            reporter,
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
    reporter: &Arc<Reporter>,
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
    // 不支持 systemPrompt 的 agent 收到的是角色规则正文，挂上外层说明避免模型把它当用户提问执行。
    let brief_prompt = is_brief_prompt(source, stage);
    let sent_prompt = if brief_prompt {
        crate::prompts::render(crate::prompts::BRIEF_FRAME, &[("BRIEF", prompt)])
    } else {
        prompt.to_string()
    };
    // 记录本轮用户/框架消息到 transcript（brief 也是可见的内部规则消息，但用 system 类型）。
    let user_entry = json!({
        "at": timestamp(),
        "role": role.id(),
        "type": if source == "system" { "brief" } else { "user" },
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
        template: if source == "system" {
            "BRIEF".to_string()
        } else {
            template.to_string()
        },
        chars: sent_prompt.chars().count(),
        vars: if source == "system" {
            Vec::new()
        } else {
            vars.to_vec()
        },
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
        reporter: reporter.clone(),
        final_text: String::new(),
        thought_text: String::new(),
        current_agent_id: None,
        current_thought_id: None,
        tool_titles: HashMap::new(),
        usage: ContextUsage::default(),
        compaction_seen: false,
        update_count: 0,
        silent: brief_prompt,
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
    let turn_result: Result<Value> = loop {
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
                    Err(_) => Err(RpcError::new(-32000, "ACP agent 连接已关闭")),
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
                    Err(_) => Err(RpcError::new(-32000, "ACP agent 连接已关闭")),
                }),
                note = incoming.recv() => Step::Note(note),
            }
        };
        match step {
            Step::Response(result) => break result.map_err(|err| anyhow!(err.describe())),
            Step::Note(Some(note)) => {
                handle_live_incoming(live, &mut ctx, note, shared, events, task_id, role);
            }
            Step::Note(None) => break Err(anyhow!("ACP agent 连接已关闭")),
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
    live.incoming = incoming;

    // 收尾：把本轮缓冲的文本/思考落盘为完整记录，并保留文本供上层落聊天回复。
    let (final_text, _thought_text) =
        flush_turn_buffers(&live.task_dir, &mut ctx, events, task_id, role);

    if ctx.compaction_seen && !live.brief_is_system {
        live.needs_brief_refresh = true;
    }
    if let Some(tool_calls) = None::<Vec<Value>> {
        let _ = tool_calls;
    }

    let stop_reason = turn_result
        .as_ref()
        .ok()
        .and_then(|value| value.get("stopReason").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let cancelled = stop_reason == "cancelled" || cancel_fired;
    let mut error = turn_result.as_ref().err().map(|err| format!("{err:#}"));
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
    });
    if !ctx.silent {
        append_record(&live.task_dir, role, &end_entry);
        emit(events, task_id, role, "entry", end_entry);
    }
    if ctx.compaction_seen {
        emit(
            events,
            task_id,
            role,
            "compaction",
            json!({ "stage": stage, "needsBriefRefresh": live.needs_brief_refresh }),
        );
    }

    Ok(PromptOutcome {
        final_text,
        cancelled,
        error,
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
        if ctx.silent {
            return;
        }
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
    // 角色规则下发轮：模型只是确认收到规则，回复/思考/工具动作不进 transcript、
    // 不推给前端、不写时间线；只保留命令列表、配置与用量等会话状态更新。
    if ctx.silent
        && matches!(
            kind,
            "agent_message_chunk"
                | "agent_thought_chunk"
                | "user_message_chunk"
                | "tool_call"
                | "tool_call_update"
                | "plan"
                | "plan_update"
                | "plan_removed"
                | "notice"
                | "compaction_update"
                | "compaction_summary_chunk"
        )
    {
        if matches!(kind, "compaction_update" | "compaction_summary_chunk") {
            ctx.compaction_seen = true;
            ctx.usage.compacted = true;
        }
        return;
    }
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
            if let Some(prev) = ctx.current_agent_id.clone() {
                if prev != msg_id && !ctx.final_text.is_empty() {
                    // 保留累积文本，消息分片继续拼入同一轮的 final_text。
                }
            }
            ctx.current_agent_id = Some(msg_id.clone());
            ctx.final_text.push_str(&text);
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
            let detail = tool_detail(update);
            let label = if title.trim().is_empty() {
                format!("调用工具（{kind_name}）")
            } else {
                format!("调用工具：{}", title.trim())
            };
            ctx.reporter
                .action_with_detail(role.id(), &label, detail.as_deref());
            let entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "tool_call",
                "toolCallId": tool_call_id,
                "title": title,
                "kind": kind_name,
                "status": status,
                "content": update.get("content").cloned(),
            });
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "tool_call_update" => {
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
            if !status.is_empty() && !title.is_empty() {
                let label = format!("{}：{}", tool_status_label(&status), title.trim());
                ctx.reporter.action(role.id(), &label);
            }
            let entry = json!({
                "at": timestamp(),
                "role": role.id(),
                "type": "tool_call_update",
                "toolCallId": tool_call_id,
                "title": title,
                "status": status,
                "content": update.get("content").cloned(),
            });
            append_record(&task_dir, role, &entry);
            emit(events, task_id, role, "entry", entry);
        }
        "plan" | "plan_update" | "plan_removed" => {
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
            live.commands = update
                .get("availableCommands")
                .or_else(|| update.get("available_commands"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Ok(mut guard) = shared.lock() {
                guard.snapshot.commands = live.commands.clone();
            }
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
                if let Ok(mut guard) = shared.lock() {
                    guard.snapshot.current_mode = live.current_mode.clone();
                }
                emit(
                    events,
                    task_id,
                    role,
                    "config",
                    json!({ "currentModeId": mode }),
                );
            }
        }
        "config_option_update" => {
            let options = update
                .get("configOptions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !options.is_empty() {
                live.config_options = options.clone();
                if let Ok(mut guard) = shared.lock() {
                    guard.snapshot.config_options = options.clone();
                }
            }
            emit(events, task_id, role, "config", update.clone());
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
            live.commands = update
                .get("availableCommands")
                .or_else(|| update.get("available_commands"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
        }
        "config_option_update" => {
            if let Some(options) = update.get("configOptions").and_then(Value::as_array) {
                live.config_options = options.clone();
            }
        }
        "current_mode_update" => {
            if let Some(mode) = update.get("currentModeId").and_then(Value::as_str) {
                live.current_mode = Some(mode.to_string());
            }
        }
        "usage_update" => {
            live.usage = Some(update.clone());
        }
        _ => {}
    }
}

fn is_brief_prompt(source: &str, stage: &str) -> bool {
    source == "system" && matches!(stage, "brief" | "brief-refresh")
}

fn take_turn_buffers(ctx: &mut TurnCtx) -> (String, String) {
    let (final_text, thought_text) = take_turn_text(&mut ctx.final_text, &mut ctx.thought_text);
    ctx.current_agent_id = None;
    ctx.current_thought_id = None;
    (final_text, thought_text)
}

fn take_turn_text(final_text: &mut String, thought_text: &mut String) -> (String, String) {
    (std::mem::take(final_text), std::mem::take(thought_text))
}

fn flush_turn_buffers(
    task_dir: &Path,
    ctx: &mut TurnCtx,
    events: &broadcast::Sender<SessionEvent>,
    task_id: &str,
    role: AgentKind,
) -> (String, String) {
    let (final_text, thought_text) = take_turn_buffers(ctx);
    if ctx.silent {
        return (String::new(), String::new());
    }
    if !final_text.trim().is_empty() {
        let entry = json!({
            "at": timestamp(),
            "role": role.id(),
            "type": "agent",
            "stage": ctx.stage,
            "source": ctx.source,
            "text": final_text.trim(),
        });
        append_record(&task_dir, role, &entry);
        emit(events, task_id, role, "entry", entry);
    }
    if !thought_text.trim().is_empty() {
        let entry = json!({
            "at": timestamp(),
            "role": role.id(),
            "type": "thought",
            "text": thought_text.trim(),
        });
        append_record(&task_dir, role, &entry);
        emit(events, task_id, role, "entry", entry);
    }
    (final_text, thought_text)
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

fn tool_detail(update: &Value) -> Option<String> {
    if let Some(title) = update.get("title").and_then(Value::as_str)
        && !title.trim().is_empty()
    {
        // 标题已经进了 text；详情优先展示输入参数或内容。
    }
    if let Some(raw) = update.get("rawInput") {
        let text = raw.to_string();
        if text != "null" && !text.is_empty() {
            return Some(truncate_detail(&text));
        }
    }
    let content = update.get("content")?;
    let text = content_text(Some(content));
    if text.trim().is_empty() {
        None
    } else {
        Some(truncate_detail(text.trim()))
    }
}

fn truncate_detail(text: &str) -> String {
    crate::protocol::one_line(text, 600)
}

fn tool_status_label(status: &str) -> &'static str {
    match status {
        "in_progress" => "工具执行中",
        "completed" => "工具完成",
        "failed" => "工具失败",
        "pending" => "工具等待",
        _ => "工具状态",
    }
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

    #[test]
    fn only_role_rule_prompts_are_silent_brief_turns() {
        assert!(is_brief_prompt("system", "brief"));
        assert!(is_brief_prompt("system", "brief-refresh"));
        assert!(!is_brief_prompt("user", "manual"));
        assert!(!is_brief_prompt("framework", "dev-1"));
    }

    #[test]
    fn flush_turn_buffers_skips_recording_for_silent_turn() {
        let dir = std::env::temp_dir().join(format!(
            "ai-team-silent-turn-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&dir);
        let (events, _) = broadcast::channel(8);
        let reporter = Reporter::new(&dir).expect("创建 reporter");
        let mut ctx = TurnCtx {
            stage: "brief".to_string(),
            source: "system".to_string(),
            reporter,
            final_text: "已了解".to_string(),
            thought_text: "想一下".to_string(),
            current_agent_id: None,
            current_thought_id: None,
            tool_titles: HashMap::new(),
            usage: ContextUsage::default(),
            compaction_seen: false,
            update_count: 0,
            silent: true,
        };
        let (text, thought) = flush_turn_buffers(&dir, &mut ctx, &events, "t1", AgentKind::Dev);
        assert!(text.is_empty());
        assert!(thought.is_empty());
        assert!(ctx.final_text.is_empty());
        assert!(SessionManager::read_transcript(&dir, AgentKind::Dev).is_empty());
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
}
