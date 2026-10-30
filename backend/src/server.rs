//! Web 服务：REST API + SSE 实时事件 + 静态页面托管。

use crate::chat::{self, ChatMessage};
use crate::config::{AgentSettings, CliKind, LoadedConfig, Role, normalize};
use crate::opener;
use crate::orchestrator::{RejectTarget, Runner};
use crate::state::{Artifacts, IterationKind, StageStatus, TaskState, Transition};
use crate::store::{SettingsStore, WorkspaceRecord, workspace_seq};
use crate::timeline::EventBus;
use crate::workspace::{self, AcceptanceItem, FileEntry, TaskWorkspace};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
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
    pause_signals: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// 建会话串行化：同一秒内的并发请求不能再挑到同一个任务目录。
    create_gate: tokio::sync::Mutex<()>,
    /// 客户端幂等键 → 已建任务 ID，短时间内重复提交直接复用。
    created: Mutex<HashMap<String, (String, std::time::Instant)>>,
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

    fn register_pause(&self, id: &str) -> watch::Receiver<bool> {
        let (tx, rx) = watch::channel(false);
        self.pause_signals
            .lock()
            .expect("暂停信号锁不应中毒")
            .insert(id.to_string(), tx);
        rx
    }

    fn signal_pause(&self, id: &str) -> bool {
        let tx = self
            .pause_signals
            .lock()
            .expect("暂停信号锁不应中毒")
            .remove(id);
        tx.map(|tx| tx.send(true).is_ok()).unwrap_or(false)
    }

    fn clear_pause(&self, id: &str) {
        self.pause_signals
            .lock()
            .expect("暂停信号锁不应中毒")
            .remove(id);
    }

    /// 是否有 agent 正在为这个会话执行（注册过暂停信号）。
    fn is_executing(&self, id: &str) -> bool {
        self.pause_signals
            .lock()
            .map(|signals| signals.contains_key(id))
            .unwrap_or(false)
    }

    /// 扫描范围：已登记工作区 + 旧布局根目录。
    fn scopes(&self) -> Vec<workspace::WorkspaceScope> {
        workspace::workspace_scopes(&self.store, &self.root)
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
    /// 会话所属工作区；旧会话固定为 `legacy`。
    workspace_id: String,
    /// 代码所在的目标目录。
    work_dir: String,
    /// 软删除：文件仍在磁盘上，只是不再出现在会话列表。
    hidden: bool,
    project_id: String,
    iteration_id: Option<String>,
    iterations: Vec<crate::state::Iteration>,
    pending_change: Option<crate::state::ChangeProposal>,
    pending_action: Option<crate::state::ActionProposal>,
    suspended_change: Option<crate::state::ChangeProposal>,
    change_phase: Option<String>,
    paused_from: Option<String>,
    created_at: String,
    updated_at: String,
    last_error: Option<String>,
    artifacts: Artifacts,
    history: Vec<Transition>,
    has_chat: bool,
}

fn status_key(status: StageStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn task_dto(state: &TaskState, ws: &TaskWorkspace) -> TaskDto {
    // 老会话的标题还停在「新会话」：用聊天记录里的第一条用户消息兜底。
    let title = if state.title.trim() == crate::state::DEFAULT_TITLE {
        crate::chat::first_user_text(&ws.chat_path())
            .map(|text| crate::state::title_from_message(&text))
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
        // 归属以扫描到的目录为准（`ws.workspace_id` 由调用方按 scope 填入）；
        // state.json 里的历史值只是兜底——工作区记录被移除后又重新打开会拿到新 ID。
        workspace_id: ws
            .workspace_id
            .clone()
            .or_else(|| state.workspace_id.clone())
            .unwrap_or_else(|| workspace::LEGACY_WORKSPACE_ID.to_string()),
        work_dir: ws.code_display(),
        hidden: state.hidden,
        project_id: state.project.id.clone(),
        iteration_id: state
            .active_iteration()
            .map(|iteration| iteration.id.clone()),
        iterations: state.project.iterations.clone(),
        pending_change: state.pending_change.clone(),
        pending_action: state.pending_action.clone(),
        suspended_change: state.suspended_change.clone(),
        change_phase: state.change_phase.clone(),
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

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true }))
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
            items.push(task_dto(&state, &ws));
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
    let target = opener::OpenTarget::parse(&req.target).ok_or_else(|| {
        ApiError::bad_request(format!("不支持的外部程序：{}", req.target))
    })?;
    let scope = app
        .scopes()
        .into_iter()
        .find(|scope| scope.workspace_id == id)
        .ok_or_else(|| ApiError::not_found("工作区不存在，请重新打开目录"))?;
    opener::open_path(&scope.path, target)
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
        "node_modules"
            | "$RECYCLE.BIN"
            | "System Volume Information"
            | "__pycache__"
            | ".git"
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
            return Ok(Json(task_dto(&state, &ws)));
        }
    }

    let seq = workspace_seq(&record.id);
    let ws = TaskWorkspace::create_in(&work_dir, seq, Some(&record.id), Some(&title))
        .map_err(ApiError::internal)?;
    std::fs::write(ws.chat_path(), "").map_err(ApiError::internal)?;
    let runner = Runner::start_session(&app.cfg(), ws.clone(), &title, Some(app.bus.clone()))
        .map_err(ApiError::internal)?;
    if let Some(key) = request_id.as_deref() {
        app.remember_create(key, &ws.task_id);
    }
    Ok(Json(task_dto(&runner.state, &ws)))
}

