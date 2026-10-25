//! Web 服务：REST API + SSE 实时事件 + 静态页面托管。

use crate::chat::{self, ChatMessage};
use crate::config::{normalize, LoadedConfig};
use crate::orchestrator::{RejectTarget, Runner};
use crate::state::{Artifacts, IterationKind, StageStatus, TaskState, Transition};
use crate::timeline::EventBus;
use crate::workspace::{AcceptanceItem, FileEntry, TaskWorkspace};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use tower_http::{
    cors::{Any, CorsLayer},
    services::{ServeDir, ServeFile},
};

pub struct AppState {
    cfg: LoadedConfig,
    root: PathBuf,
    bus: Arc<EventBus>,
    locks: Locks,
    chat_locks: Locks,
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
    project_id: String,
    iteration_id: Option<String>,
    iterations: Vec<crate::state::Iteration>,
    pending_change: Option<crate::state::ChangeProposal>,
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
    TaskDto {
        id: state.task_id.clone(),
        title: state.title.clone(),
        status: status_key(state.status),
        status_label: state.status.label().to_string(),
        actor: state.status.actor().to_string(),
        busy: state.status.is_busy(),
        reject_count: state.reject_count,
        max_reject_count: state.max_reject_count,
        pm_session_id: state.pm_session_id.clone(),
        dev_session_id: state.dev_session_id.clone(),
        project_id: state.project.id.clone(),
        iteration_id: state
            .active_iteration()
            .map(|iteration| iteration.id.clone()),
        iterations: state.project.iterations.clone(),
        pending_change: state.pending_change.clone(),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
        last_error: state.last_error.clone(),
        artifacts: state.artifacts.clone(),
        history: state.history.clone(),
        has_chat: ws.chat_path().is_file(),
    }
}

fn open_ws(app: &AppState, id: &str) -> Result<TaskWorkspace, ApiError> {
    TaskWorkspace::open(&app.root, id).map_err(|_| ApiError::not_found(format!("任务不存在：{id}")))
}

fn load_state(ws: &TaskWorkspace) -> Result<TaskState, ApiError> {
    TaskState::load(&ws.state_path()).map_err(|err| ApiError::internal(format!("读取状态失败：{err:#}")))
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
    let tasks = TaskWorkspace::list(&app.root).map_err(ApiError::internal)?;
    let mut items = Vec::new();
    for ws in tasks {
        if let Ok(state) = TaskState::load(&ws.state_path()) {
            items.push(task_dto(&state, &ws));
        }
    }
    Ok(Json(items))
}

#[derive(Debug, Deserialize)]
struct CreateTask {
    #[serde(default)]
    title: Option<String>,
}

async fn create_task(
    State(app): State<Arc<AppState>>,
    Json(req): Json<CreateTask>,
) -> Result<Json<TaskDto>, ApiError> {
    let title = req
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "新会话".to_string());
    let ws = TaskWorkspace::create(&app.root, Some(&title)).map_err(ApiError::internal)?;
    std::fs::write(ws.chat_path(), "").map_err(ApiError::internal)?;
    let runner = Runner::start_session(&app.cfg, ws.clone(), &title, Some(app.bus.clone()))
        .map_err(ApiError::internal)?;
    Ok(Json(task_dto(&runner.state, &ws)))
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
    ensure_status(
        &state,
        &[StageStatus::Accepted, StageStatus::Delivered],
    )?;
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
    let mut runner = Runner::open(&app.cfg, ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner
        .start_iteration(&title, &requirement, kind)
        .map_err(ApiError::internal)?;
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
    let mut state = load_state(&ws)?;
    state.pending_change = None;
    state.updated_at = crate::state::timestamp();
    state.save(&ws.state_path()).map_err(ApiError::internal)?;
    Ok(Json(task_dto(&state, &ws)))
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
    ensure_status(&state, &[StageStatus::Accepted, StageStatus::Delivered])?;
    let proposal = state
        .pending_change
        .clone()
        .ok_or_else(|| ApiError::bad_request("当前没有待确认的变更建议"))?;
    if !proposal.kind.can_create_iteration() {
        return Err(ApiError::bad_request(format!(
            "{}暂不能自动创建 REQ",
            proposal.kind.label()
        )));
    }
    let kind = match proposal.kind {
        crate::state::ChangeKind::Module => IterationKind::Module,
        _ => IterationKind::Feature,
    };
    let _guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let mut runner = Runner::open(&app.cfg, ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
    runner
        .start_iteration(&proposal.title, &proposal.requirement, kind)
        .map_err(ApiError::internal)?;
    Ok(Json(task_dto(&runner.state, &runner.ws)))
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

    let mut runner = Runner::open(&app.cfg, ws, Some(app.bus.clone())).map_err(ApiError::internal)?;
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
    let guard = app
        .locks
        .try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;

    let cfg = app.cfg.clone();
    let bus = app.bus.clone();
    let feedback = req.feedback;
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            let _ = runner.sync_input_from_chat();
            let _ = runner
                .generate_docs(feedback, StageStatus::AwaitingDocConfirm)
                .await;
        }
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

    let cfg = app.cfg.clone();
    let bus = app.bus.clone();
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            let _ = runner.dev_and_review(StageStatus::AwaitingAcceptance).await;
        }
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

    let cfg = app.cfg.clone();
    let bus = app.bus.clone();
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            let _ = runner
                .generate_docs(Some(feedback), StageStatus::AwaitingDocConfirm)
                .await;
        }
    });
    Ok(StatusCode::ACCEPTED)
}

