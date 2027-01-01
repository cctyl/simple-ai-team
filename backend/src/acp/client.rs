//! ACP（Agent Client Protocol）stdio JSON-RPC 2.0 传输层。
//!
//! 只负责：启动常驻 agent 子进程、按 NDJSON 帧收发、请求/响应配对、把通知交给会话 worker。
//! 协议语义（session/prompt、session/update 等）都在 `session.rs`。

use crate::agent::command::{self, ResolvedCommand};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

/// 从 agent 侧发来的通知（session/update 等）。
#[derive(Debug, Clone)]
pub enum Incoming {
    Notification { method: String, params: Value },
}

#[derive(Debug, Clone)]
pub struct RpcError {
    /// JSON-RPC 错误码；本进程合成的传输错误使用内部码（见 `INTERNAL_CLOSED` / `INTERNAL_TIMEOUT`）。
    pub code: Option<i64>,
    pub message: String,
    pub data: Option<Value>,
}

/// 本进程合成的 RPC 错误码：放在 ACP / JSON-RPC 保留区间之外，
/// 避免被误认成协议码（例如 `-32000` 在 ACP 里表示需要认证）。
pub const INTERNAL_CLOSED: i64 = -1000;
pub const INTERNAL_TIMEOUT: i64 = -1001;

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            message: message.into(),
            data: None,
        }
    }

    pub fn describe(&self) -> String {
        match &self.data {
            Some(data) => format!("{}（{}）", self.message, data),
            None => self.message.clone(),
        }
    }
}

type PendingMap = Mutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>;

struct Inner {
    pending: PendingMap,
    stdin_tx: mpsc::UnboundedSender<String>,
    next_id: AtomicU64,
    pid: Option<u32>,
    child: AsyncMutex<Option<Child>>,
}

#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

pub struct ConnectionHandle {
    pub conn: Connection,
    pub incoming: mpsc::UnboundedReceiver<Incoming>,
}

impl Connection {
    /// 启动一个常驻 ACP agent 进程并建立连接。
    pub async fn spawn(
        resolved: &ResolvedCommand,
        args: &[String],
        cwd: &Path,
        log_path: &Path,
        stderr_path: &Path,
    ) -> Result<ConnectionHandle> {
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let mut cmd = command::build_command(resolved, args);
        cmd.current_dir(cwd)
            .env_remove("PORT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().with_context(|| {
            format!("启动 ACP agent 失败：{}", command::describe(resolved, args))
        })?;
        let pid = child.id();
        let stdin = child.stdin.take().context("获取 ACP agent stdin 失败")?;
        let stdout = child.stdout.take().context("获取 ACP agent stdout 失败")?;
        let stderr = child.stderr.take().context("获取 ACP agent stderr 失败")?;

