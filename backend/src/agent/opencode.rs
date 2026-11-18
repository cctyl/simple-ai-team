//! OpenCode CLI 的参数构造与 `--format json` 事件流解析。
//!
//! 无头入口是 `opencode run`：提示词走 stdin（不带 message 参数时读 stdin），
//! stdout 逐行输出 JSON 事件，stderr 只有日志与 `HTTP xxx` 之类的补充信息。
//!
//! 三处与另外两家 CLI 不同，必须单独处理：
//!
//! - **退出码不可靠**：模型/额度/鉴权失败时事件流里有 `{"type":"error",...}`，
//!   但进程仍以 0 退出，所以失败判定必须读事件流，不能只看退出码。
//! - **会话 ID 有格式约束**：`--session` 只接受 `ses` 开头且已存在的 ID，不存在时才新建。
//!   因此不能像 pi 那样预生成 `<任务ID>-pm`，只能首轮建会话、从事件里抓 ID 存进 state。
//! - **压缩没有子命令**：只能调服务端接口 `POST /api/session/{id}/compact`（见 `compact.rs`）。

use super::{
    AgentAction, AgentCommandPlan, RunAccumulator, Session, command, describe_tool_call, json_str,
};
use crate::config::{AgentConfig, CliKind};
use crate::protocol::one_line;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// `opencode run --format json --auto [--session <id>] [--model <provider/model>]`。
///
/// - `--format json`：逐行 JSON 事件，框架据此出轨迹、判失败、抓会话 ID；
/// - `--auto`：自动放行未被显式禁止的权限请求。无头模式问不了人，
///   不加这个参数工具调用会被直接拒绝（codebuddy 的 `-y` 等价物）；
/// - 提示词不写成参数，由调用方经 stdin 送入，规避命令行长度与引号问题。
///
/// 刻意不加 `--standalone`：默认走 OpenCode 的后台服务，压缩接口、会话落库、
/// 并发写入都靠它统一处理；私有服务每次要先起一个服务进程，且多个实例会争同一个库。
pub fn plan(cfg: &AgentConfig, session: &Session<'_>) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Opencode))?;
    let mut args: Vec<String> = vec![
        "run".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--auto".to_string(),
    ];
    match session {
        Session::New => {}
        Session::Resume(id) => {
            if let Some(id) = Some(str::trim(id)).filter(|id| !id.is_empty()) {
                args.push("--session".to_string());
                args.push(id.to_string());
            }
        }
        // `run --continue` 续当前目录最近一次会话，与 codebuddy 的 `--continue` 同义。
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

pub fn parse_event(value: &Value, acc: &mut RunAccumulator) -> Vec<AgentAction> {
    acc.event_count += 1;
    let mut actions = Vec::new();

    // 每条事件都带顶层 sessionID；失败事件里可能是空串，不能拿它覆盖已有 ID。
    if let Some(id) = json_str(value, &["sessionID", "sessionId", "session_id"])
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        acc.session_id = Some(id.to_string());
    }

    let part = value.get("part").cloned().unwrap_or(Value::Null);
    match value.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "text" => {
            if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                acc.remember_assistant_text(text);
            }
        }
        "tool_use" => {
            let tool = json_str(&part, &["tool", "name"]).unwrap_or("工具");
            let state = part.get("state").cloned().unwrap_or(Value::Null);
            let input = state.get("input").cloned().unwrap_or(Value::Null);
            let failed = state.get("status").and_then(|s| s.as_str()) == Some("error");

            // 工具参数里的 `description`（OpenCode 的 bash 等工具会带）会被
            // `describe_tool_call` 优先当成标题，原始命令进详情弹窗。
            let mut action = describe_tool_call(&label_for_tool(tool), &input);
            if failed {
                action.text.push_str("（失败）");
            }
            actions.push(action);

            let failure = if failed {
                state.get("error").and_then(describe_error)
            } else {
                None
            };
            if let Some(detail) = failure {
                actions.push(format!("工具返回错误：{detail}").into());
            }
        }
        "step_finish" => {
            let reason = part.get("reason").and_then(|r| r.as_str()).unwrap_or("");
            if matches!(reason, "error" | "aborted") {
                // 具体原因通常已经在紧接着的 `error` 事件里，这里只留一句兜底。
                if acc.error.is_none() {
                    acc.error = Some(format!("模型停止原因：{reason}"));
                }
            } else if let Some(prev) = acc.error.take() {
                // 与 pi 一样：前面失败过但后面正常收尾，说明 OpenCode 自己重试接上了。
                actions.push(format!("{prev}，已自动重试成功").into());
            }
            if let Some(cost) = part
                .get("cost")
                .and_then(|c| c.as_f64())
                .filter(|cost| *cost > 0.0)
            {
                actions.push(format!("本轮结束（${cost:.4}）").into());
            }
        }
        "error" => {
            if let Some(err) = value.get("error") {
                let message = err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .unwrap_or("未知错误");
                let status = err.get("status").and_then(|s| s.as_i64());
                acc.error = Some(match status {
                    Some(status) => format!(
                        "OpenCode 执行失败（HTTP {status}）：{}",
                        one_line(message, 200)
                    ),
                    None => format!("OpenCode 执行失败：{}", one_line(message, 200)),
                });
            }
        }
        "retry" => {
            let attempt = part.get("attempt").and_then(|a| a.as_u64()).unwrap_or(0);
            let message = part
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .or_else(|| part.get("error").and_then(|e| e.as_str()))
                .map(|m| one_line(m, 120))
                .unwrap_or_default();
            actions.push(format!("模型调用失败，自动重试（第 {attempt} 次）{message}").into());
        }
        "background_wait" => {
            let jobs = value
                .get("jobs")
                .and_then(|j| j.as_array())
                .map(|j| j.len())
                .unwrap_or(0);
            actions.push(format!("等待 {jobs} 个后台任务").into());
        }
        _ => {}
    }

    actions
}

