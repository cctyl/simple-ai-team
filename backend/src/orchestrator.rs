//! 状态机主循环：文档 -> 开发 -> 检查 -> 打回修复 -> 交付/待验收。
//!
//! `run()` 保留第一期的 CLI 一条命令闭环；`Runner` 把各阶段拆成可单独调用的方法，
//! 供 Web 服务按用户操作逐步推进。

use crate::agent::{self, AgentCommandPlan, AgentInvocation, AgentKind, AgentRunResult, Session};
use crate::chat::{self, ChatMessage};
use crate::config::{
    CliKind, DEFAULT_DEV_TIMEOUT_MINUTES, DEFAULT_PM_TIMEOUT_MINUTES, LoadedConfig,
};
use crate::prompts;
use crate::protocol::{self, CheckVerdict};
use crate::state::{
    ActionKind, ActionProposal, ChangeKind, ChangeProposal, ChangeStatus, IterationKind,
    StageStatus, TaskState, timestamp,
};
use crate::timeline::{EventBus, Reporter};
use crate::workspace::TaskWorkspace;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::watch;

/// 手动暂停后的恢复提示：告诉同一个会话“刚才被中断”，不要从空目录重来。
const RESUME_NOTE: &str = "\n\n# 恢复说明\n\n上一轮本阶段被用户手动暂停，进程被终止。之前的会话记录和磁盘文件仍然保留，可能已经有部分完成内容。\n现在继续执行当前阶段：先检查现有代码、文档和报告，确认哪些已完成、哪些未完成，从断点继续。不要重复已完成工作，也不要假设工作区是空的。\n";

/// 一条命令跑完的入口（CLI，行为与第一期一致）。
///
/// `ws` 由调用方按目标目录创建好（`TaskWorkspace::create_in`），
/// 调度器只负责把这条需求推到交付。
pub async fn run(
    loaded: &LoadedConfig,
    ws: TaskWorkspace,
    requirement: String,
    title: Option<String>,
    max_reject: Option<u32>,
    simulate_reject: u32,
) -> Result<TaskState> {
    let requirement = requirement.trim().to_string();
    if requirement.is_empty() {
        bail!(
            "需求内容为空。请用 --requirement / --requirement-file 传入，或直接从标准输入粘贴需求。"
        );
    }

    let title = title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| protocol::first_meaningful_line(&requirement, 40));
    std::fs::write(ws.root.join("logs/task.txt"), format!("{title}\n"))?;

    let reporter = Reporter::new(&ws.logs_dir())?;

    reporter.stage(&format!("任务 {} 开始", ws.task_id));
    if !loaded.existed {
        reporter.warn(&format!(
            "配置文件不存在（{}），本次使用内置默认值",
            loaded.path.display()
        ));
    }
    reporter.info(&format!("标题：{title}"));
    reporter.info(&format!("会话数据目录：{}", ws.display_root()));
    reporter.info(&format!("代码工作目录：{}", ws.code_display()));
    reporter.info(&format!(
        "Agent：PM={}，开发={}；模型：PM={}，开发={}；打回上限={}",
        loaded.config.pm.cli_kind(CliKind::Pi).label(),
        loaded.config.dev.cli_kind(CliKind::Codebuddy).label(),
        model_label(loaded.config.pm.model.as_deref()),
        model_label(loaded.config.dev.model.as_deref()),
        max_reject.unwrap_or(loaded.config.max_reject_count)
    ));

    let mut state = TaskState::new(
        &ws.task_id,
        &title,
        max_reject.unwrap_or(loaded.config.max_reject_count),
    );
    let input_path = ws.write_input(&title, &requirement)?;
    state.artifacts.input_requirement = Some(input_path.display().to_string());
    state.simulate_reject_left = simulate_reject;
    state.save(&ws.state_path())?;
    reporter.info("原始需求已落盘：input/REQUIREMENT.md");
    if simulate_reject > 0 {
        reporter.warn(&format!(
            "调试开关生效：前 {simulate_reject} 次检查会被强制判为 FAIL（用于验证打回修复链路）"
        ));
    }

    let mut runner = Runner::from_parts(loaded.clone(), ws, state, reporter);

    runner.generate_docs(None, StageStatus::DocsReady).await?;
    if runner.state.status == StageStatus::Paused {
        return Ok(runner.state);
    }

    runner.dev_and_review(StageStatus::Delivered).await?;
    if runner.state.status == StageStatus::Paused {
        return Ok(runner.state);
    }

    if runner.state.status == StageStatus::Delivered {
        if let Err(err) = runner.deliver() {
            runner
                .reporter
                .warn(&format!("写交付摘要失败（不影响交付判定）：{err:#}"));
        }
    }

    Ok(runner.state)
}

fn model_label(model: Option<&str>) -> &str {
    model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("CLI 默认")
}

/// 调试用：在检查报告末尾追加一个明确标注的模拟打回项，并让结论变成 FAIL。
fn append_simulated_reject(path: &Path, round: u32) -> Result<()> {
    let note = format!(
        "\n\n---\n\n## 调度器模拟打回项（测试用，非 PM 判定）\n\n\
         - SIM-{round}：请在项目工作目录新增 `FIX-VERIFY.md`，内容包含一行 `fix-ok`，\
         用于验证「打回 → 续聊修复 → 再次检查」链路。\n\n\
         CHECK: FAIL\n"
    );
    if path.is_file() {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let sanitized = existing.replace("CHECK: PASS", "CHECK: PASS（已被调度器模拟打回覆盖）");
        std::fs::write(path, format!("{sanitized}{note}"))?;
    } else {
        std::fs::write(path, format!("# 第 {round} 次检查报告\n{note}"))?;
    }
    Ok(())
}

fn docs_chat_reply(text: Option<&str>) -> String {
    let cleaned = text.unwrap_or("").replace("DOCS: DONE", "");
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "文档已按退回意见更新，请查看 docs/ 后确认。".to_string()
    } else {
        cleaned.to_string()
    }
}

/// 用户验收打回的对象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectTarget {
    /// 实现问题：开发续聊修复，再由 PM 复审。
    Dev,
    /// 需求/文档问题：PM 按意见重写文档，之后重新确认、开发、复审。
    Docs,
}

/// 可单步驱动的调度器。Web 服务每次操作打开一个 Runner，执行完即落盘。
pub struct Runner {
    cfg: LoadedConfig,
    pub ws: TaskWorkspace,
    pub state: TaskState,
    reporter: Arc<Reporter>,
    cancel: Option<watch::Receiver<bool>>,
}

impl Runner {
    pub fn open(cfg: &LoadedConfig, ws: TaskWorkspace, bus: Option<Arc<EventBus>>) -> Result<Self> {
        let state = TaskState::load(&ws.state_path())?;
        let reporter = match bus {
            Some(bus) => Reporter::with_bus(&ws.logs_dir(), &ws.task_id, bus)?,
            None => Reporter::new(&ws.logs_dir())?,
        };
        Ok(Self::from_parts(cfg.clone(), ws, state, reporter))
    }

    /// 新建一个 Web 会话（初始状态：需求讨论中）。
    pub fn start_session(
        cfg: &LoadedConfig,
        ws: TaskWorkspace,
        title: &str,
        bus: Option<Arc<EventBus>>,
    ) -> Result<Self> {
        let reporter = match bus {
            Some(bus) => Reporter::with_bus(&ws.logs_dir(), &ws.task_id, bus)?,
            None => Reporter::new(&ws.logs_dir())?,
        };
        let mut state = TaskState::new(&ws.task_id, title, cfg.config.max_reject_count);
        state.set_docs_dir(ws.docs_relative());
        let work_dir = ws.work_dir.as_deref().map(crate::workspace::display_path);
        state.set_workspace(ws.workspace_id.as_deref(), work_dir.as_deref());
        state.transition(StageStatus::Chatting, "创建会话");
        state.save(&ws.state_path())?;
        reporter.info("会话已创建，进入需求讨论");
        reporter.info(&format!("代码工作目录：{}", ws.code_display()));
        Ok(Self::from_parts(cfg.clone(), ws, state, reporter))
    }

    /// 已交付后开启下一轮需求。旧 REQ 的文档保持不动，新 REQ 使用新目录和新开发会话。
    pub fn start_iteration(
        &mut self,
        title: &str,
        requirement: &str,
        kind: IterationKind,
    ) -> Result<String> {
        let iteration_id = self.state.next_iteration_id();
        let docs_dir = format!("docs/iterations/{iteration_id}");
        self.ws.create_iteration_dir(&iteration_id)?;
        let iteration_id = self.state.begin_iteration(title, kind, docs_dir);
        self.save()?;
        self.ws.write_input(title, requirement)?;

        // 只记录一条应用事件，不冒充用户或 PM 的对话。
        let event = format!(
            "已创建 {iteration_id}「{title}」\n旧需求文档保持不变。需求已写入 input/REQUIREMENT.md，下一步：确认需求 → 生成文档。"
        );
        if let Err(err) = chat::append(&self.ws.chat_path(), &ChatMessage::new("event", &event)) {
            self.reporter
                .warn(&format!("写入新需求事件到聊天记录失败：{err}"));
        }
        self.reporter.info(&format!("已创建新需求 {iteration_id}"));
        Ok(iteration_id)
    }

    /// 新 REQ 创建后让 PM 自动接话；失败不阻塞 REQ 创建，用户仍可手动继续。
    pub async fn kickoff_iteration(&mut self, requirement: &str) {
        if let Err(err) = self.kickoff_iteration_inner(requirement).await {
            let message = format!("PM 开场讨论生成失败：{err:#}");
            self.reporter.warn(&message);
            let event = format!(
                "{} 已创建，但 PM 开场讨论生成失败。\n你可以直接在聊天里补充问题，或确认需求后点「生成文档」。",
                self.ws.active_iteration_id()
            );
            if let Err(chat_err) =
                chat::append(&self.ws.chat_path(), &ChatMessage::new("event", &event))
            {
                self.reporter
                    .warn(&format!("写入开场失败事件失败：{chat_err}"));
            }
        }
    }

