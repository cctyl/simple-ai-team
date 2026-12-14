//! Agent 进程适配层：启动 CLI、通过 stdin 传提示词、并发读事件流、暂停时杀进程树。
//!
//! 这里**没有任何超时**。一轮跑多久完全由 agent 自己决定，卡住了只能靠用户
//! 在界面上停止或 PM 调控制接口停止，框架不会按时间自动杀。唯一保留的终止
//! 是「stdout 已关闭但进程 30 秒还没退出」的收尾兜底，防的是残留子进程卡死
//! 调度器，与任务跑了多久无关。

pub mod codebuddy;
pub mod command;
pub mod compact;
pub mod opencode;
pub mod pi;
pub mod rpc;

use crate::config::CliKind;
use crate::protocol::one_line;
use crate::timeline::Reporter;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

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

/// 会话续接方式。三个 CLI 共用：
/// - pi 通过 `--session-id <id>` 建立/续聊同一个会话（ID 可预生成）；
/// - codebuddy 首次新会话、从事件流抓 session_id，后续 `--resume`，兜底 `--continue`；
/// - opencode 同 codebuddy：`--session <ses_…>` 只能续已存在的会话，ID 从事件流抓。
#[derive(Debug, Clone, Copy)]
pub enum Session<'a> {
    /// 首次实现/首轮对话：开一个新会话
    New,
    /// 在指定会话上续聊
    Resume(&'a str),
    /// 拿不到会话 ID 时的兜底：继续最近一次会话（codebuddy / opencode 支持；pi 退化为新会话）
    ContinueLatest,
}

/// 一次运行里从 CLI 事件流读到的上下文用量。
///
/// 两家都给得出真实数字：pi 在 `message_update.usage` 里报 `input + cacheRead`，
/// codebuddy 在 `system/usage_update` 里报 `input_tokens + cache_read_input_tokens`。
/// 框架用它判断「这个开发会话是不是太大了」，不再靠猜。
#[derive(Debug, Clone, Default)]
pub struct ContextUsage {
    /// 最后一轮请求实际喂进去的上下文 tokens（多次上报取最大值）。
    pub context_tokens: Option<u64>,
    /// 本轮 CLI 自报发生过上下文压缩（pi 的 `compaction_end` / codebuddy 的 `compact_boundary`）。
    pub compacted: bool,
    /// 压缩前 tokens（CLI 给了才有，codebuddy 的 `compact_metadata.pre_tokens`）。
    pub compact_pre_tokens: Option<u64>,
}

/// 事件流解析过程中累积的信息。
#[derive(Debug, Default)]
pub struct RunAccumulator {
    pub session_id: Option<String>,
    /// 用于判定结论的最终文本（优先取 CLI 的最终结果字段）。
    pub final_text: String,
    /// 最后一条助手消息的文本（最终结果缺失时兜底）。
    pub last_assistant_text: String,
    pub error: Option<String>,
    pub event_count: usize,
    pub non_json_lines: usize,
    pub tool_names: HashMap<String, String>,
    pub usage: ContextUsage,
}

impl RunAccumulator {
    pub fn remember_assistant_text(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.last_assistant_text = text.to_string();
        }
    }

    pub fn finish(mut self) -> Self {
        if self.final_text.trim().is_empty() {
            self.final_text = self.last_assistant_text.clone();
        }
        self
    }
}

#[derive(Debug, Clone)]
pub struct AgentCommandPlan {
    pub resolved: command::ResolvedCommand,
    pub args: Vec<String>,
}

#[derive(Debug)]
pub struct AgentInvocation {
    pub kind: AgentKind,
    /// 实际启动的 CLI 类型，决定事件流解析方式（与 kind 角色正交）。
    pub cli: CliKind,
    pub stage: String,
    /// 本轮提示词的主模板名（prompts.rs 里的常量名），随注入记录留档。
    pub template: &'static str,
    /// 本轮注入的占位符变量，随注入记录留档（正文追加的片段不在此列）。
    pub vars: Vec<(String, String)>,
    pub prompt: String,
    pub cwd: PathBuf,
    pub log_dir: PathBuf,
}

