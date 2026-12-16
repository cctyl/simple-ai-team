//! 手动压缩会话上下文：按 CLI 分派，三条路径互不干扰。
//!
//! - pi：只能走 RPC。`/compact` 是 TUI 专属命令，`--mode json` 的提示词进不了
//!   命令分发，必须起一次 `--mode rpc` 的短命进程发 `{"type":"compact"}`。
//! - codebuddy：`/compact` 在无头模式下同样被识别，直接复用 [`super::run`]
//!   （一次性进程 + prompt 走 stdin），杀进程/落盘全都是现成的。
//! - opencode：没有任何压缩子命令，`run` 里发 `/compact` 只会被当成用户原话交给模型。
//!   只能调服务端接口 `POST /api/session/{id}/compact`（经 `opencode api` 转发），
//!   再按返回的消息 ID 轮询 `GET /api/session/{id}/message/{mid}` 等它出结果。
//!
//! 三者共同的约束（由调用方保证）：cwd 必须与角色一致——会话都按工作
//! 目录分组存放；并且必须在没有 agent 占用该会话的空窗期调用（pi 的
//! `session.compact()` 第一件事就是 `abort()`）。

use super::{AgentInvocation, AgentKind, codebuddy, command, opencode, pi, rpc};
use crate::config::{AgentConfig, CliKind};
use crate::protocol::one_line;
use crate::timeline::Reporter;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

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
                logs_dir,
                reporter,
                stage,
            )
            .await
        }
        CliKind::Opencode => {
            opencode_compact(kind, cfg, cwd, session_id, instructions, timeout, reporter).await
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
        // 压缩不是模板驱动的调用：没有主模板与变量，记录里留空档。
        template: "COMPACT",
        vars: Vec::new(),
        prompt,
        cwd: cwd.to_path_buf(),
        log_dir: logs_dir.to_path_buf(),
    };
    // 取消通道传 None：压缩是短操作，不接入暂停。
    let result = super::run(invocation, plan, reporter, None).await?;
    if let Some(err) = result.error {
        bail!("{err}");
    }
    Ok(CompactReport {
        detail: codebuddy_compact_detail(
            result.usage.compacted,
            result.usage.compact_pre_tokens,
            &result.final_text,
        )?,
    })
}

/// 判定 codebuddy `/compact` 的结果。
///
/// 新版（2.x，changelog #167501）成功时只发 `system/compact_boundary` + 空 `result`，
/// 再拿最终文本当成功判据会误报失败；老版本则把摘要放在最终文本里。
/// 有分界 = 一定成功；没分界但有文本 = 老版本摘要（或阻断原因）；都没有才算失败。
fn codebuddy_compact_detail(
    compacted: bool,
    pre_tokens: Option<u64>,
    final_text: &str,
) -> Result<String> {
    if compacted {
        return Ok(match pre_tokens {
            Some(tokens) => format!("压缩前约 {tokens} tokens"),
            None => "上下文已压缩".to_string(),
        });
    }
    let text = final_text.trim();
    if text.is_empty() {
        bail!("codebuddy 没有返回压缩结果（未见压缩分界）");
    }
    if text.contains("阻断") || text.to_ascii_lowercase().contains("blocked") {
        bail!("codebuddy 未压缩：{}", one_line(text, 200));
    }
    Ok(format!("摘要 {} 字", text.chars().count()))
}

