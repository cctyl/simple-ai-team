//! pi 的 RPC 模式最小客户端：起一个短命进程、发一条命令、读到对应 response 再退出。
//!
//! 只服务于「手动压缩」（`{"type":"compact"}`），主链路仍然是一次性 `--mode json`，
//! 这里不做通用封装。两个与一次性模式相反的地方必须记住：
//!
//! 1. **stdin 不能写完就关**：`rpc-mode.js` 监听 stdin 的 `end`，一收到 EOF 就
//!    `shutdown()` → `process.exit()`，正在跑的压缩会被截断。必须读到 response
//!    之后再 drop stdin。
//! 2. **stdout 是事件流 + response 混在一起**：只能靠 `type == "response"` 与 `id`
//!    配对，不能靠 EOF 判断结束。

use super::{AgentCommandPlan, command, kill_tree};
use crate::protocol::one_line;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// RPC 的一次应答。
#[derive(Debug, Default)]
pub struct RpcReply {
    pub success: bool,
    pub data: Option<Value>,
    pub error: Option<String>,
    /// 途中收到的事件翻译成的人话（压缩开始/结束），由调用方写进时间线。
    pub actions: Vec<String>,
}

/// 发一条命令并等它的 response。
///
/// `id` 用于把 response 与命令配对（同一进程里可能有其它事件）；
/// `stage` 决定日志文件名（`<stage>.jsonl` / `<stage>.stderr.log`）。
pub async fn request(
    plan: &AgentCommandPlan,
    cwd: &Path,
    payload: &Value,
    id: &str,
    timeout: Duration,
    logs_dir: &Path,
    stage: &str,
) -> Result<RpcReply> {
    std::fs::create_dir_all(logs_dir).ok();

    let mut cmd = command::build_command(&plan.resolved, &plan.args);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn().with_context(|| {
        format!(
            "启动 {} 失败：{}",
            plan.resolved.display(),
            command::describe(&plan.resolved, &plan.args)
        )
    })?;

    // ① 写完命令行但保持 stdin 打开，等 response 到手再关（见模块注释）。
    let mut stdin = child.stdin.take().context("获取 RPC 进程 stdin 失败")?;
    let mut line = serde_json::to_vec(payload).context("序列化 RPC 命令失败")?;
    line.push(b'\n');
    stdin.write_all(&line).await.context("写入 RPC 命令失败")?;
    stdin.flush().await.context("刷新 RPC 命令失败")?;

    // ② stderr 单独落盘：RPC 的诊断信息（模型报错、栈）全在这里。
    let stderr_log = logs_dir.join(format!("{stage}.stderr.log"));
    let stderr_handle = tokio::spawn(drain_stderr(child.stderr.take(), stderr_log));

    // ③ 读到匹配 id 的 response 为止。
    let stdout = child.stdout.take().context("获取 RPC 进程 stdout 失败")?;
    let jsonl = logs_dir.join(format!("{stage}.jsonl"));
    let reply = match tokio::time::timeout(timeout, read_reply(stdout, id, jsonl)).await {
        Ok(result) => result?,
        Err(_) => {
            // 超时必须杀进程树：kill_on_drop 管不到 node 派生的子进程。
            if let Some(pid) = child.id() {
                kill_tree(pid).await;
            }
            bail!("压缩超时（{} 秒）", timeout.as_secs());
        }
    };

    // ④ 拿到结果再关 stdin → EOF → 进程正常退出。
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(15), child.wait()).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), stderr_handle).await;
    Ok(reply)
}

async fn read_reply(
    stdout: tokio::process::ChildStdout,
    id: &str,
    log_path: PathBuf,
) -> Result<RpcReply> {
    let mut reader = BufReader::new(stdout);
    let mut file = std::fs::File::create(&log_path).ok();
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut actions: Vec<String> = Vec::new();

    loop {
        buf.clear();
        let read = reader
            .read_until(b'\n', &mut buf)
            .await
            .context("读取 RPC 输出失败")?;
        if read == 0 {
            let tail = actions.join("；");
            bail!(
                "RPC 进程已退出但没有返回结果{}",
                if tail.is_empty() {
                    String::new()
                } else {
                    format!("（{tail}）")
                }
            );
        }
        let raw = String::from_utf8_lossy(&buf);
        let line = raw.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            continue;
        }
        if let Some(file) = file.as_mut() {
            let _ = writeln!(file, "{line}");
        }

        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };

        match value.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "response" => {
                if let Some(mut reply) = interpret_response(&value, id) {
                    reply.actions = actions;
                    let _ = file.as_mut().map(|file| file.flush());
                    return Ok(reply);
                }
            }
            // 压缩过程事件：顺手翻译成时间线可读的一行。
            "compaction_start" => actions.push("上下文压缩开始".to_string()),
            "compaction_end" => actions.push(describe_compaction_end(&value)),
            _ => {}
        }
    }
}