        // 原始协议日志：请求与响应/通知都落盘（旧无头模式日志能看出每轮发了什么，
        // ACP 换轨后只剩 agent→client 方向，测试无法从日志证明 session/prompt、
        // set_config_option、session/cancel 真的发过）。stdout 与 stdin 两个任务共享同一句柄。
        let log_file: Arc<Mutex<Option<std::fs::File>>> =
            Arc::new(Mutex::new(std::fs::File::create(log_path).ok()));

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        let log_for_stdin = log_file.clone();
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if !line.ends_with('\n') {
                    if stdin.write_all(b"\n").await.is_err() {
                        break;
                    }
                }
                if stdin.flush().await.is_err() {
                    break;
                }
                if let Ok(mut guard) = log_for_stdin.lock() {
                    if let Some(file) = guard.as_mut() {
                        use std::io::Write;
                        let _ = writeln!(file, "{line}");
                        let _ = file.flush();
                    }
                }
            }
            let _ = stdin.shutdown().await;
        });

        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel::<Incoming>();

        let inner = Arc::new(Inner {
            pending: Mutex::new(HashMap::new()),
            stdin_tx: stdin_tx.clone(),
            next_id: AtomicU64::new(1),
            pid,
            child: AsyncMutex::new(Some(child)),
        });

        // stdout 读取：响应配对 + agent→client 请求自动应答 + 通知转发。
        let inner_for_stdout = inner.clone();
        let log_for_stdout = log_file.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf: Vec<u8> = Vec::with_capacity(8192);
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let raw = String::from_utf8_lossy(&buf);
                let line = raw.trim_end_matches(['\r', '\n']);
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(mut guard) = log_for_stdout.lock() {
                    if let Some(file) = guard.as_mut() {
                        use std::io::Write;
                        let _ = writeln!(file, "{line}");
                        let _ = file.flush();
                    }
                }
                let Ok(msg) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                dispatch_message(&inner_for_stdout, &incoming_tx, &stdin_tx, msg);
            }
            // 进程输出关掉：所有挂起请求立即失败，避免永久挂起。
            if let Ok(mut pending) = inner_for_stdout.pending.lock() {
                for (_, tx) in pending.drain() {
                    let _ = tx.send(Err(RpcError::new(INTERNAL_CLOSED, "ACP agent 连接已关闭")));
                }
            }
        });

        // stderr 日志。
        let stderr_path = stderr_path.to_path_buf();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut file = std::fs::File::create(&stderr_path).ok();
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(file) = file.as_mut() {
                            use std::io::Write;
                            let _ = file.write_all(&buf[..n]);
                            let _ = file.flush();
                        }
                    }
                }
            }
        });

        Ok(ConnectionHandle {
            conn: Connection { inner },
            incoming: incoming_rx,
        })
    }

    fn send_line(&self, value: &Value) -> Result<(), RpcError> {
        let line = serde_json::to_string(value)
            .map_err(|err| RpcError::new(-32603, format!("序列化请求失败：{err}")))?;
        self.inner
            .stdin_tx
            .send(line)
            .map_err(|_| RpcError::new(INTERNAL_CLOSED, "ACP agent stdin 已关闭"))?;
        Ok(())
    }

    /// 发一条请求并等待响应。注意：调用方必须同时处理 `incoming`，否则进度更新会积压。
    pub fn request_raw(
        &self,
        method: &str,
        params: Value,
    ) -> oneshot::Receiver<Result<Value, RpcError>> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.inner.pending.lock() {
            pending.insert(id, tx);
        }
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.send_line(&request) {
            if let Ok(mut pending) = self.inner.pending.lock() {
                pending.remove(&id);
            }
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(Err(err));
            return rx;
        }
        rx
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        let message = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.send_line(&message)
    }

    /// 终止子进程树并等待回收。
    pub async fn shutdown(&self) {
        if let Some(pid) = self.inner.pid {
            crate::agent::kill_tree(pid).await;
        }
        let mut guard = self.inner.child.lock().await;
        if let Some(child) = guard.as_mut() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await;
        }
        *guard = None;
    }
}

/// 处理一条 agent 发来的 JSON 消息。
fn dispatch_message(
    inner: &Arc<Inner>,
    incoming_tx: &mpsc::UnboundedSender<Incoming>,
    stdin_tx: &mpsc::UnboundedSender<String>,
    msg: Value,
) {
    let id = msg.get("id").cloned();
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);

    match (id, method) {
        (Some(id), None) => {
            // 响应：有 id、没有 method。
            let Some(numeric) = id.as_u64() else {
                return;
            };
            let result = if let Some(error) = msg.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("未知错误")
                    .to_string();
                Err(RpcError {
                    code: error.get("code").and_then(Value::as_i64),
                    message,
                    data: error.get("data").cloned(),
                })
            } else {
                Ok(msg.get("result").cloned().unwrap_or(Value::Null))
            };
            if let Ok(mut pending) = inner.pending.lock() {
                if let Some(tx) = pending.remove(&numeric) {
                    let _ = tx.send(result);
                }
            }
        }
        (Some(id), Some(method)) => {
            // agent -> client 请求。当前只声明了 session.compaction，
            // 实际会到来的主要是 session/request_permission，自动批准。
            let response = if method == "session/request_permission" {
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let options = params
                    .get("options")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let pick = options
                    .iter()
                    .find(|opt| opt.get("kind").and_then(Value::as_str) == Some("allow_always"))
                    .or_else(|| {
                        options.iter().find(|opt| {
                            opt.get("kind").and_then(Value::as_str) == Some("allow_once")
                        })
                    })
                    .or_else(|| options.first());
                let _ = incoming_tx.send(Incoming::Notification {
                    method: "acp/permission_auto_allow".to_string(),
                    params: params.clone(),
                });
                match pick.and_then(|opt| opt.get("optionId").cloned()) {
                    Some(option_id) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "outcome": { "outcome": "selected", "optionId": option_id } }
                    }),
                    None => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "outcome": { "outcome": "cancelled" } }
                    }),
                }
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("method not found: {method}") }
                })
            };
            if let Ok(line) = serde_json::to_string(&response) {
                let _ = stdin_tx.send(line);
            }
        }
        (None, Some(method)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let _ = incoming_tx.send(Incoming::Notification { method, params });
        }
        _ => {}
    }
}