/// OpenCode 的压缩请求只是「受理」：接口立刻返回一条 `type=compaction` 的消息，
/// 真正的摘要由后台执行，结果落在这条消息上。所以发完要按消息 ID 轮询状态。
#[allow(clippy::too_many_arguments)]
async fn opencode_compact(
    kind: AgentKind,
    cfg: &AgentConfig,
    cwd: &Path,
    session_id: &str,
    instructions: Option<&str>,
    timeout: Duration,
    reporter: &Reporter,
) -> Result<CompactReport> {
    let id = session_id.trim();
    if id.is_empty() {
        bail!("会话还没建立，没有可压缩的上下文");
    }
    // 压缩接口没有「自定义指令」这个入参，传了也只能丢，不如明确说一句。
    if instructions
        .map(str::trim)
        .is_some_and(|text| !text.is_empty())
    {
        reporter.info("OpenCode 的会话压缩不支持自定义指令，本次忽略该指令");
    }

    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Opencode))?;
    reporter.action(kind.id(), "开始压缩 OpenCode 会话上下文");

    // 单次接口调用给 2 分钟：够慢机器起后台服务，也不至于一次卡死整轮。
    let call_timeout = Duration::from_secs(120);
    let created = opencode::api_call(
        &resolved,
        cwd,
        "post",
        &format!("/api/session/{id}/compact"),
        Some(&json!({})),
        call_timeout,
    )
    .await?;
    let message_id = created
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("OpenCode 没有返回压缩消息 ID，无法确认结果"))?;

    // 解密摘要是模型调用，正常几十秒；给 10 分钟上限，别跟着角色的命令超时干等一小时。
    let deadline = Instant::now() + timeout.min(Duration::from_secs(600));
    loop {
        if Instant::now() >= deadline {
            bail!(
                "等待 OpenCode 压缩结果超时（{} 秒）",
                timeout.min(Duration::from_secs(600)).as_secs()
            );
        }
        let message = opencode::api_call(
            &resolved,
            cwd,
            "get",
            &format!("/api/session/{id}/message/{message_id}"),
            None,
            call_timeout,
        )
        .await?;
        let status = message
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match status.as_str() {
            "failed" | "error" => {
                let reason = message
                    .get("error")
                    .and_then(|err| err.get("message").or(Some(err)))
                    .and_then(|err| err.as_str())
                    .map(|text| one_line(text, 200))
                    .unwrap_or_else(|| "压缩失败（接口未返回原因）".to_string());
                bail!("{reason}");
            }
            // 空状态 = 还没开始跑（受理后立刻查就是这个样子）。
            "" | "pending" | "queued" | "running" => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            _ => {
                reporter.action(kind.id(), "上下文压缩完成");
                return Ok(CompactReport {
                    detail: compact_detail(&message),
                });
            }
        }
    }
}

/// 压缩结果的展示文案：优先 tokens 前后对比，其次摘要字数，都没有就说明一句。
fn compact_detail(message: &Value) -> String {
    let number = |keys: [&str; 3]| -> Option<u64> {
        keys.iter()
            .find_map(|path| message.pointer(path).and_then(|v| v.as_u64()))
    };
    let before = number([
        "/tokensBefore",
        "/payload/tokensBefore",
        "/payload/tokens/before",
    ]);
    let after = number([
        "/tokensAfter",
        "/payload/tokensAfter",
        "/payload/tokens/after",
    ]);
    if let (Some(before), Some(after)) = (before, after) {
        return format!("{before} → {after} tokens");
    }
    let summary_chars = message
        .pointer("/payload/summary")
        .or_else(|| message.get("summary"))
        .and_then(|v| v.as_str())
        .map(|text| text.chars().count())
        .unwrap_or(0);
    if summary_chars > 0 {
        return format!("摘要 {summary_chars} 字");
    }
    "上下文已压缩".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 新版 codebuddy 成功时只发压缩分界、result 为空：必须判成功，并用 pre_tokens 展示。
    #[test]
    fn codebuddy_compact_accepts_boundary_with_empty_result() {
        let detail = codebuddy_compact_detail(true, Some(257_216), "").unwrap();
        assert!(detail.contains("257216"), "{detail}");
        assert_eq!(
            codebuddy_compact_detail(true, None, "").unwrap(),
            "上下文已压缩"
        );
    }

    /// 没有分界又没有文本才是失败；阻断原因要原样报出来；老版本的摘要仍算成功。
    #[test]
    fn codebuddy_compact_reports_blocked_or_empty() {
        assert!(codebuddy_compact_detail(false, None, "  ").is_err());
        let err = codebuddy_compact_detail(false, None, "压缩被 PreCompact Hook 阻断").unwrap_err();
        assert!(err.to_string().contains("未压缩"), "{err}");
        let detail = codebuddy_compact_detail(false, None, "这是一段压缩摘要").unwrap();
        assert!(detail.contains("摘要"), "{detail}");
    }
}
