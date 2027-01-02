//! 任务台账：状态机枚举与 state.json 的原子读写。
//!
//! 只保留一条流程：讨论 → 文档 → 开发 → 检查 → 打回修复 → 交付。
//! 旧的 REQ/Patch/Ops 状态值在反序列化时归一化到新状态，旧 state.json 零搬迁。

use crate::config::CliKind;
use anyhow::{Context, Result, bail};
use chrono::Local;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::Path;
use std::time::Duration;

/// 会话状态。Web 是唯一入口，不存在「命令行自动确认」之类的中间态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StageStatus {
    /// 空闲 / 需求讨论
    Chatting,
    /// PM 正在产出三份文档
    DocsGenerating,
    /// PM 正在产出原型图
    Prototyping,
    /// PM 正在通读项目、产出 `AGENTS.md`（项目说明书）
    ContextGenerating,
    /// 开发正在实现
    DevRunning,
    /// PM 正在检查
    Reviewing,
    /// 测试正在按用例执行验收
    Testing,
    /// 开发正在按检查报告修复
    DevFixing,
    /// 检查通过，已交付
    Delivered,
}

impl StageStatus {
    pub fn label(self) -> &'static str {
        match self {
            StageStatus::Chatting => "需求讨论中",
            StageStatus::DocsGenerating => "文档产出中",
            StageStatus::Prototyping => "原型产出中",
            StageStatus::ContextGenerating => "说明书生成中",
            StageStatus::DevRunning => "开发中",
            StageStatus::Reviewing => "检查中",
            StageStatus::Testing => "测试中",
            StageStatus::DevFixing => "打回修复中",
            StageStatus::Delivered => "已交付",
        }
    }

    /// 当前是否由某个 agent 在执行（前端据此锁定输入、状态行显示进度）。
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            StageStatus::DocsGenerating
                | StageStatus::Prototyping
                | StageStatus::ContextGenerating
                | StageStatus::DevRunning
                | StageStatus::Reviewing
                | StageStatus::Testing
                | StageStatus::DevFixing
        )
    }

    /// 该阶段是否允许「后台长任务被停止/失败后，直接由下一条用户消息接上」。
    ///
    /// 新语义里没有 Paused 档：停止即回空闲。只有讨论与交付两档身后没有真实的
    /// 执行阶段，用户接着说需求本来就是流程的下一步；执行阶段被停止则是半截子
    /// 活儿，聊天只读回答，重新派单才会重启。
    pub fn resume_by_chat(self) -> bool {
        matches!(self, StageStatus::Chatting | StageStatus::Delivered)
    }

    /// 当前谁在干活。
    pub fn actor(self) -> &'static str {
        match self {
            StageStatus::Chatting => "你 + PM",
            StageStatus::DocsGenerating
            | StageStatus::Prototyping
            | StageStatus::ContextGenerating
            | StageStatus::Reviewing => "PM",
            StageStatus::Testing => "测试",
            StageStatus::DevRunning | StageStatus::DevFixing => "开发",
            StageStatus::Delivered => "无",
        }
    }
}

/// 旧版本里的状态值统一归一化，避免旧 state.json 加载失败。
///
/// - `inputReady` / `docsReady` / `awaitingDocConfirm` → `Chatting`（文档可能仍在，PM 会按需重出）
/// - `awaitingAcceptance` / `accepted` / `patchRunning` / `opsRunning` → `Delivered`
impl<'de> Deserialize<'de> for StageStatus {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match raw.trim() {
            "docsGenerating" => StageStatus::DocsGenerating,
            "prototyping" => StageStatus::Prototyping,
            "contextGenerating" => StageStatus::ContextGenerating,
            "devRunning" => StageStatus::DevRunning,
            "reviewing" => StageStatus::Reviewing,
            "testing" => StageStatus::Testing,
            "devFixing" => StageStatus::DevFixing,
            "delivered" => StageStatus::Delivered,
            // 旧状态：文档确认/待验收/补丁/运维都已合并
            "awaitingAcceptance" | "accepted" | "patchRunning" | "opsRunning" => {
                StageStatus::Delivered
            }
            // 旧「暂停」档已删除：停止即回空闲，老 state.json 的 paused 统一落到
            // 讨论态（文件、任务书都还在磁盘上，聊天或重新派单即可接着推进）。
            "paused" => StageStatus::Chatting,
            // chatting / inputReady / docsReady / awaitingDocConfirm / 未知值
            _ => StageStatus::Chatting,
        })
    }
}

/// 当前正在执行的长任务。框架据此判断「开发是否在跑」，
/// 也是 `/control/dev` 返回 409 的依据。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobState {
    /// docs / dev / review / fix
    pub kind: String,
    /// pm / dev
    pub agent: String,
    pub started_at: String,
    #[serde(default)]
    pub pid: Option<u32>,
}

impl JobState {
    pub fn label(&self) -> &'static str {
        match self.kind.as_str() {
            "docs" => "PM 正在写文档",
            "prototype" => "PM 正在画原型",
            "context" => "PM 正在生成项目说明书",
            "dev" => "开发正在实现",
            "review" => "PM 正在检查",
            "replan" => "PM 正在规划下一轮",
            "fix" => "开发正在修复",
            "goal" => "PM 正在核对目标",
            "plan-check" => "PM 正在核对执行清单",
            _ => "正在执行",
        }
    }
}

/// 目标模式的开关状态。
///
/// 只有「进行中」与「已结束」两档：结束即终态，再次开启会覆盖掉旧目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GoalStatus {
    /// 仍在推进：每一步长任务结束后由框架追问 PM「达成了吗」。
    Active,
    /// 已结束：达成 / 出错 / 用户停止，`ended_reason` 说明原因。
    Ended,
}

/// 用户设定的目标。存在会话里而不是单独文件：
/// 它是开关状态的一部分，随 `state.json` 一起原子落盘、随会话列表一起返回。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalState {
    /// 目标原文（用户开启时填的那段话）。
    pub text: String,
    pub status: GoalStatus,
    pub started_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
    /// 结束原因：达成 / 具体错误（给用户看的一句话）。
    #[serde(default)]
    pub ended_reason: Option<String>,
}

impl GoalState {
    pub fn is_active(&self) -> bool {
        self.status == GoalStatus::Active
    }
}

/// 执行清单里的一步。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    /// 顺序号，从 1 开始；替换清单时已完成的前缀保留原编号。
    pub id: u32,
    pub title: String,
    /// 关联的验收项（如 `AC-8`），没有就空。
    #[serde(default)]
    pub acceptance: Option<String>,
    #[serde(default)]
    pub status: StepStatus,
    /// 标记完成时提交的证据路径，必须真实存在。
    #[serde(default)]
    pub evidence: Vec<String>,
    /// PM 的一句话说明；标 blocked 时必填。
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub done_at: Option<String>,
    /// 归属的开发轮次（报告编号）：框架派这一步时写入，报告就能归到具体步骤。
    #[serde(default)]
    pub dev_round: Option<u32>,
    /// 归属的检查报告编号：框架在该步通过时写入。
    #[serde(default)]
    pub review_no: Option<u32>,
}

/// 单步状态。默认 `Pending`，旧台账里没有清单，不受影响。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    /// 还没开始
    #[default]
    Pending,
    /// PM 正在推进这一步
    Doing,
    /// PM 已带证据确认完成
    Done,
    /// 卡住，需要用户或外部条件
    Blocked,
}

impl StepStatus {
    pub fn label(self) -> &'static str {
        match self {
            StepStatus::Pending => "待做",
            StepStatus::Doing => "进行中",
            StepStatus::Done => "已完成",
            StepStatus::Blocked => "卡住",
        }
    }
}

/// 会话级执行清单。挂 `state.json`，**不依赖目标模式**：
/// 没有 goal 时框架也会在每次长任务结束后按清单追问 PM。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanState {
    pub status: PlanStatus,
    pub steps: Vec<PlanStep>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanStatus {
    Active,
    Completed,
    /// 用户手动结束（清单作废，不再推进）。
    Abandoned,
}

impl PlanState {
    pub fn is_active(&self) -> bool {
        self.status == PlanStatus::Active
    }

    /// 当前步：第一个还没完成的步骤。全部完成时为 `None`。
    pub fn current(&self) -> Option<&PlanStep> {
        self.steps
            .iter()
            .find(|step| step.status != StepStatus::Done)
    }

