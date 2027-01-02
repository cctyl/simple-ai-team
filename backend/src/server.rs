//! Web 服务：REST API + SSE 实时事件 + 静态页面托管。

use crate::acp::{SessionManager, SessionSnapshot};
use crate::agent::AgentKind;
use crate::chat::{self, ChatMessage};
use crate::config::{AgentSettings, CliKind, LoadedConfig, Role, normalize};
use crate::opener;
use crate::orchestrator::Runner;
use crate::prompts;
use crate::state::{
    Artifacts, GoalState, PlanState, PlanStep, RoleSignal, StageStatus, StepStatus, TaskState,
    Transition,
};
use crate::store::{SettingsStore, WorkspaceRecord, workspace_seq};
use crate::timeline::{EventBus, Reporter, TimelineEvent};
use crate::workspace::{self, FileEntry, TaskWorkspace};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Redirect, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use tower_http::{
    cors::{Any, CorsLayer},
    services::{ServeDir, ServeFile},
};

pub struct AppState {
    /// 运行时配置。设置面板保存后热加载；执行中的操作持快照，不受影响。
    cfg: std::sync::RwLock<LoadedConfig>,
    /// 旧布局任务根目录（历史会话仍在 `root/task-*`）。
    root: PathBuf,
    /// 工作区注册表（SQLite），保存用户打开过的项目目录。
    store: SettingsStore,
    bus: Arc<EventBus>,
    locks: Locks,
    chat_locks: Locks,
    /// 正在手动压缩的角色（taskId → pm/dev）。
    ///
    /// 压缩是旁路操作，不改变状态机，所以 `status` 体现不出来；但界面必须能恢复
    /// 「压缩中」——切到别的会话再切回来、或者刷新页面，都不能装作没事发生。
    compacting: Mutex<HashMap<String, CompactFlags>>,
    /// 后台长任务的取消通道。值是「谁触发的停止」（"user"/"pm"），
    /// 沿通道送到 agent 收尾层做归因，不再把所有停止都记成「用户手动暂停」。
    /// 同时带一个单调递增的注册序号：换单时旧任务收尾不能误删新注册的任务句柄。
    jobs: Mutex<HashMap<String, JobHandle>>,
    /// 正在回复的聊天的取消通道；不能覆盖 jobs，否则会误杀开发。
    chats: Mutex<HashMap<String, watch::Sender<Option<String>>>>,
    /// 任务句柄的注册序号，每次 register_job 递增。
    job_seq: AtomicU64,
    /// PM 通过控制接口登记的意图，等聊天请求收尾后再执行。
    intents: Mutex<HashMap<String, Intent>>,
    /// 换单标记：`/control/dev` 替换执行中的开发时，记下被替换那一代任务句柄的
    /// 注册序号。旧 runner 收尾时据此区分「换单」与「真的出错」——换单时任务
    /// 会先被停掉、`last_error` 里留下停止原因，目标模式不能把它当成失败。
    replacing_dev: Mutex<HashMap<String, u64>>,
    /// 正在跑「目标 / 清单追问」的会话：追问会等聊天锁，同一会话不能排两轮。
    advance_checks: Mutex<HashSet<String>>,
    /// 每个任务一把 PM 串行锁：同一个 PM 会话不允许两个进程同时跑。
    pm_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// 控制接口基地址（写进 PM 提示词）。
    control_url: String,
    /// 建会话串行化：同一秒内的并发请求不能再挑到同一个任务目录。
    create_gate: tokio::sync::Mutex<()>,
    /// 客户端幂等键 → 已建任务 ID，短时间内重复提交直接复用。
    created: Mutex<HashMap<String, (String, std::time::Instant)>>,
    /// 本次进程启动的标识（毫秒时间戳）：`/health` 回给前端，用来识别「后端重启过」。
    instance: u64,
    /// 各工作区最近一次技能副本同步结果（workspace_id → 状态），右侧面板展示。
    skill_sync: Mutex<HashMap<String, crate::skills::SkillSyncStatus>>,
    /// 各任务 PM 成功调用控制接口的序号：信号通知回合据此判断「PM 是否真的行动了」。
    action_seqs: Mutex<HashMap<String, u64>>,
}

/// 追问（目标 / 执行清单）在途标记的自动清理：成功、放弃、出错任何一条退出路径都要放开，
/// 否则这个会话再也等不到下一次追问。
struct AdvanceCheckSlot<'a> {
    app: &'a AppState,
    id: &'a str,
}

impl Drop for AdvanceCheckSlot<'_> {
    fn drop(&mut self) {
        self.app.end_advance_check(self.id);
    }
}

/// 一个后台长任务的取消句柄：信号通道 + 注册序号。
///
/// 序号用于 `clear_job` 的按代清理：换单时旧 runner 收尾时若发现表里已经
/// 是新一轮注册，就不删——否则会把刚启动的新任务的可停止能力抹掉。
struct JobHandle {
    tx: watch::Sender<Option<String>>,
    seq: u64,
    /// 谁在跑这个长任务（"pm" / "dev"）：停止信号按角色路由时用它区分，
    /// 不必去读 state.json（register_job 早于 begin_job 落盘，读盘会漏）。
    agent: String,
}

/// 停止来源。随取消通道送到 agent 收尾层，保证事件归因不失真。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopSource {
    User,
    Pm,
}

impl StopSource {
    fn as_str(self) -> &'static str {
        match self {
            StopSource::User => "user",
            StopSource::Pm => "pm",
        }
    }

    fn from_str(raw: &str) -> Self {
        if raw == "pm" {
            StopSource::Pm
        } else {
            StopSource::User
        }
    }
}

/// 按角色停止时要依次尝试的任务登记名。
///
/// 一个会话在 jobs 表里最多登记一个长任务，登记名是**启动**它的角色。开发整链
/// （开发 → PM 检查 → 开发修复 → PM 交付汇报）是连续跑在同一个句柄里的，登记名
/// 永远是 `dev`；轮到 PM 检查时，PM 的停止键必须能停下这个登记名为 `dev` 的句柄，
/// 所以这时把两个登记名都列为候选。`stage_agent` 取自 state.json 的 `job.agent`。
fn stop_labels(target: &str, stage_agent: Option<&str>) -> &'static [&'static str] {
    const PM_ONLY: &[&str] = &["pm"];
    const DEV_ONLY: &[&str] = &["dev"];
    const TEST_ONLY: &[&str] = &["test"];
    // 整链任务：先试 PM 自己的登记（写文档/画原型/说明书），再试正处在 PM 阶段的整链。
    const PM_OR_CHAIN: &[&str] = &["pm", "dev"];
    // 测试阶段同理：独立重测句柄登记名是 `test`，开发整链里的测试阶段登记名仍是 `dev`。
    const TEST_OR_CHAIN: &[&str] = &["test", "dev"];
    match target {
        "dev" => DEV_ONLY,
        "test" if stage_agent == Some("test") => TEST_OR_CHAIN,
        "test" => TEST_ONLY,
        "pm" if stage_agent == Some("pm") => PM_OR_CHAIN,
        _ => PM_ONLY,
    }
}

/// PM 通过控制接口登记的意图：直接开发，或先整理文档等用户审核。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntentKind {
    Dev,
    Plan,
    Prototype,
    /// `/control/retest`：检查已通过后只跑（或重跑）独立测试；聊天中受理，等本轮结束执行。
    Test,
    /// `/control/test`：PM 直接把测试派给独立测试角色（不经过开发与检查）；聊天中受理，等本轮结束执行。
    TestDirect,
    /// `/control/deliver`：PM 主动确认交付。
    Deliver,
}

/// PM 通过 `/control/dev`、`/control/plan` 登记的意图。
#[derive(Debug, Clone)]
struct Intent {
    kind: IntentKind,
    /// `/control/prototype` 独有：本次原型的功能名，用来建
    /// `docs/prototype/<日期>-<功能名>/` 目录；空则退回原型根目录（旧行为）。
    feature: String,
    fresh: bool,
    /// PM 的任务书正文，派发开发时落成 `assign/ASSIGN.md`。
    goal: String,
    /// PM 自述的派发理由，写进任务书末尾。
    reason: String,
    /// `/control/dev` 独有：PM 判断需要干净上下文（用户明说切新会话，或新需求与
    /// 已交付功能完全无关）时为 true，框架派发前让开发丢弃旧 CLI 会话。
    new_session: bool,
    /// `/control/dev` 独有：执行清单的步骤号。清单进行中省略时由框架绑定当前步，
    /// 保证「一次派单 = 一步」；编号与当前步不符直接拒绝。
    step: Option<u32>,
}

impl AppState {
    /// 取当前配置快照（克隆开销可忽略：仅路径与少量标量）。
    fn cfg(&self) -> LoadedConfig {
        self.cfg.read().expect("配置读取锁不应中毒").clone()
    }

    // ---------- 技能副本同步 ----------

    /// 同步一个工作区的技能副本并记录结果。阻塞调用，请放后台任务里跑。
    fn sync_workspace_skills(&self, workspace_id: &str, meta_root: &std::path::Path) {
        let global_dir = crate::skills::global_skills_dir(&self.cfg().base_dir);
        let assignments = match self.store.assignments_for_workspace(workspace_id) {
            Ok(items) => items,
            Err(err) => {
                self.record_skill_sync(workspace_id, false, format!("读取技能分配失败：{err:#}"));
                return;
            }
        };
        match crate::skills::sync_workspace(&global_dir, meta_root, &assignments) {
            Ok(()) => self.record_skill_sync(workspace_id, true, String::new()),
            Err(err) => self.record_skill_sync(workspace_id, false, format!("{err:#}")),
        }
    }

    fn record_skill_sync(&self, workspace_id: &str, ok: bool, message: String) {
        if !ok {
            eprintln!("[技能同步] 工作区 {workspace_id} 失败：{message}");
        }
        let status = crate::skills::SkillSyncStatus {
            at: crate::state::timestamp(),
            ok,
            message,
        };
        if let Ok(mut map) = self.skill_sync.lock() {
            map.insert(workspace_id.to_string(), status);
        }
    }

    /// 后台同步一个工作区，不阻塞调用方。
    fn spawn_skill_sync(self: &Arc<Self>, workspace_id: &str, meta_root: std::path::PathBuf) {
        let app = self.clone();
        let ws_id = workspace_id.to_string();
        tokio::spawn(async move {
            app.sync_workspace_skills(&ws_id, &meta_root);
        });
    }

    /// 后台同步全部已登记工作区（技能配置变更后广播）。
    fn spawn_skill_sync_all(self: &Arc<Self>) {
        let Ok(workspaces) = self.store.list_workspaces() else {
            return;
        };
        for record in workspaces {
            let meta_root = workspace::meta_base(std::path::Path::new(&record.path));
            self.spawn_skill_sync(&record.id, meta_root);
        }
    }

    /// 幂等键对应的已建任务（十分钟内有效）。
    fn cached_create(&self, key: &str) -> Option<String> {
        let cache = self.created.lock().ok()?;
        cache
            .get(key)
            .filter(|(_, at)| at.elapsed().as_secs() < 600)
            .map(|(id, _)| id.clone())
    }

    fn remember_create(&self, key: &str, task_id: &str) {
        let Ok(mut cache) = self.created.lock() else {
            return;
        };
        cache.retain(|_, (_, at)| at.elapsed().as_secs() < 600);
        cache.insert(
            key.to_string(),
            (task_id.to_string(), std::time::Instant::now()),
        );
    }

    fn store_cfg(&self, loaded: LoadedConfig) {
        *self.cfg.write().expect("配置写入锁不应中毒") = loaded;
    }

    /// 注册后台长任务的取消通道。通道值是「谁触发的停止」，供 agent 收尾归因。
    /// `agent` 标明谁在跑（"pm"/"dev"），停止信号按角色路由时用它区分。
    fn register_job(&self, id: &str, agent: &str) -> (watch::Receiver<Option<String>>, u64) {
        let (tx, rx) = watch::channel(None);
        let seq = self.job_seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.jobs.lock().expect("任务信号锁不应中毒").insert(
            id.to_string(),
            JobHandle {
                tx,
                seq,
                agent: agent.to_string(),
            },
        );
        (rx, seq)
    }

    /// 按注册序号清理：只删自己那一代，换单后旧任务收尾不会抹掉新任务句柄。
    fn clear_job(&self, id: &str, seq: u64) {
        let mut jobs = self.jobs.lock().expect("任务信号锁不应中毒");
        if jobs.get(id).map(|handle| handle.seq) == Some(seq) {
            jobs.remove(id);
        }
    }

    /// 注册聊天回复的取消通道；与 jobs 分开，互不覆盖。
    fn register_chat(&self, id: &str) -> watch::Receiver<Option<String>> {
        let (tx, rx) = watch::channel(None);
        self.chats
            .lock()
            .expect("聊天信号锁不应中毒")
            .insert(id.to_string(), tx);
        rx
    }

    fn clear_chat(&self, id: &str) {
        self.chats.lock().expect("聊天信号锁不应中毒").remove(id);
    }

    /// 该任务是否正在后台回复聊天。刷新页面不影响后台执行，前端据此显示「PM 正在思考」。
    fn chat_running(&self, id: &str) -> bool {
        self.chats
            .lock()
            .expect("聊天信号锁不应中毒")
            .contains_key(id)
    }

    /// 找到该会话里正在跑的、属于指定角色的后台长任务，返回注册序号。
    fn job_seq_for(&self, id: &str, agent: &str) -> Option<u64> {
        self.jobs
            .lock()
            .ok()?
            .get(id)
            .filter(|handle| handle.agent == agent)
            .map(|handle| handle.seq)
    }

    /// 按角色停止后台长任务：只停属于该角色的那一个，把停止来源送进通道。
    /// dev / pm 长任务都在 jobs 表里，靠 JobHandle.agent 区分。
    fn signal_stop_job(&self, id: &str, source: StopSource, agent: &str) -> Option<u64> {
        let mut jobs = self.jobs.lock().expect("任务信号锁不应中毒");
        let (tx, seq) = match jobs.get(id) {
            Some(handle) if handle.agent == agent => (handle.tx.clone(), handle.seq),
            _ => return None,
        };
        // 从表里移除后再发信号：停止是一次性动作，且禁止旧 runner 收尾误删新句柄。
        jobs.remove(id);
        drop(jobs);
        // tx.send 即使接收端已丢弃也无害（进程已结束），但保留返回值语义。
        let _ = tx.send(Some(source.as_str().to_string()));
        Some(seq)
    }

    /// 聊天收尾事件：前端据此刷新对话并结束「PM 正在思考」。
    fn publish_chat_event(&self, id: &str, text: String) {
        self.bus.publish(TimelineEvent {
            task_id: id.to_string(),
            at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind: "chat".to_string(),
            agent: Some("pm".to_string()),
            text,
            seq: None,
            detail: None,
        });
    }

    /// 对话文件被追加了一条消息：只通知前端「重读聊天记录」。
    ///
    /// 与 `publish_chat_event` 的区别：那条表示「PM 这一轮回复结束」，前端会顺带
    /// 收尾转圈；这条是纯粹的同步信号（控制接口写系统事件、压缩回执等旁路动作
    /// 用），不参与任何流程判定，只让新消息当场显示出来。
    fn publish_sync_event(&self, id: &str) {
        self.bus.publish(TimelineEvent {
            task_id: id.to_string(),
            at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind: "sync".to_string(),
            agent: None,
            text: "对话已更新".to_string(),
            seq: None,
            detail: None,
        });
    }

    /// 标记某个角色的压缩状态；任何角色都不在压时把整条记录删掉。
    fn set_compacting(&self, id: &str, target: AgentKind, on: bool) {
        let Ok(mut map) = self.compacting.lock() else {
            return;
        };
        let flags = map.entry(id.to_string()).or_default();
        match target {
            AgentKind::Dev => flags.dev = on,
            AgentKind::Test => flags.test = on,
            AgentKind::Pm => flags.pm = on,
        }
        if !flags.is_on() {
            map.remove(id);
        }
    }

    fn compacting(&self, id: &str) -> CompactFlags {
        self.compacting
            .lock()
            .map(|map| map.get(id).copied().unwrap_or_default())
            .unwrap_or_default()
    }

    /// 旁路操作（手动压缩）的结果提示：走 info 事件，前端据此结束「压缩中」并弹提示。
    ///
    /// 只在 reporter 建不起来（日志目录不可写）时兜底用；正常路径写时间线。
    fn publish_notice(&self, id: &str, text: String) {
        self.bus.publish(TimelineEvent {
            task_id: id.to_string(),
            at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind: "info".to_string(),
            agent: None,
            text,
            seq: None,
            detail: None,
        });
    }

    /// 按角色停止：`target` 指明停谁——
    /// - `"dev"`：只停开发长任务（遥测面板的开发者停止键）；
    /// - `"pm"`：PM 聊天回复 + PM 侧长任务（写文档/画原型/检查/说明书），
    ///   都在「PM 名下」，用户按键时按当前实际在跑的那个停。
    ///
    /// `stage_agent` 是台账里当前子阶段属于谁（state.json 的 `job.agent`）：
    /// 开发整链（开发 → PM 检查 → 开发修复 → PM 交付汇报）在 jobs 表里只登记
    /// 一次、登记名永远是启动它的 dev，轮到 PM 检查时只有它能说明「此刻是 PM
    /// 在跑」。没有它，PM 检查期间按 PM 的停止键会被误判成「PM 没在做事」。
    ///
    /// 停止来源（user/pm）随信号送进取消通道，agent 收尾时按它写归因。
    fn signal_stop_targeted(
        &self,
        id: &str,
        source: &str,
        target: &str,
        stage_agent: Option<&str>,
    ) -> bool {
        let source = StopSource::from_str(source);
        // 长任务在 jobs 表（按登记名找），聊天回复在 chats 表。
        // 用户按键时两者可能只有一个在跑，优先停长任务，再停聊天。
        for label in stop_labels(target, stage_agent) {
            if self.job_seq_for(id, label).is_none() {
                continue;
            }
            let Some(_seq) = self.signal_stop_job(id, source, label) else {
                continue;
            };
            let what = if target == "test" || *label == "test" {
                "测试执行"
            } else if *label == "dev" && target == "dev" {
                "开发"
            } else {
                "PM 的长任务"
            };
            self.publish_stop_event(id, source, what);
            return true;
        }
        // 聊天只属于 PM：开发停止键不碰它。
        if target == "pm" {
            if let Some(tx) = self.chats.lock().expect("聊天信号锁不应中毒").remove(id) {
                let hit = tx.send(Some(source.as_str().to_string())).is_ok();
                if hit {
                    self.publish_stop_event(id, source, "PM 这一轮回复");
                    return true;
                }
            }
        }
        false
    }

    /// 停止的即时受理回执（只发总线、不落盘）。
    ///
    /// 「谁停了谁」的权威留痕由收尾层 `Runner::manual_stop` 按取消通道里的
    /// 来源写进台账 / 对话 / 时间线；这里只给界面一条即时反馈，避免两条
    /// 同因事件重复显示，也避免信号层把归因写死。
    fn publish_stop_event(&self, id: &str, source: StopSource, target: &str) {
        let by = match source {
            StopSource::User => "用户",
            StopSource::Pm => "PM",
        };
        self.bus.publish(TimelineEvent {
            task_id: id.to_string(),
            at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind: "info".to_string(),
            agent: None,
            text: format!("已受理{by}的停止请求（{target}），进程正在安全终止"),
            seq: None,
            detail: None,
        });
    }

    /// 是否有 agent 正在为这个会话执行。
    /// 记录一次 PM 成功的控制接口调用（信号通知回合据此判断是否已行动）。
    fn bump_action(&self, id: &str) {
        if let Ok(mut map) = self.action_seqs.lock() {
            let slot = map.entry(id.to_string()).or_insert(0);
            *slot = slot.saturating_add(1);
        }
    }

    fn action_seq(&self, id: &str) -> u64 {
        self.action_seqs
            .lock()
            .ok()
            .and_then(|map| map.get(id).copied())
            .unwrap_or(0)
    }

    fn is_executing(&self, id: &str) -> bool {
        let job = self
            .jobs
            .lock()
            .map(|jobs| jobs.contains_key(id))
            .unwrap_or(false);
        let chat = self
            .chats
            .lock()
            .map(|chats| chats.contains_key(id))
            .unwrap_or(false);
        job || chat
    }

    /// 取该任务的 PM 串行锁。
    fn pm_gate(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self.pm_gates.lock().expect("PM 锁表不应中毒");
        gates
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// 登记 PM 的意图；同类型重复登记以最新一次为准（例如同一轮内修正文档目标）。
    /// 不同类型的 PM 长任务（文档/原型/重测）不允许互相覆盖，由 `register_intent`
    /// 提前返回 409，避免「/plan 已受理却被同轮 /prototype 静默顶掉」。
    #[allow(clippy::too_many_arguments)]
    fn set_intent(
        &self,
        id: &str,
        kind: IntentKind,
        feature: &str,
        fresh: bool,
        goal: &str,
        reason: &str,
        new_session: bool,
        step: Option<u32>,
    ) {
        if let Ok(mut intents) = self.intents.lock() {
            intents.insert(
                id.to_string(),
                Intent {
                    kind,
                    feature: feature.to_string(),
                    fresh,
                    goal: goal.to_string(),
                    reason: reason.to_string(),
                    new_session,
                    step,
                },
            );
        }
    }

    /// 取出意图（取出即清空，保证只执行一次）。
    fn take_intent(&self, id: &str) -> Option<Intent> {
        self.intents.lock().ok()?.remove(id)
    }

    /// 当前挂起（已受理、尚未执行）的意图类型；没有则 None。
    fn pending_intent_kind(&self, id: &str) -> Option<IntentKind> {
        self.intents.lock().ok()?.get(id).map(|intent| intent.kind)
    }

    /// 记下「这一代开发任务即将被换单替掉」。
    fn mark_replacing_dev(&self, id: &str, seq: u64) {
        if let Ok(mut map) = self.replacing_dev.lock() {
            map.insert(id.to_string(), seq);
        }
    }

    /// 旧开发收尾时消费换单标记：命中的话，这次收尾是换单导致的停止，不是失败。
    fn take_replacing_dev(&self, id: &str, seq: u64) -> bool {
        let Ok(mut map) = self.replacing_dev.lock() else {
            return false;
        };
        if map.get(id) == Some(&seq) {
            map.remove(id);
            true
        } else {
            false
        }
    }

    /// 抢占「本会话正在目标 / 清单追问」的标记；已有追问在跑时返回 false。
    fn begin_advance_check(&self, id: &str) -> bool {
        self.advance_checks
            .lock()
            .map(|mut set| set.insert(id.to_string()))
            .unwrap_or(false)
    }

    fn end_advance_check(&self, id: &str) {
        if let Ok(mut set) = self.advance_checks.lock() {
            set.remove(id);
        }
    }

    /// 扫描范围：已登记工作区 + 旧布局根目录。
    fn scopes(&self) -> Vec<workspace::WorkspaceScope> {
        workspace::workspace_scopes(&self.store, &self.root)
    }
}

/// 哪些角色正在手动压缩。按角色分开记：压 PM 时开发按钮不该跟着转。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CompactFlags {
    pm: bool,
    dev: bool,
    test: bool,
}

impl CompactFlags {
    fn is_on(self) -> bool {
        self.pm || self.dev || self.test
    }
}

#[derive(Clone, Default)]
struct Locks(Arc<Mutex<HashSet<String>>>);

impl Locks {
    fn try_acquire(&self, id: &str) -> Option<LockGuard> {
        let mut set = self.0.lock().ok()?;
        if !set.insert(id.to_string()) {
            return None;
        }
        Some(LockGuard {
            set: self.0.clone(),
            id: id.to_string(),
        })
    }
}

struct LockGuard {
    set: Arc<Mutex<HashSet<String>>>,
    id: String,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.set.lock() {
            set.remove(&self.id);
        }
    }
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    fn internal(err: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskDto {
    id: String,
    title: String,
    status: String,
    status_label: String,
    actor: String,
    busy: bool,
    reject_count: u32,
    max_reject_count: u32,
    pm_session_id: String,
    dev_session_id: Option<String>,
    /// 会话绑定的 PM / 开发 CLI 类型（旧会话回落到当前设置）。
    pm_cli: String,
    dev_cli: String,
    /// 会话实际使用的模型（空串 = 交给 CLI 自选）。
    pm_model: String,
    dev_model: String,
    /// true = PM / 开发正在执行，此时不能换 agent（改模型不受限）。
    agents_locked: bool,
    /// true = 刚换过 PM agent、新 agent 还没聊过：没有可压缩的新会话上下文。
    pm_full_replay: bool,
    /// 会话所属工作区；旧会话固定为 `legacy`。
    workspace_id: String,
    /// 代码所在的目标目录。
    work_dir: String,
    /// 软删除：文件仍在磁盘上，只是不再出现在会话列表。
    hidden: bool,
    /// 当前正在执行的长任务（一行状态文案由它和 status 派生）。
    job: Option<JobDto>,
    created_at: String,
    updated_at: String,
    last_error: Option<String>,
    artifacts: Artifacts,
    history: Vec<Transition>,
    has_chat: bool,
    /// 是否正在后台回复聊天（刷新页面后前端据此恢复「PM 正在思考」）。
    chat_running: bool,
    /// 测试角色的独立会话；没跑过测试为 null。
    test_session_id: Option<String>,
    /// 测试角色绑定的 CLI 类型；没有单独配置时跟随开发。
    test_cli: String,
    /// 测试角色的会话级模型（空串 = 跟随设置面板「测试」一栏）。
    test_model: String,
    /// 正在手动压缩哪个角色（刷新页面、切走再切回都据此恢复「压缩中」）。
    compacting_pm: bool,
    compacting_dev: bool,
    compacting_test: bool,
    /// 目标模式：没开过为 null；开了之后按 `status` 区分进行中 / 已结束。
    goal: Option<GoalState>,
    /// 执行清单：没提交过为 null；与目标模式相互独立。
    plan: Option<PlanState>,
    /// PM 宣告「卡住、需要用户做什么」的任务级说明；`None` = 没有挂起。
    blocked_note: Option<String>,
    /// true = 任务正挂起等用户（任务级卡点或清单当前步卡住），框架不再催办。
    waiting_for_user: bool,
    /// 各角色最近一次上下文用量（`sessions/<role>.usage.json`，只有几个数字）。
    ///
    /// 统计量随任务详情常驻下发，三个角色标签开局就有用量；
    /// 按需加载只留给真正大的数据（transcript / 轮次 / 提示词全文记录）。
    role_usage: RoleUsageDto,
    /// 三个角色 ACP 会话的运行态（`idle`/`connecting`/`running`/`error`）与排队数。
    ///
    /// 角色标签的运行指示（转圈/排队数）只看这一份，不依赖该角色的快照
    /// 是否被按需加载过：测试正在跑而用户停在 PM 页签时也要立刻显示。
    role_status: RoleStatusDto,
    /// 提示词注入记录条数（`logs/prompts.jsonl` 非空行数），徽标不用等整表记录加载。
    prompt_count: usize,
}

/// 单个角色的上下文用量：只取 used / size 两个数字。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct UsageDto {
    used: u64,
    size: Option<u64>,
}

/// 三个角色的用量表；角色还没跑过为 null。
#[derive(Debug, Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
struct RoleUsageDto {
    pm: Option<UsageDto>,
    dev: Option<UsageDto>,
    test: Option<UsageDto>,
}

/// 单个角色的运行态：ACP 会话状态 + 排队数。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RoleRuntimeDto {
    status: String,
    queued: usize,
}

/// 三个角色的运行态表；没有存活 ACP actor 的角色按 idle 处理。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RoleStatusDto {
    pm: RoleRuntimeDto,
    dev: RoleRuntimeDto,
    test: RoleRuntimeDto,
}

fn role_runtime(id: &str, kind: AgentKind) -> RoleRuntimeDto {
    SessionManager::global()
        .snapshot(id, kind)
        .map(|snapshot| RoleRuntimeDto {
            status: snapshot.status,
            queued: snapshot.queued,
        })
        .unwrap_or_else(|| RoleRuntimeDto {
            status: "idle".to_string(),
            queued: 0,
        })
}

/// 从内存里的 ACP 会话快照取三个角色的运行态（不读文件、不拉起 agent）。
fn role_status_dto(id: &str) -> RoleStatusDto {
    RoleStatusDto {
        pm: role_runtime(id, AgentKind::Pm),
        dev: role_runtime(id, AgentKind::Dev),
        test: role_runtime(id, AgentKind::Test),
    }
}

/// 从落盘的 usage 文件（ACP `usage_update` 原文）里取出 used / size。
fn usage_from_file(path: &std::path::Path) -> Option<UsageDto> {
    let raw = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let used = value.get("used")?.as_u64()?;
    Some(UsageDto {
        used,
        size: value.get("size").and_then(|size| size.as_u64()),
    })
}

/// 读三个角色的 `sessions/<role>.usage.json`。文件只有几十字节，会话 actor
/// 每次 `usage_update` 都会重写（`write_usage`），这里照最新落盘值下发。
fn role_usage_dto(ws: &TaskWorkspace) -> RoleUsageDto {
    let read =
        |role: &str| usage_from_file(&ws.root.join("sessions").join(format!("{role}.usage.json")));
    RoleUsageDto {
        pm: read("pm"),
        dev: read("dev"),
        test: read("test"),
    }
}

/// 统计 `logs/prompts.jsonl` 的非空行数：只数行不解析内容。
fn count_prompt_lines(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path)
        .map(|raw| raw.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
}

/// 一行状态用的运行态信息。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct JobDto {
    kind: String,
    agent: String,
    label: String,
    started_at: String,
    elapsed_sec: i64,
}

fn job_dto(job: &crate::state::JobState) -> JobDto {
    let elapsed_sec = chrono::NaiveDateTime::parse_from_str(&job.started_at, "%Y-%m-%d %H:%M:%S")
        .map(|started| {
            let now = chrono::Local::now().naive_local();
            (now - started).num_seconds().max(0)
        })
        .unwrap_or(0);
    JobDto {
        kind: job.kind.clone(),
        agent: job.agent.clone(),
        label: job.label().to_string(),
        started_at: job.started_at.clone(),
        elapsed_sec,
    }
}

fn status_key(status: StageStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// 「能不能换 agent」的唯一依据：这个会话在 agent 侧有没有已经建立会话。
///
/// 证据任意一条成立就不能换：
/// 1. 聊天记录里已有任意一条记录（user / pm / event / report 都算）——
///    `/plan`、`/prototype` 这类动作只写 event，不会有 user 行；
/// 2. ACP 会话已经启动过：落下了角色 transcript（`sessions/<role>.jsonl`）、
///    提示词记录（`logs/prompts.jsonl`）或原始协议日志（`logs/acp-*.jsonl`），
///    能覆盖「会话刚建立、聊天记录还没落盘」的时序窗口；旧布局的 `.prompt.md` 继续兼容。
///
/// 注意不要用「有没有用户发言」判断：没有用户发言不等于 agent 侧没有会话。
fn agent_has_run(ws: &TaskWorkspace) -> bool {
    if crate::chat::has_any_record(&ws.chat_path()) {
        return true;
    }
    if ws.logs_dir().join("prompts.jsonl").is_file() {
        return true;
    }
    let sessions_dir = ws.root.join("sessions");
    if ["pm", "dev", "test"]
        .iter()
        .any(|role| sessions_dir.join(format!("{role}.jsonl")).is_file())
    {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(ws.logs_dir()) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_string();
        (name.starts_with("acp-") && name.ends_with(".jsonl")) || name.ends_with(".prompt.md")
    })
}

fn task_dto(
    state: &TaskState,
    ws: &TaskWorkspace,
    chat_running: bool,
    cfg: &LoadedConfig,
    compacting: CompactFlags,
) -> TaskDto {
    // 聊天记录只读一遍：标题兜底和「是否已开始聊天」都靠它。
    let first_user = crate::chat::first_user_text(&ws.chat_path());
    // 老会话的标题还停在「新会话」：用聊天记录里的第一条用户消息兜底。
    let title = if state.title.trim() == crate::state::DEFAULT_TITLE {
        first_user
            .as_deref()
            .map(crate::state::title_from_message)
            .unwrap_or_else(|| state.title.clone())
    } else {
        state.title.clone()
    };
    TaskDto {
        id: state.task_id.clone(),
        title,
        status: status_key(state.status),
        status_label: state.status.label().to_string(),
        actor: state.status.actor().to_string(),
        busy: state.status.is_busy(),
        reject_count: state.reject_count,
        max_reject_count: state.max_reject_count,
        pm_session_id: state.pm_session_id.clone(),
        dev_session_id: state.dev_session_id.clone(),
        // 旧会话没有绑定字段：展示当前设置的值，用户改一次就落盘绑定。
        pm_cli: state
            .pm_cli
            .unwrap_or_else(|| cfg.config.pm.cli_kind(CliKind::Pi))
            .as_str()
            .to_string(),
        dev_cli: state
            .dev_cli
            .unwrap_or_else(|| cfg.config.dev.cli_kind(CliKind::Codebuddy))
            .as_str()
            .to_string(),
        pm_model: state
            .pm_model
            .clone()
            .unwrap_or_else(|| cfg.config.pm.model.clone().unwrap_or_default()),
        dev_model: state
            .dev_model
            .clone()
            .unwrap_or_else(|| cfg.config.dev.model.clone().unwrap_or_default()),
        // 只有没人在跑时才允许换 agent：换 PM 会重开会话并全量回放聊天记录，
        // 换开发则从全新上下文开始（PM 的文档就是开发的全部输入）。
        agents_locked: state.status.is_busy() || chat_running,
        pm_full_replay: state.pm_full_replay,
        // 归属以扫描到的目录为准（`ws.workspace_id` 由调用方按 scope 填入）；
        // state.json 里的历史值只是兜底——工作区记录被移除后又重新打开会拿到新 ID。
        workspace_id: ws
            .workspace_id
            .clone()
            .or_else(|| state.workspace_id.clone())
            .unwrap_or_else(|| workspace::LEGACY_WORKSPACE_ID.to_string()),
        work_dir: ws.code_display(),
        hidden: state.hidden,
        job: state.job.as_ref().map(job_dto),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
        last_error: state.last_error.clone(),
        artifacts: state.artifacts.clone(),
        history: state.history.clone(),
        has_chat: ws.chat_path().is_file(),
        chat_running,
        test_session_id: state.test_session_id.clone(),
        test_cli: state
            .test_cli
            .unwrap_or_else(|| {
                cfg.config
                    .test
                    .cli_kind(state.dev_cli.unwrap_or(CliKind::Pi))
            })
            .as_str()
            .to_string(),
        // 与 pm/dev 一致：没有会话级覆盖时回退到设置面板「测试」一栏的默认值，
        // 否则新会话在界面上总显示「默认模型」，让人以为设置没生效。
        test_model: state
            .test_model
            .clone()
            .unwrap_or_else(|| cfg.config.test.model.clone().unwrap_or_default()),
        compacting_pm: compacting.pm,
        compacting_dev: compacting.dev,
        compacting_test: compacting.test,
        goal: state.goal.clone(),
        plan: state.plan.clone(),
        // PM 宣告「卡住、需要用户做什么」的任务级说明；null = 没有挂起。
        blocked_note: state.blocked_note.clone(),
        // true = 任务正挂起等用户（任务级卡点或清单当前步卡住），框架不再催办。
        waiting_for_user: state.waiting_for_user(),
        role_usage: role_usage_dto(ws),
        role_status: role_status_dto(&state.task_id),
        prompt_count: count_prompt_lines(&ws.logs_dir().join("prompts.jsonl")),
    }
}