/// `DELETE /api/tasks/{id}`：软删除。任务目录与项目文件一律保留。
async fn delete_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let mut state = load_state(&ws)?;
    if state.hidden {
        return Ok(Json(task_dto(&state, &ws)));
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
    let _ = chat::append(
        &ws.chat_path(),
        &ChatMessage::new("event", "会话已从列表删除（文件仍保留在 .ai-team 下）"),
    );
    drop(guard);
    Ok(Json(task_dto(&state, &ws)))
}

#[derive(Debug, Deserialize)]
struct CreateIteration {
    title: String,
    #[serde(default)]
    requirement: String,
    #[serde(default)]
    kind: Option<String>,
}

async fn create_iteration(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<CreateIteration>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(&state, &[StageStatus::Accepted, StageStatus::Delivered])?;
    let title = req.title.trim().to_string();
    if title.is_empty() {
        return Err(ApiError::bad_request("需求标题不能为空"));
    }
    let requirement = if req.requirement.trim().is_empty() {
        title.clone()
    } else {
        req.requirement.trim().to_string()
    };
    let kind = match req.kind.as_deref() {
        Some("module") => IterationKind::Module,
        Some("refactor") => IterationKind::Refactor,
        _ => IterationKind::Feature,
    };
    let _guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let mut runner =
        Runner::open(&app.cfg(), ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner.set_cancel(app.register_pause(&id));
    runner
        .start_iteration(&title, &requirement, kind)
        .map_err(ApiError::internal)?;
    runner.kickoff_iteration(&requirement).await;
    app.clear_pause(&id);
    Ok(Json(task_dto(&runner.state, &runner.ws)))
}

async fn get_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    Ok(Json(task_dto(&state, &ws)))
}

async fn dismiss_change(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let _guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let mut runner =
        Runner::open(&app.cfg(), ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner
        .finish_pending_change(crate::state::ChangeStatus::Rejected, "用户忽略该变更建议")
        .map_err(ApiError::internal)?;
    Ok(Json(task_dto(&runner.state, &runner.ws)))
}

async fn dismiss_action(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let _guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let mut runner =
        Runner::open(&app.cfg(), ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner.dismiss_action().map_err(ApiError::internal)?;
    Ok(Json(task_dto(&runner.state, &runner.ws)))
}

async fn confirm_action(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    let action = state
        .pending_action
        .clone()
        .ok_or_else(|| ApiError::bad_request("当前没有待确认的动作"))?;
    if !action.kind.allowed_in(state.status) {
        return Err(ApiError::bad_request(format!(
            "当前状态不允许「{}」：{}",
            action.kind.label(),
            state.status.label()
        )));
    }
    if action.kind == crate::state::ActionKind::StartDev {
        let validation = ws.validate_docs();
        if !validation.ok {
            return Err(ApiError::bad_request(format!(
                "文档校验未通过：{}",
                validation.describe()
            )));
        }
    }
    if action.kind == crate::state::ActionKind::RejectAcceptance {
        let target = action.target.as_deref().unwrap_or("dev");
        if target != "dev" && target != "docs" {
            return Err(ApiError::bad_request("打回对象只能是 dev 或 docs"));
        }
        if action.acs.is_empty()
            && action
                .note
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ApiError::bad_request("打回需要至少一个 AC 或补充说明"));
        }
    }

    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let cfg = app.cfg();
    let bus = app.bus.clone();
    let pause_rx = app.register_pause(&id);
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            runner.set_cancel(pause_rx);
            if let Err(err) = runner.confirm_action(action).await {
                eprintln!("[动作] 执行失败：{err:#}");
            }
        }
        app.clear_pause(&id);
    });
    Ok(StatusCode::ACCEPTED)
}

