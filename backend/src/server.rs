//! Web 服务：REST API + SSE 实时事件 + 静态页面托管。

use crate::agent::{AgentKind, compact};
use crate::chat::{self, ChatMessage};
use crate::config::{AgentSettings, CliKind, LoadedConfig, Role, normalize};
use crate::opener;
use crate::orchestrator::{self, Runner};
use crate::state::{Artifacts, StageStatus, TaskState, Transition};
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
use std::sync::{Arc, Mutex};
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
    /// 后台长任务的取消通道：唯一允许被暂停的对象。
    jobs: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// 正在回复的聊天的取消通道；不能覆盖 jobs，否则会误杀开发。
    chats: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// PM 通过控制接口登记的意图，等聊天请求收尾后再执行。
    intents: Mutex<HashMap<String, Intent>>,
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
}

/// PM 通过控制接口登记的意图：直接开发，或先整理文档等用户审核。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntentKind {
    Dev,
    Plan,
    Prototype,
}

/// PM 通过 `/control/dev`、`/control/plan` 登记的意图。
#[derive(Debug, Clone)]
struct Intent {
    kind: IntentKind,
    fresh: bool,
    /// PM 的任务书正文，派发开发时落成 `assign/ASSIGN.md`。
    goal: String,
    /// PM 自述的派发理由，写进任务书末尾。
    reason: String,
    /// `/control/dev` 独有：PM 判断需要干净上下文（用户明说切新会话，或新需求与
    /// 已交付功能完全无关）时为 true，框架派发前让开发丢弃旧 CLI 会话。
    new_session: bool,
}

impl AppState {
    /// 取当前配置快照（克隆开销可忽略：仅路径与少量标量）。
    fn cfg(&self) -> LoadedConfig {
        self.cfg.read().expect("配置读取锁不应中毒").clone()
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

    /// 注册后台长任务的取消通道。这是唯一可被 `/pause` 停掉的对象。
    fn register_job(&self, id: &str) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        self.jobs
            .lock()
            .expect("任务信号锁不应中毒")
            .insert(id.to_string(), tx);
        rx
    }

    fn clear_job(&self, id: &str) {
        self.jobs.lock().expect("任务信号锁不应中毒").remove(id);
    }

    /// 注册聊天回复的取消通道；与 jobs 分开，互不覆盖。
    fn register_chat(&self, id: &str) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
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

    /// 聊天收尾事件：前端据此刷新对话并结束「PM 正在思考」。
    fn publish_chat_event(&self, id: &str, text: String) {
        self.bus.publish(TimelineEvent {
            task_id: id.to_string(),
            at: chrono::Local::now().format("%H:%M:%S").to_string(),
            kind: "chat".to_string(),
            agent: Some("pm".to_string()),
            text,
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
            at: chrono::Local::now().format("%H:%M:%S").to_string(),
            kind: "sync".to_string(),
            agent: None,
            text: "对话已更新".to_string(),
        });
    }

    /// 标记某个角色的压缩状态；两个角色都不在压时把整条记录删掉。
    fn set_compacting(&self, id: &str, dev: bool, on: bool) {
        let Ok(mut map) = self.compacting.lock() else {
            return;
        };
        let flags = map.entry(id.to_string()).or_default();
        if dev {
            flags.dev = on;
        } else {
            flags.pm = on;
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
            at: chrono::Local::now().format("%H:%M:%S").to_string(),
            kind: "info".to_string(),
            agent: None,
            text,
        });
    }

    /// 暂停：优先停后台长任务；没有长任务时才停正在回复的聊天。
    fn signal_pause(&self, id: &str) -> bool {
        if let Some(tx) = self.jobs.lock().expect("任务信号锁不应中毒").remove(id) {
            if tx.send(true).is_ok() {
                return true;
            }
        }
        if let Some(tx) = self.chats.lock().expect("聊天信号锁不应中毒").remove(id) {
            return tx.send(true).is_ok();
        }
        false
    }

    /// 是否有 agent 正在为这个会话执行。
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

    /// 登记 PM 的意图；重复登记以最新一次为准。
    fn set_intent(&self, id: &str, kind: IntentKind, fresh: bool, goal: &str, reason: &str, new_session: bool) {
        if let Ok(mut intents) = self.intents.lock() {
            intents.insert(
                id.to_string(),
                Intent {
                    kind,
                    fresh,
                    goal: goal.to_string(),
                    reason: reason.to_string(),
                    new_session,
                },
            );
        }
    }

    /// 取出意图（取出即清空，保证只执行一次）。
    fn take_intent(&self, id: &str) -> Option<Intent> {
        self.intents.lock().ok()?.remove(id)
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
}

