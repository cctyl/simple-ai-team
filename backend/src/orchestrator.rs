//! 调度器核心：只保留一条流程
//! 讨论 → PM 出文档 → 开发实现 → PM 检查 → 打回修复 → 交付。
//!
//! PM 与框架之间不再靠解析回复文本里的指令块，而是由 PM 主动调用
//! `/api/tasks/:id/control/*` 接口；框架收到 `/dev` 意图后立即返回并
//! **立刻**在后台启动开发（不等 PM 进程退出）；`/plan`、`/prototype` 这类
//! PM 侧长任务仍等 PM 聊天轮次收尾后执行。本模块只负责"执行"，
//! 不关心谁触发。

use crate::acp::{SendTurnRequest, SessionManager};
use crate::agent::{AgentKind, AgentRunResult};
use crate::chat::{self, ChatMessage};
use crate::config::{AgentConfig, CliKind, LoadedConfig, Role};
use crate::prompts;
use crate::protocol::{self, CheckVerdict, has_marker};
use crate::state::{PlanState, PlanStatus, StageStatus, StepStatus, TaskState, timestamp};
use crate::timeline::{EventBus, Reporter};
use crate::workspace::TaskWorkspace;
use anyhow::{Context, Result, bail};
use std::sync::Arc;
use tokio::sync::watch;

/// 会话实际使用的 agent 配置。
///
/// CLI 类型以建立会话时的绑定为准（`None` 表示还没绑定，用设置里的值），
/// 模型以会话级覆盖为准，都没有时回落到设置面板的默认值。
///
/// 抽成自由函数是因为「手动压缩」也要按同一套规则拿到命令与模型，不能各写一遍。
pub fn session_agent_cfg(
    loaded: &LoadedConfig,
    cli: Option<CliKind>,
    model: Option<&String>,
    role: Role,
) -> AgentConfig {
    let base = match role {
        Role::Pm => &loaded.config.pm,
        Role::Dev => &loaded.config.dev,
        Role::Test => &loaded.config.test,
    };
    let mut cfg = base.clone();
    let fallback = role.default_cli();
    let cli = cli.unwrap_or_else(|| base.cli_kind(fallback));
    // 只有配置里属于这个 CLI 的启动命令才沿用；别的 CLI 的命令（切了 CLI 后
    // 遗留在配置里的旧适配器路径）自动丢弃，按新 CLI 的预设/自动探测解析。
    cfg.command = base.command_for(cli).cloned();
    cfg.command_cli = cfg.command.as_ref().map(|_| cli);
    cfg.cli = Some(cli);
    if let Some(model) = model {
        cfg.model = Some(model.clone()).filter(|m| !m.trim().is_empty());
    }
    cfg
}

/// 取消一轮时是否弃用该角色的会话。
///
/// 只有 PM 通过控制接口主动叫停才换新会话；用户手动暂停只结束当前 turn，
/// 保留会话与上下文——接着发消息或下一轮继续都续用同一会话，不新建会话、
/// 不重发角色规则（角色规则只在会话建立/切换/压缩后补发）。
fn cancel_discards_session(cancelled_by: Option<&str>) -> bool {
    cancelled_by == Some("pm")
}

/// 落盘前把「Runner 自己不修改、只有外部会改」的字段换成磁盘上的最新值。
///
/// 三类：
/// - 模型与绑定的 CLI：只在 API 层改。开发跑着的时候用户换了模型，下一次阶段
///   落盘不能把它写回旧值，否则「只影响下次运行」会变成「改了等于没改」；
/// - 目标模式与信号/防遗忘字段：只在 API 层（控制接口、`/signal`）改，Runner
///   只读不写（或仅在阶段开始前通过 patch 更新磁盘）；不能用 Runner 内存里的旧
///   快照覆盖；
/// - 执行清单：PM 通过 `/control/steps` 在别的进程里改。但 Runner 现在也会写它
///   （检查通过后按结论自动标完成），所以不能无条件用磁盘覆盖：两边都带
///   `updatedAt`，取较新的那一份；Runner 刚写过的会更晚，外部提交也会更新它。
///
/// 注意：**Runner 自己写的字段（`formal_test_rounds`、`dev_expected_report`、
/// `test_expected_report` 等）绝不能放进这里**——它们只存在于 Runner 内存，
/// 磁盘上还是旧值，覆盖回来会把本轮刚写的标记清掉（曾经导致正式测试永远
/// 判成直接测试、交付永远 409、预期报告校验失效）。
fn merge_external_fields_from_disk(mut next: TaskState, disk: &TaskState) -> TaskState {
    next.pm_cli = disk.pm_cli;
    next.dev_cli = disk.dev_cli;
    // 测试 CLI 会在首次进测试阶段时由 Runner 绑定（run_test）；磁盘上可能还是 None，
    // 不能拿 None 把刚绑的值覆盖掉，否则「首次绑定」永远落不了盘，之后只改测试模型
    // 也会被当成换 CLI 而清空测试会话（下一轮新建会话并重发角色规则）。
    next.test_cli = disk.test_cli.or(next.test_cli);
    next.pm_model = disk.pm_model.clone();
    next.dev_model = disk.dev_model.clone();
    next.test_model = disk.test_model.clone();
    next.goal = disk.goal.clone();
    next.dev_signal = disk.dev_signal.clone();
    next.test_signal = disk.test_signal.clone();
    next.dev_watchdog_level = disk.dev_watchdog_level;
    next.test_watchdog_level = disk.test_watchdog_level;
    next.dev_signal_consumed = disk.dev_signal_consumed;
    next.test_signal_consumed = disk.test_signal_consumed;
    next.signal_action_chase = disk.signal_action_chase;
    // 卡住标记只由控制接口（`/control/blocked`、`/control/steps/{n}`）改：
    // Runner 内存里的旧值不能把它写回，否则「挂起等用户」会被一次收尾悄悄清掉。
    next.blocked_note = disk.blocked_note.clone();
    next.signal_burst = disk.signal_burst;
    next.last_signal_marker = disk.last_signal_marker.clone();
    next.reject_counted_review = disk.reject_counted_review;
    next.reject_counted_test = disk.reject_counted_test;
    next.dev_control_token = disk.dev_control_token.clone();
    next.test_control_token = disk.test_control_token.clone();
    let disk_plan_newer = match (&next.plan, &disk.plan) {
        (Some(mine), Some(theirs)) => theirs.updated_at > mine.updated_at,
        (None, Some(_)) => true,
        _ => false,
    };
    if disk_plan_newer {
        next.plan = disk.plan.clone();
    }
    next
}

/// 可单步驱动的调度器。Web 服务每次操作打开一个 Runner，执行完即落盘。
pub struct Runner {
    cfg: LoadedConfig,
    pub ws: TaskWorkspace,
    pub state: TaskState,
    reporter: Arc<Reporter>,
    /// 取消通道的值是「谁触发的停止」（"user"/"pm"）：agent 收尾时带回来，
    /// 供 `manual_stop` 正确归因，不再把所有停止都写成「用户手动暂停」。
    cancel: Option<watch::Receiver<Option<String>>>,
    /// 聊天模式：本 Runner 不持有任务锁，dev 派单可能在聊天进程还活着时启动。
    /// 此时 `save()` 必须合并磁盘上的阶段推进字段，不能把状态覆盖回讨论态。
    chat_mode: bool,
    /// 控制接口的基地址，例如 `http://127.0.0.1:8787`，写进 PM 提示词。
    control_url: String,
    /// 同一会话的 PM 串行锁：避免「只读聊天」和「后台复审」同时调用同一个 PM 会话。
    pm_gate: Option<Arc<tokio::sync::Mutex<()>>>,
    /// ACP 会话管理器（常驻会话、transcript、SSE）。由 server 注入；测试可不接。
    sessions: Option<Arc<SessionManager>>,
}

/// 测试阶段结果：只有 `Failed` 才允许进入 PM 裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestOutcome {
    Passed,
    Failed,
    Stopped,
}

impl Runner {
    /// 技能简介段：按角色过滤本工作区已启用的技能，渲染成提示词片段。
    /// 没有启用的技能（含副本还没同步到位）时注入空态文案而不是整段省略：
    /// 少这几行换来 agent 能明确回答「本项目没启用技能」，不会拿内置能力瞎编。
    fn skill_brief_section(&self, role: Role) -> String {
        let none = || prompts::SKILL_NONE.trim_end().to_string();
        let Some(workspace_id) = self.state.workspace_id.as_deref() else {
            return none();
        };
        let Ok(assignments) = self.cfg.store.assignments_for_workspace(workspace_id) else {
            return none();
        };
        // 副本在工作区元数据目录的 skills/ 下（`<work>/.ai-team/skills`），
        // 不是会话目录 `ws.root`（`.../task-*`）——后者每个任务一个，技能不按任务分。
        let lines = crate::skills::brief_lines(
            &crate::skills::workspace_skills_dir(&self.ws.meta_base()),
            &assignments,
            role,
        );
        if lines.is_empty() {
            return none();
        }
        let list = lines.join("\n");
        prompts::render(prompts::SKILL_BRIEF, &[("SKILL_LIST", &list)])
    }

    pub fn open(
        cfg: &LoadedConfig,
        ws: TaskWorkspace,
        bus: Option<Arc<EventBus>>,
        control_url: impl Into<String>,
    ) -> Result<Self> {
        let mut state = TaskState::load(&ws.state_path())?;
        let mut changed = false;
        if state.control_token.is_empty() {
            state.control_token = ws.ensure_control_token()?;
            changed = true;
        }
        if state.dev_control_token.is_empty() {
            state.dev_control_token = ws.ensure_dev_control_token()?;
            changed = true;
        }
        if state.test_control_token.is_empty() {
            state.test_control_token = ws.ensure_test_control_token()?;
            changed = true;
        }
        if changed {
            state.save(&ws.state_path())?;
        }
        let reporter = match bus {
            Some(bus) => Reporter::with_bus(&ws.logs_dir(), &ws.task_id, bus)?,
            None => Reporter::new(&ws.logs_dir())?,
        };
        Ok(Self::from_parts(
            cfg.clone(),
            ws,
            state,
            reporter,
            control_url.into(),
        ))
    }

    /// 新建一个 Web 会话（初始状态：需求讨论中）。
    pub fn start_session(
        cfg: &LoadedConfig,
        ws: TaskWorkspace,
        title: &str,
        bus: Option<Arc<EventBus>>,
        control_url: impl Into<String>,
    ) -> Result<Self> {
        let reporter = match bus {
            Some(bus) => Reporter::with_bus(&ws.logs_dir(), &ws.task_id, bus)?,
            None => Reporter::new(&ws.logs_dir())?,
        };
        let mut state = TaskState::new(&ws.task_id, title, cfg.config.max_reject_count);
        let work_dir = ws.work_dir.as_deref().map(crate::workspace::display_path);
        state.set_workspace(ws.workspace_id.as_deref(), work_dir.as_deref());
        // 新建会话就绑定 agent 类型：CLI 的会话记录只存在于各自程序里。
        // 运行中允许换，但换 PM 会置全量回放标记、换开发会清会话 ID。
        state.bind_agents(
            cfg.config.pm.cli_kind(CliKind::Pi),
            cfg.config.dev.cli_kind(CliKind::Codebuddy),
        );
        state.control_token = ws.ensure_control_token()?;
        state.dev_control_token = ws.ensure_dev_control_token()?;
        state.test_control_token = ws.ensure_test_control_token()?;
        state.transition(StageStatus::Chatting, "创建会话");
        state.save(&ws.state_path())?;
        reporter.info("会话已创建，进入需求讨论");
        reporter.info(&format!("代码工作目录：{}", ws.code_display()));
        Ok(Self::from_parts(
            cfg.clone(),
            ws,
            state,
            reporter,
            control_url.into(),
        ))
    }

    fn from_parts(
        cfg: LoadedConfig,
        ws: TaskWorkspace,
        state: TaskState,
        reporter: Arc<Reporter>,
        control_url: String,
    ) -> Self {
        Self {
            cfg,
            ws,
            state,
            reporter,
            cancel: None,
            chat_mode: false,
            control_url,
            pm_gate: None,
            sessions: None,
        }
    }

    pub fn set_sessions(&mut self, sessions: Arc<SessionManager>) {
        self.sessions = Some(sessions);
    }

    /// 从角色会话窗口直接发一条用户消息到对应 ACP 会话（原样发送，不包固定提示词）。
    /// 队列由 SessionManager 按会话 FIFO 串行，不会与框架阶段 turn 并发。
    /// 这是用户插手，不是框架派的一轮工作：不武装防遗忘看门狗、不动
    /// `expected_report`——结束没发信号是正常结局（收尾走
    /// `role_manual_turn_finished`），框架在等的报告/信号继续等框架自己的轮次来交。
    pub async fn send_role_prompt(
        &mut self,
        kind: AgentKind,
        message: &str,
    ) -> Result<AgentRunResult> {
        let sessions = self.sessions.clone().unwrap_or_else(SessionManager::global);
        let brief = match kind {
            AgentKind::Pm => self.pm_brief()?,
            AgentKind::Dev => self.dev_brief()?,
            AgentKind::Test => self.test_brief()?,
        };
        let result = sessions
            .send_turn(
                &self.cfg,
                &self.ws,
                &self.state,
                kind,
                SendTurnRequest {
                    prompt: message.to_string(),
                    source: "user".to_string(),
                    stage: "manual".to_string(),
                    template: "USER_MESSAGE".to_string(),
                    vars: Vec::new(),
                    brief,
                    reporter: self.reporter.clone(),
                    cancel: self.cancel.clone(),
                },
            )
            .await?;
        if let Some(id) = result.session_id.clone() {
            let changed = match kind {
                AgentKind::Pm => {
                    if self.state.pm_session_id != id {
                        self.state.pm_session_id = id.clone();
                        true
                    } else {
                        false
                    }
                }
                AgentKind::Dev => {
                    if self.state.dev_session_id.as_deref() != Some(id.as_str()) {
                        self.state.set_dev_session(Some(id.clone()));
                        true
                    } else {
                        false
                    }
                }
                AgentKind::Test => {
                    if self.state.test_session_id.as_deref() != Some(id.as_str()) {
                        self.state.set_test_session(Some(id.clone()));
                        true
                    } else {
                        false
                    }
                }
            };
            if changed {
                self.save()?;
            }
        }
        Ok(result)
    }

    pub fn set_cancel(&mut self, cancel: watch::Receiver<Option<String>>) {
        self.cancel = Some(cancel);
    }

    /// 聊天模式：本 Runner 不持有任务锁，dev 派单可能在聊天进程还活着时启动。
    /// 此时 `save()` 必须合并磁盘上的阶段推进字段，不能把状态覆盖回讨论态。
    pub fn set_chat_mode(&mut self, on: bool) {
        self.chat_mode = on;
    }

    pub fn set_pm_gate(&mut self, gate: Arc<tokio::sync::Mutex<()>>) {
        self.pm_gate = Some(gate);
    }

    /// 从磁盘同步「外部会改、Runner 自己不碰」的字段（目标模式与执行清单）。
    ///
    /// 长任务很可能在目标开启**之前**就打开了，它内存里那份 `goal` 是旧快照；
    /// 清单更是随时被 PM 通过控制接口改。落盘有 `merge_external_fields_from_disk`
    /// 兜底不会写坏，但「要不要走目标 / 清单分支」的判断读的是内存，不刷新就会漏。
    fn sync_flags_from_disk(&mut self) {
        if let Ok(state) = TaskState::load(&self.ws.state_path()) {
            self.state.goal = state.goal;
            self.state.plan = state.plan;
        }
    }

    fn save(&self) -> Result<()> {
        // 先重读磁盘：模型 / CLI 是用户设置，本 Runner 运行期间从不修改它们
        // （换 CLI 只在 API 层做），所以磁盘上的才是最新值。开发跑着的时候用户
        // 改了模型，不能在这里被写回旧值。
        let Ok(mut disk) = TaskState::load(&self.ws.state_path()) else {
            return self.state.save(&self.ws.state_path());
        };
        let next = merge_external_fields_from_disk(self.state.clone(), &disk);
        if !self.chat_mode {
            return next.save(&self.ws.state_path());
        }
        // 聊天模式：只合并「聊天专属字段」，保留后台任务刚写入的
        // status / job / last_error / history / reject_count / dev_session_id 等。
        // 否则 dev 在聊天中途启动后，聊天收尾的一次 save 会把状态覆盖回讨论态。
        disk.title = next.title;
        disk.pm_session_id = next.pm_session_id;
        disk.pm_full_replay = next.pm_full_replay;
        disk.artifacts.requirement_doc = next.artifacts.requirement_doc;
        disk.artifacts.acceptance_doc = next.artifacts.acceptance_doc;
        disk.artifacts.handoff_doc = next.artifacts.handoff_doc;
        disk.updated_at = next.updated_at;
        disk.save(&self.ws.state_path())
    }

    /// 托管进程接口地址（含任务 ID）：`{control_url}/api/tasks/{id}/control/exec`。
    fn exec_base(&self) -> String {
        format!(
            "{}/api/tasks/{}/control/exec",
            self.control_url.trim_end_matches('/'),
            self.state.task_id
        )
    }

    fn set_status(&mut self, to: StageStatus, reason: &str) -> Result<()> {
        let from = self.state.status;
        // 进入执行阶段的流转清掉错误横幅（新工作开始）；其余流转保留 last_error。
        if to.is_busy() {
            self.state.begin_stage(to, reason);
        } else {
            self.state.transition(to, reason);
        }
        self.save()?;
        if from != to {
            self.reporter
                .info(&format!("状态：{} → {}", from.label(), to.label()));
            if let Some(event) = stage_event_text(from, to, reason) {
                self.append_event(&event);
            }
        }
        Ok(())
    }

    /// 写一条对话并广播「对话已更新」。
    ///
    /// 所有落 `chat.jsonl` 的路径都必须走这里：漏掉广播的话，后台阶段写进去的
    /// 消息在界面上不会自己出现，要等用户下次发消息才被顺带读出来。
    /// 写失败只告警，不阻断主流程（对话记录不是调度依据）。
    fn append_chat(&mut self, message: ChatMessage) {
        if let Err(err) = chat::append(&self.ws.chat_path(), &message) {
            self.reporter.warn(&format!("写入聊天记录失败：{err}"));
            return;
        }
        self.reporter.chat_changed();
    }

    /// 写入一条应用事件。失败只告警，不阻断主流程。
    fn append_event(&mut self, text: &str) {
        self.append_chat(ChatMessage::new("event", text));
    }

    /// 带可点击文件的完成/决定通知：以 PM 口吻写进对话流，前端把 `files` 渲染成
    /// 文件名芯片（与文档汇报 `announce_docs` 同一条路径）。
    ///
    /// 不能写成 `event` 行：事件在服务端会被并入角色轨迹步骤（`turns.rs` 只搬文本），
    /// 附件字段带不过去；给用户看的完成消息属于对话流，不是执行轨迹。
    fn append_pm_with_files(&mut self, text: &str, files: Vec<String>) {
        self.append_chat(ChatMessage::with_files("pm", text, files));
    }

    /// 三份文档的内容快照，用来判断 PM 有没有在聊天里改动它们。
    ///
    /// 比 mtime 可靠：同一秒内连续两次写入在部分文件系统上时间戳相同，
    /// 而文档总共才几十 KB，直接比内容没有性能负担。
    fn docs_fingerprint(&self) -> Vec<Vec<u8>> {
        [
            self.ws.requirement_doc(),
            self.ws.acceptance_doc(),
            self.ws.handoff_doc(),
        ]
        .into_iter()
        .map(|path| std::fs::read(path).unwrap_or_default())
        .collect()
    }

