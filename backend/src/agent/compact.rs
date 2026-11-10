//! 手动压缩会话上下文：按 CLI 分派，两条路径互不干扰。
//!
//! - pi：只能走 RPC。`/compact` 是 TUI 专属命令，`--mode json` 的提示词进不了
//!   命令分发，必须起一次 `--mode rpc` 的短命进程发 `{"type":"compact"}`。
//! - codebuddy：`/compact` 在无头模式下同样被识别，直接复用 [`super::run`]
//!   （一次性进程 + prompt 走 stdin），超时/杀进程/落盘全都是现成的。
//!
//! 两者共同的约束（由调用方保证）：cwd 必须与角色一致——两家的会话都按工作
//! 目录分组存放；并且必须在没有 agent 占用该会话的空窗期调用（pi 的
//! `session.compact()` 第一件事就是 `abort()`）。

use super::{AgentInvocation, AgentKind, codebuddy, pi, rpc};
use crate::config::{AgentConfig, CliKind};
use crate::timeline::Reporter;
use anyhow::{Result, bail};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

/// 压缩结果：给用户看的一句话。
#[derive(Debug, Default)]
pub struct CompactReport {
    /// 例如 `150000 → 约 32000 tokens` / `摘要 4210 字`。
    pub detail: String,
}

pub async fn run(
    cli: CliKind,
    kind: AgentKind,
    cfg: &AgentConfig,
    cwd: &Path,
    session_id: &str,
    instructions: Option<&str>,
    timeout: Duration,
    logs_dir: &Path,
    reporter: &Reporter,
    stage: &str,
) -> Result<CompactReport> {
    match cli {
        CliKind::Pi => {
            pi_compact(
                kind,
                cfg,
                cwd,
                session_id,
                instructions,
                timeout,
                logs_dir,
                reporter,
                stage,
            )
            .await
        }
        CliKind::Codebuddy => {
            codebuddy_compact(
                kind,
                cfg,
                cwd,
                session_id,
                instructions,
                (timeout.as_secs() / 60).max(1),
                logs_dir,
                reporter,
                stage,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn pi_compact(
    kind: AgentKind,
    cfg: &AgentConfig,
    cwd: &Path,
    session_id: &str,
    instructions: Option<&str>,
    timeout: Duration,
    logs_dir: &Path,
    reporter: &Reporter,
    stage: &str,
) -> Result<CompactReport> {
    let plan = pi::rpc_plan(cfg, session_id)?;
    let mut payload = json!({ "id": "c1", "type": "compact" });
    if let Some(text) = instructions.map(str::trim).filter(|t| !t.is_empty()) {
        payload["customInstructions"] = json!(text);
    }

    let reply = rpc::request(&plan, cwd, &payload, "c1", timeout, logs_dir, stage).await?;
    for action in &reply.actions {
        reporter.action(kind.id(), action);
    }
    if !reply.success {
        let reason = reply
            .error
            .map(|text| humanize_pi_error(&text))
            .unwrap_or_else(|| "压缩失败（RPC 未返回原因）".to_string());
        bail!("{reason}");
    }

    let data = reply.data.unwrap_or_default();
    let before = data
        .get("tokensBefore")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let after = data
        .get("estimatedTokensAfter")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let summary_chars = data
        .get("summary")
        .and_then(|v| v.as_str())
        .map(|text| text.chars().count())
        .unwrap_or(0);

    // 没有摘要说明这次「压缩」其实什么也没做（空会话 / 已被压过），按失败报。
    if summary_chars == 0 {
        bail!("pi 没有返回摘要，可能没有可压缩的历史");
    }

    // estimatedTokensAfter 是 pi 的启发式估算，不是 provider 精确值，文案用「约」。
    Ok(CompactReport {
        detail: if before > 0 || after > 0 {
            format!("{before} → 约 {after} tokens")
        } else {
            format!("摘要 {summary_chars} 字")
        },
    })
}

/// pi 的原文错误（英文、带内部术语）直接甩给用户不合适，常见原因翻成中文。
fn humanize_pi_error(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if lower.contains("nothing to compact") {
        return "当前上下文太少，没有可压缩的内容".to_string();
    }
    if lower.contains("no model selected") {
        return "这个会话还没有可用的模型，无法生成摘要".to_string();
    }
    text.to_string()
}

#[allow(clippy::too_many_arguments)]
async fn codebuddy_compact(
    kind: AgentKind,
    cfg: &AgentConfig,
    cwd: &Path,
    session_id: &str,
    instructions: Option<&str>,
    timeout_minutes: u64,
    logs_dir: &Path,
    reporter: &Reporter,
    stage: &str,
) -> Result<CompactReport> {
    let plan = codebuddy::compact_plan(cfg, session_id)?;
    let prompt = match instructions.map(str::trim).filter(|t| !t.is_empty()) {
        Some(extra) => format!("/compact {extra}"),
        None => "/compact".to_string(),
    };
    let invocation = AgentInvocation {
        // kind 只影响日志前缀（agent::run 里的「启动 PM/开发」）。
        kind,
        cli: CliKind::Codebuddy,
        stage: stage.to_string(),
        prompt,
        cwd: cwd.to_path_buf(),
        log_dir: logs_dir.to_path_buf(),
        timeout_minutes,
    };
    // 取消通道传 None：压缩是短操作，不接入暂停。
    let result = super::run(invocation, plan, reporter, None).await?;
    if let Some(err) = result.error {
        bail!("{err}");
    }

    let summary_chars = result.final_text.chars().count();
    if summary_chars == 0 {
        bail!("codebuddy 没有返回摘要（{}）", result.describe_failure());
    }
    Ok(CompactReport {
        detail: format!("摘要 {summary_chars} 字"),
    })
}