#[derive(Debug)]
pub struct AgentRunResult {
    pub stage: String,
    pub kind: AgentKind,
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    /// 谁触发的停止（"user" / "pm"）：由调度器收尾层用于归因，
    /// 不再把所有取消都记成「用户手动暂停」。None 表示来源未知。
    pub cancelled_by: Option<String>,
    pub session_id: Option<String>,
    pub final_text: String,
    pub error: Option<String>,
    pub stdout_log: PathBuf,
    pub stderr_log: PathBuf,
    pub duration: Duration,
    pub event_count: usize,
    /// 上下文用量：压缩判断与「压缩是否真的发生」都看它。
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

/// 解析器产出的一条动作。
///
/// `text` 是轨迹上那一行（尽量短、尽量是人话），`detail` 是点开弹窗才看的东西
/// （工具调用的原始命令）。两者分开放：塞进一个字符串，要么标题被命令挤掉，
/// 要么弹窗里只剩标题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAction {
    pub text: String,
    pub detail: Option<String>,
}

impl AgentAction {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            detail: None,
        }
    }

    pub fn with_detail(text: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            detail: Some(detail.into()),
        }
    }
}

/// 绝大多数动作只有一行文字，让各 CLI 解析器继续 `actions.push("…".into())`。
impl From<&str> for AgentAction {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

impl From<String> for AgentAction {
    fn from(text: String) -> Self {
        Self::text(text)
    }
}

/// 一条提示词注入记录：`logs/prompts.jsonl` 的每一行。
///
/// 每次框架给 agent（PM / 开发）注入提示词都追加一条，排查「agent 到底
/// 收到了什么」时，这里是唯一完整台账；单次存档在 `{stage}.prompt.md`。
#[derive(Debug, Serialize, Deserialize)]
pub struct PromptRecord {
    /// 本会话内的递增序号（从 1 起）。
    pub seq: usize,
    /// 注入时刻（本地时间）。
    pub at: String,
    /// 角色：pm / dev。
    pub role: String,
    /// 实际启动的 CLI：pi / codebuddy / opencode。
    pub cli: String,
    /// 日志阶段名（chat、dev-2、review-1 …）。
    pub stage: String,
    /// 主模板名（prompts.rs 的常量名）。
    pub template: String,
    /// 提示词正文字符数。
    pub chars: usize,
    /// 注入的占位符变量（键值对）。
    pub vars: Vec<(String, String)>,
    /// 渲染后的完整提示词。
    pub prompt: String,
}

/// 把本次注入追加进 `logs/prompts.jsonl`。失败只告警不阻断：记录是排查
/// 用的副产物，不能因为它影响 agent 本轮执行。
fn append_prompt_record(invocation: &AgentInvocation, reporter: &Reporter) {
    let path = invocation.log_dir.join("prompts.jsonl");
    let seq = std::fs::read_to_string(&path)
        .map(|raw| raw.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
        + 1;
    let cli = match invocation.cli {
        CliKind::Pi => "pi",
        CliKind::Codebuddy => "codebuddy",
        CliKind::Opencode => "opencode",
    };
    let record = PromptRecord {
        seq,
        at: crate::state::timestamp(),
        role: invocation.kind.id().to_string(),
        cli: cli.to_string(),
        stage: invocation.stage.clone(),
        template: invocation.template.to_string(),
        chars: invocation.prompt.chars().count(),
        vars: invocation.vars.clone(),
        prompt: invocation.prompt.clone(),
    };
    let line = match serde_json::to_string(&record) {
        Ok(line) => line,
        Err(err) => {
            reporter.warn(&format!("提示词记录序列化失败：{err}"));
            return;
        }
    };
    let result = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{line}"));
    if let Err(err) = result {
        reporter.warn(&format!("提示词记录写入失败（{}）：{err}", path.display()));
    }
}

enum AgentEvent {
    Action(AgentAction),
}

/// 执行一次 agent 调用。`cancel` 收到 `Some(来源)` 时终止进程树并
/// 返回 `cancelled=true`；来源（"user" / "pm"）由调度器在收尾层用于归因，
/// 不再把所有停止都记成「用户手动暂停」。
pub async fn run(
    invocation: AgentInvocation,
    plan: AgentCommandPlan,
    reporter: &Reporter,
    mut cancel: Option<&mut watch::Receiver<Option<String>>>,
) -> Result<AgentRunResult> {
    let started = Instant::now();
    std::fs::create_dir_all(&invocation.log_dir).ok();

    let prompt_path = invocation
        .log_dir
        .join(format!("{}.prompt.md", invocation.stage));
    std::fs::write(&prompt_path, &invocation.prompt)
        .with_context(|| format!("写入提示词存档失败：{}", prompt_path.display()))?;
    append_prompt_record(&invocation, reporter);

    let stdout_log = invocation
        .log_dir
        .join(format!("{}.jsonl", invocation.stage));
    let stderr_log = invocation
        .log_dir
        .join(format!("{}.stderr.log", invocation.stage));

    reporter.info(&format!(
        "启动 {}（{}）",
        invocation.kind.label(),
        command::describe(&plan.resolved, &plan.args)
    ));

    let mut cmd = command::build_command(&plan.resolved, &plan.args);
    cmd.current_dir(&invocation.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn().with_context(|| {
        format!(
            "启动 {} 失败：{}",
            invocation.kind.label(),
            plan.resolved.display()
        )
    })?;

    // 提示词走 stdin，规避命令行长度与引号转义问题。
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = invocation.prompt.clone();
        tokio::spawn(async move {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.flush().await;
            let _ = stdin.shutdown().await;
        });
    }

    let stdout = child.stdout.take().context("获取子进程 stdout 失败")?;
    let stderr = child.stderr.take().context("获取子进程 stderr 失败")?;

    let (tx, mut rx) = mpsc::channel::<AgentEvent>(512);
    let cli = invocation.cli;
    let stdout_log_for_task = stdout_log.clone();
    let tx_for_task = tx.clone();
    let parse_handle =
        tokio::spawn(
            async move { parse_stdout(stdout, stdout_log_for_task, cli, tx_for_task).await },
        );

    let stderr_log_for_task = stderr_log.clone();
    let stderr_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let file = std::fs::File::create(&stderr_log_for_task);
        let mut file = match file {
            Ok(f) => f,
            Err(_) => return,
        };
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    let _ = file.write_all(&buf[..n]);
                }
                Err(_) => break,
            }
        }
        let _ = file.flush();
    });

    drop(tx);

    let pid = child.id();
    let mut cancelled = false;
    let mut cancelled_by: Option<String> = None;

    // 通道里的值是「谁触发的停止」：None = 还没停，Some("user"/"pm") = 停止并带来源。
    // 来源要一路带到 AgentRunResult，供调度器收尾层正确归因。
    let pause_changed = async {
        if let Some(cancel) = cancel.as_mut() {
            loop {
                match cancel.changed().await {
                    // 通道被丢弃（调度器不再监听）不等于停止：原地挂起，别误杀进程。
                    // pending::<()>().await 永不完成，整个 future 就此挂住。
                    Err(_) => std::future::pending::<()>().await,
                    Ok(()) => {
                        if let Some(source) = cancel.borrow().clone() {
                            return Some(source);
                        }
                    }
                }
            }
        } else {
            std::future::pending::<Option<String>>().await
        }
    };
    tokio::pin!(pause_changed);

    loop {
        tokio::select! {
            message = rx.recv() => {
                match message {
                    Some(AgentEvent::Action(action)) => reporter.action_with_detail(
                        invocation.kind.id(),
                        &action.text,
                        action.detail.as_deref(),
                    ),
                    None => break,
                }
            }
            source = &mut pause_changed => {
                cancelled = true;
                cancelled_by = source;
                break;
            }
        }
    }

    let mut abnormal_exit: Option<String> = None;
    let status = if cancelled {
        if let Some(pid) = pid {
            kill_tree(pid).await;
        }
        match tokio::time::timeout(Duration::from_secs(15), child.wait()).await {
            Ok(result) => result.ok(),
            Err(_) => None,
        }
    } else {
        // 正常情况下 stdout 关闭即意味着进程已结束；但若 stdout 被提前关闭
        // （或被子进程持有），不能无限等待，否则整个调度器会卡死。
        match tokio::time::timeout(Duration::from_secs(30), child.wait()).await {
            Ok(result) => result.ok(),
            Err(_) => {
                if let Some(pid) = pid {
                    kill_tree(pid).await;
                }
                let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
                abnormal_exit =
                    Some("输出流已结束但进程未退出，已强制终止（可能是残留子进程）".to_string());
                None
            }
        }
    };

    // 进程退出后，事件流应在很短时间内收尾；给一个上限避免卡死。
    let accumulator = match tokio::time::timeout(Duration::from_secs(20), parse_handle).await {
        Ok(Ok(Ok(acc))) => acc,
        Ok(Ok(Err(err))) => {
            return Err(anyhow::anyhow!("读取事件流失败：{err}"));
        }
        Ok(Err(join_err)) => return Err(anyhow::anyhow!("事件流解析任务异常：{join_err}")),
        Err(_) => RunAccumulator::default(),
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), stderr_handle).await;

    let exit_code = status.and_then(|s| s.code());
    let stderr_tail = read_tail(&stderr_log, 15);
    let mut error = accumulator.error.clone();

    if cancelled {
        // 归因由收尾层（orchestrator）按 cancelled_by 决定，这里只留中性诊断，
        // 不再把所有停止都写成「用户手动暂停」。
        error = Some(match cancelled_by.as_deref() {
            Some("pm") => "PM 通过控制接口停止了执行".to_string(),
            Some("user") => "用户停止了执行".to_string(),
            _ => "执行已被停止".to_string(),
        });
    } else if let Some(reason) = abnormal_exit {
        error = Some(reason);
    } else if error.is_none() {
        match exit_code {
            Some(0) => {}
            Some(code) => {
                let hint = if stderr_tail.is_empty() {
                    String::new()
                } else {
                    format!("；stderr：{}", stderr_tail.join(" / "))
                };
                error = Some(format!("进程退出码 {code}{hint}"));
            }
            None => error = Some("进程被异常终止（无退出码）".to_string()),
        }
    }

    let accumulator = accumulator.finish();
    let duration = started.elapsed();

    Ok(AgentRunResult {
        stage: invocation.stage,
        kind: invocation.kind,
        exit_code,
        cancelled,
        cancelled_by,
        session_id: accumulator.session_id,
        final_text: accumulator.final_text,
        error,
        stdout_log,
        stderr_log,
        duration,
        event_count: accumulator.event_count,
        usage: accumulator.usage,
    })
}

