//! Agent 公共类型与命令解析；无头 CLI 执行器已全部替换为 ACP 运行时（`crate::acp`）。

pub mod command;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Pm,
    Dev,
    /// 独立测试角色：只按用例执行验收、写测试报告，不改源码。
    Test,
}

impl AgentKind {
    /// 机器可读标识：事件流、API 一律用它，中文由前端映射。
    pub fn id(self) -> &'static str {
        match self {
            AgentKind::Pm => "pm",
            AgentKind::Dev => "dev",
            AgentKind::Test => "test",
        }
    }

    /// 人可读标签：终端日志与失败诊断用。
    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Pm => "PM",
            AgentKind::Dev => "开发",
            AgentKind::Test => "测试",
        }
    }
}

/// 一轮运行的上下文用量（由 ACP `usage_update` 与 compaction 事件累积）。
#[derive(Debug, Clone, Default)]
pub struct ContextUsage {
    /// 最后一轮请求实际喂进去的上下文 tokens。
    pub context_tokens: Option<u64>,
    /// 本轮 agent 发生过上下文压缩。
    pub compacted: bool,
    /// 压缩前 tokens（agent 给了才有）。
    pub compact_pre_tokens: Option<u64>,
}

/// 轮次失败的结构化类别：由 ACP 错误响应按协议码 + 各 Agent 适配规则归一化得到。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentErrorKind {
    /// 模型/服务商额度、配额、余额或频率限制耗尽：提醒、重试、换会话都无济于事。
    QuotaExhausted,
    /// 认证凭证失效或未登录。
    AuthRequired,
}

impl AgentErrorKind {
    pub fn id(self) -> &'static str {
        match self {
            AgentErrorKind::QuotaExhausted => "quota_exhausted",
            AgentErrorKind::AuthRequired => "auth_required",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentErrorKind::QuotaExhausted => "额度/配额耗尽",
            AgentErrorKind::AuthRequired => "需要重新认证",
        }
    }

    /// 接口/账号层面的致命错误：停下等用户处理，不要补发提醒或换新会话重试。
    pub fn is_fatal(self) -> bool {
        matches!(
            self,
            AgentErrorKind::QuotaExhausted | AgentErrorKind::AuthRequired
        )
    }
}

#[derive(Debug)]
pub struct AgentRunResult {
    pub stage: String,
    pub kind: AgentKind,
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    /// 谁触发的停止（"user" / "pm"）。
    pub cancelled_by: Option<String>,
    pub session_id: Option<String>,
    pub final_text: String,
    pub error: Option<String>,
    /// 错误的归一化类别；识别不出或正常结束为 None。
    pub error_kind: Option<AgentErrorKind>,
    pub stdout_log: PathBuf,
    pub stderr_log: PathBuf,
    pub duration: Duration,
    pub event_count: usize,
    pub usage: ContextUsage,
}

impl AgentRunResult {
    /// 失败时的一行诊断：角色、阶段、退出码、错误、日志位置。
    pub fn describe_failure(&self) -> String {
        let mut parts = vec![format!("{} 阶段 {}", self.kind.label(), self.stage)];
        if let Some(code) = self.exit_code {
            parts.push(format!("退出码 {code}"));
        }
        if let Some(err) = &self.error {
            parts.push(err.clone());
        }
        parts.push(format!("事件流 {}", self.stdout_log.display()));
        if self.stderr_log.is_file() {
            parts.push(format!("stderr {}", self.stderr_log.display()));
        }
        parts.join("；")
    }
}

/// 一条提示词注入记录：`logs/prompts.jsonl` 的每一行。
#[derive(Debug, Serialize, Deserialize)]
pub struct PromptRecord {
    pub seq: usize,
    pub at: String,
    pub role: String,
    pub cli: String,
    pub stage: String,
    pub template: String,
    pub chars: usize,
    pub vars: Vec<(String, String)>,
    pub prompt: String,
}

#[cfg(windows)]
pub(crate) async fn kill_tree(pid: u32) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = tokio::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .await;
}

#[cfg(not(windows))]
pub(crate) async fn kill_tree(pid: u32) {
    let _ = tokio::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
}