/// `error` / `state.error` 的两种形态：字符串，或 `{message, status}` 对象。
fn describe_error(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        let text = text.trim();
        return (!text.is_empty()).then(|| one_line(text, 160));
    }
    value
        .get("message")
        .and_then(|m| m.as_str())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| one_line(m, 160))
}

/// OpenCode 的工具名是小写（`bash` / `read` / `edit`…），翻成人话当标题前缀。
fn label_for_tool(name: &str) -> String {
    let label = match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" => "运行命令",
        "read" => "读取文件",
        "write" => "写入文件",
        "edit" => "编辑文件",
        "multiedit" => "编辑文件",
        "patch" => "应用补丁",
        "grep" => "搜索内容",
        "glob" => "查找文件",
        "list" | "ls" => "列出目录",
        "webfetch" | "fetch" => "抓取网页",
        "todowrite" | "todoread" => "更新任务清单",
        "task" | "agent" => "派生子代理",
        other => return format!("使用工具 {other}"),
    };
    label.to_string()
}

// ---------------- 服务端接口（压缩用） ----------------

/// 调一次 `opencode api <method> <path>`，返回 `data` 字段（没有就返回整体）。
///
/// 失败时优先用 stdout 里的 JSON 错误信息（OpenCode 把
/// `{"_tag":"SessionNotFoundError","message":"..."}` 打在 stdout，
/// 真正的 `HTTP 404` 反而在 stderr），比直接甩 stderr 有用得多。
pub async fn api_call(
    resolved: &command::ResolvedCommand,
    cwd: &Path,
    verb: &str,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<Value> {
    let mut args: Vec<String> = vec!["api".to_string(), verb.to_string(), path.to_string()];
    if let Some(body) = body {
        args.push("-d".to_string());
        args.push(body.to_string());
    }
    let mut cmd = command::build_command(resolved, &args);
    cmd.current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .context("调用 OpenCode 服务接口超时")?
        .with_context(|| format!("启动 OpenCode 失败：{}", resolved.display()))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let parsed = parse_json(&stdout);

    if !output.status.success() {
        let reason = parsed
            .as_ref()
            .and_then(|value| value.get("message").and_then(|m| m.as_str()))
            .or_else(|| {
                parsed.as_ref().and_then(|value| {
                    value
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                })
            })
            .map(|m| one_line(m, 200))
            .unwrap_or_else(|| one_line(stderr.trim(), 200));
        bail!(
            "OpenCode 接口调用失败（{} {}，退出码 {:?}）：{}",
            verb,
            path,
            output.status.code(),
            if reason.is_empty() {
                "无错误输出".to_string()
            } else {
                reason
            }
        );
    }

    let value = parsed.with_context(|| {
        format!(
            "OpenCode 接口返回了无法解析的内容：{}",
            one_line(stdout.trim(), 200)
        )
    })?;
    Ok(value.get("data").cloned().unwrap_or(value))
}

/// 从输出里挑出 JSON。`opencode api` 会在 JSON 前打一个空行，个别情况下还带日志。
fn parse_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    serde_json::from_str::<Value>(text[start..].trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text_event(text: &str) -> Value {
        json!({
            "type": "text",
            "timestamp": 1,
            "sessionID": "ses_abc",
            "part": {"id": "prt_1", "sessionID": "ses_abc", "messageID": "msg_1", "type": "text", "text": text}
        })
    }

    #[test]
    fn captures_session_id_and_assistant_text() {
        let mut acc = RunAccumulator::default();
        parse_event(&text_event("pong"), &mut acc);
        assert_eq!(acc.session_id.as_deref(), Some("ses_abc"));
        assert_eq!(acc.finish().final_text, "pong");
    }

    /// 失败事件里的 sessionID 是空串，不能覆盖已经抓到的真实 ID。
    #[test]
    fn empty_session_id_does_not_override() {
        let mut acc = RunAccumulator::default();
        parse_event(&text_event("hi"), &mut acc);
        parse_event(
            &json!({"type": "error", "sessionID": "", "error": {"type": "unknown", "message": "boom"}}),
            &mut acc,
        );
        assert_eq!(acc.session_id.as_deref(), Some("ses_abc"));
        assert!(acc.error.unwrap_or_default().contains("boom"));
    }

    /// 额度/鉴权失败时进程仍返回 0，只能靠 `error` 事件判失败。
    #[test]
    fn error_event_carries_status_and_message() {
        let mut acc = RunAccumulator::default();
        parse_event(
            &json!({
                "type": "error",
                "sessionID": "ses_abc",
                "error": {
                    "type": "provider.free-limit",
                    "message": "Free usage limit reached.",
                    "status": 429
                }
            }),
            &mut acc,
        );
        let error = acc.error.expect("应解析出错误");
        assert!(error.contains("429"), "要带上 HTTP 状态：{error}");
        assert!(
            error.contains("Free usage limit"),
            "要带上真实原因：{error}"
        );
    }

    /// 工具调用整条压成一行：有 description 就用它当标题，原始命令进详情。
    #[test]
    fn tool_use_becomes_one_trace_line() {
        let mut acc = RunAccumulator::default();
        let actions = parse_event(
            &json!({
                "type": "tool_use",
                "sessionID": "ses_abc",
                "part": {
                    "type": "tool",
                    "tool": "bash",
                    "state": {
                        "status": "completed",
                        "input": {"command": "cd F:/demo && cargo build", "description": "编译项目"}
                    }
                }
            }),
            &mut acc,
        );
        assert_eq!(
            actions.len(),
            1,
            "一条工具调用只该产生一行轨迹：{actions:?}"
        );
        assert_eq!(actions[0].text, "编译项目");
        assert_eq!(
            actions[0].detail.as_deref(),
            Some("cd F:/demo && cargo build")
        );
    }

    /// 工具失败要额外给一行，光有「（失败）」看不出原因。
    #[test]
    fn failed_tool_reports_reason() {
        let mut acc = RunAccumulator::default();
        let actions = parse_event(
            &json!({
                "type": "tool_use",
                "part": {
                    "type": "tool",
                    "tool": "read",
                    "state": {
                        "status": "error",
                        "input": {"file_path": "src/main.rs"},
                        "error": "File not found: src/main.rs"
                    }
                }
            }),
            &mut acc,
        );
        assert!(actions[0].text.contains("读取文件"), "{actions:?}");
        assert!(actions[0].text.contains("失败"), "{actions:?}");
        assert!(
            actions.iter().any(|a| a.text.contains("File not found")),
            "失败原因要出现在轨迹上：{actions:?}"
        );
    }

    /// 重试成功要把之前的瞬时错误清掉，别让整阶段被误判为失败。
    #[test]
    fn clears_transient_error_after_successful_step() {
        let mut acc = RunAccumulator::default();
        parse_event(
            &json!({"type": "error", "error": {"message": "stream closed"}}),
            &mut acc,
        );
        assert!(acc.error.is_some());
        let actions = parse_event(
            &json!({"type": "step_finish", "part": {"type": "step-finish", "reason": "stop"}}),
            &mut acc,
        );
        assert!(acc.error.is_none(), "重试成功后不应残留错误");
        assert!(
            actions.iter().any(|a| a.text.contains("已自动重试成功")),
            "{actions:?}"
        );
    }

    /// 最后一回合是真失败时必须保留错误。
    #[test]
    fn keeps_error_when_step_fails() {
        let mut acc = RunAccumulator::default();
        parse_event(
            &json!({"type": "step_finish", "part": {"type": "step-finish", "reason": "error"}}),
            &mut acc,
        );
        assert!(acc.error.unwrap_or_default().contains("error"));
    }

    #[test]
    fn parses_json_with_leading_blank_line() {
        let value = parse_json("\r\n{\"data\":{\"id\":\"msg_1\"}}\r\n").expect("应解析出 JSON");
        assert_eq!(value["data"]["id"], "msg_1");
        assert!(parse_json("HTTP 404 Not Found").is_none());
    }
}