fn open_ws(app: &AppState, id: &str) -> Result<TaskWorkspace, ApiError> {
    workspace::find_task(&app.store, &app.root, id)
        .ok_or_else(|| ApiError::not_found(format!("任务不存在：{id}")))
}

fn load_state(ws: &TaskWorkspace) -> Result<TaskState, ApiError> {
    TaskState::load(&ws.state_path())
        .map_err(|err| ApiError::internal(format!("读取状态失败：{err:#}")))
}

async fn health(State(app): State<Arc<AppState>>) -> Json<serde_json::Value> {
    // `instance` 是本次进程启动的时间戳兼标识：前端心跳拿它比对，一旦变了就知道
    // 后端重启过，断线期间的总线回放不可信，必须整体重拉数据。
    Json(json!({ "ok": true, "instance": app.instance }))
}

async fn list_tasks(State(app): State<Arc<AppState>>) -> Result<Json<Vec<TaskDto>>, ApiError> {
    let mut items = Vec::new();
    for scope in app.scopes() {
        for mut ws in TaskWorkspace::list(&scope.meta).unwrap_or_default() {
            let Ok(state) = TaskState::load(&ws.state_path()) else {
                continue;
            };
            // 软删除的会话不再列出，但文件、日志都还在磁盘上。
            if state.hidden {
                continue;
            }
            // 会话就在这个目录下被扫出来，归属由目录决定，不认 state.json 里的旧 ID。
            ws.workspace_id = Some(scope.workspace_id.clone());
            items.push(task_dto(
                &state,
                &ws,
                app.chat_running(&ws.task_id),
                &app.cfg(),
                app.compacting(&ws.task_id),
            ));
        }
    }
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(Json(items))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceDto {
    id: String,
    name: String,
    /// 目标项目目录（旧布局下是任务根目录）。
    path: String,
    /// 目录是否还存在；不存在时会话仍可查看，但不能继续跑。
    exists: bool,
    legacy: bool,
    session_count: usize,
    last_opened_at: Option<String>,
}

/// `GET /api/workspaces`：左侧分组用的工作区列表（含旧布局分组）。
async fn list_workspaces(
    State(app): State<Arc<AppState>>,
) -> Result<Json<Vec<WorkspaceDto>>, ApiError> {
    let records: HashMap<String, WorkspaceRecord> = app
        .store
        .list_workspaces()
        .unwrap_or_default()
        .into_iter()
        .map(|record| (record.id.clone(), record))
        .collect();

    let mut items = Vec::new();
    for scope in app.scopes() {
        let mut session_count = 0;
        for ws in TaskWorkspace::list(&scope.meta).unwrap_or_default() {
            if let Ok(state) = TaskState::load(&ws.state_path()) {
                if !state.hidden {
                    session_count += 1;
                }
            }
        }
        // 旧布局没有任务时不显示这个分组，避免占用侧栏。
        if scope.legacy && session_count == 0 {
            continue;
        }
        let exists = scope.path.is_dir();
        let record = records.get(&scope.workspace_id);
        items.push(WorkspaceDto {
            id: scope.workspace_id.clone(),
            name: scope.display(),
            path: workspace::display_path(&scope.path),
            exists,
            legacy: scope.legacy,
            session_count,
            last_opened_at: record.map(|record| record.last_opened_at.clone()),
        });
    }
    Ok(Json(items))
}

#[derive(Debug, Deserialize)]
struct OpenWorkspace {
    path: String,
    #[serde(default)]
    name: Option<String>,
}

/// `POST /api/workspaces`：打开一个目录作为工作区。目录只登记一次。
async fn open_workspace(
    State(app): State<Arc<AppState>>,
    Json(req): Json<OpenWorkspace>,
) -> Result<Json<WorkspaceDto>, ApiError> {
    let dir = workspace::canonical_dir(&req.path)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let meta = workspace::meta_base(&dir);
    std::fs::create_dir_all(&meta)
        .map_err(|err| ApiError::bad_request(format!("无法创建 {}：{err}", meta.display())))?;
    // 真正写一次探针：只读目录要在打开时就拒绝，而不是等创建会话再失败。
    let probe = meta.join(".write-test");
    std::fs::write(&probe, b"ok")
        .map_err(|err| ApiError::bad_request(format!("目录不可写：{err}")))?;
    let _ = std::fs::remove_file(&probe);

    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_workspace_name(&dir));
    let record = app
        .store
        .upsert_workspace(&workspace::display_path(&dir), &name)
        .map_err(|err| ApiError::internal(format!("登记工作区失败：{err:#}")))?;

    let session_count = TaskWorkspace::list(&meta)
        .unwrap_or_default()
        .into_iter()
        .filter(|ws| {
            TaskState::load(&ws.state_path())
                .map(|state| !state.hidden)
                .unwrap_or(false)
        })
        .count();
    // 打开项目时后台同步一次技能副本；不阻塞打开动作本身。
    app.spawn_skill_sync(&record.id, meta);
    Ok(Json(WorkspaceDto {
        id: record.id,
        name: record.name,
        path: workspace::display_path(&dir),
        exists: true,
        legacy: false,
        session_count,
        last_opened_at: Some(record.last_opened_at),
    }))
}

#[derive(Debug, Deserialize)]
struct OpenExternal {
    /// explorer / vscode / terminal；留空按文件管理器处理。
    #[serde(default)]
    target: String,
}

// ---------- 技能管理（设置页 + 右侧面板） ----------

#[derive(Debug, Deserialize)]
struct ImportSkillBody {
    path: String,
}

#[derive(Debug, Deserialize)]
struct RegisterSkillBody {
    /// 不带 `path` 时为登记磁盘上已有的技能目录。
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AssignSkillBody {
    #[serde(default)]
    pm: bool,
    #[serde(default)]
    dev: bool,
    #[serde(default)]
    test: bool,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SkillDto {
    name: String,
    source: &'static str,
    workspace_id: Option<String>,
    description: String,
    files: usize,
    pm_enabled: bool,
    dev_enabled: bool,
    test_enabled: bool,
    /// 登记行是否存在（磁盘上有、库里没登记的目录也会出现在工作区列表里）。
    registered: bool,
    on_disk: bool,
    /// `SKILL.md` 绝对路径；不在磁盘上时为空。
    skill_md: String,
}

fn global_skills_dir_of(app: &AppState) -> std::path::PathBuf {
    crate::skills::global_skills_dir(&app.cfg().base_dir)
}

/// `GET /api/skills`：全局技能列表（登记行 join 磁盘扫描）。
async fn list_skills(
    State(app): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let global_dir = global_skills_dir_of(&app);
    let on_disk: HashMap<String, crate::skills::SkillBrief> =
        crate::skills::scan_skills(&global_dir)
            .into_iter()
            .map(|brief| (brief.name.clone(), brief))
            .collect();
    let records: HashMap<String, crate::store::SkillRecord> = app
        .store
        .list_skills()
        .map_err(ApiError::internal)?
        .into_iter()
        .filter(|record| record.source == crate::skills::SkillSource::Global)
        .map(|record| (record.name.clone(), record))
        .collect();
    // 登记行 ∪ 磁盘目录：手工放进全局库的技能（未登记）也出现在列表里，
    // 勾选即自动登记，不需要单独的「登记」动作。
    let mut names: Vec<&String> = records.keys().collect();
    for name in on_disk.keys() {
        if !records.contains_key(name) {
            names.push(name);
        }
    }
    names.sort();
    let items: Vec<SkillDto> = names
        .into_iter()
        .map(|name| {
            let record = records.get(name);
            let brief = on_disk.get(name);
            SkillDto {
                skill_md: if brief.is_some() {
                    global_dir.join(name).join("SKILL.md").display().to_string()
                } else {
                    String::new()
                },
                source: "global",
                workspace_id: None,
                description: brief
                    .map(|brief| brief.description.clone())
                    .unwrap_or_default(),
                files: brief.map(|brief| brief.files).unwrap_or(0),
                registered: record.is_some(),
                on_disk: brief.is_some(),
                name: name.clone(),
                pm_enabled: record.map(|r| r.pm_enabled).unwrap_or(false),
                dev_enabled: record.map(|r| r.dev_enabled).unwrap_or(false),
                test_enabled: record.map(|r| r.test_enabled).unwrap_or(false),
            }
        })
        .collect();
    Ok(Json(json!({ "skills": items })))
}

/// `POST /api/skills/import`：从本地目录导入技能到全局库，导入后全工作区广播同步。
async fn import_global_skill(
    State(app): State<Arc<AppState>>,
    Json(req): Json<ImportSkillBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let src = workspace::canonical_dir(&req.path)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    // 先登记（重名冲突在碰磁盘之前就能报出来），再拷贝；拷贝失败回滚登记。
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ApiError::bad_request("源路径没有目录名"))?
        .to_string();
    app.store
        .insert_skill(&name, crate::skills::SkillSource::Global, None)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let brief = crate::skills::import_skill(&src, &global_skills_dir_of(&app)).map_err(|err| {
        let _ = app.store.delete_skill(&name, None);
        ApiError::bad_request(format!("{err:#}"))
    })?;
    app.spawn_skill_sync_all();
    Ok(Json(json!({ "name": brief.name, "files": brief.files })))
}

/// `DELETE /api/skills/{name}`：删全局库目录与登记行，全工作区广播同步。
async fn delete_global_skill(
    State(app): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !crate::skills::valid_name(&name) {
        return Err(ApiError::bad_request("技能名不合法"));
    }
    let dir = global_skills_dir_of(&app).join(&name);
    let deleted_row = app
        .store
        .delete_skill(&name, None)
        .map_err(ApiError::internal)?;
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)
            .map_err(|err| ApiError::internal(format!("删除技能目录失败：{err}")))?;
    } else if !deleted_row {
        return Err(ApiError::not_found(format!("全局技能不存在：{name}")));
    }
    app.spawn_skill_sync_all();
    Ok(Json(json!({ "ok": true })))
}

/// `PUT /api/skills/{name}/assign`：全局技能对 PM / 开发的勾选（一处勾选全项目生效）。
/// 磁盘上有目录但还没登记的技能，勾选即自动登记。
async fn assign_global_skill(
    State(app): State<Arc<AppState>>,
    Path(name): Path<String>,
    Json(req): Json<AssignSkillBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !crate::skills::valid_name(&name) {
        return Err(ApiError::bad_request("技能名不合法"));
    }
    app.store
        .set_skill_assign(
            &name,
            crate::skills::SkillSource::Global,
            None,
            req.pm,
            req.dev,
            req.test,
        )
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    app.spawn_skill_sync_all();
    Ok(Json(json!({ "ok": true })))
}

/// `GET /api/workspaces/{id}/skills`：本工作区已加载的技能副本（右侧面板数据源）。
async fn list_workspace_skills(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let scope = workspace_scope(&app, &id)?;
    let skills_dir = crate::skills::workspace_skills_dir(&scope.meta);
    let assignments = app
        .store
        .assignments_for_workspace(&id)
        .map_err(ApiError::internal)?;
    let project_names: Vec<&str> = assignments
        .iter()
        .filter(|a| a.source == crate::skills::SkillSource::Project)
        .map(|a| a.name.as_str())
        .collect();
    let global_names: Vec<&crate::skills::SkillAssignment> = assignments
        .iter()
        .filter(|a| a.source == crate::skills::SkillSource::Global)
        .collect();
    // 来源判定以同步清单为准：清单里的是框架写入的全局副本，其余（登记为项目级、
    // 或用户手放的同名目录）都是项目级——不然同名项目目录会被全局登记行盖住，界面认错来源。
    let owned = crate::skills::owned_copies(&skills_dir);
    let mut items: Vec<SkillDto> = crate::skills::scan_skills(&skills_dir)
        .into_iter()
        .map(|brief| {
            let name = brief.name.clone();
            let is_project = project_names.contains(&name.as_str()) || !owned.contains(&name);
            let global = global_names.iter().find(|a| a.name == name);
            let (pm_on, dev_on, test_on) = if is_project {
                let assignment = assignments
                    .iter()
                    .find(|a| a.name == name && a.source == crate::skills::SkillSource::Project);
                (
                    assignment.map(|a| a.pm_enabled).unwrap_or(false),
                    assignment.map(|a| a.dev_enabled).unwrap_or(false),
                    assignment.map(|a| a.test_enabled).unwrap_or(false),
                )
            } else {
                (
                    global.map(|a| a.pm_enabled).unwrap_or(false),
                    global.map(|a| a.dev_enabled).unwrap_or(false),
                    global.map(|a| a.test_enabled).unwrap_or(false),
                )
            };
            SkillDto {
                skill_md: skills_dir
                    .join(&name)
                    .join("SKILL.md")
                    .display()
                    .to_string(),
                source: if is_project { "project" } else { "global" },
                workspace_id: if is_project { Some(id.clone()) } else { None },
                description: brief.description,
                files: brief.files,
                // 未登记 ≠ 不是项目级：手放进来的目录也是项目级，只是还没进库。
                // 只有真正存在登记行（项目级或全局）才算已登记，否则界面上「未登记」永远出不来。
                registered: project_names.contains(&name.as_str()) || global.is_some(),
                on_disk: true,
                name,
                pm_enabled: pm_on,
                dev_enabled: dev_on,
                test_enabled: test_on,
            }
        })
        .collect();
    // 全局库里「还没同步到本项目」的技能也要列出来：全局有技能但右栏显示 0，
    // 用户会以为全局技能丢了。没分配给任何角色的全局技能本来就不会同步出项目副本，
    // 这里按全局库补齐，标 on_disk=false，前端显示「未同步」。
    let global_dir = crate::skills::global_skills_dir(&app.cfg().base_dir);
    let present: std::collections::HashSet<String> =
        items.iter().map(|skill| skill.name.clone()).collect();
    let mut global_assignments = app.store.list_skills().map_err(ApiError::internal)?;
    global_assignments.retain(|a| a.source == crate::skills::SkillSource::Global);
    for brief in crate::skills::scan_skills(&global_dir) {
        if present.contains(brief.name.as_str()) {
            continue;
        }
        let assignment = global_assignments.iter().find(|a| a.name == brief.name);
        items.push(SkillDto {
            skill_md: global_dir
                .join(&brief.name)
                .join("SKILL.md")
                .display()
                .to_string(),
            source: "global",
            workspace_id: None,
            description: brief.description,
            files: brief.files,
            registered: assignment.is_some(),
            on_disk: false,
            name: brief.name,
            pm_enabled: assignment.map(|a| a.pm_enabled).unwrap_or(false),
            dev_enabled: assignment.map(|a| a.dev_enabled).unwrap_or(false),
            test_enabled: assignment.map(|a| a.test_enabled).unwrap_or(false),
        });
    }
    let sync = app
        .skill_sync
        .lock()
        .ok()
        .and_then(|map| map.get(&id).cloned());
    Ok(Json(
        json!({ "skills": items, "sync": sync, "skillsDir": skills_dir.display().to_string() }),
    ))
}

/// `POST /api/workspaces/{id}/skills/import`：导入或登记项目级技能。
async fn import_workspace_skill(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<RegisterSkillBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let scope = workspace_scope(&app, &id)?;
    let skills_dir = crate::skills::workspace_skills_dir(&scope.meta);
    let name = match &req.path {
        Some(path) => {
            let src = workspace::canonical_dir(path)
                .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
            app.store
                .insert_skill(
                    &name_from_dir(&src)?,
                    crate::skills::SkillSource::Project,
                    Some(&id),
                )
                .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
            crate::skills::import_skill(&src, &skills_dir).map_err(|err| {
                let _ = app
                    .store
                    .delete_skill(&name_from_dir(&src).unwrap_or_default(), Some(&id));
                ApiError::bad_request(format!("{err:#}"))
            })?
        }
        None => {
            let name = req.name.trim().to_string();
            if !crate::skills::valid_name(&name) {
                return Err(ApiError::bad_request("技能名不合法"));
            }
            let skill_md = skills_dir.join(&name).join("SKILL.md");
            if !skill_md.is_file() {
                return Err(ApiError::not_found(format!(
                    "工作区里没有这个技能目录：{}",
                    skills_dir.join(&name).display()
                )));
            }
            app.store
                .insert_skill(&name, crate::skills::SkillSource::Project, Some(&id))
                .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
            crate::skills::SkillBrief {
                name,
                description: String::new(),
                files: 0,
            }
        }
    };
    app.spawn_skill_sync(&id, scope.meta);
    Ok(Json(json!({ "name": name.name })))
}

/// `DELETE /api/workspaces/{id}/skills/{name}`：删项目级技能目录与登记行。
/// 「未登记」也会出现在右栏列表里（磁盘有目录、库里没行），删它时登记行本来就不存在，
/// 不能因此判 404——只要目录还在就允许删。
async fn delete_workspace_skill(
    State(app): State<Arc<AppState>>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let scope = workspace_scope(&app, &id)?;
    if !crate::skills::valid_name(&name) {
        return Err(ApiError::bad_request("技能名不合法"));
    }
    let skills_dir = crate::skills::workspace_skills_dir(&scope.meta);
    // 框架同步下来的全局副本由分配决定：删了下次同步又回来，引导去设置页。
    if crate::skills::owned_copies(&skills_dir).contains(&name) {
        return Err(ApiError::bad_request(format!(
            "「{name}」是全局技能同步下来的副本，请在「设置 → 技能管理」里取消分配或删除全局技能"
        )));
    }
    let removed_row = app
        .store
        .delete_skill(&name, Some(&id))
        .map_err(ApiError::internal)?;
    let dir = skills_dir.join(&name);
    let had_dir = dir.is_dir();
    if !removed_row && !had_dir {
        return Err(ApiError::not_found(format!("技能不存在：{name}")));
    }
    if had_dir {
        std::fs::remove_dir_all(&dir)
            .map_err(|err| ApiError::internal(format!("删除技能目录失败：{err}")))?;
    }
    app.spawn_skill_sync(&id, scope.meta);
    Ok(Json(json!({ "ok": true })))
}

/// `PUT /api/workspaces/{id}/skills/{name}/assign`：项目级技能的勾选（仅本工作区）。
async fn assign_workspace_skill(
    State(app): State<Arc<AppState>>,
    Path((id, name)): Path<(String, String)>,
    Json(req): Json<AssignSkillBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let scope = workspace_scope(&app, &id)?;
    app.store
        .set_skill_assign(
            &name,
            crate::skills::SkillSource::Project,
            Some(&id),
            req.pm,
            req.dev,
            req.test,
        )
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    app.spawn_skill_sync(&id, scope.meta);
    Ok(Json(json!({ "ok": true })))
}

fn workspace_scope(app: &AppState, id: &str) -> Result<workspace::WorkspaceScope, ApiError> {
    app.scopes()
        .into_iter()
        .find(|scope| scope.workspace_id == id)
        .ok_or_else(|| ApiError::not_found(format!("工作区不存在：{id}")))
}

fn name_from_dir(dir: &std::path::Path) -> Result<String, ApiError> {
    dir.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .ok_or_else(|| ApiError::bad_request("源路径没有目录名"))
}