    async fn kickoff_iteration_inner(&mut self, requirement: &str) -> Result<()> {
        if self.state.status != StageStatus::Chatting {
            bail!("当前状态不是需求讨论阶段：{}", self.state.status.label());
        }
        let messages = chat::load(&self.ws.chat_path());
        let kind = self
            .state
            .active_iteration()
            .map(|iteration| iteration.kind.label())
            .unwrap_or("需求")
            .to_string();
        let prompt = prompts::render(
            prompts::PM_KICKOFF,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("REQ_ID", &self.ws.active_iteration_id()),
                ("TITLE", &self.state.title),
                ("KIND", &kind),
                ("REQUIREMENT", requirement.trim()),
                ("HISTORY", &chat::transcript(&messages, 12)),
            ],
        );
        let result = self.run_pm("chat-kickoff", prompt).await?;
        if result.cancelled {
            bail!("用户手动暂停");
        }
        if let Some(err) = &result.error {
            bail!("{err}");
        }
        let reply = result.final_text.trim().to_string();
        if reply.is_empty() {
            bail!("PM 没有返回内容");
        }
        chat::append(&self.ws.chat_path(), &ChatMessage::new("pm", &reply))?;
        self.reporter.info("PM 已开启新需求讨论");
        Ok(())
    }

    fn from_parts(
        cfg: LoadedConfig,
        ws: TaskWorkspace,
        state: TaskState,
        reporter: Arc<Reporter>,
    ) -> Self {
        Self {
            cfg,
            ws,
            state,
            reporter,
            cancel: None,
        }
    }

    pub fn set_cancel(&mut self, cancel: watch::Receiver<bool>) {
        self.cancel = Some(cancel);
    }

    fn save(&self) -> Result<()> {
        self.state.save(&self.ws.state_path())
    }

    fn set_status(&mut self, to: StageStatus, reason: &str) -> Result<()> {
        let from = self.state.status;
        // 阶段一旦变化，旧的动作提案就失效，避免卡片跨阶段误执行。
        self.state.pending_action = None;
        self.state.transition(to, reason);
        self.save()?;
        if from != to {
            self.reporter
                .info(&format!("状态：{} → {}", from.label(), to.label()));
            if let Some(event) = stage_event_text(&self.ws.active_iteration_id(), from, to, reason)
            {
                self.append_event(&event);
            }
        }
        Ok(())
    }

    /// 把变更单写入 `changes/CHG-xxx.md`，便于事后追溯分类与执行结果。
    fn save_change_record(&self, change: &ChangeProposal) -> Result<()> {
        let dir = self.ws.changes_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建变更单目录失败：{}", dir.display()))?;
        let path = self.ws.change_path(&change.id);
        let result = change.result.as_deref().unwrap_or("（尚未执行）");
        let content = format!(
            "# {} {}\n\n\
             - 类型：{}\n\
             - 状态：{}\n\
             - 目标 REQ：{}\n\
             - 提交 git：{}\n\
             - 创建时间：{}\n\n\
             ## 用户要求\n\n{}\n\n\
             ## PM 判断理由\n\n{}\n\n\
             ## 执行结果\n\n{}\n",
            change.id,
            change.title,
            change.kind.label(),
            change.status.label(),
            self.ws.active_iteration_id(),
            if change.commit { "是" } else { "否" },
            change.created_at,
            change.requirement,
            change.reason,
            result
        );
        std::fs::write(&path, content)
            .with_context(|| format!("写入变更单失败：{}", path.display()))?;
        Ok(())
    }

    /// 写入一条应用事件。失败只告警，不阻断主流程。
    fn append_event(&mut self, text: &str) {
        if let Err(err) = chat::append(&self.ws.chat_path(), &ChatMessage::new("event", text)) {
            self.reporter
                .warn(&format!("写入系统事件到聊天记录失败：{err}"));
        }
    }

    /// 文档齐备后以 PM 口吻汇报「生成了哪些文件」，并把文件挂成可点击的附件，
    /// 用户在聊天里点一下就能弹窗看计划，不必再翻右侧「产物」。
    fn announce_docs(&self, note: &str) {
        let dir = self.ws.docs_relative();
        let files = vec![
            format!("{dir}/REQUIREMENT.md"),
            format!("{dir}/ACCEPTANCE.md"),
            format!("{dir}/HANDOFF.md"),
        ];
        let text = format!(
            "{note}\n\n\
             - 需求文档：`REQUIREMENT.md`\n\
             - 验收标准：`ACCEPTANCE.md`\n\
             - 交接说明：`HANDOFF.md`\n\n\
             点下面的文件名可以直接预览；要改哪里告诉我，没问题我就开始开发。"
        );
        if let Err(err) =
            chat::append(&self.ws.chat_path(), &ChatMessage::with_files("pm", &text, files))
        {
            self.reporter
                .warn(&format!("写入文档清单到聊天记录失败：{err}"));
        }
    }

    fn pause(&mut self, reason: impl Into<String>) -> Result<()> {
        let reason = reason.into();
        self.reporter.error(&reason);
        self.state.pause(reason);
        self.save()?;
        Ok(())
    }

    /// PM 使用的 CLI 类型：显式 `cli` 配置 > command 推断 > pi。
    fn pm_cli(&self) -> CliKind {
        self.cfg.config.pm.cli_kind(CliKind::Pi)
    }

    /// 开发使用的 CLI 类型：显式 `cli` 配置 > command 推断 > codebuddy。
    fn dev_cli(&self) -> CliKind {
        self.cfg.config.dev.cli_kind(CliKind::Codebuddy)
    }

    /// 按角色与 CLI 类型组合出 PM 的启动计划与会话策略。
    ///
    /// - PM+pi：沿用固定会话 ID（`<task-id>-pm`），`--session-id` 既建立也续聊；
    /// - PM+codebuddy：首次新会话，从事件流抓到的 ID 由 `run_pm` 回写台账，后续 `--resume`。
    fn pm_plan(&self, cli: CliKind) -> Result<AgentCommandPlan> {
        let session = match cli {
            CliKind::Pi => Session::Resume(self.state.pm_session_id.as_str()),
            CliKind::Codebuddy => {
                if self.state.pm_session_established() {
                    Session::Resume(self.state.pm_session_id.as_str())
                } else {
                    Session::New
                }
            }
        };
        match cli {
            CliKind::Pi => agent::pi::plan(&self.cfg.config.pm, &session),
            CliKind::Codebuddy => agent::codebuddy::plan(&self.cfg.config.pm, &session),
        }
    }

    async fn run_pm(&mut self, stage: &str, prompt: String) -> Result<AgentRunResult> {
        let cli = self.pm_cli();
        let plan = self.pm_plan(cli)?;
        self.run_pm_plan(cli, stage, plan, prompt).await
    }

    /// Ops 只允许文件工具，不允许 shell，避免 PM 自己执行 git 或危险命令。
    async fn run_pm_without_shell(
        &mut self,
        stage: &str,
        prompt: String,
    ) -> Result<AgentRunResult> {
        let cli = self.pm_cli();
        let mut plan = self.pm_plan(cli)?;
        match cli {
            // pi 的 find/grep/ls 默认关闭；显式启用文件工具，但不给 shell。
            CliKind::Pi => plan.args.extend(
                ["--tools", "read,write,edit,grep,find,ls"]
                    .iter()
                    .map(|item| item.to_string()),
            ),
            CliKind::Codebuddy => plan.args.extend(
                ["--disallowedTools", "Bash,PowerShell"]
                    .iter()
                    .map(|item| item.to_string()),
            ),
        }
        self.run_pm_plan(cli, stage, plan, prompt).await
    }

    async fn run_pm_plan(
        &mut self,
        cli: CliKind,
        stage: &str,
        plan: AgentCommandPlan,
        prompt: String,
    ) -> Result<AgentRunResult> {
        let invocation = AgentInvocation {
            kind: AgentKind::Pm,
            cli,
            stage: stage.to_string(),
            prompt,
            cwd: self.ws.root.clone(),
            log_dir: self.ws.logs_dir(),
            timeout_minutes: self
                .cfg
                .config
                .pm
                .timeout_minutes(DEFAULT_PM_TIMEOUT_MINUTES),
        };
        let result = agent::run(invocation, plan, &self.reporter, self.cancel.as_mut()).await?;
        // PM 换用 codebuddy 时会话 ID 来自事件流：首次抓到后立即落盘，保证后续续聊。
        if cli == CliKind::Codebuddy {
            if let Some(id) = result.session_id.clone() {
                if self.state.pm_session_id != id {
                    self.state.pm_session_id = id.clone();
                    self.save()?;
                    self.reporter.info(&format!("PM 会话 ID 已记录：{id}"));
                }
            }
        }
        Ok(result)
    }

    /// 按角色与 CLI 类型组合出开发的启动计划与会话策略。
    ///
    /// - Dev+codebuddy：沿用现有逻辑（New → 抓 ID → 打回 --resume，兜底 --continue）；
    /// - Dev+pi：每个迭代一个确定性会话 ID（`<task-id>-<REQ>-dev`），打回复修传同一 ID 即续聊。
    fn dev_plan(&mut self, session: Session<'_>) -> Result<AgentCommandPlan> {
        let cli = self.dev_cli();
        match cli {
            CliKind::Codebuddy => agent::codebuddy::plan(&self.cfg.config.dev, &session),
            CliKind::Pi => {
                let id = match &session {
                    Session::Resume(id) if !id.trim().is_empty() => (*id).to_string(),
                    _ => match self.state.dev_session_id.clone() {
                        Some(id) if !id.trim().is_empty() => id,
                        _ => {
                            let iteration = self.ws.active_iteration_id().to_string();
                            let id = format!("{}-{iteration}-dev", self.state.task_id);
                            self.state.set_dev_session(Some(id.clone()));
                            self.reporter.info(&format!("开发 pi 会话 ID：{id}"));
                            id
                        }
                    },
                };
                agent::pi::plan(&self.cfg.config.dev, &Session::Resume(&id))
            }
        }
    }

    async fn run_dev(
        &mut self,
        stage: &str,
        prompt: String,
        session: Session<'_>,
    ) -> Result<AgentRunResult> {
        let cli = self.dev_cli();
        let plan = self.dev_plan(session)?;
        let invocation = AgentInvocation {
            kind: AgentKind::Dev,
            cli,
            stage: stage.to_string(),
            prompt,
            // 开发直接在用户的项目目录里写代码，不在调度器的元数据目录里。
            cwd: self.ws.code_dir(),
            log_dir: self.ws.logs_dir(),
            timeout_minutes: self
                .cfg
                .config
                .dev
                .timeout_minutes(DEFAULT_DEV_TIMEOUT_MINUTES),
        };
        agent::run(invocation, plan, &self.reporter, self.cancel.as_mut()).await
    }

    /// 与 PM 聊一轮：落盘用户消息、调用 PM、落盘回复，返回回复文本。
    pub async fn chat(&mut self, message: &str) -> Result<String> {
        self.chat_inner(message, false).await
    }

    /// 开发执行中的只读聊天：不修改任务状态，也不写工作区文件。
    pub async fn chat_readonly(&mut self, message: &str) -> Result<String> {
        self.chat_inner(message, true).await
    }

    async fn chat_inner(&mut self, message: &str, readonly: bool) -> Result<String> {
        self.chat_inner_inner(message, readonly, true, false).await
    }

    /// 重试最后一条没有拿到 PM 回复的用户消息，不重复写入用户原话。
    pub async fn retry_last_chat(&mut self) -> Result<String> {
        self.retry_last_chat_inner(false).await
    }

    async fn retry_last_chat_inner(&mut self, resumed: bool) -> Result<String> {
        if !matches!(
            self.state.status,
            StageStatus::Chatting | StageStatus::AwaitingDocConfirm
        ) {
            bail!("当前阶段没有需要重试的 PM 回复");
        }
        let messages = chat::load(&self.ws.chat_path());
        let Some(message) = chat::last_pending_user(&messages).map(|msg| msg.text.clone()) else {
            bail!("没有待重试的用户消息");
        };
        self.chat_inner_inner(&message, false, false, resumed).await
    }

    async fn chat_inner_inner(
        &mut self,
        message: &str,
        readonly: bool,
        append_user: bool,
        resumed: bool,
    ) -> Result<String> {
        let message = message.trim();
        if message.is_empty() {
            bail!("消息内容为空");
        }
        if self.state.status.is_busy() && !readonly {
            bail!("当前任务正在执行，暂不能聊天");
        }

        let path = self.ws.chat_path();
        if append_user {
            chat::append(&path, &ChatMessage::new("user", message))?;
            // 还没聊过天：用聊天记录里的第一条用户消息当标题，
            // 老会话首次发言时也不会被最新一句顶掉。
            if self.state.title.trim() == crate::state::DEFAULT_TITLE {
                let first = chat::first_user_text(&path).unwrap_or_else(|| message.to_string());
                let title = crate::state::title_from_message(&first);
                if title != crate::state::DEFAULT_TITLE {
                    self.state.set_title(title);
                    self.save()?;
                }
            }
        }
        let messages = chat::load(&path);
        let docs_dir = self.ws.docs_relative();
        let can_propose_change = can_propose_followup(self.state.status);
        let awaiting_acceptance = self.state.status == StageStatus::AwaitingAcceptance;
        let doc_edit_rule = if readonly {
            format!(
                "当前是「{}」阶段，PM/开发正在执行。你只能只读回答用户问题，不要写任何文件、不要运行修改命令、不要启动新任务。用最近的进度回答；不确定就说明会在当前阶段结束后继续。",
                self.state.status.label()
            )
        } else if self.state.status == StageStatus::AwaitingDocConfirm {
            format!(
                "当前是「待确认文档」阶段。用户要求调整文档时，你可以直接修改 `{docs_dir}/REQUIREMENT.md`、`{docs_dir}/ACCEPTANCE.md`、`{docs_dir}/HANDOFF.md`，不要改项目目录里的代码。修改后用一两句话说明改了哪些文件、哪些 AC 或条目发生变化；如果改完了，提示用户确认文档或继续提修改，不要建议用户再点「生成文档」。"
            )
        } else if awaiting_acceptance {
            "当前是「待验收」阶段。不要修改任何文件、不要运行命令。用户提出后续需求时，你可以判断变更类型并暂存建议，但必须明确告诉用户：当前需求尚未验收，验收通过后才能创建 REQ；现在不要建议点「生成文档」，因为新 REQ 还不存在。".to_string()
        } else if can_propose_change {
            "当前已交付。不要修改任何文件、不要运行命令；先回答用户，再判断这是普通问题还是后续变更。".to_string()
        } else {
            "当前是「需求讨论」阶段。不要写任何文件、不要运行修改工作区的命令，只负责把需求聊清楚。"
                .to_string()
        };
        let can_propose_action = !readonly
            && matches!(
                self.state.status,
                StageStatus::Chatting
                    | StageStatus::AwaitingDocConfirm
                    | StageStatus::AwaitingAcceptance
            );
        let mut action_rule = if can_propose_action {
            let allowed = match self.state.status {
                StageStatus::Chatting => "generate_docs",
                StageStatus::AwaitingDocConfirm => "start_dev",
                StageStatus::AwaitingAcceptance => "accept / reject_acceptance",
                _ => "",
            };
            format!(
                "# 动作提案\n\n当前阶段只允许这些动作：`{allowed}`。\n\n用户用自然语言要求推进阶段时，不要直接执行，也不要说已经执行；在回复末尾追加一个 `action` 代码块，等待用户确认：\n\n```action\n{{\"action\":\"start_dev\",\"reason\":\"文档已确认，没有待修改项\"}}\n```\n\n打回动作的格式：\n\n```action\n{{\"action\":\"reject_acceptance\",\"target\":\"dev\",\"acs\":[\"AC-2\"],\"note\":\"AC-2 的错误提示没有实现\",\"reason\":\"用户确认 AC-2 不通过\"}}\n```\n\n规则：\n\n- `action` 只能是当前阶段允许的动作；\n- 打回的 `target` 只能是 `dev` 或 `docs`；\n- 打回的 `acs` 只能写用户明确指出的 AC 编号，不要编造；\n- 不要声称动作已经执行；不要输出多个动作；\n- 如果用户只是提问、聊天或没有要求推进阶段，不要输出 `action` 块。\n"
            )
        } else {
            String::new()
        };
        if self.state.status == StageStatus::Chatting && !readonly {
            action_rule.push_str(
                "\n注意：如果用户要的是纯文档类小任务（写 README、CHANGELOG、说明文档，不改代码），不要用 `generate_docs`，那会开一轮完整的 REQ；改用下面的 `change` 块 `kind: \"ops\"` 直接做。\n",
            );
        }
        let mut change_rule = if !readonly && can_propose_change {
            r#"# 变更判断

用户可能继续提出后续需求。你必须先判断变更类型，再在回复末尾追加一个 `change` 代码块：

```change
{"kind":"feature","title":"增加运行时长统计","reason":"新增用户可见能力，需要新增 AC"}
```

`kind` 只能取：

- `patch`：不新增 REQ，但需要补当前 REQ 文档，修 bug、改文案、调样式或做小范围增强；
- `feature`：新增用户能力或修改 AC，需要新建 REQ；
- `module`：新增模块、领域模型、依赖或明显架构边界，需要新建 REQ；
- `ops`：只改 README、CHANGELOG、文档整理或提交 git，不启动开发。

规则：

- `title` 用一句话写清楚需求，不超过 24 个字；
- `reason` 说明判断依据和影响面，一句话；
- 只有用户明确说“提交/commit”且类型是 `ops` 时，在 JSON 里加 `"commit":true`；
- 只有用户确实提出变更时才输出 `change` 块；
- 如果用户只是问问题、聊天、确认或否定，不要输出 `change` 块；
- **这一轮你如果还在向用户提问（有需要用户回答的问题），就不要输出 `change` 块**：先把问题问完，等用户回答后的下一轮再提议；
- 万不得已要边问边提议时，必须在 JSON 里写 `"needsAnswer":true`，并把问题原文放进 `"questions":["...","..."]`；调度器看到这个标记会等你回答，不会自己开工；
- 需求已经完全明确、可以直接动手时，在 JSON 里写 `"ready":true`；只是「大概知道要做什么、细节还要确认」就写 `"ready":false`（或干脆不输出 change 块）；
- `ops` 由调度器直接执行，不要写「确认后我就开始」这类请求确认的话：信息够就直接做，信息不够就只提问、不要输出 `change` 块；
- 不要修改任何文件，不要声称已经创建需求。
"#
            .to_string()
        } else {
            String::new()
        };
        if !readonly && awaiting_acceptance {
            change_rule.push_str(
                "\n当前需求仍处于「待验收」阶段：这里只暂存建议，不要创建 REQ、不要声称已创建。回复必须说明「请先验收当前需求；验收通过后再点创建 REQ，之后才生成文档」。\n",
            );
        }
        if !readonly && self.state.status == StageStatus::Chatting {
            change_rule.push_str(
                "\n当前是「需求讨论」阶段，这个会话还没有交付过任何需求：这里只允许 `kind: \"ops\"` 的纯文档类小任务（写 README、CHANGELOG、说明文档等，不动代码）。如果用户要的是新增功能或修改代码，不要输出 `change` 块，直接告诉用户点「生成文档」走一轮 REQ。\n",
            );
        }
        let recent = self.ws.recent_timeline(12);
        let mut prompt = prompts::render(
            prompts::PM_CHAT,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("STATUS", self.state.status.label()),
                ("DOCS_DIR", &docs_dir),
                ("DOC_EDIT_RULE", &doc_edit_rule),
                ("ACTION_RULE", &action_rule),
                ("CHANGE_RULE", &change_rule),
                ("RECENT", &recent),
                ("HISTORY", &chat::transcript(&messages, 24)),
                ("MESSAGE", message),
            ],
        );
        if resumed {
            prompt.push_str(RESUME_NOTE);
            prompt.push_str("这是对最后一条用户消息的恢复回答；不要要求用户重复输入。\n");
        }

        let docs_before = if readonly {
            None
        } else {
            Some(self.docs_fingerprint())
        };
        let result = self.run_pm("chat", prompt).await?;
        if result.cancelled {
            self.manual_pause("")?;
            bail!("用户手动暂停");
        }
        if let Some(err) = &result.error {
            bail!("PM 调用失败：{err}");
        }
        let raw_reply = result.final_text.trim().to_string();
        if raw_reply.is_empty() {
            bail!("PM 没有返回内容");
        }
        let proposal = if !readonly && can_propose_change {
            parse_change_proposal(&raw_reply, message)
        } else {
            None
        };
        let action = if can_propose_action {
            parse_action_proposal(&raw_reply, self.state.status, &self.ws.acceptance_items())
        } else {
            None
        };
        let mut reply = raw_reply.clone();
        if proposal.is_some() {
            reply = strip_change_block(&reply);
        }
        if action.is_some() {
            reply = strip_action_block(&reply);
        }
        let reply = if reply.is_empty() {
            if action.is_some() {
                "我准备好了，请确认后执行。".to_string()
            } else {
                "我判断这是后续变更，请在下方确认处理方式。".to_string()
            }
        } else {
            reply
        };
        chat::append(&path, &ChatMessage::new("pm", &reply))?;
        if let Some(mut proposal) = proposal {
            // 同一轮里 PM 改判时，旧建议保留为 superseded，新建议重新编号。
            if let Some(mut old) = self.state.pending_change.take() {
                old.status = ChangeStatus::Superseded;
                old.result = Some("PM 重新判断，已由新的变更单替代".to_string());
                let _ = self.save_change_record(&old);
            }
            proposal.id = self.state.next_change_id();
            proposal.status = ChangeStatus::Proposed;
            self.state.pending_change = Some(proposal.clone());
            self.save_change_record(&proposal)?;
            self.reporter.info(&format!(
                "PM 变更建议：{} {}「{}」",
                proposal.id,
                proposal.kind.label(),
                proposal.title
            ));
        }
        if let Some(mut action) = action {
            // 同一阶段只保留最后一个动作提案；用户继续聊天时以最新意图为准。
            action.id = self.state.next_action_id();
            self.state.pending_action = Some(action.clone());
            let text = format!(
                "PM 动作建议：{}「{}」，等待用户确认",
                action.kind.label(),
                action.reason
            );
            self.reporter.info(&text);
            self.append_event(&text);
        }

        if !readonly
            && self.state.status == StageStatus::AwaitingDocConfirm
            && docs_before.as_ref() != Some(&self.docs_fingerprint())
        {
            let validation = self.ws.validate_docs();
            if validation.ok {
                self.state.artifacts.requirement_doc =
                    Some(self.ws.requirement_doc().display().to_string());
                self.state.artifacts.acceptance_doc =
                    Some(self.ws.acceptance_doc().display().to_string());
                self.state.artifacts.handoff_doc =
                    Some(self.ws.handoff_doc().display().to_string());
                self.state.last_error = None;
                self.reporter.info("PM 已通过聊天更新文档");
                self.announce_docs("文档已按刚才的讨论更新：");
            } else {
                let reason = validation.describe();
                self.reporter
                    .warn(&format!("PM 更新了文档，但校验未通过：{reason}"));
                self.state.last_error = Some(format!("文档校验未通过：{reason}"));
                self.state.updated_at = timestamp();
                self.save()?;
                bail!("PM 更新了文档，但校验未通过：{reason}");
            }
        }

        if !readonly {
            self.state.updated_at = timestamp();
            self.save()?;
        }
        Ok(reply)
    }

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

    /// 把聊天记录里的用户需求同步到 input/REQUIREMENT.md（生成文档前调用）。
    pub fn sync_input_from_chat(&mut self) -> Result<()> {
        let messages = chat::load(&self.ws.chat_path());
        let dump = chat::requirement_dump(&messages);
        if dump.trim().is_empty() {
            return Ok(());
        }
        let content = format!(
            "# 用户原始需求（来自会话记录）\n\n- 任务标题：{}\n- 同步时间：{}\n\n---\n\n{}\n",
            self.state.title,
            timestamp(),
            dump
        );
        std::fs::write(self.ws.input_path(), content)
            .with_context(|| "写入 input/REQUIREMENT.md 失败")?;
        self.state.artifacts.input_requirement = Some(self.ws.input_path().display().to_string());
        self.save()?;
        Ok(())
    }

    /// 阶段一：PM 产出三份文档，成功后进入 `confirm_status`（CLI=文档已就绪，Web=待确认）。
    pub async fn generate_docs(
        &mut self,
        feedback: Option<String>,
        confirm_status: StageStatus,
    ) -> Result<()> {
        let resuming = self.state.status == StageStatus::Paused;
        self.set_status(StageStatus::DocsGenerating, "开始产出需求文档")?;
        let feedback = feedback
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        let has_feedback = feedback.is_some();

        // 退回文档时，用户的意见既是 PM 的输入，也要出现在聊天记录里。
        if let Some(text) = &feedback {
            let chat_text = format!("【退回文档】\n{text}");
            if let Err(err) =
                chat::append(&self.ws.chat_path(), &ChatMessage::new("user", &chat_text))
            {
                self.reporter
                    .warn(&format!("写入退回意见到聊天记录失败：{err}"));
            }
            if let Err(err) = self.sync_input_from_chat() {
                self.reporter
                    .warn(&format!("把退回意见同步到需求原文失败：{err}"));
            }
        }

        let retries = self.cfg.config.artifact_retry;
        let mut last_reason = String::from("未知原因");
        let mut last_pm_error: Option<String> = None;
        let mut last_reply: Option<String>;

        for attempt in 1..=retries + 1 {
            self.reporter
                .stage(&format!("阶段 1/4：PM 产出文档（第 {attempt} 次）"));
            let mut prompt = prompts::render(
                prompts::PM_DOCS,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("DOCS_DIR", &self.ws.docs_display()),
                ],
            );
            if resuming && attempt == 1 {
                prompt.push_str(RESUME_NOTE);
                prompt.push_str("重点：先检查当前 `docs/` 下已经写出的部分，保留合格内容，补齐缺失或未完成的文档。\n");
            }
            if has_feedback {
                let messages = chat::load(&self.ws.chat_path());
                prompt.push_str("\n\n# 已有聊天记录（供参考）\n\n");
                prompt.push_str(&chat::transcript(&messages, 24));
            }
            if let Some(feedback) = feedback.as_deref() {
                prompt.push_str(&format!(
                    "\n\n# 用户退回意见（必须落实）\n\n{feedback}\n\n请在本次产出中逐条落实上述意见。\n"
                ));
            }
            if attempt > 1 {
                prompt.push_str(&format!(
                    "\n\n# 重试提示\n\n上一轮调度器校验未通过：{last_reason}。\n请把缺失或不合格的文件重新写完整（覆盖旧文件），确保 ACCEPTANCE.md 每条都是 `- AC-<编号>：` 格式。\n"
                ));
            }

            match self.run_pm(&format!("docs-{attempt}"), prompt).await {
                Ok(result) => {
                    if result.cancelled {
                        self.manual_pause("")?;
                        return Ok(());
                    }
                    if let Some(err) = &result.error {
                        self.reporter.warn(err);
                        last_pm_error = Some(err.clone());
                    }
                    self.reporter.info(&format!(
                        "PM 用时 {:.0} 秒，事件 {} 条",
                        result.duration.as_secs_f64(),
                        result.event_count
                    ));
                    let reply = result.final_text.trim();
                    last_reply = (!reply.is_empty()).then(|| reply.to_string());
                    if !reply.is_empty() {
                        self.reporter
                            .info(&format!("PM 收尾：{}", protocol::one_line(reply, 200)));
                    }
                    if !protocol::has_marker(reply, "DOCS: DONE") {
                        self.reporter
                            .warn("PM 未输出 `DOCS: DONE` 标记（不阻断，以文件校验为准）");
                    }
                }
                Err(err) => {
                    self.pause(format!("调用 PM 失败：{err:#}"))?;
                    return Ok(());
                }
            }

            let validation = self.ws.validate_docs();
            if validation.ok {
                self.reporter.info(&validation.describe());
                self.state.artifacts.requirement_doc =
                    Some(self.ws.requirement_doc().display().to_string());
                self.state.artifacts.acceptance_doc =
                    Some(self.ws.acceptance_doc().display().to_string());
                self.state.artifacts.handoff_doc =
                    Some(self.ws.handoff_doc().display().to_string());
                if has_feedback {
                    let reply = docs_chat_reply(last_reply.as_deref());
                    if let Err(err) =
                        chat::append(&self.ws.chat_path(), &ChatMessage::new("pm", &reply))
                    {
                        self.reporter
                            .warn(&format!("写入 PM 文档回复到聊天记录失败：{err}"));
                    }
                    self.announce_docs("上面的修改已经写进文档，当前版本：");
                } else {
                    self.announce_docs("三份文档已经写好了：");
                }
                self.set_status(confirm_status, "三份文档齐备")?;
                return Ok(());
            }

            last_reason = validation.describe();
            self.reporter
                .warn(&format!("文档校验未通过：{last_reason}"));
            if attempt > retries {
                break;
            }
            self.reporter.info("向 PM 补发一次更明确的指令");
        }

        let error_hint = last_pm_error
            .map(|err| format!("；最后一次 PM 报错：{err}"))
            .unwrap_or_default();
        self.pause(format!(
            "文档产出失败（已重试 {retries} 次）：{last_reason}{error_hint}"
        ))?;
        Ok(())
    }

    /// 阶段二：开发首次实现。
    async fn dev_phase(&mut self) -> Result<bool> {
        let resuming = self.state.status == StageStatus::Paused;
        self.set_status(StageStatus::DevRunning, "开始首次实现")?;
        self.reporter.stage("阶段 2/4：开发首次实现");

        let mut prompt = prompts::render(
            prompts::DEV_IMPLEMENT,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("REGRESSION", &self.ws.regression_context()),
            ],
        );
        if resuming {
            prompt.push_str(RESUME_NOTE);
            prompt.push_str(
                "重点：先检查项目工作目录里已有的实现和 `report/REPORT.md`，把已经完成的实现保留下来，只补未完成或未验证的部分；最终仍要产出完整的 `report/REPORT.md`。\n",
            );
        }
        let result = match self.run_dev("dev-1", prompt, Session::New).await {
            Ok(result) => result,
            Err(err) => {
                self.pause(format!("调用开发失败：{err:#}"))?;
                return Ok(false);
            }
        };
        if let Some(id) = &result.session_id {
            self.state.set_dev_session(Some(id.clone()));
            self.reporter
                .info(&format!("开发会话 ID 已记录（当前迭代）：{id}"));
        } else {
            self.reporter
                .warn("未解析到开发会话 ID，打回修复将退回 --continue 续聊");
        }
        if result.cancelled {
            self.manual_pause("")?;
            return Ok(false);
        }
        self.reporter.info(&format!(
            "开发用时 {:.0} 秒，事件 {} 条",
            result.duration.as_secs_f64(),
            result.event_count
        ));
        if let Some(err) = &result.error {
            self.pause(format!(
                "开发执行失败：{}（{err}）",
                result.describe_failure()
            ))?;
            return Ok(false);
        }

        if !crate::workspace::file_is_non_empty(&self.ws.dev_report(), 50) {
            self.pause(format!(
                "开发未产出 report/REPORT.md，无法判定完成；事件流：{}",
                result.stdout_log.display()
            ))?;
            return Ok(false);
        }

        if !protocol::has_marker(&result.final_text, "DEV: DONE") {
            self.reporter
                .warn("开发未输出 `DEV: DONE` 标记（不阻断，以 REPORT.md 为准）");
        }

        let archived = self.archive_dev_report()?;
        self.state.artifacts.dev_report = Some(archived.display().to_string());
        self.state.artifacts.code_dir = Some(self.ws.code_display());
        self.save()?;
        self.reporter.info(&format!(
            "开发完成报告已产出：{}",
            self.ws.relative_display(&archived.display().to_string())
        ));
        Ok(true)
    }

    /// 开始补丁/Ops：记录完成后要回到的交付状态和当前子阶段。
    pub fn begin_change(&mut self, to: StageStatus, phase: &str, reason: &str) -> Result<()> {
        if matches!(
            self.state.status,
            StageStatus::Chatting | StageStatus::Accepted | StageStatus::Delivered
        ) {
            self.state.change_return_status = Some(self.state.status);
        }
        self.state.change_phase = Some(phase.to_string());
        self.set_status(to, reason)
    }

    /// 用户取消当前动作提案。
    pub fn dismiss_action(&mut self) -> Result<()> {
        self.state.pending_action = None;
        self.state.updated_at = timestamp();
        self.save()
    }

    /// 用户确认动作提案后，复用现有阶段方法执行。
    pub async fn confirm_action(&mut self, action: ActionProposal) -> Result<()> {
        let current = self
            .state
            .pending_action
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("当前没有待确认的动作"))?;
        if current.id != action.id {
            bail!("动作提案已变化，请刷新后重试");
        }
        if !action.kind.allowed_in(self.state.status) {
            bail!(
                "当前状态不允许「{}」：{}",
                action.kind.label(),
                self.state.status.label()
            );
        }

        if action.kind == ActionKind::StartDev {
            let validation = self.ws.validate_docs();
            if !validation.ok {
                bail!("文档校验未通过：{}", validation.describe());
            }
        }

        self.state.pending_action = None;
        self.state.updated_at = timestamp();
        self.save()?;

        match action.kind {
            ActionKind::GenerateDocs => {
                self.sync_input_from_chat()?;
                self.generate_docs(None, StageStatus::AwaitingDocConfirm)
                    .await
            }
            ActionKind::StartDev => self.dev_and_review(StageStatus::AwaitingAcceptance).await,
            ActionKind::Accept => self.accept().await,
            ActionKind::RejectAcceptance => {
                let target = match action.target.as_deref().unwrap_or("dev") {
                    "docs" => RejectTarget::Docs,
                    _ => RejectTarget::Dev,
                };
                let mut parts = Vec::new();
                if !action.acs.is_empty() {
                    parts.push("用户验收打回，以下验收项不通过：".to_string());
                    for id in &action.acs {
                        let text = self
                            .ws
                            .acceptance_items()
                            .into_iter()
                            .find(|item| item.id == *id)
                            .map(|item| item.text)
                            .unwrap_or_default();
                        parts.push(format!(
                            "- {id}{}",
                            if text.is_empty() {
                                String::new()
                            } else {
                                format!("：{text}")
                            }
                        ));
                    }
                }
                if let Some(note) = action
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    parts.push(format!("补充说明：\n{note}"));
                }
                self.reject_acceptance(parts.join("\n"), target).await
            }
        }
    }

    /// 标记当前变更单的最终结果；用于新 REQ 已创建或用户忽略建议。
    pub fn finish_pending_change(&mut self, status: ChangeStatus, result: &str) -> Result<()> {
        if let Some(mut change) = self.state.pending_change.take() {
            if change.id.trim().is_empty() {
                change.id = self.state.next_change_id();
            }
            change.status = status;
            change.result = Some(result.to_string());
            self.save_change_record(&change)?;
        }
        self.state.change_phase = None;
        self.state.updated_at = timestamp();
        self.save()?;
        Ok(())
    }

    /// 补丁完成或失败后，回到补丁前的交付状态。
    fn finish_change(&mut self, reason: &str) -> Result<()> {
        let back = self
            .state
            .change_return_status
            .take()
            .unwrap_or(StageStatus::Accepted);
        self.state.change_phase = None;
        self.set_status(back, reason)
    }

    /// 执行补丁：PM 先补文档，再由开发在原 REQ 的会话里修改代码。
    pub async fn run_patch(&mut self, mut change: ChangeProposal) -> Result<()> {
        if change.id.trim().is_empty() {
            change.id = self.state.next_change_id();
            self.state.pending_change = Some(change.clone());
            self.save()?;
        }
        if self.state.status != StageStatus::PatchRunning {
            self.set_status(StageStatus::PatchRunning, "开始执行补丁")?;
        }
        let resume_dev = self.state.change_phase.as_deref() == Some("patchDev");
        self.state.change_phase = Some("patchDocs".to_string());
        change.status = ChangeStatus::Running;
        change.result = Some("PM 正在补充文档，随后开发在原会话修改".to_string());
        self.state.pending_change = Some(change.clone());
        self.save_change_record(&change)?;
        self.save()?;

        let pm_guide = if resume_dev {
            "补丁文档已在上一轮完成；请先读取 docs 中的补丁说明，继续完成开发。".to_string()
        } else {
            let docs_before = self.docs_fingerprint();
            let doc_prompt = prompts::render(
                prompts::PM_PATCH,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("DOCS_DIR", &self.ws.docs_display()),
                    ("REQ_ID", &self.ws.active_iteration_id()),
                    ("CHANGE_ID", &change.id),
                    ("TITLE", &change.title),
                    ("REASON", &change.reason),
                    ("REQUIREMENT", &change.requirement),
                ],
            );
            let pm = match self.run_pm_without_shell("patch-docs", doc_prompt).await {
                Ok(result) => result,
                Err(err) => {
                    self.pause(format!("调用 PM 补充补丁文档失败：{err:#}"))?;
                    return Ok(());
                }
            };
            if pm.cancelled {
                self.manual_pause("")?;
                return Ok(());
            }
            if let Some(err) = &pm.error {
                self.pause(format!("PM 补充补丁文档失败：{err}"))?;
                return Ok(());
            }
            if docs_before == self.docs_fingerprint() {
                self.pause("PM 没有更新补丁文档，无法确认这次补丁的要求")?;
                return Ok(());
            }
            self.state.artifacts.requirement_doc =
                Some(self.ws.requirement_doc().display().to_string());
            self.state.artifacts.acceptance_doc =
                Some(self.ws.acceptance_doc().display().to_string());
            self.state.artifacts.handoff_doc = Some(self.ws.handoff_doc().display().to_string());
            pm.final_text.trim().to_string()
        };
        self.state.change_phase = Some("patchDev".to_string());
        self.save()?;

        let session_id = self
            .state
            .dev_session_id
            .clone()
            .filter(|id| !id.trim().is_empty());
        let session = session_id
            .as_deref()
            .map(Session::Resume)
            .unwrap_or(Session::New);
        let dev_prompt = prompts::render(
            prompts::DEV_PATCH,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("REQ_ID", &self.ws.active_iteration_id()),
                ("CHANGE_ID", &change.id),
                ("TITLE", &change.title),
                ("REASON", &change.reason),
                ("PM_GUIDE", &pm_guide),
            ],
        );
        if let Some(parent) = self.ws.change_report_path(&change.id).parent() {
            std::fs::create_dir_all(parent)?;
        }
        let dev = match self.run_dev("patch", dev_prompt, session).await {
            Ok(result) => result,
            Err(err) => {
                self.pause(format!("调用开发执行补丁失败：{err:#}"))?;
                return Ok(());
            }
        };
        if let Some(id) = &dev.session_id {
            self.state.set_dev_session(Some(id.clone()));
        }
        if dev.cancelled {
            self.manual_pause("")?;
            return Ok(());
        }
        if let Some(err) = &dev.error {
            self.pause(format!(
                "开发执行补丁失败：{}（{err}）",
                dev.describe_failure()
            ))?;
            return Ok(());
        }
        if !crate::workspace::file_is_non_empty(&self.ws.change_report_path(&change.id), 20) {
            self.pause(format!(
                "开发没有产出 {}，无法确认补丁完成",
                self.ws.change_report_path(&change.id).display()
            ))?;
            return Ok(());
        }

        let entry = format!(
            "## {}\n\n- 类型：补丁\n- 标题：{}\n- 日期：{}\n- 报告：`report/changes/{}.md`\n\n",
            change.id,
            change.title,
            timestamp(),
            change.id
        );
        self.ws.append_changelog(&change.id, &entry)?;
        let mut done = change.clone();
        done.status = ChangeStatus::Done;
        done.result = Some(format!(
            "已由开发会话完成，补丁报告：report/changes/{}.md",
            change.id
        ));
        self.save_change_record(&done)?;
        self.state.pending_change = None;
        self.state.updated_at = timestamp();
        self.save()?;
        self.finish_change("补丁完成")?;
        self.reporter
            .info(&format!("{} 补丁完成：{}", change.id, change.title));
        Ok(())
    }

    /// 执行运维小任务：PM 直接改文档，不启动开发。
    pub async fn run_ops(&mut self, mut change: ChangeProposal) -> Result<()> {
        if change.id.trim().is_empty() {
            change.id = self.state.next_change_id();
            self.state.pending_change = Some(change.clone());
            self.save()?;
        }
        if self.state.status != StageStatus::OpsRunning {
            self.set_status(StageStatus::OpsRunning, "开始处理运维任务")?;
        }
        self.state.change_phase = Some("ops".to_string());
        change.status = ChangeStatus::Running;
        change.result = Some("PM 正在处理文档类小任务".to_string());
        self.state.pending_change = Some(change.clone());
        self.save_change_record(&change)?;
        self.save()?;
        // 开工前给项目目录拍快照，结束时用它精确算出本次改了哪些文件。
        let code_root = self.ws.code_dir();
        let snapshot_root = code_root.clone();
        let baseline = match tokio::task::spawn_blocking(move || {
            crate::workspace::snapshot_tree(&snapshot_root)
        })
        .await
        {
            Ok(Ok(map)) => Some(map),
            _ => None,
        };
        let prompt = prompts::render(
            prompts::PM_OPS,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("REQ_ID", &self.ws.active_iteration_id()),
                ("CHANGE_ID", &change.id),
                ("TITLE", &change.title),
                ("REASON", &change.reason),
                ("REQUIREMENT", &change.requirement),
            ],
        );
        let pm = match self.run_pm_without_shell("ops", prompt).await {
            Ok(result) => result,
            Err(err) => {
                self.pause(format!("调用 PM 处理运维任务失败：{err:#}"))?;
                return Ok(());
            }
        };
        if pm.cancelled {
            self.manual_pause("")?;
            return Ok(());
        }
        if let Some(err) = &pm.error {
            self.pause(format!("PM 处理运维任务失败：{err}"))?;
            return Ok(());
        }

        let entry = format!(
            "## {}\n\n- 类型：运维小任务\n- 标题：{}\n- 日期：{}\n- 说明：{}\n\n",
            change.id,
            change.title,
            timestamp(),
            pm.final_text.trim()
        );
        self.ws.append_changelog(&change.id, &entry)?;
        let mut done = change.clone();
        done.status = ChangeStatus::Done;
        let mut result = format!("PM 已完成：{}", pm.final_text.trim());
        if change.commit {
            result.push_str("；已要求调度器提交 git");
        }
        done.result = Some(result);
        // 先写变更单和 CHANGELOG，再提交，保证提交内容包含这次记录。
        self.save_change_record(&done)?;
        if change.commit {
            let Some(baseline) = baseline else {
                self.pause("运维文档已修改，但无法统计本次改动范围，未做 git 提交")?;
                return Ok(());
            };
            let diff_root = code_root.clone();
            let changed = match tokio::task::spawn_blocking(move || {
                crate::workspace::changed_paths(&diff_root, &baseline)
            })
            .await
            {
                Ok(Ok(paths)) => paths,
                _ => {
                    self.pause("运维文档已修改，但统计改动文件失败，未做 git 提交")?;
                    return Ok(());
                }
            };
            match self.ws.commit_paths(&change.id, &change.title, &changed) {
                Ok(hash) => {
                    let files = changed.len();
                    self.reporter
                        .info(&format!("{} 已提交 {files} 个文件：{hash}", change.id));
                    self.append_event(&format!(
                        "{} 运维任务已提交到项目仓库（{files} 个文件）：{hash}",
                        change.id
                    ));
                }
                Err(err) => {
                    self.pause(format!("运维文档已修改，但 git 提交失败：{err:#}"))?;
                    return Ok(());
                }
            }
        }
        self.state.pending_change = None;
        self.state.updated_at = timestamp();
        self.save()?;
        self.finish_change("运维任务完成")?;
        self.reporter
            .info(&format!("{} 运维任务完成：{}", change.id, change.title));
        Ok(())
    }

    /// 把开发报告复制到当前 REQ 的归档目录；同一 REQ 返工时更新同一份。
    fn archive_dev_report(&self) -> Result<PathBuf> {
        self.ws
            .ensure_report_dir()
            .with_context(|| "创建当前 REQ 报告目录失败")?;
        let source = self.ws.dev_report();
        if !crate::workspace::file_is_non_empty(&source, 50) {
            bail!("开发报告为空，无法归档：{}", source.display());
        }
        let target = self.ws.dev_report_archive_path();
        if source != target {
            std::fs::copy(&source, &target).with_context(|| {
                format!(
                    "归档开发报告失败：{} -> {}",
                    source.display(),
                    target.display()
                )
            })?;
        }
        Ok(target)
    }

    /// 开发 + 检查循环（文档确认后调用）。`final_status` 为 PASS 后的落点。
    pub async fn dev_and_review(&mut self, final_status: StageStatus) -> Result<()> {
        if !self.dev_phase().await? {
            return Ok(());
        }
        self.review_loop(final_status).await
    }

    /// 手动暂停：写状态、事件和时间线；正在执行的 agent 由暂停信号终止。
    pub fn manual_pause(&mut self, reason: &str) -> Result<()> {
        let detail = reason.trim();
        let text = if detail.is_empty() {
            "用户手动暂停".to_string()
        } else {
            format!("用户手动暂停：{detail}")
        };
        self.pause(text.clone())?;
        let event = format!("{} {}", self.ws.active_iteration_id(), text);
        if let Err(err) = chat::append(&self.ws.chat_path(), &ChatMessage::new("event", &event)) {
            self.reporter.warn(&format!("写入手动暂停事件失败：{err}"));
        }
        self.save()?;
        Ok(())
    }

    /// 从暂停处继续：执行阶段重跑该阶段；等待阶段回到原等待状态。
    pub async fn resume_paused(&mut self) -> Result<()> {
        let Some(from) = self.state.paused_from() else {
            bail!("任务不是从某个阶段暂停的，无法继续");
        };
        match from {
            StageStatus::DocsGenerating => {
                self.generate_docs(None, StageStatus::AwaitingDocConfirm)
                    .await
            }
            StageStatus::DevRunning => self.dev_and_review(StageStatus::AwaitingAcceptance).await,
            StageStatus::Reviewing => self.review_loop(StageStatus::AwaitingAcceptance).await,
            StageStatus::DevFixing => {
                let review_round = self.ws.next_review_round().saturating_sub(1).max(1);
                let reject_no = self.state.reject_count.max(1);
                if !self.fix_round(review_round, reject_no).await? {
                    return Ok(());
                }
                self.review_loop(StageStatus::AwaitingAcceptance).await
            }
            StageStatus::PatchRunning => {
                let change = self
                    .state
                    .pending_change
                    .clone()
                    .context("补丁暂停后找不到变更单")?;
                self.run_patch(change).await
            }
            StageStatus::OpsRunning => {
                let change = self
                    .state
                    .pending_change
                    .clone()
                    .context("运维任务暂停后找不到变更单")?;
                self.run_ops(change).await
            }
            StageStatus::Chatting | StageStatus::AwaitingDocConfirm => {
                self.set_status(from, "从暂停继续")?;
                match self.retry_last_chat_inner(true).await {
                    Ok(_) => Ok(()),
                    Err(err) if err.to_string().contains("没有待重试的用户消息") => {
                        self.reporter.info("没有待重试的用户消息，已回到原阶段");
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            }
            other => {
                self.set_status(other, "从暂停继续")?;
                Ok(())
            }
        }
    }

    /// 检查循环：每轮 PM 审查，FAIL 则打回开发并续聊修复。
    async fn review_loop(&mut self, final_status: StageStatus) -> Result<()> {
        loop {
            let Some((round, verdict)) = self.review_round().await? else {
                return Ok(());
            };

            if verdict == CheckVerdict::Pass {
                self.set_status(final_status, "检查通过")?;
                if final_status == StageStatus::AwaitingAcceptance
                    && self.state.resume_suspended_change()
                {
                    let event = format!(
                        "{} 重新进入待验收，之前暂停的 REQ 草稿已恢复为待确认建议。",
                        self.ws.active_iteration_id()
                    );
                    if let Err(err) =
                        chat::append(&self.ws.chat_path(), &ChatMessage::new("event", &event))
                    {
                        self.reporter.warn(&format!("写入恢复草稿事件失败：{err}"));
                    }
                    self.reporter.info("已恢复暂停的后续需求草稿");
                }
                self.save()?;
                return Ok(());
            }

            self.state.reject_count += 1;
            if self.state.reject_count > self.state.max_reject_count {
                self.pause(format!(
                    "打回次数已达上限（{} 次），需要人工介入仲裁",
                    self.state.max_reject_count
                ))?;
                return Ok(());
            }

            if !self.fix_round(round, self.state.reject_count).await? {
                return Ok(());
            }
        }
    }

    /// 单轮 PM 检查。返回 None 表示已暂停（错误已落盘）。
    async fn review_round(&mut self) -> Result<Option<(u32, CheckVerdict)>> {
        let round = self.ws.next_review_round();
        let resuming = self.state.status == StageStatus::Paused;
        self.set_status(StageStatus::Reviewing, &format!("第 {round} 次检查"))?;
        self.reporter
            .stage(&format!("阶段 3/4：PM 检查（第 {round} 次）"));

        self.ws
            .ensure_report_dir()
            .with_context(|| "创建当前 REQ 报告目录失败")?;
        let review_path = self.ws.review_path(round);

        let mut prompt = prompts::render(
            prompts::PM_REVIEW,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("REGRESSION", &self.ws.regression_context()),
                ("REVIEW_DIR", &self.ws.report_display()),
                ("REVIEW_NO", &round.to_string()),
            ],
        );
        if resuming {
            prompt.push_str(RESUME_NOTE);
            prompt.push_str("重点：先检查本轮是否已有部分审查记录或未完成的 REVIEW 文件；保留已有结论，补完检查并重新落盘。\n");
        }

        let mut result = match self.run_pm(&format!("review-{round}"), prompt).await {
            Ok(result) => result,
            Err(err) => {
                self.pause(format!("调用 PM 检查失败：{err:#}"))?;
                return Ok(None);
            }
        };
        if result.cancelled {
            self.manual_pause("")?;
            return Ok(None);
        }
        if let Some(err) = &result.error {
            self.reporter.warn(err);
        }
        self.reporter.info(&format!(
            "PM 检查用时 {:.0} 秒，事件 {} 条",
            result.duration.as_secs_f64(),
            result.event_count
        ));

        let mut verdict = protocol::verdict_from_file(&review_path)
            .or_else(|| protocol::parse_check_verdict(&result.final_text));

        if verdict.is_none() {
            if let Some(err) = &result.error {
                self.pause(format!(
                    "PM 检查调用失败，未产出检查结论：{}（{err}）",
                    result.describe_failure()
                ))?;
                return Ok(None);
            }
            self.reporter
                .warn("未解析到 CHECK 结论行，向 PM 补发一次结论格式指令");
            let recheck_prompt = prompts::render(
                prompts::PM_RECHECK,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("REVIEW_FILE", &self.ws.review_display(round)),
                ],
            );
            match self
                .run_pm(&format!("review-{round}-recheck"), recheck_prompt)
                .await
            {
                Ok(recheck) => {
                    if let Some(err) = &recheck.error {
                        self.reporter.warn(err);
                    }
                    result = recheck;
                    verdict = protocol::verdict_from_file(&review_path)
                        .or_else(|| protocol::parse_check_verdict(&result.final_text));
                }
                Err(err) => {
                    self.pause(format!("补发检查结论失败：{err:#}"))?;
                    return Ok(None);
                }
            }
        }

        let Some(mut verdict) = verdict else {
            let detail = result
                .error
                .as_deref()
                .unwrap_or("模型没有输出 CHECK 结论行");
            self.pause(format!(
                "PM 检查没有给出 CHECK: PASS / CHECK: FAIL 结论，无法自动判定（{detail}）"
            ))?;
            return Ok(None);
        };

        // 只允许口头 PASS/FAIL 不能作为验收依据；必须把完整报告落盘。
        if !review_path.is_file() {
            self.reporter
                .warn("PM 没有写检查报告文件，调度器要求 PM 补写");
            let remind_prompt = prompts::render(
                prompts::PM_REVIEW_REMIND,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("WORK_DIR", &self.ws.code_display()),
                    ("REVIEW_FILE", &self.ws.review_display(round)),
                    ("REVIEW_NO", &round.to_string()),
                ],
            );
            match self
                .run_pm(&format!("review-{round}-report"), remind_prompt)
                .await
            {
                Ok(remind) => {
                    if let Some(err) = &remind.error {
                        self.reporter.warn(err);
                    }
                    if !review_path.is_file() {
                        self.pause(format!(
                            "PM 检查结论没有写入 {}，无法作为验收依据",
                            self.ws.review_relative(round)
                        ))?;
                        return Ok(None);
                    }
                    verdict = protocol::verdict_from_file(&review_path)
                        .or_else(|| protocol::parse_check_verdict(&remind.final_text))
                        .unwrap_or(verdict);
                }
                Err(err) => {
                    self.pause(format!("补写 PM 检查报告失败：{err:#}"))?;
                    return Ok(None);
                }
            }
        }

        if verdict == CheckVerdict::Pass && self.state.simulate_reject_left > 0 {
            self.state.simulate_reject_left -= 1;
            append_simulated_reject(&review_path, round).with_context(|| "写入模拟打回项失败")?;
            self.reporter
                .warn("调试开关生效：本轮 PM 判定为 PASS，被调度器模拟改成 FAIL（见检查报告末尾）");
            verdict = CheckVerdict::Fail;
        }

        self.reporter
            .info(&format!("PM 检查结论：{}", verdict.label()));

        if review_path.is_file() {
            self.state
                .artifacts
                .reviews
                .push(review_path.display().to_string());
            self.reporter
                .info(&format!("检查报告：{}", self.ws.review_relative(round)));
        } else {
            self.reporter.warn("PM 没有写检查报告文件，仅有口头结论");
        }

        // 把检查明细放进聊天，用户不用再打开报告找结论。
        let report_content = if review_path.is_file() {
            Some(std::fs::read_to_string(&review_path).unwrap_or_default())
        } else {
            None
        };
        let detail = review_result_event_text(
            &self.ws.active_iteration_id(),
            round,
            verdict,
            &self.ws.review_relative(round),
            report_content.clone(),
        );
        self.append_event(&detail);

        // 完整报告也直接贴进聊天；report 只用于展示，不进入 PM 上下文。
        if let Some(report) = report_content
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            if let Err(err) =
                chat::append(&self.ws.chat_path(), &ChatMessage::new("report", report))
            {
                self.reporter
                    .warn(&format!("写入完整审查报告到聊天记录失败：{err}"));
            } else {
                self.reporter.info("完整审查报告已写入聊天");
            }
        }

        Ok(Some((round, verdict)))
    }

    /// 单轮打回修复。`review_round` 是检查报告轮次，`reject_no` 是第几次打回。
    /// 返回 false 表示已暂停。
    async fn fix_round(&mut self, review_round: u32, reject_no: u32) -> Result<bool> {
        let resuming = self.state.status == StageStatus::Paused;
        self.set_status(
            StageStatus::DevFixing,
            &format!("第 {reject_no} 次打回修复"),
        )?;
        self.reporter
            .stage(&format!("阶段 4/4：开发修复（第 {reject_no} 次打回）"));

        let mut fix_prompt = prompts::render(
            prompts::DEV_FIX,
            &[
                ("TASK_DIR", &self.ws.display_root()),
                ("WORK_DIR", &self.ws.code_display()),
                ("DOCS_DIR", &self.ws.docs_display()),
                ("REGRESSION", &self.ws.regression_context()),
                ("REJECT_COUNT", &reject_no.to_string()),
                ("REVIEW_FILE", &self.ws.review_display(review_round)),
            ],
        );
        if resuming {
            fix_prompt.push_str(RESUME_NOTE);
            fix_prompt.push_str(
                "重点：先检查项目工作目录里当前实现和上一轮修复留下的事项，保留已完成的修改，只继续处理尚未修复的 REVIEW 项。\n",
            );
        }

        let dev_session = self.state.dev_session_id.clone();
        let session = match dev_session {
            Some(ref id) if !id.trim().is_empty() => Session::Resume(id.as_str()),
            _ => Session::ContinueLatest,
        };
        let fix_result = match self
            .run_dev(&format!("fix-{reject_no}"), fix_prompt, session)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                self.pause(format!("调用开发修复失败：{err:#}"))?;
                return Ok(false);
            }
        };
        if fix_result.cancelled {
            self.manual_pause("")?;
            return Ok(false);
        }

        if let Some(id) = &fix_result.session_id {
            self.state.set_dev_session(Some(id.clone()));
        }
        if let Some(err) = &fix_result.error {
            self.pause(format!(
                "开发修复执行失败：{}（{err}）",
                fix_result.describe_failure()
            ))?;
            return Ok(false);
        }
        if !crate::workspace::file_is_non_empty(&self.ws.dev_report(), 50) {
            self.pause(format!(
                "开发修复后未更新 report/REPORT.md；事件流：{}",
                fix_result.stdout_log.display()
            ))?;
            return Ok(false);
        }

        let archived = self.archive_dev_report()?;
        self.state.artifacts.dev_report = Some(archived.display().to_string());
        self.reporter.info(&format!(
            "开发修复完成，用时 {:.0} 秒；更新报告 {}；重新提交检查",
            fix_result.duration.as_secs_f64(),
            self.ws.relative_display(&archived.display().to_string())
        ));
        self.save()?;
        Ok(true)
    }

    /// 用户验收通过：写交付摘要并进入终态。
    pub async fn accept(&mut self) -> Result<()> {
        if self.state.status != StageStatus::AwaitingAcceptance {
            bail!("当前状态不可验收：{}", self.state.status.label());
        }
        self.deliver()?;
        // 待验收阶段暂存的后续需求建议要保留，验收后让用户直接创建 REQ。
        self.set_status(StageStatus::Accepted, "用户验收通过")?;
        self.reporter.stage("验收完成");
        Ok(())
    }

    /// 用户验收打回：按用户选择退回开发修复，或退回 PM 调整文档。
    pub async fn reject_acceptance(
        &mut self,
        feedback: String,
        target: RejectTarget,
    ) -> Result<()> {
        if self.state.status != StageStatus::AwaitingAcceptance {
            bail!("当前状态不可打回：{}", self.state.status.label());
        }
        let feedback = feedback.trim().to_string();
        if feedback.is_empty() {
            bail!("打回意见不能为空");
        }

        if self.state.suspend_pending_change() {
            let event = format!(
                "{} 已打回，REQ 草稿已暂停。\n当前需求修复并通过检查后，草稿会恢复为待确认建议；你也可以现在明确说取消。",
                self.ws.active_iteration_id()
            );
            if let Err(err) = chat::append(&self.ws.chat_path(), &ChatMessage::new("event", &event))
            {
                self.reporter.warn(&format!("写入暂停草稿事件失败：{err}"));
            }
            self.reporter.info("打回当前需求，已暂停后续需求草稿");
        }
        self.save()?;

        self.state.reject_count += 1;
        if self.state.reject_count > self.state.max_reject_count {
            self.pause(format!(
                "打回次数已达上限（{} 次），需要人工介入仲裁",
                self.state.max_reject_count
            ))?;
            return Ok(());
        }

        match target {
            RejectTarget::Docs => {
                self.reporter.stage("用户验收打回：退回 PM 调整需求文档");
                self.reporter.info(&format!("用户意见：{feedback}"));
                self.generate_docs(Some(feedback), StageStatus::AwaitingDocConfirm)
                    .await
            }
            RejectTarget::Dev => {
                // 验收打回也要留痕，PM 复审时能看到用户原始意见。
                let chat_text = format!("【验收打回】\n{feedback}");
                if let Err(err) =
                    chat::append(&self.ws.chat_path(), &ChatMessage::new("user", &chat_text))
                {
                    self.reporter
                        .warn(&format!("写入验收打回到聊天记录失败：{err}"));
                }

                // 检查报告独立编号：不覆盖上一轮 PM 的 PASS 报告。
                let round = self.ws.next_review_round();
                let review_path = self.ws.review_path(round);
                let content = format!(
                    "# 第 {round} 次检查报告（用户验收打回）\n\n\
                     ## 结论：不通过\n\n\
                     ## 不通过项（必须修复）\n\n\
                     {feedback}\n\n\
                     CHECK: FAIL\n"
                );
                std::fs::write(&review_path, content)
                    .with_context(|| format!("写入用户打回意见失败：{}", review_path.display()))?;
                self.state
                    .artifacts
                    .reviews
                    .push(review_path.display().to_string());

                if !self.fix_round(round, self.state.reject_count).await? {
                    return Ok(());
                }
                self.review_loop(StageStatus::AwaitingAcceptance).await
            }
        }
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
        let accepted_at = timestamp();
        let dev_report = self
            .ws
            .relative_display(&self.ws.dev_report_archive_path().display().to_string());
        let delivery_rel = self.ws.report_relative() + "/DELIVERY.md";
        let content = format!(
            "# 交付摘要\n\n\
             - 任务：{}（{}）\n\
             - 会话数据目录：`{}`\n\
             - 代码工作目录：`{code_dir}`\n\
             - 检查结论：通过\n\
             - 打回次数：{}\n\
             - 完成时间：{}\n\n\
             ## 产物\n\n\
             - 需求文档：`{docs_dir}/REQUIREMENT.md`\n\
             - 验收标准：`{docs_dir}/ACCEPTANCE.md`\n\
             - 交接说明：`{docs_dir}/HANDOFF.md`\n\
             - 代码目录：`{code_dir}`（{} 个文件，{:.1} KB）\n\
             - 开发报告：`{dev_report}`\n\
             - 检查报告：{}\n\
             - 时间线：`logs/timeline.md`\n\
             - 原始事件流：`logs/*.jsonl`\n\n\
             ## 如何验收\n\n\
             1. 打开 `{docs_dir}/ACCEPTANCE.md`，逐条对照。\n\
             2. 在 `{code_dir}` 按 `{dev_report}` 的「如何运行」启动，实际点一遍。\n\n\
             ## 代码文件示例\n\n{}\n",
            self.state.title,
            self.state.task_id,
            self.ws.display_root(),
            self.state.reject_count,
            accepted_at,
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
            .with_context(|| "创建当前 REQ 报告目录失败")?;
        let delivery_path = self.ws.delivery_path();
        std::fs::write(&delivery_path, &content)
            .with_context(|| format!("写入 {} 失败", delivery_path.display()))?;
        let entry = format!(
            "## {}「{}」\n\n\
             - 验收时间：{}\n\
             - 验收标准：`{docs_dir}/ACCEPTANCE.md`\n\
             - 交付摘要：`{delivery_rel}`\n\
             - 代码目录：`{code_dir}`（{} 个文件，{:.1} KB）\n\
             - 检查报告：`{}`\n",
            self.ws.active_iteration_id(),
            self.state.title,
            accepted_at,
            code.files,
            code.bytes as f64 / 1024.0,
            review_list
        );
        self.ws
            .append_changelog(&self.ws.active_iteration_id(), &entry)?;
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
        self.reporter.info(&format!("检查报告：{review_list}"));
        self.reporter.info(&format!(
            "交付摘要：{}",
            self.ws.report_relative() + "/DELIVERY.md"
        ));
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct RawChange {
    kind: ChangeKind,
    #[serde(default)]
    title: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    commit: bool,
    /// PM 自己声明「这一轮还在等用户回答」。
    #[serde(default, alias = "needs_answer")]
    needs_answer: bool,
    #[serde(default)]
    questions: Vec<String>,
    /// PM 明确声明「信息齐全、可以直接动手」；缺省视为齐全，写 false 则等用户。
    #[serde(default)]
    ready: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawAction {
    action: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    acs: Vec<String>,
    #[serde(default)]
    note: Option<String>,
}

/// 只接受明确标记的 `action` 代码块；解析后仍要由用户确认才会执行。
fn parse_action_proposal(
    reply: &str,
    status: StageStatus,
    acceptance_items: &[crate::workspace::AcceptanceItem],
) -> Option<ActionProposal> {
    let start = reply.rfind("```action")?;
    let rest = &reply[start + "```action".len()..];
    let end = rest.find("```")?;
    let raw: RawAction = serde_json::from_str(rest[..end].trim()).ok()?;
    let kind = match raw.action.trim() {
        "generate_docs" => ActionKind::GenerateDocs,
        "start_dev" => ActionKind::StartDev,
        "accept" => ActionKind::Accept,
        "reject_acceptance" => ActionKind::RejectAcceptance,
        _ => return None,
    };
    if !kind.allowed_in(status) {
        return None;
    }

    let reason = if raw.reason.trim().is_empty() {
        format!("PM 建议{}", kind.label())
    } else {
        raw.reason.trim().to_string()
    };
    if kind != ActionKind::RejectAcceptance {
        return Some(ActionProposal {
            id: String::new(),
            kind,
            reason,
            target: None,
            acs: Vec::new(),
            note: None,
            created_at: timestamp(),
        });
    }

    let target = raw.target.as_deref().unwrap_or("dev").trim().to_string();
    if target != "dev" && target != "docs" {
        return None;
    }
    let mut acs = Vec::new();
    for id in raw.acs {
        let id = id.trim().to_string();
        if !id.is_empty() && acceptance_items.iter().any(|item| item.id == id) && !acs.contains(&id)
        {
            acs.push(id);
        }
    }
    let note = raw
        .note
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    if acs.is_empty() && note.is_none() {
        return None;
    }
    Some(ActionProposal {
        id: String::new(),
        kind,
        reason,
        target: Some(target),
        acs,
        note,
        created_at: timestamp(),
    })
}

/// 只接受明确标记的 `change` 代码块，避免把普通回答里的 JSON 当动作。
fn parse_change_proposal(reply: &str, requirement: &str) -> Option<ChangeProposal> {
    let start = reply.rfind("```change")?;
    let rest = &reply[start + "```change".len()..];
    let end = rest.find("```")?;
    let raw: RawChange = serde_json::from_str(rest[..end].trim()).ok()?;
    let title = raw.title.trim().to_string();
    let title = if title.is_empty() {
        requirement
            .lines()
            .next()
            .unwrap_or("后续需求")
            .trim()
            .chars()
            .take(24)
            .collect()
    } else {
        title
    };
    let reason = if raw.reason.trim().is_empty() {
        "PM 判断这是后续变更".to_string()
    } else {
        raw.reason.trim().to_string()
    };
    // 用户不再需要单独的 Project 类型；旧建议统一并回新需求。
    let kind = if raw.kind == ChangeKind::Project {
        ChangeKind::Feature
    } else {
        raw.kind
    };
    // 只认结构化声明。不再用「问号 / 请确认」这类文字猜测：
    // PM 常写「确认后我就开始」，那是陈述计划，猜错会让小任务又退回到等确认。
    let questions: Vec<String> = raw
        .questions
        .into_iter()
        .map(|question| question.trim().to_string())
        .filter(|question| !question.is_empty())
        .collect();
    let needs_answer = raw.needs_answer || !questions.is_empty() || raw.ready == Some(false);
    Some(ChangeProposal {
        id: String::new(),
        kind,
        title,
        reason,
        requirement: requirement.to_string(),
        status: ChangeStatus::Proposed,
        needs_answer,
        questions,
        result: None,
        commit: raw.commit,
        created_at: timestamp(),
    })
}

/// 待验收阶段可以先暂存后续需求建议；最终创建仍需用户验收后确认。
/// 需求讨论阶段（新会话）也允许提变更，但只能是小任务（纯文档），见 `change_rule`。
fn can_propose_followup(status: StageStatus) -> bool {
    matches!(
        status,
        StageStatus::Chatting
            | StageStatus::AwaitingAcceptance
            | StageStatus::Accepted
            | StageStatus::Delivered
    )
}

/// 阶段进入/完成事件：让用户在聊天里看到关键流转，而不只看动态面板。
fn stage_event_text(
    req_id: &str,
    from: StageStatus,
    to: StageStatus,
    reason: &str,
) -> Option<String> {
    // 回到「需求讨论」只在新会话里做小任务时发生（Ops/Patch 结束），
    // 这时候必须给用户一条完成回执，否则聊天里只剩「开始处理」。
    if to == StageStatus::Chatting {
        return match from {
            StageStatus::OpsRunning => Some(format!(
                "{req_id} 运维小任务已完成：PM 已改好文档；改动可在「项目」页签对照，变更单见 CHG 记录。"
            )),
            StageStatus::PatchRunning => {
                Some(format!("{req_id} 补丁已完成，回到需求讨论。"))
            }
            _ => None,
        };
    }
    let message = match to {
        StageStatus::DocsGenerating => {
            if from == StageStatus::AwaitingDocConfirm {
                format!("{req_id} 已退回文档，PM 开始按意见调整。")
            } else {
                format!("{req_id} 开始生成需求文档。")
            }
        }
        StageStatus::AwaitingDocConfirm => {
            format!("{req_id} 文档已生成，请在聊天里检查；确认后开始开发。")
        }
        StageStatus::DocsReady => format!("{req_id} 文档已生成。"),
        StageStatus::DevRunning => {
            format!("{req_id} 文档已确认，开发开始。")
        }
        StageStatus::Reviewing => {
            if from == StageStatus::DevFixing {
                format!("{req_id} 开发已完成修复，PM 开始复审。")
            } else {
                format!("{req_id} 开发完成，PM 开始复审。")
            }
        }
        StageStatus::DevFixing => {
            if from == StageStatus::AwaitingAcceptance {
                format!("{req_id} 验收打回，开发开始修复。")
            } else {
                format!("{req_id} PM 复审未通过，开发开始修复。")
            }
        }
        StageStatus::PatchRunning => {
            format!("{req_id} 开始执行补丁，PM 先补充文档，再由开发在原会话修改。")
        }
        StageStatus::OpsRunning => {
            format!("{req_id} 开始处理运维小任务，PM 直接修改文档。")
        }
        StageStatus::AwaitingAcceptance => {
            format!("{req_id} PM 复审通过，请验收。")
        }
        StageStatus::Delivered => {
            if from == StageStatus::PatchRunning || from == StageStatus::OpsRunning {
                format!("{req_id} 后续变更已完成，回到已交付状态。")
            } else {
                format!("{req_id} PM 复审通过，已交付。")
            }
        }
        StageStatus::Accepted => {
            if from == StageStatus::PatchRunning || from == StageStatus::OpsRunning {
                format!("{req_id} 后续变更已完成，回到已完成状态。")
            } else {
                format!("{req_id} 验收通过，本需求已完成。")
            }
        }
        StageStatus::Paused => {
            format!("{req_id} 流程已暂停：{reason}")
        }
        _ => return None,
    };
    Some(message)
}

/// 从 PM 复审报告中提取人能直接看的结论摘要，避免用户去翻 markdown 表格。
fn review_result_event_text(
    req_id: &str,
    round: u32,
    verdict: CheckVerdict,
    review_file: &str,
    report: Option<String>,
) -> String {
    let report = report.unwrap_or_default();
    let mut ac_total = 0usize;
    let mut ac_failed: Vec<String> = Vec::new();
    let mut regression_total = 0usize;
    let mut regression_failed: Vec<String> = Vec::new();

    for line in report.lines() {
        let cells: Vec<&str> = line
            .trim()
            .trim_start_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() < 2 {
            continue;
        }
        if cells[0].starts_with("AC-") {
            ac_total += 1;
            if !is_pass_cell(cells[1]) {
                ac_failed.push(cells[0].to_string());
            }
        } else if cells[0].starts_with("REQ-") && cells.len() >= 3 {
            regression_total += 1;
            if !is_pass_cell(cells[2]) {
                regression_failed.push(format!("{} {}", cells[0], cells[1]));
            }
        }
    }

    let mut lines = vec![format!(
        "{req_id} PM 复审{}（第 {round} 次）",
        verdict.label()
    )];
    if ac_total > 0 {
        if ac_failed.is_empty() {
            lines.push(format!("当前 AC：{ac_total}/{ac_total} 通过。"));
        } else {
            lines.push(format!(
                "当前 AC：{}/{ac_total} 通过；不通过项：{}。",
                ac_total - ac_failed.len(),
                ac_failed.join("、")
            ));
        }
    }
    if regression_total > 0 {
        if regression_failed.is_empty() {
            lines.push(format!(
                "回归检查：{regression_total}/{regression_total} 通过。"
            ));
        } else {
            lines.push(format!(
                "回归检查：{}/{regression_total} 通过；不通过项：{}。",
                regression_total - regression_failed.len(),
                regression_failed.join("；")
            ));
        }
    }
    if report.trim().is_empty() {
        lines.push("本轮没有生成结构化检查报告。".to_string());
    } else {
        lines.push(format!("检查报告：{review_file}"));
    }
    lines.join("\n")
}

/// 表格判定列兼容“通过 / 不通过 / 失败”等写法。
fn is_pass_cell(value: &str) -> bool {
    let value = value.trim();
    !value.contains("不通过") && !value.contains("失败") && !value.contains("FAIL")
}

fn strip_change_block(reply: &str) -> String {
    strip_marked_block(reply, "change")
}

fn strip_action_block(reply: &str) -> String {
    strip_marked_block(reply, "action")
}

fn strip_marked_block(reply: &str, marker: &str) -> String {
    let opening = format!("```{marker}");
    let Some(start) = reply.rfind(&opening) else {
        return reply.trim().to_string();
    };
    let rest = &reply[start + opening.len()..];
    let Some(end) = rest.find("```") else {
        return reply.trim().to_string();
    };
    let end = start + opening.len() + end + 3;
    format!("{}{}", &reply[..start], &reply[end..])
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_change_proposal_from_marker() {
        let reply = "我建议新建一个需求。\n\n```change\n{\"kind\":\"feature\",\"title\":\"增加导出\",\"reason\":\"新增 AC\"}\n```";
        let proposal = parse_change_proposal(reply, "再加一个导出功能").unwrap();
        assert_eq!(proposal.kind, ChangeKind::Feature);
        assert_eq!(proposal.title, "增加导出");
        assert_eq!(proposal.requirement, "再加一个导出功能");
        let text = strip_change_block(reply);
        assert_eq!(text, "我建议新建一个需求。");
    }

    #[test]
    fn only_delivery_and_chatting_statuses_allow_followup_proposals() {
        assert!(can_propose_followup(StageStatus::AwaitingAcceptance));
        assert!(can_propose_followup(StageStatus::Accepted));
        assert!(can_propose_followup(StageStatus::Delivered));
        // 需求讨论阶段允许提变更，但只允许 ops（见 change_rule）。
        assert!(can_propose_followup(StageStatus::Chatting));
        assert!(!can_propose_followup(StageStatus::DevRunning));
        assert!(!can_propose_followup(StageStatus::Reviewing));
    }

    #[test]
    fn ignores_unmarked_json_and_parses_patch() {
        assert!(parse_change_proposal("普通回答 {\"kind\":\"feature\"}", "问题").is_none());
        let reply = "```change\n{\"kind\":\"patch\",\"title\":\"改文案\"}\n```";
        let proposal = parse_change_proposal(reply, "按钮文字改一下").unwrap();
        assert_eq!(proposal.kind, ChangeKind::Patch);
        assert!(!proposal.kind.can_create_iteration());
    }

    #[test]
    fn change_with_open_question_will_not_auto_start() {
        // 显式结构化声明：带问题清单 → 不自动执行。
        let reply = "```change\n{\"kind\":\"ops\",\"title\":\"写速览文档\",\"needsAnswer\":true,\"questions\":[\"语言用中文还是中英双份\"]}\n```";
        let proposal = parse_change_proposal(reply, "写份说明文档").unwrap();
        assert!(proposal.needs_answer);
        assert_eq!(
            proposal.questions,
            vec!["语言用中文还是中英双份".to_string()]
        );
        assert!(!proposal.can_auto_start());

        // 结构化声明 ready:false。
        let reply = "```change\n{\"kind\":\"ops\",\"title\":\"写说明文档\",\"ready\":false}\n```";
        let proposal = parse_change_proposal(reply, "写份说明文档").unwrap();
        assert!(proposal.needs_answer);
        assert!(!proposal.can_auto_start());

        // 只是正文里出现问号/「确认后」，属于陈述计划，不据此拦自动执行。
        let reply = "确认两点：中文还是中英双份？\n\n我先提议这个 ops 任务，确认后我就开始读项目并产出说明文件。\n\n```change\n{\"kind\":\"ops\",\"title\":\"写说明文档\"}\n```";
        let proposal = parse_change_proposal(reply, "写份说明文档").unwrap();
        assert!(!proposal.needs_answer, "文字猜测已移除，不再误判");
        assert!(proposal.can_auto_start());

        // 明确 ready:true：正常自动执行。
        let reply = "纯文档任务，我按 ops 走。\n\n```change\n{\"kind\":\"ops\",\"title\":\"补 CHANGELOG\",\"ready\":true}\n```";
        let proposal = parse_change_proposal(reply, "补一条 CHANGELOG").unwrap();
        assert!(!proposal.needs_answer);
        assert!(proposal.can_auto_start());
    }

    #[test]
    fn ops_finishing_inside_new_session_emits_completion_event() {
        let text = stage_event_text(
            "REQ-001",
            StageStatus::OpsRunning,
            StageStatus::Chatting,
            "运维任务完成",
        )
        .expect("新会话里的小任务结束必须给完成回执");
        assert!(text.contains("已完成"), "实际：{text}");

        // 其他回到聊天的路径不制造噪音事件。
        assert!(stage_event_text(
            "REQ-001",
            StageStatus::Accepted,
            StageStatus::Chatting,
            "新建需求 REQ-002"
        )
        .is_none());
    }

    #[test]
    fn project_proposal_is_normalized_to_feature() {
        let reply = "```change\n{\"kind\":\"project\",\"title\":\"另一个产品\"}\n```";
        let proposal = parse_change_proposal(reply, "再做一个新产品").unwrap();
        assert_eq!(proposal.kind, ChangeKind::Feature);
        assert!(proposal.kind.can_create_iteration());
    }

    #[test]
    fn parses_action_only_in_allowed_status() {
        let reply = "好的，准备开始开发。\n\n```action\n{\"action\":\"start_dev\",\"reason\":\"文档已确认\"}\n```";
        let action = parse_action_proposal(reply, StageStatus::AwaitingDocConfirm, &[]).unwrap();
        assert_eq!(action.kind, ActionKind::StartDev);
        assert_eq!(action.reason, "文档已确认");
        assert_eq!(strip_action_block(reply), "好的，准备开始开发。");
        assert!(
            parse_action_proposal(reply, StageStatus::Chatting, &[]).is_none(),
            "聊天阶段不能直接提出开始开发"
        );
    }

    #[test]
    fn parses_reject_action_with_valid_ac() {
        let items = vec![crate::workspace::AcceptanceItem {
            id: "AC-2".to_string(),
            text: "错误提示可见".to_string(),
        }];
        let reply = "```action\n{\"action\":\"reject_acceptance\",\"target\":\"dev\",\"acs\":[\"AC-2\",\"AC-9\"],\"note\":\"请修复\"}\n```";
        let action = parse_action_proposal(reply, StageStatus::AwaitingAcceptance, &items).unwrap();
        assert_eq!(action.kind, ActionKind::RejectAcceptance);
        assert_eq!(action.target.as_deref(), Some("dev"));
        assert_eq!(action.acs, vec!["AC-2"]);
        assert_eq!(action.note.as_deref(), Some("请修复"));
    }

    #[test]
    fn review_result_event_summarizes_report() {
        let report = r##"
| AC 编号 | 判定 | 证据 |
| AC-1 | 通过 | ok |
| AC-2 | 不通过 | ui missing |

## 回归检查

| 旧 REQ | 旧 AC | 判定 |
| REQ-000 | AC-1 | 通过 |
| REQ-000 | AC-2 | 不通过 |
CHECK: FAIL
"##;
        let text = review_result_event_text(
            "REQ-001",
            2,
            CheckVerdict::Fail,
            "report/iterations/REQ-001/REVIEW-2.md",
            Some(report.to_string()),
        );
        assert!(text.contains("REQ-001 PM 复审不通过（第 2 次）"));
        assert!(text.contains("当前 AC：1/2 通过；不通过项：AC-2。"));
        assert!(text.contains("回归检查：1/2 通过；不通过项：REQ-000 AC-2。"));
        assert!(text.contains("report/iterations/REQ-001/REVIEW-2.md"));
    }

    #[test]
    fn key_stage_transitions_have_chat_events() {
        assert_eq!(
            stage_event_text(
                "REQ-001",
                StageStatus::DocsGenerating,
                StageStatus::AwaitingDocConfirm,
                "三份文档齐备"
            )
            .as_deref(),
            Some("REQ-001 文档已生成，请在聊天里检查；确认后开始开发。")
        );
        assert_eq!(
            stage_event_text(
                "REQ-001",
                StageStatus::DevRunning,
                StageStatus::Reviewing,
                "第 1 次检查"
            )
            .as_deref(),
            Some("REQ-001 开发完成，PM 开始复审。")
        );
        assert_eq!(
            stage_event_text(
                "REQ-001",
                StageStatus::Reviewing,
                StageStatus::AwaitingAcceptance,
                "检查通过"
            )
            .as_deref(),
            Some("REQ-001 PM 复审通过，请验收。")
        );
        assert_eq!(
            stage_event_text(
                "REQ-001",
                StageStatus::AwaitingAcceptance,
                StageStatus::Accepted,
                "用户验收通过"
            )
            .as_deref(),
            Some("REQ-001 验收通过，本需求已完成。")
        );
        assert!(
            stage_event_text(
                "REQ-001",
                StageStatus::Chatting,
                StageStatus::Chatting,
                "相同状态"
            )
            .is_none()
        );
    }
}
