//! 任务台账：状态机枚举与 state.json 的原子读写。

use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 第一期实现的状态子集（与设计方案的状态机一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StageStatus {
    /// 需求已落盘，等待 PM 产出文档
    InputReady,
    /// 需求讨论中（Web 会话创建后的初始状态）
    Chatting,
    /// PM 正在产出三份文档
    DocsGenerating,
    /// 三份文档已就绪（CLI 自动确认）
    DocsReady,
    /// 文档待用户确认（Web）
    AwaitingDocConfirm,
    /// 开发正在实现
    DevRunning,
    /// PM 正在检查
    Reviewing,
    /// 开发正在按检查报告修复
    DevFixing,
    /// 已验收后正在按补丁修改文档和代码
    PatchRunning,
    /// PM 正在直接处理 README、文档、CHANGELOG 等小任务
    OpsRunning,
    /// 检查通过，已交付（CLI 终态）
    Delivered,
    /// 检查通过，等待用户验收（Web）
    AwaitingAcceptance,
    /// 用户验收通过（Web 终态）
    Accepted,
    /// 异常挂起，等待人工介入
    Paused,
}

impl StageStatus {
    pub fn label(self) -> &'static str {
        match self {
            StageStatus::InputReady => "需求已接收",
            StageStatus::Chatting => "需求讨论中",
            StageStatus::DocsGenerating => "文档产出中",
            StageStatus::DocsReady => "文档已就绪",
            StageStatus::AwaitingDocConfirm => "待确认文档",
            StageStatus::DevRunning => "开发中",
            StageStatus::Reviewing => "检查中",
            StageStatus::DevFixing => "打回修复中",
            StageStatus::PatchRunning => "补丁执行中",
            StageStatus::OpsRunning => "PM 处理中",
            StageStatus::Delivered => "已交付",
            StageStatus::AwaitingAcceptance => "待验收",
            StageStatus::Accepted => "已完成",
            StageStatus::Paused => "已暂停",
        }
    }

    /// 当前是否由某个 agent 在执行（用于前端锁定输入与防重复触发）。
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            StageStatus::DocsGenerating
                | StageStatus::DevRunning
                | StageStatus::Reviewing
                | StageStatus::DevFixing
                | StageStatus::PatchRunning
                | StageStatus::OpsRunning
        )
    }

    /// 当前谁在干活，用于状态条。
    pub fn actor(self) -> &'static str {
        match self {
            StageStatus::Chatting => "你 + PM",
            StageStatus::DocsGenerating => "PM",
            StageStatus::AwaitingDocConfirm => "你",
            StageStatus::DevRunning | StageStatus::DevFixing => "开发",
            StageStatus::Reviewing => "PM",
            StageStatus::PatchRunning => "PM + 开发",
            StageStatus::OpsRunning => "PM",
            StageStatus::AwaitingAcceptance | StageStatus::Paused => "你",
            StageStatus::Accepted | StageStatus::Delivered => "无",
            StageStatus::InputReady | StageStatus::DocsReady => "无",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifacts {
    #[serde(default)]
    pub input_requirement: Option<String>,
    #[serde(default)]
    pub requirement_doc: Option<String>,
    #[serde(default)]
    pub acceptance_doc: Option<String>,
    #[serde(default)]
    pub handoff_doc: Option<String>,
    #[serde(default)]
    pub code_dir: Option<String>,
    #[serde(default)]
    pub dev_report: Option<String>,
    #[serde(default)]
    pub reviews: Vec<String>,
    #[serde(default)]
    pub delivery: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub at: String,
    pub from: StageStatus,
    pub to: StageStatus,
    pub reason: String,
}

/// 需求迭代的类型。当前只做单迭代，字段先留给后续分类使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IterationKind {
    Feature,
    Module,
    Refactor,
}

impl Default for IterationKind {
    fn default() -> Self {
        Self::Feature
    }
}

impl IterationKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Feature => "新需求",
            Self::Module => "模块扩展",
            Self::Refactor => "重构",
        }
    }
}