type ParseResult = std::io::Result<RunAccumulator>;

async fn parse_stdout(
    stdout: tokio::process::ChildStdout,
    log_path: PathBuf,
    cli: CliKind,
    tx: mpsc::Sender<AgentEvent>,
) -> ParseResult {
    let mut reader = BufReader::new(stdout);
    let mut file = std::fs::File::create(&log_path)?;
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut acc = RunAccumulator::default();

    loop {
        buf.clear();
        let read = reader.read_until(b'\n', &mut buf).await?;
        if read == 0 {
            break;
        }
        let raw = String::from_utf8_lossy(&buf);
        let line = raw.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            continue;
        }
        let _ = writeln!(file, "{line}");

        match serde_json::from_str::<Value>(line) {
            Ok(value) => {
                let actions = match cli {
                    CliKind::Pi => pi::parse_event(&value, &mut acc),
                    CliKind::Codebuddy => codebuddy::parse_event(&value, &mut acc),
                    CliKind::Opencode => opencode::parse_event(&value, &mut acc),
                };
                for action in actions {
                    if tx.send(AgentEvent::Action(action)).await.is_err() {
                        break;
                    }
                }
            }
            Err(_) => {
                acc.non_json_lines += 1;
                if acc.non_json_lines <= 5 {
                    let snippet = one_line(line, 240);
                    if !snippet.is_empty() {
                        let _ = tx
                            .send(AgentEvent::Action(format!("输出：{snippet}").into()))
                            .await;
                    }
                }
            }
        }
    }

    let _ = file.flush();
    Ok(acc.finish())
}