impl CompactFlags {
    fn is_on(self) -> bool {
        self.pm || self.dev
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
    /// true = 会话已经有聊天记录/已进入执行阶段，agent 类型锁定，只能改模型。
    agents_locked: bool,
    /// 会话所属工作区；旧会话固定为 `legacy`。
    workspace_id: String,
    /// 代码所在的目标目录。
    work_dir: String,
    /// 软删除：文件仍在磁盘上，只是不再出现在会话列表。
    hidden: bool,
    /// 当前正在执行的长任务（一行状态文案由它和 status 派生）。
    job: Option<JobDto>,
    paused_from: Option<String>,
    created_at: String,
    updated_at: String,
    last_error: Option<String>,
    artifacts: Artifacts,
    history: Vec<Transition>,
    has_chat: bool,
    /// 是否正在后台回复聊天（刷新页面后前端据此恢复「PM 正在思考」）。
    chat_running: bool,
    /// 正在手动压缩哪个角色（刷新页面、切走再切回都据此恢复「压缩中」）。
    compacting_pm: bool,
    compacting_dev: bool,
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

/// 「能不能换 agent」的唯一依据：这个会话在 CLI 侧有没有已经建立会话。
///
/// 两条证据，任意一条成立就不能换：
/// 1. 聊天记录里已有任意一条记录（user / pm / event / report 都算）——
///    `/plan`、`/prototype` 这类动作只写 event，不会有 user 行；
/// 2. agent 真的起过：`agent::run` 一进来就写 `<stage>.prompt.md`，能覆盖
///    「进程刚起来、聊天记录还没落盘」的时序窗口。
///
/// 注意不要用「有没有用户发言」判断：没有用户发言不等于 CLI 侧没有会话。
fn agent_has_run(ws: &TaskWorkspace) -> bool {
    if crate::chat::has_any_record(&ws.chat_path()) {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(ws.logs_dir()) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .ends_with(".prompt.md")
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
    let started = agent_has_run(ws);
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
        // 已经有聊天记录，或者已经离开讨论阶段：CLI 会话语义已经绑定，不能再换 agent。
        agents_locked: started || state.status != StageStatus::Chatting,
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
        paused_from: state
            .paused_from()
            .map(|status| status_key(status))
            .filter(|_| state.status == StageStatus::Paused),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
        last_error: state.last_error.clone(),
        artifacts: state.artifacts.clone(),
        history: state.history.clone(),
        has_chat: ws.chat_path().is_file(),
        chat_running,
        compacting_pm: compacting.pm,
        compacting_dev: compacting.dev,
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

fn ensure_status(state: &TaskState, allowed: &[StageStatus]) -> Result<(), ApiError> {
    if allowed.contains(&state.status) {
        Ok(())
    } else {
        Err(ApiError::conflict(format!(
            "当前状态「{}」不支持该操作",
            state.status.label()
        )))
    }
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
            "会话正在执行，请先暂停并等它停下来再删除",
        ));
    }
    // 占锁做一次互斥检查，避免删到一半被别的操作拉起执行。
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("会话正在执行，请稍候"))?;