/// `POST /api/workspaces/{id}/open`：用外部程序打开工作区目录。
async fn open_workspace_external(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<OpenExternal>,
) -> Result<StatusCode, ApiError> {
    let target = opener::OpenTarget::parse(&req.target)
        .ok_or_else(|| ApiError::bad_request(format!("不支持的外部程序：{}", req.target)))?;
    let scope = app
        .scopes()
        .into_iter()
        .find(|scope| scope.workspace_id == id)
        .ok_or_else(|| ApiError::not_found("工作区不存在，请重新打开目录"))?;
    opener::open_path(&scope.path, target)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/tasks/{id}/open`：用系统默认文件管理器打开本会话的产物目录
/// （`<项目>/.ai-team/task-*`，docs / report / logs 都在这里）。
async fn open_task_dir(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    opener::open_path(&ws.root, opener::OpenTarget::Explorer)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/workspaces/{id}`：只移除注册表记录，会话与项目目录都不动。
///
/// 移除后这个目录不再被扫描，会话暂时从列表消失；下次重新打开同一目录，
/// 会话仍按 `.ai-team/task-*` 扫描回来（归属由目录决定，见 [`list_tasks`]）。
async fn remove_workspace(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if id == workspace::LEGACY_WORKSPACE_ID {
        return Err(ApiError::bad_request("旧布局分组不能移除"));
    }
    let record = app
        .store
        .find_workspace(&id)
        .map_err(|err| ApiError::internal(format!("读取工作区失败：{err:#}")))?
        .ok_or_else(|| ApiError::not_found(format!("工作区不存在：{id}")))?;
    let meta = workspace::meta_base(std::path::Path::new(&record.path));
    // 执行中的会话不能随工作区一起藏起来：记录删掉后就再也定位不到它了。
    let busy = TaskWorkspace::list(&meta)
        .unwrap_or_default()
        .into_iter()
        .filter(|ws| {
            TaskState::load(&ws.state_path())
                .map(|state| state.status.is_busy())
                .unwrap_or(false)
                || app.is_executing(&ws.task_id)
        })
        .count();
    if busy > 0 {
        return Err(ApiError::conflict(format!(
            "该工作区下还有 {busy} 个会话正在执行，先暂停再移除工作区"
        )));
    }
    app.store
        .remove_workspace(&id)
        .map_err(|err| ApiError::internal(format!("移除工作区失败：{err:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

fn default_workspace_name(dir: &std::path::Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| workspace::display_path(dir))
}

#[derive(Debug, Deserialize)]
struct BrowseQuery {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Breadcrumb {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DirEntryDto {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowseDto {
    path: String,
    parent: Option<String>,
    breadcrumb: Vec<Breadcrumb>,
    entries: Vec<DirEntryDto>,
    drives: Vec<String>,
    /// 该目录下是否已经存在 `.ai-team`（前端可提示“已有 N 个会话”）。
    has_meta: bool,
}

/// `GET /api/browse?path=`：只列子目录，不返回文件内容。
async fn browse_dir(
    State(_app): State<Arc<AppState>>,
    Query(query): Query<BrowseQuery>,
) -> Result<Json<BrowseDto>, ApiError> {
    let raw = query.path.unwrap_or_default();
    let raw = raw.trim();
    let start = if raw.is_empty() {
        home_dir().ok_or_else(|| ApiError::bad_request("请填写要浏览的目录路径"))?
    } else {
        std::path::PathBuf::from(raw)
    };

    let dir = if start.is_absolute() {
        std::fs::canonicalize(&start)
            .map_err(|_| ApiError::not_found(format!("目录不存在：{}", start.display())))?
    } else {
        return Err(ApiError::bad_request("请填写绝对路径"));
    };
    if !dir.is_dir() {
        return Err(ApiError::bad_request(format!(
            "不是目录：{}",
            dir.display()
        )));
    }

    let mut entries = Vec::new();
    if let Ok(read) = std::fs::read_dir(&dir) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || is_noise_dir(&name) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            entries.push(DirEntryDto {
                path: workspace::display_path(&entry.path()),
                name,
            });
        }
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries.truncate(500);

    let mut breadcrumb = Vec::new();
    for ancestor in dir.ancestors() {
        // 盘符根（`C:/`）没有 file_name，直接用去掉尾斜杠的绝对路径当名字。
        let name = ancestor
            .file_name()
            .map(|part| part.to_string_lossy().to_string())
            .unwrap_or_else(|| {
                workspace::display_path(ancestor)
                    .trim_end_matches('/')
                    .to_string()
            });
        breadcrumb.push(Breadcrumb {
            name,
            path: workspace::display_path(ancestor),
        });
    }
    breadcrumb.reverse();

    Ok(Json(BrowseDto {
        path: workspace::display_path(&dir),
        parent: dir
            .parent()
            .map(|parent| workspace::display_path(parent))
            .filter(|parent| !parent.is_empty()),
        breadcrumb,
        entries,
        drives: available_drives(),
        has_meta: dir.join(workspace::META_DIR).is_dir(),
    }))
}

fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_dir())
}

fn is_noise_dir(name: &str) -> bool {
    matches!(
        name,
        "node_modules" | "$RECYCLE.BIN" | "System Volume Information" | "__pycache__" | ".git"
    )
}

/// 盘符列表（Windows）。只有浏览接口用，用来在弹窗里切换磁盘。
fn available_drives() -> Vec<String> {
    #[cfg(windows)]
    {
        ('A'..='Z')
            .filter_map(|letter| {
                let root = format!("{letter}:\\");
                std::path::Path::new(&root).is_dir().then_some(root)
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".to_string()]
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTask {
    #[serde(default)]
    title: Option<String>,
    /// 会话所属工作区（用户先「打开目录」，再在这个目录下建会话）。
    #[serde(default)]
    workspace_id: Option<String>,
    /// 客户端为一次点击生成的幂等键：重复提交（双击、自动重试）只建一个会话。
    #[serde(default)]
    request_id: Option<String>,
}

async fn create_task(
    State(app): State<Arc<AppState>>,
    Json(req): Json<CreateTask>,
) -> Result<Json<TaskDto>, ApiError> {
    let title = req
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| crate::state::DEFAULT_TITLE.to_string());
    let request_id = req
        .request_id
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string);
    let workspace_id = req
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ApiError::bad_request("请先打开一个工作目录，再新建会话"))?;
    if workspace_id == workspace::LEGACY_WORKSPACE_ID {
        return Err(ApiError::bad_request(
            "旧布局分组只能查看历史会话，不能新建；请先打开一个目录",
        ));
    }
    let record = app
        .store
        .find_workspace(&workspace_id)
        .map_err(|err| ApiError::internal(format!("读取工作区失败：{err:#}")))?
        .ok_or_else(|| ApiError::not_found(format!("工作区不存在：{workspace_id}")))?;
    let work_dir = std::path::PathBuf::from(&record.path);
    if !work_dir.is_dir() {
        return Err(ApiError::bad_request(format!(
            "工作目录不存在：{}",
            record.path
        )));
    }

    // 建会话整体串行：并发请求排队进来，后到者要么命中幂等键，要么拿到下一个目录编号。
    let _gate = app.create_gate.lock().await;
    if let Some(key) = request_id.as_deref() {
        if let Some(task_id) = app.cached_create(key) {
            let ws = open_ws(&app, &task_id)?;
            let state = load_state(&ws)?;
            return Ok(Json(task_dto(
                &state,
                &ws,
                app.chat_running(&task_id),
                &app.cfg(),
                app.compacting(&task_id),
            )));
        }
    }

    // 同一工作区里如果已有「刚创建、一句话没说」的空会话，直接返回它：
    // 无论重复触发来自哪里（双击、重试、网络重发），都不会冒出第二个空会话。
    // 真正想开新会话时，只要在旧会话里说过话，这里就不再拦。
    let meta = workspace::meta_base(std::path::Path::new(&record.path));
    for candidate in TaskWorkspace::list(&meta).unwrap_or_default() {
        let Ok(mut state) = load_state(&candidate) else {
            continue;
        };
        if state.hidden
            || state.workspace_id.as_deref() != Some(record.id.as_str())
            || state.status != StageStatus::Chatting
            || state.status.is_busy()
            || app.is_executing(&candidate.task_id)
        {
            continue;
        }
        // 跑过一次的会话（哪怕只是点过生成文档）就不再复用，避免把已有进度顶掉。
        if agent_has_run(&candidate) {
            continue;
        }
        if !created_within_minutes(&state.created_at, 10) {
            continue;
        }
        // 空会话可以被「新建会话」复用：顺手把绑定刷新成当前设置，
        // 这样「设置里改了默认 agent → 新建会话」立刻生效（它还没开始聊天）。
        let cfg = app.cfg();
        let pm_cli = cfg.config.pm.cli_kind(CliKind::Pi);
        let dev_cli = cfg.config.dev.cli_kind(CliKind::Codebuddy);
        if state.pm_cli != Some(pm_cli) || state.dev_cli != Some(dev_cli) {
            state.bind_agents(pm_cli, dev_cli);
            state.pm_session_id = format!("{}-pm", state.task_id);
            state.dev_session_id = None;
            if let Err(err) = state.save(&candidate.state_path()) {
                eprintln!("[建会话] 刷新空会话的 agent 绑定失败：{err:#}");
            }
        }
        return Ok(Json(task_dto(
            &state,
            &candidate,
            app.chat_running(&candidate.task_id),
            &cfg,
            app.compacting(&candidate.task_id),
        )));
    }

    let seq = workspace_seq(&record.id);
    let ws = TaskWorkspace::create_in(&work_dir, seq, Some(&record.id), Some(&title))
        .map_err(ApiError::internal)?;
    std::fs::write(ws.chat_path(), "").map_err(ApiError::internal)?;
    let mut runner = Runner::start_session(
        &app.cfg(),
        ws.clone(),
        &title,
        Some(app.bus.clone()),
        app.control_url.clone(),
    )
    .map_err(ApiError::internal)?;
    runner.set_pm_gate(app.pm_gate(&ws.task_id));
    if let Some(key) = request_id.as_deref() {
        app.remember_create(key, &ws.task_id);
    }
    Ok(Json(task_dto(
        &runner.state,
        &ws,
        app.chat_running(&ws.task_id),
        &app.cfg(),
        app.compacting(&ws.task_id),
    )))
}

/// `DELETE /api/tasks/{id}`：软删除。任务目录与项目文件一律保留。
async fn delete_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let mut state = load_state(&ws)?;
    if state.hidden {
        return Ok(Json(task_dto(
            &state,
            &ws,
            app.chat_running(&id),
            &app.cfg(),
            app.compacting(&id),
        )));
    }
    if state.status.is_busy() || app.is_executing(&id) {
        return Err(ApiError::conflict(
            "会话正在执行，请先停止并等它停下来再删除",
        ));
    }
    // 占锁做一次互斥检查，避免删到一半被别的操作拉起执行。
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("会话正在执行，请稍候"))?;

    state.set_hidden(true);
    state.save(&ws.state_path()).map_err(ApiError::internal)?;
    // 会话删掉后没人再管它拉起的进程，顺手停掉避免残留监听端口；
    // 但台账是工作区共享的，只能认领本会话拉起的那些，别误杀别的会话在用的服务。
    let _ = crate::procs::stop_for_owner(&ws, &id);
    // 草稿离开列表就没意义了，顺手删行，避免孤儿数据越攒越多。
    let _ = app.store.clear_draft(&id);
    let _ = chat::append(
        &ws.chat_path(),
        &ChatMessage::new("event", "会话已从列表删除（文件仍保留在 .ai-team 下）"),
    );
    app.publish_sync_event(&id);
    drop(guard);
    Ok(Json(task_dto(
        &state,
        &ws,
        app.chat_running(&id),
        &app.cfg(),
        app.compacting(&id),
    )))
}

async fn get_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    Ok(Json(task_dto(
        &state,
        &ws,
        app.chat_running(&id),
        &app.cfg(),
        app.compacting(&id),
    )))
}

#[derive(Debug, Deserialize)]
struct RenameTask {
    title: String,
}

async fn rename_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<RenameTask>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let title = req.title.trim().to_string();
    if title.is_empty() {
        return Err(ApiError::bad_request("标题不能为空"));
    }
    let mut state = load_state(&ws)?;
    state.set_title(title.clone());
    state.updated_at = crate::state::timestamp();
    state.save(&ws.state_path()).map_err(ApiError::internal)?;
    let _ = std::fs::write(ws.root.join("logs/task.txt"), format!("{title}\n"));
    Ok(Json(task_dto(
        &state,
        &ws,
        app.chat_running(&id),
        &app.cfg(),
        app.compacting(&id),
    )))
}

#[derive(Debug, Deserialize)]
struct AgentPatch {
    /// `pi` / `codebuddy`；省略表示只改模型。
    #[serde(default)]
    cli: Option<String>,
    /// 模型标识；空串表示交回 CLI 自选。省略表示不改。
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AgentsUpdate {
    #[serde(default)]
    pm: Option<AgentPatch>,
    #[serde(default)]
    dev: Option<AgentPatch>,
    /// 独立测试角色：和 PM/开发一样支持会话级换 CLI 与模型。
    #[serde(default)]
    test: Option<AgentPatch>,
}

fn normalize_model(model: &str) -> Result<String, ApiError> {
    let model = model.trim();
    if model.chars().count() > 200 {
        return Err(ApiError::bad_request("模型标识过长（上限 200 字符）"));
    }
    Ok(model.to_string())
}

fn requested_cli(patch: &AgentPatch) -> Result<Option<CliKind>, ApiError> {
    match patch
        .cli
        .as_deref()
        .map(str::trim)
        .filter(|cli| !cli.is_empty())
    {
        Some(raw) => CliKind::parse(raw)
            .map(Some)
            .ok_or_else(|| ApiError::bad_request(format!("不支持的 CLI 类型：{raw}"))),
        None => Ok(None),
    }
}

/// `PUT /api/tasks/{id}/agents`：会话内改模型（随时可改）与 CLI 类型。
///
/// CLI 随时可换（只挡「正在执行」）：换 PM 会重开会话并置上全量回放标记，
/// 下一轮聊天把全部文字消息交给新 agent；换开发则从全新上下文开始——
/// PM 的任务书和三份文档就是开发的全部输入，不依赖 CLI 侧的会话记忆。
///
/// 模型同样随时可改：模型在进程启动时就被取走，改它不影响已经在跑的那一轮，
/// 只对下一次运行生效——开发跑着的时候用户照样能换模型。
async fn update_task_agents(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<AgentsUpdate>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    let cfg = app.cfg();
    let flags = app.compacting(&id);
    // 换 CLI 要独占会话（换完会重置会话 ID），改模型不用；没人在跑就允许换。
    let any_running = state.status.is_busy() || app.is_executing(&id);

    // 校验阶段只算出「要改成什么」，落盘阶段再应用到磁盘上的最新快照：
    // 拿请求开始时读到的旧快照整份覆盖，会把后台任务刚写的阶段字段冲掉。
    let mut pm_cli: Option<CliKind> = None;
    let mut pm_model: Option<String> = None;
    let mut dev_cli: Option<CliKind> = None;
    let mut dev_model: Option<String> = None;
    let mut test_cli: Option<CliKind> = None;
    let mut test_model: Option<String> = None;
    let mut pm_cli_changed = false;
    let mut dev_cli_changed = false;
    let mut test_cli_changed = false;

    if let Some(patch) = &req.pm {
        let current = state
            .pm_cli
            .unwrap_or_else(|| cfg.config.pm.cli_kind(CliKind::Pi));
        // 旧会话第一次动设置时把当前生效的 CLI 落盘：从那以后它就和默认设置解耦了。
        if state.pm_cli.is_none() {
            pm_cli = Some(current);
        }
        if let Some(cli) = requested_cli(patch)? {
            if cli != current {
                if any_running {
                    return Err(ApiError::conflict(
                        "PM 正在执行，等这一轮结束再换 agent；模型可以随时改",
                    ));
                }
                pm_cli = Some(cli);
                pm_cli_changed = true;
            }
        }
        if let Some(model) = patch.model.as_deref() {
            if flags.pm {
                return Err(ApiError::conflict("PM 上下文正在压缩，等它完成再改模型"));
            }
            pm_model = Some(normalize_model(model)?);
        }
    }

    if let Some(patch) = &req.dev {
        let current = state
            .dev_cli
            .unwrap_or_else(|| cfg.config.dev.cli_kind(CliKind::Codebuddy));
        if state.dev_cli.is_none() {
            dev_cli = Some(current);
        }
        if let Some(cli) = requested_cli(patch)? {
            if cli != current {
                if any_running {
                    return Err(ApiError::conflict(
                        "开发正在执行，等这一轮结束再换 agent；模型可以随时改",
                    ));
                }
                dev_cli = Some(cli);
                dev_cli_changed = true;
            }
        }
        if let Some(model) = patch.model.as_deref() {
            if flags.dev {
                return Err(ApiError::conflict("开发上下文正在压缩，等它完成再改模型"));
            }
            dev_model = Some(normalize_model(model)?);
        }
    }

    if let Some(patch) = &req.test {
        let current = state
            .test_cli
            .unwrap_or_else(|| cfg.config.test.cli_kind(CliKind::Codebuddy));
        if state.test_cli.is_none() {
            test_cli = Some(current);
        }
        if let Some(cli) = requested_cli(patch)? {
            if cli != current {
                if any_running {
                    return Err(ApiError::conflict(
                        "任务正在执行，等这一轮结束再换测试 agent；模型可以随时改",
                    ));
                }
                test_cli = Some(cli);
                test_cli_changed = true;
            }
        }
        if let Some(model) = patch.model.as_deref() {
            test_model = Some(normalize_model(model)?);
        }
    }

    if pm_cli.is_none()
        && pm_model.is_none()
        && dev_cli.is_none()
        && dev_model.is_none()
        && test_cli.is_none()
        && test_model.is_none()
    {
        // 没有任何改动：原样返回，不碰磁盘（也不用刷新 updated_at）。
        return Ok(Json(task_dto(
            &state,
            &ws,
            app.chat_running(&id),
            &cfg,
            flags,
        )));
    }

    let mut cli_switched: Vec<AgentKind> = Vec::new();
    let updated = TaskState::patch_agents(&ws.state_path(), |disk| {
        // 换 CLI 会连带重置会话 ID 与模型标识，必须先于「写模型」执行。
        if let Some(cli) = pm_cli {
            if disk.pm_cli != Some(cli) {
                disk.reset_pm_session(cli);
            }
            if pm_cli_changed {
                cli_switched.push(AgentKind::Pm);
            }
        }
        if let Some(model) = &pm_model {
            disk.pm_model = Some(model.clone());
        }
        if let Some(cli) = dev_cli {
            if disk.dev_cli != Some(cli) {
                disk.reset_dev_session(cli);
            }
            if dev_cli_changed {
                cli_switched.push(AgentKind::Dev);
                // reset_dev_session 同时重置了测试角色的 CLI 绑定，测试 live 会话也要重开。
                cli_switched.push(AgentKind::Test);
            }
        }
        if let Some(model) = &dev_model {
            disk.dev_model = Some(model.clone());
        }
        if let Some(cli) = test_cli {
            if disk.test_cli != Some(cli) {
                disk.reset_test_session(cli);
            }
            if test_cli_changed {
                cli_switched.push(AgentKind::Test);
            }
        }
        if let Some(model) = &test_model {
            disk.test_model = Some(model.clone());
        }
    })
    .map_err(ApiError::internal)?;

    // 换 CLI 后旧 agent 进程与快照（旧命令、旧权限模式、旧配置项）立即失效，
    // 轮换 live 会话，避免新会话建立前接口仍返回旧 CLI 的能力。
    for kind in cli_switched {
        let _ = SessionManager::global().rotate(&id, kind).await;
    }

    Ok(Json(task_dto(
        &updated,
        &ws,
        app.chat_running(&id),
        &cfg,
        app.compacting(&id),
    )))
}

async fn chat_history(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Vec<ChatMessage>>, ApiError> {
    let ws = open_ws(&app, &id)?;
    Ok(Json(chat::load(&ws.chat_path())))
}

#[derive(Debug, Deserialize)]
struct ChatRequest {
    message: String,
    /// 随消息粘贴的图片（相对会话目录的路径，由 `POST /chat/image` 先落盘）。
    #[serde(default)]
    images: Vec<String>,
}

/// 单次消息最多带几张图：再多会让模型一轮看不过来，也容易超上下文。
const MAX_CHAT_IMAGES: usize = 6;
/// 单张粘贴图片的最大字节数（截图通常几百 KB，12MB 足够且能挡住误粘贴的大图）。
const MAX_PASTE_BYTES: usize = 12 * 1024 * 1024;

/// 校验随消息发来的图片路径：必须落在本会话的 `input/images/` 下、真实存在、
/// 而且文件头确实是图片。返回规整后的相对路径。
///
/// 前端只传 `POST /chat/image` 的返回值，这里再做一遍是防手改请求：
/// 否则任何能调本接口的进程都能让 PM 去 `read` 任意文件。
fn normalize_chat_images(ws: &TaskWorkspace, images: &[String]) -> Result<Vec<String>, ApiError> {
    if images.len() > MAX_CHAT_IMAGES {
        return Err(ApiError::bad_request(format!(
            "一条消息最多带 {MAX_CHAT_IMAGES} 张图片"
        )));
    }
    let mut out = Vec::with_capacity(images.len());
    for path in images {
        let path = path.trim().replace('\\', "/");
        let has_parent = path.split('/').any(|seg| seg == ".." || seg == ".");
        if !path.starts_with("input/images/") || has_parent {
            return Err(ApiError::bad_request(format!("非法的图片路径：{path}")));
        }
        let absolute = ws
            .resolve_inside(&path)
            .map_err(|err| ApiError::bad_request(format!("图片不存在：{err:#}")))?;
        let head = std::fs::read(&absolute)
            .map_err(|err| ApiError::bad_request(format!("读取图片失败：{err:#}")))?;
        if crate::workspace::detect_image(&head).is_none() {
            return Err(ApiError::bad_request(format!(
                "不是可识别的图片（只支持 PNG / JPEG / GIF / WebP）：{path}"
            )));
        }
        out.push(path);
    }
    Ok(out)
}

/// `POST /api/tasks/{id}/chat/image`：把剪贴板里的图片落盘，返回可预览的地址。
///
/// 请求体是**裸二进制**（前端 `fetch` 直接发 Blob），不走 multipart：
/// 不支持客户端给文件名，扩展名只按文件头决定，路径全部由服务端生成。
async fn upload_chat_image(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    if body.len() > MAX_PASTE_BYTES {
        return Err(ApiError::bad_request(format!(
            "图片太大（{} MB，上限 {} MB）",
            body.len() / (1024 * 1024),
            MAX_PASTE_BYTES / (1024 * 1024)
        )));
    }
    let path = ws
        .save_pasted_image(&body)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let name = path.rsplit('/').next().unwrap_or(path.as_str()).to_string();
    Ok(Json(json!({
        "path": path,
        "name": name,
        "size": body.len(),
        "url": format!("/api/tasks/{}/file/raw?path={}", id, urlencoding(&path)),
    })))
}

/// 图片地址里的相对路径做百分号编码（`/` 保留，其余按需转义）。
fn urlencoding(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 宽松版图片校验：规则与 `normalize_chat_images` 一致，但坏路径/失效文件只跳过。
///
/// 草稿是「尽力保留」的数据：会话目录被手工清理过时，用户仍该看到文字与剩下的图，
/// 而不是整份草稿因为一张图 400。
fn filter_chat_images(ws: &TaskWorkspace, images: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(images.len());
    for path in images.iter().take(MAX_CHAT_IMAGES) {
        let path = path.trim().replace('\\', "/");
        let has_parent = path.split('/').any(|seg| seg == ".." || seg == ".");
        if !path.starts_with("input/images/") || has_parent {
            continue;
        }
        let Ok(absolute) = ws.resolve_inside(&path) else {
            continue;
        };
        let Ok(head) = std::fs::read(&absolute) else {
            continue;
        };
        if crate::workspace::detect_image(&head).is_none() {
            continue;
        }
        if !out.iter().any(|item| item == &path) {
            out.push(path);
        }
    }
    out
}

/// 草稿里的图片：路径回传给发消息接口，`url` 直接给 `<img src>`，与粘贴上传的返回一致。
fn draft_images_json(id: &str, images: &[String]) -> Vec<serde_json::Value> {
    images
        .iter()
        .map(|path| {
            json!({
                "path": path,
                "name": path.rsplit('/').next().unwrap_or(path.as_str()),
                "url": format!("/api/tasks/{}/file/raw?path={}", id, urlencoding(path)),
            })
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct ChatDraftRequest {
    #[serde(default)]
    text: String,
    /// 与其他写操作一致：只收 `POST /chat/image` 返回过的相对路径。
    #[serde(default)]
    images: Vec<String>,
}

/// `GET /api/tasks/{id}/draft`：取这个会话没发出去的输入内容（没存过就是空的）。
async fn get_chat_draft(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let draft = app
        .store
        .load_draft(&id)
        .map_err(ApiError::internal)?
        .unwrap_or_default();
    // 图可能已经被手工删掉：读的时候过滤一遍，缩略图不至于显示成破图。
    let images = filter_chat_images(&ws, &draft.images);
    Ok(Json(json!({
        "text": draft.text,
        "images": draft_images_json(&id, &images),
    })))
}

/// `PUT /api/tasks/{id}/draft`：保存草稿。文字与图片都空时删掉这一行。
async fn put_chat_draft(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ChatDraftRequest>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    if req.text.chars().count() > 8000 {
        return Err(ApiError::bad_request("草稿太长（上限 8000 字）"));
    }
    let images = filter_chat_images(&ws, &req.images);
    app.store
        .save_draft(&id, &req.text, &images)
        .map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/tasks/{id}/file/raw?path=`：会话目录里的图片/资源，给缩略图与预览用。
async fn read_task_asset(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, ApiError> {
    let ws = open_ws(&app, &id)?;
    let (bytes, mime) = ws
        .read_task_asset(&query.path, MAX_PASTE_BYTES as u64)
        .map_err(|err| ApiError::not_found(format!("{err:#}")))?;
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// 这条聊天消息该不该走只读路径。
///
/// 新语义里没有 Paused 档：只有「有 agent 正在为这个会话执行」时才只读
/// （由 PM 串行锁排队）。停止/失败之后任务直接回讨论态，聊天永远是可写的。
fn chat_is_readonly(status: StageStatus) -> bool {
    status.is_busy()
}

async fn send_chat(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ChatRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    if req.message.chars().count() > 8000 {
        return Err(ApiError::bad_request("消息太长（上限 8000 字）"));
    }
    let ws = open_ws(&app, &id)?;
    let images = normalize_chat_images(&ws, &req.images)?;
    if req.message.trim().is_empty() && images.is_empty() {
        return Err(ApiError::bad_request("消息内容为空"));
    }
    let state = load_state(&ws)?;
    // 任何阶段都允许发消息，但走哪条路不一样（见 `chat_is_readonly`）：
    // 有 agent 正在执行时只读排队；其余情况（含刚被停止）PM 直接接话。
    let readonly = chat_is_readonly(state.status);
    let chat_guard = app
        .chat_locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复上一条消息，请稍候"))?;
    // 发送成功受理后顺手清掉与这条消息同文的草稿：防止旧客户端/防抖 PUT 残留。
    let _ = app.store.clear_draft_if_text(&id, req.message.trim());
    // 聊天不持有任务锁：dev 派单在 /control/dev 受理时立即启动，不等 PM 说完。
    // 聊天 Runner 用「合并式保存」避免覆盖后台任务刚写入的状态（set_chat_mode）。
    // 开发/PM 长任务在跑时走 readonly 只读聊天——用户正是靠它说「停下」让 PM
    // 调 /stop，所以这里绝不能因为「有任务在跑」就把聊天挡在门外。

    // 聊天放进后台执行：浏览器刷新/断开只结束 HTTP 请求，不再连带杀掉 PM。
    // 前端拿 202 立即返回，靠 SSE 的 chat 事件和轮询收结果。
    let chat_rx = app.register_chat(&id);
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let pm_gate = app.pm_gate(&id);
    let control_url = app.control_url.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    let message = req.message;
    tokio::spawn(async move {
        let _chat_guard = chat_guard;
        let mut runner = match Runner::open(&cfg, ws, Some(bus.clone()), control_url) {
            Ok(runner) => runner,
            Err(err) => {
                app_bg.clear_chat(&task_id);
                app_bg.publish_chat_event(&task_id, format!("PM 回复失败：{err:#}"));
                return;
            }
        };
        runner.set_pm_gate(pm_gate);
        runner.set_cancel(chat_rx);
        runner.set_chat_mode(true);
        let reply_result = if readonly {
            runner.chat_readonly(&message, &images).await
        } else {
            runner.chat(&message, &images).await
        };
        app_bg.clear_chat(&task_id);
        match &reply_result {
            Ok(_) => app_bg.publish_chat_event(&task_id, "PM 回复完成".to_string()),
            Err(err) => {
                let text = format!("{err:#}");
                if text.contains("PM 回复被停止") {
                    // 用户/PM 主动停止：归因事件已由收尾层写进对话，不再标成「失败」。
                    app_bg.publish_chat_event(&task_id, "PM 回复已停止".to_string());
                } else {
                    app_bg.publish_chat_event(&task_id, format!("PM 回复失败：{text}"));
                    eprintln!("[聊天] PM 回复失败：{text}");
                }
            }
        }

        // dev 派单已在 register_intent 里「受理即启动」，不再经聊天收尾。
        // 这里只接 plan / prototype 这类 PM 侧长任务：它们要等 PM 把话说完、
        // 且是 PM 进程，必须等聊天收尾释放 PM 串行锁后才能启动。
        if !readonly && reply_result.is_ok() {
            if dispatch_pending_intent(&app_bg, &task_id) {
                // 意图已交给对应后台任务，不再走下面的清单自动追问。
            }
            // 聊天里刚提交了执行清单、又没有派活：立刻按清单推进第一步。
            // 目标模式下不在这里补追问——它仍走「长任务正常结束」那一个触发点，
            // 否则用户每说一句话都会多跑一轮 PM 核对。
            if let Ok(ws_now) = open_ws(&app_bg, &task_id)
                && let Ok(state_now) = load_state(&ws_now)
                && state_now.plan_active()
                && !state_now.goal_active()
            {
                maybe_advance(&app_bg, &task_id);
            }
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "started": true }))))
}

fn role_kind(role: &str) -> Result<AgentKind, ApiError> {
    match role.trim().to_ascii_lowercase().as_str() {
        "pm" => Ok(AgentKind::Pm),
        "dev" => Ok(AgentKind::Dev),
        "test" => Ok(AgentKind::Test),
        other => Err(ApiError::bad_request(format!("未知角色：{other}"))),
    }
}

fn empty_session_snapshot() -> SessionSnapshot {
    SessionSnapshot {
        status: "idle".to_string(),
        ..Default::default()
    }
}

fn role_session_value(
    snapshot: SessionSnapshot,
    kind: AgentKind,
    transcript: Vec<serde_json::Value>,
    transcript_mode: &str,
    transcript_truncated: bool,
) -> serde_json::Value {
    let commands = snapshot.commands.clone();
    let mut value = serde_json::to_value(&snapshot).unwrap_or_else(|_| json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert("role".to_string(), json!(kind.id()));
        obj.insert("availableCommands".to_string(), json!(commands));
        obj.insert("transcript".to_string(), json!(transcript));
        obj.insert("transcriptMode".to_string(), json!(transcript_mode));
        obj.insert(
            "transcriptTruncated".to_string(),
            json!(transcript_truncated),
        );
    }
    value
}

fn session_snapshot_for(id: &str, ws: &TaskWorkspace, kind: AgentKind) -> SessionSnapshot {
    let mut snapshot = SessionManager::global()
        .snapshot(id, kind)
        .unwrap_or_else(empty_session_snapshot);
    // 后端重启/会话空闲时 live 快照没有 configOptions/modes，从落盘 meta 补回，
    // 工具栏的思考等级等会话配置才不会消失。
    SessionManager::apply_persisted_meta(&ws.root, kind, &mut snapshot);
    if snapshot.usage.is_none() {
        snapshot.usage = crate::acp::read_usage(&ws.root, kind);
    }
    snapshot
}

/// `GET /api/tasks/{id}/sessions/{role}`：角色 ACP 会话快照 + 本地 transcript。
async fn get_role_session(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let cfg = app.cfg();
    if let Ok(state) = load_state(&ws) {
        let _ = SessionManager::global()
            .ensure_persisted_meta(&cfg, &ws, &state, kind)
            .await;
    }
    let snapshot = session_snapshot_for(&id, &ws, kind);
    let transcript = SessionManager::read_transcript(&ws.root, kind);
    Ok(Json(role_session_value(
        snapshot, kind, transcript, "full", false,
    )))
}

#[derive(Debug, Deserialize)]
struct TranscriptTailQuery {
    #[serde(default)]
    tail: Option<usize>,
}

/// `GET /api/tasks/{id}/sessions/{role}/meta`：角色会话轻量快照（连接状态/会话 ID/用量）。
///
/// 界面切页签不再整份下载 transcript（角色窗口走 `/turns` 分层入口），
/// 这里只给头部工具栏需要的状态。
async fn get_role_session_meta(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let cfg = app.cfg();
    if let Ok(state) = load_state(&ws) {
        let _ = SessionManager::global()
            .ensure_persisted_meta(&cfg, &ws, &state, kind)
            .await;
    }
    let snapshot = session_snapshot_for(&id, &ws, kind);
    Ok(Json(role_session_value(
        snapshot,
        kind,
        Vec::new(),
        "meta",
        false,
    )))
}

/// `GET /api/tasks/{id}/sessions/{role}/transcript?tail=N`：只返回末尾 N 条原始记录。
///
/// 调试用：界面已改走 `/turns` 分层入口（摘要 + 按需详情），这里保留原始条目
/// 形态，排查协议问题或写脚本时直接看。
async fn get_role_session_transcript(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
    Query(query): Query<TranscriptTailQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let limit = query.tail.unwrap_or(5000).clamp(50, 20_000);
    let snapshot = session_snapshot_for(&id, &ws, kind);
    let root = ws.root.clone();
    let (transcript, truncated) = tokio::task::spawn_blocking(move || {
        SessionManager::read_transcript_tail(&root, kind, limit)
    })
    .await
    .unwrap_or((Vec::new(), false));
    Ok(Json(role_session_value(
        snapshot, kind, transcript, "tail", truncated,
    )))
}

/// 轮次接口的查询参数：`afterOffset` 增量轮询，`beforeOffset` 向上翻页。
#[derive(Debug, Deserialize)]
struct RoleTurnsQuery {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default, rename = "afterOffset", alias = "after_offset")]
    after_offset: Option<u64>,
    #[serde(default, rename = "beforeOffset", alias = "before_offset")]
    before_offset: Option<u64>,
}

/// 从 logs/timeline.md 回放框架事件（与 /activity 同一坐标系，只保留框架事件）。
fn timeline_events_for(ws: &TaskWorkspace) -> Vec<crate::timeline::TimelineEvent> {
    let raw = std::fs::read_to_string(ws.timeline_path()).unwrap_or_default();
    let mut all = Vec::new();
    for line in raw.lines() {
        if let Some(mut event) = crate::timeline::parse_line(line, "")
            && event.is_framework_event()
        {
            event.seq = Some(all.len() as u64);
            all.push(event);
        }
    }
    all
}

/// `GET /api/tasks/{id}/sessions/{role}/turns`：角色窗口的分层入口。
///
/// 返回按轮折叠的轨迹摘要 + 开发/测试气泡，不带 rawInput/rawOutput 大字段；
/// 工具详情走 `/step?offsets=` 按需取。无状态：每次请求独立读文件解析。
async fn get_role_turns(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
    Query(query): Query<RoleTurnsQuery>,
) -> Result<Json<crate::turns::RoleFeed>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let limit = query.limit.unwrap_or(3).clamp(1, 50);
    let root = ws.root.clone();
    let created_at = std::fs::read_to_string(ws.state_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| {
            value
                .get("createdAt")
                .or_else(|| value.get("created_at"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let feed = tokio::task::spawn_blocking(move || {
        // 角色窗口只收：全局框架事件（阶段/状态流转、交付通知）+ 本角色归属的事件
        // （`[调度器@dev]`、`[错误@test]` 等）。PM 的检查过程、测试失败都不该
        // 出现在别的角色窗口，过滤规则见 `turns::filter_events_for_role`。
        let all_events = crate::turns::filter_events_for_role(&timeline_events_for(&ws), kind.id());
        let all_messages = crate::chat::load(&ws.chat_path());
        let build = |entries: &[crate::turns::IndexedEntry],
                     truncated_start: bool,
                     after: Option<u64>,
                     before: Option<u64>| {
            // 事件窗口必须与条目窗口对齐：只保留不早于窗口第一条目时刻的事件/聊天记录，
            // 否则增量窗口里唯一的新轮会吸走所有历史事件（曾把 15 步的 PM 轮放大成 226 步）。
            let span_start = entries
                .first()
                .and_then(|entry| entry.value.get("at").and_then(|v| v.as_str()))
                .map(crate::turns::normalize_at)
                .unwrap_or_default();
            let (events, messages) = crate::turns::filter_side_channels_since(
                &all_events,
                &all_messages,
                &span_start,
                &created_at,
            );
            let input = crate::turns::FeedInput {
                role: kind.id(),
                entries,
                events: &events,
                messages: &messages,
                created_at: &created_at,
            };
            let mut feed = crate::turns::build_role_feed(&input);
            feed.reached_start = !truncated_start;
            feed.has_more = false;
            crate::turns::clip_feed(&mut feed, limit, after, before);
            feed
        };
        if let Some(after) = query.after_offset {
            // 增量轮询：从上次返回的末尾偏移读到文件尾，只拿新增条目。
            let entries = SessionManager::read_transcript_from_offset(&root, kind, after);
            let starts_fresh_turn = entries.first().is_none_or(|entry| {
                entry.value.get("type").and_then(|value| value.as_str()) == Some("user")
            });
            let mut feed = build(&entries, false, Some(after), None);
            // 游标落在轮内：第一条不是开轮 user，这个轮次只是续写片段。
            if !starts_fresh_turn && let Some(first) = feed.turns.first_mut() {
                first.partial = true;
            }
            // 增量响应保留步骤：它们是 running 轮的实时更新。
            feed.reached_start = true;
            feed.has_more = false;
            return feed;
        }
        // 首屏 / 向上翻页：按字节窗口倒读，不够一整页或最旧轮次被窗口起点切断就加倍窗口；
        // 不扫全文件。每轮返回的都是完整轮次。
        let mut window_bytes: u64 = 24 * 1024 * 1024;
        loop {
            let (entries, truncated_start) = SessionManager::read_transcript_window_indexed(
                &root,
                kind,
                query.before_offset,
                window_bytes,
            );
            let first_entry_offset = entries.first().map(|entry| entry.offset);
            let starts_at_user = entries.first().is_some_and(|entry| {
                entry.value.get("type").and_then(|value| value.as_str()) == Some("user")
            });
            let mut feed = build(&entries, truncated_start, None, None);
            // clip_feed 会把 window_start 更新为最老保留轮的起点：它若正好等于窗口第一行
            // 且第一行不是 user（开轮指令），说明这一轮被窗口起点截断了，要扩大窗口重读。
            let cut =
                truncated_start && !starts_at_user && first_entry_offset == Some(feed.window_start);
            let filled = feed.turns.len() >= limit;
            if !truncated_start || (filled && !cut) {
                // 首屏/翻页不带重步骤（tool/thought），展开该轮时走 /steps 按需取。
                crate::turns::strip_heavy_steps(&mut feed);
                return feed;
            }
            // 窗口不足：加倍后重读（最大到整份文件）。
            let Ok(meta) =
                std::fs::metadata(root.join("sessions").join(format!("{}.jsonl", kind.id())))
            else {
                crate::turns::strip_heavy_steps(&mut feed);
                return feed;
            };
            if window_bytes >= meta.len() {
                crate::turns::strip_heavy_steps(&mut feed);
                return feed;
            }
            window_bytes = window_bytes.saturating_mul(2);
        }
    })
    .await
    .unwrap_or_default();
    Ok(Json(feed))
}

#[derive(Debug, Deserialize)]
struct RoleTurnStepsQuery {
    /// 轮次 ID：`t<start_offset>`（来自 /turns 响应）。
    turn: String,
    /// 步骤窗口起点（0 起）；省略时默认取最后 `limit` 条。
    #[serde(default)]
    offset: Option<usize>,
    /// 窗口大小：默认 20（界面一次只取 20 条，不再一次传整轮上千步）。
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /api/tasks/{id}/sessions/{role}/steps?turn=t<offset>&offset=&limit=20`：
/// 展开单轮时按需取该轮的**一页**步骤（默认最后 20 条）。
///
/// 服务端合并时间线事件后切片返回；`stepCount` 仍是该轮总步数，客户端据此翻页。
async fn get_role_turn_steps(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
    Query(query): Query<RoleTurnStepsQuery>,
) -> Result<Json<crate::turns::RoleTurn>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let Some(start_offset) = query
        .turn
        .strip_prefix('t')
        .and_then(|rest| rest.parse::<u64>().ok())
    else {
        return Err(ApiError::bad_request(format!(
            "非法轮次 ID：{}",
            query.turn
        )));
    };
    let limit = query.limit.unwrap_or(20).clamp(1, 200);
    let created_at = std::fs::read_to_string(ws.state_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| {
            value
                .get("createdAt")
                .or_else(|| value.get("created_at"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let root = ws.root.clone();
    let requested_offset = query.offset;
    let turn = tokio::task::spawn_blocking(move || {
        let entries = SessionManager::read_transcript_turn_span(&root, kind, start_offset);
        // 只保留落在本轮时间区间内的框架事件/聊天事件：单轮 feed 里没有其它轮次可做
        // “最近一轮”归属，若把全时间线事件都传进来会被全部挂到这一轮上。
        let start_at = entries
            .iter()
            .find(|entry| entry.offset == start_offset)
            .and_then(|entry| entry.value.get("at").and_then(|v| v.as_str()))
            .map(crate::turns::normalize_at)
            .unwrap_or_default();
        let end_at = entries
            .last()
            .and_then(|entry| entry.value.get("at").and_then(|v| v.as_str()))
            .map(crate::turns::normalize_at)
            .unwrap_or_else(|| start_at.clone());
        let in_span = |raw: &str| {
            let at = crate::turns::normalize_at(raw);
            at >= start_at && at <= end_at
        };
        let events: Vec<_> =
            crate::turns::filter_events_for_role(&timeline_events_for(&ws), kind.id())
                .into_iter()
                .filter(|event| in_span(&event.at))
                .collect();
        let messages: Vec<_> = crate::chat::load(&ws.chat_path())
            .into_iter()
            .filter(|message| message.role == "event" && in_span(&message.at))
            .collect();
        let input = crate::turns::FeedInput {
            role: kind.id(),
            entries: &entries,
            events: &events,
            messages: &messages,
            created_at: &created_at,
        };
        let feed = crate::turns::build_role_feed(&input);
        let mut turn = feed
            .turns
            .into_iter()
            .find(|turn| turn.start_offset == start_offset)?;
        let total = turn.steps.len();
        let offset = requested_offset
            .unwrap_or_else(|| total.saturating_sub(limit))
            .min(total);
        let end = (offset + limit).min(total);
        turn.steps = turn.steps[offset..end].to_vec();
        turn.step_count = total;
        turn.truncated = offset > 0 || end < total;
        Some(turn)
    })
    .await
    .unwrap_or(None);
    match turn {
        Some(turn) => Ok(Json(turn)),
        None => Err(ApiError::not_found("找不到该轮次".to_string())),
    }
}

#[derive(Debug, Deserialize)]
struct RoleStepQuery {
    /// 逗号分隔的字节偏移列表：一个步骤可能由多个条目（tool_call + updates）组成。
    offsets: String,
}

/// `GET /api/tasks/{id}/sessions/{role}/step?offsets=a,b,c`：按需取单个步骤的详情。
async fn get_role_step_detail(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
    Query(query): Query<RoleStepQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let offsets: Vec<u64> = query
        .offsets
        .split(',')
        .filter_map(|part| part.trim().parse::<u64>().ok())
        .take(64)
        .collect();
    if offsets.is_empty() {
        return Err(ApiError::bad_request("offsets 不能为空".to_string()));
    }
    let root = ws.root.clone();
    let (text, truncated) = tokio::task::spawn_blocking(move || {
        let entries = SessionManager::read_transcript_entries_at(&root, kind, &offsets);
        crate::turns::clip_step_detail(&crate::turns::step_detail_text(&entries))
    })
    .await
    .unwrap_or_default();
    Ok(Json(serde_json::json!({
        "text": text,
        "truncated": truncated,
    })))
}

#[derive(Debug, Deserialize)]
struct RolePromptRequest {
    #[serde(default)]
    message: String,
}

/// `POST /api/tasks/{id}/sessions/{role}/prompt`：用户原样消息入队对应角色 ACP 会话。
async fn role_session_prompt(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
    Json(req): Json<RolePromptRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let kind = role_kind(&role)?;
    let message = req.message.trim().to_string();
    if message.is_empty() {
        return Err(ApiError::bad_request("消息内容为空"));
    }
    if message.chars().count() > 8000 {
        return Err(ApiError::bad_request("消息太长（上限 8000 字）"));
    }
    let ws = open_ws(&app, &id)?;
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let task_id = id.clone();
    let app_bg = app.clone();
    tokio::spawn(async move {
        let mut runner = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(runner) => runner,
            Err(err) => {
                eprintln!("[会话] 打开任务失败：{err:#}");
                return;
            }
        };
        runner.set_sessions(SessionManager::global());
        let result = runner.send_role_prompt(kind, &message).await;
        let mut normal = false;
        match result {
            Ok(run) => {
                normal = !run.cancelled && run.error.is_none();
                if let Some(err) = &run.error {
                    let _ = append_system_event_checked(
                        &app_bg,
                        &task_id,
                        &format!("{} 会话调用失败：{err}", kind.label()),
                    );
                }
            }
            Err(err) => {
                let _ = append_system_event_checked(
                    &app_bg,
                    &task_id,
                    &format!("{} 会话调用失败：{err:#}", kind.label()),
                );
            }
        }
        if matches!(kind, AgentKind::Dev | AgentKind::Test) {
            role_manual_turn_finished(&app_bg, &task_id, kind, normal);
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "started": true, "role": kind.id() })),
    ))
}

fn append_system_event_checked(
    app: &Arc<AppState>,
    id: &str,
    text: &str,
) -> Result<(), anyhow::Error> {
    let ws = open_ws(app, id).map_err(|err| anyhow::anyhow!("{}", err.message))?;
    chat::append(&ws.chat_path(), &ChatMessage::new("event", text))?;
    app.publish_sync_event(id);
    Ok(())
}

/// `POST /api/tasks/{id}/sessions/{role}/cancel`：取消该角色会话当前 turn。
///
/// 框架长任务在跑时走与停止按钮相同的取消通道（能带上归因并真正结束整链）；
/// 角色窗口里手动发起的 prompt 没有长任务句柄，则直接发 ACP `session/cancel`。
async fn role_session_cancel(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let stage_agent = load_state(&ws)
        .ok()
        .and_then(|state| state.job.map(|job| job.agent));
    let target = match kind {
        crate::agent::AgentKind::Pm => "pm",
        crate::agent::AgentKind::Dev => "dev",
        crate::agent::AgentKind::Test => "test",
    };
    let signalled = app.signal_stop_targeted(&id, "user", target, stage_agent.as_deref());
    let acp_cancelled = if signalled {
        false
    } else {
        SessionManager::global().cancel(&id, kind)
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "accepted": true,
            "signalled": signalled,
            "cancelled": acp_cancelled,
        })),
    ))
}

/// `POST /api/tasks/{id}/sessions/{role}/new`：轮换该角色到全新会话（下一次新会话重发角色规则）。
async fn role_session_new(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    let mut state = load_state(&ws)?;
    match kind {
        AgentKind::Pm => {
            state.pm_session_id = format!("{}-pm", state.task_id);
            state.pm_full_replay = true;
        }
        AgentKind::Dev => state.start_new_dev_session(),
        AgentKind::Test => state.start_new_test_session(),
    }
    state.save(&ws.state_path()).map_err(ApiError::internal)?;
    SessionManager::global()
        .rotate(&id, kind)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "ok": true, "role": kind.id() })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoleConfigRequest {
    config_id: Option<String>,
    value: Option<serde_json::Value>,
    mode_id: Option<String>,
}

/// `POST /api/tasks/{id}/sessions/{role}/config`：切换会话级 config option 或 mode。
async fn role_session_config(
    State(app): State<Arc<AppState>>,
    Path((id, role)): Path<(String, String)>,
    Json(req): Json<RoleConfigRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = role_kind(&role)?;
    let ws = open_ws(&app, &id)?;
    // 旧任务的 meta 可能还没记录所属 CLI：改配置/模式前先按当前绑定归一化并回写，
    // 避免在会话尚未连接时把未过滤的命令或未收窄的选项写回快照。
    if let Ok(state) = load_state(&ws) {
        let _ = SessionManager::global()
            .ensure_persisted_meta(&app.cfg(), &ws, &state, kind)
            .await;
    }
    if let Some(mode_id) = req.mode_id {
        let res = SessionManager::global()
            .set_mode(&id, kind, &ws.root, &mode_id)
            .await
            .map_err(|err| ApiError::conflict(format!("{err:#}")))?;
        return Ok(Json(json!({ "ok": true, "result": res })));
    }
    let (Some(config_id), Some(value)) = (req.config_id, req.value) else {
        return Err(ApiError::bad_request("需要 configId + value 或 modeId"));
    };
    let model_value = if config_id == "model" {
        value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };
    let res = SessionManager::global()
        .set_config(&id, kind, &ws.root, &config_id, value)
        .await
        .map_err(|err| ApiError::conflict(format!("{err:#}")))?;
    // 头部模型下拉改的是 live 会话；把选中的模型同步回台账，保持「本会话的模型」弹层、
    // 任务接口与新会话/重启后的模型口径一致（此前只有弹层改模型会写 state）。
    if let Some(model) = model_value {
        let ws = open_ws(&app, &id)?;
        let _ = TaskState::patch_agents(&ws.state_path(), |disk| match kind {
            crate::agent::AgentKind::Pm => disk.pm_model = Some(model.clone()),
            crate::agent::AgentKind::Dev => disk.dev_model = Some(model.clone()),
            crate::agent::AgentKind::Test => disk.test_model = Some(model.clone()),
        });
    }
    Ok(Json(json!({ "ok": true, "result": res })))
}

/// `GET /api/tasks/{id}/session-events`：三角色 ACP 会话的 SSE 事件流
/// （delta / entry / status / commands / config / usage / compaction）。
async fn session_events(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Sse<impl futures_core::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let _ = open_ws(&app, &id)?;
    let mut rx = SessionManager::global().subscribe();
    let task_id = id.clone();
    let stream = async_stream::stream! {
        yield Ok::<Event, Infallible>(Event::default().comment("open"));
        loop {
            match rx.recv().await {
                Ok(event) if event.task_id == task_id => {
                    if let Ok(data) = Event::default().json_data(event) {
                        yield Ok::<Event, Infallible>(data);
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // 客户端跟不上广播时中间事件会被丢弃：补发 resync，让前端重拉增量与快照。
                    let resync = crate::acp::session::SessionEvent {
                        task_id: task_id.clone(),
                        role: "pm".to_string(),
                        at: String::new(),
                        kind: "resync".to_string(),
                        payload: serde_json::json!({}),
                    };
                    if let Ok(data) = Event::default().json_data(resync) {
                        yield Ok::<Event, Infallible>(data);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// 目标模式：开启目标。目标原文由用户在界面弹窗里填好提交，不是「下一条聊天消息」。
#[derive(Deserialize)]
struct StartGoal {
    #[serde(default)]
    goal: String,
}

/// `POST /tasks/{id}/goal`：开启目标模式并立即发起首次追问。
///
/// 目标原文同时作为一条用户消息进聊天记录：之后每一轮追问的提示词里都能读到
/// 它，用户翻记录也知道当初定的是什么。202 只代表受理，PM 的开场安排在追问里。
async fn set_task_goal(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<StartGoal>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let text = req.goal.trim();
    if text.is_empty() {
        return Err(ApiError::bad_request("目标不能为空"));
    }
    if text.chars().count() > 8000 {
        return Err(ApiError::bad_request("目标太长（上限 8000 字）"));
    }
    let ws = open_ws(&app, &id)?;
    let mut state = load_state(&ws)?;
    if state.goal_active() {
        return Err(ApiError::conflict(
            "已经有进行中的目标，等它达成或结束再开新的",
        ));
    }
    let goal_message = format!("【目标模式】{text}");
    chat::append(&ws.chat_path(), &ChatMessage::new("user", &goal_message))
        .map_err(|err| ApiError::internal(format!("写入聊天记录失败：{err:#}")))?;
    state.start_goal(text);
    if let Err(err) = state.save(&ws.state_path()) {
        return Err(ApiError::internal(format!("写入状态失败：{err:#}")));
    }
    let note = format!("目标模式已开启：{}", crate::protocol::one_line(text, 60));
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), &id, app.bus.clone())
    {
        reporter.info(&note);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", &note));
    app.publish_sync_event(&id);

    spawn_advance_check(&app, &id);
    Ok((StatusCode::ACCEPTED, Json(json!({ "started": true }))))
}

/// 发起一轮「推进追问」：有目标时核对目标，只有清单时核对当前步。
///
/// 与聊天共用聊天锁与 PM 串行门（它本质上是框架代用户说的一句话），但**不持
/// 任务锁**：PM 在这一轮里派活时，开发要能立刻启动。反过来，用户正在聊天时
/// 先等它说完，追问插到一轮回复中间没有意义。
fn spawn_advance_check(app: &Arc<AppState>, id: &str) {
    // 同一会话只允许一轮追问在途（它会等聊天锁，排队没意义）。
    if !app.begin_advance_check(id) {
        return;
    }
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let slot = AdvanceCheckSlot {
            app: &app_bg,
            id: &task_id,
        };
        // 等聊天锁，最多 60 秒；等不到就放弃这一轮（下一轮任务收尾还会触发）。
        let mut guard = None;
        for _ in 0..120 {
            if let Some(locked) = app_bg.chat_locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(_chat_guard) = guard else {
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let Ok(state) = load_state(&ws) else {
            return;
        };
        // 等待期间目标/清单可能被结束、或又有人开始干活：交给那一轮收尾去判断。
        // 「有人开始干活」以任务句柄为准：等 PM 串行门的开发此刻还没落盘成执行态。
        if (!state.goal_active() && !state.plan_active())
            || state.status.is_busy()
            || state.waiting_for_user()
            || app_bg.is_executing(&task_id)
        {
            return;
        }
        let goal_active = state.goal_active();
        let before_done = state
            .plan
            .as_ref()
            .map(|plan| plan.done_count())
            .unwrap_or(0);
        let cfg = app_bg.cfg();
        let bus = app_bg.bus.clone();
        let control_url = app_bg.control_url.clone();
        let pm_gate = app_bg.pm_gate(&task_id);
        let chat_rx = app_bg.register_chat(&task_id);
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(chat_rx);
                runner.set_pm_gate(pm_gate);
                runner.set_chat_mode(true);
                if goal_active {
                    runner.goal_check().await
                } else {
                    runner.plan_check().await.map(|_| false)
                }
            }
            Err(err) => Err(err),
        };
        app_bg.clear_chat(&task_id);
        // 先释放「追问在途」标记，再收尾：`after_advance_check` 在标记完一步、
        // 又没派活时会立刻提醒下一步，标记还占着会把这一轮新追问挡掉。
        drop(slot);
        match result {
            Ok(true) => {
                // 目标宣告达成，但清单还有没做完的步骤：驳回，不结束目标。
                if reject_goal_with_open_plan(&app_bg, &task_id) {
                    return;
                }
                end_goal(&app_bg, &task_id, "目标已达成", "目标已达成");
            }
            Ok(false) => after_advance_check(&app_bg, &task_id, before_done),
            Err(err) => {
                if goal_active {
                    let reason = format!("目标核对失败：{err:#}");
                    end_goal(&app_bg, &task_id, &reason, &format!("目标已结束：{reason}"));
                } else {
                    append_system_event(&app_bg, &task_id, &format!("执行清单核对失败：{err:#}"));
                }
            }
        }
    });
}

/// 清单没做完却宣告目标达成：驳回并留一条事件，目标继续。
fn reject_goal_with_open_plan(app: &Arc<AppState>, id: &str) -> bool {
    let Ok(ws) = open_ws(app, id) else {
        return false;
    };
    let Ok(state) = load_state(&ws) else {
        return false;
    };
    let Some(plan) = state.plan.as_ref().filter(|plan| plan.is_active()) else {
        return false;
    };
    let (done, total) = plan.progress();
    append_system_event(
        app,
        id,
        &format!(
            "PM 想宣告目标达成，但执行清单还有 {} 项未完成（{done}/{total}），已驳回",
            total.saturating_sub(done)
        ),
    );
    true
}

/// 清单追问最多连催几次「派活」。再催两次足够：第三次还不派活就停下等用户，
/// 不再让链条无声地断掉（实测断掉后任务静默 40 分钟）。
const MAX_PLAN_CHASE: u32 = 2;

/// 追问结束后的分流：派了活就照常执行；出错时目标结束、清单暂停；
/// 刚推进了一步且没派活，就立刻提醒下一步。
fn after_advance_check(app: &Arc<AppState>, id: &str, before_done: usize) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    let goal_active = state.goal_active();
    let plan_active = state.plan_active();
    if !goal_active && !plan_active {
        return;
    }
    if let Some(err) = state
        .last_error
        .clone()
        .filter(|text| !text.trim().is_empty())
    {
        if goal_active {
            end_goal(app, id, &err, &format!("目标已结束：{err}"));
        }
        // 清单遇错不结束：这一步没做成，清单本身还在，等用户决定放弃还是重试。
        return;
    }
    // 已经有活（含刚受理、还在排队/压缩的开发）：那一轮的收尾会再进这里一次，
    // 这时再催一遍就是重复派单——实测会把刚压缩好的开发会话顶掉。
    if app.is_executing(id) {
        return;
    }
    match app.take_intent(id) {
        Some(intent) if intent.kind == IntentKind::Dev => {
            spawn_dev_now(app, id);
            return;
        }
        Some(intent) if intent.kind == IntentKind::Test => {
            spawn_retest(app, id);
            return;
        }
        Some(intent) if intent.kind == IntentKind::TestDirect => {
            spawn_direct_test(app, id);
            return;
        }
        Some(intent) if intent.kind == IntentKind::Deliver => {
            spawn_deliver(app, id);
            return;
        }
        Some(intent) => {
            spawn_pm_intent(app, id, intent);
            return;
        }
        None => {}
    }
    // PM 在这一轮里宣告了「卡住、需要用户做什么」：这是明确处理过，不再催派活。
    if open_ws(app, id)
        .and_then(|ws| load_state(&ws))
        .ok()
        .is_some_and(|state| state.waiting_for_user())
    {
        reset_plan_chase(app, id);
        return;
    }
    // 没有派活：如果刚才标记完成了一步，立刻把下一步提醒送到，用户不用再发消息。
    if plan_active {
        let after_done = state
            .plan
            .as_ref()
            .map(|plan| plan.done_count())
            .unwrap_or(0);
        if after_done > before_done {
            reset_plan_chase(app, id);
            spawn_advance_check(app, id);
            return;
        }
        // 这一步没推进、也没派活：PM 大概只提交了清单或聊了两句。再催一次，
        // 连催 [`MAX_PLAN_CHASE`] 次仍不派活就停下等用户，别静默空转。
        let misses = state.chase_misses.saturating_add(1);
        if misses > MAX_PLAN_CHASE {
            give_up_plan_chase(app, id);
            return;
        }
        if let Err(err) = TaskState::patch_try(&ws.state_path(), |state| {
            state.chase_misses = misses;
            Ok(())
        }) {
            eprintln!("[调度] 记录清单追问次数失败：{err:#}");
        }
        append_system_event(
            app,
            id,
            &format!("PM 这一轮没有派活，框架再催一次（第 {misses}/{MAX_PLAN_CHASE} 次）"),
        );
        spawn_advance_check(app, id);
    }
}

/// 追问链恢复正常（真派了活、或刚标完成一步）：把「叫了没派活」的计数清零。
fn reset_plan_chase(app: &Arc<AppState>, id: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    if state.chase_misses == 0 {
        return;
    }
    if let Err(err) = TaskState::patch_try(&ws.state_path(), |state| {
        state.chase_misses = 0;
        Ok(())
    }) {
        eprintln!("[调度] 清空清单追问计数失败：{err:#}");
    }
}

/// 连催 [`MAX_PLAN_CHASE`] 次都没派活：写下停滞原因（横幅展示）、留一条事件、
/// 发一条手机通知，等用户给 PM 一句话。
///
/// 只认这一种停滞：清单还在、没有派活、也没有别的错误。`last_error` 同时起到
/// 「横幅提示」与「不再自动追问」两个作用——下一次真派活时 `begin_stage` 会清掉它
/// 并把计数归零。
fn give_up_plan_chase(app: &Arc<AppState>, id: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    let label = state.status.label().to_string();
    let text = format!(
        "执行清单推进停滞：连续 {MAX_PLAN_CHASE} 次叫 PM 派活都没有派，已停下等你给 PM 一句话"
    );
    if let Err(err) = TaskState::patch_try(&ws.state_path(), |state| {
        state.chase_misses = MAX_PLAN_CHASE.saturating_add(1);
        state.last_error = Some(text.clone());
        Ok(())
    }) {
        eprintln!("[调度] 写清单停滞状态失败：{err:#}");
        return;
    }
    append_system_event(app, id, &text);
    if let Err(err) = crate::notify::emit(
        &app.cfg().base_dir,
        id,
        &state.title,
        "takeover",
        &text,
        &label,
    ) {
        eprintln!("[通知] 写入失败：{err:#}");
    }
}

/// 取出并执行当前挂起的 PM 意图（聊天/信号通知/追问收尾统一走这里）。
fn dispatch_pending_intent(app: &Arc<AppState>, id: &str) -> bool {
    let Some(intent) = app.take_intent(id) else {
        return false;
    };
    match intent.kind {
        IntentKind::Dev => {
            app.set_intent(
                id,
                intent.kind,
                &intent.feature,
                intent.fresh,
                &intent.goal,
                &intent.reason,
                intent.new_session,
                intent.step,
            );
            spawn_dev_now(app, id);
        }
        IntentKind::Test => spawn_retest(app, id),
        IntentKind::TestDirect => spawn_direct_test(app, id),
        IntentKind::Deliver => spawn_deliver(app, id),
        IntentKind::Plan | IntentKind::Prototype => spawn_pm_intent(app, id, intent),
    }
    true
}

/// 一次长任务正常收尾后的推进：有错误就结束目标（清单只暂停），否则追问 PM。
///
/// 只有**正常结束**才追问：停止、失败、打回超限都会在 `last_error` 里留下原因，
/// 那时说明这一步没做成，该停下来告诉用户，而不是让 PM 接着往下推。
fn maybe_advance(app: &Arc<AppState>, id: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    if !state.goal_active() && !state.plan_active() {
        return;
    }
    // PM 已宣告「卡住、需要用户做什么」：挂起等用户，不催、不追问、不结束目标。
    if state.waiting_for_user() {
        return;
    }
    // 已经有别的活在跑（换单后的新开发、PM 在写文档）：它的收尾会再进这里一次。
    // 用户正在聊天则不拦——追问会等聊天锁，等它说完再问。
    // 「已在跑」按任务句柄判定，不只看台账状态：开发从「已受理」到真正落地要等
    // PM 串行门与压缩，这段窗口里状态还是讨论态，不拦就会催出一次重复派单。
    if state.status.is_busy() || app.is_executing(id) {
        return;
    }
    if let Some(err) = state
        .last_error
        .clone()
        .filter(|text| !text.trim().is_empty())
    {
        if state.goal_active() {
            end_goal(app, id, &err, &format!("目标已结束：{err}"));
        }
        return;
    }
    spawn_advance_check(app, id);
}

/// 写一条系统事件：时间线 + 聊天事件 + 通知前端刷新。
///
/// 执行清单追问、反思重试这类「框架代 PM 说的一句话」都用它留痕。
fn append_system_event(app: &Arc<AppState>, id: &str, text: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), id, app.bus.clone()) {
        reporter.info(text);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", text));
    app.publish_sync_event(id);
}

/// 写一条归属某个角色的系统事件：时间线落 `[调度器@角色]`（只进该角色窗口），
/// 聊天事件照旧全局留痕（PM 窗口与聊天记录能看到这次停下/提醒）。
fn append_role_system_event(app: &Arc<AppState>, id: &str, role: &str, text: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), id, app.bus.clone()) {
        reporter.info_agent(role, text);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", text));
    app.publish_sync_event(id);
}

/// 结束目标模式：写台账 + 时间线 + 聊天事件，界面上立刻看到「已结束」与原因。
///
/// 用 `TaskState::patch` 重读磁盘再改：结束可能发生在任意时刻（换单收尾、
/// 用户停止、追问失败），拿旧快照整份覆盖会把阶段推进写回旧值。
fn end_goal(app: &Arc<AppState>, id: &str, reason: &str, event: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    // 已经结束过就不再写：并发的两条收尾路径（任务收尾 + 追问收尾）都调这里，
    // 重复写会在时间线和聊天里各留一条一模一样的结束事件。
    if TaskState::load(&ws.state_path())
        .map(|state| !state.goal_active())
        .unwrap_or(true)
    {
        return;
    }
    if let Err(err) = TaskState::patch(&ws.state_path(), |state| state.end_goal(reason)) {
        eprintln!("[目标模式] 写结束状态失败：{err:#}");
        return;
    }
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), id, app.bus.clone()) {
        reporter.info(event);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", event));
    app.publish_sync_event(id);
}

/// 执行 PM 侧长任务（`/control/plan`、`/control/prototype`）：持任务锁跑完，
/// 收尾后进入目标收口。聊天轮次与目标追问共用这一条路径。
fn spawn_pm_intent(app: &Arc<AppState>, id: &str, intent: Intent) {
    if intent.kind == IntentKind::Test {
        spawn_retest(app, id);
        return;
    }
    if intent.kind == IntentKind::TestDirect {
        spawn_direct_test(app, id);
        return;
    }
    if intent.kind == IntentKind::Deliver {
        spawn_deliver(app, id);
        return;
    }
    let Some(guard) = app.locks.try_acquire(id) else {
        return;
    };
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let _guard = guard;
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, "pm");
        let mut runner = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(runner) => runner,
            Err(err) => {
                eprintln!("[调度] 打开任务失败：{err:#}");
                return;
            }
        };
        runner.set_cancel(job_rx);
        runner.set_pm_gate(pm_gate);
        let result = match intent.kind {
            IntentKind::Plan => runner.run_plan(intent.fresh, &intent.goal).await,
            IntentKind::Prototype => runner.run_prototype(&intent.goal, &intent.feature).await,
            IntentKind::Dev | IntentKind::Test | IntentKind::TestDirect | IntentKind::Deliver => {
                Ok(())
            } // 已在入口分流，不会到这里
        };
        if let Err(err) = result {
            eprintln!("[调度] 执行失败：{err:#}");
        }
        app_bg.clear_job(&task_id, job_seq);
        maybe_advance(&app_bg, &task_id);
    });
}