#[cfg(windows)]
pub(crate) async fn kill_tree(pid: u32) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = tokio::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .await;
}

#[cfg(not(windows))]
pub(crate) async fn kill_tree(pid: u32) {
    let _ = tokio::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

fn read_tail(path: &std::path::Path, count: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<String> = text
        .lines()
        .map(|line| one_line(line, 200))
        .filter(|line| !line.is_empty())
        .collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].to_vec()
}

// ---------- 供各 CLI 解析器复用的工具函数 ----------

pub fn json_str<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(found) = value.get(*key).and_then(|v| v.as_str()) {
            return Some(found);
        }
    }
    None
}

pub fn extract_content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => {
            if text.trim().is_empty() {
                None
            } else {
                Some(text.clone())
            }
        }
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                    out.push_str(text);
                }
            }
            if out.trim().is_empty() {
                None
            } else {
                Some(out)
            }
        }
        _ => None,
    }
}

/// 单个工具参数的保留上限。
///
/// 时间线行在界面上只占一行（CSS 省略号），点开详情弹窗要看完整内容，
/// 所以这里不为「一行能放下」而截断，只挡住畸形超长输入。
const TOOL_INPUT_CHARS: usize = 2_000;

/// 把工具参数压成一行人话。
pub fn summarize_tool_input(input: &Value) -> String {
    match input {
        Value::Null => String::new(),
        Value::String(text) => format!("：{}", one_line(text, TOOL_INPUT_CHARS)),
        Value::Object(map) => {
            let priority = [
                "command",
                "file_path",
                "path",
                "notebook_path",
                "pattern",
                "url",
                "description",
                "query",
                "prompt",
                "glob",
            ];
            let mut parts = Vec::new();
            for key in priority {
                if let Some(text) = map.get(key).and_then(|v| v.as_str()) {
                    let shown = one_line(text, TOOL_INPUT_CHARS);
                    if !shown.is_empty() {
                        parts.push(format!("{key}={shown}"));
                    }
                    if parts.len() >= 2 {
                        break;
                    }
                }
            }
            if parts.is_empty() {
                let keys: Vec<&str> = map.keys().take(3).map(|k| k.as_str()).collect();
                if keys.is_empty() {
                    String::new()
                } else {
                    format!("（{}）", keys.join(","))
                }
            } else {
                format!("（{}）", parts.join("，"))
            }
        }
        _ => String::new(),
    }
}

