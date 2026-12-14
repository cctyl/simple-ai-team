//! CodeBuddy CLI 的参数构造与 stream-json 事件解析。

use super::{
    AgentAction, AgentCommandPlan, RunAccumulator, Session, command, describe_tool_call,
    extract_content_text, json_str,
};
use crate::config::{AgentConfig, CliKind};
use crate::protocol::one_line;
use anyhow::Result;
use serde_json::Value;

/// `codebuddy -p -y --permission-mode bypassPermissions --output-format stream-json`。
/// 续聊时追加 `--resume <session_id>`（拿不到 ID 兜底 `--continue`）；提示词一律走 stdin。
pub fn plan(cfg: &AgentConfig, session: &Session<'_>) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Codebuddy))?;
    let mut args: Vec<String> = vec![
        "-p".to_string(),
        "-y".to_string(),
        "--permission-mode".to_string(),
        "bypassPermissions".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    match session {
        Session::New => {}
        Session::Resume(id) => {
            if let Some(id) = Some(*id).map(str::trim).filter(|id| !id.is_empty()) {
                args.push("--resume".to_string());
                args.push(id.to_string());
            }
        }
        Session::ContinueLatest => args.push("--continue".to_string()),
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

/// `codebuddy -p --output-format stream-json [--resume <id>] [--model <m>]`，
/// 命令文本 `/compact [指令]` 由调用方经 stdin 传入（已实测被识别为压缩）。
///
/// 与 `plan()` 的差异：不加 `-y` / `--permission-mode`（压缩不调工具，最小权限），
/// 也不做 `--continue` 兜底——压缩必须精确命中会话，压错对象比失败更糟。
/// 同理不能加 `--resume-create-missing`：会话不存在时应当报错。
pub fn compact_plan(cfg: &AgentConfig, session_id: &str) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Codebuddy))?;
    let mut args: Vec<String> = vec![
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    let id = session_id.trim();
    if !id.is_empty() {
        args.push("--resume".to_string());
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

    // 上下文用量：新版在 `system/usage_update` 里报 turnUsage，取
    // `input_tokens + cache_read_input_tokens` 作为这一轮实际喂进去的上下文。
    if let Some(tokens) = codebuddy_context_tokens(value) {
        acc.usage.context_tokens = Some(
            acc.usage
                .context_tokens
                .map_or(tokens, |old| old.max(tokens)),
        );
    }

    match value.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "system" => {
            let subtype = value.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
            match subtype {
                "init" => {
                    if let Some(id) = json_str(value, &["session_id", "sessionId"]) {
                        acc.session_id = Some(id.to_string());
                        actions.push(format!("会话已建立（{id}）").into());
                    }
                }
                "task_started" => {
                    let description =
                        json_str(value, &["description", "name"]).unwrap_or("后台任务");
                    actions.push(format!("启动后台任务：{description}").into());
                }
                "task_notification" => {
                    let status = json_str(value, &["status"]).unwrap_or("完成");
                    actions.push(format!("后台任务{status}").into());
                }
                "task_progress" | "task_updated" => {}
                // 新版 `/compact` 成功时只发一条「压缩分界」+ 空 result；这条事件
                // 是唯一可靠的「压缩真的发生了」证据。
                "compact_boundary" => {
                    acc.usage.compacted = true;
                    if let Some(tokens) = value
                        .pointer("/compact_metadata/pre_tokens")
                        .and_then(|v| v.as_u64())
                    {
                        acc.usage.compact_pre_tokens = Some(tokens);
                        actions.push(format!("上下文已压缩（压缩前约 {tokens} tokens）").into());
                    } else {
                        actions.push("上下文已压缩".into());
                    }
                }
                _ => {}
            }
        }
        "assistant" => {
            if let Some(message) = value.get("message") {
                if let Some(content) = message.get("content") {
                    if let Some(text) = extract_content_text(content) {
                        acc.remember_assistant_text(&text);
                    }
                    if let Some(items) = content.as_array() {
                        for item in items {
                            if item.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                                continue;
                            }
                            let name = json_str(item, &["name"]).unwrap_or("工具");
                            let input = item.get("input").cloned().unwrap_or(Value::Null);
                            actions.push(describe_tool(name, &input));
                        }
                    }
                }
            }
        }
        "user" => {
            // 只把失败的 tool_result 提到台面上，成功的太啰嗦。
            if let Some(items) = value
                .pointer("/message/content")
                .and_then(|content| content.as_array())
            {
                for item in items {
                    if item.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
                        continue;
                    }
                    let is_error = item
                        .get("is_error")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if is_error {
                        let content = item
                            .get("content")
                            .and_then(extract_content_text)
                            .unwrap_or_default();
                        actions.push(format!("工具返回错误：{}", one_line(&content, 160)).into());
                    }
                }
            }
        }
        "result" => {
            if let Some(id) = json_str(value, &["session_id", "sessionId"]) {
                acc.session_id = Some(id.to_string());
            }
            if let Some(result) = value.get("result").and_then(|v| v.as_str()) {
                if !result.trim().is_empty() {
                    acc.final_text = result.to_string();
                }
            }
            let subtype = value
                .get("subtype")
                .and_then(|s| s.as_str())
                .unwrap_or("success");
            let is_error = value
                .get("is_error")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || subtype != "success";
            if is_error {
                // CLI 报错时 `result` 字段常为空，真实原因在 `errors`
                // （字符串数组）或 `errors_info[].details` 里，例如
                // 429 额度限制。按 errors_info → errors → result → subtype
                // 的顺序取第一个非空信息。
                let detail = value
                    .get("errors_info")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        arr.iter().find_map(|info| {
                            info.get("details")
                                .and_then(|d| d.as_str())
                                .map(str::to_string)
                        })
                    })
                    .or_else(|| {
                        value
                            .get("errors")
                            .and_then(|v| v.as_array())
                            .and_then(|arr| arr.iter().find_map(|e| e.as_str().map(str::to_string)))
                    })
                    .or_else(|| {
                        value
                            .get("result")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| one_line(&s, 200))
                    .unwrap_or_else(|| subtype.to_string());
                acc.error = Some(format!("开发执行失败：{detail}"));
            }
            let cost = value.get("total_cost_usd").and_then(|v| v.as_f64());
            let turns = value.get("num_turns").and_then(|v| v.as_u64());
            let mut summary = String::from("本轮结束");
            if let Some(turns) = turns {
                summary.push_str(&format!("（{turns} 轮"));
                if let Some(cost) = cost {
                    summary.push_str(&format!("，${cost:.4}"));
                }
                summary.push('）');
            }
            actions.push(summary.into());
        }
        _ => {}
    }

    actions
}