async fn accept_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<TaskDto>, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    ensure_status(&state, &[StageStatus::AwaitingAcceptance])?;

    let mut runner = Runner::open(&app.cfg, ws.clone(), Some(app.bus.clone()))
        .map_err(ApiError::internal)?;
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

    let cfg = app.cfg.clone();
    let bus = app.bus.clone();
    tokio::spawn(async move {
        let _guard = guard;
        if let Ok(mut runner) = Runner::open(&cfg, ws, Some(bus)) {
            let _ = runner.reject_acceptance(feedback, target).await;
        }
    });
    Ok(StatusCode::ACCEPTED)
}

fn default_static_dir(cfg: &LoadedConfig) -> Option<PathBuf> {
    let candidate = normalize(cfg.base_dir.join("../web/dist"));
    candidate.is_dir().then_some(candidate)
}

pub async fn serve(
    cfg: LoadedConfig,
    root: PathBuf,
    port: u16,
    static_dir: Option<PathBuf>,
) -> Result<()> {
    let app_state = Arc::new(AppState {
        cfg: cfg.clone(),
        root: root.clone(),
        bus: EventBus::new(),
        locks: Locks::default(),
        chat_locks: Locks::default(),
    });

    let api = Router::new()
        .route("/health", get(health))
        .route("/tasks", get(list_tasks).post(create_task))
        .route("/tasks/{id}", get(get_task).patch(rename_task))
        .route("/tasks/{id}/iterations", post(create_iteration))
        .route("/tasks/{id}/change", delete(dismiss_change))
        .route("/tasks/{id}/change/confirm", post(confirm_change))
        .route("/tasks/{id}/chat", get(chat_history).post(send_chat))
        .route("/tasks/{id}/events", get(task_events))
        .route("/tasks/{id}/activity", get(activity_history))
        .route("/tasks/{id}/files", get(list_files))
        .route("/tasks/{id}/acceptance", get(acceptance_items))
        .route("/tasks/{id}/file", get(read_file))
        .route("/tasks/{id}/docs", post(generate_docs))
        .route("/tasks/{id}/docs/confirm", post(confirm_docs))
        .route("/tasks/{id}/docs/reject", post(reject_docs))
        .route("/tasks/{id}/accept", post(accept_task))
        .route("/tasks/{id}/reject", post(reject_task))
        .with_state(app_state);

    let mut app = Router::new().nest("/api", api);

    let dir = static_dir.or_else(|| default_static_dir(&cfg));
    match dir.filter(|path| path.is_dir()) {
        Some(dir) => {
            let index = dir.join("index.html");
            app = app.fallback_service(
                ServeDir::new(&dir).not_found_service(ServeFile::new(index)),
            );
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
        ])
        .allow_headers(Any);
    let app = app.layer(cors);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("监听 127.0.0.1:{port} 失败（端口被占用？）"))?;

    println!("[服务] http://127.0.0.1:{port}");
    println!("[服务] 工作区：{}", root.display());
    axum::serve(listener, app).await.context("HTTP 服务异常退出")?;
    Ok(())
}
