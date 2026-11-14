//! CodeBuddy CLI 的参数构造与 stream-json 事件解析。

use super::{
    AgentCommandPlan, RunAccumulator, Session, command, extract_content_text, json_str,
    summarize_tool_input,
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

pub fn parse_event(value: &Value, acc: &mut RunAccumulator) -> Vec<String> {
    acc.event_count += 1;
    let mut actions = Vec::new();

    match value.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "system" => {
            let subtype = value.get("subtype").and_then(|s| s.as_str()).unwrap_or("");
            match subtype {
                "init" => {
                    if let Some(id) = json_str(value, &["session_id", "sessionId"]) {
                        acc.session_id = Some(id.to_string());
                        actions.push(format!("会话已建立（{id}）"));
                    }
                }
                "task_started" => {
                    let description =
                        json_str(value, &["description", "name"]).unwrap_or("后台任务");
                    actions.push(format!("启动后台任务：{description}"));
                }
                "task_notification" => {
                    let status = json_str(value, &["status"]).unwrap_or("完成");
                    actions.push(format!("后台任务{status}"));
                }
                "task_progress" | "task_updated" => {}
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
                        actions.push(format!("工具返回错误：{}", one_line(&content, 160)));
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
                        value.get("errors").and_then(|v| v.as_array()).and_then(|arr| {
                            arr.iter().find_map(|e| e.as_str().map(str::to_string))
                        })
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
            actions.push(summary);
        }
        _ => {}
    }

    actions
}

fn describe_tool(name: &str, input: &Value) -> String {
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
    let detail = summarize_tool_input(input);
    if label == name {
        format!("使用工具 {name}{detail}")
    } else {
        format!("{label}{detail}")
    }
}