    state.set_hidden(true);
    state.save(&ws.state_path()).map_err(ApiError::internal)?;
    // 会话删掉后没人再管这些托管进程，顺手停掉，避免残留监听端口。
    let _ = crate::procs::stop(&ws, "");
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
/// CLI 只能在该会话还没开始聊天时切换：CLI 的会话记录存在各自程序里
/// （pi 的 ID 在 pi 中，codebuddy 的在 codebuddy 中），换 CLI 就续不上原对话。
async fn update_task_agents(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<AgentsUpdate>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let mut state = load_state(&ws)?;
    if state.status.is_busy() || app.is_executing(&id) || app.chat_running(&id) {
        return Err(ApiError::conflict(
            "会话正在执行，等这一轮结束再切换模型或 agent",
        ));
    }
    let cfg = app.cfg();
    let locked = state.status != StageStatus::Chatting || agent_has_run(&ws);

    if let Some(patch) = &req.pm {
        let current = state
            .pm_cli
            .unwrap_or_else(|| cfg.config.pm.cli_kind(CliKind::Pi));
        // 旧会话第一次动设置时把当前生效的 CLI 落盘：从那以后它就和默认设置解耦了。
        if state.pm_cli.is_none() {
            state.pm_cli = Some(current);
        }
        if let Some(cli) = requested_cli(patch)? {
            if cli != current {
                if locked {
                    return Err(ApiError::conflict(
                        "会话已开始（已有聊天记录），PM 的 agent 不能切换，只能改模型；换 agent 请新建会话",
                    ));
                }
                // 换 CLI 后原来的会话 ID / 模型标识都不再有效。
                state.reset_pm_session(cli);
            } else if state.pm_cli.is_none() {
                state.pm_cli = Some(cli);
            }
        }
        if let Some(model) = patch.model.as_deref() {
            state.pm_model = Some(normalize_model(model)?);
        }
    }

    if let Some(patch) = &req.dev {
        let current = state
            .dev_cli
            .unwrap_or_else(|| cfg.config.dev.cli_kind(CliKind::Codebuddy));
        if state.dev_cli.is_none() {
            state.dev_cli = Some(current);
        }
        if let Some(cli) = requested_cli(patch)? {
            if cli != current {
                if locked {
                    return Err(ApiError::conflict(
                        "会话已开始（已有聊天记录），开发的 agent 不能切换，只能改模型；换 agent 请新建会话",
                    ));
                }
                state.reset_dev_session(cli);
            } else if state.dev_cli.is_none() {
                state.dev_cli = Some(cli);
            }
        }
        if let Some(model) = patch.model.as_deref() {
            state.dev_model = Some(normalize_model(model)?);
        }
    }

    state.updated_at = crate::state::timestamp();
    state.save(&ws.state_path()).map_err(ApiError::internal)?;
    Ok(Json(task_dto(
        &state,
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
/// - 执行中（`is_busy`）一律只读，由 PM 串行锁排队；
/// - 暂停态看暂停前停在哪：讨论/交付阶段的暂停，用户再说一句本身就是「继续」，
///   交给 `chat_inner` 把状态拨回去（否则界面一直停在「已暂停」，而 PM 却在干活）；
/// - 被开发/检查/出文档打断的暂停是半截子活儿，只读回答，必须显式继续重跑。
fn chat_is_readonly(status: StageStatus, paused_from: Option<StageStatus>) -> bool {
    if status.is_busy() {
        return true;
    }
    status == StageStatus::Paused
        && !paused_from.is_some_and(|from| from.resume_by_chat())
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
    // 执行中只读排队；讨论/交付阶段的暂停，用户再说一句本身就是「继续」；
    // 被开发/检查/出文档打断的暂停是半截子活儿，只读回答，必须显式继续重跑。
    let paused_from = state
        .paused_from()
        .filter(|_| state.status == StageStatus::Paused);
    let readonly = chat_is_readonly(state.status, paused_from);
    let chat_guard = app
        .chat_locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复上一条消息，请稍候"))?;
    let task_guard = if readonly {
        None
    } else {
        Some(
            app.locks
                .try_acquire(&id)
                .ok_or_else(|| ApiError::conflict("当前任务正在执行，暂不能聊天"))?,
        )
    };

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
        let reply_result = if readonly {
            runner.chat_readonly(&message, &images).await
        } else {
            runner.chat(&message, &images).await
        };
        app_bg.clear_chat(&task_id);
        match &reply_result {
            Ok(_) => app_bg.publish_chat_event(&task_id, "PM 回复完成".to_string()),
            Err(err) => {
                app_bg.publish_chat_event(&task_id, format!("PM 回复失败：{err:#}"));
                eprintln!("[聊天] PM 回复失败：{err:#}");
            }
        }

        // PM 通过控制接口登记了派发意图：聊天收尾后，把锁交给后台任务。
        if !readonly && reply_result.is_ok() {
            if let Some(intent) = app_bg.take_intent(&task_id) {
                if let Some(guard) = task_guard {
                    if let Err(err) = runner.reload() {
                        eprintln!("[调度] 重新加载任务状态失败：{err:#}");
                    } else {
                        let pause_rx = app_bg.register_job(&task_id);
                        runner.set_cancel(pause_rx);
                        let app_job = app_bg.clone();
                        let job_task_id = task_id.clone();
                        tokio::spawn(async move {
                            let _guard = guard;
                            let result = match intent.kind {
                                IntentKind::Plan => {
                                    runner.run_plan(intent.fresh, &intent.goal).await
                                }
                                IntentKind::Prototype => runner.run_prototype(&intent.goal).await,
                                IntentKind::Dev => {
                                    runner
                                        .run_assigned(&intent.goal, &intent.reason, intent.new_session)
                                        .await
                                }
                            };
                            if let Err(err) = result {
                                eprintln!("[调度] 执行失败：{err:#}");
                            }
                            app_job.clear_job(&job_task_id);
                        });
                        return;
                    }
                }
            }
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "started": true }))))
}

async fn resume_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(&state, &[StageStatus::Paused])?;
    if state.paused_from().is_none() {
        return Err(ApiError::bad_request("没有可继续的阶段"));
    }
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();

    // 讨论/交付阶段的暂停继续同样放后台：刷新页面不再中断 PM 回复。
    // 判定和 `chat_inner` 的「一句话唤醒」用同一条规则，两处不能各写一套。
    if state.paused_from().is_some_and(|from| from.resume_by_chat()) {
        let chat_rx = app.register_chat(&id);
        let pm_gate = app.pm_gate(&id);
        let control_url = app.control_url.clone();
        let app_bg = app.clone();
        let task_id = id.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let result = match Runner::open(&cfg, ws, Some(bus), control_url) {
                Ok(mut runner) => {
                    runner.set_pm_gate(pm_gate);
                    runner.set_cancel(chat_rx);
                    runner.resume_paused().await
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
        return Ok(StatusCode::ACCEPTED);
    }

    let job_rx = app.register_job(&id);
    let pm_gate = app.pm_gate(&id);
    let control_url = app.control_url.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus), control_url) {
            runner.set_pm_gate(pm_gate);
            runner.set_cancel(job_rx);
            let _ = runner.resume_paused().await;
        }
        app_bg.clear_job(&task_id);
    });
    Ok(StatusCode::ACCEPTED)
}