/// `POST /tasks/{id}/stop` 的请求体：`target` 指明停谁。
#[derive(Debug, Deserialize)]
struct StopRequest {
    /// `pm`（默认）| `dev`
    #[serde(default)]
    target: Option<String>,
}

/// `POST /tasks/{id}/stop`：按角色停止。
///
/// 请求体 `{"target":"dev"|"pm"}`，缺省 `pm`——按钮挂在谁的名下就停谁：
/// 聊天框旁（以及遥测面板 PM 行）的停止键停 PM 名下的聊天回复和 PM 侧长任务，
/// 遥测面板开发者卡片上的停止键只停开发。
/// 没有「暂停档」：停止即回空闲，想继续就重新派单。
async fn stop_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    req: Option<Json<StopRequest>>,
) -> Result<StatusCode, ApiError> {
    let target = req
        .and_then(|Json(req)| req.target)
        .unwrap_or_else(|| "pm".to_string());
    if target != "pm" && target != "dev" && target != "test" {
        return Err(ApiError::bad_request(
            "target 只能是 pm（停 PM 回复）、dev（停开发）或 test（停测试）",
        ));
    }
    // 台账里当前子阶段属于谁：开发整链在 jobs 表里登记名是 dev，但轮到 PM
    // 检查/交付汇报时是 PM 在跑，必须让 PM 的停止键认得出来。
    let ws = open_ws(&app, &id)?;
    let stage_agent = load_state(&ws)
        .ok()
        .and_then(|state| state.job.map(|job| job.agent));
    if !app.signal_stop_targeted(&id, "user", &target, stage_agent.as_deref()) {
        // 角色窗口里手动发起的开发/测试 turn 没有长任务句柄，遥测面板的停止键
        // 也要能停：回退到与 /sessions/{role}/cancel 相同的 ACP session/cancel 通道。
        let kind = match target.as_str() {
            "dev" => crate::agent::AgentKind::Dev,
            "test" => crate::agent::AgentKind::Test,
            _ => crate::agent::AgentKind::Pm,
        };
        if SessionManager::global().cancel(&id, kind) {
            return Ok(StatusCode::ACCEPTED);
        }
        return Err(ApiError::conflict(match target.as_str() {
            "dev" => "开发当前没有在执行",
            "test" => "测试当前没有在执行",
            _ => "PM 当前没有正在执行的任务（回复、写文档、画原型、检查都算）",
        }));
    }
    Ok(StatusCode::ACCEPTED)
}

async fn retry_chat(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("PM 正在执行，暂不能重试"));
    }
    let chat_guard = app
        .chat_locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复上一条消息，请稍候"))?;
    let _task_guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("当前任务正在执行，暂不能重试"))?;

    // 与 send_chat 一致：重试也在后台执行，刷新页面不影响。
    let chat_rx = app.register_chat(&id);
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let pm_gate = app.pm_gate(&id);
    let control_url = app.control_url.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    tokio::spawn(async move {
        let _chat_guard = chat_guard;
        let _task_guard = _task_guard;
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_pm_gate(pm_gate);
                runner.set_cancel(chat_rx);
                runner.retry_last_chat().await
            }
            Err(err) => Err(err.context("打开任务失败")),
        };
        app_bg.clear_chat(&task_id);
        match &result {
            Ok(_) => app_bg.publish_chat_event(&task_id, "PM 回复完成".to_string()),
            Err(err) => {
                app_bg.publish_chat_event(&task_id, format!("PM 回复失败：{err:#}"));
                eprintln!("[聊天] PM 回复失败：{err:#}");
            }
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "started": true }))))
}

/// PM 会话是否真的聊过。
///
/// 只看 `chat.jsonl` 是否存在不够：新建会话就会写一条系统事件，文件立刻就有了，
/// 而 pi 的 `--session-id` 是「没有就建」，对空会话压缩会留下一个空会话文件。
fn pm_has_conversation(ws: &TaskWorkspace) -> bool {
    chat::load(&ws.chat_path())
        .iter()
        .any(|message| matches!(message.role.as_str(), "user" | "pm"))
}

#[derive(Debug, Deserialize)]
struct CompactRequest {
    /// `pm`（默认）| `dev` | `test`
    #[serde(default)]
    target: Option<String>,
    /// 可选：告诉摘要重点保留什么（`/compact <指令>` / `customInstructions`）。
    #[serde(default)]
    instructions: Option<String>,
}

/// PM 侧压缩现在为什么还不能开始：返回给用户看的原因，`None` 表示可以开始。
///
/// 判定按「PM 会话是不是正被别人用着」，而不是「整个任务是否 busy」：开发长任务
/// 在跑时 PM 是空闲的，压 PM 的上下文碰不到开发进程，没理由拦着。
fn pm_compact_blocked(
    state: &TaskState,
    chat_running: bool,
    already: bool,
) -> Option<&'static str> {
    if already {
        return Some("PM 上下文正在压缩，等它完成");
    }
    if chat_running {
        return Some("PM 正在回复聊天，等这一轮结束再压缩");
    }
    // busy 但拿不到 job 时保守按 PM 在跑处理：宁可让人等一轮，也别让两个进程
    // 同时写同一个会话文件。整链跑到 PM 检查/交付阶段时 job.agent 也是 pm。
    if state.status.is_busy() && state.job.as_ref().map(|job| job.agent.as_str()) != Some("dev") {
        return Some("PM 正在执行长任务，等这一轮结束再压缩");
    }
    None
}

/// 手动压缩会话上下文：202 立即返回，结果经 SSE 的 `info` 事件回到界面。
///
/// 往对应角色的 ACP 会话发送原生命令 `/compact`（与自动压缩同一路径）；
/// 这里只负责校验忙闲与前置条件。
async fn compact_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<CompactRequest>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    let kind = match req.target.as_deref() {
        Some("dev") => AgentKind::Dev,
        Some("test") => AgentKind::Test,
        _ => AgentKind::Pm,
    };
    let flags = app.compacting(&id);

    match kind {
        AgentKind::Dev => {
            if flags.dev {
                return Err(ApiError::conflict("开发上下文正在压缩，等它完成"));
            }
            if state.status.is_busy() {
                return Err(ApiError::conflict("任务正在执行，请等这一轮结束再压缩"));
            }
        }
        AgentKind::Test => {
            if flags.test {
                return Err(ApiError::conflict("测试上下文正在压缩，等它完成"));
            }
            if state.status.is_busy() {
                return Err(ApiError::conflict("任务正在执行，请等这一轮结束再压缩"));
            }
        }
        AgentKind::Pm => {
            if let Some(reason) = pm_compact_blocked(&state, app.chat_running(&id), flags.pm) {
                return Err(ApiError::conflict(reason));
            }
        }
    }
    match kind {
        AgentKind::Dev | AgentKind::Test => {
            let session = match kind {
                AgentKind::Dev => state.dev_session_id.as_deref(),
                AgentKind::Test => state.test_session_id.as_deref(),
                AgentKind::Pm => None,
            };
            let has_session = session.map(|s| !s.trim().is_empty()).unwrap_or(false)
                || SessionManager::global()
                    .live_session_id(&id, kind)
                    .is_some();
            if !has_session {
                return Err(ApiError::bad_request(format!(
                    "{}会话还没建立，暂不能压缩",
                    kind.label()
                )));
            }
        }
        AgentKind::Pm => {
            if !pm_has_conversation(&ws) {
                return Err(ApiError::bad_request("PM 会话还没开始，暂不能压缩"));
            }
        }
    }

    let cmd = match req
        .instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(ins) => format!("/compact {ins}"),
        None => "/compact".to_string(),
    };
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    let who = match kind {
        AgentKind::Dev => "开发上下文",
        AgentKind::Test => "测试上下文",
        AgentKind::Pm => "PM 上下文",
    };
    app.set_compacting(&id, kind, true);

    tokio::spawn(async move {
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_sessions(SessionManager::global());
                runner.send_role_prompt(kind, &cmd).await
            }
            Err(err) => Err(err),
        };
        app_bg.set_compacting(&task_id, kind, false);
        let (ok, text) = match result {
            Ok(r) if !r.cancelled && r.error.is_none() => {
                let detail = if r.final_text.trim().is_empty() {
                    "完成".to_string()
                } else {
                    crate::protocol::one_line(r.final_text.trim(), 120)
                };
                (true, format!("{who}已压缩：{detail}"))
            }
            Ok(r) => (
                false,
                format!(
                    "{who}压缩失败：{}",
                    r.error.unwrap_or_else(|| "已取消".to_string())
                ),
            ),
            Err(err) => (false, format!("{who}压缩失败：{err:#}")),
        };
        if let Ok(ws) = open_ws(&app_bg, &task_id) {
            if let Err(err) = chat::append(&ws.chat_path(), &ChatMessage::new("event", &text)) {
                eprintln!("[压缩] 写入对话事件失败：{err:#}");
            } else {
                app_bg.publish_sync_event(&task_id);
            }
            if let Ok(reporter) = Reporter::with_bus(&ws.logs_dir(), &task_id, app_bg.bus.clone()) {
                if ok {
                    reporter.info_agent(kind.id(), &text);
                } else {
                    reporter.warn_agent(kind.id(), &text);
                }
            }
        } else {
            app_bg.publish_notice(&task_id, text);
        }
    });

    Ok(StatusCode::ACCEPTED)
}

// ---------------- 通知与打回上限后的「反思重试」 ----------------

/// `GET /api/notifications?since=<seq>`：手机端拉取任务终态通知。
///
/// 不带 `since` 只回当前最大序号（客户端首次初始化水位，避免补弹历史）。
async fn list_notifications(
    State(app): State<Arc<AppState>>,
    Query(query): Query<NotifyQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let base = app.cfg().base_dir;
    let (last, events) = crate::notify::since(&base, query.since)
        .map_err(|err| ApiError::internal(format!("读取通知失败：{err:#}")))?;
    Ok(Json(json!({ "lastSeq": last, "events": events })))
}

#[derive(Debug, Deserialize)]
struct NotifyQuery {
    #[serde(default)]
    since: Option<u64>,
}

/// 反思前把 PM 会话压一次：和手动压缩走同一条 CLI 路径、同样的互斥。
///
/// 打回几次之后 PM 的上下文已经掺进大量失败细节，先压成摘要，再把「用户」
/// 的追问递进去，反思才不会被上一轮的错误思路绑住。失败不阻断反思。
async fn compact_pm_for_reflection(app: &Arc<AppState>, id: &str) -> Result<String> {
    let ws = open_ws(app, id).map_err(|err| anyhow::anyhow!("打开会话失败：{}", err.message))?;
    if !pm_has_conversation(&ws) {
        anyhow::bail!("PM 会话还没开始");
    }
    let cfg = app.cfg();
    let mut runner = Runner::open(&cfg, ws, Some(app.bus.clone()), app.control_url.clone())?;
    runner.set_sessions(SessionManager::global());
    app.set_compacting(id, AgentKind::Pm, true);
    let result = runner.send_role_prompt(AgentKind::Pm, "/compact").await;
    app.set_compacting(id, AgentKind::Pm, false);
    let r = result?;
    if r.cancelled || r.error.is_some() {
        anyhow::bail!("{}", r.error.unwrap_or_else(|| "已取消".to_string()));
    }
    Ok(if r.final_text.trim().is_empty() {
        "完成".to_string()
    } else {
        crate::protocol::one_line(r.final_text.trim(), 120)
    })
}

/// 打回打到上限后，框架主动接手的一轮反思。
///
/// 触发点在开发整链跑完之后（`spawn_dev_now`）：此时任务已停回讨论态、开发
/// 会话已换新。这里依次做三件事：压缩 PM 上下文 → 以用户口吻追问 →
/// 让 PM 在新一轮里重写方案并重新派单。
fn spawn_cap_reflection(app: &Arc<AppState>, id: &str) {
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        // 只认磁盘上的待执行标记：进程重启补跑、重复触发都靠它去重。
        let Ok(before) = load_state(&ws) else {
            return;
        };
        if !before.cap_reflection_pending {
            return;
        }
        let _ = TaskState::patch_try(&ws.state_path(), |state| {
            state.take_cap_reflection();
            Ok(())
        });
        let Ok(state) = load_state(&ws) else {
            return;
        };
        // 模板里写的是「试了 N 次」：N 取配置的打回上限（清零前的真实轮数）。
        let rejects = state.max_reject_count.to_string();

        // 1) 先压缩 PM：把失败细节压成摘要，再给一个新的起点。
        let text = match compact_pm_for_reflection(&app_bg, &task_id).await {
            Ok(detail) => format!("反思前已压缩 PM 上下文：{detail}"),
            Err(err) => format!("反思前压缩 PM 上下文失败（继续反思）：{err:#}"),
        };
        append_system_event(&app_bg, &task_id, &text);

        // 2) 等聊天锁：用户可能正在说话，反思追问插在中间没有意义。
        let mut guard = None;
        for _ in 0..120 {
            if let Some(locked) = app_bg.chat_locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(_chat_guard) = guard else {
            append_system_event(
                &app_bg,
                &task_id,
                "反思追问没能开始：等聊天锁超时（用户一直在说话），下一轮再触发",
            );
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let cfg = app_bg.cfg();
        let bus = app_bg.bus.clone();
        let control_url = app_bg.control_url.clone();
        let pm_gate = app_bg.pm_gate(&task_id);
        let chat_rx = app_bg.register_chat(&task_id);
        let prompt =
            crate::prompts::render(crate::prompts::USER_CAP_REFLECT, &[("REJECTS", &rejects)]);
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(chat_rx);
                runner.set_pm_gate(pm_gate);
                runner.set_chat_mode(true);
                runner.chat_injected(&prompt).await
            }
            Err(err) => Err(err),
        };
        app_bg.clear_chat(&task_id);
        match result {
            Ok(_) => {
                app_bg.publish_chat_event(&task_id, "PM 回复完成".to_string());
                // 反思这一轮只清掉「打回上限」留下的错误横幅：否则清单追问会被
                // `maybe_advance` 的 last_error 挡掉，PM 说完方案却没人催它派单。
                clear_cap_error(&app_bg, &task_id);
                maybe_advance(&app_bg, &task_id);
            }
            Err(err) => {
                app_bg.publish_chat_event(&task_id, format!("PM 反思回复失败：{err:#}"));
                append_system_event(&app_bg, &task_id, &format!("反思追问失败：{err:#}"));
            }
        }
    });
}