/// 交付后变更建议的类型。Patch/Ops 目前只记录建议，不自动执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Patch,
    Feature,
    Module,
    Project,
    Ops,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Patch => "补丁",
            ChangeKind::Feature => "新需求",
            ChangeKind::Module => "模块扩展",
            // 不再单独创建“新项目”；旧数据里的 project 统一按新需求处理。
            ChangeKind::Project => "新需求",
            ChangeKind::Ops => "运维小任务",
        }
    }

    /// 新需求/模块扩展（以及旧 project 建议）都可以落成当前项目下的 REQ。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn can_create_iteration(self) -> bool {
        matches!(
            self,
            ChangeKind::Feature | ChangeKind::Module | ChangeKind::Project
        )
    }
}

/// 变更单的生命周期。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeStatus {
    #[default]
    Proposed,
    Running,
    Done,
    Rejected,
    Superseded,
}

impl ChangeStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Proposed => "待确认",
            Self::Running => "执行中",
            Self::Done => "已完成",
            Self::Rejected => "已忽略",
            Self::Superseded => "已改判",
        }
    }
}

/// 当前阶段可由 PM 提议、用户最终确认的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionKind {
    GenerateDocs,
    StartDev,
    Accept,
    RejectAcceptance,
}

impl ActionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::GenerateDocs => "生成文档",
            Self::StartDev => "开始开发",
            Self::Accept => "验收通过",
            Self::RejectAcceptance => "打回修改",
        }
    }

    pub fn allowed_in(self, status: StageStatus) -> bool {
        match self {
            Self::GenerateDocs => status == StageStatus::Chatting,
            Self::StartDev => matches!(
                status,
                StageStatus::AwaitingDocConfirm | StageStatus::DocsReady
            ),
            Self::Accept | Self::RejectAcceptance => status == StageStatus::AwaitingAcceptance,
        }
    }
}

/// PM 对当前阶段下一步给出的建议；用户确认前不执行。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionProposal {
    #[serde(default)]
    pub id: String,
    pub kind: ActionKind,
    #[serde(default)]
    pub reason: String,
    /// 仅打回动作使用：dev / docs。
    #[serde(default)]
    pub target: Option<String>,
    /// 仅打回动作使用：不通过的 AC 编号。
    #[serde(default)]
    pub acs: Vec<String>,
    /// 仅打回动作使用：补充说明。
    #[serde(default)]
    pub note: Option<String>,
    pub created_at: String,
}

/// PM 对用户后续输入给出的变更建议，等待用户确认或改判。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeProposal {
    #[serde(default)]
    pub id: String,
    pub kind: ChangeKind,
    pub title: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub requirement: String,
    #[serde(default)]
    pub status: ChangeStatus,
    /// PM 在同一轮里还有待用户回答的问题：调度器据此不自动执行。
    #[serde(default)]
    pub needs_answer: bool,
    /// 具体待回答的问题，显示在变更卡片上。
    #[serde(default)]
    pub questions: Vec<String>,
    #[serde(default)]
    pub result: Option<String>,
    /// 用户明确说“提交一下”时，Ops 完成后由调度器提交文档。
    #[serde(default)]
    pub commit: bool,
    pub created_at: String,
}

impl ChangeProposal {
    /// 能否不等用户点确认就自动执行：只有纯文档小任务，
    /// 且 PM 没有在同一条回复里留着待回答的问题。
    pub fn can_auto_start(&self) -> bool {
        self.kind == ChangeKind::Ops && !self.needs_answer && self.questions.is_empty()
    }
}

/// 一个需求迭代（REQ-001、REQ-002...）。
///
/// 兼容期把 `docs_dir` 放在迭代上；旧任务仍然使用 `docs/`，新任务使用
/// `docs/iterations/REQ-001/`。状态和开发会话先与 TaskState 同步，后续
/// 多 REQ 时再把这些字段完全下沉。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Iteration {
    pub id: String,
    pub project_id: String,
    pub title: String,
    #[serde(default)]
    pub kind: IterationKind,
    pub status: StageStatus,
    #[serde(default)]
    pub dev_session_id: Option<String>,
    pub docs_dir: String,
    pub created_at: String,
    #[serde(default)]
    pub accepted_at: Option<String>,
}

/// 项目级元数据。当前一个任务就是一个项目，只有一个活动迭代。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub pm_session_id: String,
    pub active_iteration_id: Option<String>,
    pub iterations: Vec<Iteration>,
}

/// 会话标题占位符：还没聊过天时用它，聊过之后用第一条用户消息生成。
pub const DEFAULT_TITLE: &str = "新会话";