    /// 文档齐备后以 PM 口吻汇报，并把三份文档挂成可点击附件。
    ///
    /// `files` 只能由框架拼：模型输出里没有对应字段（`protocol.rs` 不解析文件清单，
    /// 控制接口的请求体也没有 `files`），PM 在正文里写路径只会渲染成一段 Markdown
    /// 文本，变不成按钮。附件目录取自 `docs_relative()`，与 `validate_docs()`
    /// 校验的是同一个位置，老会话的 `docs/iterations/REQ-00x/` 也能自动对上。
    ///
    /// `summary` 为 PM 自己的收尾说明（可为空）：聊天改文档时 PM 的回答已经单独
    /// 发过一条，这里再贴一遍会重复。
    fn announce_docs(&mut self, note: &str, summary: &str) {
        let files = doc_attachment_list(&self.ws.docs_relative());
        let mut text = note.trim().to_string();
        let summary = summary.trim();
        if !summary.is_empty() {
            text.push_str("\n\n");
            text.push_str(summary);
        }
        text.push_str("\n\n点下面的文件名可以直接预览；要改哪里告诉我，没问题就说「可以开发了」。");
        self.append_chat(ChatMessage::with_files("pm", &text, files));
    }

    /// 停止当前长任务并回到讨论态（新语义：没有暂停档，停止即回空闲）。
    ///
    /// `reason` 会同时写进台账（last_error）与事件流，必须写明
    /// 「谁停的、停了什么」，例如「用户停止了开发」「PM 通过控制接口停止了开发」。
    ///
    /// 默认按「出错」记一条手机通知；正常的主动停止走 [`Self::manual_stop`]。
    /// 任务级原因（与单个角色无关）用本方法，写无归属的 `[错误]` 事件。
    fn stop(&mut self, reason: impl Into<String>) -> Result<()> {
        self.finish_stop(None, reason, Some("error"))
    }

    /// 由某个角色的失败触发的停止：错误事件打上角色归属，只进该角色窗口，
    /// 不让「测试执行失败」这类消息混进开发/PM 的轨迹。
    fn stop_agent(&mut self, agent: AgentKind, reason: impl Into<String>) -> Result<()> {
        self.finish_stop(Some(agent.id()), reason, Some("error"))
    }

    /// 停下并按指定类别发通知（`stopped` / `reflection` / `takeover` 等）。
    fn stop_with_kind(&mut self, reason: impl Into<String>, kind: &'static str) -> Result<()> {
        self.finish_stop(None, reason, Some(kind))
    }

    fn finish_stop(
        &mut self,
        agent: Option<&str>,
        reason: impl Into<String>,
        kind: Option<&'static str>,
    ) -> Result<()> {
        let reason = reason.into();
        // 通知里的状态标签要写「停在哪一阶段」：stop_to_chat 之后一律是讨论中，
        // 写出去会让手机端以为任务从没开始跑过。
        let stage = self.state.status.label().to_string();
        if let Some(agent) = agent {
            self.reporter.error_agent(agent, &reason);
        } else {
            self.reporter.error(&reason);
        }
        self.state.stop_to_chat(reason.clone());
        self.save()?;
        if let Some(kind) = kind {
            self.notify(kind, &reason, &stage);
        }
        Ok(())
    }

    /// 写一条手机端通知（交付 / 停止 / 出错 / 反思 / 需要接管）。
    ///
    /// 失败只打日志：通知是旁路能力，不能因为它写不进去就影响任务本身的收尾。
    fn notify(&self, kind: &str, text: &str, status_label: &str) {
        if let Err(err) = crate::notify::emit(
            &self.cfg.base_dir,
            &self.state.task_id,
            &self.state.title,
            kind,
            text,
            status_label,
        ) {
            eprintln!("[通知] 写入失败：{err:#}");
        }
    }

    /// 打回打到上限：停下来让 PM 反思重排（不设次数上限，永远不自动停死）。
    ///
    /// 反思不是「再打回一次」，而是换框架：停下来、压缩 PM 会话、以用户口吻
    /// 追问方向、重写执行清单，再换一个干净的开发会话重试。反思本身由后台任务
    /// 接着跑（要等这条 Runner 收尾、任务锁释放），这里只负责落标记与停。
    /// 每次反思发一条手机通知（`reflection`），避免无限打回空转时用户不知情。
    fn cap_reached(&mut self) -> Result<()> {
        let max = self.state.max_reject_count;
        let used = self.state.begin_cap_reflection();
        // 旧开发会话已经把错误方向记住了，反思后的重试必须从新会话开始。
        self.state.start_new_dev_session();
        self.save()?;
        self.stop_with_kind(
            format!(
                "打回次数已达上限（{max} 次）：已让 PM 停下来反思并重排方案（第 {used} 次），随后换新开发会话再试"
            ),
            "reflection",
        )
    }

    /// 手动停止的收尾：写台账（last_error）+ 调度日志 + 对话事件，且按
    /// `by` 归因——PM 通过控制接口停的开发不能再写成「用户停止了」。
    ///
    /// `by` 来自 agent 取消通道携带的停止来源（"user"/"pm"）；None 时按用户处理。
    /// `target` 是被停止的对象名（「开发」「PM 画原型」等），事件里要写清停的是谁。
    ///
    /// 这里是「谁停了谁」的**唯一权威留痕点**：信号层只发中性受理回执，
    /// 不再发第二条归因事件，避免两条同因事件重复/覆盖，也不把「停止」误标成错误。
    pub fn manual_stop(&mut self, target: &str, detail: &str, by: Option<&str>) -> Result<()> {
        let detail = detail.trim();
        let who = if by == Some("pm") {
            "PM 通过控制接口停止了"
        } else {
            "用户停止了"
        };
        // target 以「PM ...」开头时补一个空格，读起来是「用户停止了 PM 写文档」，
        // 而不是「用户停止了PM 写文档」。
        let sep = if target.starts_with("PM ") { " " } else { "" };
        let text = if detail.is_empty() {
            format!("{who}{sep}{target}")
        } else {
            format!("{who}{sep}{target}：{detail}")
        };
        // 停止是中性动作，不是失败：用 info 而非 error，避免「[错误]」误标。
        let stage = self.state.status.label().to_string();
        self.reporter.info(&text);
        self.state.stop_to_chat(text.clone());
        self.save()?;
        self.append_event(&text);
        self.notify("stopped", &text, &stage);
        Ok(())
    }

    /// 会话实际使用的 agent 配置：CLI 类型以建立会话时的绑定为准，
    /// 模型以会话级覆盖为准，都没有时回落到设置面板的默认值。
    fn agent_cfg(&self, role: Role) -> AgentConfig {
        let (bound, model) = match role {
            Role::Pm => (self.state.pm_cli, self.state.pm_model.as_ref()),
            Role::Dev => (self.state.dev_cli, self.state.dev_model.as_ref()),
            Role::Test => (self.state.test_cli, self.state.test_model.as_ref()),
        };
        session_agent_cfg(&self.cfg, bound, model, role)
    }