async fn confirm_change(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if state.status == StageStatus::AwaitingAcceptance {
        return Err(ApiError::bad_request(
            "请先验收当前需求，验收通过后再创建 REQ",
        ));
    }
    let proposal = state
        .pending_change
        .clone()
        .ok_or_else(|| ApiError::bad_request("当前没有待确认的变更建议"))?;
    if proposal.kind == crate::state::ChangeKind::Ops {
        // 小任务是纯文档工作，新会话（还没交付过需求）里也可以直接做。
        ensure_status(
            &state,
            &[
                StageStatus::Chatting,
                StageStatus::Accepted,
                StageStatus::Delivered,
            ],
        )?;
    } else {
        ensure_status(&state, &[StageStatus::Accepted, StageStatus::Delivered])?;
    }
    let _guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let mut runner =
        Runner::open(&app.cfg(), ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner.set_cancel(app.register_pause(&id));

    match proposal.kind {
        crate::state::ChangeKind::Patch => {
            runner
                .begin_change(StageStatus::PatchRunning, "patchDocs", "开始执行补丁")
                .map_err(ApiError::internal)?;
            let snapshot = task_dto(&runner.state, &runner.ws);
            let app_bg = app.clone();
            tokio::spawn(async move {
                let _guard = _guard;
                if let Err(err) = runner.run_patch(proposal).await {
                    eprintln!("[补丁] 执行失败：{err:#}");
                }
                app_bg.clear_pause(&id);
            });
            Ok(Json(snapshot))
        }
        crate::state::ChangeKind::Ops => {
            runner
                .begin_change(StageStatus::OpsRunning, "ops", "开始处理运维任务")
                .map_err(ApiError::internal)?;
            let snapshot = task_dto(&runner.state, &runner.ws);
            let app_bg = app.clone();
            tokio::spawn(async move {
                let _guard = _guard;
                if let Err(err) = runner.run_ops(proposal).await {
                    eprintln!("[运维] 执行失败：{err:#}");
                }
                app_bg.clear_pause(&id);
            });
            Ok(Json(snapshot))
        }
        _ => {
            let kind = match proposal.kind {
                crate::state::ChangeKind::Module => IterationKind::Module,
                _ => IterationKind::Feature,
            };
            let next_id = runner.state.next_iteration_id();
            runner
                .finish_pending_change(
                    crate::state::ChangeStatus::Done,
                    &format!("已创建 {next_id}"),
                )
                .map_err(ApiError::internal)?;
            runner
                .start_iteration(&proposal.title, &proposal.requirement, kind)
                .map_err(ApiError::internal)?;
            runner.kickoff_iteration(&proposal.requirement).await;
            app.clear_pause(&id);
            Ok(Json(task_dto(&runner.state, &runner.ws)))
        }
    }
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
    Ok(Json(task_dto(&state, &ws)))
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
}

async fn send_chat(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ChatRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if req.message.chars().count() > 8000 {
        return Err(ApiError::bad_request("消息太长（上限 8000 字）"));
    }
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    let readonly = matches!(
        state.status,
        StageStatus::DevRunning | StageStatus::DevFixing
    );
    if state.status.is_busy() && !readonly {
        return Err(ApiError::conflict("PM 正在执行，暂不能聊天"));
    }
    let _chat_guard = app
        .chat_locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复上一条消息，请稍候"))?;
    let _task_guard = if readonly {
        None
    } else {
        Some(
            app.locks
                .try_acquire(&id)
                .ok_or_else(|| ApiError::conflict("当前任务正在执行，暂不能聊天"))?,
        )
    };

    let mut runner =
        Runner::open(&app.cfg(), ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner.set_cancel(app.register_pause(&id));
    let reply = if readonly {
        runner
            .chat_readonly(&req.message)
            .await
            .map_err(ApiError::internal)?
    } else {
        runner
            .chat(&req.message)
            .await
            .map_err(ApiError::internal)?
    };
    app.clear_pause(&id);

    // 小任务（ops）是纯文档改动：PM 提出后直接开工，不再让用户点「交给 PM 处理」。
    if !readonly {
        if let Some(guard) = _task_guard {
            let auto = runner
                .state
                .pending_change
                .clone()
                .filter(|change| change.can_auto_start())
                .filter(|_| {
                    matches!(
                        runner.state.status,
                        StageStatus::Chatting | StageStatus::Accepted | StageStatus::Delivered
                    )
                });
            if let Some(change) = auto {
                runner
                    .begin_change(StageStatus::OpsRunning, "ops", "小任务自动开始")
                    .map_err(ApiError::internal)?;
                let app_bg = app.clone();
                let pause_rx = app.register_pause(&id);
                runner.set_cancel(pause_rx);
                let task_id = id.clone();
                tokio::spawn(async move {
                    let _guard = guard;
                    if let Err(err) = runner.run_ops(change).await {
                        eprintln!("[运维] 执行失败：{err:#}");
                    }
                    app_bg.clear_pause(&task_id);
                });
                return Ok(Json(json!({ "reply": reply, "autoOps": true })));
            }
        }
    }
    Ok(Json(json!({ "reply": reply, "autoOps": false })))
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

    // 聊天中的暂停继续要同步等 PM 回复，前端才能显示“PM 正在思考”并刷新结果。
    if matches!(
        state.paused_from(),
        Some(StageStatus::Chatting) | Some(StageStatus::AwaitingDocConfirm)
    ) {
        let pause_rx = app.register_pause(&id);
        let mut runner = Runner::open(&cfg, ws, Some(bus)).map_err(ApiError::internal)?;
        runner.set_cancel(pause_rx);
        let result = runner.resume_paused().await;
        app.clear_pause(&id);
        drop(guard);
        result.map_err(ApiError::internal)?;
        return Ok(StatusCode::OK);
    }

    let pause_rx = app.register_pause(&id);
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            runner.set_cancel(pause_rx);
            let _ = runner.resume_paused().await;
        }
        app.clear_pause(&id);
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

    // 只允许暂停已经注册了取消信号的 agent 执行；空闲等待状态没有东西可暂停。
    if !app.signal_pause(&id) {
        return Err(ApiError::bad_request("当前没有正在执行的 Agent"));
    }
    let _ = req.reason;
    Ok(StatusCode::ACCEPTED)
}

async fn retry_chat(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("PM 正在执行，暂不能重试"));
    }
    let _chat_guard = app
        .chat_locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复上一条消息，请稍候"))?;
    let _task_guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("当前任务正在执行，暂不能重试"))?;

    let mut runner =
        Runner::open(&app.cfg(), ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner.set_cancel(app.register_pause(&id));
    let reply = runner.retry_last_chat().await.map_err(ApiError::internal)?;
    app.clear_pause(&id);
    Ok(Json(json!({ "reply": reply })))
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

/// 验收打回时展示的 AC 清单。
async fn acceptance_items(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Vec<AcceptanceItem>>, ApiError> {
    let ws = open_ws(&app, &id)?;
    Ok(Json(ws.acceptance_items()))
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
    let files =
        crate::git::changes(&dir).map_err(|err| ApiError::internal(format!("{err:#}")))?;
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

/// `GET /api/tasks/{id}/code/raw?path=`：项目目录里的图片字节（图片预览用）。
async fn read_code_image(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Result<Response, ApiError> {
    let ws = open_ws(&app, &id)?;
    let (bytes, mime) = ws
        .read_code_image(&query.path, 12 * 1024 * 1024)
        .map_err(|err| ApiError::bad_request(format!("{err:#}")))?;
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[derive(Debug, Deserialize)]
struct DocsRequest {
    #[serde(default)]
    feedback: Option<String>,
}

async fn generate_docs(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<DocsRequest>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(
        &state,
        &[
            StageStatus::Chatting,
            StageStatus::AwaitingDocConfirm,
            StageStatus::Paused,
        ],
    )?;

    let has_input = std::fs::metadata(ws.input_path())
        .map(|meta| meta.len() > 0)
        .unwrap_or(false);
    if crate::chat::load(&ws.chat_path()).is_empty()
        && !has_input
        && req.feedback.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(ApiError::bad_request("先和 PM 聊聊需求，再生成文档"));
    }
    if matches!(
        state.status,
        StageStatus::Chatting | StageStatus::AwaitingDocConfirm
    ) {
        let messages = crate::chat::load(&ws.chat_path());
        if crate::chat::last_pending_user(&messages).is_some() {
            return Err(ApiError::conflict(
                "PM 还在回复最后一条消息，请等回复完成后再生成文档",
            ));
        }
    }
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();
    let feedback = req.feedback;
    let pause_rx = app.register_pause(&id);
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            runner.set_cancel(pause_rx);
            let _ = runner.sync_input_from_chat();
            let _ = runner
                .generate_docs(feedback, StageStatus::AwaitingDocConfirm)
                .await;
        }
        app.clear_pause(&id);
    });
    Ok(StatusCode::ACCEPTED)
}

async fn confirm_docs(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(
        &state,
        &[StageStatus::AwaitingDocConfirm, StageStatus::DocsReady],
    )?;
    let validation = ws.validate_docs();
    if !validation.ok {
        return Err(ApiError::bad_request(format!(
            "文档校验未通过：{}",
            validation.describe()
        )));
    }
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();
    let pause_rx = app.register_pause(&id);
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            runner.set_cancel(pause_rx);
            let _ = runner.dev_and_review(StageStatus::AwaitingAcceptance).await;
        }
        app.clear_pause(&id);
    });
    Ok(StatusCode::ACCEPTED)
}

