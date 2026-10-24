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
    pub created_at: String,
    pub updated_at: String,
}

impl TaskState {
    pub fn new(task_id: &str, title: &str, max_reject_count: u32) -> Self {
        let now = timestamp();
        Self {
            task_id: task_id.to_string(),
            title: title.to_string(),
            status: StageStatus::InputReady,
            pm_session_id: format!("{task_id}-pm"),
            dev_session_id: None,
            reject_count: 0,
            max_reject_count,
            artifacts: Artifacts::default(),
            history: Vec::new(),
            last_error: None,
            simulate_reject_left: 0,
            created_at: now.clone(),
            updated_at: now,
        }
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
    }

    pub fn pause(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        self.transition(StageStatus::Paused, reason.clone());
        self.last_error = Some(reason);
        self.updated_at = timestamp();
    }

    pub fn save(&self, state_path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).context("序列化 state.json 失败")?;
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
        serde_json::from_str(&raw)
            .with_context(|| format!("解析状态文件失败：{}", state_path.display()))
    }
}

pub fn timestamp() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}