/// 反思追问成功后清掉「打回上限」的错误横幅。
///
/// 只认这一种文案：用户手动停止、开发出错留下的 `last_error` 保持原样——那些
/// 横幅描述的是真实故障，不该因为 PM 说了一句话就被抹掉。
fn clear_cap_error(app: &Arc<AppState>, id: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let _ = TaskState::patch_try(&ws.state_path(), |state| {
        let is_cap = state
            .last_error
            .as_deref()
            .is_some_and(|err| err.starts_with("打回次数已达上限"));
        if is_cap && state.status == StageStatus::Chatting {
            state.last_error = None;
        }
        Ok(())
    });
    app.publish_sync_event(id);
}

async fn task_events(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Sse<impl futures_core::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let _ = open_ws(&app, &id)?;
    let mut rx = app.bus.subscribe();
    let recent = app.bus.recent(&id, 300);
    let task_id = id.clone();

    let stream = async_stream::stream! {
        // 立刻发一帧注释，把响应头「顶」出去。
        //
        // 必要性：开发态前端走 Vite 的 /api 代理，http-proxy 会等后端真正吐出第一段
        // body 才转发响应头。没有这帧的话，空闲会话要等 KeepAlive 的 15 秒注释才
        // 看到响应头，浏览器 EventSource 的 onopen 也就跟着晚 15 秒——前端会把
        // 「连上了」误判成「还在连」，重连逻辑和状态提示全部失真。
        // 空注释 `:` 按 SSE 规范会被浏览器忽略，不影响事件解析。
        yield Ok::<Event, Infallible>(Event::default().comment("open"));
        for event in recent {
            if let Ok(data) = Event::default().json_data(event) {
                yield Ok::<Event, Infallible>(data);
            }
        }
        loop {
            match rx.recv().await {
                Ok(event) if event.task_id == task_id => {
                    if let Ok(data) = Event::default().json_data(event) {
                        yield Ok::<Event, Infallible>(data);
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn list_files(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Vec<FileEntry>>, ApiError> {
    let ws = open_ws(&app, &id)?;
    Ok(Json(ws.file_entries()))
}

#[derive(Debug, Deserialize)]
struct ActivityQuery {
    /// 本页首条事件的绝对序号（从 0 起）。缺省取最后 `limit` 条。
    offset: Option<usize>,
    #[serde(default = "default_activity_limit")]
    limit: usize,
}

fn default_activity_limit() -> usize {
    100
}

/// 轨迹分页结果。
///
/// `total` 是整条时间线上的**框架事件**总数（不是行数，也不受本页大小影响），
/// 前端用它显示「轨迹 N 条」，因此这个数字只增不减；`offset` 是本页首条
/// 事件在整条时间线里的绝对序号，前端据此向上 / 向下翻页。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityPage {
    total: usize,
    offset: usize,
    events: Vec<crate::timeline::TimelineEvent>,
}

/// 从 logs/timeline.md 回放历史框架事件（页面刷新后仍能看阶段与调度器动作）。
///
/// 只返回框架事件（`agent` 为 `None`）：角色思考/工具调用已不再写时间线，
/// 旧时间线里遗留的 `[pm]`/`[dev]`/`[test]` 动作行和多行详情续行在这里被跳过；
/// `total`/`offset` 与 SSE 的 `seq` 只数框架事件，两边保持同一坐标系。
/// 按**事件**而不是按行分页：时间线里有空行与阶段标题的装饰行，按行截断会
/// 让「最后 300 行」只对应二百多条事件，前端看到的轨迹条数就会莫名其妙地
/// 比实际少一截。
async fn activity_history(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ActivityQuery>,
) -> Result<Json<ActivityPage>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let raw = std::fs::read_to_string(ws.timeline_path()).unwrap_or_default();
    let mut all = Vec::new();
    for line in raw.lines() {
        if let Some(mut event) = crate::timeline::parse_line(line, &id)
            && event.is_framework_event()
        {
            // 序号就是它在框架事件里的下标，与 SSE 上的 `seq` 同一坐标系。
            event.seq = Some(all.len() as u64);
            all.push(event);
        }
    }
    let total = all.len();
    let limit = query.limit.clamp(1, 1000);
    let offset = query
        .offset
        .unwrap_or_else(|| total.saturating_sub(limit))
        .min(total);
    let events = all.into_iter().skip(offset).take(limit).collect();
    Ok(Json(ActivityPage {
        total,
        offset,
        events,
    }))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PromptsPage {
    total: usize,
    items: Vec<crate::agent::PromptRecord>,
}

/// 本会话全部提示词注入记录（`logs/prompts.jsonl`），按注入顺序返回。
///
/// 「提示词」页签的数据源：框架每次给 PM / 开发注入提示词都会在这里留档，
/// 排查「agent 到底收到了什么」时按模板名、变量、全文逐条对照。
/// 单条记录几 KB、一个会话几十条，直接整表返回，前端本地筛选。
async fn prompt_history(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<PromptsPage>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let path = ws.logs_dir().join("prompts.jsonl");
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let mut items = Vec::new();
    for line in raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        // 坏行跳过不报错：记录是排查副产物，别让它拖垮面板。
        if let Ok(record) = serde_json::from_str::<crate::agent::PromptRecord>(line) {
            items.push(record);
        }
    }
    Ok(Json(PromptsPage {
        total: items.len(),
        items,
    }))
}

/// 会话是不是在 `minutes` 分钟内创建的（用于复用空会话的判断）。
fn created_within_minutes(created_at: &str, minutes: i64) -> bool {
    chrono::NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S")
        .map(|created| (chrono::Local::now().naive_local() - created).num_minutes() <= minutes)
        .unwrap_or(false)
}

#[derive(Debug, Deserialize)]
struct FileQuery {
    path: String,
}

async fn read_file(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let (content, truncated) = ws
        .read_text_file(&query.path, 512 * 1024)
        .map_err(|err| ApiError::not_found(format!("{err:#}")))?;
    Ok(Json(json!({
        "path": query.path,
        "content": content,
        "truncated": truncated,
    })))
}

/// `GET /api/tasks/{id}/git`：项目目录里当前有哪些改动（只读）。
async fn git_changes(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let dir = ws.code_dir();
    let display = workspace::display_path(&dir);
    if !crate::git::is_repo(&dir) {
        return Ok(Json(json!({
            "isRepo": false,
            "workDir": display,
            "repoRoot": serde_json::Value::Null,
            "files": [],
        })));
    }
    let files = crate::git::changes(&dir).map_err(|err| ApiError::internal(format!("{err:#}")))?;
    // 项目目录可能只是某个仓库的子目录，这时把仓库根也告诉前端。
    let repo_root = crate::git::repo_root(&dir).map(|path| workspace::display_path(&path));
    Ok(Json(json!({
        "isRepo": true,
        "workDir": display,
        "repoRoot": repo_root,
        "files": files,
    })))
}

/// `GET /api/tasks/{id}/git/diff?path=`：单个文件的 diff 文本（未跟踪文件给全文）。
async fn git_file_diff(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let dir = ws.code_dir();
    if !crate::git::is_repo(&dir) {
        return Err(ApiError::bad_request(format!(
            "项目目录不是 git 仓库：{}",
            workspace::display_path(&dir)
        )));
    }
    let (lines, truncated) = crate::git::file_diff(&dir, &query.path, 4000)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(json!({
        "path": query.path,
        "lines": lines,
        "truncated": truncated,
    })))
}

#[derive(Debug, Deserialize)]
struct BranchQuery {
    /// 分支短名；空表示 HEAD 当前位置。
    #[serde(default)]
    branch: String,
}

/// `GET /api/tasks/{id}/git/branches`：仓库的所有分支 + 当前分支的推送目标。
async fn git_branches(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let dir = ws.code_dir();
    let display = workspace::display_path(&dir);
    if !crate::git::is_repo(&dir) {
        return Ok(Json(json!({ "isRepo": false, "workDir": display })));
    }
    let info = tokio::task::spawn_blocking(move || crate::git::branches(&dir))
        .await
        .map_err(|err| ApiError::internal(format!("分支查询任务失败：{err}")))?
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(json!({
        "isRepo": true,
        "workDir": display,
        "current": info.current,
        "pushRemote": info.push_remote,
        "upstreamBranch": info.upstream_branch,
        "branches": info.branches,
    })))
}

/// `GET /api/tasks/{id}/git/commits?branch=`：按分支预览提交（不切换）。
async fn git_branch_commits(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<BranchQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let dir = ws.code_dir();
    if !crate::git::is_repo(&dir) {
        return Err(ApiError::bad_request(format!(
            "项目目录不是 git 仓库：{}",
            workspace::display_path(&dir)
        )));
    }
    let branch = query.branch;
    let commits =
        tokio::task::spawn_blocking(move || crate::git::branch_commits(&dir, &branch, 30))
            .await
            .map_err(|err| ApiError::internal(format!("提交查询任务失败：{err}")))?
            .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(json!({
        "branch": commits.branch,
        "isCurrent": commits.is_current,
        "hasUpstream": commits.has_upstream,
        "ahead": commits.ahead,
        "behind": commits.behind,
        "commits": commits.commits,
    })))
}

/// `POST /api/tasks/{id}/git/push`：把当前分支推送到它已设置的上游。
async fn git_push(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let dir = ws.code_dir();
    let outcome = crate::git::push_current(&dir, 120)
        .await
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(json!({
        "branch": outcome.branch,
        "remote": outcome.remote,
        "upstreamBranch": outcome.upstream_branch,
        "pushed": outcome.pushed,
    })))
}

/// `GET /api/tasks/{id}/code`：项目目录里的文件列表（「目录」页签）。
async fn list_code_files(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let dir = ws.code_dir();
    let work_dir = workspace::display_path(&dir);
    if !dir.is_dir() {
        return Ok(Json(json!({
            "workDir": work_dir,
            "exists": false,
            "files": [],
        })));
    }
    let files = ws.code_entries(3000);
    Ok(Json(json!({
        "workDir": work_dir,
        "exists": true,
        "files": files,
    })))
}

/// `GET /api/tasks/{id}/code/file?path=`：读项目目录里的文本文件；二进制直接拒绝。
async fn read_code_file(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let (content, truncated) = ws
        .read_code_file(&query.path, 512 * 1024)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(Json(json!({
        "path": query.path,
        "content": content,
        "truncated": truncated,
    })))
}

/// `GET /api/tasks/{id}/code/raw?path=`：项目目录里的可预览资源（图片 / HTML / CSS / JS）。
async fn read_code_image(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, ApiError> {
    let ws = open_ws(&app, &id)?;
    let (bytes, mime) = ws
        .read_code_asset(&query.path, 12 * 1024 * 1024)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// 兼容旧事件里已经写出去的地址：`/api/tasks/{id}/prototype/{path}`
/// 永久重定向到不带会话 ID 的 `/api/file/docs/prototype/{path}`。
async fn redirect_legacy_prototype(Path((_id, path)): Path<(String, String)>) -> Redirect {
    Redirect::temporary(&format!("/api/file/docs/prototype/{path}"))
}

/// `GET /api/file/{path}`：按**项目根目录的相对路径**直接返回文件，不含会话 ID。
///
/// 例：`/api/file/docs/prototype/index.html`。在已登记项目里找第一个存在该文件的项目
/// （最近打开的优先），路径越界或类型无法直接打开时返回 404。
async fn read_project_file(
    State(app): State<Arc<AppState>>,
    Path(path): Path<String>,
) -> Result<Response, ApiError> {
    let (bytes, mime) = workspace::read_asset_in_scopes(&app.scopes(), &path, 12 * 1024 * 1024)
        .map_err(|err| ApiError::not_found(format!("{err:#}")))?;
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

// ---------- PM 控制接口（PM 用 curl 调用；一律立即返回） ----------

#[derive(Debug, Deserialize)]
struct ControlDev {
    /// 派工单正文（PM 整理过的任务说明），`/control/dev` 时落成 `assign/ASSIGN.md`。
    #[serde(default)]
    goal: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    fresh: bool,
    /// `/control/prototype` 独有：本次原型改的功能名（如「首页轮播图」）。
    /// 框架据此建 `docs/prototype/<yyyyMMdd>-<功能名>/`，每轮独占一个目录。
    #[serde(default)]
    feature: String,
    /// true = 让开发丢弃旧 CLI 会话，从全新会话执行本次任务书。
    /// PM 在用户明确要求切新会话、或判断新需求与已交付功能完全无关时传。
    #[serde(default)]
    new_session: bool,
    /// 执行清单的步骤号：清单进行中可省略（自动绑当前步），给了就必须是当前步。
    #[serde(default)]
    step: Option<u32>,
}

/// 派工单最少字数：写不到这个长度基本等于没写清目标/范围/验收。
const MIN_BRIEF_CHARS: usize = 20;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ControlStatus {
    state: String,
    stage: String,
    agent: String,
    started_at: Option<String>,
    elapsed_sec: i64,
    reject_count: u32,
    last_error: Option<String>,
    /// PM 是否正在回复一轮聊天。聊天不登记 job、也不置 busy，只看 `state` 会把它漏掉。
    chat_running: bool,
}

/// 读取控制令牌。请求头名不区分大小写：`X-AiTeam-Token` 规范化后是
/// `x-aiteam-token`，同时兼容带连字符的 `x-ai-team-token`。
fn header_token(headers: &axum::http::HeaderMap) -> &str {
    ["x-aiteam-token", "x-ai-team-token"]
        .iter()
        .find_map(|name| headers.get(*name))
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

fn check_control_token(
    ws: &TaskWorkspace,
    headers: &axum::http::HeaderMap,
) -> Result<(), ApiError> {
    let expected = ws.ensure_control_token().map_err(ApiError::internal)?;
    let provided = header_token(headers);
    if provided.trim() == expected {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "控制接口鉴权失败：缺少或错误的 X-AiTeam-Token",
        ))
    }
}

/// `/control/exec*` 的鉴权：PM 令牌与开发/测试的角色令牌都可以（角色只需要
/// 起停自己的长跑进程）；其余 `/control/*` 仍只认 PM 令牌。
fn check_exec_token(ws: &TaskWorkspace, headers: &axum::http::HeaderMap) -> Result<(), ApiError> {
    let provided = header_token(headers);
    let provided = provided.trim();
    let control = ws.ensure_control_token().map_err(ApiError::internal)?;
    let dev = ws.ensure_dev_control_token().map_err(ApiError::internal)?;
    let test = ws.ensure_test_control_token().map_err(ApiError::internal)?;
    if !provided.is_empty() && (provided == control || provided == dev || provided == test) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "后台进程接口鉴权失败：缺少或错误的 X-AiTeam-Token",
        ))
    }
}

// ---------------- 角色信号与 PM 主动决策 ----------------

fn signal_role_label(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Dev => "开发",
        AgentKind::Test => "测试",
        AgentKind::Pm => "PM",
    }
}

fn signal_role_agent(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Dev => "dev",
        AgentKind::Test => "test",
        AgentKind::Pm => "pm",
    }
}

fn latest_role_report(ws: &TaskWorkspace, kind: AgentKind) -> (std::path::PathBuf, String) {
    match kind {
        AgentKind::Dev => {
            let path = ws.latest_dev_report();
            let text = ws.relative_display(&path.display().to_string());
            (path, text)
        }
        AgentKind::Test => {
            let round = ws.next_test_round().saturating_sub(1).max(1);
            let path = ws.test_path(round);
            let text = ws.test_relative(round);
            (path, text)
        }
        AgentKind::Pm => {
            let round = ws.next_review_round().saturating_sub(1).max(1);
            let path = ws.review_path(round);
            let text = ws.review_relative(round);
            (path, text)
        }
    }
}

fn role_report_valid(ws: &TaskWorkspace, state: &TaskState, kind: AgentKind) -> (bool, String) {
    let expected = match kind {
        AgentKind::Dev => state.dev_expected_report.clone(),
        AgentKind::Test => state.test_expected_report.clone(),
        AgentKind::Pm => None,
    };
    let (path, text) = match expected {
        Some(rel) if !rel.trim().is_empty() => {
            let path = ws.root.join(rel.trim());
            let text = ws.relative_display(&path.display().to_string());
            (path, text)
        }
        _ => latest_role_report(ws, kind),
    };
    let ok = match kind {
        AgentKind::Dev => workspace::file_is_non_empty(&path, 50),
        AgentKind::Test => {
            workspace::file_is_non_empty(&path, 20)
                && crate::protocol::verdict_from_file(&path).is_some()
        }
        AgentKind::Pm => workspace::file_is_non_empty(&path, 50),
    };
    (ok, text)
}

/// 读取角色 transcript 尾部，抽最后 N 条动作摘要（不是角色自述，来自会话记录）。
fn transcript_tail_actions(ws: &TaskWorkspace, kind: AgentKind, max: usize) -> String {
    let path = ws
        .root
        .join("sessions")
        .join(format!("{}.jsonl", kind.id()));
    let Ok(raw) = std::fs::read(&path) else {
        return "（没有可用的会话动作记录）".to_string();
    };
    let start = raw.len().saturating_sub(128 * 1024);
    let tail = String::from_utf8_lossy(&raw[start..]);
    let mut lines: Vec<String> = Vec::new();
    for line in tail.lines().rev() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let ty = value
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if !matches!(
            ty,
            "tool_call" | "tool_call_update" | "thought" | "agent" | "plan" | "tool"
        ) {
            continue;
        }
        let title = value
            .get("title")
            .or_else(|| value.get("name"))
            .and_then(|v| v.as_str())
            .or_else(|| value.get("text").and_then(|v| v.as_str()))
            .unwrap_or(ty);
        let title: String = title.chars().take(100).collect();
        lines.push(format!("- {ty}：{title}"));
        if lines.len() >= max {
            break;
        }
    }
    if lines.is_empty() {
        return "（最近没有工具/思考动作记录）".to_string();
    }
    lines.reverse();
    lines.join("\n")
}

fn append_role_signal_event(app: &Arc<AppState>, ws: &TaskWorkspace, role: &str, text: &str) {
    if let Ok(reporter) = Reporter::with_bus(&ws.logs_dir(), &ws.task_id, app.bus.clone()) {
        reporter.info_agent(role, text);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", text));
    app.publish_sync_event(&ws.task_id);
}

fn stop_role_stalled(app: &Arc<AppState>, id: &str, role: &str, text: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    let stage = state.status.label().to_string();
    let _ = TaskState::patch_try(&ws.state_path(), |state| {
        state.signal_action_chase = 0;
        state.dev_expected_report = None;
        state.test_expected_report = None;
        state.stop_to_chat(text);
        Ok(())
    });
    append_role_system_event(app, id, role, text);
    if let Err(err) = crate::notify::emit(
        &app.cfg().base_dir,
        id,
        &state.title,
        "takeover",
        text,
        &stage,
    ) {
        eprintln!("[通知] 写入失败：{err:#}");
    }
}

/// 一轮开发/测试正常结束后统一入口：处理信号；没有信号则走防遗忘提醒。
/// `watchdog` 为 false 时只处理已到达的信号，不对「没有信号」发提醒（中途调整轮）。
/// `manual` 表示这是用户在角色窗口手动发起的 turn：结束时不武装看门狗、不清
/// 框架的期望报告——用户插手不是框架派的一轮工作，没发信号是正常结局。
fn role_turn_finished(app: &Arc<AppState>, id: &str, kind: AgentKind, normal: bool) {
    role_turn_finished_ex(app, id, kind, normal, true, false);
}

/// 用户手动 prompt 的收尾：与中途调整同样不催信号，异常时也不动流水线记账。
fn role_manual_turn_finished(app: &Arc<AppState>, id: &str, kind: AgentKind, normal: bool) {
    role_turn_finished_ex(app, id, kind, normal, false, true);
}

fn role_turn_finished_ex(
    app: &Arc<AppState>,
    id: &str,
    kind: AgentKind,
    normal: bool,
    watchdog: bool,
    manual: bool,
) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let dev = kind == AgentKind::Dev;
    if !normal {
        if !manual {
            let _ = TaskState::patch_try(&ws.state_path(), |state| {
                let _ = state.take_role_signal(dev);
                state.reset_watchdog(dev);
                if dev {
                    state.dev_expected_report = None;
                } else {
                    state.test_expected_report = None;
                }
                Ok(())
            });
        }
        app.publish_sync_event(id);
        return;
    }
    let mut taken: Option<RoleSignal> = None;
    let mut already_consumed = false;
    let patched = TaskState::patch_try(&ws.state_path(), |state| {
        taken = state.take_role_signal(dev);
        if taken.is_some() {
            state.reset_watchdog(dev);
            state.mark_role_signal_consumed(dev);
        } else {
            already_consumed = state.role_signal_consumed(dev);
        }
        if let Some(sig) = &taken {
            let marker = format!(
                "{}:{}:{}:{}",
                ws.next_dev_report_round(),
                ws.next_review_round(),
                ws.next_test_round(),
                ws.assign_round()
            );
            if state.last_signal_marker.as_deref() == Some(marker.as_str()) {
                state.signal_burst = state.signal_burst.saturating_add(1);
            } else {
                state.signal_burst = 0;
            }
            state.last_signal_marker = Some(marker);
            let _ = sig;
        }
        Ok(())
    });
    let Ok(state) = patched else {
        return;
    };
    app.publish_sync_event(id);
    let Some(sig) = taken else {
        if !watchdog || already_consumed || state.signal_burst >= 5 {
            return;
        }
        let level = if dev {
            state.dev_watchdog_level
        } else {
            state.test_watchdog_level
        };
        if level == 0 {
            let _ = TaskState::patch_try(&ws.state_path(), |state| {
                if dev {
                    state.dev_watchdog_level = 1;
                } else {
                    state.test_watchdog_level = 1;
                }
                Ok(())
            });
            let (_, report_file) = latest_role_report(&ws, kind);
            let prompt = prompts::render_meta(
                "round_end_remind",
                prompts::ROUND_END_REMIND,
                &[
                    ("ROLE_LABEL", signal_role_label(kind)),
                    ("REPORT_FILE", &report_file),
                ],
            );
            spawn_role_reminder(app, id, kind, prompt);
        } else if level == 1 {
            let _ = TaskState::patch_try(&ws.state_path(), |state| {
                if dev {
                    state.dev_watchdog_level = 2;
                } else {
                    state.test_watchdog_level = 2;
                }
                Ok(())
            });
            spawn_pm_level2_notice(app, id, kind);
        } else {
            let _ = TaskState::patch_try(&ws.state_path(), |state| {
                if dev {
                    state.dev_watchdog_level = 3;
                } else {
                    state.test_watchdog_level = 3;
                }
                Ok(())
            });
            let label = signal_role_label(kind);
            let text =
                format!("{label}连续两轮正常结束后没有发信号也没有产出新文件，已停下等你处理");
            stop_role_stalled(app, id, kind.id(), &text);
        }
        return;
    };

    if state.signal_burst >= 5 {
        let text = format!(
            "{} 连续 5 次发送信号但没有新的产出文件，已停下等你处理",
            signal_role_label(kind)
        );
        stop_role_stalled(app, id, kind.id(), &text);
        return;
    }

    if sig.signal == "blocked" {
        let _ = TaskState::patch_try(&ws.state_path(), |state| {
            if dev {
                state.dev_expected_report = None;
            } else {
                state.test_expected_report = None;
            }
            Ok(())
        });
        let kind_text = sig.kind.unwrap_or_else(|| "未说明".to_string());
        spawn_pm_blocked_notice(app, id, kind, &kind_text);
        return;
    }

    // done：校验本轮报告文件；不齐则回角色提醒，不通知 PM。
    let (ok, report_file) = role_report_valid(&ws, &state, kind);
    if !ok {
        let level = if dev {
            state.dev_watchdog_level
        } else {
            state.test_watchdog_level
        };
        if level == 0 {
            let _ = TaskState::patch_try(&ws.state_path(), |state| {
                if dev {
                    state.dev_watchdog_level = 1;
                } else {
                    state.test_watchdog_level = 1;
                }
                Ok(())
            });
            let prompt = prompts::render_meta(
                "role_report_missing",
                prompts::ROLE_REPORT_MISSING,
                &[
                    ("ROLE_LABEL", signal_role_label(kind)),
                    ("REPORT_FILE", &report_file),
                ],
            );
            spawn_role_reminder(app, id, kind, prompt);
        } else {
            let _ = TaskState::patch_try(&ws.state_path(), |state| {
                if dev {
                    state.dev_watchdog_level = 2;
                } else {
                    state.test_watchdog_level = 2;
                }
                Ok(())
            });
            spawn_pm_level2_notice(app, id, kind);
        }
        return;
    }

    let _ = TaskState::patch_try(&ws.state_path(), |state| {
        if dev {
            state.dev_expected_report = None;
        } else {
            state.test_expected_report = None;
        }
        Ok(())
    });
    if kind == AgentKind::Dev {
        spawn_dev_review_job(app, id);
    } else {
        let test_round = ws.next_test_round().saturating_sub(1);
        let formal = state.formal_test_rounds.contains(&test_round);
        if formal {
            if let Some(verdict) = crate::protocol::verdict_from_file(&ws.test_path(test_round)) {
                spawn_pm_test_notice(app, id, test_round, verdict);
            } else {
                spawn_test_result_review(app, id);
            }
        } else {
            spawn_test_result_review(app, id);
        }
    }
}

fn spawn_role_reminder(
    app: &Arc<AppState>,
    id: &str,
    kind: AgentKind,
    rendered: prompts::RenderedPrompt,
) {
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..20 {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(guard) = guard else {
            append_system_event(&app_bg, &task_id, "提醒角色没能送达：任务锁被占用");
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, signal_role_agent(kind));
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                runner
                    .send_framework_role_prompt(kind, "role-remind", rendered)
                    .await
            }
            Err(err) => Err(err),
        };
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        match result {
            Ok(run) => {
                let normal = !run.cancelled && run.error.is_none();
                role_turn_finished(&app_bg, &task_id, kind, normal);
            }
            Err(err) => {
                append_system_event(&app_bg, &task_id, &format!("角色提醒失败：{err:#}"));
            }
        }
    });
}

fn spawn_dev_review_job(app: &Arc<AppState>, id: &str) {
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..20 {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(guard) = guard else {
            append_system_event(&app_bg, &task_id, "PM 检查没能开始：任务锁被占用");
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, "pm");
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                runner.review_only().await
            }
            Err(err) => Err(err),
        };
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        match result {
            Ok(Some((round, verdict))) => {
                spawn_pm_review_notice(&app_bg, &task_id, round, verdict);
            }
            Ok(None) => {}
            Err(err) => {
                append_system_event(&app_bg, &task_id, &format!("PM 检查失败：{err:#}"));
            }
        }
    });
}

fn spawn_pm_review_notice(
    app: &Arc<AppState>,
    id: &str,
    round: u32,
    verdict: crate::protocol::CheckVerdict,
) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    let review_file = ws.review_display(round);
    let report_file = ws.latest_dev_report().display().to_string();
    let prompt = match verdict {
        crate::protocol::CheckVerdict::Fail => prompts::render_meta(
            "pm_review_fail",
            prompts::PM_REVIEW_FAIL,
            &[
                ("TASK_DIR", &ws.display_root()),
                ("WORK_DIR", &ws.code_display()),
                ("DOCS_DIR", &ws.docs_display()),
                ("ASSIGN_FILE", &ws.assign_display()),
                ("REVIEW_FILE", &review_file),
                ("REPORT_FILE", &report_file),
                ("REJECT_COUNT", &state.reject_count.to_string()),
                ("MAX_REJECT", &state.max_reject_count.to_string()),
            ],
        ),
        crate::protocol::CheckVerdict::Pass => {
            let requires_test = ws.tests_path().is_file() && ws.validate_tests().ok;
            let plan = state.plan.as_ref().filter(|plan| plan.is_active());
            let current = plan.and_then(|plan| plan.current());
            if requires_test && state.dev_step.is_some() {
                prompts::render_meta(
                    "pm_review_pass_test",
                    prompts::PM_REVIEW_PASS_TEST,
                    &[
                        ("TESTS_FILE", &ws.tests_display()),
                        ("REVIEW_FILE", &review_file),
                        ("WORK_DIR", &ws.code_display()),
                        ("DOCS_DIR", &ws.docs_display()),
                    ],
                )
            } else if let (Some(plan), Some(step)) = (plan, current) {
                prompts::render_meta(
                    "pm_review_pass_next_step",
                    prompts::PM_REVIEW_PASS_NEXT_STEP,
                    &[
                        ("DOCS_DIR", &ws.docs_display()),
                        ("WORK_DIR", &ws.code_display()),
                        ("REVIEW_FILE", &review_file),
                        ("STEP_ID", &step.id.to_string()),
                        ("STEP_TITLE", &step.title),
                        ("STEP_TOTAL", &plan.steps.len().to_string()),
                    ],
                )
            } else if requires_test {
                prompts::render_meta(
                    "pm_review_pass_test",
                    prompts::PM_REVIEW_PASS_TEST,
                    &[
                        ("TESTS_FILE", &ws.tests_display()),
                        ("REVIEW_FILE", &review_file),
                        ("WORK_DIR", &ws.code_display()),
                        ("DOCS_DIR", &ws.docs_display()),
                    ],
                )
            } else {
                prompts::render_meta(
                    "pm_review_pass_deliver",
                    prompts::PM_REVIEW_PASS_DELIVER,
                    &[
                        ("REVIEW_FILE", &review_file),
                        ("WORK_DIR", &ws.code_display()),
                        ("DOCS_DIR", &ws.docs_display()),
                    ],
                )
            }
        }
    };
    spawn_pm_notice_loop(app, id, prompt);
}

fn spawn_pm_test_notice(
    app: &Arc<AppState>,
    id: &str,
    test_round: u32,
    verdict: crate::protocol::CheckVerdict,
) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let review_round = ws.next_review_round().saturating_sub(1);
    let review_file = ws.review_display(review_round.max(1));
    let test_file = ws.test_path(test_round).display().to_string();
    let prompt = match verdict {
        crate::protocol::CheckVerdict::Pass => prompts::render_meta(
            "pm_test_pass",
            prompts::PM_TEST_PASS,
            &[
                ("TEST_NO", &test_round.to_string()),
                ("TEST_FILE", &test_file),
                ("REVIEW_FILE", &review_file),
                ("WORK_DIR", &ws.code_display()),
                ("DOCS_DIR", &ws.docs_display()),
            ],
        ),
        crate::protocol::CheckVerdict::Fail => prompts::render_meta(
            "pm_test_fail",
            prompts::PM_TEST_FAIL,
            &[
                ("TEST_NO", &test_round.to_string()),
                ("TEST_FILE", &test_file),
                ("REVIEW_FILE", &review_file),
                ("TESTS_FILE", &ws.tests_display()),
                ("WORK_DIR", &ws.code_display()),
                ("DOCS_DIR", &ws.docs_display()),
            ],
        ),
    };
    spawn_pm_notice_loop(app, id, prompt);
}

fn spawn_pm_blocked_notice(app: &Arc<AppState>, id: &str, kind: AgentKind, blocked_kind: &str) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let actions = transcript_tail_actions(&ws, kind, 20);
    let prompt = prompts::render_meta(
        "pm_signal_blocked",
        prompts::PM_SIGNAL_BLOCKED,
        &[
            ("ROLE_LABEL", signal_role_label(kind)),
            ("KIND", blocked_kind),
            ("TASK_DIR", &ws.display_root()),
            ("WORK_DIR", &ws.code_display()),
            ("ACTIONS", &actions),
        ],
    );
    spawn_pm_notice_loop(app, id, prompt);
}

fn spawn_pm_level2_notice(app: &Arc<AppState>, id: &str, kind: AgentKind) {
    let Ok(ws) = open_ws(app, id) else {
        return;
    };
    let Ok(state) = load_state(&ws) else {
        return;
    };
    let actions = transcript_tail_actions(&ws, kind, 20);
    let (ok, report_file) = role_report_valid(&ws, &state, kind);
    let report_state = if ok {
        format!("{report_file} 已存在但该角色没有发信号")
    } else {
        format!("{report_file} 不存在")
    };
    let prompt = prompts::render_meta(
        "pm_signal_level2",
        prompts::PM_SIGNAL_LEVEL2,
        &[
            ("ROLE_LABEL", signal_role_label(kind)),
            ("TASK_DIR", &ws.display_root()),
            ("WORK_DIR", &ws.code_display()),
            ("REPORT_STATE", &report_state),
            ("ACTIONS", &actions),
        ],
    );
    spawn_pm_notice_loop(app, id, prompt);
}