async fn reject_docs(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<DocsRequest>,
) -> Result<StatusCode, ApiError> {
    let feedback = req
        .feedback
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| ApiError::bad_request("退回意见不能为空"))?;
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(&state, &[StageStatus::AwaitingDocConfirm])?;
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();
    let pause_rx = app.register_pause(&id);
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            runner.set_cancel(pause_rx);
            let _ = runner
                .generate_docs(Some(feedback), StageStatus::AwaitingDocConfirm)
                .await;
        }
        app.clear_pause(&id);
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

async fn accept_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(&state, &[StageStatus::AwaitingAcceptance])?;

    let mut runner =
        Runner::open(&app.cfg(), ws.clone(), Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner.accept().await.map_err(ApiError::internal)?;
    Ok(Json(task_dto(&runner.state, &ws)))
}

#[derive(Debug, Deserialize)]
struct RejectRequest {
    feedback: String,
    /// `dev`（默认）：打回开发修复；`docs`：退回 PM 调整文档。
    #[serde(default)]
    target: Option<String>,
}

async fn reject_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<RejectRequest>,
) -> Result<StatusCode, ApiError> {
    let feedback = req.feedback.trim().to_string();
    if feedback.is_empty() {
        return Err(ApiError::bad_request("打回意见不能为空"));
    }
    let target = match req.target.as_deref().unwrap_or("dev") {
        "dev" => RejectTarget::Dev,
        "docs" => RejectTarget::Docs,
        other => {
            return Err(ApiError::bad_request(format!(
                "不支持的打回对象：{other}（只能是 dev 或 docs）"
            )));
        }
    };
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(&state, &[StageStatus::AwaitingAcceptance])?;
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg();
    let bus = app.bus.clone();
    let pause_rx = app.register_pause(&id);
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            runner.set_cancel(pause_rx);
            let _ = runner.reject_acceptance(feedback, target).await;
        }
        app.clear_pause(&id);
    });
    Ok(StatusCode::ACCEPTED)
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
        match Runner::open(cfg, ws, None) {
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
        pause_signals: Mutex::new(HashMap::new()),
        create_gate: tokio::sync::Mutex::new(()),
        created: Mutex::new(HashMap::new()),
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
        .route("/tasks/{id}/iterations", post(create_iteration))
        .route("/tasks/{id}/change", delete(dismiss_change))
        .route("/tasks/{id}/change/confirm", post(confirm_change))
        .route("/tasks/{id}/action", delete(dismiss_action))
        .route("/tasks/{id}/action/confirm", post(confirm_action))
        .route("/tasks/{id}/chat", get(chat_history).post(send_chat))
        .route("/tasks/{id}/chat/retry", post(retry_chat))
        .route("/tasks/{id}/events", get(task_events))
        .route("/tasks/{id}/activity", get(activity_history))
        .route("/tasks/{id}/files", get(list_files))
        .route("/tasks/{id}/acceptance", get(acceptance_items))
        .route("/tasks/{id}/file", get(read_file))
        .route("/tasks/{id}/git", get(git_changes))
        .route("/tasks/{id}/git/diff", get(git_file_diff))
        .route("/tasks/{id}/code", get(list_code_files))
        .route("/tasks/{id}/code/file", get(read_code_file))
        .route("/tasks/{id}/code/raw", get(read_code_image))
        .route("/tasks/{id}/docs", post(generate_docs))
        .route("/tasks/{id}/docs/confirm", post(confirm_docs))
        .route("/tasks/{id}/docs/reject", post(reject_docs))
        .route("/tasks/{id}/accept", post(accept_task))
        .route("/tasks/{id}/reject", post(reject_task))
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

    fn dto(cli: &str, model: Option<&str>, timeout: Option<u64>) -> AgentSettingsDto {
        AgentSettingsDto {
            cli: cli.to_string(),
            model: model.map(str::to_string),
            timeout_minutes: timeout,
        }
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
}
