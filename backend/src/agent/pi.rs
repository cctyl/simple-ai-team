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

/// 从 pi 事件里取上下文 tokens：优先 `input + cacheRead`，缺失时退回 `totalTokens`。
fn pi_context_tokens(value: &Value) -> Option<u64> {
    let usage = value
        .get("usage")
        .or_else(|| value.pointer("/message/usage"))?;
    let get = |key: &str| usage.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
    let prompt = get("input") + get("cacheRead");
    if prompt > 0 {
        return Some(prompt);
    }
    let total = get("totalTokens");
    (total > 0).then_some(total)
}

pub fn parse_event(value: &Value, acc: &mut RunAccumulator) -> Vec<AgentAction> {
    acc.event_count += 1;
    let mut actions = Vec::new();

    // 上下文用量：`input + cacheRead` 就是这一轮请求实际喂进去的上下文。
    if let Some(tokens) = pi_context_tokens(value) {
        acc.usage.context_tokens = Some(
            acc.usage
                .context_tokens
                .map_or(tokens, |old| old.max(tokens)),
        );
    }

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
                            let detail = error_detail(message, reason);
                            acc.error = Some(format!("模型停止原因：{detail}"));
                        } else if !reason.is_empty() {
                            // 上一回合可能断流过（例如 `Stream ended without finish_reason`），
                            // pi 内部会自动重试并把活接着干完。只要后面还有正常收尾的回合，
                            // 就说明中断已经被接上，不能拿它判整阶段失败。
                            if let Some(prev) = acc.error.take() {
                                actions.push(format!("{prev}，已自动重试成功").into());
                            }
                        }
                    }
                }
            }
        }
        "compaction_start" => actions.push("上下文压缩开始".into()),
        "compaction_end" => {
            // pi 自动压缩时不另发 token 数；能拿到就记一笔，拿不到只记「压缩过」。
            acc.usage.compacted = true;
            if let Some(tokens) = value
                .get("tokensBefore")
                .or_else(|| value.pointer("/data/tokensBefore"))
                .and_then(|v| v.as_u64())
            {
                acc.usage.compact_pre_tokens = Some(tokens);
                actions.push(format!("上下文压缩结束（约 {tokens} tokens）").into());
            } else {
                actions.push("上下文压缩结束".into());
            }
        }
        "auto_retry_start" => {
            let attempt = value.get("attempt").and_then(|a| a.as_u64()).unwrap_or(0);
            let message = value
                .get("errorMessage")
                .and_then(|m| m.as_str())
                .map(|m| one_line(m, 120))
                .unwrap_or_default();
            actions.push(format!("模型调用失败，自动重试（第 {attempt} 次）{message}").into());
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

/// 从 `message_end` 里挑出能给人看的失败原因。
///
/// pi 把真实原因放在 `errorMessage`（如 `Stream ended without finish_reason`），
/// 老版本可能放在 `error.message`。都没有时退回 `stopReason`，
/// 至少不会让界面只剩一个光秃秃的 `error`。
fn error_detail(message: &Value, reason: &str) -> String {
    let candidate = message
        .get("errorMessage")
        .and_then(|v| v.as_str())
        .or_else(|| {
            message
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
        })
        .or_else(|| message.get("error").and_then(|e| e.as_str()))
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match candidate {
        Some(text) => one_line(text, 200),
        None => reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message_end(reason: &str, extra: Value) -> Value {
        let mut message = json!({
            "role": "assistant",
            "content": [{"type": "text", "text": "干活中"}],
            "stopReason": reason
        });
        if let (Some(target), Some(src)) = (message.as_object_mut(), extra.as_object()) {
            for (key, value) in src {
                target.insert(key.clone(), value.clone());
            }
        }
        json!({"type": "message_end", "message": message})
    }

    /// 中途断流被 pi 自动重试接上：后面还有正常回合，就不能判整阶段失败。
    #[test]
    fn clears_transient_error_after_retry_succeeds() {
        let mut acc = RunAccumulator::default();
        parse_event(
            &message_end(
                "error",
                json!({"errorMessage": "Stream ended without finish_reason"}),
            ),
            &mut acc,
        );
        assert_eq!(
            acc.error.as_deref(),
            Some("模型停止原因：Stream ended without finish_reason")
        );

        let actions = parse_event(&message_end("stop", json!({})), &mut acc);
        assert!(
            acc.error.is_none(),
            "重试成功后不应残留错误：{:?}",
            acc.error
        );
        assert!(
            actions.iter().any(|a| a.text.contains("已自动重试成功")),
            "时间线应说明中断已恢复：{actions:?}"
        );
    }

    /// 工具调用回合也是成功收尾，同样要清掉之前的残留错误。
    #[test]
    fn tool_use_turn_also_clears_transient_error() {
        let mut acc = RunAccumulator::default();
        parse_event(
            &message_end("error", json!({"errorMessage": "boom"})),
            &mut acc,
        );
        parse_event(&message_end("toolUse", json!({})), &mut acc);
        assert!(acc.error.is_none(), "工具回合应视为成功：{:?}", acc.error);
    }

    /// 最后一回合确实是失败，必须保留错误，不能被清掉。
    #[test]
    fn keeps_error_when_last_turn_fails() {
        let mut acc = RunAccumulator::default();
        parse_event(&message_end("stop", json!({})), &mut acc);
        parse_event(
            &message_end("error", json!({"errorMessage": "quota"})),
            &mut acc,
        );
        parse_event(
            &json!({"type": "agent_settled", "aborted": false}),
            &mut acc,
        );
        assert_eq!(acc.error.as_deref(), Some("模型停止原因：quota"));
    }

    /// 缺少 `stopReason` 的空值时不要去动已有错误。
    #[test]
    fn empty_stop_reason_keeps_error() {
        let mut acc = RunAccumulator::default();
        parse_event(
            &message_end("error", json!({"errorMessage": "boom"})),
            &mut acc,
        );
        parse_event(&message_end("", json!({})), &mut acc);
        assert_eq!(acc.error.as_deref(), Some("模型停止原因：boom"));
    }

    /// 错误详情按 `errorMessage` → `error.message` → `stopReason` 兜底。
    #[test]
    fn error_detail_falls_back_in_order() {
        assert_eq!(
            error_detail(
                &json!({"errorMessage": "first", "error": {"message": "second"}}),
                "error"
            ),
            "first"
        );
        assert_eq!(
            error_detail(&json!({"error": {"message": "second"}}), "error"),
            "second"
        );
        assert_eq!(error_detail(&json!({}), "length"), "length");
    }

    /// 上下文用量：`input + cacheRead` 是这一轮实际喂进去的上下文。
    #[test]
    fn message_usage_reports_context_tokens() {
        let event = json!({
            "type": "message_update",
            "usage": {"input": 4341, "output": 181, "cacheRead": 6144, "totalTokens": 10666},
            "assistantMessageEvent": {"type": "thinking_end", "content": ""}
        });
        let mut acc = RunAccumulator::default();
        parse_event(&event, &mut acc);
        assert_eq!(acc.usage.context_tokens, Some(10_485));
    }

    /// 自动压缩要记成「压缩过」，不能只在轨迹里留一行文字。
    #[test]
    fn compaction_end_marks_compacted() {
        let mut acc = RunAccumulator::default();
        let actions = parse_event(&json!({"type": "compaction_end"}), &mut acc);
        assert!(acc.usage.compacted);
        assert!(actions.iter().any(|a| a.text.contains("压缩")));
    }
}