/// 给 PM 发一条固定通知并跑一轮；如果 PM 只回复文字没调接口，最多再催 2 次，
/// 仍无动作就停下并通知用户接管。
fn spawn_pm_notice_loop(app: &Arc<AppState>, id: &str, initial: prompts::RenderedPrompt) {
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..120 {
            if let Some(locked) = app_bg.chat_locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(_chat_guard) = guard else {
            append_system_event(&app_bg, &task_id, "PM 信号通知没能送达：聊天锁被占用");
            return;
        };
        let mut current = initial;
        for _attempt in 0..3 {
            let Ok(ws) = open_ws(&app_bg, &task_id) else {
                return;
            };
            let Ok(state) = load_state(&ws) else {
                return;
            };
            if state.hidden {
                return;
            }
            // 已经挂起等用户：不再发通知、也不再催 PM 派活。
            if state.waiting_for_user() {
                return;
            }
            let before = app_bg.action_seq(&task_id);
            let state_path = ws.state_path();
            let task_dir = ws.display_root();
            let cfg = app_bg.cfg();
            let bus = app_bg.bus.clone();
            let control_url = app_bg.control_url.clone();
            let pm_gate = app_bg.pm_gate(&task_id);
            let chat_rx = app_bg.register_chat(&task_id);
            let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
                Ok(mut runner) => {
                    runner.set_cancel(chat_rx);
                    runner.set_pm_gate(pm_gate);
                    runner.set_chat_mode(true);
                    runner.signal_notice_pm(current).await
                }
                Err(err) => Err(err),
            };
            app_bg.clear_chat(&task_id);
            match &result {
                Ok(()) => app_bg.publish_chat_event(&task_id, "PM 回复完成".to_string()),
                Err(err) => {
                    app_bg.publish_chat_event(&task_id, format!("PM 信号回复失败：{err:#}"))
                }
            }
            if let Err(err) = &result {
                append_role_system_event(
                    &app_bg,
                    &task_id,
                    "pm",
                    &format!("PM 信号通知回合调用失败：{err:#}"),
                );
                return;
            }
            let after_state = open_ws(&app_bg, &task_id)
                .and_then(|ws| load_state(&ws))
                .ok();
            let stopped = after_state
                .as_ref()
                .and_then(|state| state.last_error.as_deref())
                .is_some_and(|err| err.contains("停止"));
            if stopped {
                return;
            }
            let had_intent = dispatch_pending_intent(&app_bg, &task_id);
            let acted =
                app_bg.action_seq(&task_id) > before || had_intent || app_bg.is_executing(&task_id);
            if acted {
                if let Ok(ws) = open_ws(&app_bg, &task_id) {
                    let _ = TaskState::patch_try(&ws.state_path(), |state| {
                        state.signal_action_chase = 0;
                        Ok(())
                    });
                }
                return;
            }
            // PM 宣告了「卡住、需要用户做什么」：这是有效处理，停止催办。
            if after_state
                .as_ref()
                .is_some_and(|state| state.waiting_for_user())
            {
                if let Ok(ws) = open_ws(&app_bg, &task_id) {
                    let _ = TaskState::patch_try(&ws.state_path(), |state| {
                        state.signal_action_chase = 0;
                        Ok(())
                    });
                }
                return;
            }
            let misses = TaskState::patch_try(&state_path, |state| {
                state.signal_action_chase = state.signal_action_chase.saturating_add(1);
                Ok(())
            })
            .map(|state| state.signal_action_chase)
            .unwrap_or(3);
            if misses <= 2 {
                append_role_system_event(
                    &app_bg,
                    &task_id,
                    "pm",
                    &format!("PM 收到信号通知后没有调用接口，框架再提醒一次（第 {misses}/2 次）"),
                );
                current = prompts::render_meta(
                    "pm_signal_action_remind",
                    prompts::PM_SIGNAL_ACTION_REMIND,
                    &[("TASK_DIR", &task_dir)],
                );
                continue;
            }
            let text = "PM 收到信号通知后连续 2 次没有调用控制接口，已停下等你处理".to_string();
            stop_role_stalled(&app_bg, &task_id, "pm", &text);
            return;
        }
    });
}

/// 写一条信号事件并记录待处理信号；body 解析失败返回中文 400。
async fn role_signal(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    body: Result<Json<SignalRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let req = body
        .map_err(|_| {
            ApiError::bad_request(
                "signal 接口只接受固定格式：{\"signal\":\"done\"} 或 {\"signal\":\"blocked\",\"kind\":\"任务书矛盾|环境问题|外部依赖\"}，不要带其他字段",
            )
        })?
        .0;
    let ws = open_ws(&app, &id)?;
    let dev_token = ws.ensure_dev_control_token().map_err(ApiError::internal)?;
    let test_token = ws.ensure_test_control_token().map_err(ApiError::internal)?;
    let provided = header_token(&headers).trim().to_string();
    let kind = if provided.is_empty() {
        None
    } else if provided == dev_token {
        Some(AgentKind::Dev)
    } else if provided == test_token {
        Some(AgentKind::Test)
    } else {
        None
    };
    let Some(kind) = kind else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "信号接口鉴权失败：缺少或错误的开发/测试信号令牌",
        ));
    };
    let signal = req.signal.trim().to_ascii_lowercase();
    let kind_text = match signal.as_str() {
        "done" => {
            if req.kind.is_some() {
                return Err(ApiError::bad_request(
                    "done 信号不接受 kind 字段：只发 {\"signal\":\"done\"}",
                ));
            }
            None
        }
        "blocked" => {
            let Some(blocked) = req.kind.as_deref().map(str::trim) else {
                return Err(ApiError::bad_request(
                    "blocked 信号必须带 kind：任务书矛盾 / 环境问题 / 外部依赖",
                ));
            };
            if !matches!(blocked, "任务书矛盾" | "环境问题" | "外部依赖") {
                return Err(ApiError::bad_request(
                    "kind 只能是：任务书矛盾 / 环境问题 / 外部依赖",
                ));
            }
            Some(blocked.to_string())
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "signal 只能是 done 或 blocked，收到：{other}"
            )));
        }
    };
    let dev = kind == AgentKind::Dev;
    let mut duplicate = false;
    let state = TaskState::patch_try(&ws.state_path(), |state| {
        let slot = if dev {
            &mut state.dev_signal
        } else {
            &mut state.test_signal
        };
        if slot.is_some() {
            duplicate = true;
            return Ok(());
        }
        *slot = Some(RoleSignal {
            signal: signal.clone(),
            kind: kind_text.clone(),
            at: crate::state::timestamp(),
        });
        state.reset_watchdog(dev);
        Ok(())
    });
    if duplicate {
        append_role_signal_event(
            &app,
            &ws,
            kind.id(),
            &format!(
                "忽略{}重复信号：本轮已经发过信号，等待框架处理",
                signal_role_label(kind)
            ),
        );
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": true, "ignored": true })),
        ));
    }
    state.map_err(|err| ApiError::internal(format!("记录信号失败：{err:#}")))?;
    let label = signal_role_label(kind);
    let text = match signal.as_str() {
        "done" => format!("{label}：已完成本轮"),
        _ => format!("{label}：被卡住（{}）", kind_text.unwrap_or_default()),
    };
    append_role_signal_event(&app, &ws, kind.id(), &text);
    let running = SessionManager::global()
        .snapshot(&id, kind)
        .map(|snapshot| snapshot.status == "running")
        .unwrap_or(false);
    if !running {
        let app_bg = app.clone();
        let task_id = id.to_string();
        tokio::spawn(async move {
            role_turn_finished(&app_bg, &task_id, kind, true);
        });
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "role": signal_role_agent(kind) })),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SignalRequest {
    #[serde(default)]
    signal: String,
    #[serde(default)]
    kind: Option<String>,
}

/// 交付前置校验：最近检查 PASS、清单没有未完成步骤、有正式测试要求时最近测试 PASS。
/// `accept_test_risk` 为 true 时允许在最近正式测试 FAIL 的情况下显式确认风险交付。
fn deliver_blocked_reason(
    ws: &TaskWorkspace,
    state: &TaskState,
    accept_test_risk: bool,
) -> Option<String> {
    let review_round = ws.next_review_round().saturating_sub(1);
    match crate::protocol::verdict_from_file(&ws.review_path(review_round)) {
        Some(crate::protocol::CheckVerdict::Pass) => {}
        Some(_) => return Some("最近一次检查未通过，不能交付".to_string()),
        None => return Some("还没有可用的检查结论（CHECK: PASS），不能交付".to_string()),
    }
    if let Some(plan) = state.plan.as_ref().filter(|plan| plan.is_active()) {
        let unfinished = plan
            .steps
            .iter()
            .filter(|step| step.status != StepStatus::Done)
            .count();
        if unfinished > 1 || state.dev_step.is_none() {
            return Some("执行清单还有未完成的步骤，不能交付".to_string());
        }
    }
    if ws.tests_path().is_file() {
        let tests = ws.validate_tests();
        if tests.ok {
            let test_round = ws.next_test_round().saturating_sub(1);
            if test_round == 0 || !state.formal_test_rounds.contains(&test_round) {
                return Some(
                    "存在合规测试用例：需要先调用 /control/retest 完成正式测试".to_string(),
                );
            }
            match crate::protocol::verdict_from_file(&ws.test_path(test_round)) {
                Some(crate::protocol::CheckVerdict::Pass) => {}
                Some(crate::protocol::CheckVerdict::Fail) if accept_test_risk => {}
                Some(_) => {
                    return Some(
                        "最近一次正式测试未通过；如确认接受风险，请在请求体带 {\"accept_test_risk\":true} 重新调用 /control/deliver".to_string(),
                    );
                }
                None => return Some("最近一次正式测试没有 CHECK 结论，不能交付".to_string()),
            }
        }
    }
    None
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliverRequest {
    #[serde(default, alias = "acceptTestRisk")]
    accept_test_risk: bool,
}

async fn control_deliver(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let req: DeliverRequest = if body.is_empty() {
        DeliverRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|err| ApiError::bad_request(format!("请求体不合法：{err}")))?
    };
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("任务正在执行，等这一轮结束再交付"));
    }
    if let Some(reason) = deliver_blocked_reason(&ws, &state, req.accept_test_risk) {
        return Err(ApiError::conflict(reason));
    }
    if req.accept_test_risk {
        let test_round = ws.next_test_round().saturating_sub(1);
        if test_round > 0
            && matches!(
                crate::protocol::verdict_from_file(&ws.test_path(test_round)),
                Some(crate::protocol::CheckVerdict::Fail)
            )
        {
            append_system_event(
                &app,
                &id,
                &format!(
                    "PM 显式接受正式测试未通过的风险（TEST-{test_round} CHECK: FAIL），继续交付"
                ),
            );
        }
    }
    // PM 真派活了：解除「卡住等用户」。
    clear_blocked_state(&app, &id);
    app.bump_action(&id);
    if app.chat_running(&id) || app.pending_intent_kind(&id).is_some() {
        ensure_intent_slot(&app, &id, IntentKind::Deliver)?;
        app.set_intent(&id, IntentKind::Deliver, "", false, "", "", false, None);
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": true, "queued": true, "intent": "deliver" })),
        ));
    }
    spawn_deliver(&app, &id);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "intent": "deliver" })),
    ))
}

fn spawn_deliver(app: &Arc<AppState>, id: &str) {
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..20 {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(guard) = guard else {
            append_system_event(&app_bg, &task_id, "交付没能开始：任务锁被占用");
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, "pm");
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                runner.deliver_approved().await
            }
            Err(err) => Err(err),
        };
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        if let Err(err) = result {
            append_system_event(&app_bg, &task_id, &format!("交付失败：{err:#}"));
        }
        maybe_advance(&app_bg, &task_id);
    });
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AdjustRequest {
    #[serde(default)]
    target: String,
    #[serde(default)]
    content: String,
}

/// `POST /control/adjust`：PM 中途调整已派出的角色；内容必须先落盘到
/// `assign/ADJUST-<n>.md`，再排队注入角色会话（不打断当前 turn）。
async fn control_adjust(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    body: Result<Json<AdjustRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let req = body
        .map_err(|_| {
            ApiError::bad_request(
                "adjust 接口需要 JSON：{\"target\":\"dev\"|\"test\",\"content\":\"调整正文\"}",
            )
        })?
        .0;
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let kind = match req.target.trim() {
        "dev" => AgentKind::Dev,
        "test" => AgentKind::Test,
        other => {
            return Err(ApiError::bad_request(format!(
                "target 只能是 dev 或 test，收到：{other}"
            )));
        }
    };
    let content = req.content.trim();
    if content.is_empty() {
        return Err(ApiError::bad_request("content 不能为空：写清要调整什么"));
    }
    if content.chars().count() > 4000 {
        return Err(ApiError::bad_request("content 太长（上限 4000 字）"));
    }
    let assign_dir = ws.assign_dir();
    std::fs::create_dir_all(&assign_dir)
        .map_err(|err| ApiError::internal(format!("创建任务书目录失败：{err:#}")))?;
    let mut max = 0u32;
    if let Ok(entries) = std::fs::read_dir(&assign_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(rest) = name
                .strip_prefix("ADJUST-")
                .and_then(|r| r.strip_suffix(".md"))
                && let Ok(number) = rest.parse::<u32>()
            {
                max = max.max(number);
            }
        }
    }
    let no = max + 1;
    let path = assign_dir.join(format!("ADJUST-{no}.md"));
    let body_text = format!(
        "# PM 中途调整（第 {no} 号）\n\n- 时间：{}\n- 目标角色：{}\n\n## 调整内容\n\n{content}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        signal_role_label(kind)
    );
    std::fs::write(&path, body_text)
        .map_err(|err| ApiError::internal(format!("写入调整文件失败：{err:#}")))?;
    let adjust_file = ws.relative_display(&path.display().to_string());
    // PM 正在直接指挥角色：解除「卡住等用户」，后续信号照常通知。
    clear_blocked_state(&app, &id);
    app.bump_action(&id);
    append_role_signal_event(
        &app,
        &ws,
        kind.id(),
        &format!(
            "PM 向{}发出中途调整：{}",
            signal_role_label(kind),
            adjust_file
        ),
    );
    let prompt = prompts::render_meta(
        "role_adjust",
        prompts::ROLE_ADJUST,
        &[
            ("ADJUST_FILE", &adjust_file),
            ("WORK_DIR", &ws.code_display()),
            ("TASK_DIR", &ws.display_root()),
            ("ROLE_LABEL", signal_role_label(kind)),
        ],
    );
    spawn_adjust_turn(&app, &id, kind, prompt);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "file": adjust_file, "target": signal_role_agent(kind) })),
    ))
}

fn spawn_adjust_turn(
    app: &Arc<AppState>,
    id: &str,
    kind: AgentKind,
    rendered: prompts::RenderedPrompt,
) {
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        // 排队注入：等到当前角色轮次/框架阶段释放任务锁再送，不做 30 秒超时丢弃
        // （模型长 turn 经常超过 30 秒，超时会让中途调整静默丢失）。
        let guard = loop {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                break locked;
            }
            let gone = open_ws(&app_bg, &task_id).is_err();
            if gone {
                append_system_event(&app_bg, &task_id, "中途调整取消：任务已不存在");
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, signal_role_agent(kind));
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                runner
                    .send_framework_role_prompt(kind, "role-adjust", rendered)
                    .await
            }
            Err(err) => Err(err),
        };
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        match result {
            Ok(run) => {
                let normal = !run.cancelled && run.error.is_none();
                role_turn_finished_ex(&app_bg, &task_id, kind, normal, false, false);
            }
            Err(err) => {
                append_system_event(&app_bg, &task_id, &format!("中途调整送达失败：{err:#}"));
            }
        }
    });
}

/// `GET /control/status`：PM 回答"进度怎么样"、判断能不能派发。
async fn control_status(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<ControlStatus>, ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    let job = state.job.as_ref().map(job_dto);
    // 刚登记意图、后台还没接手时算 queued：否则 PM 一查就看到 idle，会误报没启动。
    let queued = app
        .intents
        .lock()
        .map(|intents| intents.contains_key(&id))
        .unwrap_or(false);
    let state_text = if state.status == StageStatus::Delivered && !queued && !state.status.is_busy()
    {
        "delivered"
    } else if state.status.is_busy() {
        "running"
    } else if queued {
        "queued"
    } else {
        "idle"
    };
    // 聊天回复不登记 job、也不改 status：只看状态会得出「没人在跑」，
    // PM 据此判断就会误报进度。
    let chat_running = app.chat_running(&id);
    let agent = match (&job, chat_running) {
        (Some(job), _) => job.agent.clone(),
        (None, true) => "pm".to_string(),
        (None, false) => "—".to_string(),
    };
    Ok(Json(ControlStatus {
        state: state_text.to_string(),
        stage: status_key(state.status),
        agent,
        started_at: job.as_ref().map(|job| job.started_at.clone()),
        elapsed_sec: job.as_ref().map(|job| job.elapsed_sec).unwrap_or(0),
        reject_count: state.reject_count,
        last_error: state.last_error.clone(),
        chat_running,
    }))
}

/// PM 侧长任务的中文名，用于 409 冲突提示。
fn intent_label(kind: IntentKind) -> &'static str {
    match kind {
        IntentKind::Dev => "派发开发",
        IntentKind::Plan => "整理文档",
        IntentKind::Prototype => "画原型",
        IntentKind::Test => "独立测试",
        IntentKind::TestDirect => "直接测试",
        IntentKind::Deliver => "交付",
    }
}

/// 同一轮聊天里，PM 侧长任务（文档/原型/重测）只能挂起一个。
///
/// `/plan`、`/prototype` 都必须在 PM 本轮回复结束后才执行；如果 PM 在同一轮里
/// 先后登记两个不同类型的意图，旧实现是单槽 last-wins，前者会被静默覆盖
/// （实测：`/plan` 被 `/prototype` 顶掉，文档阶段整段消失）。这里让冲突方返回
/// 409，保留先受理的那个；同类型重复登记仍允许覆盖（PM 在本轮内修正目标）。
fn conflicting_pm_intent(existing: Option<IntentKind>, incoming: IntentKind) -> Option<IntentKind> {
    let existing = existing?;
    let both_pm_long = matches!(
        existing,
        IntentKind::Plan
            | IntentKind::Prototype
            | IntentKind::Test
            | IntentKind::TestDirect
            | IntentKind::Deliver
    ) && matches!(
        incoming,
        IntentKind::Plan
            | IntentKind::Prototype
            | IntentKind::Test
            | IntentKind::TestDirect
            | IntentKind::Deliver
    );
    (both_pm_long && existing != incoming).then_some(existing)
}

/// 同一轮只能挂起一个不同类型的 PM 长任务：先受理的保留，后来者 409。
fn ensure_intent_slot(app: &Arc<AppState>, id: &str, kind: IntentKind) -> Result<(), ApiError> {
    let Some(existing) = conflicting_pm_intent(app.pending_intent_kind(id), kind) else {
        return Ok(());
    };
    Err(ApiError::conflict(format!(
        "上一项任务「{}」已受理、将在本轮聊天结束后执行，不能在同一轮再提交「{}」；请先结束本轮，等「{}」完成后再提交下一项",
        intent_label(existing),
        intent_label(kind),
        intent_label(existing)
    )))
}

/// 校验并登记意图。
///
/// 派单规则（设计文档「派单立即生效 / 最后说了算」）：
/// - `/dev`：**一律受理即启动**，不等 PM 把话说完。开发空闲时直接拉起；
///   开发正在跑时「受理即替换」——停旧、换任务书、立刻重启，零 409。
/// - `/plan`、`/prototype`、`/retest`、`/test`：PM 侧长任务，必须等当前聊天轮次结束
///   （释放 PM 串行锁）后才启动，登记意图由 `send_chat` 收尾接管；同一轮里
///   不同类型只能挂起一个，后来者 409，避免旧意图被静默覆盖。
#[allow(clippy::too_many_arguments)]
fn register_intent(
    app: &Arc<AppState>,
    id: &str,
    headers: &axum::http::HeaderMap,
    kind: IntentKind,
    feature: &str,
    fresh: bool,
    goal: &str,
    reason: &str,
    new_session: bool,
    step: Option<u32>,
) -> Result<(), ApiError> {
    let ws = open_ws(app, id)?;
    check_control_token(&ws, headers)?;
    let state = load_state(&ws)?;
    let dev_busy =
        state.status.is_busy() && state.job.as_ref().map(|job| job.agent.as_str()) == Some("dev");
    if state.status.is_busy() && !dev_busy {
        // PM 侧长任务（写文档/画原型/检查/说明书）占着 PM 串行锁，此时不受理。
        return Err(ApiError::conflict("PM 正在执行，请等这一轮结束再派发"));
    }
    // 执行清单：一次派单只能对一步。清单进行中省略 step 就绑当前步；
    // 给了但对不上直接拒绝，杜绝「一份任务书把后面几步一起派出去」。
    let step = if kind == IntentKind::Dev {
        match (state.plan_active(), step) {
            (true, None) => state
                .plan
                .as_ref()
                .and_then(|plan| plan.current())
                .map(|s| s.id),
            (true, Some(given)) => {
                let current = state
                    .plan
                    .as_ref()
                    .and_then(|plan| plan.current())
                    .map(|s| s.id);
                if current == Some(given) {
                    Some(given)
                } else if let Some(current) = current {
                    return Err(ApiError::conflict(format!(
                        "当前是第 {current} 步，不能派第 {given} 步；清单一次只推进当前步"
                    )));
                } else {
                    return Err(ApiError::conflict("执行清单已全部完成，不能再派步"));
                }
            }
            (false, Some(_)) => {
                return Err(ApiError::bad_request(
                    "当前没有进行中的执行清单，派单不要带 step",
                ));
            }
            (false, None) => None,
        }
    } else {
        None
    };
    let goal = normalize_goal(kind, goal)
        .map_err(ApiError::bad_request)?
        .to_string();
    let reason = reason.to_string();

    // 同一轮只能挂起一个不同类型的 PM 长任务：先受理的保留，后来者 409。
    // 必须在 set_intent 之前判断，否则旧意图已经被覆盖，回滚不回来。
    ensure_intent_slot(app, id, kind)?;

    // 同类型 last-wins：先登记（最新一次覆盖旧意图），dev 再据此立即启动。
    // PM 真派活了：解除「卡住等用户」。
    clear_blocked_state(app, id);
    app.set_intent(id, kind, feature, fresh, &goal, &reason, new_session, step);
    app.bump_action(id);

    if kind == IntentKind::Dev {
        if dev_busy {
            // 先记下这一代句柄：旧 runner 收尾时据此认定「这是换单，不是失败」，
            // 目标模式不把它当成错误结束。
            if let Some(seq) = app.job_seq_for(id, "dev") {
                app.mark_replacing_dev(id, seq);
            }
            // 受理即替换：先停旧开发（归因 PM），事件写「替换旧任务」。
            app.signal_stop_targeted(id, "pm", "dev", None);
            let text = "PM 派发了新任务书，替换了执行中的旧任务";
            // 落进对话文件：刷新页面后仍可追溯，不只活在 SSE 总线里。
            let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", text));
            app.publish_sync_event(id);
            app.bus.publish(crate::timeline::TimelineEvent {
                task_id: id.to_string(),
                at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                kind: "event".to_string(),
                agent: Some("pm".to_string()),
                text: text.to_string(),
                seq: None,
                detail: None,
            });
        }
        spawn_dev_now(app, id);
    }
    Ok(())
}

/// 把最近一次尚未计入的检查/正式测试 FAIL 记进 `reject_count`。
/// 检查 FAIL 与正式测试 FAIL 各自只计一次（按轮次号去重）。
fn count_failed_rounds(ws: &TaskWorkspace, state: &mut TaskState) {
    let review_round = ws.next_review_round().saturating_sub(1);
    if review_round > state.reject_counted_review
        && matches!(
            crate::protocol::verdict_from_file(&ws.review_path(review_round)),
            Some(crate::protocol::CheckVerdict::Fail)
        )
    {
        state.reject_count = state.reject_count.saturating_add(1);
        state.reject_counted_review = review_round;
    }
    let test_round = ws.next_test_round().saturating_sub(1);
    if test_round > state.reject_counted_test
        && state.formal_test_rounds.contains(&test_round)
        && matches!(
            crate::protocol::verdict_from_file(&ws.test_path(test_round)),
            Some(crate::protocol::CheckVerdict::Fail)
        )
    {
        state.reject_count = state.reject_count.saturating_add(1);
        state.reject_counted_test = test_round;
    }
}

/// 触发一次打回上限反思：停回讨论态由调用方保证，换新开发会话、发通知、起反思任务。
fn trigger_cap_reflection(app: &Arc<AppState>, id: &str, state: &TaskState) {
    let reason = format!(
        "打回次数已达上限（{} 次）：已让 PM 停下来反思并重排方案（第 {} 次），随后换新开发会话再试",
        state.max_reject_count, state.cap_reflections
    );
    append_system_event(app, id, &reason);
    if let Err(err) = crate::notify::emit(
        &app.cfg().base_dir,
        id,
        &state.title,
        "reflection",
        &reason,
        &state.status.label(),
    ) {
        eprintln!("[通知] 写入失败：{err:#}");
    }
    spawn_cap_reflection(app, id);
}

/// 立即启动一次开发派单：取最新意图（last-wins），在后台等任务锁后
/// `run_assigned`。不等 PM 聊天轮次结束——这是「派单立即生效」的落地点。
///
/// 换单时旧开发被停、任务锁还被旧 runner 持有，这里用异步重试等锁（最多
/// 10 秒），拿到锁才启动，避免新旧开发并发；拿不到就把意图放回表里并
/// 延迟自愈重试一次，不把 202 打成 5xx，也不让意图永远滞留。
fn spawn_dev_now(app: &Arc<AppState>, id: &str) {
    let Some(intent) = app.take_intent(id) else {
        return;
    };
    if intent.kind != IntentKind::Dev {
        // plan/prototype 不该走这里：放回去，由聊天收尾接管。
        app.set_intent(
            id,
            intent.kind,
            &intent.feature,
            intent.fresh,
            &intent.goal,
            &intent.reason,
            intent.new_session,
            intent.step,
        );
        return;
    }
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        // 等任务锁：换单时旧 runner 还在收尾。最多等 10 秒。
        let mut guard = None;
        for _ in 0..20 {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(guard) = guard else {
            // 拿不到锁（旧 runner 收尾异常慢）：把意图留回表里，并自愈重试一次，
            // 不依赖「恰好有一轮聊天在收尾」才补启动，避免意图永远滞留。
            app_bg.set_intent(
                &task_id,
                intent.kind,
                &intent.feature,
                intent.fresh,
                &intent.goal,
                &intent.reason,
                intent.new_session,
                intent.step,
            );
            let retry_app = app_bg.clone();
            let retry_id = task_id.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                spawn_dev_now(&retry_app, &retry_id);
            });
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        // 打回计数：最近一次检查/正式测试 FAIL 尚未计入时在这里累计；到上限
        // 就停下来让 PM 反思重排（不再自动停死），本次开发派单不执行。
        let cap_state = TaskState::patch_try(&ws.state_path(), |state| {
            count_failed_rounds(&ws, state);
            if state.reject_count >= state.max_reject_count {
                let reason = format!(
                    "打回次数已达上限（{} 次）：已让 PM 停下来反思并重排方案（第 {} 次），随后换新开发会话再试",
                    state.max_reject_count,
                    state.cap_reflections + 1
                );
                state.begin_cap_reflection();
                state.start_new_dev_session();
                state.dev_expected_report = None;
                state.stop_to_chat(reason);
            }
            Ok(())
        });
        if let Ok(state) = &cap_state
            && state.cap_reflection_pending
        {
            drop(guard);
            trigger_cap_reflection(&app_bg, &task_id, state);
            return;
        }
        let (job_rx, job_seq) = app_bg.register_job(&task_id, "dev");
        match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                if let Err(err) = runner
                    .run_assigned(
                        &intent.goal,
                        &intent.reason,
                        intent.new_session,
                        intent.step,
                    )
                    .await
                {
                    eprintln!("[调度] 派单执行失败：{err:#}");
                }
            }
            Err(err) => eprintln!("[调度] 派单打开任务失败：{err:#}"),
        }
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        // 被换单替掉的这一轮不算「做完」：目标不在这里收口，新任务会接着跑。
        if app_bg.take_replacing_dev(&task_id, job_seq) {
            return;
        }
        // 反思优先于清单追问：打回到上限后要先把 PM 压一遍、以用户口吻重问方向，
        // 而不是立刻催「下一步派谁」。
        if let Ok(ws_now) = open_ws(&app_bg, &task_id)
            && let Ok(state_now) = load_state(&ws_now)
            && state_now.cap_reflection_pending
        {
            spawn_cap_reflection(&app_bg, &task_id);
            return;
        }
        let normal = open_ws(&app_bg, &task_id)
            .and_then(|ws| load_state(&ws))
            .map(|state| state.last_error.is_none())
            .unwrap_or(false);
        role_turn_finished(&app_bg, &task_id, AgentKind::Dev, normal);
        if !normal {
            maybe_advance(&app_bg, &task_id);
        }
    });
}

/// 派给开发时 `goal` 是任务书正文，必须写清目标/范围/不做/验收；
/// 只整理文档或画原型时允许省略（沿用"按用户最新要求执行"）。
fn normalize_goal<'a>(kind: IntentKind, goal: &'a str) -> Result<&'a str, String> {
    let goal = goal.trim();
    if kind == IntentKind::Dev {
        if goal.chars().count() < MIN_BRIEF_CHARS {
            return Err(format!(
                "派工单太短：请在 goal 里写清「目标、范围（改哪些文件/界面）、不做什么、怎么算通过」，至少 {MIN_BRIEF_CHARS} 字。框架会原样落成 assign/ASSIGN.md 交给开发，用户原话不会转给开发。"
            ));
        }
        return Ok(goal);
    }
    Ok(if goal.is_empty() {
        "按用户最新要求执行"
    } else {
        goal
    })
}

/// `POST /control/dev`：直接开发，不写文档。
async fn control_dev(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ControlDev>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    register_intent(
        &app,
        &id,
        &headers,
        IntentKind::Dev,
        "",
        req.fresh,
        &req.goal,
        &req.reason,
        req.new_session,
        req.step,
    )?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "intent": "dev" })),
    ))
}

/// `POST /control/plan`：只整理文档，写完停下等用户审核。
async fn control_plan(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ControlDev>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    register_intent(
        &app,
        &id,
        &headers,
        IntentKind::Plan,
        "",
        req.fresh,
        &req.goal,
        &req.reason,
        false,
        None,
    )?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "intent": "plan" })),
    ))
}

/// `POST /control/prototype`：只画原型图，画完停下等用户审核。
async fn control_prototype(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ControlDev>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    register_intent(
        &app,
        &id,
        &headers,
        IntentKind::Prototype,
        &req.feature,
        false,
        &req.goal,
        &req.reason,
        false,
        None,
    )?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "intent": "prototype" })),
    ))
}

/// 一次提交/替换清单的步数上限：太碎会把 PM 变成流水线工人，太粗又失去可见性。
const MAX_PLAN_STEPS: usize = 20;
const MAX_STEP_TITLE_CHARS: usize = 120;

#[derive(Debug, Deserialize)]
struct StepSubmission {
    #[serde(default)]
    title: String,
    #[serde(default)]
    acceptance: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ControlSteps {
    #[serde(default)]
    steps: Vec<StepSubmission>,
}

#[derive(Debug, Deserialize)]
struct StepUpdate {
    #[serde(default)]
    status: String,
    #[serde(default)]
    note: String,
}

/// 校验并规整 PM 提交的步骤：标题必填、步数有上限。
fn build_plan_steps(steps: Vec<StepSubmission>) -> Result<Vec<PlanStep>, ApiError> {
    if steps.is_empty() {
        return Err(ApiError::bad_request("清单不能为空：至少提交一步"));
    }
    if steps.len() > MAX_PLAN_STEPS {
        return Err(ApiError::bad_request(format!(
            "一次最多提交 {MAX_PLAN_STEPS} 步：请合并过细的步骤"
        )));
    }
    let mut out = Vec::with_capacity(steps.len());
    for (index, raw) in steps.into_iter().enumerate() {
        // 标题要进提示词里的 markdown 表格：折叠换行/连续空白，避免把表格撑断。
        let title = raw.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            return Err(ApiError::bad_request(format!(
                "第 {} 步缺少 title",
                index + 1
            )));
        }
        if title.chars().count() > MAX_STEP_TITLE_CHARS {
            return Err(ApiError::bad_request(format!(
                "第 {} 步标题太长（上限 {MAX_STEP_TITLE_CHARS} 字）",
                index + 1
            )));
        }
        let acceptance = raw
            .acceptance
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
        out.push(PlanStep {
            id: index as u32 + 1,
            title,
            acceptance: acceptance.filter(|text| !text.is_empty()),
            status: StepStatus::Pending,
            evidence: Vec::new(),
            note: String::new(),
            done_at: None,
            dev_round: None,
            review_no: None,
        });
    }
    Ok(out)
}

/// `POST /control/steps`：PM 提交执行清单。
///
/// 没有进行中的清单时建一份新的；已有清单时只替换「未完成的部分」，
/// 已完成的步骤由框架保留，防止把做完的步骤改回未完成。
async fn control_steps(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ControlSteps>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let steps = build_plan_steps(req.steps)?;
    let state = TaskState::patch_try(&ws.state_path(), |state| {
        if state.plan_active() {
            // 有步骤正在执行时改清单会把它从台账里挤掉：等这一步结束再改。
            let running = state.plan.as_ref().is_some_and(|plan| {
                plan.steps
                    .iter()
                    .any(|item| item.status == StepStatus::Doing)
            });
            if running {
                anyhow::bail!("有步骤正在执行，等这一步结束再改清单");
            }
            state.replace_plan_tail(steps.clone())
        } else {
            state.start_plan(steps.clone());
            Ok(())
        }
    })
    .map_err(|err| ApiError::conflict(format!("{err:#}")))?;
    let total = state
        .plan
        .as_ref()
        .map(|plan| plan.steps.len())
        .unwrap_or(0);
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), &id, app.bus.clone())
    {
        reporter.info(&format!("执行清单已提交：共 {total} 步"));
    }
    app.publish_sync_event(&id);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "plan": state.plan })),
    ))
}

/// PM 宣告「卡住、需要用户做什么」后的统一收尾：留时间线与聊天事件、计入动作、
/// 发一条手机通知。挂起期间框架不再催办（见 `TaskState::waiting_for_user`）。
fn announce_blocked(
    app: &Arc<AppState>,
    id: &str,
    ws: &TaskWorkspace,
    state: &TaskState,
    text: &str,
) {
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), id, app.bus.clone()) {
        reporter.info(text);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", text));
    app.bump_action(id);
    if let Err(err) = crate::notify::emit(
        &app.cfg().base_dir,
        id,
        &state.title,
        "takeover",
        text,
        &state.status.label().to_string(),
    ) {
        eprintln!("[通知] 写入失败：{err:#}");
    }
    app.publish_sync_event(id);
}