    pub fn done_count(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| step.status == StepStatus::Done)
            .count()
    }

    pub fn all_done(&self) -> bool {
        !self.steps.is_empty()
            && self
                .steps
                .iter()
                .all(|step| step.status == StepStatus::Done)
    }

    /// `(已完成, 总数)`，给界面和提示词直接用。
    pub fn progress(&self) -> (usize, usize) {
        (self.done_count(), self.steps.len())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifacts {
    #[serde(default)]
    pub input_requirement: Option<String>,
    /// 本次派工单（`assign/ASSIGN.md`）：PM 写给开发的任务书。
    #[serde(default)]
    pub assignment: Option<String>,
    #[serde(default)]
    pub requirement_doc: Option<String>,
    #[serde(default)]
    pub acceptance_doc: Option<String>,
    #[serde(default)]
    pub handoff_doc: Option<String>,
    #[serde(default)]
    pub code_dir: Option<String>,
    /// 本轮原型目录（如 `docs/prototype/20261111-首页轮播图`）。
    #[serde(default)]
    pub prototype_dir: Option<String>,
    /// 原型入口（`.../<功能目录>/index.html`）绝对路径。
    #[serde(default)]
    pub prototype_entry: Option<String>,
    /// 原型设计说明（`DESIGN.md`）绝对路径。
    #[serde(default)]
    pub design_spec: Option<String>,
    /// 设计令牌（`tokens.css`）绝对路径。
    #[serde(default)]
    pub design_tokens: Option<String>,
    #[serde(default)]
    pub dev_report: Option<String>,
    /// 复杂任务的测试用例文件（`docs/TESTS.md`）绝对路径。
    #[serde(default)]
    pub tests_doc: Option<String>,
    /// 测试报告（`report/TEST-<n>.md`）绝对路径，按轮次累计。
    #[serde(default)]
    pub test_reports: Vec<String>,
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

/// 开发/测试发来的固定信号：只有 `done` 与 `blocked` 两种。
/// 内容一律落文件，信号只负责敲门。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoleSignal {
    /// `done` 或 `blocked`
    pub signal: String,
    /// `blocked` 时必填：任务书矛盾 / 环境问题 / 外部依赖
    #[serde(default)]
    pub kind: Option<String>,
    pub at: String,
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
    /// 开发会话的代数：每次要求切新会话时递增，记录轮换次数（会话 ID 由 ACP agent 生成）。
    /// 旧 state.json 没有这个字段，默认 0。
    #[serde(default)]
    pub dev_session_seq: u32,
    /// 测试角色的独立会话 ID（与开发分开，避免测试提示词污染开发上下文）。
    #[serde(default)]
    pub test_session_id: Option<String>,
    /// 测试会话的代数：一直续用会让上下文越滚越大，换新会话时递增并清空会话 ID。
    #[serde(default)]
    pub test_session_seq: u32,
    /// 换 PM agent / 轮换 PM 会话后的一次性标记：下一轮聊天把全部文字消息
    /// 作为历史回放（`history_replay` 模板）发一次，让新会话接上完整来龙去脉；
    /// 发完那一轮就清除。旧 state.json 没有这个字段，默认 false。
    #[serde(default)]
    pub pm_full_replay: bool,
    /// 会话建立时绑定的 PM / 开发 CLI 类型。
    ///
    /// CLI 的会话记录存在各自的程序里（pi 的会话 ID 在 pi 里，codebuddy 的在 codebuddy 里），
    /// 换 CLI 就续不上原来的对话，所以必须在建立会话时写死。旧 state.json 没有这两个字段，
    /// 读到 `None` 时沿用当前设置（保持既有行为）。
    #[serde(default)]
    pub pm_cli: Option<CliKind>,
    #[serde(default)]
    pub dev_cli: Option<CliKind>,
    /// 测试角色绑定的 CLI（首次进测试阶段时写死，和 PM/开发各自独立）。
    #[serde(default)]
    pub test_cli: Option<CliKind>,
    /// 会话级模型覆盖：`None` = 跟随设置面板的默认模型；`Some("")` = 显式用 CLI 默认模型。
    #[serde(default)]
    pub pm_model: Option<String>,
    #[serde(default)]
    pub dev_model: Option<String>,
    /// 测试角色的会话级模型覆盖（空 = 跟随设置面板的「测试」一栏）。
    #[serde(default)]
    pub test_model: Option<String>,
    #[serde(default)]
    pub reject_count: u32,
    pub max_reject_count: u32,
    /// 打回上限触发后，已经「停下来反思重排、换新开发会话再试」过几次。
    /// 用满配置的上限后不再自动重试，直接停下等用户接管。旧 state.json 默认 0。
    #[serde(default)]
    pub cap_reflections: u32,
    /// 有一条反思待执行：框架先把任务停到讨论态，再由后台任务接手
    /// 「压缩 PM 会话 → 注入用户追问」。落盘是为了进程重启后也能补跑。
    #[serde(default)]
    pub cap_reflection_pending: bool,
    /// 开发 / 测试发来的信号（等待本轮 turn 结束后由框架统一处理）。
    #[serde(default)]
    pub dev_signal: Option<RoleSignal>,
    #[serde(default)]
    pub test_signal: Option<RoleSignal>,
    /// 防遗忘检查级别：0 未提醒；1 已 L1 催角色；2 已 L2 通知 PM；3 已停下等用户。
    #[serde(default)]
    pub dev_watchdog_level: u8,
    #[serde(default)]
    pub test_watchdog_level: u8,
    /// 当前这一轮信号是否已经被处理过（防止「信号接口立即处理」与「轮次收尾处理」
    /// 同时到达时，后者误判成没发信号而触发 L1 提醒）。
    #[serde(default)]
    pub dev_signal_consumed: bool,
    #[serde(default)]
    pub test_signal_consumed: bool,
    /// PM 收到信号通知后连续没有调用接口的次数（最多催 2 次）。
    #[serde(default)]
    pub signal_action_chase: u32,
    /// 连续信号但没有新产出文件的计数（预算护栏，超过阈值停下通知用户）。
    #[serde(default)]
    pub signal_burst: u32,
    /// 上一次信号对应的产出指纹：相同说明没有新文件产出。
    #[serde(default)]
    pub last_signal_marker: Option<String>,
    /// 正式验收测试的轮次（直接测试不计入打回统计与交付前置）。
    #[serde(default)]
    pub formal_test_rounds: Vec<u32>,
    /// 已经计入打回次数的检查/测试轮次，防止重复计数。
    #[serde(default)]
    pub reject_counted_review: u32,
    #[serde(default)]
    pub reject_counted_test: u32,
    /// 开发 / 测试各自的信号令牌（与 PM 的 control_token 分开，只能发信号）。
    #[serde(default)]
    pub dev_control_token: String,
    #[serde(default)]
    pub test_control_token: String,
    /// 本轮预期报告文件（相对任务目录）：信号 done 校验必须认这一份，
    /// 防止本轮没写报告时拿上一轮的旧报告冒充。直接角色窗口手动轮为空（回退最新报告）。
    #[serde(default)]
    pub dev_expected_report: Option<String>,
    #[serde(default)]
    pub test_expected_report: Option<String>,
    /// 清单追问连续「叫了但没派活」的次数。连催几次仍不派活就停下等用户，
    /// 避免链条无声断掉；只要真派了活或推进了一步，`begin_stage` / 追问收尾会清零。
    /// 旧 state.json 没有这个字段，默认 0。
    #[serde(default)]
    pub chase_misses: u32,
    /// PM 宣告「卡住、需要用户做什么」的任务级说明（`/control/blocked`）。
    /// 有执行清单时当前步同时被标成 `Blocked`；两者任一存在都算「在等用户」，
    /// 框架不再催办。旧 state.json 没有这个字段，默认 `None`。
    #[serde(default)]
    pub blocked_note: Option<String>,
    #[serde(default)]
    pub artifacts: Artifacts,
    #[serde(default)]
    pub history: Vec<Transition>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// 目标模式：`None` = 从未开启；`Some` 时按 `status` 区分进行中 / 已结束。
    /// 旧 state.json 没有该字段，默认 `None`（等于从未开启）。
    #[serde(default)]
    pub goal: Option<GoalState>,
    /// 执行清单：会话级，独立于目标模式。旧 state.json 没有该字段，默认 `None`。
    #[serde(default)]
    pub plan: Option<PlanState>,
    /// 当前派单绑定的执行清单步骤号。派单时写入，任务收尾清空；
    /// 旧 state.json 没有该字段，默认 `None`（等于没有绑定）。
    #[serde(default)]
    pub dev_step: Option<u32>,
    /// 开发会话最近一次上报的上下文 tokens（CLI 自报，`input + cacheRead`）。
    /// 下一个派发点用它判断要不要先压缩；旧 state.json 默认 `None`。
    #[serde(default)]
    pub dev_context_tokens: Option<u64>,
    /// 上次压缩开发会话的时间：只用于展示与避免重复压缩。
    #[serde(default)]
    pub dev_compacted_at: Option<String>,
    /// 当前正在跑的长任务；空闲时为 None。开发运行中派发靠它拦截。
    #[serde(default)]
    pub job: Option<JobState>,
    /// 生成项目说明书之前所处的阶段：说明书是旁路动作，完成后要回到原状态。
    #[serde(default)]
    pub context_prev: Option<StageStatus>,
    /// PM 调用控制接口时携带的令牌（每个会话一份）。
    #[serde(default)]
    pub control_token: String,
    /// 会话所属工作区 ID（新布局为 `ws-N`）。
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
        Self {
            task_id: task_id.to_string(),
            title: title.to_string(),
            status: StageStatus::Chatting,
            pm_session_id,
            dev_session_id: None,
            dev_session_seq: 0,
            test_session_id: None,
            test_session_seq: 0,
            pm_full_replay: false,
            pm_cli: None,
            dev_cli: None,
            test_cli: None,
            pm_model: None,
            dev_model: None,
            test_model: None,
            reject_count: 0,
            max_reject_count,
            cap_reflections: 0,
            cap_reflection_pending: false,
            dev_signal: None,
            test_signal: None,
            dev_watchdog_level: 0,
            test_watchdog_level: 0,
            dev_signal_consumed: false,
            test_signal_consumed: false,
            signal_action_chase: 0,
            signal_burst: 0,
            last_signal_marker: None,
            formal_test_rounds: Vec::new(),
            reject_counted_review: 0,
            reject_counted_test: 0,
            dev_control_token: String::new(),
            test_control_token: String::new(),
            dev_expected_report: None,
            test_expected_report: None,
            chase_misses: 0,
            blocked_note: None,
            artifacts: Artifacts::default(),
            history: Vec::new(),
            last_error: None,
            goal: None,
            plan: None,
            dev_step: None,
            dev_context_tokens: None,
            dev_compacted_at: None,
            job: None,
            context_prev: None,
            control_token: String::new(),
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

    /// 把 PM / 开发的 CLI 类型写进台账（新建会话时调用）。
    ///
    /// 一旦会话开始聊天就锁定：会话记录存在对应 CLI 内部，换 CLI 等于丢记忆。
    pub fn bind_agents(&mut self, pm: CliKind, dev: CliKind) {
        self.pm_cli = Some(pm);
        self.dev_cli = Some(dev);
        self.updated_at = timestamp();
    }

    /// 切到另一个 CLI 后，原来的会话 ID 与模型标识都不再有意义，一并重置。
    ///
    /// 同时置上 `pm_full_replay`：CLI 侧的会话记忆随旧 agent 一起作废，
    /// 下一轮聊天要把全部文字消息塞进上下文，新 agent 才能接上完整来龙去脉。
    pub fn reset_pm_session(&mut self, cli: CliKind) {
        self.pm_cli = Some(cli);
        self.pm_session_id = format!("{}-pm", self.task_id);
        self.pm_model = None;
        self.pm_full_replay = true;
        self.updated_at = timestamp();
    }

    /// 切到另一个 CLI 后开发从全新上下文开始：PM 的任务书和三份文档就是它的
    /// 全部输入，不需要回放任何会话，清掉旧会话 ID 即可。
    pub fn reset_dev_session(&mut self, cli: CliKind) {
        self.dev_cli = Some(cli);
        self.dev_session_id = None;
        self.test_session_id = None;
        self.test_cli = None;
        self.dev_model = None;
        self.updated_at = timestamp();
    }

    /// 软删除 / 恢复：只改台账标记，不动磁盘文件与状态机。
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
        self.hidden_at = hidden.then(timestamp);
        self.updated_at = timestamp();
    }

    /// 记录一次状态迁移（相同状态只更新原因，不重复入历史）。
    ///
    /// `clear_error` 为 true 时清掉 `last_error`（进入执行阶段的流转用它）：
    /// 停止/失败的原因由 `stop_to_chat` 回填、由事件通知承载，开始新工作时清掉。
    pub fn transition(&mut self, to: StageStatus, reason: impl Into<String>) {
        self.transition_inner(to, reason, false)
    }

    fn transition_inner(&mut self, to: StageStatus, reason: impl Into<String>, clear_error: bool) {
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
        if clear_error {
            self.last_error = None;
        }
    }

    /// 进入执行阶段：错误横幅随新工作开始一并清掉。
    pub fn begin_stage(&mut self, to: StageStatus, reason: impl Into<String>) {
        self.transition_inner(to, reason, true);
        // 真有活开跑了，上一轮的「叫了没派活」不算数了。
        self.chase_misses = 0;
        // 派活即解除「卡住等用户」：PM 已经接着往下做了。
        self.clear_blocked();
    }

    /// 停止当前长任务并回到讨论态（新语义：没有暂停档，停止即回空闲）。
    ///
    /// `reason` 是给用户看的停止原因（谁停的、为什么），会写进 `last_error`
    /// 供顶部横幅展示，直到下一次回到讨论态前的成功流转把它清掉。
    pub fn stop_to_chat(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        self.transition(StageStatus::Chatting, reason.clone());
        self.last_error = Some(reason);
        self.job = None;
        self.pause_step();
        self.updated_at = timestamp();
    }

    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
        self.updated_at = timestamp();
    }

    /// 开启目标模式：目标原文落盘，状态置为进行中。
    ///
    /// 再次开启会整体覆盖上一条（包括它的结束原因），语义是「换一个新目标」。
    /// 打回计数同时清零：它不是目标模式的约束，留着只会让目标里越积越多，
    /// 等目标结束回到普通模式时一上来就撞上限。
    pub fn start_goal(&mut self, text: impl Into<String>) {
        let now = timestamp();
        self.reject_count = 0;
        self.goal = Some(GoalState {
            text: text.into(),
            status: GoalStatus::Active,
            started_at: now.clone(),
            ended_at: None,
            ended_reason: None,
        });
        self.updated_at = now;
    }

    /// 结束目标模式。已经是结束态时只补原因，不改首次结束时间。
    ///
    /// 达成、出错、用户停止都走这里：结束即终态，目标模式下不再追问。
    /// 打回计数一并清零，让接下来普通模式的「5 次」从干净的起点算。
    pub fn end_goal(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        let now = timestamp();
        self.reject_count = 0;
        match &mut self.goal {
            Some(goal) => {
                if goal.status == GoalStatus::Ended {
                    goal.ended_reason = Some(reason);
                } else {
                    goal.status = GoalStatus::Ended;
                    goal.ended_at = Some(now.clone());
                    goal.ended_reason = Some(reason);
                }
            }
            // 从未开启过目标：没有可结束的东西，不凭空造一条记录。
            None => {}
        }
        self.updated_at = now;
    }

    /// 目标是否仍在推进（决定长任务结束后要不要追问 PM）。
    pub fn goal_active(&self) -> bool {
        self.goal.as_ref().is_some_and(GoalState::is_active)
    }

    /// 执行清单是否仍在推进。与目标模式相互独立：没有目标也能有清单。
    pub fn plan_active(&self) -> bool {
        self.plan.as_ref().is_some_and(PlanState::is_active)
    }

    /// 写一份新清单（覆盖旧清单）。步骤编号由调用方按顺序排好。
    pub fn start_plan(&mut self, mut steps: Vec<PlanStep>) {
        let now = timestamp();
        for (index, step) in steps.iter_mut().enumerate() {
            step.id = index as u32 + 1;
            step.status = StepStatus::Pending;
            step.evidence.clear();
            step.note.clear();
            step.done_at = None;
            step.dev_round = None;
            step.review_no = None;
        }
        self.dev_step = None;
        self.chase_misses = 0;
        // 换了一套新安排：之前的「卡住等用户」不再成立。
        self.clear_blocked();
        self.plan = Some(PlanState {
            status: PlanStatus::Active,
            steps,
            created_at: now.clone(),
            updated_at: now.clone(),
            completed_at: None,
        });
        self.updated_at = now;
    }

    /// 替换「未完成的部分」：已完成的步骤原样保留并占住前面的编号。
    ///
    /// 这是清单唯一的修改方式，防止 PM 通过重写清单把已完成步骤改回未完成、
    /// 或者把没做的步骤直接从清单里删掉。
    pub fn replace_plan_tail(&mut self, mut tail: Vec<PlanStep>) -> Result<()> {
        if tail.is_empty() {
            bail!("新清单不能为空");
        }
        let now = timestamp();
        let plan = self.plan.as_mut().context("当前没有执行清单，不能替换")?;
        if !plan.is_active() {
            bail!("执行清单已结束，不能再替换；如需新清单请重新提交");
        }
        let mut steps: Vec<PlanStep> = plan
            .steps
            .iter()
            .filter(|step| step.status == StepStatus::Done)
            .cloned()
            .collect();
        let mut next_id = steps.last().map(|step| step.id).unwrap_or(0) + 1;
        for step in tail.iter_mut() {
            step.id = next_id;
            next_id += 1;
            step.status = StepStatus::Pending;
            step.evidence.clear();
            step.note.clear();
            step.done_at = None;
            step.dev_round = None;
            step.review_no = None;
            steps.push(step.clone());
        }
        plan.steps = steps;
        plan.updated_at = now.clone();
        self.updated_at = now;
        self.chase_misses = 0;
        // 重排后换的是新方案，旧方案累计的打回次数不能压到新步骤头上。
        self.reject_count = 0;
        self.clear_blocked();
        Ok(())
    }

    /// 标记当前步完成或卡住。只能标当前步，不能跳步。
    pub fn mark_step(
        &mut self,
        id: u32,
        status: StepStatus,
        evidence: Vec<String>,
        note: String,
    ) -> Result<()> {
        let now = timestamp();
        let completed;
        {
            let plan = self.plan.as_mut().context("当前没有执行清单")?;
            if !plan.is_active() {
                bail!("执行清单已结束，不能再标记步骤");
            }
            let current_id = plan
                .current()
                .map(|step| step.id)
                .context("清单已全部完成")?;
            if id != current_id {
                bail!("只能标记当前第 {current_id} 步，不能跳步");
            }
            let step = plan
                .steps
                .iter_mut()
                .find(|step| step.id == id)
                .with_context(|| format!("清单里没有第 {id} 步"))?;
            match status {
                StepStatus::Done => {
                    if evidence.is_empty() {
                        bail!("标记完成必须带证据：至少一个真实存在的文件路径");
                    }
                    step.status = StepStatus::Done;
                    step.evidence = evidence;
                    step.note = note.trim().to_string();
                    step.done_at = Some(now.clone());
                }
                StepStatus::Blocked => {
                    if note.trim().is_empty() {
                        bail!("标记卡住必须说明卡在哪、需要用户做什么");
                    }
                    step.status = StepStatus::Blocked;
                    step.note = note.trim().to_string();
                }
                StepStatus::Pending | StepStatus::Doing => {
                    bail!("只能标记 done 或 blocked")
                }
            }
            completed = plan.all_done();
            if completed {
                plan.status = PlanStatus::Completed;
                plan.completed_at = Some(now.clone());
            }
            plan.updated_at = now.clone();
        }
        if status == StepStatus::Blocked {
            // 任务级也记一份：清单步与无清单任务共用「在等用户」这一个判断。
            self.blocked_note = Some(note.trim().to_string());
            // 卡住是 PM 明确处理过，不是「叫了没派活」：两套催办计数一并清零。
            self.signal_action_chase = 0;
            self.chase_misses = 0;
        }
        self.updated_at = now;
        Ok(())
    }

    /// PM 是否已宣告「卡住、需要用户做什么」。
    ///
    /// 任务级标记与清单当前步的 `Blocked` 任一成立即为真：框架据此停止一切催办
    /// （信号通知轮、清单追问、目标追问），停在等用户，直到 PM 再次派活。
    pub fn waiting_for_user(&self) -> bool {
        if self
            .blocked_note
            .as_deref()
            .is_some_and(|note| !note.trim().is_empty())
        {
            return true;
        }
        self.plan
            .as_ref()
            .filter(|plan| plan.is_active())
            .and_then(|plan| plan.current())
            .is_some_and(|step| step.status == StepStatus::Blocked)
    }

    /// 记下任务级卡点（`/control/blocked`；有清单时调用方同时标当前步）。
    pub fn set_blocked(&mut self, note: impl Into<String>) {
        let note = note.into();
        self.blocked_note = Some(note.trim().to_string());
        self.signal_action_chase = 0;
        self.chase_misses = 0;
        self.updated_at = timestamp();
    }

    /// 解除卡住：PM 真派活（或重排清单）时调用。
    pub fn clear_blocked(&mut self) {
        if self.blocked_note.take().is_some() {
            self.updated_at = timestamp();
        }
    }

    /// 用户手动结束清单：清单作废，不再推进（步骤记录保留在台账里）。
    pub fn abandon_plan(&mut self) {
        let now = timestamp();
        if let Some(plan) = &mut self.plan
            && plan.is_active()
        {
            plan.status = PlanStatus::Abandoned;
            plan.updated_at = now.clone();
            self.updated_at = now;
        }
        self.dev_step = None;
    }

    /// 派单绑定当前步：标成「进行中」并记下归属的开发轮次。
    pub fn begin_step(&mut self, step: u32, dev_round: u32) -> Result<()> {
        let now = timestamp();
        let plan = self.plan.as_mut().context("当前没有执行清单")?;
        if !plan.is_active() {
            bail!("执行清单已结束，不能再推进");
        }
        let current = plan
            .current()
            .map(|item| item.id)
            .context("清单已全部完成")?;
        if current != step {
            bail!("只能推进当前第 {current} 步，不能派第 {step} 步");
        }
        let item = plan
            .steps
            .iter_mut()
            .find(|item| item.id == step)
            .with_context(|| format!("清单里没有第 {step} 步"))?;
        item.status = StepStatus::Doing;
        item.dev_round = Some(dev_round);
        plan.updated_at = now.clone();
        self.dev_step = Some(step);
        // 重新派这一歩：卡住标记随派单解除。
        self.clear_blocked();
        self.updated_at = now;
        Ok(())
    }

    /// 框架按检查结论把当前步标完成：证据、检查报告编号都由框架写入，
    /// 不再让 PM 自己调接口打勾。返回 true 表示清单已全部完成。
    ///
    /// 打回计数按步骤统计：一步完成就翻篇，下一步从 0 开始，不能把上一步的
    /// 失败次数算到下一步头上（无清单任务不经过这里，仍按任务整体计数）。
    pub fn complete_current_step(
        &mut self,
        evidence: Vec<String>,
        note: impl Into<String>,
        review_no: u32,
    ) -> Result<bool> {
        let now = timestamp();
        let completed;
        {
            let plan = self.plan.as_mut().context("当前没有执行清单")?;
            if !plan.is_active() {
                bail!("执行清单已结束，不能再标记");
            }
            let current = plan
                .current()
                .map(|item| item.id)
                .context("清单已全部完成")?;
            let step = plan
                .steps
                .iter_mut()
                .find(|step| step.id == current)
                .with_context(|| format!("清单里没有第 {current} 步"))?;
            step.status = StepStatus::Done;
            step.evidence = evidence;
            step.note = note.into();
            step.done_at = Some(now.clone());
            step.review_no = Some(review_no);
            completed = plan.all_done();
            if completed {
                plan.status = PlanStatus::Completed;
                plan.completed_at = Some(now.clone());
            }
            plan.updated_at = now.clone();
        }
        self.dev_step = None;
        self.reject_count = 0;
        // 这一步真做完了：之前的卡点不再成立。
        self.clear_blocked();
        self.updated_at = now;
        Ok(completed)
    }

    /// 任务收尾时清掉派单绑定；没有绑定时是空的。
    pub fn clear_dev_step(&mut self) {
        if self.dev_step.take().is_some() {
            self.updated_at = timestamp();
        }
    }

    /// 任务被停止 / 失败：把「进行中」的那一步退回「待做」，清单本身保留，
    /// 用户再说话时 PM 从当前步接着派。
    pub fn pause_step(&mut self) {
        if let Some(plan) = self.plan.as_mut()
            && let Some(step) = plan
                .steps
                .iter_mut()
                .find(|step| step.status == StepStatus::Doing)
        {
            step.status = StepStatus::Pending;
            plan.updated_at = timestamp();
        }
        self.dev_step = None;
    }

    /// 打回上限触发一次反思：记次数、置待执行标记、清零打回计数。
    ///
    /// 打回计数必须清零：反思后的新一轮要重新拥有完整的打回额度，
    /// 否则「重置之后还是三次」不成立。反思不设次数上限，`cap_reflections`
    /// 只用于文案「第 N 次反思」。返回本次是第几次反思（从 1 开始）。
    pub fn begin_cap_reflection(&mut self) -> u32 {
        self.cap_reflections = self.cap_reflections.saturating_add(1);
        self.cap_reflection_pending = true;
        self.reject_count = 0;
        self.updated_at = timestamp();
        self.cap_reflections
    }

    /// 清掉某个角色的防遗忘提醒级别（信号到达或一轮正常处理完后调用）。
    pub fn reset_watchdog(&mut self, dev: bool) {
        if dev {
            self.dev_watchdog_level = 0;
        } else {
            self.test_watchdog_level = 0;
        }
        self.updated_at = timestamp();
    }

    pub fn arm_role_turn(&mut self, dev: bool) {
        if dev {
            self.dev_signal_consumed = false;
        } else {
            self.test_signal_consumed = false;
        }
    }

    pub fn role_signal_consumed(&self, dev: bool) -> bool {
        if dev {
            self.dev_signal_consumed
        } else {
            self.test_signal_consumed
        }
    }

    pub fn mark_role_signal_consumed(&mut self, dev: bool) {
        if dev {
            self.dev_signal_consumed = true;
        } else {
            self.test_signal_consumed = true;
        }
    }

    /// 取走某角色待处理的信号（同一时刻只允许一个处理器接手）。
    pub fn take_role_signal(&mut self, dev: bool) -> Option<RoleSignal> {
        let slot = if dev {
            &mut self.dev_signal
        } else {
            &mut self.test_signal
        };
        let taken = slot.take();
        if taken.is_some() {
            self.updated_at = timestamp();
        }
        taken
    }

    /// 取走待执行的反思（同一时刻只允许一个后台任务接手）。
    pub fn take_cap_reflection(&mut self) -> bool {
        if !self.cap_reflection_pending {
            return false;
        }
        self.cap_reflection_pending = false;
        self.updated_at = timestamp();
        true
    }

    /// 当前清单步的展示信息：第几步、共几步、标题、验收。
    pub fn plan_step_brief(&self) -> Option<(u32, u32, String, String)> {
        let plan = self.plan.as_ref().filter(|plan| plan.is_active())?;
        let step = plan.current()?;
        Some((
            step.id,
            plan.steps.len() as u32,
            step.title.clone(),
            step.acceptance.clone().unwrap_or_default(),
        ))
    }

    pub fn set_dev_session(&mut self, session_id: Option<String>) {
        self.dev_session_id = session_id;
        self.updated_at = timestamp();
    }

    /// PM 要求切换新开发会话：清空当前会话 ID 并递增代数。
    /// 下一次执行时 ACP 运行时因为 ID 为空会新建会话并重新下发角色规则。
    pub fn start_new_dev_session(&mut self) {
        self.dev_session_id = None;
        self.dev_context_tokens = None;
        self.dev_session_seq = self.dev_session_seq.saturating_add(1);
        self.updated_at = timestamp();
    }

    pub fn set_test_session(&mut self, session_id: Option<String>) {
        self.test_session_id = session_id;
        self.updated_at = timestamp();
    }

    /// 换一个全新的测试会话：清空 ID 并递增代数（下一轮用新上下文，不续旧对话）。
    pub fn start_new_test_session(&mut self) {
        self.test_session_id = None;
        self.test_session_seq = self.test_session_seq.saturating_add(1);
        self.updated_at = timestamp();
    }

    /// 给测试角色换 CLI：CLI 的会话记录各自存放，换过去必须从新会话开始。
    pub fn reset_test_session(&mut self, cli: CliKind) {
        self.test_cli = Some(cli);
        self.test_session_id = None;
        self.test_session_seq = self.test_session_seq.saturating_add(1);
        self.test_model = None;
        self.updated_at = timestamp();
    }

    /// 标记某一个长任务开始。
    pub fn begin_job(&mut self, kind: &str, agent: &str) {
        self.job = Some(JobState {
            kind: kind.to_string(),
            agent: agent.to_string(),
            started_at: timestamp(),
            pid: None,
        });
        self.updated_at = timestamp();
    }

    /// 长任务结束（正常退出或失败）。
    pub fn end_job(&mut self) {
        if self.job.take().is_some() {
            self.updated_at = timestamp();
        }
    }

    /// 重读磁盘 → 应用改动 → 原子写，返回写后的状态。
    ///
    /// 用于「只改一两个字段」的旁路操作（换 agent / 模型、结束目标）：拿请求
    /// 开始时读到的旧快照整份覆盖，会把后台任务此刻正在推进的 status / job /
    /// history 写回旧值。
    pub fn patch(state_path: &Path, apply: impl FnOnce(&mut TaskState)) -> Result<Self> {
        let mut state = Self::load(state_path)?;
        apply(&mut state);
        state.updated_at = timestamp();
        state.save(state_path)?;
        Ok(state)
    }

    /// 只改会话级的 agent / 模型字段，语义同 [`Self::patch`]。
    pub fn patch_agents(state_path: &Path, apply: impl FnOnce(&mut TaskState)) -> Result<Self> {
        Self::patch(state_path, apply)
    }

    /// 与 [`Self::patch`] 相同，但允许改动本身失败（如清单步骤越界、缺证据）。
    /// 失败时不落盘，磁盘保持原样。
    pub fn patch_try(
        state_path: &Path,
        apply: impl FnOnce(&mut TaskState) -> Result<()>,
    ) -> Result<Self> {
        let mut state = Self::load(state_path)?;
        apply(&mut state)?;
        state.updated_at = timestamp();
        state.save(state_path)?;
        Ok(state)
    }

    pub fn save(&self, state_path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).context("序列化 state.json 失败")?;
        let tmp = state_path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .with_context(|| format!("写入临时状态文件失败：{}", tmp.display()))?;
        // Windows 上「删旧 → rename」两步都可能撞上瞬时占用（杀软扫描、索引、编辑器句柄），
        // 表现为 `os error 32`。先试 rename 直接覆盖（只有一个替换动作），失败再退回
        // 删旧 + rename，并对每次尝试做短退避：实测重试一次就能过去，不该让一次瞬时
        // 占用把整个测试阶段打断。
        let mut last_err: Option<std::io::Error> = None;
        for attempt in 0..6u64 {
            let result = match std::fs::rename(&tmp, state_path) {
                Ok(()) => Ok(()),
                Err(rename_err) if state_path.exists() => match std::fs::remove_file(state_path) {
                    Ok(()) => std::fs::rename(&tmp, state_path),
                    Err(_) => Err(rename_err),
                },
                Err(err) => Err(err),
            };
            match result {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 5 {
                        std::thread::sleep(Duration::from_millis(15 * (attempt + 1)));
                    }
                }
            }
        }
        Err(anyhow::Error::new(last_err.expect("至少尝试过一次")))
            .with_context(|| format!("覆盖旧状态文件失败：{}", state_path.display()))
    }

    /// 从磁盘读状态；`state.json` 不存在但上次原子写的 `.json.tmp` 还在时，
    /// 自动从 tmp 恢复。
    ///
    /// 这种残留只会在「删旧 state.json 成功、rename 失败」时出现。既然要恢复，
    /// 就按中断处理：任务回讨论态、清掉 job，并把仍 active 的目标关闭。
    /// tmp 刚写入不到 500ms 时视为正常保存窗口，不抢恢复。
    pub fn load(state_path: &Path) -> Result<Self> {
        let raw = match std::fs::read_to_string(state_path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let tmp = state_path.with_extension("json.tmp");
                let Ok(meta) = std::fs::metadata(&tmp) else {
                    return Err(anyhow::Error::new(err)
                        .context(format!("读取状态文件失败：{}", state_path.display())));
                };
                if meta
                    .modified()
                    .ok()
                    .and_then(|time| time.elapsed().ok())
                    .is_some_and(|age| age < Duration::from_millis(500))
                {
                    anyhow::bail!(
                        "状态文件正在写入，暂不从临时文件恢复：{}",
                        state_path.display()
                    );
                }

                let raw = std::fs::read_to_string(&tmp)
                    .with_context(|| format!("读取临时状态文件失败：{}", tmp.display()))?;
                let mut state: Self = serde_json::from_str(&raw)
                    .with_context(|| format!("解析临时状态文件失败：{}", tmp.display()))?;
                state.recover_from_interrupted_tmp();
                // 恢复出的内存状态先返回；若这一次落盘又撞上文件占用，下次 load 会重试，
                // 不至于因为二次失败把会话继续藏起来。
                let _ = state.save(state_path);
                return Ok(state);
            }
            Err(err) => {
                return Err(anyhow::Error::new(err)
                    .context(format!("读取状态文件失败：{}", state_path.display())));
            }
        };

        let state: Self = serde_json::from_str(&raw)
            .with_context(|| format!("解析状态文件失败：{}", state_path.display()))?;
        Ok(state)
    }

    /// 按「中途中断」恢复：不保留任何正在跑的任务，目标模式直接关闭。
    fn recover_from_interrupted_tmp(&mut self) {
        let now = timestamp();
        let from = self.status;
        self.status = StageStatus::Chatting;
        self.job = None;
        if self.goal_active() {
            self.end_goal("从 state.json.tmp 恢复：任务在中断前未完成，目标模式已关闭");
        }
        // 清单保留，但把「进行中」退回「待做」：中断时那一步并没有完成，
        // 不能让恢复后的清单看起来已经做了一半。
        if let Some(plan) = &mut self.plan
            && plan.is_active()
        {
            for step in &mut plan.steps {
                if step.status == StepStatus::Doing {
                    step.status = StepStatus::Pending;
                }
            }
        }
        if from != StageStatus::Chatting {
            self.history.push(Transition {
                at: now.clone(),
                from,
                to: StageStatus::Chatting,
                reason: "从 state.json.tmp 恢复：任务中断，目标模式关闭".to_string(),
            });
        }
        self.last_error = Some(if self.goal.is_some() {
            "检测到中断残留，已从 state.json.tmp 恢复；目标模式已关闭".to_string()
        } else {
            "检测到中断残留，已从 state.json.tmp 恢复；任务按中断处理".to_string()
        });
        self.updated_at = now;
    }
}