/// 把一次工具调用压成轨迹上的一行。
///
/// 优先用 `description`：codebuddy 的 Bash / PowerShell 每次都会带一句模型自己
/// 写的人话（「编译 APK」「阅读补丁」），而命令本身动辄上百字符、开头还都是
/// `cd "F:/…" &&`，一行根本看不出这一步在干什么。命令没有丢——完整参数仍在
/// 事件里，由前端的轨迹详情弹窗展示。
///
/// 没有描述时（pi 的工具参数里没有这个字段）退回「工具名 + 参数摘要」的老格式，
/// 两家 CLI 各按各的能力展示，不需要分别配置。
pub fn describe_tool_call(label: &str, input: &Value) -> AgentAction {
    let described = input
        .get("description")
        .and_then(|v| v.as_str())
        .map(|text| one_line(text, TOOL_INPUT_CHARS))
        .filter(|text| !text.is_empty());
    match described {
        Some(text) => match tool_input_detail(input) {
            Some(detail) => AgentAction::with_detail(text, detail),
            None => AgentAction::text(text),
        },
        None => AgentAction::text(format!("{label}{}", summarize_tool_input(input))),
    }
}

/// 详情弹窗里要补看的原始参数：命令最有用，没有命令就看改的是哪个文件。
///
/// 刻意不带上 `description`：它已经在标题里了，再进弹窗就是重复。
pub fn tool_input_detail(input: &Value) -> Option<String> {
    const KEYS: [&str; 8] = [
        "command",
        "file_path",
        "path",
        "notebook_path",
        "url",
        "pattern",
        "query",
        "prompt",
    ];
    let Value::Object(map) = input else {
        return None;
    };
    for key in KEYS {
        if let Some(text) = map.get(key).and_then(|v| v.as_str()) {
            let shown = one_line(text, TOOL_INPUT_CHARS);
            if !shown.is_empty() {
                return Some(shown);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_text_blocks() {
        let content =
            json!([{"type": "text", "text": "hello"}, {"type": "tool_use", "name": "Read"}]);
        assert_eq!(extract_content_text(&content).as_deref(), Some("hello"));
    }

    #[test]
    fn summarizes_tool_input() {
        let input = json!({"file_path": "code/index.html"});
        let summary = summarize_tool_input(&input);
        assert!(summary.contains("code/index.html"));
    }

    /// codebuddy 的 Bash 每次都带 `description`：轨迹行直接用这句人话当标题，
    /// 不再把上百字符的 `cd "…" && …` 摆在最前面。
    #[test]
    fn description_becomes_the_trace_title() {
        let input = json!({
            "command": "cd \"F:/Project/demo\" && grep -n \"STATIC_LIBS\" sdk/GCCE.mk | head -20",
            "description": "查 STATIC_LIBS 在 GCCE 配置里的写法"
        });
        let action = describe_tool_call("运行命令", &input);
        assert_eq!(action.text, "查 STATIC_LIBS 在 GCCE 配置里的写法");
        assert!(
            action
                .detail
                .as_deref()
                .is_some_and(|detail| detail.starts_with("cd \"F:/Project/demo\"")),
            "原始命令要带进详情：{:?}",
            action.detail
        );
    }

    /// pi 的工具参数里没有 `description`：原样退回「工具名 + 参数摘要」，
    /// 不能因为拿不到描述就让这一行变空。空白描述同样按缺失处理。
    #[test]
    fn falls_back_when_description_is_missing() {
        let input = json!({ "command": "cargo test" });
        let action = describe_tool_call("调用 bash", &input);
        assert_eq!(action.text, "调用 bash（command=cargo test）");
        assert!(
            action.detail.is_none(),
            "老格式里参数已经在行内，详情不重复"
        );

        let blank = json!({ "command": "ls", "description": "   " });
        assert!(
            describe_tool_call("运行命令", &blank)
                .text
                .starts_with("运行命令（command=ls"),
            "空白描述应当退回老格式"
        );
    }

    /// 长命令不能被截断，否则轨迹详情弹窗里看到的还是半截。
    #[test]
    fn keeps_long_command_intact() {
        let command = format!(
            "cd F:/Project/demo && curl -s -o /dev/null -w '%{{http_code}}' {}",
            "x".repeat(300)
        );
        let summary = summarize_tool_input(&json!({ "command": command }));
        assert!(summary.contains(&command), "命令被截断：{summary}");
    }

    /// CLI 额度超限（429）时 `result` 字段为空，真实原因在
    /// `errors` / `errors_info[].details`，必须提取出来而不是只报
    /// 通用的 error_during_execution。
    #[test]
    fn extracts_quota_error_from_result_event() {
        let event = json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "session_id": "s1",
            "result": "",
            "errors": ["429 您的使用量已超出频率限制，将在 2026-11-15 11:05:26 UTC+8 重置"],
            "errors_info": [{
                "status": 429,
                "code": 6004,
                "category": "quota",
                "details": "429 您的使用量已超出频率限制，将在 2026-11-15 11:05:26 UTC+8 重置"
            }]
        });
        let mut acc = RunAccumulator::default();
        let actions = crate::agent::codebuddy::parse_event(&event, &mut acc);
        let error = acc.error.expect("应解析出错误信息");
        assert!(error.contains("429"), "错误详情应包含真实原因：{error}");
        assert!(
            error.contains("频率限制"),
            "错误详情应包含真实原因：{error}"
        );
        assert!(!actions.is_empty(), "result 事件应产生动作摘要");
    }

    /// 没有 errors/errors_info 时仍要退回 result 文本，再退回 subtype。
    #[test]
    fn falls_back_to_result_text_then_subtype() {
        let mut acc = RunAccumulator::default();
        let event = json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "result": "模型返回了无效内容"
        });
        crate::agent::codebuddy::parse_event(&event, &mut acc);
        assert!(
            acc.error
                .as_deref()
                .unwrap_or_default()
                .contains("模型返回了无效内容"),
            "应退回到 result 文本：{:?}",
            acc.error
        );

        let mut acc = RunAccumulator::default();
        let event = json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true
        });
        crate::agent::codebuddy::parse_event(&event, &mut acc);
        assert_eq!(
            acc.error.as_deref(),
            Some("开发执行失败：error_during_execution")
        );
    }
}