/// PM 真派活了：解除「卡住等用户」（真正开跑时 `begin_stage` 还会再清一次）。
fn clear_blocked_state(app: &Arc<AppState>, id: &str) {
    if let Ok(ws) = open_ws(app, id) {
        let _ = TaskState::patch_try(&ws.state_path(), |state| {
            state.clear_blocked();
            Ok(())
        });
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BlockedRequest {
    #[serde(default)]
    note: String,
}

/// `POST /control/blocked`：PM 宣告「卡住、需要用户做什么」，任务挂起等用户。
///
/// 与 `/control/steps/{n}` 标 `blocked` 同义，但不依赖执行清单：没有清单的任务
/// 也能用。挂起期间框架不催办、不判停摆、不结束目标；PM 下一次派活自动解除。
async fn control_blocked(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    body: Result<Json<BlockedRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let req = body
        .map_err(|_| {
            ApiError::bad_request("blocked 接口需要 JSON：{\"note\":\"卡在哪、需要用户做什么\"}")
        })?
        .0;
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let note = req.note.trim();
    if note.is_empty() {
        return Err(ApiError::bad_request(
            "note 不能为空：写清卡在哪、需要用户做什么",
        ));
    }
    if note.chars().count() > 2000 {
        return Err(ApiError::bad_request("note 太长（上限 2000 字）"));
    }
    let state = load_state(&ws)?;
    // 只挡「真有长任务在跑」（开发/测试/PM 长任务）；PM 自己正在聊天或回通知时允许标卡住，
    // 这正是它一边回复用户一边宣告卡住的场景。
    let job_running = app
        .jobs
        .lock()
        .map(|jobs| jobs.contains_key(&id))
        .unwrap_or(false);
    if state.status.is_busy() || job_running {
        return Err(ApiError::conflict(
            "有任务正在执行：等这一轮结束再标卡住，或先用 /control/stop 叫停",
        ));
    }
    let state = TaskState::patch_try(&ws.state_path(), |state| {
        // 有清单就同时把当前步标成卡住；没有清单（或已走完）只记任务级卡点。
        let current_step = state
            .plan
            .as_ref()
            .filter(|plan| plan.is_active())
            .and_then(|plan| plan.current())
            .map(|step| step.id);
        if let Some(step_id) = current_step {
            state.mark_step(step_id, StepStatus::Blocked, Vec::new(), note.to_string())?;
        }
        state.set_blocked(note);
        Ok(())
    })
    .map_err(|err| ApiError::conflict(format!("{err:#}")))?;
    let text = format!(
        "PM 标记卡住，等你处理：{}",
        crate::protocol::one_line(note, 60)
    );
    announce_blocked(&app, &id, &ws, &state, &text);
    Ok(Json(json!({
        "blocked": true,
        "blockedNote": state.blocked_note,
        "plan": state.plan,
    })))
}

/// `POST /control/steps/{step}`：标记当前步卡住。
///
/// 完成不再由 PM 手工标记：框架按检查结论自动写 `done`，这里只接受 `blocked`
/// （必须写清卡在哪）。这样「自己打勾」这条路彻底关掉，清单进度只认真实结论。
async fn control_step_update(
    State(app): State<Arc<AppState>>,
    Path((id, step)): Path<(String, u32)>,
    headers: axum::http::HeaderMap,
    Json(req): Json<StepUpdate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let status = match req.status.trim() {
        "blocked" => StepStatus::Blocked,
        "done" => {
            return Err(ApiError::bad_request(
                "完成由框架按检查结论自动标记，PM 不再手工打勾；这一步做不下去请标 blocked",
            ));
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "status 只能是 blocked（完成由框架标记），收到：{other}"
            )));
        }
    };
    let note = req.note.trim().to_string();
    let state = TaskState::patch_try(&ws.state_path(), |state| {
        state.mark_step(step, status, Vec::new(), note.clone())
    })
    .map_err(|err| ApiError::conflict(format!("{err:#}")))?;
    let (done, total) = state
        .plan
        .as_ref()
        .map(|plan| plan.progress())
        .unwrap_or((0, 0));
    let text = format!(
        "执行清单第 {step} 步卡住，等你处理：{}",
        crate::protocol::one_line(&req.note, 60)
    );
    announce_blocked(&app, &id, &ws, &state, &text);
    Ok(Json(
        json!({ "plan": state.plan, "done": done, "total": total, "waitingForUser": true }),
    ))
}

/// `GET /control/steps/current`：PM 查当前该做哪一步。
///
/// 用户停止后、换了 PM 会话或模型后，PM 用它重新接上清单上下文，
/// 不必依赖会话记忆。
async fn control_steps_current(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    let Some(plan) = state.plan.as_ref().filter(|plan| plan.is_active()) else {
        return Ok(Json(json!({
            "planActive": false,
            "message": "当前没有进行中的执行清单",
        })));
    };
    let (done, total) = plan.progress();
    let step = plan.current();
    let prev_evidence: Vec<String> = plan
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Done)
        .flat_map(|step| step.evidence.clone())
        .collect();
    Ok(Json(json!({
        "planActive": true,
        "done": done,
        "total": total,
        "step": step.map(|step| json!({
            "id": step.id,
            "title": step.title,
            "acceptance": step.acceptance,
        })),
        "prevEvidence": prev_evidence,
    })))
}

/// `POST /control/retest`：只重跑独立测试阶段（检查已 PASS 的任务）。
///
/// 场景：检查通过、测试却崩了或没写出报告。正常流程要整步重派（开发复验 +
/// 检查）才能再进测试，这里给 PM 一个只补测试的入口，配合「测试会话换新」
/// 一起用：旧会话的上下文不可信时，重跑会从新会话开始。
async fn control_retest(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("任务正在执行，等这一轮结束再重跑测试"));
    }
    let round = ws.next_review_round().saturating_sub(1);
    match crate::protocol::verdict_from_file(&ws.review_path(round)) {
        Some(crate::protocol::CheckVerdict::Pass) => {}
        Some(_) => {
            return Err(ApiError::bad_request(
                "最近一次检查没通过，不能只重跑测试：请先让 PM 规划下一轮",
            ));
        }
        None => {
            return Err(ApiError::bad_request(
                "最近一次检查没有 CHECK 结论，不能只重跑测试",
            ));
        }
    }
    if !ws.tests_path().is_file() {
        return Err(ApiError::bad_request(
            "会话里没有 docs/TESTS.md，重跑测试没有输入",
        ));
    }
    let tests = ws.validate_tests();
    if !tests.ok {
        return Err(ApiError::bad_request(format!(
            "测试用例不合格，不能派正式测试：{}",
            tests.describe()
        )));
    }
    // PM 在回复用户的那一轮里调用时不能立刻开跑（本轮还没结束），
    // 登记成意图由 send_chat 在 PM 说完后接管；202 只代表已受理。
    // PM 真派活了：解除「卡住等用户」。
    clear_blocked_state(&app, &id);
    if app.chat_running(&id) {
        ensure_intent_slot(&app, &id, IntentKind::Test)?;
        app.set_intent(&id, IntentKind::Test, "", false, "", "", false, None);
        app.bump_action(&id);
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": true, "queued": true, "intent": "test" })),
        ));
    }
    app.bump_action(&id);
    spawn_retest(&app, &id);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "started": true, "intent": "test" })),
    ))
}

/// `POST /control/test`：PM 直接把测试派给独立测试角色（不经过开发与检查）。
///
/// 场景：用户想「先让测试测一遍有什么问题，再分析方案、再派开发改」。
/// PM 先把「这次要怎么测」写进 `docs/TESTS.md`（沿用测试用例文件，内容可以是
/// 逐条用例，也可以是开放式的测试目标/关注点），再调这里；测试把报告写到
/// `report/TEST-<n>.md`，测完回到讨论态并把报告交回 PM 分析——不交付、不打回、
/// 不消耗打回次数。
async fn control_test(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("任务正在执行，等这一轮结束再派测试"));
    }
    let tests_path = ws.tests_path();
    if !tests_path.is_file() {
        return Err(ApiError::bad_request(format!(
            "会话里没有 {}：先把你打算怎么测写进这份文件，再调 /test",
            ws.tests_display()
        )));
    }
    let empty = std::fs::read_to_string(&tests_path)
        .map(|text| text.trim().is_empty())
        .unwrap_or(true);
    if empty {
        return Err(ApiError::bad_request(format!(
            "{} 是空的：先写清这次要怎么测再调 /test",
            ws.tests_display()
        )));
    }
    // PM 在回复用户的那一轮里调用时不能立刻开跑（本轮还没结束），
    // 登记成意图由 send_chat 在 PM 说完后接管；202 只代表已受理。
    // PM 真派活了：解除「卡住等用户」。
    clear_blocked_state(&app, &id);
    if app.chat_running(&id) {
        ensure_intent_slot(&app, &id, IntentKind::TestDirect)?;
        app.set_intent(&id, IntentKind::TestDirect, "", false, "", "", false, None);
        app.bump_action(&id);
        return Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": true, "queued": true, "intent": "direct-test" })),
        ));
    }
    app.bump_action(&id);
    spawn_direct_test(&app, &id);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "started": true, "intent": "direct-test" })),
    ))
}

/// PM 直接派发测试的后台任务：拿任务锁 + 注册可停止的 job，测完叫醒 PM 分析报告。
fn spawn_direct_test(app: &Arc<AppState>, id: &str) {
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..20 {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(guard) = guard else {
            append_system_event(&app_bg, &task_id, "直接测试没能开始：任务锁被占用");
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, "test");
        let mut normal = false;
        match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                match runner.direct_test().await {
                    Ok(needs) => normal = needs,
                    Err(err) => {
                        eprintln!("[调度] 直接测试失败：{err:#}");
                        append_system_event(&app_bg, &task_id, &format!("直接测试失败：{err:#}"));
                    }
                }
            }
            Err(err) => eprintln!("[调度] 直接测试打开任务失败：{err:#}"),
        }
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        role_turn_finished(&app_bg, &task_id, AgentKind::Test, normal);
        if !normal {
            maybe_advance(&app_bg, &task_id);
        }
    });
}

/// 直接测试完成后，框架主动叫醒 PM 分析报告的一轮。
///
/// 与清单/目标追问同一条路径：等聊天锁、不持任务锁（PM 在分析回合里派开发
/// 能立刻启动），通过 `chat_rx` 让停止按钮够得着这一轮。
fn spawn_test_result_review(app: &Arc<AppState>, id: &str) {
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..120 {
            if let Some(locked) = app_bg.chat_locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(_chat_guard) = guard else {
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let Ok(state) = load_state(&ws) else {
            return;
        };
        // 只分析刚刚结束的直接测试：用户已经派开发/又起了别的任务就别插话。
        if state.status != StageStatus::Chatting || app_bg.is_executing(&task_id) {
            return;
        }
        let Some(test_file) = state.artifacts.test_reports.last().cloned() else {
            return;
        };
        let test_path = std::path::PathBuf::from(&test_file);
        let Some(verdict) = crate::protocol::verdict_from_file(&test_path) else {
            return;
        };
        let verdict_text = format!(
            "{}（CHECK: {}）",
            verdict.label(),
            if verdict == crate::protocol::CheckVerdict::Pass {
                "PASS"
            } else {
                "FAIL"
            }
        );
        let rendered = crate::prompts::render_meta(
            "pm_test_result",
            crate::prompts::PM_TEST_RESULT,
            &[
                ("TASK_DIR", &ws.display_root()),
                ("WORK_DIR", &ws.code_display()),
                ("DOCS_DIR", &ws.docs_display()),
                ("TESTS_FILE", &ws.tests_display()),
                ("TEST_FILE", &test_file),
                ("VERDICT", &verdict_text),
            ],
        );
        let cfg = app_bg.cfg();
        let bus = app_bg.bus.clone();
        let control_url = app_bg.control_url.clone();
        let pm_gate = app_bg.pm_gate(&task_id);
        let chat_rx = app_bg.register_chat(&task_id);
        let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(chat_rx);
                runner.set_pm_gate(pm_gate);
                runner.set_chat_mode(true);
                runner.analyze_test_result(rendered).await
            }
            Err(err) => Err(err),
        };
        app_bg.clear_chat(&task_id);
        match result {
            Ok(()) => {
                app_bg.publish_chat_event(&task_id, "PM 回复完成".to_string());
                // PM 可能在这一轮结果分析里又登记了长任务意图（/plan、/prototype、/test）：
                // 这不是用户聊天，没有 send_chat 收尾来接管，这里补上。
                if let Some(intent) = app_bg.take_intent(&task_id) {
                    match intent.kind {
                        IntentKind::Test => spawn_retest(&app_bg, &task_id),
                        IntentKind::TestDirect => spawn_direct_test(&app_bg, &task_id),
                        IntentKind::Deliver => spawn_deliver(&app_bg, &task_id),
                        _ => spawn_pm_intent(&app_bg, &task_id, intent),
                    }
                }
            }
            Err(err) => {
                app_bg.publish_chat_event(&task_id, format!("PM 测试结果分析失败：{err:#}"));
                append_system_event(&app_bg, &task_id, &format!("PM 分析测试结果失败：{err:#}"));
            }
        }
    });
}

/// 只重跑测试的后台任务：拿任务锁 + 注册可停止的 job，跑完再收尾。
fn spawn_retest(app: &Arc<AppState>, id: &str) {
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let pm_gate = app.pm_gate(id);
    let app_bg = app.clone();
    let task_id = id.to_string();
    tokio::spawn(async move {
        let mut guard = None;
        for _ in 0..20 {
            if let Some(locked) = app_bg.locks.try_acquire(&task_id) {
                guard = Some(locked);
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let Some(guard) = guard else {
            append_system_event(&app_bg, &task_id, "重跑测试没能开始：任务锁被占用");
            return;
        };
        let Ok(ws) = open_ws(&app_bg, &task_id) else {
            return;
        };
        let (job_rx, job_seq) = app_bg.register_job(&task_id, "test");
        match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_cancel(job_rx);
                runner.set_pm_gate(pm_gate);
                if let Err(err) = runner.retest().await {
                    eprintln!("[调度] 重跑测试失败：{err:#}");
                    append_system_event(&app_bg, &task_id, &format!("重跑测试失败：{err:#}"));
                }
            }
            Err(err) => eprintln!("[调度] 重跑测试打开任务失败：{err:#}"),
        }
        drop(guard);
        app_bg.clear_job(&task_id, job_seq);
        let normal = open_ws(&app_bg, &task_id)
            .and_then(|ws| load_state(&ws))
            .map(|state| state.last_error.is_none())
            .unwrap_or(false);
        role_turn_finished(&app_bg, &task_id, AgentKind::Test, normal);
        if !normal {
            maybe_advance(&app_bg, &task_id);
        }
    });
}