#[derive(Debug, Deserialize)]
struct PauseRequest {
    #[serde(default)]
    reason: Option<String>,
}

async fn pause_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<PauseRequest>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let _state = load_state(&ws)?;

    // 优先暂停后台长任务；没有长任务时才停正在回复的聊天。
    if !app.signal_pause(&id) {
        return Err(ApiError::conflict("当前没有正在执行的任务"));
    }
    let _ = req.reason;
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
    /// `pm`（默认）| `dev`
    #[serde(default)]
    target: Option<String>,
    /// 可选：告诉摘要重点保留什么（`/compact <指令>` / `customInstructions`）。
    #[serde(default)]
    instructions: Option<String>,
}

/// 手动压缩会话上下文：202 立即返回，结果经 SSE 的 `info` 事件回到界面。
///
/// 两条 CLI 路径在 `agent::compact` 里分派；这里只负责校验、加锁、给对 cwd。
async fn compact_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<CompactRequest>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("任务正在执行，请等这一轮结束再压缩"));
    }

    let dev = req.target.as_deref() == Some("dev");
    let role = if dev { Role::Dev } else { Role::Pm };
    let cfg = app.cfg();
    let bound_cli = if dev { state.dev_cli } else { state.pm_cli };
    let agent_cfg = orchestrator::session_agent_cfg(
        &cfg,
        bound_cli,
        if dev {
            state.dev_model.as_ref()
        } else {
            state.pm_model.as_ref()
        },
        role,
    );
    let cli = agent_cfg.cli_kind(role.default_cli());

    // 会话必须真的存在。pi 的 `--session-id` 是「有则开、无则建」，对空会话压缩
    // 会留下一个空会话文件；codebuddy 的占位 PM ID 拿去 `--resume` 只会报错。
    let session_id = if dev {
        state
            .dev_session_id
            .clone()
            .filter(|session| !session.trim().is_empty())
    } else if !pm_has_conversation(&ws) {
        None
    } else if cli == CliKind::Codebuddy && !state.pm_session_established() {
        None
    } else {
        Some(state.pm_session_id.clone())
    };
    let Some(session_id) = session_id else {
        return Err(ApiError::bad_request(if dev {
            "开发会话还没建立，暂不能压缩"
        } else {
            "PM 会话还没开始，暂不能压缩"
        }));
    };

    // 双锁：压缩会先 abort 正在跑的 run，两个进程同时写同一个会话文件还会损坏数据。
    //
    // 复审/开发刚结束时，状态先落盘、锁要等后台任务收尾才释放，用户这时点压缩会
    // 撞上一个「界面已显示空闲、却回 409」的窗口。这里等 3 秒，别让人以为点坏了。
    let mut locked: Option<(LockGuard, LockGuard)> = None;
    for attempt in 0..3u32 {
        if let Some(task_guard) = app.locks.try_acquire(&id) {
            if let Some(chat_guard) = app.chat_locks.try_acquire(&id) {
                locked = Some((task_guard, chat_guard));
                break;
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    let Some((task_guard, chat_guard)) = locked else {
        return Err(ApiError::conflict("任务正在执行，请稍候"));
    };

    // cwd 必须与角色一致：两家的会话都按工作目录分组存放，错了就会压缩到另一个会话。
    let cwd = if dev { ws.code_dir() } else { ws.root.clone() };
    let logs_dir = ws.logs_dir();
    let bus = app.bus.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    let kind = if dev { AgentKind::Dev } else { AgentKind::Pm };
    let stage = if dev { "compact-dev" } else { "compact-pm" };
    let who = if dev { "开发上下文" } else { "PM 上下文" };
    let instructions = req.instructions.clone();
    let timeout = Duration::from_secs(
        agent_cfg.timeout_minutes(role.default_timeout_minutes()) * 60,
    );

    // 先登记「压缩中」再返回 202：前端什么时候来取快照都能看到真实状态。
    app.set_compacting(&id, dev, true);

    tokio::spawn(async move {
        let _task_guard = task_guard;
        let _chat_guard = chat_guard;
        let reporter = Reporter::with_bus(&logs_dir, &task_id, bus);
        let result = match &reporter {
            Ok(reporter) => {
                compact::run(
                    cli,
                    kind,
                    &agent_cfg,
                    &cwd,
                    &session_id,
                    instructions.as_deref(),
                    timeout,
                    &logs_dir,
                    reporter,
                    stage,
                )
                .await
            }
            Err(err) => Err(anyhow::anyhow!("{err:#}")),
        };

        app_bg.set_compacting(&task_id, dev, false);
        let text = match &result {
            Ok(report) => format!("{who}已压缩：{}", report.detail),
            Err(err) => format!("{who}压缩失败：{err:#}"),
        };
        // 对话流里也要留一条事件行：toast 只有 4 秒，用户回看时得有个落点。
        if let Ok(ws) = open_ws(&app_bg, &task_id) {
            if let Err(err) = chat::append(&ws.chat_path(), &ChatMessage::new("event", &text)) {
                eprintln!("[压缩] 写入对话事件失败：{err:#}");
            } else {
                // 压缩期间状态不变（一直是 chatting / delivered），不推这条前端读不到那行。
                app_bg.publish_sync_event(&task_id);
            }
        }
        // 结果写进时间线：压缩期间切走或刷新页面，回来还能在轨迹里看到结论。
        match &reporter {
            Ok(reporter) => reporter.info(&text),
            Err(_) => app_bg.publish_notice(&task_id, text),
        }
    });

    Ok(StatusCode::ACCEPTED)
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
    #[serde(default = "default_activity_limit")]
    limit: usize,
}

fn default_activity_limit() -> usize {
    300
}

/// 从 logs/timeline.md 回放历史动作（页面刷新后仍能看 AI 做了什么）。
async fn activity_history(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ActivityQuery>,
) -> Result<Json<Vec<crate::timeline::TimelineEvent>>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let raw = std::fs::read_to_string(ws.timeline_path()).unwrap_or_default();
    let limit = query.limit.clamp(1, 1000);
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(limit);
    let mut events = Vec::new();
    for line in &lines[start..] {
        if let Some(event) = parse_timeline_line(line, &id) {
            events.push(event);
        }
    }
    Ok(Json(events))
}

/// 会话是不是在 `minutes` 分钟内创建的（用于复用空会话的判断）。
fn created_within_minutes(created_at: &str, minutes: i64) -> bool {
    chrono::NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S")
        .map(|created| (chrono::Local::now().naive_local() - created).num_minutes() <= minutes)
        .unwrap_or(false)
}

fn parse_timeline_line(line: &str, task_id: &str) -> Option<crate::timeline::TimelineEvent> {
    let line = line.trim_end();
    if let Some(title) = line.strip_prefix("## ") {
        return Some(crate::timeline::TimelineEvent {
            task_id: task_id.to_string(),
            at: "—".to_string(),
            kind: "stage".to_string(),
            agent: None,
            text: title.to_string(),
        });
    }
    let rest = line.strip_prefix("- ")?;
    if rest.len() < 20 {
        return None;
    }
    let at = rest[11..19].to_string();
    let body = &rest[20..];
    let (tag, text) = match body.strip_prefix('[').and_then(|s| s.split_once("] ")) {
        Some((tag, text)) => (tag, text),
        None => ("调度器", body),
    };
    let (kind, agent) = match tag {
        "调度器" => ("info", None),
        "警告" => ("warn", None),
        "错误" => ("error", None),
        other => ("action", Some(other.to_string())),
    };
    Some(crate::timeline::TimelineEvent {
        task_id: task_id.to_string(),
        at,
        kind: kind.to_string(),
        agent,
        text: text.to_string(),
    })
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
    /// true = 让开发丢弃旧 CLI 会话，从全新会话执行本次任务书。
    /// PM 在用户明确要求切新会话、或判断新需求与已交付功能完全无关时传。
    #[serde(default)]
    new_session: bool,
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
    let state_text = if state.status == StageStatus::Paused {
        "paused"
    } else if state.status == StageStatus::Delivered && !queued && !state.status.is_busy() {
        "delivered"
    } else if state.status.is_busy() {
        "running"
    } else if queued {
        "queued"
    } else {
        "idle"
    };
    // 聊天回复不登记 job、也不改 status：只看状态会得出「没人在跑」，
    // PM 据此判断就会误报进度（曾因此去猜 /pause 是开关）。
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

/// 校验状态并登记意图；执行留给聊天请求收尾后的后台任务。
fn register_intent(
    app: &Arc<AppState>,
    id: &str,
    headers: &axum::http::HeaderMap,
    kind: IntentKind,
    fresh: bool,
    goal: &str,
    reason: &str,
    new_session: bool,
) -> Result<(), ApiError> {
    let ws = open_ws(app, id)?;
    check_control_token(&ws, headers)?;
    let state = load_state(&ws)?;
    let job_running = app
        .jobs
        .lock()
        .map(|jobs| jobs.contains_key(id))
        .unwrap_or(false);
    if job_running || state.status.is_busy() {
        return Err(ApiError::conflict("正在运行中，请先停止开发"));
    }
    if state.status == StageStatus::Paused {
        // 文案要给可执行动作：控制接口里真有 `/resume`，别让 PM 自己去猜
        //（历史事故：它以为 `/pause` 是开关，一调就把自己的进程树杀了）。
        return Err(ApiError::conflict(
            "当前任务已暂停：先调 POST /control/resume 恢复，再派发",
        ));
    }
    if !matches!(state.status, StageStatus::Chatting | StageStatus::Delivered) {
        return Err(ApiError::conflict(format!(
            "当前状态「{}」不能派发",
            state.status.label()
        )));
    }
    let goal = normalize_goal(kind, goal).map_err(ApiError::bad_request)?;
    app.set_intent(id, kind, fresh, goal, reason, new_session);
    Ok(())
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
        req.fresh,
        &req.goal,
        &req.reason,
        req.new_session,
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
        req.fresh,
        &req.goal,
        &req.reason,
        false,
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
        false,
        &req.goal,
        &req.reason,
        false,
    )?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "accepted": true, "intent": "prototype" })),
    ))
}

