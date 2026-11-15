//! Pi CLI 的参数构造与 JSON 事件解析。

use super::{
    AgentAction, AgentCommandPlan, RunAccumulator, Session, command, describe_tool_call,
    extract_content_text, json_str,
};
use crate::config::{AgentConfig, CliKind};
use crate::protocol::{one_line, truncate};
use anyhow::Result;
use serde_json::Value;

/// `pi --mode json [--session-id <id>] [--model <model>]`，提示词走 stdin。
/// pi 的 `--session-id` 既是建立也是续聊：首次与打回复修传同一个固定 ID 即可。
pub fn plan(cfg: &AgentConfig, session: &Session<'_>) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Pi))?;
    let mut args: Vec<String> = vec!["--mode".to_string(), "json".to_string()];
    if let Session::Resume(id) = session {
        let id = id.trim();
        if !id.is_empty() {
            args.push("--session-id".to_string());
            args.push(id.to_string());
        }
    }
    if let Some(model) = cfg
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    args.extend(cfg.extra_args.iter().cloned());
    Ok(AgentCommandPlan { resolved, args })
}

/// `pi --mode rpc --session-id <id> [--model <m>]`：只用于发 `compact` 命令。
///
/// 与 `plan()` 的区别只在 `--mode`：占位/续聊语义完全一样（`--session-id`
/// 有则开、无则建），所以会话不存在时会留下一个空会话，调用方要先拦截。
pub fn rpc_plan(cfg: &AgentConfig, session_id: &str) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Pi))?;
    let mut args: Vec<String> = vec!["--mode".to_string(), "rpc".to_string()];
    let id = session_id.trim();
    if !id.is_empty() {
        args.push("--session-id".to_string());
        args.push(id.to_string());
    }
    if let Some(model) = cfg
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    args.extend(cfg.extra_args.iter().cloned());
    Ok(AgentCommandPlan { resolved, args })
}

pub fn parse_event(value: &Value, acc: &mut RunAccumulator) -> Vec<AgentAction> {
    acc.event_count += 1;
    let mut actions = Vec::new();

    match value.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "session" => {
            if let Some(id) = json_str(value, &["id", "sessionId", "session_id"]) {
                acc.session_id = Some(id.to_string());
                actions.push(format!("会话已建立（{id}）").into());
            }
        }
        "tool_execution_start" => {
            let call_id = json_str(value, &["toolCallId", "tool_call_id", "id"]).unwrap_or("");
            let name =
                json_str(value, &["toolName", "tool_name", "name", "tool"]).unwrap_or("工具");
            acc.tool_names.insert(call_id.to_string(), name.to_string());
            let input = value
                .get("args")
                .or_else(|| value.get("input"))
                .cloned()
                .unwrap_or(Value::Null);
            // pi 的工具参数里一般没有 `description`，这里会退回「调用 bash（command=…）」，
            // 与改动前完全一致；哪天 pi 也带上描述，轨迹自动跟着变成人话。
            actions.push(describe_tool_call(&format!("调用 {name}"), &input));
        }
        "tool_execution_end" => {
            let call_id = json_str(value, &["toolCallId", "tool_call_id", "id"]).unwrap_or("");
            let name = acc
                .tool_names
                .remove(call_id)
                .or_else(|| {
                    json_str(value, &["toolName", "tool_name", "name"]).map(|s| s.to_string())
                })
                .unwrap_or_else(|| "工具".to_string());
            let is_error = value
                .get("isError")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let duration = value
                .get("durationMs")
                .and_then(|v| v.as_f64())
                .map(|ms| format!("（{} ms）", ms.round() as i64))
                .unwrap_or_default();
            actions.push(
                format!(
                    "{name} {}{duration}",
                    if is_error { "失败" } else { "完成" }
                )
                .into(),
            );
        }
        "message_end" => {
            if let Some(message) = value.get("message") {
                let role = message.get("role").and_then(|r| r.as_str()).unwrap_or("");
                if role == "assistant" {
                    if let Some(text) = message.get("content").and_then(extract_content_text) {
                        acc.remember_assistant_text(&text);
                    }
                    if let Some(reason) = message.get("stopReason").and_then(|r| r.as_str()) {
                        if matches!(reason, "error" | "aborted" | "length") {
                            let detail = message
                                .get("error")
                                .and_then(|e| e.get("message"))
                                .and_then(|m| m.as_str())
                                .unwrap_or(reason);
                            acc.error = Some(format!("模型停止原因：{detail}"));
                        }
                    }
                }
            }
        }
        "compaction_start" => actions.push("上下文压缩开始".into()),
        "compaction_end" => actions.push("上下文压缩结束".into()),
        "auto_retry_start" => {
            let attempt = value.get("attempt").and_then(|a| a.as_u64()).unwrap_or(0);
            let message = value
                .get("errorMessage")
                .and_then(|m| m.as_str())
                .map(|m| one_line(m, 120))
                .unwrap_or_default();
            actions.push(
                format!("模型调用失败，自动重试（第 {attempt} 次）{message}").into(),
            );
        }
        "agent_settled" => {
            let aborted = value
                .get("aborted")
                .and_then(|a| a.as_bool())
                .unwrap_or(false);
            if aborted {
                acc.error = Some("会话被中止".to_string());
                actions.push("会话被中止".into());
            } else {
                actions.push("会话结束".into());
            }
        }
        _ => {}
    }

    // 防止个别版本把助手文本放在顶层
    if acc.last_assistant_text.is_empty() {
        if let Some(text) = value.get("text").and_then(|t| t.as_str()) {
            if !text.trim().is_empty() {
                acc.remember_assistant_text(&truncate(text, 20_000));
            }
        }
    }

    actions
}