/// `POST /tasks/{id}/plan/stop`：用户手动结束执行清单（用户按钮，不需要控制令牌）。
async fn stop_plan(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if !state.plan_active() {
        return Err(ApiError::conflict("当前没有进行中的执行清单"));
    }
    TaskState::patch(&ws.state_path(), |state| state.abandon_plan())
        .map_err(|err| ApiError::internal(format!("结束执行清单失败：{err:#}")))?;
    let text = "执行清单已结束（用户手动结束）";
    if let Ok(reporter) = crate::timeline::Reporter::with_bus(&ws.logs_dir(), &id, app.bus.clone())
    {
        reporter.info(text);
    }
    let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", text));
    app.publish_sync_event(&id);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /control/stop`：PM 请求停止开发（带归因：「PM 通过控制接口停止了开发」）。
///
/// 规则（写进了 CONTROL_RULE，这里做服务端兜底）：开发没在跑时返回 409，
/// PM 不能拿它当状态探针反复试探。
async fn control_stop(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    // PM 的控制接口只停开发：停自己的聊天没有意义（一轮回复结束了就是结束了）。
    if !app.signal_stop_targeted(&id, "pm", "dev", None) {
        return Err(ApiError::conflict("当前没有正在执行的开发，无需停止"));
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))))
}

/// 提交说明的长度上限：commit message 不是文档，一行说清就够。
const COMMIT_COMMENT_MAX: usize = 200;

#[derive(Debug, Deserialize)]
struct ControlCommit {
    /// 提交说明，由调用方（PM）写：一句话说清本次改了什么。
    #[serde(default)]
    comment: String,
}

/// `POST /control/commit`：受控 git 提交（PM 自己不许执行 git）。
///
/// `comment` 必填且原样作为 commit message。以前框架拿「时间戳 + 会话标题」拼，
/// 而会话标题是用户第一句话的截断，提交历史里全是流水账、看不出改了什么。
async fn control_commit(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    body: Result<Json<ControlCommit>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    // 自己接 JSON 解析失败：默认的 415 是英文，模型看不懂也不会自己纠正。
    let Json(req) = body.map_err(|err| {
        ApiError::bad_request(format!(
            "这个接口需要 JSON body，例如 {{\"comment\":\"feat(list): 试题列表增加筛选\"}}（{err}）"
        ))
    })?;
    let comment = req.comment.trim();
    if comment.is_empty() {
        return Err(ApiError::bad_request(
            "comment 不能为空：请写清本次改了什么，例如「feat(list): 试题列表增加按科目筛选」",
        ));
    }
    if comment.chars().count() > COMMIT_COMMENT_MAX {
        return Err(ApiError::bad_request(format!(
            "comment 太长（{} 个字，最多 {COMMIT_COMMENT_MAX}）：压成一句说清本次改了什么",
            comment.chars().count()
        )));
    }
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("正在运行中，请先停止开发"));
    }
    let mut runner = Runner::open(
        &app.cfg(),
        ws,
        Some(app.bus.clone()),
        app.control_url.clone(),
    )
    .map_err(ApiError::internal)?;
    runner.set_pm_gate(app.pm_gate(&id));
    match runner.commit(comment) {
        Ok(hash) => Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": true, "commit": hash, "comment": comment })),
        )),
        Err(err) => Err(ApiError::conflict(format!("{err:#}"))),
    }
}

#[derive(Debug, Deserialize)]
struct ControlExecStart {
    /// 完整命令行，由 agent 决定（例如 `npm run dev`）。
    cmd: String,
    /// 进程名：决定日志文件名，也用于后续查询/停止；为空时从命令行首词推导。
    #[serde(default)]
    name: String,
    /// 工作目录，缺省是项目代码目录；显式指定时必须落在项目目录内。
    #[serde(default)]
    cwd: String,
    /// 预期监听端口：**仅用于网页遥测面板展示与点击访问**，框架不会拿它启动进程，
    /// `cmd` 里该写端口照样要写。
    #[serde(default)]
    port: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct ControlExecStop {
    /// 为空表示停掉全部后台进程。
    #[serde(default)]
    name: String,
}

/// `POST /control/exec`：由框架托管启动一个长跑进程（不挂在 agent 的进程树里）。
async fn control_exec_start(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ControlExecStart>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_exec_token(&ws, &headers)?;
    let running = crate::procs::list(&ws).map_err(ApiError::internal)?;
    if let Some(existing) = running
        .iter()
        .find(|p| p.running && !req.name.trim().is_empty() && p.record.name == req.name.trim())
    {
        return Err(ApiError::conflict(format!(
            "同名进程「{}」已在运行（PID {}），要重启请先调 stop",
            existing.record.name, existing.record.pid
        )));
    }
    let record = crate::procs::start(&ws, &req.cmd, &req.name, &req.cwd, Some(&id), req.port)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let log = crate::procs::log_display(&ws, &record.name);
    let _ = chat::append(
        &ws.chat_path(),
        &ChatMessage::new(
            "event",
            &format!(
                "后台进程「{}」已由框架启动（PID {}），日志：{}",
                record.name, record.pid, log
            ),
        ),
    );
    app.publish_sync_event(&id);
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "accepted": true,
            "name": record.name,
            "pid": record.pid,
            "cwd": record.cwd,
            "port": record.port,
            "log": log,
            "hint": "进程由框架托管，agent 退出不影响它；用 GET 同一地址查状态，POST .../exec/stop 停止",
        })),
    ))
}

/// `GET /control/exec`：列出后台进程与存活状态（agent 用它确认「起没起来」）。
async fn control_exec_list(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    check_exec_token(&ws, &headers)?;
    let processes = crate::procs::list(&ws).map_err(ApiError::internal)?;
    Ok(Json(json!({ "processes": processes })))
}

/// `POST /control/exec/stop`：停止指定（或全部）后台进程。
async fn control_exec_stop(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ControlExecStop>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_exec_token(&ws, &headers)?;
    let stopped = crate::procs::stop(&ws, &req.name)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    if !stopped.is_empty() {
        let _ = chat::append(
            &ws.chat_path(),
            &ChatMessage::new("event", &format!("后台进程已停止：{}", stopped.join("、"))),
        );
        app.publish_sync_event(&id);
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "stopped": stopped })),
    ))
}

/// 停止按钮的请求体：`name` 必填。
#[derive(Debug, Deserialize)]
struct StopTaskProcess {
    name: String,
}

/// `GET /api/tasks/{id}/processes`：遥测面板用——本工作区里正在跑的长跑进程。
///
/// 进程属于工作区不属于会话：路径里的任务 ID 只是用来定位工作区（台账在
/// `<项目>/.ai-team/runtime/processes.json`），返回的是整个工作区运行中的那一份，
/// 所以在 A 会话起的服务，切到同工作区的 B 会话照样看得见。
/// 已退出的记录不返回；agent 侧的 `GET /control/exec` 仍能看到全量。
async fn list_task_processes(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let processes = crate::procs::list_running(&ws).map_err(ApiError::internal)?;
    Ok(Json(json!({ "processes": processes })))
}

/// `POST /api/tasks/{id}/processes/stop`：遥测面板上的停止键。
///
/// 进程本来就是这个工作区的，所以工作区里任何会话都能停，不校验是谁拉起的。
async fn stop_task_process(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<StopTaskProcess>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    let stopped = crate::procs::stop_from_panel(&ws, &req.name)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    if !stopped.is_empty() {
        let _ = chat::append(
            &ws.chat_path(),
            &ChatMessage::new("event", &format!("后台进程已停止：{}", stopped.join("、"))),
        );
        app.publish_sync_event(&id);
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "stopped": stopped })),
    ))
}

#[derive(Debug, Deserialize)]
struct OpenTaskPath {
    /// 要打开的目录绝对路径（进程工作目录）。
    path: String,
}

/// `POST /api/tasks/{id}/open-dir`：用资源管理器打开项目目录内的某个子目录。
///
/// 遥测面板里点进程的工作目录会走到这里。只认项目目录内的**已存在目录**：
/// canonicalize 之后再判 `starts_with(项目目录)`，越界与 `..` 一律 400。
async fn open_task_path(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<OpenTaskPath>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let project = std::fs::canonicalize(ws.code_dir())
        .map_err(|err| ApiError::bad_request(format!("项目目录不存在或无法访问：{err}")))?;
    let raw = req.path.trim();
    if raw.is_empty() {
        return Err(ApiError::bad_request("path 不能为空"));
    }
    let target = std::fs::canonicalize(raw)
        .map_err(|err| ApiError::bad_request(format!("目录不存在或无法访问：{err}")))?;
    if !target.starts_with(&project) {
        return Err(ApiError::bad_request("只能打开项目目录内的位置"));
    }
    if !target.is_dir() {
        return Err(ApiError::bad_request("只能打开目录"));
    }
    opener::open_path(&target, opener::OpenTarget::Explorer)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/tasks/{id}/context`：让 PM 通读项目目录，在项目根生成 `AGENTS.md`。
///
/// 与 `/control/*` 不同：这是用户点按钮发起的一次性动作，不经过 PM 聊天，
/// 也不改流程状态，写完自动回到进入前的阶段。
async fn generate_context(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() || app.is_executing(&id) {
        return Err(ApiError::conflict("正在运行中，请先停止再生成说明书"));
    }
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();
    let (job_rx, job_seq) = app.register_job(&id, "pm");
    let pm_gate = app.pm_gate(&id);
    let control_url = app.control_url.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    tokio::spawn(async move {
        // 锁句柄在这里移交：整个 PM 进程期间别的接口都不该并发进来。
        let _guard = guard;
        match Runner::open(&cfg, ws, Some(bus), control_url) {
            Ok(mut runner) => {
                runner.set_pm_gate(pm_gate);
                runner.set_cancel(job_rx);
                if let Err(err) = runner.run_context().await {
                    eprintln!("[说明书] 生成失败：{err:#}");
                }
            }
            Err(err) => eprintln!("[说明书] 打开会话失败：{err:#}"),
        }
        app_bg.clear_job(&task_id, job_seq);
    });
    Ok(StatusCode::ACCEPTED)
}

// ---------- 配置 API（设置面板） ----------

/// 单个角色的可编辑设置（设置面板提交的形状）。
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentSettingsDto {
    /// `pi` 或 `codebuddy`。
    cli: String,
    /// 空串/None 表示由 CLI 自行决定模型。
    #[serde(default)]
    model: Option<String>,
}

impl AgentSettingsDto {
    /// 校验并转成设置库里的形状；失败返回给前端看的错误信息。
    fn validate(&self, role: &str) -> std::result::Result<AgentSettings, String> {
        let cli = CliKind::parse(&self.cli).ok_or_else(|| {
            format!(
                "{role} 的 CLI 类型不合法：{}（只能是 pi 或 codebuddy）",
                self.cli
            )
        })?;
        Ok(AgentSettings {
            cli,
            model: self
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigDto {
    /// `config.json`（静态配置：工作区、命令、打回上限等）。
    path: String,
    /// 设置库（SQLite，CLI/模型的实际存储）。
    settings_db: String,
    pm: AgentSettingsDto,
    dev: AgentSettingsDto,
    /// 独立测试角色；没有单独配置时跟随开发。
    test: AgentSettingsDto,
}

#[derive(Debug, Deserialize)]
struct ConfigUpdate {
    pm: AgentSettingsDto,
    dev: AgentSettingsDto,
    /// 旧客户端没有这一项时保持测试角色原配置不变。
    #[serde(default)]
    test: Option<AgentSettingsDto>,
}

fn agent_settings_dto(cfg: &crate::config::AgentConfig, role: Role) -> AgentSettingsDto {
    AgentSettingsDto {
        cli: cfg.cli_kind(role.default_cli()).as_str().to_string(),
        model: cfg
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
    }
}

fn config_dto(loaded: &LoadedConfig) -> ConfigDto {
    ConfigDto {
        path: loaded.path.display().to_string(),
        settings_db: loaded.store.path().display().to_string(),
        pm: agent_settings_dto(&loaded.config.pm, Role::Pm),
        dev: agent_settings_dto(&loaded.config.dev, Role::Dev),
        test: agent_settings_dto(&loaded.config.test, Role::Test),
    }
}

/// 校验面板提交的设置并写进内存里的副本；校验失败返回错误信息，不改动原配置。
fn apply_agent_settings(
    agent: &mut crate::config::AgentConfig,
    role: Role,
    dto: &AgentSettingsDto,
) -> std::result::Result<AgentSettings, String> {
    let settings = dto.validate(role.label())?;
    agent.apply_settings(role, &settings);
    Ok(settings)
}

async fn get_config(State(app): State<Arc<AppState>>) -> Json<ConfigDto> {
    Json(config_dto(&app.cfg()))
}

// ---------- 模型列表 API（设置面板下拉） ----------

#[derive(Debug, Deserialize)]
struct ModelsQuery {
    cli: String,
    /// true = 跳过服务端缓存重新执行 CLI 命令（设置面板的「刷新」按钮）。
    #[serde(default)]
    refresh: bool,
}

/// 某个 CLI 当前生效的角色启动配置（保留自定义 command / extra_args）。
fn agent_for_cli(loaded: &LoadedConfig, cli: CliKind) -> crate::config::AgentConfig {
    let candidates = [
        (loaded.config.pm.cli_kind(CliKind::Pi), &loaded.config.pm),
        (
            loaded.config.dev.cli_kind(CliKind::Codebuddy),
            &loaded.config.dev,
        ),
        (
            loaded.config.test.cli_kind(CliKind::Codebuddy),
            &loaded.config.test,
        ),
    ];
    candidates
        .into_iter()
        .find(|(kind, _)| *kind == cli)
        .map(|(_, cfg)| cfg.clone())
        .unwrap_or_default()
}

/// 当前配置里用到的 CLI（去重，保持 PM → 开发 → 测试顺序）。
fn configured_clis(loaded: &LoadedConfig) -> Vec<CliKind> {
    let mut clis = Vec::new();
    for cli in [
        loaded.config.pm.cli_kind(CliKind::Pi),
        loaded.config.dev.cli_kind(CliKind::Codebuddy),
        loaded.config.test.cli_kind(CliKind::Codebuddy),
    ] {
        if !clis.contains(&cli) {
            clis.push(cli);
        }
    }
    clis
}

/// 后台刷新当前配置用到的全部 CLI（启动后、每天 07:00、切换设置后调用）。
fn spawn_configured_model_refresh(app: &AppState, force: bool) {
    let loaded = app.cfg();
    for cli in configured_clis(&loaded) {
        let agent = agent_for_cli(&loaded, cli);
        if force {
            crate::models::spawn_background_refresh(cli, agent);
        } else {
            crate::models::spawn_background_refresh_if_stale(cli, agent);
        }
    }
}

/// 模型列表的后台刷新调度：启动后立刻刷新一次当前配置用到的 CLI，
/// 之后每天本地 07:00 再刷新一次；前端关着也不影响。
fn spawn_model_catalog_scheduler(app: Arc<AppState>) {
    tokio::spawn(async move {
        spawn_configured_model_refresh(&app, true);
        loop {
            tokio::time::sleep(crate::models::wait_until_next_daily_refresh()).await;
            spawn_configured_model_refresh(&app, true);
        }
    });
}

/// `GET /api/models?cli=pi|codebuddy`：返回该 CLI 的模型列表。
/// 没有缓存或缓存过期时立即返回旧缓存并后台刷新；`refresh=true` 强制同步探测。
async fn list_models(
    State(app): State<Arc<AppState>>,
    Query(query): Query<ModelsQuery>,
) -> Result<Json<Vec<crate::models::ModelInfo>>, ApiError> {
    let cli = CliKind::parse(&query.cli)
        .ok_or_else(|| ApiError::bad_request(format!("不支持的 CLI 类型：{}", query.cli)))?;
    let loaded = app.cfg();
    let agent_cfg = agent_for_cli(&loaded, cli);
    let models = crate::models::list_models(cli, &agent_cfg, query.refresh)
        .await
        .map_err(|err| ApiError::internal(format!("获取模型列表失败：{err}")))?;
    Ok(Json(models))
}

/// `GET /api/models/events`：模型列表 SSE 流。
/// 连接建立时先回放当前缓存快照，之后每次后台/手动刷新成功都会推送该 CLI 的新列表。
async fn model_events() -> Sse<impl futures_core::Stream<Item = Result<Event, Infallible>>> {
    let mut rx = crate::models::subscribe_model_updates();
    let initial = crate::models::catalog_snapshot();
    // 心跳事件：代理（如 Vite dev proxy）在后端重启后可能不关闭旧连接，
    // 前端据 ping 是否按时到达判断连接失效并重连。
    let mut ticker = tokio::time::interval(Duration::from_secs(15));
    ticker.tick().await;
    let stream = async_stream::stream! {
        yield Ok::<Event, Infallible>(Event::default().comment("open"));
        for entry in initial {
            if let Ok(data) = Event::default().json_data(entry) {
                yield Ok::<Event, Infallible>(data);
            }
        }
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    yield Ok::<Event, Infallible>(Event::default().event("ping").data("1"));
                }
                message = rx.recv() => match message {
                    Ok(entry) => {
                        if let Ok(data) = Event::default().json_data(entry) {
                            yield Ok::<Event, Infallible>(data);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        for entry in crate::models::catalog_snapshot() {
                            if let Ok(data) = Event::default().json_data(entry) {
                                yield Ok::<Event, Infallible>(data);
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// 校验 + 写入设置库（SQLite，单事务），随后热加载进内存。
/// `config.json` 不参与写入：它只放静态配置，模型这类高频改动不应让文件变脏。
async fn put_config(
    State(app): State<Arc<AppState>>,
    Json(req): Json<ConfigUpdate>,
) -> Result<Json<ConfigDto>, ApiError> {
    let mut loaded = app.cfg();

    let mut pm = loaded.config.pm.clone();
    let mut dev = loaded.config.dev.clone();
    let mut test = loaded.config.test.clone();
    let pm_settings =
        apply_agent_settings(&mut pm, Role::Pm, &req.pm).map_err(ApiError::bad_request)?;
    let dev_settings =
        apply_agent_settings(&mut dev, Role::Dev, &req.dev).map_err(ApiError::bad_request)?;
    let test_settings = match &req.test {
        Some(dto) => {
            Some(apply_agent_settings(&mut test, Role::Test, dto).map_err(ApiError::bad_request)?)
        }
        None => None,
    };

    let mut items = vec![(Role::Pm, pm_settings), (Role::Dev, dev_settings)];
    if let Some(settings) = test_settings {
        items.push((Role::Test, settings));
    }
    loaded
        .save_settings(&items)
        .map_err(|err| ApiError::internal(format!("写入设置库失败：{err:#}")))?;
    loaded.config.pm = pm;
    loaded.config.dev = dev;
    loaded.config.test = test;

    app.store_cfg(loaded);
    spawn_configured_model_refresh(&app, false);
    Ok(Json(config_dto(&app.cfg())))
}

fn default_static_dir(cfg: &LoadedConfig) -> Option<PathBuf> {
    let candidate = normalize(cfg.base_dir.join("../web/dist"));
    candidate.is_dir().then_some(candidate)
}

/// 后端重启时，原来的后台 agent 已不存在；把仍标记为执行中的任务安全转回讨论态。
/// 新语义没有「暂停档」：中断即停止，任务回空闲，重新派单即可继续。
///
/// 目标模式在这里一并结束：重启后没有任何进程能接着触发追问，留着「进行中」
/// 只会让界面显示一个永远不动的东西，不如停下来说清原因。
fn stop_interrupted_tasks(cfg: &LoadedConfig, root: &std::path::Path) {
    let mut workspaces = Vec::new();
    for scope in workspace::workspace_scopes(&cfg.store, root) {
        workspaces.extend(TaskWorkspace::list(&scope.meta).unwrap_or_default());
    }
    for ws in workspaces {
        let Ok(state) = TaskState::load(&ws.state_path()) else {
            continue;
        };
        // 软删除的会话不再有人操作，也不需要恢复提示。
        if state.hidden {
            continue;
        }
        let busy = state.status.is_busy();
        if !busy && !state.goal_active() {
            continue;
        }
        // 原因只写「为什么停」，事件文案统一加「目标已结束：」前缀，别让它重复。
        let mut goal_reason = "调度器重启，未继续推进";
        if busy {
            match Runner::open(cfg, ws.clone(), None, "") {
                Ok(mut runner) => {
                    let stage = runner.state.status.label().to_string();
                    if let Err(err) =
                        runner.manual_stop("后台执行", "调度器重启，进程已随上次运行中断", None)
                    {
                        eprintln!(
                            "[启动恢复] 任务 {} 转回讨论态失败：{err:#}",
                            runner.state.task_id
                        );
                    } else {
                        println!(
                            "[启动恢复] 任务 {} 从「{stage}」转回讨论态（停止即空闲，可重新派单）",
                            runner.state.task_id
                        );
                        goal_reason = "调度器重启，执行被中断";
                    }
                }
                Err(err) => eprintln!("[启动恢复] 打开任务状态失败：{err:#}"),
            }
        }
        // 手动停止只把阶段转回讨论态，目标开关还开着：这里统一收口。
        let goal_active = TaskState::load(&ws.state_path())
            .map(|state| state.goal_active())
            .unwrap_or(false);
        if !goal_active {
            continue;
        }
        if let Err(err) = TaskState::patch(&ws.state_path(), |state| state.end_goal(goal_reason)) {
            eprintln!("[启动恢复] 结束目标失败：{err:#}");
            continue;
        }
        let event = format!("目标已结束：{goal_reason}");
        // 服务还没起来、没有总线，但时间线要留痕：界面「轨迹」读的就是这个文件。
        if let Ok(reporter) = Reporter::new(&ws.logs_dir()) {
            reporter.info(&event);
        }
        let _ = chat::append(&ws.chat_path(), &ChatMessage::new("event", &event));
    }
}

/// 重启后补跑没来得及执行的反思。
///
/// 打回到上限时框架先把任务停回讨论态、把「待反思」写进 `state.json`，压缩 PM
/// 与追问在后台跑；进程若在中途退出，标记会留着——这里按标记补跑一次。
fn resume_pending_reflections(app: &Arc<AppState>, root: &std::path::Path) {
    let cfg = app.cfg();
    let mut workspaces = Vec::new();
    for scope in workspace::workspace_scopes(&cfg.store, root) {
        workspaces.extend(TaskWorkspace::list(&scope.meta).unwrap_or_default());
    }
    for ws in workspaces {
        let Ok(state) = TaskState::load(&ws.state_path()) else {
            continue;
        };
        if state.hidden || !state.cap_reflection_pending {
            continue;
        }
        println!("[启动恢复] 任务 {} 有未执行的反思重试，继续", state.task_id);
        spawn_cap_reflection(app, &state.task_id);
    }
}

pub async fn serve(
    cfg: LoadedConfig,
    root: PathBuf,
    host: String,
    port: u16,
    static_dir: Option<PathBuf>,
) -> Result<()> {
    stop_interrupted_tasks(&cfg, &root);

    let app_state = Arc::new(AppState {
        cfg: std::sync::RwLock::new(cfg.clone()),
        root: root.clone(),
        store: cfg.store.clone(),
        bus: EventBus::new(),
        locks: Locks::default(),
        chat_locks: Locks::default(),
        compacting: Mutex::new(HashMap::new()),
        jobs: Mutex::new(HashMap::new()),
        chats: Mutex::new(HashMap::new()),
        job_seq: AtomicU64::new(0),
        intents: Mutex::new(HashMap::new()),
        replacing_dev: Mutex::new(HashMap::new()),
        advance_checks: Mutex::new(HashSet::new()),
        pm_gates: Mutex::new(HashMap::new()),
        control_url: format!("http://127.0.0.1:{port}"),
        create_gate: tokio::sync::Mutex::new(()),
        created: Mutex::new(HashMap::new()),
        skill_sync: Mutex::new(HashMap::new()),
        action_seqs: Mutex::new(HashMap::new()),
        instance: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    });

    // 模型列表缓存：先从设置库载入上次快照，再后台刷新当前配置用到的 CLI（每天 07:00 复刷）。
    crate::models::init(app_state.store.clone());
    spawn_model_catalog_scheduler(app_state.clone());
    // 启动时对已登记工作区各同步一次技能副本（后台，不阻塞启动）。
    app_state.spawn_skill_sync_all();
    // 上次进程可能在「已停待反思」和「反思追问」之间退出：标记还在就补跑。
    resume_pending_reflections(&app_state, &root);

    let api = Router::new()
        .route("/health", get(health))
        .route("/notifications", get(list_notifications))
        .route("/config", get(get_config).put(put_config))
        .route("/models", get(list_models))
        .route("/models/events", get(model_events))
        .route("/workspaces", get(list_workspaces).post(open_workspace))
        .route("/workspaces/{id}", delete(remove_workspace))
        .route("/workspaces/{id}/open", post(open_workspace_external))
        .route("/skills", get(list_skills))
        .route("/skills/import", post(import_global_skill))
        .route("/skills/{name}", delete(delete_global_skill))
        .route("/skills/{name}/assign", put(assign_global_skill))
        .route("/workspaces/{id}/skills", get(list_workspace_skills))
        .route(
            "/workspaces/{id}/skills/import",
            post(import_workspace_skill),
        )
        .route(
            "/workspaces/{id}/skills/{name}",
            delete(delete_workspace_skill),
        )
        .route(
            "/workspaces/{id}/skills/{name}/assign",
            put(assign_workspace_skill),
        )
        .route("/browse", get(browse_dir))
        .route("/tasks", get(list_tasks).post(create_task))
        .route(
            "/tasks/{id}",
            get(get_task).patch(rename_task).delete(delete_task),
        )
        .route("/tasks/{id}/agents", put(update_task_agents))
        .route("/tasks/{id}/chat", get(chat_history).post(send_chat))
        // 目标模式：开启后框架在每一步收尾时追问 PM「目标达成了吗」。
        .route("/tasks/{id}/goal", post(set_task_goal))
        .route(
            "/tasks/{id}/chat/image",
            // 图片是裸二进制；axum 默认 body 上限只有 2MB，截图很容易超。
            post(upload_chat_image)
                .layer(axum::extract::DefaultBodyLimit::max(MAX_PASTE_BYTES + 1024)),
        )
        .route("/tasks/{id}/chat/retry", post(retry_chat))
        .route("/tasks/{id}/draft", get(get_chat_draft).put(put_chat_draft))
        .route("/tasks/{id}/compact", post(compact_task))
        .route("/tasks/{id}/events", get(task_events))
        .route("/tasks/{id}/session-events", get(session_events))
        .route("/tasks/{id}/sessions/{role}", get(get_role_session))
        .route(
            "/tasks/{id}/sessions/{role}/transcript",
            get(get_role_session_transcript),
        )
        .route(
            "/tasks/{id}/sessions/{role}/meta",
            get(get_role_session_meta),
        )
        .route("/tasks/{id}/sessions/{role}/turns", get(get_role_turns))
        .route(
            "/tasks/{id}/sessions/{role}/steps",
            get(get_role_turn_steps),
        )
        .route(
            "/tasks/{id}/sessions/{role}/step",
            get(get_role_step_detail),
        )
        .route(
            "/tasks/{id}/sessions/{role}/prompt",
            post(role_session_prompt),
        )
        .route(
            "/tasks/{id}/sessions/{role}/cancel",
            post(role_session_cancel),
        )
        .route("/tasks/{id}/sessions/{role}/new", post(role_session_new))
        .route(
            "/tasks/{id}/sessions/{role}/config",
            post(role_session_config),
        )
        .route("/tasks/{id}/activity", get(activity_history))
        .route("/tasks/{id}/prompts", get(prompt_history))
        .route("/tasks/{id}/files", get(list_files))
        .route("/tasks/{id}/file", get(read_file))
        .route("/tasks/{id}/file/raw", get(read_task_asset))
        .route("/tasks/{id}/open", post(open_task_dir))
        // 遥测面板：本工作区的托管进程（查看 / 停止 / 打开工作目录）。
        .route("/tasks/{id}/processes", get(list_task_processes))
        .route("/tasks/{id}/processes/stop", post(stop_task_process))
        .route("/tasks/{id}/open-dir", post(open_task_path))
        .route("/tasks/{id}/git", get(git_changes))
        .route("/tasks/{id}/git/diff", get(git_file_diff))
        .route("/tasks/{id}/git/branches", get(git_branches))
        .route("/tasks/{id}/git/commits", get(git_branch_commits))
        .route("/tasks/{id}/git/push", post(git_push))
        .route("/tasks/{id}/code", get(list_code_files))
        .route("/tasks/{id}/code/file", get(read_code_file))
        .route("/tasks/{id}/code/raw", get(read_code_image))
        .route(
            "/tasks/{id}/prototype/{*path}",
            get(redirect_legacy_prototype),
        )
        .route("/file/{*path}", get(read_project_file))
        .route("/tasks/{id}/context", post(generate_context))
        .route("/tasks/{id}/control/status", get(control_status))
        .route("/tasks/{id}/control/dev", post(control_dev))
        .route("/tasks/{id}/control/plan", post(control_plan))
        .route("/tasks/{id}/control/prototype", post(control_prototype))
        .route("/tasks/{id}/control/steps", post(control_steps))
        .route("/tasks/{id}/control/blocked", post(control_blocked))
        .route(
            "/tasks/{id}/control/steps/current",
            get(control_steps_current),
        )
        .route(
            "/tasks/{id}/control/steps/{step}",
            post(control_step_update),
        )
        .route("/tasks/{id}/control/retest", post(control_retest))
        .route("/tasks/{id}/control/test", post(control_test))
        .route("/tasks/{id}/control/deliver", post(control_deliver))
        .route("/tasks/{id}/control/adjust", post(control_adjust))
        .route("/tasks/{id}/signal", post(role_signal))
        .route("/tasks/{id}/plan/stop", post(stop_plan))
        .route("/tasks/{id}/control/stop", post(control_stop))
        .route("/tasks/{id}/control/commit", post(control_commit))
        .route(
            "/tasks/{id}/control/exec",
            get(control_exec_list).post(control_exec_start),
        )
        .route("/tasks/{id}/control/exec/stop", post(control_exec_stop))
        .route("/tasks/{id}/stop", post(stop_task))
        .with_state(app_state);

    let mut app = Router::new().nest("/api", api);

    let dir = static_dir.or_else(|| default_static_dir(&cfg));
    match dir.filter(|path| path.is_dir()) {
        Some(dir) => {
            let index = dir.join("index.html");
            app =
                app.fallback_service(ServeDir::new(&dir).not_found_service(ServeFile::new(index)));
            println!("[服务] 前端目录：{}", dir.display());
        }
        None => {
            println!("[服务] 未找到前端构建产物（web/dist），当前只提供 API");
            app = app.fallback(|| async {
                (
                    StatusCode::OK,
                    "ai-team API 正在运行；前端未构建，请先在 web/ 执行 npm run build",
                )
                    .into_response()
            });
        }
    }

    // 只允许 Vite 开发服务器跨域访问；生产由本服务同源托管，不需要放开 *。
    let cors = CorsLayer::new()
        .allow_origin([
            "http://127.0.0.1:8788".parse().expect("合法 origin"),
            "http://localhost:8788".parse().expect("合法 origin"),
        ])
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PATCH,
            axum::http::Method::PUT,
        ])
        .allow_headers(Any);
    let app = app.layer(cors);
    // 默认监听所有网卡：手机端（同一局域网）必须能连上。只在本机用时可传 `--host 127.0.0.1`。
    let bind_host = host.trim();
    let listener = tokio::net::TcpListener::bind((bind_host, port))
        .await
        .with_context(|| format!("监听 {bind_host}:{port} 失败（端口被占用？）"))?;

    println!("[服务] 本机 http://127.0.0.1:{port}");
    // 绑定所有网卡时顺手把局域网地址打出来：手机端填这个地址即可。
    if bind_host == "0.0.0.0" || bind_host == "::" {
        if let Some(ip) = local_ipv4() {
            println!("[服务] 局域网 http://{ip}:{port}（手机端可连这个地址）");
        }
    }
    println!("[服务] 工作区：{}", root.display());
    axum::serve(listener, app)
        .await
        .context("HTTP 服务异常退出")?;
    Ok(())
}

/// 本机在默认路由上的局域网 IPv4：用一个不会真的发包的 UDP connect 取本地地址。
fn local_ipv4() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    let addr = socket.local_addr().ok()?;
    Some(addr.ip())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentConfig;

    /// 前端接口类型全是 camelCase：DTO 少写 rename_all 会让字段静默变 undefined，
    /// 表现为「目录缺失」「勾选取消不掉」这类假象。这里把技能 DTO 钉死。
    #[test]
    fn skill_dto_serializes_as_camel_case() {
        let dto = SkillDto {
            name: "debugging".into(),
            source: "global",
            workspace_id: Some("ws-1".into()),
            description: "先找根因".into(),
            files: 3,
            pm_enabled: true,
            dev_enabled: false,
            test_enabled: true,
            registered: true,
            on_disk: true,
            skill_md: "D:/p/.ai-team/skills/debugging/SKILL.md".into(),
        };
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["pmEnabled"], true);
        assert_eq!(json["devEnabled"], false);
        assert_eq!(json["testEnabled"], true);
        assert_eq!(json["onDisk"], true);
        assert_eq!(json["workspaceId"], "ws-1");
        assert_eq!(json["skillMd"], dto.skill_md);
        assert!(json.get("pm_enabled").is_none(), "不能残留 snake_case 字段");

        let status = crate::skills::SkillSyncStatus {
            at: "2026-11-25 10:00:00".into(),
            ok: true,
            message: String::new(),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["ok"], true);
        assert_eq!(json["message"], "");
    }

    /// 任务详情的轻量统计：usage 只取 used/size，提示词条数只数非空行。
    #[test]
    fn role_usage_and_prompt_count_read_lightweight_files() {
        let dir = std::env::temp_dir().join(format!("ai-team-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(
            dir.join("sessions/pm.usage.json"),
            r#"{"sessionUpdate":"usage_update","size":1000000,"used":125205}"#,
        )
        .unwrap();
        // 坏文件（非 JSON / 缺 used）按没跑过处理，不影响其它角色。
        std::fs::write(dir.join("sessions/dev.usage.json"), "not json").unwrap();
        std::fs::write(dir.join("sessions/test.usage.json"), r#"{"used":1}"#).unwrap();
        std::fs::write(
            dir.join("logs/prompts.jsonl"),
            "{\"seq\":1}\n\n   \n{\"seq\":2}\n",
        )
        .unwrap();

        let usage = usage_from_file(&dir.join("sessions/pm.usage.json")).unwrap();
        assert_eq!(usage.used, 125205);
        assert_eq!(usage.size, Some(1000000));
        assert!(usage_from_file(&dir.join("sessions/dev.usage.json")).is_none());
        assert_eq!(
            usage_from_file(&dir.join("sessions/test.usage.json"))
                .unwrap()
                .size,
            None
        );
        assert_eq!(
            count_prompt_lines(&dir.join("logs/prompts.jsonl")),
            2,
            "空行不计入"
        );
        assert_eq!(count_prompt_lines(&dir.join("logs/missing.jsonl")), 0);

        let json = serde_json::to_value(RoleUsageDto {
            pm: Some(UsageDto {
                used: 1,
                size: Some(2),
            }),
            dev: None,
            test: None,
        })
        .unwrap();
        assert_eq!(json["pm"]["used"], 1);
        assert_eq!(json["pm"]["size"], 2);
        assert!(json["dev"].is_null(), "没跑过的角色序列化为 null");
    }

    /// 没建立 ACP actor 的角色在任务详情里按 idle/0 下发，标签不显示转圈。
    #[test]
    fn role_status_defaults_to_idle_without_actor() {
        let status = role_status_dto("no-such-task-for-role-status");
        assert_eq!(status.pm.status, "idle");
        assert_eq!(status.dev.status, "idle");
        assert_eq!(status.test.status, "idle");
        assert_eq!(status.test.queued, 0);
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["pm"]["status"], "idle");
        assert_eq!(json["dev"]["queued"], 0);
        assert_eq!(json["test"]["status"], "idle");
    }

    /// 清单步骤提交：标题折叠空白、步数有上限、空清单拒绝。
    #[test]
    fn plan_step_submission_is_sanitized_and_bounded() {
        let steps = build_plan_steps(vec![StepSubmission {
            title: "  第一\n 步  ".to_string(),
            acceptance: Some(" AC-1\n".to_string()),
        }])
        .unwrap();
        assert_eq!(steps[0].title, "第一 步");
        assert_eq!(steps[0].acceptance.as_deref(), Some("AC-1"));
        assert_eq!(steps[0].status, StepStatus::Pending);

        assert!(build_plan_steps(Vec::new()).is_err());
        let too_many = (0..=MAX_PLAN_STEPS)
            .map(|index| StepSubmission {
                title: format!("第 {index} 步"),
                acceptance: None,
            })
            .collect();
        assert!(build_plan_steps(too_many).is_err());
    }

    /// 同一轮里 PM 先 /plan 再 /prototype 时，不能静默丢掉先受理的 /plan。
    #[test]
    fn conflicting_pm_long_intents_are_kept_instead_of_overwritten() {
        use IntentKind::*;
        assert_eq!(
            conflicting_pm_intent(Some(Plan), Prototype),
            Some(Plan),
            "文档已受理时再画原型应 409，保留文档"
        );
        assert_eq!(
            conflicting_pm_intent(Some(Prototype), Plan),
            Some(Prototype),
            "原型已受理时再整理文档应 409，保留原型"
        );
        assert_eq!(
            conflicting_pm_intent(Some(Test), Prototype),
            Some(Test),
            "重测已受理时不能再画原型"
        );
        assert_eq!(
            conflicting_pm_intent(Some(Plan), TestDirect),
            Some(Plan),
            "文档已受理时不能再直接派测试"
        );
        assert_eq!(
            conflicting_pm_intent(Some(TestDirect), Test),
            Some(TestDirect),
            "直接测试已受理时不能再重跑正式测试"
        );
        assert_eq!(
            conflicting_pm_intent(Some(TestDirect), TestDirect),
            None,
            "同一轮重复登记直接测试仍允许覆盖"
        );
        assert_eq!(
            conflicting_pm_intent(Some(Plan), Plan),
            None,
            "同一轮重复登记同类意图仍允许覆盖"
        );
        assert_eq!(conflicting_pm_intent(None, Prototype), None);
        assert_eq!(
            conflicting_pm_intent(Some(Dev), Plan),
            None,
            "/dev 受理即启动，不占挂起槽，不应挡住后续 PM 长任务"
        );
    }

    /// PM 压缩只看「PM 自己闲不闲」：开发长任务在跑时应该放行。
    #[test]
    fn pm_compact_allows_dev_running_but_blocks_pm_side() {
        let mut state = TaskState::new("task-cmp", "压缩判定", 5);

        // 空闲：可以压。
        assert_eq!(pm_compact_blocked(&state, false, false), None);

        // 开发正在实现：PM 空闲，压 PM 的上下文不影响开发。
        state.status = StageStatus::DevRunning;
        state.begin_job("dev", "dev");
        assert_eq!(pm_compact_blocked(&state, false, false), None);

        // 整链走到 PM 检查阶段：PM 在跑，不能压。
        state.begin_job("review", "pm");
        assert!(pm_compact_blocked(&state, false, false).is_some());

        // 处于 busy 但没有 job 信息：保守拦下。
        state.job = None;
        assert!(pm_compact_blocked(&state, false, false).is_some());

        // 回到空闲，但 PM 正在回复聊天 / 正在压缩：都要拦。
        state.status = StageStatus::Chatting;
        assert!(pm_compact_blocked(&state, true, false).is_some());
        assert!(pm_compact_blocked(&state, false, true).is_some());
    }

    /// 执行中走只读；其余状态（含停止后的讨论/交付态）都可写。
    ///
    /// 新语义没有 Paused 档：停止即回空闲，聊天永远可写，不再有
    /// 「暂停导致聊天被降级」的路径。
    #[test]
    fn chat_is_readonly_only_when_busy() {
        // 执行中：一律只读。
        for busy in [
            StageStatus::DocsGenerating,
            StageStatus::Prototyping,
            StageStatus::ContextGenerating,
            StageStatus::DevRunning,
            StageStatus::Reviewing,
            StageStatus::DevFixing,
        ] {
            assert!(chat_is_readonly(busy), "{} 应只读", busy.label());
        }

        // 空闲态（讨论/交付）不是只读；旧「暂停」档已不存在。
        assert!(!chat_is_readonly(StageStatus::Delivered,));
        assert!(!chat_is_readonly(StageStatus::Chatting));
    }

    /// 回归：PM 检查/交付汇报跑在登记名为 dev 的整链句柄里，PM 的停止键要够得着它。
    #[test]
    fn pm_stop_reaches_chain_job_while_stage_is_pm() {
        // PM 检查中：jobs 表里登记的是 dev，但台账写着 pm，PM 的停止键要能停下它。
        assert_eq!(stop_labels("pm", Some("pm")).to_vec(), vec!["pm", "dev"]);
        // 开发在跑：PM 的停止键不越权停开发。
        assert_eq!(stop_labels("pm", Some("dev")).to_vec(), vec!["pm"]);
        assert_eq!(stop_labels("pm", None).to_vec(), vec!["pm"]);
        // 开发的停止键永远只认 dev 这一个登记名。
        assert_eq!(stop_labels("dev", Some("dev")).to_vec(), vec!["dev"]);
        assert_eq!(stop_labels("dev", Some("pm")).to_vec(), vec!["dev"]);
    }

    /// 信号接口请求体是严格固定格式：多字段、非法 signal/kind 都拒绝。
    #[test]
    fn signal_request_rejects_extra_and_invalid_fields() {
        assert!(serde_json::from_str::<SignalRequest>(r#"{"signal":"done"}"#).is_ok());
        assert!(
            serde_json::from_str::<SignalRequest>(r#"{"signal":"blocked","kind":"环境问题"}"#)
                .is_ok()
        );
        assert!(
            serde_json::from_str::<SignalRequest>(r#"{"signal":"done","text":"自定义"}"#).is_err(),
            "不允许携带自由文字"
        );
    }

    /// 交付前置：最近检查 PASS、清单最后一步、正式测试 PASS 才放行。
    #[test]
    fn deliver_preconditions_cover_review_plan_and_formal_tests() {
        let dir = std::env::temp_dir().join(format!("ai-team-deliver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("交付")).unwrap();
        std::fs::create_dir_all(ws.report_dir()).unwrap();
        let mut state = TaskState::new(&ws.task_id, "交付", 3);
        // 还没有检查结论：拒绝。
        assert!(deliver_blocked_reason(&ws, &state, false).is_some());
        std::fs::write(
            ws.review_path(1),
            "检查通过
CHECK: PASS
",
        )
        .unwrap();
        // 无清单、无测试：允许。
        assert!(deliver_blocked_reason(&ws, &state, false).is_none());
        // 有合规测试用例但还没跑正式测试：拒绝。
        std::fs::create_dir_all(ws.docs_dir()).unwrap();
        let tests = "# 测试用例

- TC-1：首页可打开
  对应：AC-1
  前置：无
  步骤：打开首页
  预期：显示标题
  证据：截图
";
        std::fs::write(ws.tests_path(), tests).unwrap();
        assert!(deliver_blocked_reason(&ws, &state, false).is_some());
        std::fs::write(
            ws.test_path(1),
            "测试通过
CHECK: PASS
",
        )
        .unwrap();
        state.formal_test_rounds.push(1);
        assert!(deliver_blocked_reason(&ws, &state, false).is_none());
        std::fs::write(
            ws.test_path(1),
            "测试失败
CHECK: FAIL
",
        )
        .unwrap();
        assert!(deliver_blocked_reason(&ws, &state, false).is_some());
        // PM 显式接受风险后可以交付。
        assert!(deliver_blocked_reason(&ws, &state, true).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// done 校验必须认本轮预期报告，不能拿上一轮旧报告冒充。
    #[test]
    fn done_validation_uses_expected_report_not_old_one() {
        let dir = std::env::temp_dir().join(format!("ai-team-expected-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("预期报告")).unwrap();
        std::fs::create_dir_all(ws.report_dir()).unwrap();
        std::fs::write(
            ws.dev_report_path(1),
            "# 旧报告
"
            .repeat(20),
        )
        .unwrap();
        let mut state = TaskState::new(&ws.task_id, "预期报告", 3);
        state.dev_expected_report = Some(ws.dev_report_relative(2));
        let (ok, file) = role_report_valid(&ws, &state, AgentKind::Dev);
        assert!(!ok, "本轮 REPORT-2 没写时不能拿 REPORT-1 冒充");
        assert!(file.ends_with("REPORT-2.md"));
        state.dev_expected_report = Some(ws.dev_report_relative(1));
        assert!(role_report_valid(&ws, &state, AgentKind::Dev).0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 检查/正式测试 FAIL 只在首次计入打回次数，同一轮不重复计数。
    #[test]
    fn failed_rounds_are_counted_once() {
        let dir = std::env::temp_dir().join(format!("ai-team-reject-count-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("打回")).unwrap();
        std::fs::create_dir_all(ws.report_dir()).unwrap();
        std::fs::write(
            ws.review_path(1),
            "检查失败
CHECK: FAIL
",
        )
        .unwrap();
        let mut state = TaskState::new(&ws.task_id, "打回", 3);
        count_failed_rounds(&ws, &mut state);
        assert_eq!(state.reject_count, 1);
        count_failed_rounds(&ws, &mut state);
        assert_eq!(state.reject_count, 1, "同一轮不重复计数");
        std::fs::write(
            ws.test_path(1),
            "测试失败
CHECK: FAIL
",
        )
        .unwrap();
        state.formal_test_rounds.push(1);
        count_failed_rounds(&ws, &mut state);
        assert_eq!(state.reject_count, 2, "正式测试 FAIL 另计一次");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/control/exec*` 接受 PM 与角色令牌，其余控制接口仍只认 PM 令牌。
    #[test]
    fn exec_token_accepts_role_tokens_but_control_token_is_strict() {
        let dir = std::env::temp_dir().join(format!("ai-team-exec-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("令牌")).unwrap();
        let control = ws.ensure_control_token().unwrap();
        let dev = ws.ensure_dev_control_token().unwrap();
        let test = ws.ensure_test_control_token().unwrap();
        assert_ne!(dev, control);
        assert_ne!(test, control);
        assert_ne!(dev, test);
        for token in [&control, &dev, &test] {
            let mut headers = axum::http::HeaderMap::new();
            headers.insert(
                "x-aiteam-token",
                axum::http::HeaderValue::from_str(token).unwrap(),
            );
            assert!(check_exec_token(&ws, &headers).is_ok());
            assert_eq!(
                check_control_token(&ws, &headers).is_ok(),
                *token == control
            );
        }
        let headers = axum::http::HeaderMap::new();
        assert!(check_exec_token(&ws, &headers).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 回归：`X-AiTeam-Token` 规范化后是 `x-aiteam-token`，别写成 `x-ai-team-token`。
    #[test]
    fn reads_control_token_header_in_both_spellings() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-aiteam-token", "abc123".parse().unwrap());
        assert_eq!(header_token(&headers), "abc123");

        let mut hyphenated = axum::http::HeaderMap::new();
        hyphenated.insert("x-ai-team-token", "def456".parse().unwrap());
        assert_eq!(header_token(&hyphenated), "def456");

        assert_eq!(header_token(&axum::http::HeaderMap::new()), "");
    }

    /// 回归：锁定 agent 的依据是「CLI 侧可能已经建好会话」，不是「用户发过言」。
    #[test]
    fn agent_has_run_ignores_who_spoke() {
        let dir = std::env::temp_dir().join(format!("ai-team-start-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("判定")).unwrap();
        std::fs::create_dir_all(ws.logs_dir()).unwrap();

        // 刚建好的空会话：0 字节占位 + 没有阶段日志。
        std::fs::write(ws.chat_path(), "").unwrap();
        assert!(!agent_has_run(&ws));

        // 点了「生成文档」：只有 event，没有 user，但会话已经动过。
        std::fs::write(
            ws.chat_path(),
            serde_json::to_string(&ChatMessage::new("event", "已开始生成文档")).unwrap() + "\n",
        )
        .unwrap();
        assert!(agent_has_run(&ws));

        // 聊天记录还没落盘，但 ACP 会话已经起过：角色 transcript 就是证据。
        std::fs::write(ws.chat_path(), "").unwrap();
        assert!(!agent_has_run(&ws));
        std::fs::create_dir_all(ws.root.join("sessions")).unwrap();
        std::fs::write(ws.root.join("sessions").join("pm.jsonl"), "{}\n").unwrap();
        assert!(agent_has_run(&ws));
        std::fs::remove_file(ws.root.join("sessions").join("pm.jsonl")).unwrap();
        std::fs::write(ws.logs_dir().join("prompts.jsonl"), "{}\n").unwrap();
        assert!(agent_has_run(&ws));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_patch_validates_cli_and_model() {
        assert_eq!(normalize_model("  m1 ").ok().as_deref(), Some("m1"));
        assert!(normalize_model(&"x".repeat(201)).is_err());

        let patch = AgentPatch {
            cli: Some(" cbc ".to_string()),
            model: None,
        };
        assert_eq!(
            requested_cli(&patch).ok().flatten(),
            Some(CliKind::Codebuddy)
        );

        let patch = AgentPatch {
            cli: Some("gpt-cli".to_string()),
            model: None,
        };
        assert!(requested_cli(&patch).is_err());

        let patch = AgentPatch {
            cli: Some("  ".to_string()),
            model: Some("m".to_string()),
        };
        assert_eq!(
            requested_cli(&patch).ok().flatten(),
            None,
            "只改模型时不动 CLI"
        );
    }

    fn dto(cli: &str, model: Option<&str>) -> AgentSettingsDto {
        AgentSettingsDto {
            cli: cli.to_string(),
            model: model.map(str::to_string),
        }
    }

    /// 派给开发必须有任务书；只整理文档/画原型允许省略 goal。
    #[test]
    fn dev_intent_requires_a_written_brief() {
        let short = normalize_goal(IntentKind::Dev, "改个按钮");
        assert!(short.is_err(), "空/过短的派工单必须被拒");

        let brief = "目标：把首页提交按钮改成红色。\n范围：只改 index.html。\n不做：不动尺寸。\n验收：按钮是红色。";
        assert_eq!(normalize_goal(IntentKind::Dev, brief).unwrap(), brief);

        assert_eq!(
            normalize_goal(IntentKind::Plan, "  ").unwrap(),
            "按用户最新要求执行"
        );
    }

    #[test]
    fn settings_dto_rejects_bad_cli() {
        assert!(dto("claude", None).validate("PM").is_err());
        assert!(dto("pi", None).validate("PM").is_ok());
    }

    #[test]
    fn apply_settings_trims_model_and_updates_cli() {
        let mut agent = AgentConfig::default();
        apply_agent_settings(&mut agent, Role::Pm, &dto("pi", Some("  m1  "))).unwrap();
        assert_eq!(agent.cli, Some(CliKind::Pi));
        assert_eq!(agent.model.as_deref(), Some("m1"));

        // 空模型 = 交给 CLI 自选
        apply_agent_settings(&mut agent, Role::Pm, &dto("pi", Some("   "))).unwrap();
        assert_eq!(agent.model, None);
    }

    #[test]
    fn config_dto_reports_both_paths() {
        let dir = std::env::temp_dir().join(format!("ai-team-server-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let loaded =
            LoadedConfig::load(&dir.join("config.json")).expect("配置文件缺失时应使用内置默认值");
        let dto = config_dto(&loaded);
        assert!(
            dto.settings_db.ends_with("ai-team.db"),
            "设置库应落在配置文件旁：{}",
            dto.settings_db
        );
        assert!(dto.settings_db.starts_with(&dir.display().to_string()));
        assert_eq!(dto.pm.cli, "pi");
        assert_eq!(dto.dev.cli, "codebuddy");
    }

    /// 随消息发的图片路径要过白名单：必须在 `input/images/` 下、真实存在、文件头是图片。
    #[test]
    fn chat_images_are_validated_before_reaching_the_prompt() {
        let dir = std::env::temp_dir().join(format!("ai-team-chatimg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ws = TaskWorkspace::create_in(&dir, 1, None, Some("图片")).unwrap();

        let png = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
        let saved = ws.save_pasted_image(&png).unwrap();
        assert_eq!(
            normalize_chat_images(&ws, &[saved.clone()]).unwrap(),
            vec![saved.clone()]
        );

        // 反斜杠写法的同一路径也要认。
        let windows_style = saved.replace('/', "\\");
        assert!(normalize_chat_images(&ws, &[windows_style]).is_ok());

        // 越界路径、非图片目录、不存在的文件、伪装成图片的文本，一律拒绝。
        assert!(normalize_chat_images(&ws, &["../state.json".to_string()]).is_err());
        assert!(normalize_chat_images(&ws, &["docs/ACCEPTANCE.md".to_string()]).is_err());
        assert!(normalize_chat_images(&ws, &["input/images/missing.png".to_string()]).is_err());
        std::fs::write(ws.images_dir().join("fake.png"), "not an image").unwrap();
        assert!(normalize_chat_images(&ws, &["input/images/fake.png".to_string()]).is_err());

        // 一次性带太多也拒绝。
        let many: Vec<String> = (0..=MAX_CHAT_IMAGES).map(|_| saved.clone()).collect();
        assert!(normalize_chat_images(&ws, &many).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