/// 从 codebuddy 事件里取上下文 tokens。
///
/// 只认 `system/usage_update` 里 `_meta["codebuddy.ai/turnUsage"].stage.usage` 的
/// `input_tokens`：这是「这一轮请求」的完整输入（缓存命中已包含，`cache_read` 是子集，
/// 不能相加）。`result` 事件的顶层 `usage.input_tokens` 是整段会话的累计值（实测能到
/// 几百万），拿它当上下文会严重高估，所以不做兜底。
fn codebuddy_context_tokens(value: &Value) -> Option<u64> {
    let usage = value.pointer("/_meta/codebuddy.ai~1turnUsage/stage/usage")?;
    let input = usage
        .get("input_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    (input > 0).then_some(input)
}

fn describe_tool(name: &str, input: &Value) -> AgentAction {
    let label = match name {
        "Read" => "读取文件",
        "Write" => "写入文件",
        "Edit" | "MultiEdit" => "编辑文件",
        "Bash" | "PowerShell" => "运行命令",
        "Glob" => "查找文件",
        "Grep" => "搜索内容",
        "Task" | "Agent" => "派生子代理",
        "TodoWrite" => "更新任务清单",
        "WebFetch" => "抓取网页",
        "WebSearch" => "联网搜索",
        other => other,
    };
    let label = if label == name {
        format!("使用工具 {name}")
    } else {
        label.to_string()
    };
    // `Bash` / `PowerShell` 的工具名对轨迹没有信息量（开发全程都是它），
    // 真正有意义的是那句 `description`，直接拿来当这一行的标题。
    describe_tool_call(&label, input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Bash 的轨迹行要用 `description` 当标题，而不是「运行命令（command=cd …）」。
    #[test]
    fn bash_action_shows_description_instead_of_command() {
        let event = json!({
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "name": "Bash",
                    "input": {
                        "command": "cd \"F:/Project/keydroid\" && ls -la .ai-team/runtime",
                        "description": "看运行目录里有什么"
                    }
                }]
            }
        });
        let mut acc = RunAccumulator::default();
        let actions = parse_event(&event, &mut acc);
        assert_eq!(actions.len(), 1, "一条工具调用只该产生一行轨迹");
        assert_eq!(actions[0].text, "看运行目录里有什么");
        assert_eq!(
            actions[0].detail.as_deref(),
            Some("cd \"F:/Project/keydroid\" && ls -la .ai-team/runtime"),
            "完整命令要留在详情里，不能因为标题变人话就丢掉"
        );
    }

    /// 不带描述的工具保持原格式，参数摘要不能丢。
    #[test]
    fn tools_without_description_keep_their_args() {
        let event = json!({
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "name": "Read",
                    "input": { "file_path": "src/main.rs" }
                }]
            }
        });
        let mut acc = RunAccumulator::default();
        let actions = parse_event(&event, &mut acc);
        assert!(
            actions
                .first()
                .is_some_and(|line| line.text.contains("src/main.rs")),
            "实际输出：{actions:?}"
        );
        assert!(
            actions[0].detail.is_none(),
            "没有描述时整行就是参数摘要，详情里不该再重复一遍"
        );
    }

    /// 新版 `/compact` 成功时只发压缩分界 + 空 result：解析器必须认出来。
    #[test]
    fn compact_boundary_is_recognized() {
        let event = json!({
            "type": "system",
            "subtype": "compact_boundary",
            "session_id": "s1",
            "compact_metadata": {"trigger": "manual", "pre_tokens": 257216}
        });
        let mut acc = RunAccumulator::default();
        let actions = parse_event(&event, &mut acc);
        assert!(acc.usage.compacted);
        assert_eq!(acc.usage.compact_pre_tokens, Some(257_216));
        assert!(
            actions.iter().any(|action| action.text.contains("257216")),
            "{actions:?}"
        );
    }

    /// 上下文用量在 `_meta["codebuddy.ai/turnUsage"]` 里，取 stage 的 input_tokens
    /// （缓存命中已包含，不加 cache_read，也不读累计的 total）。
    #[test]
    fn usage_update_reports_context_tokens() {
        let event = json!({
            "type": "system",
            "subtype": "usage_update",
            "session_id": "s1",
            "_meta": {
                "codebuddy.ai/turnUsage": {
                    "stage": {"usage": {
                        "input_tokens": 257216,
                        "output_tokens": 203,
                        "cache_read_input_tokens": 1024
                    }},
                    "total": {"usage": {"input_tokens": 900000}}
                }
            }
        });
        let mut acc = RunAccumulator::default();
        parse_event(&event, &mut acc);
        assert_eq!(acc.usage.context_tokens, Some(257_216));

        // `result` 的顶层 usage 是整段会话累计值：绝不能拿来当上下文。
        let result = json!({
            "type": "result",
            "subtype": "success",
            "usage": {"input_tokens": 3_794_536}
        });
        parse_event(&result, &mut acc);
        assert_eq!(acc.usage.context_tokens, Some(257_216));
    }
}