/// 把一条 `type == "response"` 的记录解析成应答；`id` 不匹配时返回 `None`
/// （同一进程里可能有别的命令的回执）。
fn interpret_response(value: &Value, id: &str) -> Option<RpcReply> {
    if value.get("id").and_then(|v| v.as_str()) != Some(id) {
        return None;
    }
    Some(RpcReply {
        success: value
            .get("success")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        data: value.get("data").cloned(),
        error: value
            .get("error")
            .and_then(|v| v.as_str())
            .map(|text| one_line(text, 300)),
        actions: Vec::new(),
    })
}

/// `compaction_end` 事件里带 `result.tokensBefore / estimatedTokensAfter`；
/// 失败时没有 `result`，只有 `errorMessage`（实测：「session too small」）。
fn describe_compaction_end(value: &Value) -> String {
    let aborted = value
        .get("aborted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if aborted {
        return "上下文压缩被中止".to_string();
    }
    if let Some(error) = value
        .get("errorMessage")
        .and_then(|v| v.as_str())
        .filter(|text| !text.trim().is_empty())
    {
        return format!("上下文压缩未完成：{}", one_line(error, 160));
    }
    let result = value.get("result");
    let before = result
        .and_then(|r| r.get("tokensBefore"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let after = result
        .and_then(|r| r.get("estimatedTokensAfter"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if before == 0 && after == 0 {
        "上下文压缩结束".to_string()
    } else {
        format!("上下文压缩结束：{before} → 约 {after} tokens")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_success_response_with_data() {
        let value = json!({
            "id": "c1",
            "type": "response",
            "command": "compact",
            "success": true,
            "data": {"summary": "摘要", "tokensBefore": 150000, "estimatedTokensAfter": 32000}
        });
        let reply = interpret_response(&value, "c1").expect("应解析出应答");
        assert!(reply.success);
        let data = reply.data.unwrap();
        assert_eq!(data["tokensBefore"], 150000);
        assert_eq!(data["estimatedTokensAfter"], 32000);
    }

    #[test]
    fn parses_error_response_and_ignores_other_ids() {
        let value = json!({
            "id": "c1",
            "type": "response",
            "command": "compact",
            "success": false,
            "error": "Nothing to compact (session too small)"
        });
        let reply = interpret_response(&value, "c1").expect("应解析出应答");
        assert!(!reply.success);
        assert!(reply.error.unwrap().contains("Nothing to compact"));
        // 别的命令的回执不能被误当成这次的结果。
        assert!(interpret_response(&value, "c2").is_none());
    }

    #[test]
    fn describes_compaction_end_with_tokens_error_and_abort() {
        let ok = json!({
            "type": "compaction_end",
            "aborted": false,
            "willRetry": false,
            "result": {"tokensBefore": 150000, "estimatedTokensAfter": 32000}
        });
        assert!(describe_compaction_end(&ok).contains("150000 → 约 32000"));

        let failed = json!({
            "type": "compaction_end",
            "aborted": false,
            "errorMessage": "Compaction failed: Nothing to compact (session too small)"
        });
        assert!(describe_compaction_end(&failed).contains("未完成"));

        let aborted = json!({"type": "compaction_end", "aborted": true});
        assert_eq!(describe_compaction_end(&aborted), "上下文压缩被中止");
    }
}

async fn drain_stderr(stderr: Option<tokio::process::ChildStderr>, path: PathBuf) {
    let Some(stderr) = stderr else {
        return;
    };
    let mut reader = BufReader::new(stderr);
    let Ok(mut file) = std::fs::File::create(&path) else {
        return;
    };
    let mut buf = [0u8; 8192];
    loop {
        match tokio::io::AsyncReadExt::read(&mut reader, &mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let _ = file.write_all(&buf[..n]);
            }
            Err(_) => break,
        }
    }
    let _ = file.flush();
}