    /// 派发开发前按需压缩：token 数超阈值，或上一轮日志过大时压一次。
    ///
    /// 只是保养，不阻断派单：压缩失败记一条警告继续；压缩成功在聊天里留一行。
    /// 会话没建立、或两个指标都没超阈值时直接跳过。
    async fn compact_dev_if_needed(&mut self, stage: &str) {
        let has_session = self
            .state
            .dev_session_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|id| !id.is_empty());
        if !has_session {
            return;
        }
        let token_threshold = self.cfg.config.compact_tokens;
        if token_threshold == 0 {
            return;
        }
        let tokens = self.state.dev_context_tokens.unwrap_or(0);
        let log_bytes = self.ws.latest_dev_log_bytes();
        let over_tokens = tokens >= token_threshold;
        let over_log = log_bytes >= self.cfg.config.compact_log_bytes;
        if !over_tokens && !over_log {
            return;
        }
        let reason = if over_tokens {
            format!("上下文约 {tokens} tokens（阈值 {token_threshold}）")
        } else {
            format!(
                "上一轮开发日志 {} MB（阈值 {} MB）",
                log_bytes / 1024 / 1024,
                self.cfg.config.compact_log_bytes / 1024 / 1024
            )
        };
        self.reporter
            .info_agent("dev", &format!("派发前压缩开发会话：{reason}"));
        // 用 agent 原生命令 `/compact` 在同一个 ACP 会话里压缩，不再另起无头进程。
        let rendered = prompts::RenderedPrompt {
            template: "NATIVE_COMMAND",
            vars: Vec::new(),
            text: "/compact".to_string(),
        };
        match self
            .run_dev(&format!("compact-dev-{stage}"), rendered)
            .await
        {
            Ok(result) if !result.cancelled && result.error.is_none() => {
                let detail = if result.final_text.trim().is_empty() {
                    "完成".to_string()
                } else {
                    protocol::one_line(result.final_text.trim(), 120)
                };
                let text = format!("开发上下文已压缩：{detail}（{reason}）");
                self.reporter.info(&text);
                self.append_event(&text);
                // 压缩后的真实大小要等下一轮 CLI 上报，这里先清掉旧值。
                self.state.dev_context_tokens = None;
                self.state.dev_compacted_at = Some(timestamp());
                let _ = self.save();
            }
            Ok(result) => {
                let why = result.error.unwrap_or_else(|| "已取消".to_string());
                self.reporter
                    .warn_agent("dev", &format!("开发上下文压缩失败，继续派单：{why}"));
            }
            Err(err) => {
                self.reporter
                    .warn_agent("dev", &format!("开发上下文压缩失败，继续派单：{err:#}"));
            }
        }
    }

    fn test_cli(&self) -> CliKind {
        self.agent_cfg(Role::Test).cli_kind(CliKind::Codebuddy)
    }

    async fn run_pm(
        &mut self,
        stage: &str,
        rendered: prompts::RenderedPrompt,
    ) -> Result<AgentRunResult> {
        let sessions = self.sessions.clone().unwrap_or_else(SessionManager::global);
        let brief = self.pm_brief()?;
        let source = if stage == "chat" { "user" } else { "framework" };
        let result = sessions
            .send_turn(
                &self.cfg,
                &self.ws,
                &self.state,
                AgentKind::Pm,
                SendTurnRequest {
                    prompt: rendered.text,
                    source: source.to_string(),
                    stage: stage.to_string(),
                    template: rendered.template.to_string(),
                    vars: rendered.vars,
                    brief,
                    reporter: self.reporter.clone(),
                    cancel: self.cancel.clone(),
                },
            )
            .await?;
        if let Some(id) = result.session_id.clone()
            && self.state.pm_session_id != id
        {
            self.state.pm_session_id = id.clone();
            self.save()?;
            self.reporter
                .info_agent("pm", &format!("PM 会话 ID 已记录：{id}"));
        }
        Ok(result)
    }

    fn pm_brief(&mut self) -> Result<String> {
        let token = self.ensure_control_token()?;
        let base = self.control_base();
        let docs_dir = self.ws.docs_display();
        let control = control_rule(&base, &token, &docs_dir, &self.ws.display_root());
        let skill_brief = self.skill_brief_section(Role::Pm);
        let tests_file = self.ws.tests_display();
        let prototype_dir = self.ws.prototype_display();
        Ok(prompts::render(
            prompts::BRIEF_PM,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &docs_dir),
                ("PROTOTYPE_DIR", &prototype_dir),
                ("TESTS_FILE", &tests_file),
                ("TASK_ID", &self.state.task_id),
                ("CONTROL_URL", &self.control_url),
                ("CONTROL_TOKEN", &token),
                ("CONTROL_RULE", &control),
                ("SKILL_BRIEF", &skill_brief),
            ],
        ))
    }

    fn dev_brief(&mut self) -> Result<String> {
        let signal_token = self.ensure_dev_signal_token()?;
        let base = self.control_base();
        let signal_base = self.signal_base();
        // 后台进程规则只给角色自己的信号令牌（可调 /signal 与 /control/exec），
        // 不能把 PM 的 control.token 写进开发提示词——那会让开发能调全部控制接口。
        let background = background_rule(&format!("{base}/exec"), &signal_token);
        let skill = self.skill_brief_section(Role::Dev);
        Ok(prompts::render(
            prompts::BRIEF_DEV,
            &[
                ("WORK_DIR", &self.ws.code_display()),
                ("TASK_DIR", &self.ws.display_root()),
                ("SIGNAL_BASE", &signal_base),
                ("SIGNAL_TOKEN", &signal_token),
                ("BACKGROUND_RULE", &background),
                ("SKILL_BRIEF", &skill),
            ],
        ))
    }

    fn test_brief(&mut self) -> Result<String> {
        let signal_token = self.ensure_test_signal_token()?;
        let base = self.control_base();
        let signal_base = self.signal_base();
        let background = background_rule(&format!("{base}/exec"), &signal_token);
        let skill = self.skill_brief_section(Role::Test);
        let assign = self.ws.assign_display();
        Ok(prompts::render(
            prompts::BRIEF_TEST,
            &[
                ("WORK_DIR", &self.ws.code_display()),
                ("TASK_DIR", &self.ws.display_root()),
                ("ASSIGN_FILE", &assign),
                ("SIGNAL_BASE", &signal_base),
                ("SIGNAL_TOKEN", &signal_token),
                ("BACKGROUND_RULE", &background),
                ("SKILL_BRIEF", &skill),
            ],
        ))
    }

    async fn run_dev(
        &mut self,
        stage: &str,
        rendered: prompts::RenderedPrompt,
    ) -> Result<AgentRunResult> {
        let _ = TaskState::patch_try(&self.ws.state_path(), |state| {
            state.arm_role_turn(true);
            Ok(())
        });
        let sessions = self.sessions.clone().unwrap_or_else(SessionManager::global);
        let brief = self.dev_brief()?;
        let result = sessions
            .send_turn(
                &self.cfg,
                &self.ws,
                &self.state,
                AgentKind::Dev,
                SendTurnRequest {
                    prompt: rendered.text,
                    source: "framework".to_string(),
                    stage: stage.to_string(),
                    template: rendered.template.to_string(),
                    vars: rendered.vars,
                    brief,
                    reporter: self.reporter.clone(),
                    cancel: self.cancel.clone(),
                },
            )
            .await?;
        if let Some(id) = result.session_id.clone()
            && self.state.dev_session_id.as_deref() != Some(id.as_str())
        {
            self.state.set_dev_session(Some(id.clone()));
            self.reporter
                .info_agent("dev", &format!("开发会话 ID 已记录：{id}"));
            self.save()?;
        }
        Ok(result)
    }

    async fn run_test(
        &mut self,
        stage: &str,
        rendered: prompts::RenderedPrompt,
    ) -> Result<AgentRunResult> {
        let _ = TaskState::patch_try(&self.ws.state_path(), |state| {
            state.arm_role_turn(false);
            Ok(())
        });
        let cli = self.test_cli();
        if self.state.test_cli.is_none() {
            // 首次进测试阶段时把 CLI 绑定下来：之后改设置不影响已在跑的会话。
            self.state.test_cli = Some(cli);
            self.save()?;
        }
        let sessions = self.sessions.clone().unwrap_or_else(SessionManager::global);
        let brief = self.test_brief()?;
        let result = sessions
            .send_turn(
                &self.cfg,
                &self.ws,
                &self.state,
                AgentKind::Test,
                SendTurnRequest {
                    prompt: rendered.text,
                    source: "framework".to_string(),
                    stage: stage.to_string(),
                    template: rendered.template.to_string(),
                    vars: rendered.vars,
                    brief,
                    reporter: self.reporter.clone(),
                    cancel: self.cancel.clone(),
                },
            )
            .await?;
        if let Some(id) = result.session_id.clone()
            && self.state.test_session_id.as_deref() != Some(id.as_str())
        {
            self.state.set_test_session(Some(id.clone()));
            self.reporter
                .info_agent("test", &format!("测试会话 ID 已记录：{id}"));
            self.save()?;
        }
        Ok(result)
    }

    /// 给开发/测试发一轮框架指令（防遗忘提醒、报告缺失提醒、中途调整等）。
    /// 不改阶段状态，只登记 job 让 UI 的停止键够得着；返回结果后由调用方决定后续。
    pub async fn send_framework_role_prompt(
        &mut self,
        kind: AgentKind,
        stage: &str,
        rendered: prompts::RenderedPrompt,
    ) -> Result<AgentRunResult> {
        let (label, job_kind) = match kind {
            AgentKind::Dev => ("dev", "dev-remind"),
            AgentKind::Test => ("test", "test-remind"),
            AgentKind::Pm => ("pm", "pm-remind"),
        };
        self.state.begin_job(job_kind, label);
        let _ = self.save();
        let result = match kind {
            AgentKind::Dev => self.run_dev(stage, rendered).await,
            AgentKind::Test => self.run_test(stage, rendered).await,
            AgentKind::Pm => self.run_pm(stage, rendered).await,
        };
        self.state.end_job();
        let _ = self.save();
        result
    }

    /// 框架给 PM 的一轮通知（不当作聊天用户消息落 chat.jsonl，只写 PM 回复）。
    /// 调用方的 Runner 应处于 chat_mode，避免覆盖外部控制接口刚写的状态。
    pub async fn signal_notice_pm(&mut self, rendered: prompts::RenderedPrompt) -> Result<()> {
        let result = self.run_pm("signal-notice", rendered).await?;
        if result.cancelled {
            self.manual_stop("PM 信号响应", "", result.cancelled_by.as_deref())?;
            return Ok(());
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        let reply = result.final_text.trim();
        if !reply.is_empty() {
            self.append_chat(ChatMessage::new("pm", reply));
        }
        Ok(())
    }

    // ---------------- 聊天 ----------------

    /// 与 PM 聊一轮：落盘用户消息、调用 PM、落盘回复，返回回复文本。
    ///
    /// `images` 是已落盘的图片相对路径（`input/images/...`），随消息一起存档；
    /// PM 拿到的不是图片字节而是路径清单，由它自己的 `read` 工具去读。
    pub async fn chat(&mut self, message: &str, images: &[String]) -> Result<String> {
        self.chat_inner(message, images, false, true, false, false)
            .await
    }

    /// 框架代用户发的一轮追问（打回上限后的「停下来反思」）。
    ///
    /// 对 PM 与界面都按用户消息处理，只有 `chat.jsonl` 里多一个 `injected`
    /// 标记：它不算需求补充，不能进 `input/REQUIREMENT.md`。
    pub async fn chat_injected(&mut self, message: &str) -> Result<String> {
        self.chat_inner(message, &[], false, true, false, true)
            .await
    }

    /// 执行中的只读聊天：不修改任务状态，也不写工作区文件。
    pub async fn chat_readonly(&mut self, message: &str, images: &[String]) -> Result<String> {
        self.chat_inner(message, images, true, true, false, false)
            .await
    }

    /// 重试最后一条没有拿到 PM 回复的用户消息，不重复写入用户原话。
    ///
    /// 只有讨论与交付两档允许重试：执行阶段没有「半截子 PM 回复」可补。
    pub async fn retry_last_chat(&mut self) -> Result<String> {
        if !self.state.status.resume_by_chat() {
            bail!("当前阶段没有需要重试的 PM 回复");
        }
        let messages = chat::load(&self.ws.chat_path());
        let Some(pending) = chat::last_pending_user(&messages).cloned() else {
            bail!("没有待重试的用户消息");
        };
        // 图片路径从聊天记录里带回来：重试要重放同一轮（含图），不能丢附件。
        self.chat_inner(&pending.text, &pending.images, false, false, true, false)
            .await
    }

    async fn chat_inner(
        &mut self,
        message: &str,
        images: &[String],
        readonly: bool,
        append_user: bool,
        _retried: bool,
        injected: bool,
    ) -> Result<String> {
        let message = message.trim();
        // 只发图不打字是合法的一条消息；文字和图片都空才算空。
        if message.is_empty() && images.is_empty() {
            bail!("消息内容为空");
        }
        if self.state.status.is_busy() && !readonly {
            bail!("当前任务正在执行，暂不能聊天");
        }
        // 聊天前后比对文档内容：PM 被允许在讨论阶段自己改 `docs/` 下的文件
        // （改文案、补边界条件），改完必须再挂一次附件，否则用户不知道改了什么、
        // 也没地方点开看。只读聊天不写文件，不用取快照。
        let docs_before = if readonly {
            None
        } else {
            Some(self.docs_fingerprint())
        };

        let path = self.ws.chat_path();
        if append_user {
            let mut stored = ChatMessage::with_images("user", message, images.to_vec());
            stored.injected = injected;
            chat::append(&path, &stored)?;
            // 用户消息也要广播：前端发完消息会立刻读一次，但那次可能赶在落盘之前。
            self.reporter.chat_changed();
            if self.state.title.trim() == crate::state::DEFAULT_TITLE {
                // 首条消息可能是纯图片：`first_user_text` 跳过空正文，此时用备用标题。
                let first = chat::first_user_text(&path).unwrap_or_else(|| message.to_string());
                let title = if first.trim().is_empty() {
                    if images.is_empty() {
                        crate::state::DEFAULT_TITLE.to_string()
                    } else {
                        "图片需求".to_string()
                    }
                } else {
                    crate::state::title_from_message(&first)
                };
                if title != crate::state::DEFAULT_TITLE {
                    self.state.set_title(title);
                    self.save()?;
                }
            }
        }

        // 给模型的消息正文：用户原话 + 附件清单（只给路径，让 PM 自己 read）。
        let mut probe = ChatMessage::new("user", message);
        probe.images = images.to_vec();
        let message_for_model = probe.render_for_model();
        let message_for_model = message_for_model.as_str();

        // 用户消息原样发给 ACP 会话：不包裹任何固定提示词、不拼历史/状态块。
        // 唯一例外是刚换过 PM agent（会话记忆丢失），那一次把旧聊天记录作为回放发一次。
        let rendered = if self.state.pm_full_replay {
            self.state.pm_full_replay = false;
            let messages = chat::load(&path);
            let history = chat::transcript(&messages, usize::MAX);
            self.reporter.info_agent(
                "pm",
                &format!(
                    "已切换 PM agent：本次回放全部聊天记录（{} 条消息）",
                    messages
                        .iter()
                        .filter(|msg| msg.role != "event" && msg.role != "report")
                        .count()
                ),
            );
            prompts::render_meta(
                "history_replay",
                prompts::HISTORY_REPLAY,
                &[("HISTORY", &history), ("MESSAGE", message_for_model)],
            )
        } else {
            prompts::RenderedPrompt {
                template: "USER_MESSAGE",
                vars: Vec::new(),
                text: message_for_model.to_string(),
            }
        };

        let result = match self.run_pm("chat", rendered).await {
            Ok(result) => result,
            Err(err) => {
                if readonly {
                    bail!("PM 调用失败：{err}");
                }
                self.stop_agent(AgentKind::Pm, format!("PM 回复失败，已停下：{err:#}"))?;
                return Ok("PM 回复失败，已停下。".to_string());
            }
        };
        if result.cancelled {
            if !readonly {
                // 聊天被停：按取消通道里的来源归因，并写清停的是 PM 这一轮。
                self.manual_stop("PM 这一轮回复", "", result.cancelled_by.as_deref())?;
            } else {
                // 只读聊天不改任务状态，但也要把「谁停了 PM 这一轮」留进对话。
                let who = if result.cancelled_by.as_deref() == Some("pm") {
                    "PM 通过控制接口停止了"
                } else {
                    "用户停止了"
                };
                self.append_event(&format!("{who} PM 这一轮回复"));
            }
            bail!("PM 回复被停止");
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        let reply = result.final_text.trim().to_string();
        if reply.is_empty() {
            match result
                .error
                .as_deref()
                .map(str::trim)
                .filter(|e| !e.is_empty())
            {
                Some(err) => bail!("PM 没有返回内容：{err}"),
                None => bail!("PM 没有返回内容"),
            }
        }
        chat::append(&path, &ChatMessage::new("pm", &reply))?;
        self.reporter.chat_changed();

        // 只读聊天不写 state.json：后台任务可能正在改它，避免旧快照覆盖新状态。
        if !readonly {
            self.state.updated_at = timestamp();
            self.save()?;
        }

        // 文档被改过就再挂一次附件。PM 的说明已经在上面那条回复里说过了，
        // 这里只用一句话点明「当前版本」，不重复正文。
        if let Some(before) = docs_before
            && before != self.docs_fingerprint()
        {
            let validation = self.ws.validate_docs();
            if validation.ok {
                self.state.artifacts.requirement_doc =
                    Some(self.ws.requirement_doc().display().to_string());
                self.state.artifacts.acceptance_doc =
                    Some(self.ws.acceptance_doc().display().to_string());
                self.state.artifacts.handoff_doc =
                    Some(self.ws.handoff_doc().display().to_string());
                self.save()?;
                self.reporter.info_agent("pm", "PM 已通过聊天更新文档");
                self.announce_docs("文档已按刚才的讨论更新。", "");
            } else {
                // 改坏了不阻断聊天：正文已经发出去了，这里只提示用户别急着开发。
                let reason = validation.describe();
                self.reporter
                    .warn_agent("pm", &format!("PM 更新了文档，但校验未通过：{reason}"));
                self.append_event(&format!(
                    "文档已修改，但校验未通过：{reason}。先别急着开发，让 PM 补完再继续。"
                ));
            }
        }
        Ok(reply)
    }

    /// 控制接口前缀（含任务 ID），与聊天提示词里的 `{{BASE}}` 一致。
    fn control_base(&self) -> String {
        format!(
            "{}/api/tasks/{}/control",
            self.control_url.trim_end_matches('/'),
            self.state.task_id
        )
    }

    /// 取控制令牌；台账里没有就现建一份（与聊天轮次同一套逻辑）。
    fn ensure_control_token(&mut self) -> Result<String> {
        if self.state.control_token.trim().is_empty() {
            self.state.control_token = self.ws.ensure_control_token()?;
        }
        Ok(self.state.control_token.clone())
    }

    fn ensure_dev_signal_token(&mut self) -> Result<String> {
        if self.state.dev_control_token.trim().is_empty() {
            self.state.dev_control_token = self.ws.ensure_dev_control_token()?;
        }
        Ok(self.state.dev_control_token.clone())
    }

    fn ensure_test_signal_token(&mut self) -> Result<String> {
        if self.state.test_control_token.trim().is_empty() {
            self.state.test_control_token = self.ws.ensure_test_control_token()?;
        }
        Ok(self.state.test_control_token.clone())
    }

    fn signal_base(&self) -> String {
        format!(
            "{}/api/tasks/{}/signal",
            self.control_url.trim_end_matches('/'),
            self.state.task_id
        )
    }

    /// 执行清单的轻量片段（本轮范围 / 检查范围 / 聊天提醒）：只填当前步信息，
    /// 不带控制接口命令。没有进行中的清单时返回空串。
    fn plan_fragment(&self, template: &str) -> String {
        let Some(plan) = self.state.plan.as_ref().filter(|plan| plan.is_active()) else {
            return String::new();
        };
        let Some(step) = plan.current() else {
            return String::new();
        };
        let (done, total) = plan.progress();
        let acceptance = step
            .acceptance
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or("任务书里的验收条目");
        let evidence = plan
            .steps
            .iter()
            .rev()
            .find(|item| item.status == StepStatus::Done)
            .map(|item| item.evidence.join("、"))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "（还没有已完成的步骤）".to_string());
        let step_id = step.id.to_string();
        prompts::render(
            template,
            &[
                ("STEP_ID", &step_id),
                ("STEP_TOTAL", &total.to_string()),
                ("STEP_TITLE", step.title.trim()),
                ("STEP_AC", acceptance),
                ("STEP_EVIDENCE", &evidence),
                ("PLAN_DONE", &done.to_string()),
                ("PLAN_TOTAL", &total.to_string()),
            ],
        )
    }

    fn step_brief_text(&self) -> String {
        self.plan_fragment(prompts::STEP_BRIEF)
    }

    fn review_step_scope_text(&self) -> String {
        self.plan_fragment(prompts::REVIEW_STEP_SCOPE)
    }

    /// 渲染执行清单片段：清单表 + 当前步 + 标记完成/改清单的调用方式。
    ///
    /// 没有进行中的清单时返回空串，调用方把 `{{PLAN_BLOCK}}` 替换成空即可。
    fn plan_block(&mut self) -> Result<String> {
        let Some(plan) = self.state.plan.clone().filter(PlanState::is_active) else {
            return Ok(String::new());
        };
        let token = self.ensure_control_token()?;
        let base = self.control_base();
        let (done, total) = plan.progress();
        let current = plan.current();
        let last_done = plan
            .steps
            .iter()
            .rev()
            .find(|step| step.status == StepStatus::Done);

        let mut table = String::from("| # | 步骤 | 验收 | 状态 |\n|---|---|---|---|\n");
        for step in &plan.steps {
            table.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                step.id,
                step.title.replace('|', "\\|"),
                step.acceptance.as_deref().unwrap_or("—"),
                step.status.label()
            ));
        }
        let (step_id, step_title, step_ac) = current
            .map(|step| {
                (
                    step.id.to_string(),
                    step.title.clone(),
                    step.acceptance
                        .clone()
                        .filter(|text| !text.trim().is_empty())
                        .unwrap_or_else(|| "（未绑定 AC）".to_string()),
                )
            })
            .unwrap_or_else(|| {
                (
                    "—".to_string(),
                    "（清单已全部完成）".to_string(),
                    "—".to_string(),
                )
            });
        let evidence = last_done
            .map(|step| step.evidence.join("、"))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "（还没有已完成的步骤）".to_string());

        Ok(prompts::render(
            prompts::PLAN_BLOCK,
            &[
                ("BASE", &base),
                ("TOKEN", &token),
                ("PLAN_TABLE", &table),
                ("PLAN_DONE", &done.to_string()),
                ("PLAN_TOTAL", &total.to_string()),
                ("STEP_ID", &step_id),
                ("STEP_TITLE", &step_title),
                ("STEP_AC", &step_ac),
                ("STEP_EVIDENCE", &evidence),
            ],
        ))
    }

    /// 目标追问：让 PM 对照目标核对真实成果，决定「达成」还是「继续安排」。
    ///
    /// 返回 true 表示 PM 宣告达成（回复末行为 `GOAL: DONE`）。标记行会从写进
    /// 聊天的正文里剥掉——它是框架与 PM 之间的协议，用户只该看到成果汇报。
    ///
    /// 本方法不推进状态机：结束目标由调用方按返回值与 `last_error` 决定，
    /// 因为它同时还要处理「PM 派了活 → 等任务跑完再问」的分流。
    pub async fn goal_check(&mut self) -> Result<bool> {
        let goal = self
            .state
            .goal
            .as_ref()
            .map(|goal| goal.text.trim().to_string())
            .unwrap_or_default();
        if goal.is_empty() {
            bail!("目标为空，无法追问");
        }
        // 聊天记录与分析结果都来自磁盘：目标可能已经跨了十几个任务，不能靠会话记忆。
        let history = chat::transcript(&chat::load(&self.ws.chat_path()), 24);
        let recent = self.ws.recent_timeline(12);
        // 目标 + 清单同时存在时，清单表与「只推进当前步」的规则一并注入。
        let plan_block = self.plan_block()?;
        let rendered = prompts::render_meta(
            "pm_goal_check",
            prompts::PM_GOAL_CHECK,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("GOAL", &goal),
                ("PLAN_BLOCK", &plan_block),
                ("RECENT", &recent),
                ("HISTORY", &history),
            ],
        );

        self.state.begin_job("goal", "pm");
        self.save()?;
        let result = self.run_pm("goal-check", rendered).await;
        self.state.end_job();
        self.save()?;

        let result = result.context("调用 PM 核对目标失败")?;
        if result.cancelled {
            // 停止不是达成：归因写进台账，调用方按 last_error 结束目标。
            self.manual_stop("PM 目标核对", "", result.cancelled_by.as_deref())?;
            return Ok(false);
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        let reply = result.final_text.trim().to_string();
        if reply.is_empty() {
            self.reporter.warn_agent("pm", "PM 目标核对没有返回内容");
            return Ok(false);
        }
        // 达成事件由调用方统一写（它还要落 `goal.status`），这里只解析不重复记
        // 时间线，否则一次达成会出现两条一模一样的「目标已达成」。
        let done = protocol::goal_done(&reply);
        let visible = protocol::strip_goal_marker(&reply);
        if !visible.trim().is_empty() {
            self.append_chat(ChatMessage::new("pm", &visible));
        }
        Ok(done)
    }

    /// 执行清单追问：没有目标模式时，框架按清单提醒 PM 推进当前步。
    ///
    /// 与目标追问共用同一套 PM 串行与聊天锁。清单的完成状态由 PM 调
    /// `/control/steps/{id}` 落盘，这里只负责把「当前第几步、要带什么证据」说清楚；
    /// 清单是否结束由调用方重读磁盘判断。
    pub async fn plan_check(&mut self) -> Result<()> {
        if !self.state.plan_active() {
            bail!("没有进行中的执行清单");
        }
        let plan_block = self.plan_block()?;
        if plan_block.trim().is_empty() {
            bail!("执行清单为空");
        }
        let history = chat::transcript(&chat::load(&self.ws.chat_path()), 24);
        let recent = self.ws.recent_timeline(12);
        let rendered = prompts::render_meta(
            "pm_plan_check",
            prompts::PM_PLAN_CHECK,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("PLAN_BLOCK", &plan_block),
                ("RECENT", &recent),
                ("HISTORY", &history),
            ],
        );

        self.state.begin_job("plan-check", "pm");
        self.save()?;
        let result = self.run_pm("plan-check", rendered).await;
        self.state.end_job();
        self.save()?;

        let result = result.context("调用 PM 核对执行清单失败")?;
        if result.cancelled {
            // 停止不是完成：归因写进台账，清单保持进行中，等用户再发话。
            self.manual_stop("PM 执行清单核对", "", result.cancelled_by.as_deref())?;
            return Ok(());
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        let reply = result.final_text.trim().to_string();
        if reply.is_empty() {
            self.reporter
                .warn_agent("pm", "PM 执行清单核对没有返回内容");
            return Ok(());
        }
        self.append_chat(ChatMessage::new("pm", &reply));
        Ok(())
    }

    // ---------------- 阶段 ----------------

    /// 阶段一：PM 产出三份文档。`goal` 是 PM 派发时写下的范围，空则按用户最新要求。
    pub async fn generate_docs(&mut self, goal: &str) -> Result<()> {
        self.set_status(StageStatus::DocsGenerating, "开始产出需求文档")?;
        self.state.begin_job("docs", "pm");
        self.save()?;
        self.reporter.stage("阶段 1/3：PM 产出文档");

        let goal = goal.trim();
        let goal_block = if goal.is_empty() {
            "（本次未单独指定范围：按 `input/REQUIREMENT.md` 与用户最新要求判断）"
        } else {
            goal
        };
        let retries = self.cfg.config.artifact_retry;
        let mut last_reason = String::new();
        for attempt in 0..=retries {
            let mut rendered = prompts::render_meta(
                "pm_docs",
                prompts::PM_DOCS,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("DOCS_DIR", &self.ws.docs_display()),
                    ("TESTS_FILE", &self.ws.tests_display()),
                    ("GOAL", goal_block),
                ],
            );
            if attempt > 0 {
                rendered.push_str(&format!(
                    "\n\n{}",
                    prompts::render(prompts::RETRY_DOCS, &[("REASON", &last_reason)])
                ));
            }

            let result = match self
                .run_pm(&format!("docs-{}", attempt + 1), rendered)
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(AgentKind::Pm, format!("PM 写文档失败，已停下：{err:#}"))?;
                    return Ok(());
                }
            };
            if result.cancelled {
                self.manual_stop("PM 写文档", "", result.cancelled_by.as_deref())?;
                return Ok(());
            }
            if let Some(err) = &result.error {
                self.reporter.warn_agent("pm", err);
            }

            let validation = self.ws.validate_docs();
            let tests = self.ws.validate_tests();
            if validation.ok && (!tests.exists || tests.ok) {
                self.reporter.info_agent("pm", &validation.describe());
                if tests.exists {
                    self.reporter.info_agent("pm", &tests.describe());
                }
                self.state.artifacts.requirement_doc =
                    Some(self.ws.requirement_doc().display().to_string());
                self.state.artifacts.acceptance_doc =
                    Some(self.ws.acceptance_doc().display().to_string());
                self.state.artifacts.handoff_doc =
                    Some(self.ws.handoff_doc().display().to_string());
                if self.ws.tests_path().is_file() {
                    self.state.artifacts.tests_doc =
                        Some(self.ws.tests_path().display().to_string());
                }
                self.state.end_job();
                self.save()?;
                // 把 PM 的收尾说明（「三份文档已写入 docs/…」）连同三份附件
                // 一起给用户：只靠 finish_plan 那条裸事件，用户既看不到按钮，
                // 也不知道文档落在哪。
                let summary = docs_summary(&result.final_text);
                self.announce_docs("三份文档已经写好了。", &summary);
                return Ok(());
            }

            last_reason = if validation.ok {
                tests.describe()
            } else {
                validation.describe()
            };
            self.reporter
                .warn_agent("pm", &format!("文档校验未通过：{last_reason}"));
            if attempt == retries {
                break;
            }
            self.reporter.info_agent("pm", "向 PM 补发一次更明确的指令");
        }

        self.state.end_job();
        self.stop_agent(
            AgentKind::Pm,
            format!("文档产出失败（已重试 {retries} 次），可让 PM 重试：{last_reason}"),
        )?;
        Ok(())
    }

    /// 阶段一·五：PM 产出原型图，供用户审核。返回 false 表示已停止。
    /// `goal` 是 PM 派发时写下的页面范围，空则按需求文档与用户最新要求。
    async fn generate_prototype(&mut self, goal: &str, dir: &std::path::Path) -> Result<bool> {
        self.set_status(StageStatus::Prototyping, "开始产出原型图")?;
        self.state.begin_job("prototype", "pm");
        self.save()?;
        self.reporter.stage("阶段 1.5/3：PM 产出原型图");

        // 本轮独占一个功能目录：`docs/prototype/<yyyyMMdd>-<功能名>`，历史原型不会被覆盖。
        std::fs::create_dir_all(dir).ok();
        let dir_display = display_forward(dir);
        self.reporter.info(&format!("本次原型目录：{dir_display}"));

        let goal = goal.trim();
        let goal_block = if goal.is_empty() {
            "（本次未单独指定范围：按需求文档与用户最新要求自行拆分页面）"
        } else {
            goal
        };
        let retries = self.cfg.config.artifact_retry;
        let mut last_reason = String::new();
        let mut validated = false;
        for attempt in 0..=retries {
            let mut rendered = prompts::render_meta(
                "pm_prototype",
                prompts::PM_PROTOTYPE,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("DOCS_DIR", &self.ws.docs_display()),
                    ("PROTOTYPE_DIR", &dir_display),
                    ("GOAL", goal_block),
                ],
            );
            if attempt > 0 {
                rendered.push_str(&format!(
                    "\n\n{}",
                    prompts::render(prompts::RETRY_PROTOTYPE, &[("REASON", &last_reason)])
                ));
            }

            let result = match self
                .run_pm(&format!("prototype-{}", attempt + 1), rendered)
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(AgentKind::Pm, format!("PM 画原型失败，已停下：{err:#}"))?;
                    return Ok(false);
                }
            };
            if result.cancelled {
                self.manual_stop("PM 画原型", "", result.cancelled_by.as_deref())?;
                return Ok(false);
            }
            if let Some(err) = &result.error {
                self.reporter.warn_agent("pm", err);
            }
            if !has_marker(&result.final_text, "PROTOTYPE: DONE") {
                self.reporter.warn_agent(
                    "pm",
                    "PM 未输出 `PROTOTYPE: DONE` 标记（不阻断，以文件为准）",
                );
            }

            // 旧布局目录（`.ai-team/task-*/prototype/`）维持宽松判定：那时还没有交接包。
            let validation = if dir.starts_with(self.ws.prototype_dir()) {
                self.ws.validate_prototype_pack_in(dir)
            } else {
                self.ws.validate_prototype_pack()
            };
            if validation.ok {
                self.reporter.info_agent("pm", &validation.describe());
                self.record_prototype_artifacts(dir);
                validated = true;
                break;
            }
            last_reason = validation.describe();
            self.reporter
                .warn_agent("pm", &format!("原型交接包校验未通过：{last_reason}"));
            if attempt == retries {
                break;
            }
            self.reporter.info_agent("pm", "向 PM 补发一次更明确的指令");
        }

        self.state.end_job();
        if !validated {
            self.stop_agent(AgentKind::Pm, format!(
                "原型交接包产出失败（已重试 {retries} 次），可重新派发：{dir_display}；原因：{last_reason}"
            ))?;
            return Ok(false);
        }
        self.save()?;
        self.reporter
            .info_agent("pm", &format!("原型已产出：{dir_display}"));
        Ok(true)
    }

    /// 校验通过后把原型入口、设计说明、令牌路径记入台账（存在才记，兼容旧产物）。
    /// 路径统一用正斜杠拼接：`PathBuf::join` 出来的反斜杠会和展示路径混在一起，
    /// 前端拿去做相对路径换算、接口校验都会踩坑。
    fn record_prototype_artifacts(&mut self, dir: &std::path::Path) {
        let display = display_forward(dir);
        self.state.artifacts.prototype_dir = Some(self.ws.project_relative(dir));
        if let Some(entry) = self.ws.prototype_entry_in(dir) {
            self.state.artifacts.prototype_entry = Some(format!("{display}/{entry}"));
        }
        if dir.join("DESIGN.md").is_file() {
            self.state.artifacts.design_spec = Some(format!("{display}/DESIGN.md"));
        }
        if dir.join("tokens.css").is_file() {
            self.state.artifacts.design_tokens = Some(format!("{display}/tokens.css"));
        }
    }

    /// 只画原型（`/control/prototype`）：画完就停，交用户审核，不进入开发。
    ///
    /// `feature` 是本次原型改的功能名（PM 派发时给出）：每轮独占
    /// `docs/prototype/<yyyyMMdd>-<功能名>/` 目录，历史原型原样保留。
    /// 没给功能名时退回原型根目录（旧行为）。
    pub async fn run_prototype(&mut self, goal: &str, feature: &str) -> Result<()> {
        self.sync_requirement_from_chat()?;
        let dir = if feature.trim().is_empty() {
            // 没给功能名：退回旧行为（新位置优先，其次旧布局目录）。
            self.ws.prototype_root()
        } else {
            self.ws.new_prototype_dir(feature)
        };
        if !self.generate_prototype(goal, &dir).await? {
            return Ok(());
        }
        self.finish_prototype(&dir)
    }

    /// 原型画完后的收尾：回到讨论态，等人审核，**不自动进开发**。
    fn finish_prototype(&mut self, dir: &std::path::Path) -> Result<()> {
        self.sync_flags_from_disk();
        self.set_status(StageStatus::Chatting, "原型已就绪，等待用户审核")?;
        let dir_label = self.ws.project_relative(dir);
        let files = self.ws.prototype_files_in(dir);
        let text = if files.is_empty() {
            format!("原型已生成，但没找到可预览的 HTML：`{dir_label}`。")
        } else if self.state.goal_active() {
            format!(
                "原型已生成，本次产出在 `{dir_label}`（历次原型各自独立成目录，互不覆盖），继续推进目标。点下面的文件名直接用浏览器打开；其中 `DESIGN.md` 是交给开发的规格说明。"
            )
        } else {
            format!(
                "原型已生成，本次产出在 `{dir_label}`（历次原型各自独立成目录，互不覆盖）。点下面的文件名直接用浏览器打开（地址是 `/api/file/<项目绝对路径>`，不含会话 ID）；其中 `DESIGN.md` 是交给开发的规格说明；确认后告诉 PM「可以开发了」；要改就直接说哪里不对。"
            )
        };
        self.append_pm_with_files(&text, files);
        if self.state.goal_active() {
            self.reporter
                .info_agent("pm", "原型已就绪，目标模式继续推进");
        } else {
            self.reporter
                .info_agent("pm", "原型已就绪，等待用户审核（未启动开发）。");
        }
        Ok(())
    }

    /// 生成项目说明书：PM 通读项目目录，在项目根写出 `AGENTS.md`。
    ///
    /// 这是旁路动作：完成后回到进入前的阶段，既不推进也不打断主流程。
    pub async fn run_context(&mut self) -> Result<()> {
        // 说明书是旁路动作，记住进入前的阶段，写完好原路返回。
        let before = if self.state.status == StageStatus::ContextGenerating {
            self.state.context_prev.unwrap_or(StageStatus::Chatting)
        } else if self.state.status.is_busy() {
            StageStatus::Chatting
        } else {
            self.state.status
        };
        self.state.context_prev = Some(before);

        self.set_status(StageStatus::ContextGenerating, "开始生成项目说明书")?;
        self.state.begin_job("context", "pm");
        self.save()?;
        self.reporter.stage("项目说明书：PM 通读项目");

        let code_dir = self.ws.code_dir();
        if !code_dir.is_dir() {
            self.state.end_job();
            self.stop(format!("项目目录不存在：{}", self.ws.code_display()))?;
            return Ok(());
        }

        // 已有说明书时要求增量合并，避免把人工写的结论冲掉。
        let target = self.ws.agents_md_path();
        let existing_rule = if crate::workspace::file_is_non_empty(&target, 1) {
            let bytes = std::fs::metadata(&target)
                .map(|meta| meta.len())
                .unwrap_or(0);
            let bytes = bytes.to_string();
            prompts::render(prompts::CONTEXT_EXISTING_MERGE, &[("BYTES", &bytes)])
        } else {
            prompts::CONTEXT_EXISTING_CREATE.to_string()
        };

        let retries = self.cfg.config.artifact_retry;
        let mut last_reason = String::new();
        for attempt in 0..=retries {
            let mut rendered = prompts::render_meta(
                "pm_context",
                prompts::PM_CONTEXT,
                &[
                    ("WORK_DIR", &self.ws.code_display()),
                    ("AGENTS_FILE", &self.ws.agents_md_display()),
                    ("EXISTING_RULE", &existing_rule),
                ],
            );
            if attempt > 0 {
                rendered.push_str(&format!(
                    "\n\n{}",
                    prompts::render(prompts::RETRY_CONTEXT, &[("REASON", &last_reason)])
                ));
            }

            let result = match self
                .run_pm(&format!("context-{}", attempt + 1), rendered)
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(AgentKind::Pm, format!("PM 生成说明书失败，已停下：{err:#}"))?;
                    return Ok(());
                }
            };
            if result.cancelled {
                self.manual_stop("PM 生成说明书", "", result.cancelled_by.as_deref())?;
                return Ok(());
            }
            if let Some(err) = &result.error {
                self.reporter.warn_agent("pm", err);
            }
            if !protocol::has_marker(&result.final_text, "AGENTS: DONE") {
                self.reporter
                    .warn_agent("pm", "PM 未输出 `AGENTS: DONE` 标记（不阻断，以文件为准）");
            }

            let validation = self.ws.validate_agents_md();
            if validation.ok {
                let back = self.state.context_prev.take().unwrap_or(before);
                self.state.end_job();
                self.set_status(back, "项目说明书已生成")?;
                self.append_event(&format!(
                    "项目说明书已生成：`{}`（{} 字节，{} 个章节）。",
                    validation.path, validation.bytes, validation.sections
                ));
                self.reporter.info_agent("pm", &validation.describe());
                return Ok(());
            }

            last_reason = validation.describe();
            self.reporter
                .warn_agent("pm", &format!("说明书校验未通过：{last_reason}"));
            if attempt < retries {
                self.reporter.info_agent("pm", "向 PM 补发一次更明确的指令");
            }
        }

        self.state.end_job();
        self.stop_agent(
            AgentKind::Pm,
            format!("项目说明书生成失败（已重试 {retries} 次），可重试：{last_reason}"),
        )?;
        Ok(())
    }

    /// 阶段二：开发首次实现。返回 false 表示已停止。
    async fn dev_phase(&mut self) -> Result<bool> {
        // 上一轮上下文太大就先压一次；失败只警告，不阻断本轮。
        self.compact_dev_if_needed("compact-dev-auto").await;
        self.set_status(StageStatus::DevRunning, "开发开始实现")?;
        self.state.begin_job("dev", "dev");
        self.save()?;
        self.reporter.stage("阶段 2/3：开发实现");

        let signal_token = self.ensure_dev_signal_token()?;
        let background = background_rule(&self.exec_base(), &signal_token);
        // 关键约束直接进提示词：开发实测不会认真读任务书，硬约束藏在 ASSIGN 里等于没写。
        let hard_rules = self
            .ws
            .assign_hard_rules()
            .unwrap_or_else(|| "（任务书未写硬约束）".to_string());
        // 每次拉起开发都新开一份编号报告：开发不写，本轮就没有完成证据。
        let report_round = self.ws.next_dev_report_round();
        let report_file = self.ws.dev_report_display(report_round);
        self.state.dev_expected_report = Some(self.ws.dev_report_relative(report_round));
        // 清单派单：把当前步标成「进行中」并记下开发轮次，报告就能归到这一步。
        if let Some(step) = self.state.dev_step {
            if let Err(err) = self.state.begin_step(step, report_round) {
                self.reporter
                    .warn_agent("dev", &format!("执行清单绑定失败（本轮照常执行）：{err:#}"));
                self.state.clear_dev_step();
            }
            self.save()?;
        }
        let rendered = prompts::render_meta(
            "dev_implement",
            prompts::DEV_IMPLEMENT,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("ASSIGN_FILE", &self.ws.assign_display()),
                ("REPORT_FILE", &report_file),
                ("HARD_RULES", &hard_rules),
                ("STEP_BRIEF", &self.step_brief_text()),
                ("BACKGROUND_RULE", &background),
            ],
        );
        // 派过几次活就用第几份日志，别让第二轮的提示词覆盖第一轮。
        let round = self.ws.assign_round().max(1);
        let result = match self.run_dev(&format!("dev-{round}"), rendered).await {
            Ok(result) => result,
            Err(err) => {
                self.state.end_job();
                self.stop_agent(AgentKind::Dev, format!("开发启动失败，已停下：{err:#}"))?;
                return Ok(false);
            }
        };
        if let Some(id) = &result.session_id {
            self.state.set_dev_session(Some(id.clone()));
            self.reporter
                .info_agent("dev", &format!("开发会话 ID 已记录：{id}"));
        }
        // 记下 CLI 自报的上下文大小，下一个派发点据此决定要不要压缩。
        if let Some(tokens) = result.usage.context_tokens {
            self.state.dev_context_tokens = Some(tokens);
        }
        if result.usage.compacted {
            self.reporter
                .info_agent("dev", "开发会话在本轮内被 CLI 自动压缩过（上下文已收缩）");
        }
        if result.cancelled {
            // PM 通过 /control/stop 停开发时，来源随取消通道送到这里，
            // 写成「PM 通过控制接口停止了开发」而不是「用户停止了开发」。
            // PM 主动叫停意味着这次开发的方向不可信，弃用这个开发会话；
            // 用户手动暂停只是停下当前 turn，会话与上下文保留，接着发消息
            // 或下一轮继续时仍续用同一会话，不新建、不重发角色规则。
            if cancel_discards_session(result.cancelled_by.as_deref()) {
                self.state.start_new_dev_session();
            }
            self.manual_stop("开发", "", result.cancelled_by.as_deref())?;
            return Ok(false);
        }
        self.reporter.info_agent(
            "dev",
            &format!(
                "开发用时 {:.0} 秒，事件 {} 条",
                result.duration.as_secs_f64(),
                result.event_count
            ),
        );
        if let Some(err) = &result.error {
            // 输出被截断（length）说明会话的上下文/输出预算已经耗尽，续用只会再来一次：
            // 直接弃用该会话，下次派单从全新上下文开始。
            let hint = if is_output_truncated(err) {
                self.state.start_new_dev_session();
                "；已弃用当前开发会话，下次派单从新会话开始"
            } else {
                ""
            };
            self.state.end_job();
            self.stop_agent(
                AgentKind::Dev,
                format!(
                    "开发执行失败：{}（{err}）。可让 PM 重新派单或直接重试{hint}",
                    result.describe_failure()
                ),
            )?;
            return Ok(false);
        }
        if !crate::workspace::file_is_non_empty(&self.ws.dev_report_path(report_round), 50) {
            // 不直接停死：信号/防遗忘检查会提醒开发补报告并补发信号。
            self.state.end_job();
            self.set_status(StageStatus::Chatting, "开发本轮结束，未产出报告")?;
            self.reporter.warn_agent(
                "dev",
                &format!(
                    "开发未产出 {}；等待信号检查或提醒开发补写",
                    self.ws.dev_report_relative(report_round)
                ),
            );
            self.append_event(&format!(
                "开发本轮结束，但未找到报告 {}，框架将检查并提醒开发补写。",
                self.ws.dev_report_relative(report_round)
            ));
            return Ok(false);
        }
        if !protocol::has_marker(&result.final_text, "DEV: DONE") {
            self.reporter.warn_agent(
                "dev",
                "开发未输出 `DEV: DONE` 标记（不阻断，以本轮报告文件为准）",
            );
        }

        let report_path = self.ws.dev_report_path(report_round);
        self.state.artifacts.dev_report = Some(report_path.display().to_string());
        self.state.artifacts.code_dir = Some(self.ws.code_display());
        self.state.end_job();
        self.save()?;
        self.reporter.info_agent(
            "dev",
            &format!(
                "开发完成报告已产出：{}",
                self.ws.dev_report_relative(report_round)
            ),
        );
        Ok(true)
    }

    /// 把聊天记录汇总成正式需求，供 PM 写文档时读取。
    fn sync_requirement_from_chat(&mut self) -> Result<()> {
        let messages = chat::load(&self.ws.chat_path());
        let dump = chat::requirement_dump(&messages);
        if dump.trim().is_empty() {
            return Ok(());
        }
        let path = self.ws.write_input(&self.state.title, &dump)?;
        self.state.artifacts.input_requirement = Some(path.display().to_string());
        Ok(())
    }

    /// 直接开发（`/control/dev`）：不自动补文档。
    ///
    /// 文档只由 PM 显式通过 `/control/plan` 生成、交用户审核；这里再自动写文档
    /// 会出现"PM 说已交给开发，实际在写文档"的自相矛盾。
    ///
    /// 用户原话只作背景留档，开发实际执行的是 PM 写的派工单 `assign/ASSIGN.md`。
    pub async fn run_assigned(
        &mut self,
        brief: &str,
        reason: &str,
        new_session: bool,
        step: Option<u32>,
    ) -> Result<()> {
        let brief = brief.trim();
        if brief.is_empty() {
            bail!("派工单为空，无法派发开发");
        }
        // PM 要求切新会话：先清掉旧会话 ID 再写任务书，保证本轮派工一定在新会话执行。
        // 已是空会话（首派或刚切过）时为幂等空操作。
        if new_session {
            let old = self.state.dev_session_id.clone();
            if let Some(old) = old.filter(|id| !id.trim().is_empty()) {
                self.state.start_new_dev_session();
                self.save()?;
                self.reporter.info_agent(
                    "dev",
                    &format!(
                        "开发已切换新会话（旧会话 {old} 不再续用），本次任务书在全新上下文执行。"
                    ),
                );
            }
        }
        // 用户原话只作追溯，不作为开发指令。
        self.sync_requirement_from_chat()?;
        if let Ok(Some(archived)) = self.ws.archive_assign() {
            self.reporter.info_agent(
                "dev",
                &format!(
                    "上一份派工单已归档：{}",
                    self.ws.relative_display(&archived.display().to_string())
                ),
            );
        }
        // 执行清单进行中：框架把「本轮第几步 + 验收」写在任务书最前面。
        // 任务书正文仍然只有这一步，需求文档与后续步骤都不进来。
        let scope = self.step_brief_text();
        let body = if scope.trim().is_empty() {
            brief.trim().to_string()
        } else {
            format!("{}\n---\n\n{}", scope.trim_end(), brief.trim())
        };
        self.state.dev_step = step;
        let path = self
            .ws
            .write_assign(&self.state.task_id, &self.state.title, &body, reason)?;
        self.state.artifacts.assignment = Some(path.display().to_string());
        self.save()?;
        self.reporter.info_agent(
            "dev",
            &format!(
                "派工单已写入：{}",
                self.ws.relative_display(&path.display().to_string())
            ),
        );
        if !self.ws.validate_docs().ok {
            self.reporter
                .info_agent("dev", "本次没有可用的需求文档，开发按派工单实现。");
        }
        self.dev_and_review().await
    }

    /// 只整理文档（`/control/plan`）：写完就停，交用户审核，不进入开发。
    pub async fn run_plan(&mut self, fresh: bool, goal: &str) -> Result<()> {
        self.sync_requirement_from_chat()?;
        if fresh {
            if let Ok(Some(archived)) = self.ws.archive_docs() {
                self.reporter.info_agent(
                    "dev",
                    &format!(
                        "旧文档已归档：{}",
                        self.ws.relative_display(&archived.display().to_string())
                    ),
                );
            }
        }
        self.generate_docs(goal).await?;
        if !self.ws.validate_docs().ok {
            // 文档失败已在 generate_docs 里停止并落盘，这里不再往下走收尾。
            return Ok(());
        }
        self.finish_plan()
    }

    /// 文档写完后的收尾：回到讨论态，等人审核，**不自动进开发**。
    ///
    /// 目标模式下不停等审核：写完即回到讨论态，由框架在任务收尾后追问 PM 下一步。
    fn finish_plan(&mut self) -> Result<()> {
        self.sync_flags_from_disk();
        self.set_status(StageStatus::Chatting, "文档已就绪，等待用户审核")?;
        if self.state.goal_active() {
            self.append_event("三份文档已生成，继续推进目标。");
            self.reporter
                .info_agent("pm", "文档已就绪，目标模式继续推进");
        } else {
            self.append_event("三份文档已生成，请审核；确认后告诉 PM「可以开发了」。");
            self.reporter
                .info_agent("pm", "文档已就绪，等待用户审核（未启动开发）。");
        }
        Ok(())
    }

    /// 派发开发后的入口：只跑开发这一轮（不再自动进入检查/打回/测试）。
    /// 开发结束后的完成信号、检查、打回、派测试、交付都由信号唤醒 PM 主动调用接口。
    pub async fn dev_and_review(&mut self) -> Result<()> {
        if !self.dev_phase().await? {
            return Ok(());
        }
        self.set_status(StageStatus::Chatting, "开发完成，等待 PM 检查")?;
        Ok(())
    }

    /// 独立测试阶段：按 `TESTS.md` 逐条执行，写 `report/TEST-<n>.md`。
    ///
    /// `Stopped` 表示已经 `stop()`，调用方不能再把它当「测试没通过」去走打回流程
    /// （否则一次基础设施错误会白烧一轮开发）。
    async fn testing_round(&mut self) -> Result<TestOutcome> {
        if !self.ws.tests_path().is_file() {
            self.reporter
                .info("本轮没有测试用例（简单任务），跳过独立测试阶段");
            return Ok(TestOutcome::Passed);
        }
        let tests = self.ws.validate_tests();
        if !tests.ok {
            // 所有检查都过了才发现用例不合格：这时停掉等于把已经做完的工作全部作废。
            // 用例是 PM 的文档质量问题，按「没有可执行用例」处理：跳过独立测试直接
            // 交付，同时在聊天与时间线里留明确警告，别让人以为这次有独立测试兜底。
            let text = format!(
                "测试用例不合格（{}），本次跳过独立测试直接交付：检查阶段已按 AC 逐条核对，但缺少可执行的 TC 兜底",
                tests.describe()
            );
            self.reporter.warn(&text);
            self.append_event(&text);
            self.state.artifacts.tests_doc = None;
            self.save()?;
            return Ok(TestOutcome::Passed);
        }

        let round = self.ws.next_test_round();
        let test_path = self.ws.test_path(round);
        let test_file = display_forward(&test_path);
        // 用例正文直接注入提示词：弱模型不会主动去读路径，给了路径也常常只看开头。
        let tests_content = std::fs::read_to_string(self.ws.tests_path()).unwrap_or_default();
        let skill_brief = self.skill_brief_section(Role::Test);
        let rendered = prompts::render_meta(
            "test_exec",
            prompts::TEST_EXEC,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("TESTS_CONTENT", &tests_content),
                ("ASSIGN_FILE", &self.ws.assign_display()),
                ("TEST_FILE", &test_file),
                ("TEST_NO", &round.to_string()),
                ("SKILL_BRIEF", &skill_brief),
            ],
        );
        self.run_test_round(
            round,
            rendered,
            &format!("阶段 4/4：测试执行（第 {round} 次）"),
        )
        .await
    }

    /// PM 直接派发的独立测试（`/control/test`）：讨论态就能派，不经过开发与检查。
    ///
    /// 沿用同一份 `docs/TESTS.md`（内容可以是逐条用例，也可以是开放式的测试
    /// 目标/关注点），报告仍写 `report/TEST-<n>.md`。测完回到讨论态并把报告
    /// 交回 PM 分析——不交付、不打回、不消耗打回次数。
    /// 返回值表示是否拿到了测试结论并需要交回 PM（被停止时返回 false）。
    pub async fn direct_test(&mut self) -> Result<bool> {
        if !self.ws.tests_path().is_file() {
            bail!(
                "会话里没有 {}：先把你打算怎么测写进这份文件，再调 /test",
                self.ws.tests_display()
            );
        }
        let tests_content = std::fs::read_to_string(self.ws.tests_path()).unwrap_or_default();
        if tests_content.trim().is_empty() {
            bail!(
                "{} 是空的：先写清这次要怎么测再调 /test",
                self.ws.tests_display()
            );
        }
        // 与只重跑测试一致：直接派测试从新的测试会话开始，避免旧测试上下文影响结论。
        self.state.start_new_test_session();
        self.save()?;

        let round = self.ws.next_test_round();
        let test_path = self.ws.test_path(round);
        let test_file = display_forward(&test_path);
        let tests_file = self.ws.tests_display();
        let skill_brief = self.skill_brief_section(Role::Test);
        let rendered = prompts::render_meta(
            "test_direct",
            prompts::TEST_DIRECT,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("TESTS_FILE", &tests_file),
                ("TESTS_CONTENT", &tests_content),
                ("TEST_FILE", &test_file),
                ("TEST_NO", &round.to_string()),
                ("SKILL_BRIEF", &skill_brief),
            ],
        );
        let outcome = self
            .run_test_round(
                round,
                rendered,
                &format!("PM 直接派发测试（第 {round} 次）"),
            )
            .await?;
        match outcome {
            TestOutcome::Stopped => Ok(false),
            TestOutcome::Passed | TestOutcome::Failed => {
                self.set_status(StageStatus::Chatting, "直接测试完成，等待 PM 分析结果")?;
                self.reporter.info_agent(
                    "test",
                    "PM 直接派发的测试已完成：回到讨论态，报告交回 PM 分析（不交付、不打回）",
                );
                self.append_event("测试完成，结果已交回 PM 分析（本次不交付、不计入打回）。");
                Ok(true)
            }
        }
    }

    /// 轮次失败属于额度耗尽/认证失效这类接口错误时直接停下：提醒、重试、换新会话
    /// 都不解决问题，只会重复发请求。返回 true 表示已停止，调用方应直接返回。
    fn stop_on_fatal_turn_error(&mut self, result: &AgentRunResult) -> Result<bool> {
        let Some(kind) = result.error_kind.filter(|kind| kind.is_fatal()) else {
            return Ok(false);
        };
        self.state.end_job();
        let detail = result.error.as_deref().unwrap_or("未返回错误详情");
        self.stop_agent(
            result.kind,
            format!(
                "{}执行失败（{}）：{detail}。已停下，不补发提醒也不换会话重试，处理后重新派发即可",
                result.kind.label(),
                kind.label()
            ),
        )?;
        Ok(true)
    }

    /// 跑一轮测试并落盘报告：正式测试与 PM 直接派发的测试共用这一套流程。
    async fn run_test_round(
        &mut self,
        round: u32,
        rendered: prompts::RenderedPrompt,
        stage_label: &str,
    ) -> Result<TestOutcome> {
        self.set_status(StageStatus::Testing, &format!("第 {round} 次测试"))?;
        self.state.begin_job("test", "test");
        self.state.artifacts.tests_doc = Some(self.ws.tests_path().display().to_string());
        self.save()?;
        self.reporter.stage(stage_label);

        std::fs::create_dir_all(self.ws.report_dir()).ok();
        let test_path = self.ws.test_path(round);
        let tests_file = self.ws.tests_display();
        let test_file = display_forward(&test_path);
        self.state.test_expected_report = Some(self.ws.test_relative(round));
        let _ = self.save();

        // 启动失败先自动重试一次：Windows 上 state.json 被瞬时占用很常见，
        // 不该让一次文件占用把测试阶段打回成「测试没通过」。
        let mut attempts = 0u8;
        let result = loop {
            match self
                .run_test(&format!("test-{round}"), rendered.clone())
                .await
            {
                Ok(result) => break result,
                Err(err) if attempts == 0 => {
                    attempts = 1;
                    self.reporter.warn_agent(
                        "test",
                        &format!("测试进程启动失败，稍后自动重试一次：{err:#}"),
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                }
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(
                        AgentKind::Test,
                        format!("测试进程启动失败，可点重试：{err:#}"),
                    )?;
                    return Ok(TestOutcome::Stopped);
                }
            }
        };
        if result.cancelled {
            // 用户手动暂停保留测试会话：接着发消息仍是同一个会话，上下文还在，
            // 不会因为新建会话把角色规则整份重发；只有 PM 主动叫停才换新会话。
            if cancel_discards_session(result.cancelled_by.as_deref()) {
                self.state.set_test_session(None);
            }
            self.manual_stop("测试执行", "", result.cancelled_by.as_deref())?;
            return Ok(TestOutcome::Stopped);
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("test", err);
        }

        // 测试结论只认落盘文件：口头 CHECK 不算数，文件缺失时先补发一次，
        // 仍没有就停（实测里测试 agent 只在回复里写 CHECK、没写文件，曾被当成通过）。
        let mut verdict = protocol::verdict_from_file(&test_path);
        // 额度耗尽/认证失效这类接口错误不是「模型忘了写报告」：补发提醒和换新会话
        // 重试都只会继续失败（还会重复下发 BRIEF + test_exec），直接停下等用户处理。
        if verdict.is_none() && self.stop_on_fatal_turn_error(&result)? {
            return Ok(TestOutcome::Stopped);
        }
        if verdict.is_none() {
            self.reporter
                .warn_agent("test", "测试报告缺失或没有 CHECK 结论，补发一次格式指令");
            let remind = prompts::render_meta(
                "test_remind",
                prompts::TEST_REMIND,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("TESTS_FILE", &tests_file),
                    ("TEST_FILE", &test_file),
                    ("TEST_NO", &round.to_string()),
                ],
            );
            match self.run_test(&format!("test-{round}-report"), remind).await {
                Ok(re) => {
                    if let Some(err) = &re.error {
                        self.reporter.warn_agent("test", err);
                    }
                    verdict = protocol::verdict_from_file(&test_path);
                    if verdict.is_none() && self.stop_on_fatal_turn_error(&re)? {
                        return Ok(TestOutcome::Stopped);
                    }
                }
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(
                        AgentKind::Test,
                        format!("补写测试报告失败，可点重试：{err:#}"),
                    )?;
                    return Ok(TestOutcome::Stopped);
                }
            }
        }

        // 补发一次指令仍然没有结论：旧测试会话很可能已经被长上下文拖垮（实测
        // 1.5 小时 / 223k tokens 后输出退化成乱码），换一个全新会话把整轮重跑一次。
        // 这次仍然失败才停——不因为一次上下文耗尽就把整条任务作废。
        if verdict.is_none() {
            self.reporter.warn_agent("test", 
                "补写测试报告后仍没有结论，换一个全新的测试会话重跑这一轮（旧会话的上下文已不可信）",
            );
            self.state.start_new_test_session();
            self.save()?;
            match self
                .run_test(&format!("test-{round}-fresh"), rendered.clone())
                .await
            {
                Ok(re) => {
                    if let Some(err) = &re.error {
                        self.reporter.warn_agent("test", err);
                    }
                    verdict = protocol::verdict_from_file(&test_path);
                    if verdict.is_none() && self.stop_on_fatal_turn_error(&re)? {
                        return Ok(TestOutcome::Stopped);
                    }
                }
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(
                        AgentKind::Test,
                        format!("换新测试会话后重跑失败，可点重试：{err:#}"),
                    )?;
                    return Ok(TestOutcome::Stopped);
                }
            }
        }

        if !test_path.is_file() {
            self.state.end_job();
            self.stop_agent(
                AgentKind::Test,
                format!(
                    "测试没有写出报告文件 {}（口头结论不算证据）",
                    self.ws.test_relative(round)
                ),
            )?;
            return Ok(TestOutcome::Stopped);
        }

        let Some(verdict) = verdict else {
            self.state.end_job();
            self.stop_agent(
                AgentKind::Test,
                format!(
                    "测试报告没有 CHECK: PASS / CHECK: FAIL 结论（{}），无法继续",
                    self.ws.test_relative(round)
                ),
            )?;
            return Ok(TestOutcome::Stopped);
        };

        self.state.end_job();
        self.state
            .artifacts
            .test_reports
            .push(test_path.display().to_string());
        self.save()?;
        let detail = format!(
            "第 {round} 次测试：{}（{}）",
            verdict.label(),
            self.ws.test_relative(round)
        );
        self.reporter.info_agent("test", &detail);
        self.append_event(&detail);
        if let Ok(report) = std::fs::read_to_string(&test_path)
            && !report.trim().is_empty()
        {
            self.append_chat(ChatMessage::new("report", &report));
        }
        Ok(if verdict == CheckVerdict::Pass {
            TestOutcome::Passed
        } else {
            TestOutcome::Failed
        })
    }

    /// 只重跑独立测试阶段：不重做开发，也不重做检查。
    ///
    /// 给「检查已经 PASS、测试却崩了 / 没写出报告」这种收尾用：按正常流程得把
    /// 整步重派一遍（开发复验 + 检查），纯粹浪费。前提由调用方保证：任务空闲、
    /// 最近一份检查报告是 PASS；这里再校验一次，避免误用。
    pub async fn retest(&mut self) -> Result<()> {
        let round = self.ws.next_review_round().saturating_sub(1);
        let Some(verdict) = protocol::verdict_from_file(&self.ws.review_path(round)) else {
            bail!("最近一次检查没有 CHECK 结论，不能只重跑测试");
        };
        if verdict != CheckVerdict::Pass {
            bail!("最近一次检查是 FAIL，不能只重跑测试：请先让 PM 重新规划");
        }
        // 手动重测一律从新的测试会话开始：走到这一步通常是因为上一轮测试崩了/
        // 没写出报告，旧上下文已经不可信；测试的输入本来就是用例 + 任务书 + 项目。
        self.state.start_new_test_session();
        self.save()?;
        let outcome = self.testing_round().await?;
        if outcome == TestOutcome::Stopped {
            return Ok(());
        }
        let test_round = self.ws.next_test_round().saturating_sub(1);
        if test_round > 0 && !self.state.formal_test_rounds.contains(&test_round) {
            self.state.formal_test_rounds.push(test_round);
            self.save()?;
        }
        // 测试完成后不再自动交付/打回：由信号通知 PM，PM 自己调接口决定。
        self.set_status(StageStatus::Chatting, "测试完成，等待 PM 决定下一步")?;
        Ok(())
    }

    /// PM 调 `/control/deliver` 后的交付：框架写 DELIVERY/CHANGELOG，再让 PM 汇报。
    pub async fn deliver_approved(&mut self) -> Result<()> {
        let review_round = self.ws.next_review_round().saturating_sub(1);
        let Some(verdict) = protocol::verdict_from_file(&self.ws.review_path(review_round)) else {
            bail!("最近一次检查没有 CHECK 结论，不能交付");
        };
        if verdict != CheckVerdict::Pass {
            bail!("最近一次检查未通过，不能交付");
        }
        self.sync_flags_from_disk();
        if self.state.plan_active() {
            self.finish_current_step(review_round)?;
            if self.state.plan_active() {
                bail!("执行清单还有未完成的步骤，不能交付");
            }
        }
        self.set_status(StageStatus::Delivered, "PM 确认交付")?;
        if let Err(err) = self.deliver() {
            self.reporter
                .warn(&format!("写交付摘要失败（不影响交付判定）：{err:#}"));
        }
        if self.state.goal_active() {
            self.reporter.info("目标模式：交付完成，接着核对目标");
        } else if let Err(err) = self.report_delivery().await {
            self.reporter
                .warn_agent("pm", &format!("PM 交付汇报失败（不影响交付判定）：{err:#}"));
        }
        Ok(())
    }

    /// 当前步是不是清单里最后一个未完成的步骤。没有清单时返回 true。
    fn is_last_open_step(&self) -> bool {
        self.state
            .plan
            .as_ref()
            .filter(|plan| plan.is_active())
            .is_none_or(|plan| {
                plan.steps
                    .iter()
                    .filter(|step| step.status != StepStatus::Done)
                    .count()
                    <= 1
            })
    }

    /// 检查（与测试）通过后的清单收尾：按检查结论把当前步标完成并留痕。
    ///
    /// 证据由框架写（检查报告 + 本轮测试报告），不再让 PM 手工打勾。清单还有
    /// 下一步时把任务交回讨论态，由收尾的清单追问派下一步；最后一步完成时
    /// 由调用方继续走交付。
    fn finish_current_step(&mut self, review_round: u32) -> Result<()> {
        let Some((id, total, title, _)) = self.state.plan_step_brief() else {
            return Ok(());
        };
        // 只认「这一轮确实绑定了当前步」的通过：换单、旧会话收尾等错位情况不标完成。
        if let Some(bound) = self.state.dev_step
            && bound != id
        {
            self.reporter.warn(&format!(
                "检查通过的是第 {bound} 步，但当前步是第 {id} 步，不自动标记完成"
            ));
            return Ok(());
        }
        let mut evidence = vec![self.ws.review_relative(review_round)];
        if let Some(report) = self.state.artifacts.test_reports.last() {
            evidence.push(self.ws.relative_display(report));
        }
        let completed = self.state.complete_current_step(
            evidence,
            format!("检查通过（REVIEW-{review_round}）"),
            review_round,
        )?;
        self.save()?;
        let text = if completed {
            format!("执行清单已完成：{total}/{total} 步（最后一步「{title}」）")
        } else {
            format!("第 {id} 步已完成（{id}/{total}）：{title}")
        };
        self.reporter.info(&text);
        self.append_event(&text);
        if !completed {
            self.set_status(StageStatus::Chatting, "这一步已完成，等待 PM 派下一步")?;
        }
        Ok(())
    }

    #[allow(dead_code)]
    async fn review_loop(&mut self) -> Result<()> {
        loop {
            let Some((round, verdict)) = self.review_round().await? else {
                return Ok(());
            };
            // 只有「检查 PASS 后测试没通过」才走测试失败的规划语义；
            // 检查本身 FAIL 时仍按原规则要求 PM 保留 CHECK: FAIL。
            let mut test_failed = false;

            if verdict == CheckVerdict::Pass {
                // 清单进行中且还有后续步骤时先不跑整份测试用例：用例是任务级的，
                // 后面几步的用例现在必然跑不过。只做检查，测试留到最后一步之后。
                let outcome = if self.state.plan_active() && !self.is_last_open_step() {
                    self.reporter
                        .info("清单还有后续步骤：本轮只做检查，测试用例留到最后一步完成后整份执行");
                    TestOutcome::Passed
                } else {
                    // 检查通过后再进独立测试阶段：测试只出证据，不通过仍由 PM 裁决。
                    self.testing_round().await?
                };
                match outcome {
                    // 已经 stop() 过：不能再落到打回流程，否则一次基础设施错误会被
                    // 当成「测试没通过」，白烧一轮开发。
                    TestOutcome::Stopped => return Ok(()),
                    TestOutcome::Failed => {
                        // 测试没通过：不交付，落到下面的打回流程，由 PM 决定改代码还是改用例。
                        test_failed = true;
                    }
                    TestOutcome::Passed => {
                        // 目标/清单可能在这轮开发跑起来之后才建立：先刷新再判断。
                        self.sync_flags_from_disk();
                        // 有执行清单时，这一轮通过只代表「这一步做完了」：框架按检查
                        // 结论自动标完成；清单没走完不交付，交给收尾的清单追问派下一步。
                        if self.state.plan_active() {
                            self.finish_current_step(round)?;
                            if self.state.plan_active() {
                                return Ok(());
                            }
                        }
                        // 目标可能在这次开发跑起来之后才开启：先刷新，别把交付汇报当成本轮汇报。
                        self.set_status(StageStatus::Delivered, "检查与测试通过，自动交付")?;
                        if let Err(err) = self.deliver() {
                            self.reporter
                                .warn(&format!("写交付摘要失败（不影响交付判定）：{err:#}"));
                        }
                        // 检查通过后，让 PM 亲自向用户汇报「做完了」。
                        // 目标模式下不单独汇报：紧接着的目标追问会把成果汇报一并说掉，
                        // 而且那句「任务已完成」与「目标还没完成」会互相打脸。
                        if self.state.goal_active() {
                            self.reporter.info("目标模式：交付完成，接着核对目标");
                        } else if let Err(err) = self.report_delivery().await {
                            self.reporter.warn_agent(
                                "pm",
                                &format!("PM 交付汇报失败（不影响交付判定）：{err:#}"),
                            );
                        }
                        return Ok(());
                    }
                }
            }

            self.state.reject_count += 1;
            // 目标可能在这次开发跑起来之后才开启，先刷新再判断要不要受上限约束。
            self.sync_flags_from_disk();
            if reject_limit_reached(self.state.reject_count, self.state.max_reject_count) {
                return self.cap_reached();
            }

            // 先让 PM 想清楚下一轮怎么走；它说打回才启动开发，说结束就停。
            if !self.replan_round(round, test_failed).await? {
                return Ok(());
            }
            if !self
                .fix_round(round, self.state.reject_count, test_failed)
                .await?
            {
                return Ok(());
            }
        }
    }

    /// 信号驱动的单轮 PM 检查：只做检查、写并校验 `REVIEW-n.md`，不再自动分流。
    /// 检查结论由调用方（server）转成 PM 决策通知，由 PM 自己调接口决定下一步。
    pub async fn review_only(&mut self) -> Result<Option<(u32, CheckVerdict)>> {
        let Some((round, verdict)) = self.review_round().await? else {
            return Ok(None);
        };
        self.sync_flags_from_disk();
        if verdict == CheckVerdict::Pass {
            let requires_test = self.ws.tests_path().is_file() && self.ws.validate_tests().ok;
            if self.state.plan_active() {
                if !self.is_last_open_step() || !requires_test {
                    self.finish_current_step(round)?;
                }
            }
        }
        if self.state.status != StageStatus::Delivered {
            self.set_status(StageStatus::Chatting, "检查完成，等待 PM 决定下一步")?;
        }
        Ok(Some((round, verdict)))
    }

    /// 单轮 PM 检查。返回 None 表示已停止（错误已落盘）。
    async fn review_round(&mut self) -> Result<Option<(u32, CheckVerdict)>> {
        let round = self.ws.next_review_round();
        self.set_status(StageStatus::Reviewing, &format!("第 {round} 次检查"))?;
        self.state.begin_job("review", "pm");
        self.save()?;
        self.reporter
            .stage(&format!("阶段 3/3：PM 检查（第 {round} 次）"));

        self.ws
            .ensure_report_dir()
            .with_context(|| "创建报告目录失败")?;
        let review_path = self.ws.review_path(round);
        let report_file = self.ws.latest_dev_report().display().to_string();
        let prev_report_file = if round > 1 && self.ws.dev_report_path(round - 1).is_file() {
            self.ws.dev_report_display(round - 1)
        } else {
            "（无，首次检查）".to_string()
        };
        let prev_review_file = if round > 1 && self.ws.review_path(round - 1).is_file() {
            self.ws.review_display(round - 1)
        } else {
            "（无，首次检查）".to_string()
        };

        let mut rendered = prompts::render_meta(
            "pm_review",
            prompts::PM_REVIEW,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("TESTS_FILE", &self.ws.tests_display()),
                ("ASSIGN_FILE", &self.ws.assign_display()),
                ("REVIEW_DIR", &self.ws.report_display()),
                ("REVIEW_NO", &round.to_string()),
                ("REPORT_FILE", &report_file),
                ("PREV_REPORT_FILE", &prev_report_file),
                ("PREV_REVIEW_FILE", &prev_review_file),
                ("STEP_SCOPE", &self.review_step_scope_text()),
            ],
        );
        // TESTS.md 写得不合格时不能装作没看见：把校验原因注入本轮检查提示词，
        // 让 PM 按 AC 自查，并把「用例需修订」写进审计记录。
        let tests = self.ws.validate_tests();
        if tests.exists && !tests.ok {
            self.reporter
                .warn_agent("pm", &format!("测试用例校验未通过：{}", tests.describe()));
            rendered.push_str(&format!(
                "\n\n{}",
                prompts::render(prompts::PM_TESTS_INVALID, &[("REASONS", &tests.describe())],)
            ));
        }

        let mut result = match self.run_pm(&format!("review-{round}"), rendered).await {
            Ok(result) => result,
            Err(err) => {
                self.state.end_job();
                self.stop_agent(AgentKind::Pm, format!("PM 检查启动失败，可点重试：{err:#}"))?;
                return Ok(None);
            }
        };
        if result.cancelled {
            self.manual_stop("PM 检查", "", result.cancelled_by.as_deref())?;
            return Ok(None);
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        self.reporter.info_agent(
            "pm",
            &format!(
                "PM 检查用时 {:.0} 秒，事件 {} 条",
                result.duration.as_secs_f64(),
                result.event_count
            ),
        );

        let mut verdict = protocol::verdict_from_file(&review_path)
            .or_else(|| protocol::parse_check_verdict(&result.final_text));

        if verdict.is_none() {
            if let Some(err) = &result.error {
                self.state.end_job();
                self.stop_agent(
                    AgentKind::Pm,
                    format!(
                        "PM 检查调用失败，未产出检查结论，可点重试：{}（{err}）",
                        result.describe_failure()
                    ),
                )?;
                return Ok(None);
            }
            self.reporter
                .warn_agent("pm", "未解析到 CHECK 结论行，向 PM 补发一次结论格式指令");
            let recheck = prompts::render_meta(
                "pm_recheck",
                prompts::PM_RECHECK,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("REVIEW_FILE", &self.ws.review_display(round)),
                ],
            );
            match self
                .run_pm(&format!("review-{round}-recheck"), recheck)
                .await
            {
                Ok(recheck) => {
                    if let Some(err) = &recheck.error {
                        self.reporter.warn_agent("pm", err);
                    }
                    result = recheck;
                    verdict = protocol::verdict_from_file(&review_path)
                        .or_else(|| protocol::parse_check_verdict(&result.final_text));
                }
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(
                        AgentKind::Pm,
                        format!("补发检查结论失败，可点重试：{err:#}"),
                    )?;
                    return Ok(None);
                }
            }
        }

        let Some(verdict) = verdict else {
            let detail = result
                .error
                .as_deref()
                .unwrap_or("模型没有输出 CHECK 结论行");
            self.state.end_job();
            self.stop_agent(
                AgentKind::Pm,
                format!("PM 检查没有给出 CHECK: PASS / CHECK: FAIL 结论，无法自动判定（{detail}）"),
            )?;
            return Ok(None);
        };

        // 口头 PASS/FAIL 不算数，必须有落盘的检查报告。
        if !review_path.is_file() {
            self.reporter
                .warn_agent("pm", "PM 没有写检查报告文件，调度器要求 PM 补写");
            let remind = prompts::render_meta(
                "pm_review_remind",
                prompts::PM_REVIEW_REMIND,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("REVIEW_FILE", &self.ws.review_display(round)),
                    ("REVIEW_NO", &round.to_string()),
                ],
            );
            match self.run_pm(&format!("review-{round}-report"), remind).await {
                Ok(remind) => {
                    if let Some(err) = &remind.error {
                        self.reporter.warn_agent("pm", err);
                    }
                    if !review_path.is_file() {
                        self.state.end_job();
                        self.stop_agent(
                            AgentKind::Pm,
                            format!(
                                "PM 检查结论没有写入 {}，无法作为验收依据",
                                self.ws.review_relative(round)
                            ),
                        )?;
                        return Ok(None);
                    }
                }
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(
                        AgentKind::Pm,
                        format!("补写 PM 检查报告失败，可点重试：{err:#}"),
                    )?;
                    return Ok(None);
                }
            }
        }

        // 有测试用例时，检查报告必须逐条落到「测试用例执行」表里。
        let mut tests_check = self.ws.review_tests_check(round);
        if tests_check.required && !tests_check.ok {
            let missing = tests_check.describe();
            self.reporter.warn_agent(
                "pm",
                &format!("检查报告没有逐条覆盖测试用例（{missing}），要求 PM 补写"),
            );
            let remind = prompts::render_meta(
                "pm_review_tests_remind",
                prompts::PM_REVIEW_TESTS_REMIND,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("REVIEW_FILE", &self.ws.review_display(round)),
                    ("TESTS_FILE", &self.ws.tests_display()),
                    ("MISSING", &missing),
                ],
            );
            match self.run_pm(&format!("review-{round}-tests"), remind).await {
                Ok(result) => {
                    if let Some(err) = &result.error {
                        self.reporter.warn_agent("pm", err);
                    }
                    tests_check = self.ws.review_tests_check(round);
                    if !tests_check.ok {
                        self.state.end_job();
                        self.stop_agent(
                            AgentKind::Pm,
                            format!(
                                "检查报告的「测试用例执行」仍不完整（{}），无法作为验收依据",
                                tests_check.describe()
                            ),
                        )?;
                        return Ok(None);
                    }
                }
                Err(err) => {
                    self.state.end_job();
                    self.stop_agent(
                        AgentKind::Pm,
                        format!("补写测试用例执行记录失败，可点重试：{err:#}"),
                    )?;
                    return Ok(None);
                }
            }
        }

        self.state.end_job();
        self.reporter
            .info_agent("pm", &format!("PM 检查结论：{}", verdict.label()));

        if review_path.is_file() {
            self.state
                .artifacts
                .reviews
                .push(review_path.display().to_string());
            self.reporter.info_agent(
                "pm",
                &format!("检查报告：{}", self.ws.review_relative(round)),
            );
        }
        self.save()?;

        // 把检查明细和完整报告贴进聊天，用户不用打开报告找结论。
        let report_content = if review_path.is_file() {
            Some(std::fs::read_to_string(&review_path).unwrap_or_default())
        } else {
            None
        };
        let detail = format!(
            "第 {round} 次检查：{}（{}）",
            verdict.label(),
            self.ws.review_relative(round)
        );
        self.append_event(&detail);
        if let Some(report) = report_content
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            self.append_chat(ChatMessage::new("report", report));
        }

        Ok(Some((round, verdict)))
    }

    /// 检查不通过后、开发修复前的规划环节。
    ///
    /// 复用 `Reviewing` 状态，但把当前动作标成 `replan`：PM 在同一份检查报告里
    /// 补写“下一轮安排”，并用 `CHECK:` 行之前的 `下一步：打回开发 / 结束任务` 决定后续。
    /// 返回 true 表示打回开发，false 表示本轮结束。
    async fn replan_round(&mut self, review_round: u32, from_test_fail: bool) -> Result<bool> {
        let reject_no = self.state.reject_count;
        self.state.begin_job("replan", "pm");
        self.save()?;
        self.reporter.stage(&format!(
            "阶段 3/3：PM 规划下一轮（第 {reject_no} 次打回{}）",
            if from_test_fail {
                "，测试未通过"
            } else {
                ""
            }
        ));
        self.append_event(if from_test_fail {
            "测试未通过，PM 开始规划下一轮"
        } else {
            "检查未通过，PM 开始规划下一轮"
        });

        let review_path = self.ws.review_path(review_round);
        let report_file = self.ws.latest_dev_report().display().to_string();
        let test_file = self
            .ws
            .next_test_round()
            .checked_sub(1)
            .filter(|round| *round > 0 && self.ws.test_path(*round).is_file())
            .map(|round| display_forward(&self.ws.test_path(round)))
            .unwrap_or_else(|| "（无）".to_string());
        let prev_report_file =
            if review_round > 1 && self.ws.dev_report_path(review_round - 1).is_file() {
                self.ws.dev_report_display(review_round - 1)
            } else {
                "（无，首次检查）".to_string()
            };
        let prev_review_file =
            if review_round > 1 && self.ws.review_path(review_round - 1).is_file() {
                self.ws.review_display(review_round - 1)
            } else {
                "（无，首次检查）".to_string()
            };
        let goal = match self.state.goal.as_ref().filter(|goal| goal.is_active()) {
            Some(goal) if !goal.text.trim().is_empty() => goal.text.trim().to_string(),
            _ => "（无，当前不是目标模式）".to_string(),
        };

        let mut rendered = prompts::render_meta(
            "pm_replan",
            prompts::PM_REPLAN,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("TESTS_FILE", &self.ws.tests_display()),
                ("TEST_FILE", &test_file),
                ("ASSIGN_FILE", &self.ws.assign_display()),
                ("REVIEW_FILE", &self.ws.review_display(review_round)),
                ("REPORT_FILE", &report_file),
                ("PREV_REVIEW_FILE", &prev_review_file),
                ("PREV_REPORT_FILE", &prev_report_file),
                ("GOAL", &goal),
            ],
        );
        if from_test_fail {
            rendered.push_str(&format!(
                "\n\n{}",
                prompts::render(
                    prompts::PM_TEST_FAIL_NOTE,
                    &[
                        ("REVIEW_FILE", &self.ws.review_display(review_round)),
                        ("TEST_FILE", &test_file),
                        ("TESTS_FILE", &self.ws.tests_display()),
                    ],
                )
            ));
        }

        let result = match self
            .run_pm(&format!("replan-{review_round}"), rendered)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                self.state.end_job();
                self.stop_agent(AgentKind::Pm, format!("PM 规划下一轮失败，已停下：{err:#}"))?;
                return Ok(false);
            }
        };
        if result.cancelled {
            self.manual_stop("PM 规划下一轮", "", result.cancelled_by.as_deref())?;
            return Ok(false);
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        self.reporter.info_agent(
            "pm",
            &format!(
                "PM 规划下一轮用时 {:.0} 秒，事件 {} 条",
                result.duration.as_secs_f64(),
                result.event_count
            ),
        );

        self.state.end_job();
        self.save()?;

        // 规划只允许补写检查报告；结论行必须仍是原来的 FAIL。
        let Some(verdict) = protocol::verdict_from_file(&review_path) else {
            self.stop_agent(
                AgentKind::Pm,
                format!(
                    "PM 规划后检查报告 {} 缺少 CHECK 结论，无法继续",
                    self.ws.review_relative(review_round)
                ),
            )?;
            return Ok(false);
        };
        if verdict != CheckVerdict::Fail && !from_test_fail {
            self.stop_agent(
                AgentKind::Pm,
                format!(
                    "规划环节改动了检查结论（{} 变成 {}），已停止；请检查 PM 是否覆盖了原报告",
                    self.ws.review_relative(review_round),
                    verdict.label()
                ),
            )?;
            return Ok(false);
        }
        if from_test_fail && verdict != CheckVerdict::Pass {
            self.stop_agent(AgentKind::Pm, format!(
                "测试未通过后的规划环节改动了检查结论（{} 变成 {}），已停止；测试失败应改代码或用例，不要改已通过的检查结论",
                self.ws.review_relative(review_round),
                verdict.label()
            ))?;
            return Ok(false);
        }

        let review_text = std::fs::read_to_string(&review_path).unwrap_or_default();
        let next_step = protocol::parse_next_step(&review_text);
        if next_step.is_none() {
            self.reporter
                .warn_agent("pm", "PM 没有写“下一步”，框架按默认“打回开发”处理");
            self.append_event("PM 没有写“下一步”，框架按默认“打回开发”处理");
        }
        let next_step = next_step.unwrap_or(protocol::NextStep::Fix);
        let dev_instruction = extract_dev_instruction(&review_text);
        let reply = result.final_text.trim().to_string();
        let review_file = self.ws.review_relative(review_round);

        match next_step {
            protocol::NextStep::End => {
                if !reply.is_empty() {
                    self.append_chat(ChatMessage::new("pm", &reply));
                }
                let summary = end_summary(&reply);
                self.append_pm_with_files(
                    &format!("PM 决定结束任务：{summary}"),
                    vec![review_file],
                );
                self.stop(format!("PM 判断无法继续：{summary}"))?;
                Ok(false)
            }
            protocol::NextStep::Fix => {
                if dev_instruction.is_none() {
                    self.stop_agent(AgentKind::Pm, format!(
                        "PM 决定打回，但 {} 没有可注入的开发指令（缺 `## 本轮开发指令`，旧格式也没有 `## 下一轮安排` / `## 不通过项`）；已停止，不让开发去猜",
                        self.ws.review_relative(review_round)
                    ))?;
                    return Ok(false);
                }
                self.append_pm_with_files(
                    &format!("PM 已规划下一轮：打回开发（第 {reject_no} 次）"),
                    vec![review_file],
                );
                Ok(true)
            }
        }
    }

    /// 单轮打回修复。返回 false 表示已停止。
    async fn fix_round(
        &mut self,
        review_round: u32,
        reject_no: u32,
        from_test_fail: bool,
    ) -> Result<bool> {
        // 开发不再通读整份检查报告：框架只把 PM 写的施工单注入提示词。
        // 这里再兜底一次，避免绕过规划环节或旧会话缺段时发出空指令。
        let review_text =
            std::fs::read_to_string(self.ws.review_path(review_round)).unwrap_or_default();
        let Some(dev_instruction) = extract_dev_instruction(&review_text) else {
            self.stop_agent(
                AgentKind::Pm,
                format!(
                    "{} 没有可注入的开发指令，无法启动修复；请让 PM 补写 `## 本轮开发指令`",
                    self.ws.review_relative(review_round)
                ),
            )?;
            return Ok(false);
        };

        // 打回修复往往紧接在一轮长开发之后：上下文超阈值就先压一次。
        self.compact_dev_if_needed("compact-dev-fix").await;

        self.set_status(
            StageStatus::DevFixing,
            &if from_test_fail {
                format!("第 {reject_no} 次打回修复（测试未通过）")
            } else {
                format!("第 {reject_no} 次打回修复")
            },
        )?;
        self.state.begin_job("fix", "dev");
        self.save()?;
        self.reporter
            .stage(&format!("开发修复（第 {reject_no} 次打回）"));

        let signal_token = self.ensure_dev_signal_token()?;
        let background = background_rule(&self.exec_base(), &signal_token);
        // 修复轮也写新报告：只记本轮改了什么，上一份报告留作参考。
        let report_round = self.ws.next_dev_report_round();
        let report_file = self.ws.dev_report_display(report_round);
        self.state.dev_expected_report = Some(self.ws.dev_report_relative(report_round));
        let prev_report = if report_round > 1 && self.ws.dev_report_path(report_round - 1).is_file()
        {
            self.ws.dev_report_path(report_round - 1)
        } else {
            self.ws.dev_report_with_run_guide()
        };
        let prev_report = self.ws.relative_display(&prev_report.display().to_string());
        let hard_rules = self
            .ws
            .assign_hard_rules()
            .unwrap_or_else(|| "（任务书未写硬约束）".to_string());
        let rendered = prompts::render_meta(
            "dev_fix",
            prompts::DEV_FIX,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("ASSIGN_FILE", &self.ws.assign_display()),
                ("REJECT_COUNT", &reject_no.to_string()),
                ("REVIEW_FILE", &self.ws.review_display(review_round)),
                ("DEV_INSTRUCTION", &dev_instruction),
                ("HARD_RULES", &hard_rules),
                ("REPORT_FILE", &report_file),
                ("PREV_REPORT_FILE", &prev_report),
                ("STEP_BRIEF", &self.step_brief_text()),
                ("BACKGROUND_RULE", &background),
            ],
        );
        let fix_result = match self.run_dev(&format!("fix-{reject_no}"), rendered).await {
            Ok(result) => result,
            Err(err) => {
                self.state.end_job();
                self.stop_agent(
                    AgentKind::Dev,
                    format!("开发修复启动失败，可点重试：{err:#}"),
                )?;
                return Ok(false);
            }
        };
        if let Some(id) = &fix_result.session_id {
            self.state.set_dev_session(Some(id.clone()));
        }
        if let Some(tokens) = fix_result.usage.context_tokens {
            self.state.dev_context_tokens = Some(tokens);
        }
        if fix_result.cancelled {
            if cancel_discards_session(fix_result.cancelled_by.as_deref()) {
                self.state.start_new_dev_session();
            }
            self.manual_stop("开发修复", "", fix_result.cancelled_by.as_deref())?;
            return Ok(false);
        }
        if let Some(err) = &fix_result.error {
            let hint = if is_output_truncated(err) {
                self.state.start_new_dev_session();
                "；已弃用当前开发会话，下次派单从新会话开始"
            } else {
                ""
            };
            self.state.end_job();
            self.stop_agent(
                AgentKind::Dev,
                format!(
                    "开发修复执行失败：{}（{err}）{hint}",
                    fix_result.describe_failure()
                ),
            )?;
            return Ok(false);
        }
        if !crate::workspace::file_is_non_empty(&self.ws.dev_report_path(report_round), 50) {
            self.state.end_job();
            self.set_status(StageStatus::Chatting, "开发修复结束，未产出报告")?;
            self.reporter.warn_agent(
                "dev",
                &format!(
                    "开发修复未产出 {}；等待信号检查或提醒开发补写",
                    self.ws.dev_report_relative(report_round)
                ),
            );
            self.append_event(&format!(
                "开发修复结束，但未找到报告 {}，框架将检查并提醒开发补写。",
                self.ws.dev_report_relative(report_round)
            ));
            return Ok(false);
        }

        self.state.artifacts.dev_report =
            Some(self.ws.dev_report_path(report_round).display().to_string());
        self.state.end_job();
        self.save()?;
        self.reporter.info_agent(
            "dev",
            &format!(
                "开发修复完成，用时 {:.0} 秒；报告 {}；重新提交检查",
                fix_result.duration.as_secs_f64(),
                self.ws.dev_report_relative(report_round)
            ),
        );
        Ok(true)
    }

    /// 受控提交：只提交项目目录里当前确实有改动的文件。
    ///
    /// `comment` 是 PM 写的提交说明，原样作为 commit message。框架不再自己拼
    /// 「时间戳 + 会话标题」——会话标题是用户第一句话的截断，拼出来必然是流水账，
    /// 而"这次改了什么"只有 PM 从对话和 `REPORT.md` 里知道。
    pub fn commit(&mut self, comment: &str) -> Result<String> {
        let dir = self.ws.code_dir();
        let changes = crate::git::changes(&dir)?;
        if changes.is_empty() {
            bail!("项目目录没有可提交的改动");
        }
        let paths: Vec<std::path::PathBuf> =
            changes.iter().map(|item| dir.join(&item.path)).collect();
        let hash = self.ws.commit_paths(comment, &paths)?;
        self.append_event(&format!(
            "已在项目目录提交 {} 个文件的改动（{hash}）",
            changes.len()
        ));
        self.save()?;
        Ok(hash)
    }

    /// 检查通过：调度器自己写交付摘要（不交给 AI）。
    fn deliver(&mut self) -> Result<()> {
        let code = self.ws.code_summary();
        let review_list = if self.state.artifacts.reviews.is_empty() {
            "（无）".to_string()
        } else {
            self.state
                .artifacts
                .reviews
                .iter()
                .map(|p| self.ws.relative_display(p))
                .collect::<Vec<_>>()
                .join("、")
        };

        let docs_dir = self.ws.docs_relative();
        let code_dir = self.ws.code_display();
        let delivered_at = timestamp();
        let dev_report = self
            .ws
            .relative_display(&self.ws.latest_dev_report().display().to_string());
        // 增量报告只有第一份写「如何运行」，验收步骤要指向它。
        let run_guide = self
            .ws
            .relative_display(&self.ws.dev_report_with_run_guide().display().to_string());
        let delivery_rel = self.ws.report_relative() + "/DELIVERY.md";
        // 产物清单：三份文档与原型产物都是「存在才列」，避免交付摘要指向根本没
        // 产出的文件。字符串字面量里的续行会吃掉前导空白，条目必须自带顶格格式。
        let mut artifact_lines = String::new();
        for (label, path) in [
            ("需求文档", self.ws.requirement_doc()),
            ("验收标准", self.ws.acceptance_doc()),
            ("交接说明", self.ws.handoff_doc()),
        ] {
            if path.is_file() {
                artifact_lines.push_str(&format!(
                    "- {label}：`{}`\n",
                    self.ws.relative_display(&path.display().to_string())
                ));
            }
        }
        if let Some(entry) = self.state.artifacts.prototype_entry.as_deref() {
            artifact_lines.push_str(&format!(
                "- 原型入口：`{}`\n",
                self.ws.relative_display(entry)
            ));
        }
        if let Some(spec) = self.state.artifacts.design_spec.as_deref() {
            artifact_lines.push_str(&format!(
                "- 设计说明：`{}`\n",
                self.ws.relative_display(spec)
            ));
        }
        if self.ws.tests_path().is_file() {
            artifact_lines.push_str(&format!(
                "- 测试用例：`{}`\n",
                self.ws
                    .relative_display(&self.ws.tests_path().display().to_string())
            ));
        }
        for report in &self.state.artifacts.test_reports {
            artifact_lines.push_str(&format!(
                "- 测试报告：`{}`\n",
                self.ws.relative_display(report)
            ));
        }
        // 清单收尾：交付摘要里写清是全部走完，还是被用户手动结束、还剩几步。
        if let Some(plan) = &self.state.plan {
            let (done, total) = plan.progress();
            let line = match plan.status {
                PlanStatus::Completed => format!("- 执行清单：{done}/{total} 步全部完成\n"),
                PlanStatus::Abandoned => format!(
                    "- 执行清单：被手动结束，还剩 {} 步没做\n",
                    total.saturating_sub(done)
                ),
                PlanStatus::Active => String::new(),
            };
            artifact_lines.push_str(&line);
        }
        let design_line = self
            .state
            .artifacts
            .design_spec
            .as_deref()
            .map(|spec| format!("- 设计说明：`{}`\n", self.ws.relative_display(spec)))
            .unwrap_or_default();
        let changelog_acceptance = if self.ws.acceptance_doc().is_file() {
            format!(
                "- 验收标准：`{}`\n",
                self.ws
                    .relative_display(&self.ws.acceptance_doc().display().to_string())
            )
        } else {
            String::new()
        };
        let acceptance_step = if self.ws.acceptance_doc().is_file() {
            format!("1. 打开 `{docs_dir}/ACCEPTANCE.md`，逐条对照。\n")
        } else {
            "1. 按 `assign/ASSIGN.md` 的任务要求逐条对照（本次没有验收标准文档）。\n".to_string()
        };
        let content = format!(
            "# 交付摘要\n\n\
             - 任务：{}（{}）\n\
             - 会话数据目录：`{}`\n\
             - 代码工作目录：`{code_dir}`\n\
             - 检查结论：通过\n\
             - 打回次数：{}\n\
             - 完成时间：{}\n\n\
             ## 产物\n\n\
{artifact_lines}\
             - 代码目录：`{code_dir}`（{} 个文件，{:.1} KB）\n\
             - 开发报告：`{dev_report}`\n\
             - 检查报告：{}\n\
             - 时间线：`logs/timeline.md`\n\n\
             ## 如何验收\n\n\
{acceptance_step}\
             2. 在 `{code_dir}` 按 `{run_guide}` 的「如何运行」启动，实际点一遍。\n\n\
             ## 代码文件示例\n\n{}\n",
            self.state.title,
            self.state.task_id,
            self.ws.display_root(),
            self.state.reject_count,
            delivered_at,
            code.files,
            code.bytes as f64 / 1024.0,
            review_list,
            if code.sample.is_empty() {
                "（代码目录没有可统计的文件）".to_string()
            } else {
                code.sample
                    .iter()
                    .map(|name| format!("- `{code_dir}/{name}`"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        );

        self.ws
            .ensure_report_dir()
            .with_context(|| "创建报告目录失败")?;
        let delivery_path = self.ws.delivery_path();
        std::fs::write(&delivery_path, &content)
            .with_context(|| format!("写入 {} 失败", delivery_path.display()))?;
        let entry = format!(
            "## 需求「{}」\n\n\
             - 完成时间：{}\n\
{changelog_acceptance}\
{design_line}\
             - 交付摘要：`{delivery_rel}`\n\
             - 代码目录：`{code_dir}`（{} 个文件，{:.1} KB）\n\
             - 检查报告：`{}`\n",
            self.state.title,
            delivered_at,
            code.files,
            code.bytes as f64 / 1024.0,
            review_list
        );
        self.ws
            .append_changelog(&format!("需求 {}", delivered_at), &entry)?;
        self.state.artifacts.delivery = Some(delivery_path.display().to_string());
        self.state.artifacts.code_dir = Some(self.ws.code_display());
        self.save()?;

        self.reporter.stage("交付完成");
        self.reporter.info(&format!(
            "任务：{}（{}）",
            self.state.task_id, self.state.title
        ));
        self.reporter
            .info(&format!("会话数据目录：{}", self.ws.display_root()));
        self.reporter.info(&format!(
            "代码目录：{}（{} 个文件，{:.1} KB）；打回 {} 次",
            self.ws.code_display(),
            code.files,
            code.bytes as f64 / 1024.0,
            self.state.reject_count
        ));
        self.reporter.info(&format!(
            "交付摘要：{}",
            self.ws.report_relative() + "/DELIVERY.md"
        ));
        self.append_event(&format!(
            "交付完成：检查通过，共打回 {} 次。交付摘要见 `{}`。",
            self.state.reject_count, delivery_rel
        ));
        // 交付是三个终态里最值得推手机的一条：用户离开电脑时也能知道做完了。
        self.notify(
            "done",
            &format!(
                "「{}」已完成并交付，交付摘要见 {delivery_rel}",
                self.state.title
            ),
            &self.state.status.label(),
        );
        Ok(())
    }

    /// 直接测试完成后的 PM 分析回合：读报告、向用户说明问题与方案建议。
    ///
    /// 这个回合不收尾交付，也不打回；回复完仍停在讨论态，等用户决定是否派开发。
    pub async fn analyze_test_result(&mut self, rendered: prompts::RenderedPrompt) -> Result<()> {
        self.state.begin_job("test-result", "pm");
        self.save()?;
        let result = self.run_pm("test-result", rendered).await;
        self.state.end_job();
        self.save()?;
        let result = result.context("调用 PM 分析测试结果失败")?;
        if result.cancelled {
            self.manual_stop("PM 测试结果分析", "", result.cancelled_by.as_deref())?;
            return Ok(());
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        let reply = result.final_text.trim();
        if !reply.is_empty() {
            self.append_chat(ChatMessage::new("pm", reply));
        }
        Ok(())
    }

    /// 检查通过后，让 PM 亲自向用户汇报「做完了」。
    ///
    /// 用同一个 PM 会话续聊一轮：提示词里交代已交付、关键产物在哪，
    /// 让 PM 输出一段给用户看的自然语言总结，并写进聊天记录。
    async fn report_delivery(&mut self) -> Result<()> {
        let review_list = if self.state.artifacts.reviews.is_empty() {
            "（无）".to_string()
        } else {
            self.state
                .artifacts
                .reviews
                .iter()
                .map(|p| format!("`{}`", self.ws.relative_display(p)))
                .collect::<Vec<_>>()
                .join("、")
        };
        let report_file = self.ws.latest_dev_report().display().to_string();
        let first_report = self.ws.dev_report_with_run_guide().display().to_string();
        let rendered = prompts::render_meta(
            "pm_deliver",
            prompts::PM_DELIVER,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("REVIEW_LIST", &review_list),
                ("REPORT_FILE", &report_file),
                ("FIRST_REPORT_FILE", &first_report),
            ],
        );
        self.state.begin_job("deliver", "pm");
        self.save()?;
        let result = self.run_pm("deliver", rendered).await;
        self.state.end_job();
        self.save()?;
        let result = match result {
            Ok(result) => result,
            Err(err) => {
                self.reporter
                    .warn_agent("pm", &format!("调用 PM 汇报失败：{err:#}"));
                return Ok(());
            }
        };
        if result.cancelled {
            return Ok(());
        }
        if let Some(err) = &result.error {
            self.reporter.warn_agent("pm", err);
        }
        let reply = result.final_text.trim();
        if !reply.is_empty() {
            self.append_chat(ChatMessage::new("pm", reply));
        }
        Ok(())
    }
}

/// 阶段进入/完成事件：让用户在聊天里看到关键流转。
fn stage_event_text(from: StageStatus, to: StageStatus, reason: &str) -> Option<String> {
    match to {
        StageStatus::DocsGenerating => Some("PM 开始整理需求文档。".to_string()),
        StageStatus::Prototyping => Some("PM 开始画原型图。".to_string()),
        StageStatus::ContextGenerating => Some("PM 开始通读项目，生成项目说明书。".to_string()),
        StageStatus::DevRunning => Some("开发开始实现。".to_string()),
        StageStatus::Reviewing => {
            if from == StageStatus::DevFixing {
                Some("开发完成修复，PM 开始复审。".to_string())
            } else {
                Some("开发完成，PM 开始检查。".to_string())
            }
        }
        StageStatus::Testing => Some("检查通过，测试开始按用例验收。".to_string()),
        StageStatus::DevFixing => Some(if reason.contains("测试") {
            format!("测试未通过，开发开始修复：{reason}")
        } else {
            format!("检查未通过，开发开始修复：{reason}")
        }),
        StageStatus::Delivered => {
            if from == StageStatus::Reviewing {
                Some("检查通过，已自动交付。".to_string())
            } else {
                // 重试补答等路径回到交付态不该再宣称一次「已交付」。
                None
            }
        }
        _ => None,
    }
}

/// 打回次数是否已经触到上限。
///
/// 目标模式不设上限：目标就是「一直做到达成为止」，要不要停由 PM 判断，
/// 用户随时可以手动停止；普通模式保留上限，避免无人值守时反复打回空转。
///
/// 用 `>=`：打满 `max` 次就停，不再发起第 `max + 1` 次派单。用户要的是
/// 「第 3 次打回之后、准备第 4 次之前停」。
/// 本轮是否因输出/上下文被截断：旧无头 pi 报 `length`，ACP 把同一情况映射成
/// `stopReason: max_tokens` / `max_turn_requests`。命中时弃用开发会话，下次从新会话开始。
fn is_output_truncated(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("length")
        || lower.contains("max_tokens")
        || lower.contains("max_turn_requests")
        || lower.contains("max output")
}

fn reject_limit_reached(reject_count: u32, max: u32) -> bool {
    reject_count >= max
}

/// 三份文档在会话目录里的相对路径，供 `ChatMessage.files` 使用。
///
/// `dir` 必须来自 `TaskWorkspace::docs_relative()`：它会自动选中老会话的
/// `docs/iterations/REQ-00x/`，写死 `docs` 会让那批会话的按钮指到空目录。
fn doc_attachment_list(dir: &str) -> Vec<String> {
    ["REQUIREMENT.md", "ACCEPTANCE.md", "HANDOFF.md"]
        .into_iter()
        .map(|name| format!("{dir}/{name}"))
        .collect()
}

/// 从检查报告里取出给开发的施工单，供修复提示词直接注入。
///
/// 新格式优先取 `## 本轮开发指令`；旧会话没有这一段时回退到
/// `## 下一轮安排`；再退一步只取 `## 不通过项`，保证升级前卡住的会话
/// 仍能继续修，而不是把整份检查报告（含审计裁定和其他建议）塞给开发。
/// 返回的是小节正文，不含标题；找不到可用内容时返回 None。
fn extract_dev_instruction(review: &str) -> Option<String> {
    const HEADINGS: [&str; 4] = [
        "## 本轮开发指令",
        "## 下一轮安排",
        "## 不通过项（必须修复）",
        "## 不通过项",
    ];

    for heading in HEADINGS {
        let Some(start) = review.find(heading) else {
            continue;
        };
        let rest = review[start + heading.len()..].trim_start_matches(['\r', '\n']);
        let end = rest
            .find("\n## ")
            .or_else(|| rest.find("\n下一步："))
            .or_else(|| rest.find("\nCHECK:"))
            .unwrap_or(rest.len());
        let body = rest[..end].trim();
        if !body.is_empty() {
            return Some(body.to_string());
        }
    }

    None
}

/// 把 PM 结束任务的回复压成一条短摘要：去掉协议用的“下一步”行和 Markdown 装饰。
///
/// PM 的最终回复第一行通常是 `下一步：结束任务`，它属于框架协议，不该出现在
/// 状态横幅和事件里；真正的“卡在哪/为什么”在后面。清完为空时给兜底文案。
fn end_summary(reply: &str) -> String {
    let visible = reply
        .lines()
        .filter(|line| !line.contains("下一步"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace("**", "")
        .replace('`', "");
    let summary = protocol::one_line(visible.trim(), 80);
    if summary.trim().is_empty() {
        "PM 决定结束任务".to_string()
    } else {
        summary
    }
}

/// 去掉 PM 收尾文本里的 `DOCS: DONE` 标记，用于贴进聊天记录。
///
/// 这个标记是写给调度器看的（`pm_docs.md` 要求最后一行单独输出），
/// 留在给用户看的正文里只会造成困惑。清完为空时返回空串，
/// 由调用方决定用哪句兜底文案。
fn docs_summary(text: &str) -> String {
    text.replace("DOCS: DONE", "").trim().to_string()
}

/// 渲染长跑进程规则片段（正文在 backend/prompts/background_rule.md）：
/// `exec_base` 指向 `/control/exec`。PM 与开发共用一份措辞，避免两边说法漂移。
fn background_rule(exec_base: &str, token: &str) -> String {
    prompts::render(
        prompts::BACKGROUND_RULE,
        &[("EXEC_BASE", exec_base), ("TOKEN", token)],
    )
}

/// 路径转正斜杠展示：Windows 的 `Path::display()` 给反斜杠，
/// 而前端拼接、`/api/file` 地址、台账展示一律按正斜杠处理。
fn display_forward(path: &std::path::Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// 渲染 PM 控制接口说明（正文在 backend/prompts/control_rule.md），
/// 内部嵌套已渲染的长跑进程规则。
fn control_rule(base: &str, token: &str, docs_dir: &str, task_dir: &str) -> String {
    // 测试用例一律给绝对路径：模型按项目根拼相对路径会把文件写错地方。
    let tests_file = format!(
        "{}/{}/TESTS.md",
        task_dir.trim_end_matches('/'),
        docs_dir.trim_matches('/')
    );
    prompts::render(
        prompts::CONTROL_RULE,
        &[
            ("BASE", base),
            ("TOKEN", token),
            ("DOCS_DIR", docs_dir),
            ("TASK_DIR", task_dir),
            ("TESTS_FILE", &tests_file),
            (
                "BACKGROUND_RULE",
                &background_rule(&format!("{base}/exec"), token),
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::PlanStep;

    /// 开发跑着时改的模型不能被后续阶段落盘写回旧值，其余字段照旧用 Runner 的。
    #[test]
    fn save_keeps_user_agents_from_disk() {
        let mut disk = TaskState::new("task-agent", "模型", 5);
        disk.dev_model = Some("deepseek-v4.1-flash".to_string());
        disk.pm_model = Some("shangtang/glm-5.3".to_string());
        disk.dev_cli = Some(CliKind::Codebuddy);

        let mut next = TaskState::new("task-agent", "模型", 5);
        next.dev_model = Some("旧模型".to_string());
        next.status = StageStatus::DevRunning;

        let merged = merge_external_fields_from_disk(next, &disk);
        assert_eq!(merged.dev_model.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(merged.pm_model.as_deref(), Some("shangtang/glm-5.3"));
        assert_eq!(merged.dev_cli, Some(CliKind::Codebuddy));
        // 阶段字段仍然来自 Runner 自己的状态。
        assert_eq!(merged.status, StageStatus::DevRunning);
    }

    /// 测试 CLI 首次绑定由 Runner 在进测试阶段时写入：磁盘上还没有（None）时
    /// 不能被合并回 None，否则只改测试模型也会被当成换 CLI 把测试会话清掉。
    #[test]
    fn save_keeps_runner_bound_test_cli_when_disk_lacks_it() {
        let disk = TaskState::new("task-test-cli", "测试绑定", 5);
        let mut next = TaskState::new("task-test-cli", "测试绑定", 5);
        next.test_cli = Some(CliKind::Codebuddy);

        let merged = merge_external_fields_from_disk(next, &disk);
        assert_eq!(merged.test_cli, Some(CliKind::Codebuddy));
    }

    /// 用户手动暂停保留角色会话；只有 PM 通过控制接口叫停才弃用会话换新。
    #[test]
    fn user_pause_keeps_role_session_and_pm_stop_discards_it() {
        assert!(!cancel_discards_session(Some("user")));
        assert!(!cancel_discards_session(None));
        assert!(cancel_discards_session(Some("pm")));
    }

    /// 任务执行中开启的目标不能被这个任务收尾时的落盘写没：Runner 手里那份
    /// 状态是「开启之前」的快照，`goal` 还是 None。
    #[test]
    fn save_keeps_goal_set_during_a_running_task() {
        let mut disk = TaskState::new("task-goal", "目标", 5);
        disk.start_goal("做一个记账页面");

        let mut next = TaskState::new("task-goal", "目标", 5);
        next.status = StageStatus::DevRunning;
        assert!(next.goal.is_none(), "Runner 手里是开启前的快照");

        let merged = merge_external_fields_from_disk(next, &disk);
        assert!(merged.goal_active());
        assert_eq!(merged.goal.as_ref().unwrap().text, "做一个记账页面");
    }

    /// 任务执行中提交的清单不能被这个任务收尾时的落盘写没：Runner 手里那份
    /// 状态是「提交之前」的快照，`plan` 还是 None。
    #[test]
    fn save_keeps_plan_set_during_a_running_task() {
        let mut disk = TaskState::new("task-plan", "清单", 5);
        disk.start_plan(vec![PlanStep {
            id: 0,
            title: "第一步".to_string(),
            acceptance: Some("AC-1".to_string()),
            status: StepStatus::Pending,
            evidence: Vec::new(),
            note: String::new(),
            done_at: None,
            dev_round: None,
            review_no: None,
        }]);

        let mut next = TaskState::new("task-plan", "清单", 5);
        next.status = StageStatus::DevRunning;
        assert!(next.plan.is_none(), "Runner 手里是提交前的快照");

        let merged = merge_external_fields_from_disk(next, &disk);
        assert!(merged.plan_active());
        assert_eq!(merged.plan.as_ref().unwrap().steps.len(), 1);
        assert_eq!(
            merged.plan.as_ref().unwrap().steps[0].acceptance.as_deref(),
            Some("AC-1")
        );
    }

    /// 打回上限对普通模式与目标模式一视同仁：打满上限就停一轮让 PM 反思重排。
    ///
    /// `>=` 语义：打满上限就停，不再发起第 `max + 1` 次派单。
    #[test]
    fn reject_limit_applies_to_goal_mode_too() {
        assert!(reject_limit_reached(5, 5));
        assert!(reject_limit_reached(6, 5));
        assert!(!reject_limit_reached(4, 5));
    }

    /// 目标在别处结束后，长任务收尾落盘也不能把它写回「进行中」。
    #[test]
    fn save_keeps_goal_ended_elsewhere() {
        let mut disk = TaskState::new("task-goal-done", "目标", 5);
        disk.start_goal("做一个记账页面");
        disk.end_goal("目标已达成");

        let mut next = TaskState::new("task-goal-done", "目标", 5);
        next.start_goal("做一个记账页面");

        let merged = merge_external_fields_from_disk(next, &disk);
        assert!(!merged.goal_active());
        assert_eq!(
            merged.goal.as_ref().unwrap().ended_reason.as_deref(),
            Some("目标已达成")
        );
    }

    /// Runner 自己写的字段不能被落盘合并用磁盘旧值覆盖：正式测试轮次、
    /// 本轮预期报告都要真实落到 state.json。
    #[test]
    fn runner_save_keeps_formal_test_rounds_and_expected_reports() {
        let base = std::env::temp_dir().join(format!(
            "ai-team-save-owned-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, Some("ws-1"), Some("保存")).unwrap();
        let cfg = LoadedConfig {
            config: crate::config::Config::default(),
            path: base.join("config.json"),
            base_dir: base.clone(),
            existed: false,
            store: crate::store::SettingsStore::new(base.join("ai-team.db")),
        };
        let mut runner = Runner::start_session(&cfg, ws.clone(), "保存", None, "").unwrap();
        runner.state.formal_test_rounds = vec![1, 2];
        runner.state.dev_expected_report = Some("report/REPORT-3.md".to_string());
        runner.state.test_expected_report = Some("report/TEST-2.md".to_string());
        runner.save().unwrap();
        let disk = TaskState::load(&ws.state_path()).unwrap();
        assert_eq!(disk.formal_test_rounds, vec![1, 2]);
        assert_eq!(
            disk.dev_expected_report.as_deref(),
            Some("report/REPORT-3.md")
        );
        assert_eq!(
            disk.test_expected_report.as_deref(),
            Some("report/TEST-2.md")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 开发/测试提示词只带各自的角色令牌，不能泄露 PM 的 control.token。
    #[test]
    fn role_briefs_do_not_leak_pm_control_token() {
        let base = std::env::temp_dir().join(format!(
            "ai-team-brief-token-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, Some("ws-1"), Some("令牌")).unwrap();
        let cfg = LoadedConfig {
            config: crate::config::Config::default(),
            path: base.join("config.json"),
            base_dir: base.clone(),
            existed: false,
            store: crate::store::SettingsStore::new(base.join("ai-team.db")),
        };
        let mut runner = Runner::start_session(&cfg, ws.clone(), "令牌", None, "").unwrap();
        let dev_brief = runner.dev_brief().unwrap();
        let test_brief = runner.test_brief().unwrap();
        let pm_token = runner.state.control_token.clone();
        let dev_token = runner.state.dev_control_token.clone();
        let test_token = runner.state.test_control_token.clone();
        assert!(!pm_token.is_empty());
        assert!(
            !dev_brief.contains(&pm_token),
            "开发提示词泄露了 PM 控制令牌"
        );
        assert!(
            !test_brief.contains(&pm_token),
            "测试提示词泄露了 PM 控制令牌"
        );
        assert!(dev_brief.contains(&dev_token));
        assert!(test_brief.contains(&test_token));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 全量回放标记在聊天收尾时必须落盘清掉，否则每轮都回放全部历史。
    #[test]
    fn chat_save_persists_cleared_full_replay_flag() {
        let base = std::env::temp_dir().join(format!("ai-team-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = TaskWorkspace::create_in(&base, 1, Some("ws-1"), Some("回放")).unwrap();
        let cfg = LoadedConfig {
            config: crate::config::Config::default(),
            path: base.join("config.json"),
            base_dir: base.clone(),
            existed: false,
            store: crate::store::SettingsStore::new(base.join("ai-team.db")),
        };
        let mut runner = Runner::start_session(&cfg, ws.clone(), "回放", None, "").unwrap();

        // 模拟换 PM agent：API 层把标记写进 state.json。
        runner.state.reset_pm_session(CliKind::Codebuddy);
        runner.save().unwrap();
        assert!(TaskState::load(&ws.state_path()).unwrap().pm_full_replay);

        // 聊天轮用完标记后清掉并落盘；聊天模式的 save 只合并白名单字段。
        runner.set_chat_mode(true);
        runner.state.pm_full_replay = false;
        runner.save().unwrap();
        assert!(!TaskState::load(&ws.state_path()).unwrap().pm_full_replay);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stage_events_cover_flow() {
        assert!(
            stage_event_text(StageStatus::DocsGenerating, StageStatus::DevRunning, "").is_some()
        );
        assert!(stage_event_text(StageStatus::DevRunning, StageStatus::Reviewing, "").is_some());
        assert!(stage_event_text(StageStatus::Reviewing, StageStatus::Delivered, "").is_some());
        assert!(stage_event_text(StageStatus::Chatting, StageStatus::Chatting, "").is_none());
    }

    /// 重试补答等路径回到交付态不是交付：再喊一次「已自动交付」会让人以为又交付了一遍。
    #[test]
    fn retry_path_does_not_announce_delivery() {
        assert!(stage_event_text(StageStatus::Delivered, StageStatus::Delivered, "补答").is_none());
        assert!(stage_event_text(StageStatus::Chatting, StageStatus::Chatting, "").is_none());
    }

    /// 打回事件要按真实原因说：测试失败不能说成「检查未通过」。
    #[test]
    fn dev_fixing_event_reports_actual_cause() {
        let check = stage_event_text(
            StageStatus::Reviewing,
            StageStatus::DevFixing,
            "第 1 次打回修复",
        )
        .unwrap();
        assert!(check.contains("检查未通过"));
        let test = stage_event_text(
            StageStatus::Reviewing,
            StageStatus::DevFixing,
            "第 1 次打回修复（测试未通过）",
        )
        .unwrap();
        assert!(test.contains("测试未通过"));
        assert!(!test.contains("检查未通过"));
    }

    /// 长跑进程规则必须给出可抄的托管接口，且占位符全部替换干净。
    #[test]
    fn background_rule_points_at_exec_endpoint() {
        let rule = background_rule("http://127.0.0.1:8787/api/tasks/t-1/control/exec", "tok");
        assert!(rule.contains("http://127.0.0.1:8787/api/tasks/t-1/control/exec/stop"));
        assert!(rule.contains("X-AiTeam-Token: tok"));
        assert!(rule.contains("npm run dev"));
        assert!(
            rule.contains("\"port\""),
            "启动示例要带 port，否则 agent 不会传"
        );
        // 只给前端例子时，后端服务容易被当成「不是 web 服务」而漏填。
        assert!(rule.contains("cargo run"), "后端场景也要有例子");
        assert!(rule.contains("必须带"), "port 要写成硬性要求，不能是可选项");
        assert!(
            !rule.contains("不知道端口就不填"),
            "不能留「不知道就不填」的免责口子"
        );
        assert!(!rule.contains("{{"));
    }

    /// 控制说明里的 curl 示例必须单行：折行会把 \n 拆成真实换行，模型照抄会坏。
    #[test]
    fn control_rule_curl_examples_keep_escaped_newline() {
        let rule = control_rule(
            "http://127.0.0.1:8787/api/tasks/t-1/control",
            "tok",
            "D",
            "T",
        );
        assert!(rule.contains("-w '\\n%{http_code}'"));
        assert!(
            !rule.contains("-w '\n%{http_code}'"),
            "示例里出现了真实换行"
        );
        assert!(rule.contains("accept_test_risk"));
    }

    /// PM 的控制接口说明里要有「起服务」这一档，否则用户说「跑起来」时它会卡住。
    #[test]
    fn control_rule_explains_background_processes() {
        let rule = control_rule(
            "http://127.0.0.1:8787/api/tasks/t-1/control",
            "tok",
            "D",
            "T",
        );
        assert!(rule.contains("起服务"));
        assert!(rule.contains("/control/exec"));
        assert!(!rule.contains("{{"));
    }

    /// 新语义：控制接口里没有 pause/resume，只有 stop；换单走 /dev 直派。
    #[test]
    fn control_rule_has_no_pause_resume_and_explains_replace() {
        let rule = control_rule("http://127.0.0.1:8787", "t", "D", "T");
        assert!(!rule.contains("/pause"));
        assert!(!rule.contains("/resume"));
        assert!(rule.contains("/stop"));
        assert!(rule.contains("直接调 `/dev` 派新单"));
    }

    /// 202 /dev 立即生效：控制接口说明里不许出现“已生成/已完成”这种越权结论。
    #[test]
    fn control_rule_never_claims_completion_on_202() {
        let rule = control_rule("http://127.0.0.1:8787", "t", "D", "T");
        assert!(rule.contains("立即生效"));
        assert!(!rule.contains("原型已生成，请审核"));
        assert!(!rule.contains("文档已生成，请审核"));
        assert!(!rule.contains("可以说「已交给开发」"));
    }

    /// 长任务时序：一轮只能挂一个 PM 长任务，调用后立即结束本轮（不能轮询自锁）；
    /// 文档/原型完成不会自动续跑，避免 PM 又承诺「会自动跑」结果把任务停在讨论态。
    #[test]
    fn control_rule_serializes_pm_long_tasks() {
        let rule = control_rule("http://127.0.0.1:8787", "t", "D", "T");
        assert!(rule.contains("同一轮只登记一个 PM 长任务"));
        assert!(rule.contains("不要 `sleep`、不要轮询"));
        assert!(rule.contains("不会自动唤醒你"));
        assert!(rule.contains("不会自动续跑"));
    }

    /// 文档附件：三份、相对会话目录、指向 `docs_relative()` 选中的目录。
    ///
    /// 这条锁的是「文档写完必须给出可点按钮」这个契约——`announce_docs`
    /// 曾经在 7ae6b0c 重构时被整个删掉，用户侧表现为按钮凭空消失，
    /// 而当时没有任何测试会失败。
    #[test]
    fn doc_attachments_cover_three_docs_under_docs_dir() {
        let files = doc_attachment_list("docs");
        assert_eq!(files.len(), 3);
        assert_eq!(files[0], "docs/REQUIREMENT.md");
        assert_eq!(files[1], "docs/ACCEPTANCE.md");
        assert_eq!(files[2], "docs/HANDOFF.md");

        // 老会话的迭代目录也要跟着走，不能写死 docs/。
        let legacy = doc_attachment_list("docs/iterations/REQ-002");
        assert_eq!(legacy[0], "docs/iterations/REQ-002/REQUIREMENT.md");
        assert!(legacy.iter().all(|path| path.ends_with(".md")));
        assert!(legacy.iter().all(|path| !path.contains("{{")));
    }

    /// 新格式只取施工单，不把审计依据、下一步和 CHECK 注入开发提示词。
    #[test]
    fn dev_instruction_extracts_only_the_brief() {
        let review = "# 第 1 次检查报告\n\n\
                      ## 本轮开发指令\n\n\
                      ### 目标\n把 AC-4 修到通过。\n\n\
                      ### 本轮先做（最多 3 件）\n1. 跑 A/B。\n\n\
                      ## 决策依据（审计）\n因为日志显示 sweep 先触发。\n\n\
                      下一步：打回开发\n\nCHECK: FAIL\n";
        let instruction = extract_dev_instruction(review).unwrap();
        assert!(instruction.contains("### 目标"));
        assert!(instruction.contains("跑 A/B"));
        assert!(!instruction.contains("决策依据"));
        assert!(!instruction.contains("下一步"));
        assert!(!instruction.contains("CHECK"));
    }

    /// 旧会话只有「下一轮安排」时仍能打回，避免升级后卡住历史任务。
    #[test]
    fn dev_instruction_falls_back_to_legacy_plan() {
        let review = "## 下一轮安排\n\n- 修 AC-4\n\n下一步：打回开发\n\nCHECK: FAIL\n";
        let instruction = extract_dev_instruction(review).unwrap();
        assert!(instruction.contains("修 AC-4"));
        assert!(!instruction.contains("CHECK"));
    }

    /// 连旧计划都没有时，只取不通过项，绝不把整份检查报告塞给开发。
    #[test]
    fn dev_instruction_falls_back_to_failed_items() {
        let review = "## 逐条判定\n\n| AC-1 | 不通过 |\n\n\
                      ## 不通过项（必须修复）\n\n- AC-1：没有构建\n\n\
                      ## 其他建议\n\n- 给用户看的\n\nCHECK: FAIL\n";
        let instruction = extract_dev_instruction(review).unwrap();
        assert!(instruction.contains("AC-1"));
        assert!(!instruction.contains("其他建议"));
        assert!(!instruction.contains("逐条判定"));
    }

    /// 结束任务的状态摘要不能把协议行 `下一步：结束任务` 带进横幅。
    #[test]
    fn end_summary_skips_next_step_line() {
        let reply =
            "**下一步：结束任务**\n\n**卡在哪**：验收标准互相矛盾。\n\n**建议**：请删掉 AC-1。\n";
        let summary = end_summary(reply);
        assert!(!summary.contains("下一步"));
        assert!(summary.contains("卡在哪"));
        assert!(summary.contains("AC-1"));
        assert_eq!(end_summary("下一步：结束任务"), "PM 决定结束任务");
    }

    /// 贴给用户看的收尾文本不该带 `DOCS: DONE` 这种调度器标记。
    #[test]
    fn docs_summary_strips_marker_and_trims() {
        let summary = docs_summary("三份文档已写入 `docs/`：\n- REQUIREMENT.md\n\nDOCS: DONE\n");
        assert!(summary.contains("REQUIREMENT.md"));
        assert!(!summary.contains("DOCS: DONE"));
        assert!(!summary.ends_with('\n'));
        assert_eq!(docs_summary("DOCS: DONE"), "");
        assert_eq!(docs_summary(""), "");
    }

    /// 端到端：`announce_docs` 必须真的把三份附件写进 `chat.jsonl`，
    /// 而不是只写一句纯文本——这正是 7ae6b0c 之后用户看到的症状。
    #[test]
    fn announce_docs_writes_clickable_attachments() {
        let base = std::env::temp_dir().join(format!(
            "ai-team-announce-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let ws = TaskWorkspace::create_in(&base, 1, Some("ws-1"), Some("测试会话")).unwrap();
        // 文档目录与三份文件都要真实存在，否则按钮会指向空路径。
        std::fs::create_dir_all(ws.docs_dir()).unwrap();
        for path in [ws.requirement_doc(), ws.acceptance_doc(), ws.handoff_doc()] {
            std::fs::write(&path, "# 标题\n\n正文占位，长度足够通过非空校验。\n").unwrap();
        }

        let cfg = LoadedConfig {
            config: crate::config::Config::default(),
            path: base.join("config.json"),
            base_dir: base.clone(),
            existed: false,
            store: crate::store::SettingsStore::new(base.join("ai-team.db")),
        };
        let mut runner = Runner::start_session(&cfg, ws.clone(), "测试会话", None, "").unwrap();
        runner.announce_docs("三份文档已经写好了。", "已写入 docs/。");

        let messages = chat::load(&ws.chat_path());
        let with_files = messages
            .iter()
            .find(|msg| !msg.files.is_empty())
            .expect("必须有一条带附件的消息，否则前端没有按钮可渲染");
        assert_eq!(with_files.role, "pm", "附件挂在 PM 气泡上");
        assert_eq!(with_files.files, doc_attachment_list("docs"));
        assert!(with_files.text.contains("三份文档已经写好了"));
        assert!(with_files.text.contains("已写入 docs/"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_truncated_turns_from_headless_and_acp_reasons() {
        // 旧无头 pi 报 length；ACP 把同一情况映射成 stopReason: max_tokens / max_turn_requests。
        assert!(is_output_truncated(
            "agent 以非正常原因结束本轮（stopReason: max_tokens）"
        ));
        assert!(is_output_truncated("stopReason: max_turn_requests"));
        assert!(is_output_truncated("output length exceeded"));
        assert!(!is_output_truncated("ACP agent 连接已关闭"));
        assert!(!is_output_truncated("工具执行失败"));
    }
}