/// `POST /control/pause`：立即停掉正在跑的后台任务或聊天回复。
///
/// 已经是暂停状态时直接拒绝：`signal_pause` 只看「有没有人在跑」，不看状态，
/// 所以暂停态下再调一次会照样返回 202 并杀掉正在回复的聊天——PM 曾经把
/// `/pause` 当开关来试探，结果把自己那一轮掐死在半路上。用户侧的暂停按钮走
/// `pause_task`，不受这里限制。
async fn control_pause(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    if state.status == StageStatus::Paused {
        return Err(ApiError::conflict("任务已经处于暂停状态，无需再次暂停"));
    }
    if !app.signal_pause(&id) {
        return Err(ApiError::conflict("当前没有正在执行的任务"));
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))))
}

/// `POST /control/resume`：从暂停处继续。
async fn control_resume(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ws = open_ws(&app, &id)?;
    check_control_token(&ws, &headers)?;
    let state = load_state(&ws)?;
    if state.status != StageStatus::Paused {
        return Err(ApiError::conflict(format!(
            "当前不是暂停状态：{}",
            state.status.label()
        )));
    }
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let control_url = app.control_url.clone();
    let job_rx = app.register_job(&id);
    let pm_gate = app.pm_gate(&id);
    let app_bg = app.clone();
    let task_id = id.clone();
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus), control_url) {
            runner.set_pm_gate(pm_gate);
            runner.set_cancel(job_rx);
            let _ = runner.resume_paused().await;
        }
        app_bg.clear_job(&task_id);
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "accepted": true }))))
}