pub fn timestamp() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_session_rotation_clears_id_and_bumps_sequence() {
        let mut state = TaskState::new("task-test", "测试会话", 3);
        assert_eq!(state.test_session_seq, 0);
        state.set_test_session(Some("old".to_string()));
        state.start_new_test_session();
        assert!(state.test_session_id.is_none());
        assert_eq!(state.test_session_seq, 1);
        // 换 CLI 也要换新会话：旧 CLI 的会话 ID 在新 CLI 里根本不存在。
        state.set_test_session(Some("old-again".to_string()));
        state.reset_test_session(CliKind::Codebuddy);
        assert_eq!(state.test_cli, Some(CliKind::Codebuddy));
        assert!(state.test_session_id.is_none());
        assert_eq!(state.test_session_seq, 2);
        assert!(
            state.test_model.is_none(),
            "换 CLI 不能沿用旧 CLI 的模型覆盖"
        );
    }

    #[test]
    fn role_signal_is_single_slot_and_tracks_consumed_per_turn() {
        let mut state = TaskState::new("task-signal", "信号", 3);
        state.arm_role_turn(true);
        assert!(!state.role_signal_consumed(true));
        state.dev_signal = Some(RoleSignal {
            signal: "done".to_string(),
            kind: None,
            at: "2026-12-25 10:00:00".to_string(),
        });
        state.dev_watchdog_level = 2;
        let taken = state.take_role_signal(true).unwrap();
        assert_eq!(taken.signal, "done");
        state.reset_watchdog(true);
        state.mark_role_signal_consumed(true);
        assert_eq!(state.dev_watchdog_level, 0);
        assert!(state.role_signal_consumed(true));
        assert!(state.take_role_signal(true).is_none());
        // 下一轮开始重新布防；测试角色独立不受影响。
        state.arm_role_turn(true);
        assert!(!state.role_signal_consumed(true));
        state.arm_role_turn(false);
        state.mark_role_signal_consumed(false);
        assert!(state.role_signal_consumed(false));
        assert!(!state.role_signal_consumed(true));
    }

    #[test]
    fn cap_reflection_resets_budget_and_can_only_be_taken_once() {
        let mut state = TaskState::new("task-cap", "反思", 3);
        state.reject_count = 3;
        assert_eq!(state.begin_cap_reflection(), 1);
        assert_eq!(state.reject_count, 0, "反思后要重新拥有完整的打回额度");
        assert!(state.cap_reflection_pending);
        assert!(state.take_cap_reflection());
        assert!(!state.take_cap_reflection(), "同一轮反思只能被接手一次");
        assert!(!state.cap_reflection_pending);
        assert_eq!(state.begin_cap_reflection(), 2);
        assert_eq!(state.cap_reflections, 2);
    }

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
    fn legacy_state_is_normalized() {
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
                "pendingAction": {"id": "ACT-001", "kind": "startDev"},
                "changePhase": "patchDev",
                "project": {"id": "task-old", "iterations": []},
                "createdAt": "2026-10-24 10:00:00",
                "updatedAt": "2026-10-24 10:01:00"
            }"#,
        )
        .unwrap();
        let state = TaskState::load(&path).unwrap();
        assert_eq!(state.status, StageStatus::Delivered);
        assert_eq!(state.dev_session_id.as_deref(), Some("task-old-dev"));
        // 旧文件没有 devSessionSeq 字段，默认 0。
        assert_eq!(state.dev_session_seq, 0);
        assert!(state.job.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_state_starts_in_chatting() {
        let state = TaskState::new("task-new", "新任务", 5);
        assert_eq!(state.status, StageStatus::Chatting);
        assert!(state.job.is_none());
    }

    #[test]
    fn job_marker_tracks_running_task() {
        let mut state = TaskState::new("task-new", "新任务", 5);
        state.begin_job("dev", "dev");
        assert!(state.job.is_some());
        assert_eq!(state.job.as_ref().unwrap().label(), "开发正在实现");
        state.end_job();
        assert!(state.job.is_none());
    }

    /// 检查不通过后的规划环节要能在界面上显示成“PM 正在规划下一轮”，
    /// 不能落回笼统的“正在执行”。
    #[test]
    fn job_label_covers_replan() {
        let mut state = TaskState::new("task-new", "新任务", 5);
        state.begin_job("replan", "pm");
        assert_eq!(state.job.as_ref().unwrap().label(), "PM 正在规划下一轮");
    }

    #[test]
    fn agent_binding_is_persisted_and_reset_clears_session() {
        let dir = std::env::temp_dir().join(format!("ai-team-bind-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");

        let mut state = TaskState::new("task-bind", "绑定", 5);
        state.bind_agents(CliKind::Pi, CliKind::Codebuddy);
        state.pm_model = Some("shangtang/glm-5.2".to_string());
        state.save(&path).unwrap();

        let mut loaded = TaskState::load(&path).unwrap();
        assert_eq!(loaded.pm_cli, Some(CliKind::Pi));
        assert_eq!(loaded.dev_cli, Some(CliKind::Codebuddy));

        // 换 CLI 会同时丢掉旧会话 ID 与旧 CLI 的模型标识，并要求下一轮全量回放。
        loaded.reset_pm_session(CliKind::Codebuddy);
        assert_eq!(loaded.pm_cli, Some(CliKind::Codebuddy));
        assert_eq!(loaded.pm_session_id, "task-bind-pm");
        assert!(loaded.pm_model.is_none());
        assert!(loaded.pm_full_replay);

        loaded.reset_dev_session(CliKind::Pi);
        assert_eq!(loaded.dev_cli, Some(CliKind::Pi));
        assert!(loaded.dev_session_id.is_none());
        // 开发不需要回放：换 dev 不动 PM 的回放标记。
        assert!(loaded.pm_full_replay);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 只覆盖 agents 字段：后台任务在同一时刻写的阶段字段不能被冲掉。
    #[test]
    fn patch_agents_only_touches_agent_fields() {
        let dir = std::env::temp_dir().join(format!("ai-team-patch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");

        let mut state = TaskState::new("task-patch", "补丁", 5);
        state.bind_agents(CliKind::Pi, CliKind::Codebuddy);
        state.save(&path).unwrap();

        // 模拟后台任务此刻刚推进到开发中。
        let mut running = TaskState::load(&path).unwrap();
        running.begin_stage(StageStatus::DevRunning, "开发开始实现");
        running.begin_job("dev", "dev");
        running.save(&path).unwrap();

        let patched = TaskState::patch_agents(&path, |disk| {
            disk.dev_model = Some("deepseek-v4.1-flash".to_string());
        })
        .unwrap();

        assert_eq!(patched.status, StageStatus::DevRunning);
        assert_eq!(
            patched.job.as_ref().map(|job| job.agent.as_str()),
            Some("dev")
        );
        assert_eq!(patched.dev_model.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(patched.pm_model, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 停止即回讨论态：没有 Paused 档，job 清空、原因留在 last_error。
    #[test]
    fn stop_returns_to_chatting_and_records_reason() {
        let mut state = TaskState::new("task-new", "新任务", 5);
        state.transition(StageStatus::DevRunning, "开发");
        state.stop_to_chat("用户停止了开发");
        assert_eq!(state.status, StageStatus::Chatting);
        assert_eq!(state.last_error.as_deref(), Some("用户停止了开发"));
        assert!(state.job.is_none());

        // 下一次进入执行阶段的流转会把错误清掉；停在讨论态则保留供横幅展示。
        state.begin_stage(StageStatus::DevRunning, "重新派发");
        assert_eq!(state.last_error, None);
    }

    /// 清单追问的「叫了没派活」计数：新清单与真正开跑都清零，停下则保留。
    #[test]
    fn chase_misses_are_cleared_by_new_plan_and_new_stage() {
        let mut state = TaskState::new("task-chase", "追问", 5);
        state.start_plan(vec![step("第一步"), step("第二步")]);
        state.chase_misses = 2;
        // 提交新清单：换了一套安排，计数重来。
        state
            .replace_plan_tail(vec![step("重排后的第一步")])
            .unwrap();
        assert_eq!(state.chase_misses, 0);

        state.chase_misses = 2;
        // 真有活开跑：上一轮的停滞不算数。
        state.begin_stage(StageStatus::DevRunning, "开发开始实现");
        assert_eq!(state.chase_misses, 0);
    }

    /// 只有讨论 / 交付两档的身位能被一句聊天接上；执行阶段则必须重新派单。
    #[test]
    fn resume_by_chat_only_covers_discussion_and_delivery() {
        for stage in [StageStatus::Chatting, StageStatus::Delivered] {
            assert!(stage.resume_by_chat(), "{} 应可被聊天接上", stage.label());
        }
        for stage in [
            StageStatus::DocsGenerating,
            StageStatus::Prototyping,
            StageStatus::ContextGenerating,
            StageStatus::DevRunning,
            StageStatus::Reviewing,
            StageStatus::DevFixing,
        ] {
            assert!(
                !stage.resume_by_chat(),
                "{} 不该被一句聊天接上",
                stage.label()
            );
        }
    }

    /// 测试阶段：忙碌、由测试角色负责，且旧 state.json 的 "testing" 能解析回来。
    #[test]
    fn testing_stage_is_busy_and_owned_by_test_role() {
        let stage = StageStatus::Testing;
        assert!(stage.is_busy());
        assert_eq!(stage.label(), "测试中");
        assert_eq!(stage.actor(), "测试");
        assert!(!stage.resume_by_chat());
        let parsed: StageStatus = serde_json::from_str("\"testing\"").unwrap();
        assert!(matches!(parsed, StageStatus::Testing));
    }

    /// 旧 state.json 的 paused 状态归一化为讨论态：停止即回空闲，文件都在磁盘上。
    #[test]
    fn legacy_paused_status_normalizes_to_chatting() {
        let dir = std::env::temp_dir().join(format!("ai-team-paused-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{
                "taskId": "task-old",
                "title": "旧任务",
                "status": "paused",
                "pmSessionId": "task-old-pm",
                "rejectCount": 0,
                "maxRejectCount": 5,
                "createdAt": "2026-11-01 10:00:00",
                "updatedAt": "2026-11-01 10:01:00"
            }"#,
        )
        .unwrap();
        let state = TaskState::load(&path).unwrap();
        assert_eq!(state.status, StageStatus::Chatting);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目标模式：开启即进行中，结束带原因；结束后不再算进行中。
    #[test]
    fn goal_lifecycle_records_end_reason() {
        let mut state = TaskState::new("task-goal", "目标", 5);
        assert!(state.goal.is_none());
        assert!(!state.goal_active());

        state.reject_count = 3;
        state.start_goal("做一个记账页面");
        assert!(state.goal_active());
        assert_eq!(state.goal.as_ref().unwrap().text, "做一个记账页面");
        // 打回计数不属于目标模式：进来即清零，免得普通模式的次数续到目标里。
        assert_eq!(state.reject_count, 0);

        state.reject_count = 7;
        state.end_goal("目标已达成");
        // 目标结束后计数也归零：下一个普通任务从干净的起点算「5 次」。
        assert_eq!(state.reject_count, 0);
        assert!(!state.goal_active());
        let goal = state.goal.as_ref().unwrap();
        assert_eq!(goal.status, GoalStatus::Ended);
        assert_eq!(goal.ended_reason.as_deref(), Some("目标已达成"));
        assert!(goal.ended_at.is_some());
    }

    /// 旧 state.json 没有 goal 字段：按「从未开启」读入，不影响其它字段。
    #[test]
    fn legacy_state_without_goal_is_none() {
        let dir = std::env::temp_dir().join(format!("ai-team-goal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{
                "taskId": "task-old",
                "title": "旧任务",
                "status": "delivered",
                "pmSessionId": "task-old-pm",
                "rejectCount": 0,
                "maxRejectCount": 5,
                "createdAt": "2026-11-01 10:00:00",
                "updatedAt": "2026-11-01 10:01:00"
            }"#,
        )
        .unwrap();
        let state = TaskState::load(&path).unwrap();
        assert!(state.goal.is_none());
        assert!(!state.goal_active());
        assert!(state.plan.is_none(), "旧台账没有执行清单");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 切新会话：清空会话 ID、代数递增，旧会话不再被续用。
    #[test]
    fn start_new_dev_session_clears_id_and_advances_seq() {
        let mut state = TaskState::new("task-seq", "切换", 5);
        assert_eq!(state.dev_session_seq, 0);

        state.set_dev_session(Some("dev-session-abc".to_string()));
        state.dev_context_tokens = Some(1234);
        state.start_new_dev_session();
        assert!(state.dev_session_id.is_none(), "切换后旧会话 ID 应被清空");
        assert!(state.dev_context_tokens.is_none());
        assert_eq!(state.dev_session_seq, 1);

        // 再切一次继续递增，历史代数不复用。
        state.start_new_dev_session();
        assert_eq!(state.dev_session_seq, 2);
    }

    /// 中断残留：state.json 缺失但 .json.tmp 完整时，按中断恢复并关闭目标模式。
    #[test]
    fn load_recovers_interrupted_tmp_and_closes_goal() {
        let dir = std::env::temp_dir().join(format!("ai-team-recover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let tmp = path.with_extension("json.tmp");

        let mut state = TaskState::new("task-recover", "恢复", 5);
        state.start_goal("这个目标不应该在恢复后继续跑");
        state.status = StageStatus::DevFixing;
        state.begin_job("fix", "dev");
        state.reject_count = 3;
        std::fs::write(&tmp, serde_json::to_string_pretty(&state).unwrap()).unwrap();

        // 让 tmp 脱离「正在写入」的保护窗口。
        std::thread::sleep(Duration::from_millis(700));

        let loaded = TaskState::load(&path).unwrap();
        assert_eq!(loaded.status, StageStatus::Chatting);
        assert!(loaded.job.is_none());
        assert!(!loaded.goal_active());
        assert_eq!(loaded.reject_count, 0);
        assert_eq!(
            loaded.goal.as_ref().unwrap().ended_reason.as_deref(),
            Some("从 state.json.tmp 恢复：任务在中断前未完成，目标模式已关闭")
        );
        assert!(path.is_file(), "恢复后应当把 state.json 补回磁盘");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 切新会话要落盘：重新加载后代数与会话状态保持。
    #[test]
    fn dev_session_switch_is_persisted() {
        let dir = std::env::temp_dir().join(format!("ai-team-seq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");

        let mut state = TaskState::new("task-seq-save", "切换落盘", 5);
        state.set_dev_session(Some("task-seq-save-dev".to_string()));
        state.start_new_dev_session();
        state.save(&path).unwrap();

        let loaded = TaskState::load(&path).unwrap();
        assert_eq!(loaded.dev_session_seq, 1);
        assert!(loaded.dev_session_id.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn step(title: &str) -> PlanStep {
        PlanStep {
            id: 0,
            title: title.to_string(),
            acceptance: None,
            status: StepStatus::Pending,
            evidence: Vec::new(),
            note: String::new(),
            done_at: None,
            dev_round: None,
            review_no: None,
        }
    }

    /// 清单只能按顺序标完成，且 done 必须带证据；最后一步完成后清单自动收口。
    #[test]
    fn plan_requires_sequential_completion_and_evidence() {
        let mut state = TaskState::new("task-plan", "清单", 5);
        state.start_plan(vec![step("第一步"), step("第二步")]);
        assert!(state.plan_active());
        assert_eq!(state.plan.as_ref().unwrap().current().unwrap().id, 1);

        let err = state
            .mark_step(
                2,
                StepStatus::Done,
                vec!["report/REPORT-1.md".to_string()],
                String::new(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("不能跳步"));

        let err = state
            .mark_step(1, StepStatus::Done, Vec::new(), String::new())
            .unwrap_err();
        assert!(err.to_string().contains("证据"));

        state
            .mark_step(
                1,
                StepStatus::Done,
                vec!["report/REPORT-1.md".to_string()],
                "完成".to_string(),
            )
            .unwrap();
        assert_eq!(state.plan.as_ref().unwrap().progress(), (1, 2));
        assert!(state.plan_active(), "还有第二步，清单不能结束");

        state
            .mark_step(
                2,
                StepStatus::Done,
                vec!["report/REVIEW-1.md".to_string()],
                String::new(),
            )
            .unwrap();
        assert!(!state.plan_active());
        let plan = state.plan.unwrap();
        assert_eq!(plan.status, PlanStatus::Completed);
        assert!(plan.completed_at.is_some());
    }

    /// 框架派单绑步 → 检查通过自动标完成 → 最后一步收口清单；停止时当前步退回待做。
    #[test]
    fn framework_completes_steps_and_pause_keeps_plan() {
        let mut state = TaskState::new("task-plan-auto", "清单", 5);
        state.start_plan(vec![step("一"), step("二")]);
        state.begin_step(1, 7).unwrap();
        assert_eq!(state.dev_step, Some(1));
        assert_eq!(
            state.plan.as_ref().unwrap().steps[0].status,
            StepStatus::Doing
        );
        assert!(state.begin_step(2, 8).is_err(), "不能跳步");
        state.reject_count = 2;

        let completed = state
            .complete_current_step(vec!["report/REVIEW-1.md".to_string()], "检查通过", 1)
            .unwrap();
        assert!(!completed, "还有第二步");
        assert_eq!(state.dev_step, None);
        assert_eq!(state.reject_count, 0, "步骤完成即翻篇，下一步从 0 重新统计");
        let plan = state.plan.as_ref().unwrap();
        assert_eq!(plan.steps[0].status, StepStatus::Done);
        assert_eq!(plan.steps[0].dev_round, Some(7));
        assert_eq!(plan.steps[0].review_no, Some(1));
        assert_eq!(plan.steps[0].evidence, vec!["report/REVIEW-1.md"]);

        state.begin_step(2, 9).unwrap();
        state.reject_count = 1;
        state.stop_to_chat("用户停止了开发");
        assert_eq!(state.reject_count, 1, "停止不清打回计数");
        let plan = state.plan.as_ref().unwrap();
        assert_eq!(
            plan.steps[1].status,
            StepStatus::Pending,
            "停止后当前步退回待做"
        );
        assert!(state.plan_active(), "停止不结束清单");
        assert_eq!(state.dev_step, None);

        state.begin_step(2, 10).unwrap();
        let completed = state
            .complete_current_step(vec!["report/REVIEW-2.md".to_string()], "检查通过", 2)
            .unwrap();
        assert!(completed, "最后一步做完清单收口");
        assert_eq!(state.plan.as_ref().unwrap().status, PlanStatus::Completed);
        assert!(!state.plan_active());
    }

    /// 替换清单只换未完成的部分：已完成的步骤原样保留、编号不倒退。
    #[test]
    fn plan_tail_replace_keeps_done_prefix() {
        let mut state = TaskState::new("task-plan-tail", "清单", 5);
        state.start_plan(vec![step("一"), step("二"), step("三")]);
        state
            .mark_step(
                1,
                StepStatus::Done,
                vec!["report/REPORT-1.md".to_string()],
                String::new(),
            )
            .unwrap();

        state.reject_count = 2;
        state
            .replace_plan_tail(vec![step("二改"), step("三改"), step("四")])
            .unwrap();
        assert_eq!(state.reject_count, 0, "重排清单换新方案，打回计数清零");
        let plan = state.plan.as_ref().unwrap();
        assert_eq!(plan.steps.len(), 4);
        assert_eq!(plan.steps[0].title, "一");
        assert_eq!(plan.steps[0].status, StepStatus::Done);
        assert_eq!(plan.steps[1].id, 2);
        assert_eq!(plan.steps[1].title, "二改");
        assert_eq!(plan.steps[1].status, StepStatus::Pending);
        assert_eq!(plan.steps[3].id, 4);
    }

    /// 用户手动结束清单：状态落 Abandoned，之后不能再标记步骤。
    #[test]
    fn abandon_plan_stops_progress() {
        let mut state = TaskState::new("task-plan-stop", "清单", 5);
        state.start_plan(vec![step("一")]);
        state.abandon_plan();
        assert!(!state.plan_active());
        assert_eq!(state.plan.as_ref().unwrap().status, PlanStatus::Abandoned);
        assert!(
            state
                .mark_step(
                    1,
                    StepStatus::Done,
                    vec!["report/REPORT-1.md".to_string()],
                    String::new(),
                )
                .is_err()
        );
    }

    /// 中断恢复：清单保留，但「进行中」的步骤退回「待做」，不能凭空算完成。
    #[test]
    fn interrupted_plan_step_returns_to_pending() {
        let mut state = TaskState::new("task-plan-recover", "清单", 5);
        state.start_plan(vec![step("一")]);
        state.plan.as_mut().unwrap().steps[0].status = StepStatus::Doing;
        state.status = StageStatus::DevRunning;
        state.recover_from_interrupted_tmp();
        assert!(state.plan_active());
        assert_eq!(
            state.plan.as_ref().unwrap().steps[0].status,
            StepStatus::Pending
        );
    }

    /// PM 宣告「卡住、需要用户做什么」后任务挂起等用户：两套催办计数清零，
    /// 真派活（或重排清单、做完一步）后自动解除。
    #[test]
    fn blocked_marks_waiting_for_user_until_dispatch() {
        // 无清单：只有任务级标记。
        let mut state = TaskState::new("task-blocked", "卡住", 3);
        assert!(!state.waiting_for_user());
        state.signal_action_chase = 2;
        state.chase_misses = 2;
        state.set_blocked("没有安卓设备，需要用户接真机或授权装模拟器");
        assert!(state.waiting_for_user());
        assert_eq!(state.signal_action_chase, 0);
        assert_eq!(state.chase_misses, 0);
        // 真有活开跑：挂起解除。
        state.begin_stage(StageStatus::DevRunning, "开发开始实现");
        assert!(!state.waiting_for_user());

        // 有清单：标当前步卡住同样算等用户；重新派这一歩即解除。
        let mut planned = TaskState::new("task-blocked-plan", "卡住", 3);
        planned.start_plan(vec![step("一"), step("二")]);
        planned
            .mark_step(1, StepStatus::Blocked, Vec::new(), "缺设备".to_string())
            .unwrap();
        assert!(planned.waiting_for_user());
        planned.begin_step(1, 1).unwrap();
        assert!(!planned.waiting_for_user());
        assert_eq!(
            planned.plan.as_ref().unwrap().steps[0].status,
            StepStatus::Doing
        );

        // 空白说明不算卡住：note 必填由 mark_step 校验，这里再兜一层。
        let mut blank = TaskState::new("task-blocked-blank", "卡住", 3);
        blank.set_blocked("   ");
        assert!(!blank.waiting_for_user());
    }

    /// 清单重排或当前步做完，也算「条件变了」：卡住标记随之解除。
    #[test]
    fn replan_and_step_completion_clear_blocked() {
        let mut state = TaskState::new("task-blocked-replan", "卡住", 3);
        state.start_plan(vec![step("一"), step("二")]);
        state.set_blocked("等用户给账号");
        state.replace_plan_tail(vec![step("重排后的第一步")]).unwrap();
        assert!(!state.waiting_for_user());

        state.set_blocked("等用户给账号");
        state
            .complete_current_step(vec!["report/REVIEW-1.md".to_string()], "检查通过", 1)
            .unwrap();
        assert!(!state.waiting_for_user());
    }
}