/// 用第一条用户消息生成标题：压成一行，最多 24 个字符，超出加省略号。
pub fn title_from_message(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let flat = flat.trim();
    if flat.is_empty() {
        return DEFAULT_TITLE.to_string();
    }
    let mut title: String = flat.chars().take(24).collect();
    if flat.chars().count() > 24 {
        title.push('…');
    }
    title
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskState {
    pub task_id: String,
    pub title: String,
    pub status: StageStatus,
    pub pm_session_id: String,
    #[serde(default)]
    pub dev_session_id: Option<String>,
    #[serde(default)]
    pub reject_count: u32,
    pub max_reject_count: u32,
    #[serde(default)]
    pub artifacts: Artifacts,
    #[serde(default)]
    pub history: Vec<Transition>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// 调试用：剩余多少次检查要被强制判为 FAIL（见 `run --simulate-reject`）。
    #[serde(default)]
    pub simulate_reject_left: u32,
    #[serde(default)]
    pub project: Project,
    /// 已交付后，PM 对最近一条用户消息给出的变更建议；确认或忽略后清空。
    #[serde(default)]
    pub pending_change: Option<ChangeProposal>,
    /// 当前阶段 PM 提出、等待用户最终确认的动作。
    #[serde(default)]
    pub pending_action: Option<ActionProposal>,
    /// 当前 REQ 被打回时暂停的后续需求草稿；重新待验收后恢复为待确认建议。
    #[serde(default)]
    pub suspended_change: Option<ChangeProposal>,
    /// 已用到的变更单序号，用于生成 CHG-001、CHG-002。
    #[serde(default)]
    pub change_seq: u32,
    /// 已用到的动作提案序号，用于生成 ACT-001、ACT-002。
    #[serde(default)]
    pub action_seq: u32,
    /// 补丁/Ops 完成后要恢复的交付状态（Accepted 或 Delivered）。
    #[serde(default)]
    pub change_return_status: Option<StageStatus>,
    /// 补丁/Ops 的当前子阶段：patchDocs / patchDev / ops。
    #[serde(default)]
    pub change_phase: Option<String>,
    /// 会话所属工作区 ID（新布局为 `ws-N`）。旧会话没有该字段，前端归入「旧会话」分组。
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// 代码所在的目标目录（用户打开的项目目录）。旧会话为空，代码在 `root/code`。
    #[serde(default)]
    pub work_dir: Option<String>,
    /// 软删除标记：任务目录保留在磁盘上，只从会话列表里隐藏。
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub hidden_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl TaskState {
    pub fn new(task_id: &str, title: &str, max_reject_count: u32) -> Self {
        let now = timestamp();
        let pm_session_id = format!("{task_id}-pm");
        let iteration = Iteration {
            id: "REQ-001".to_string(),
            project_id: task_id.to_string(),
            title: title.to_string(),
            kind: IterationKind::Feature,
            status: StageStatus::InputReady,
            dev_session_id: None,
            docs_dir: "docs/iterations/REQ-001".to_string(),
            created_at: now.clone(),
            accepted_at: None,
        };
        Self {
            task_id: task_id.to_string(),
            title: title.to_string(),
            status: StageStatus::InputReady,
            pm_session_id: pm_session_id.clone(),
            dev_session_id: None,
            reject_count: 0,
            max_reject_count,
            artifacts: Artifacts::default(),
            history: Vec::new(),
            last_error: None,
            simulate_reject_left: 0,
            project: Project {
                id: task_id.to_string(),
                title: title.to_string(),
                pm_session_id,
                active_iteration_id: Some(iteration.id.clone()),
                iterations: vec![iteration],
            },
            pending_change: None,
            pending_action: None,
            suspended_change: None,
            change_seq: 0,
            action_seq: 0,
            change_return_status: None,
            change_phase: None,
            workspace_id: None,
            work_dir: None,
            hidden: false,
            hidden_at: None,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    /// 绑定工作区与目标目录（新建会话时由工作区布局写入）。
    pub fn set_workspace(&mut self, workspace_id: Option<&str>, work_dir: Option<&str>) {
        self.workspace_id = workspace_id.map(str::to_string);
        self.work_dir = work_dir.map(str::to_string);
        self.updated_at = timestamp();
    }

    /// 软删除 / 恢复：只改台账标记，不动磁盘文件与状态机。
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
        self.hidden_at = hidden.then(timestamp);
        self.updated_at = timestamp();
    }

    /// 生成下一张变更单编号，并递增序号。
    pub fn next_change_id(&mut self) -> String {
        self.change_seq += 1;
        self.updated_at = timestamp();
        format!("CHG-{:03}", self.change_seq)
    }

    /// 生成下一个动作提案编号。
    pub fn next_action_id(&mut self) -> String {
        self.action_seq += 1;
        self.updated_at = timestamp();
        format!("ACT-{:03}", self.action_seq)
    }

    /// 记录一次状态迁移（相同状态只更新原因，不重复入历史）。
    pub fn transition(&mut self, to: StageStatus, reason: impl Into<String>) {
        let reason = reason.into();
        let from = self.status;
        if from != to {
            self.history.push(Transition {
                at: timestamp(),
                from,
                to,
                reason,
            });
            self.status = to;
        }
        self.updated_at = timestamp();
        if to != StageStatus::Paused {
            self.last_error = None;
        }
        self.sync_project();
    }

    pub fn pause(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        self.transition(StageStatus::Paused, reason.clone());
        self.last_error = Some(reason);
        self.updated_at = timestamp();
    }

    /// 找到进入 Paused 前的真实阶段，用于精准重试。
    pub fn paused_from(&self) -> Option<StageStatus> {
        self.history
            .iter()
            .rev()
            .find(|item| item.to == StageStatus::Paused)
            .map(|item| item.from)
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
        self.sync_project();
    }

    pub fn set_dev_session(&mut self, session_id: Option<String>) {
        self.dev_session_id = session_id;
        self.sync_project();
    }

    /// PM 会话是否已真实建立。
    ///
    /// pi 固定 ID 模式下 `pm_session_id` 始终是 `<task-id>-pm`，`--session-id`
    /// 既建立也续聊；codebuddy 模式下首次调用前是占位 ID，不能 `--resume`。
    pub fn pm_session_established(&self) -> bool {
        self.pm_session_id != format!("{}-pm", self.task_id)
    }

    /// 由工作区在创建新任务后设置实际文档目录；旧任务保持 `docs/`。
    pub fn set_docs_dir(&mut self, docs_dir: impl Into<String>) {
        let docs_dir = docs_dir.into();
        if let Some(iter) = self.active_iteration_mut() {
            iter.docs_dir = docs_dir;
        }
    }

    pub fn next_iteration_id(&self) -> String {
        let next = self
            .project
            .iterations
            .iter()
            .filter_map(|iter| iter.id.strip_prefix("REQ-"))
            .filter_map(|number| number.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        format!("REQ-{next:03}")
    }

    /// 开启下一个需求迭代：保留旧文档，重置当前执行状态。
    pub fn begin_iteration(
        &mut self,
        title: &str,
        kind: IterationKind,
        docs_dir: impl Into<String>,
    ) -> String {
        let id = self.next_iteration_id();
        let now = timestamp();
        let iteration = Iteration {
            id: id.clone(),
            project_id: self.project.id.clone(),
            title: title.to_string(),
            kind,
            status: StageStatus::Chatting,
            dev_session_id: None,
            docs_dir: docs_dir.into(),
            created_at: now.clone(),
            accepted_at: None,
        };
        self.project.iterations.push(iteration);
        self.project.active_iteration_id = Some(id.clone());
        self.title = title.to_string();
        self.dev_session_id = None;
        self.reject_count = 0;
        self.simulate_reject_left = 0;
        self.artifacts = Artifacts::default();
        self.last_error = None;
        self.pending_change = None;
        self.pending_action = None;
        self.suspended_change = None;
        self.change_return_status = None;
        self.change_phase = None;
        self.transition(StageStatus::Chatting, format!("新建需求 {id}"));
        id
    }

    /// 当前 REQ 被打回时，把后续需求草稿从“可创建”改为“暂停”。
    pub fn suspend_pending_change(&mut self) -> bool {
        if let Some(proposal) = self.pending_change.take() {
            self.suspended_change = Some(proposal);
            self.updated_at = timestamp();
            true
        } else {
            false
        }
    }

    /// 当前 REQ 重新待验收时，恢复暂停的后续需求草稿。
    pub fn resume_suspended_change(&mut self) -> bool {
        if self.pending_change.is_none() {
            if let Some(proposal) = self.suspended_change.take() {
                self.pending_change = Some(proposal);
                self.updated_at = timestamp();
                return true;
            }
        }
        false
    }

    pub fn active_iteration(&self) -> Option<&Iteration> {
        let id = self.project.active_iteration_id.as_deref()?;
        self.project.iterations.iter().find(|iter| iter.id == id)
    }

    pub fn active_iteration_mut(&mut self) -> Option<&mut Iteration> {
        let id = self.project.active_iteration_id.clone()?;
        self.project
            .iterations
            .iter_mut()
            .find(|iter| iter.id == id)
    }

    /// 把当前任务字段同步到活动迭代，兼容旧的单任务 state.json。
    pub fn sync_project(&mut self) {
        self.normalize_project();
        self.project.title = self.title.clone();
        self.project.pm_session_id = self.pm_session_id.clone();
        let active_id = self.project.active_iteration_id.clone();
        if let Some(iter) = self
            .project
            .iterations
            .iter_mut()
            .find(|iter| Some(&iter.id) == active_id.as_ref())
        {
            iter.title = self.title.clone();
            iter.status = self.status;
            iter.dev_session_id = self.dev_session_id.clone();
            if self.status == StageStatus::Accepted && iter.accepted_at.is_none() {
                iter.accepted_at = Some(timestamp());
            }
        }
    }

    fn normalize_project(&mut self) {
        if self.project.id.is_empty() {
            self.project.id = self.task_id.clone();
        }
        if self.project.title.is_empty() {
            self.project.title = self.title.clone();
        }
        if self.project.pm_session_id.is_empty() {
            self.project.pm_session_id = self.pm_session_id.clone();
        }
        if self.project.iterations.is_empty() {
            self.project.iterations.push(Iteration {
                id: "REQ-001".to_string(),
                project_id: self.project.id.clone(),
                title: self.title.clone(),
                kind: IterationKind::Feature,
                status: self.status,
                dev_session_id: self.dev_session_id.clone(),
                docs_dir: "docs".to_string(),
                created_at: self.created_at.clone(),
                accepted_at: (self.status == StageStatus::Accepted).then(timestamp),
            });
        }
        if self
            .project
            .active_iteration_id
            .as_ref()
            .is_none_or(|id| !self.project.iterations.iter().any(|iter| &iter.id == id))
        {
            self.project.active_iteration_id =
                self.project.iterations.first().map(|iter| iter.id.clone());
        }
    }

    fn normalized(mut self) -> Self {
        self.sync_project();
        self
    }

    pub fn save(&self, state_path: &Path) -> Result<()> {
        let state = self.clone().normalized();
        let text = serde_json::to_string_pretty(&state).context("序列化 state.json 失败")?;
        let tmp = state_path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .with_context(|| format!("写入临时状态文件失败：{}", tmp.display()))?;
        if state_path.exists() {
            std::fs::remove_file(state_path)
                .with_context(|| format!("覆盖旧状态文件失败：{}", state_path.display()))?;
        }
        std::fs::rename(&tmp, state_path)
            .with_context(|| format!("重命名状态文件失败：{}", state_path.display()))?;
        Ok(())
    }

    pub fn load(state_path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(state_path)
            .with_context(|| format!("读取状态文件失败：{}", state_path.display()))?;
        let state: Self = serde_json::from_str(&raw)
            .with_context(|| format!("解析状态文件失败：{}", state_path.display()))?;
        Ok(state.normalized())
    }
}

pub fn timestamp() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_from_first_message_flattens_and_truncates() {
        assert_eq!(title_from_message("  给项目写 README  "), "给项目写 README");
        assert_eq!(
            title_from_message("第一行\n第二行\t第三行"),
            "第一行 第二行 第三行"
        );
        assert_eq!(title_from_message("   "), DEFAULT_TITLE);

        let long = "这是一个非常长的需求描述用来验证标题会被截断而不是整段塞进顶栏里";
        let title = title_from_message(long);
        assert_eq!(title.chars().count(), 25, "24 个字符 + 省略号");
        assert!(title.ends_with('…'));
    }

    #[test]
    fn wraps_legacy_state_as_req_001() {
        let dir = std::env::temp_dir().join(format!("ai-team-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{
                "taskId": "task-old",
                "title": "旧任务",
                "status": "awaitingAcceptance",
                "pmSessionId": "task-old-pm",
                "devSessionId": "task-old-dev",
                "rejectCount": 1,
                "maxRejectCount": 5,
                "createdAt": "2026-10-24 10:00:00",
                "updatedAt": "2026-10-24 10:01:00"
            }"#,
        )
        .unwrap();
        let state = TaskState::load(&path).unwrap();
        assert_eq!(state.project.id, "task-old");
        assert_eq!(
            state.project.active_iteration_id.as_deref(),
            Some("REQ-001")
        );
        assert_eq!(state.project.iterations.len(), 1);
        let iteration = state.active_iteration().unwrap();
        assert_eq!(iteration.docs_dir, "docs");
        assert_eq!(iteration.dev_session_id.as_deref(), Some("task-old-dev"));
        assert_eq!(iteration.status, StageStatus::AwaitingAcceptance);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_state_starts_with_iteration() {
        let state = TaskState::new("task-new", "新任务", 5);
        let iteration = state.active_iteration().unwrap();
        assert_eq!(iteration.id, "REQ-001");
        assert_eq!(iteration.docs_dir, "docs/iterations/REQ-001");
        assert_eq!(iteration.status, StageStatus::InputReady);
    }

    #[test]
    fn change_ids_are_sequential() {
        let mut state = TaskState::new("task-new", "新任务", 5);
        assert_eq!(state.next_change_id(), "CHG-001");
        assert_eq!(state.next_change_id(), "CHG-002");
        assert_eq!(state.next_action_id(), "ACT-001");
        assert_eq!(state.next_action_id(), "ACT-002");
    }

    #[test]
    fn begin_iteration_keeps_previous_requirement() {
        let mut state = TaskState::new("task-new", "新任务", 5);
        state.transition(StageStatus::Accepted, "验收通过");
        let id = state.begin_iteration(
            "第二个需求",
            IterationKind::Feature,
            "docs/iterations/REQ-002",
        );
        assert_eq!(id, "REQ-002");
        assert_eq!(
            state.project.active_iteration_id.as_deref(),
            Some("REQ-002")
        );
        assert_eq!(state.status, StageStatus::Chatting);
        assert_eq!(state.project.iterations.len(), 2);
        assert_eq!(state.project.iterations[0].status, StageStatus::Accepted);
        assert_eq!(state.project.iterations[1].title, "第二个需求");
        assert_eq!(
            state.project.iterations[1].docs_dir,
            "docs/iterations/REQ-002"
        );
    }

    #[test]
    fn ops_auto_starts_only_without_open_questions() {
        let mut proposal = ChangeProposal {
            id: "CHG-001".to_string(),
            kind: ChangeKind::Ops,
            title: "补 CHANGELOG".to_string(),
            reason: "纯文档".to_string(),
            requirement: "补一条记录".to_string(),
            status: ChangeStatus::Proposed,
            needs_answer: false,
            questions: Vec::new(),
            result: None,
            commit: false,
            created_at: timestamp(),
        };
        assert!(proposal.can_auto_start(), "纯文档且无提问可自动执行");

        proposal.needs_answer = true;
        assert!(!proposal.can_auto_start(), "PM 声明待回答时不自动执行");

        proposal.needs_answer = false;
        proposal.questions = vec!["中文还是中英双份？".to_string()];
        assert!(!proposal.can_auto_start(), "有问题清单时不自动执行");

        proposal.kind = ChangeKind::Patch;
        proposal.questions.clear();
        assert!(!proposal.can_auto_start(), "补丁永远要用户确认");
    }

    #[test]
    fn suspended_change_pauses_and_resumes() {
        let mut state = TaskState::new("task-new", "新任务", 5);
        state.pending_change = Some(ChangeProposal {
            id: "CHG-001".to_string(),
            kind: ChangeKind::Feature,
            title: "增加导出".to_string(),
            reason: "新增 AC".to_string(),
            requirement: "增加导出".to_string(),
            status: ChangeStatus::Proposed,
            needs_answer: false,
            questions: Vec::new(),
            result: None,
            commit: false,
            created_at: timestamp(),
        });

        assert!(state.suspend_pending_change());
        assert!(state.pending_change.is_none());
        assert!(state.suspended_change.is_some());
        assert!(!state.suspend_pending_change());

        assert!(state.resume_suspended_change());
        assert!(state.pending_change.is_some());
        assert!(state.suspended_change.is_none());
        assert!(!state.resume_suspended_change());
    }
}