/// `POST /control/commit`：受控 git 提交（PM 自己不许执行 git）。
async fn control_commit(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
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
    match runner.commit() {
        Ok(hash) => Ok((
            StatusCode::ACCEPTED,
            Json(json!({ "accepted": true, "commit": hash })),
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
    check_control_token(&ws, &headers)?;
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
    let record = crate::procs::start(&ws, &req.cmd, &req.name, &req.cwd)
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
    check_control_token(&ws, &headers)?;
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
    check_control_token(&ws, &headers)?;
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
    if state.status == StageStatus::Paused {
        return Err(ApiError::conflict("当前任务已暂停，请先继续或结束本轮"));
    }
    if state.status.is_busy() || app.is_executing(&id) {
        return Err(ApiError::conflict("正在运行中，请先暂停再生成说明书"));
    }
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();
    let job_rx = app.register_job(&id);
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
        app_bg.clear_job(&task_id);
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
    #[serde(default)]
    timeout_minutes: Option<u64>,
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
        if let Some(timeout) = self.timeout_minutes {
            if timeout < 1 {
                return Err(format!("{role} 的单次超时至少为 1 分钟"));
            }
            if timeout > 24 * 60 {
                return Err(format!("{role} 的单次超时不能超过 1440 分钟"));
            }
        }
        Ok(AgentSettings {
            cli,
            model: self
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string),
            timeout_minutes: self.timeout_minutes,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigDto {
    /// `config.json`（静态配置：工作区、命令、打回上限等）。
    path: String,
    /// 设置库（SQLite，CLI/模型/超时的实际存储）。
    settings_db: String,
    pm: AgentSettingsDto,
    dev: AgentSettingsDto,
}

#[derive(Debug, Deserialize)]
struct ConfigUpdate {
    pm: AgentSettingsDto,
    dev: AgentSettingsDto,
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
        timeout_minutes: Some(cfg.timeout_minutes(role.default_timeout_minutes())),
    }
}

fn config_dto(loaded: &LoadedConfig) -> ConfigDto {
    ConfigDto {
        path: loaded.path.display().to_string(),
        settings_db: loaded.store.path().display().to_string(),
        pm: agent_settings_dto(&loaded.config.pm, Role::Pm),
        dev: agent_settings_dto(&loaded.config.dev, Role::Dev),
    }
}

/// 校验面板提交的设置并写进内存里的副本；校验失败返回错误信息，不改动原配置。
fn apply_agent_settings(
    agent: &mut crate::config::AgentConfig,
    role: Role,
    dto: &AgentSettingsDto,
) -> std::result::Result<AgentSettings, String> {
    let settings = dto.validate(role.label())?;
    agent.apply_settings(&settings);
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

/// `GET /api/models?cli=pi|codebuddy`：执行对应 CLI 的列表命令并解析，
/// 优先复用当前真正使用该 CLI 的角色配置（保留自定义 command），否则用默认配置探测。
async fn list_models(
    State(app): State<Arc<AppState>>,
    Query(query): Query<ModelsQuery>,
) -> Result<Json<Vec<crate::models::ModelInfo>>, ApiError> {
    let cli = CliKind::parse(&query.cli)
        .ok_or_else(|| ApiError::bad_request(format!("不支持的 CLI 类型：{}", query.cli)))?;
    let loaded = app.cfg();
    let agent_cfg = if loaded.config.pm.cli_kind(CliKind::Pi) == cli {
        loaded.config.pm.clone()
    } else if loaded.config.dev.cli_kind(CliKind::Codebuddy) == cli {
        loaded.config.dev.clone()
    } else {
        crate::config::AgentConfig::default()
    };
    let models = crate::models::list_models(cli, &agent_cfg, query.refresh)
        .await
        .map_err(|err| ApiError::internal(format!("获取模型列表失败：{err}")))?;
    Ok(Json(models))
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
    let pm_settings =
        apply_agent_settings(&mut pm, Role::Pm, &req.pm).map_err(ApiError::bad_request)?;
    let dev_settings =
        apply_agent_settings(&mut dev, Role::Dev, &req.dev).map_err(ApiError::bad_request)?;

    loaded
        .save_settings(&[(Role::Pm, pm_settings), (Role::Dev, dev_settings)])
        .map_err(|err| ApiError::internal(format!("写入设置库失败：{err:#}")))?;
    loaded.config.pm = pm;
    loaded.config.dev = dev;

    app.store_cfg(loaded);
    Ok(Json(config_dto(&app.cfg())))
}

fn default_static_dir(cfg: &LoadedConfig) -> Option<PathBuf> {
    let candidate = normalize(cfg.base_dir.join("../web/dist"));
    candidate.is_dir().then_some(candidate)
}

/// 后端重启时，原来的后台 agent 已不存在；把仍标记为执行中的任务安全转为暂停。
fn pause_interrupted_tasks(cfg: &LoadedConfig, root: &std::path::Path) {
    let mut workspaces = Vec::new();
    for scope in workspace::workspace_scopes(&cfg.store, root) {
        workspaces.extend(TaskWorkspace::list(&scope.meta).unwrap_or_default());
    }
    for ws in workspaces {
        let Ok(state) = TaskState::load(&ws.state_path()) else {
            continue;
        };
        // 软删除的会话不再有人操作，也不需要恢复提示。
        if !state.status.is_busy() || state.hidden {
            continue;
        }
        match Runner::open(cfg, ws, None, "") {
            Ok(mut runner) => {
                if let Err(err) = runner.manual_pause("调度器重启，后台执行已中断") {
                    eprintln!(
                        "[启动恢复] 任务 {} 转为暂停失败：{err:#}",
                        runner.state.task_id
                    );
                } else {
                    println!(
                        "[启动恢复] 任务 {} 从「{}」转为暂停",
                        runner.state.task_id,
                        runner
                            .state
                            .paused_from()
                            .map(|s| s.label())
                            .unwrap_or("未知阶段")
                    );
                }
            }
            Err(err) => eprintln!("[启动恢复] 打开任务状态失败：{err:#}"),
        }
    }
}

pub async fn serve(
    cfg: LoadedConfig,
    root: PathBuf,
    port: u16,
    static_dir: Option<PathBuf>,
) -> Result<()> {
    pause_interrupted_tasks(&cfg, &root);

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
        intents: Mutex::new(HashMap::new()),
        pm_gates: Mutex::new(HashMap::new()),
        control_url: format!("http://127.0.0.1:{port}"),
        create_gate: tokio::sync::Mutex::new(()),
        created: Mutex::new(HashMap::new()),
        instance: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    });

    let api = Router::new()
        .route("/health", get(health))
        .route("/config", get(get_config).put(put_config))
        .route("/models", get(list_models))
        .route("/workspaces", get(list_workspaces).post(open_workspace))
        .route("/workspaces/{id}", delete(remove_workspace))
        .route("/workspaces/{id}/open", post(open_workspace_external))
        .route("/browse", get(browse_dir))
        .route("/tasks", get(list_tasks).post(create_task))
        .route(
            "/tasks/{id}",
            get(get_task).patch(rename_task).delete(delete_task),
        )
        .route("/tasks/{id}/agents", put(update_task_agents))
        .route("/tasks/{id}/chat", get(chat_history).post(send_chat))
        .route(
            "/tasks/{id}/chat/image",
            // 图片是裸二进制；axum 默认 body 上限只有 2MB，截图很容易超。
            post(upload_chat_image)
                .layer(axum::extract::DefaultBodyLimit::max(MAX_PASTE_BYTES + 1024)),
        )
        .route("/tasks/{id}/chat/retry", post(retry_chat))
        .route("/tasks/{id}/compact", post(compact_task))
        .route("/tasks/{id}/events", get(task_events))
        .route("/tasks/{id}/activity", get(activity_history))
        .route("/tasks/{id}/files", get(list_files))
        .route("/tasks/{id}/file", get(read_file))
        .route("/tasks/{id}/file/raw", get(read_task_asset))
        .route("/tasks/{id}/open", post(open_task_dir))
        .route("/tasks/{id}/git", get(git_changes))
        .route("/tasks/{id}/git/diff", get(git_file_diff))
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
        .route("/tasks/{id}/control/pause", post(control_pause))
        .route("/tasks/{id}/control/resume", post(control_resume))
        .route("/tasks/{id}/control/commit", post(control_commit))
        .route(
            "/tasks/{id}/control/exec",
            get(control_exec_list).post(control_exec_start),
        )
        .route("/tasks/{id}/control/exec/stop", post(control_exec_stop))
        .route("/tasks/{id}/pause", post(pause_task))
        .route("/tasks/{id}/resume", post(resume_task))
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
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("监听 127.0.0.1:{port} 失败（端口被占用？）"))?;

    println!("[服务] http://127.0.0.1:{port}");
    println!("[服务] 工作区：{}", root.display());
    axum::serve(listener, app)
        .await
        .context("HTTP 服务异常退出")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentConfig;

    /// 执行中走只读；暂停态按暂停前的阶段决定能不能被一句话唤醒。
    ///
    /// 这条锁的是历史事故的入口：暂停后被当成「可写聊天」，PM 一边干活、
    /// 界面一边显示已暂停，`/control/*` 又因为「暂停中」把 PM 顶回来。
    #[test]
    fn chat_is_readonly_follows_pause_origin() {
        // 执行中：一律只读。
        for busy in [
            StageStatus::DocsGenerating,
            StageStatus::Prototyping,
            StageStatus::ContextGenerating,
            StageStatus::DevRunning,
            StageStatus::Reviewing,
            StageStatus::DevFixing,
        ] {
            assert!(chat_is_readonly(busy, None), "{} 应只读", busy.label());
        }

        // 讨论/交付的暂停：可写，会被唤醒。
        for awake in [StageStatus::Chatting, StageStatus::Delivered] {
            assert!(
                !chat_is_readonly(StageStatus::Paused, Some(awake)),
                "停在前 {} 时应可被聊天唤醒",
                awake.label()
            );
        }

        // 执行阶段的暂停：只读，必须显式继续。
        for half in [
            StageStatus::DevRunning,
            StageStatus::Reviewing,
            StageStatus::DocsGenerating,
            StageStatus::DevFixing,
        ] {
            assert!(
                chat_is_readonly(StageStatus::Paused, Some(half)),
                "停在前 {} 时应只读",
                half.label()
            );
        }

        // 没有 pausedFrom 的暂停（老会话）按只读处理，别默认可写。
        assert!(chat_is_readonly(StageStatus::Paused, None));

        // 非暂停、非执行（交付态）不是只读。
        assert!(!chat_is_readonly(StageStatus::Delivered, None));
        assert!(!chat_is_readonly(StageStatus::Chatting, None));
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

        // 聊天记录还没落盘，但 agent 已经起过：prompt 存档就是证据。
        std::fs::write(ws.chat_path(), "").unwrap();
        assert!(!agent_has_run(&ws));
        std::fs::write(ws.logs_dir().join("plan.prompt.md"), "提示词").unwrap();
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

    fn dto(cli: &str, model: Option<&str>, timeout: Option<u64>) -> AgentSettingsDto {
        AgentSettingsDto {
            cli: cli.to_string(),
            model: model.map(str::to_string),
            timeout_minutes: timeout,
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
    fn settings_dto_rejects_bad_cli_and_timeout() {
        assert!(dto("claude", None, None).validate("PM").is_err());
        assert!(dto("pi", None, Some(0)).validate("PM").is_err());
        assert!(dto("pi", None, Some(24 * 60 + 1)).validate("PM").is_err());
    }

    #[test]
    fn apply_settings_trims_model_and_updates_cli() {
        let mut agent = AgentConfig::default();
        apply_agent_settings(&mut agent, Role::Pm, &dto("pi", Some("  m1  "), Some(15))).unwrap();
        assert_eq!(agent.cli, Some(CliKind::Pi));
        assert_eq!(agent.model.as_deref(), Some("m1"));
        assert_eq!(agent.timeout_minutes, Some(15));

        // 空模型 = 交给 CLI 自选
        apply_agent_settings(&mut agent, Role::Pm, &dto("pi", Some("   "), None)).unwrap();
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
