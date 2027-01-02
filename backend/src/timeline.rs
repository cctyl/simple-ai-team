//! 可观测性：控制台进度 + 中文时间线（logs/timeline.md）+ 调度器日志（logs/scheduler.log）。

use anyhow::{Context, Result};
use chrono::Local;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// 推给 Web 前端的结构化时间线事件。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    pub task_id: String,
    /// 本地时间戳：事件为 `YYYY-MM-DD HH:MM:SS`（与 `chat.jsonl` 同格式，前端可跨天排序），
    /// 从时间线解析出的阶段标题没有时刻，固定为 `—`（由前端沿用上一条事件的时刻）。
    pub at: String,
    /// stage / info / warn / error / action（仅旧时间线兼容）/ chat / sync / event
    pub kind: String,
    pub agent: Option<String>,
    pub text: String,
    /// 该事件在 `timeline.md` 里的绝对序号（从 0 起）。
    ///
    /// 只有真正落进时间线的框架事件（阶段/信息/警告/错误）才有：`sync`、`chat`
    /// 这类纯信号没有序号。前端据此把它们排除在轨迹条数之外，也用它定位分页窗口。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// 弹窗里补看的完整内容（旧时间线里工具调用的原始命令）。
    ///
    /// 行内只留一句人话标题，长命令放这里：混进 `text` 就会被撑满、把标题挤没，
    /// 直接丢掉又会让排查失败的现场没了依据。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl TimelineEvent {
    /// 是否框架事件：阶段标题与调度器信息/警告/错误（含带角色归属的 `调度器@dev`）。
    ///
    /// 角色动作（旧时间线里的 `[pm]` / `[dev]` / `[test]` 行）不算：那是旧时间线的
    /// 「角色过程」，角色过程只以 ACP transcript 为准，`/activity`、`recent_timeline`、
    /// `event_count` 一律只认框架事件，保证 SSE 序号与分页下标仍对得上旧时间线。
    pub fn is_framework_event(&self) -> bool {
        matches!(self.kind.as_str(), "stage" | "info" | "warn" | "error")
    }
}

/// 详情在两处格式里的分隔标记：旧时间线角色动作行尾、解析时按最后一个切分。
///
/// 角色动作已不再写入时间线，这里只用于兼容旧 `timeline.md` 的解析。
/// 用成对的书名括号而不是 `|`、`;` 之类：命令里本来就带引号、括号和竖线，
/// 挑一个不可能出现在命令行里的符号，才不会把命令切坏。
const DETAIL_OPEN: &str = " ⟪";
const DETAIL_CLOSE: &str = "⟫";

/// 把「标题 ⟪详情⟫」拆成两段；没有尾部标记就原样返回。
fn split_detail(body: &str) -> (&str, Option<&str>) {
    let Some(start) = body.rfind(DETAIL_OPEN) else {
        return (body, None);
    };
    let Some(detail) = body[start + DETAIL_OPEN.len()..].strip_suffix(DETAIL_CLOSE) else {
        return (body, None);
    };
    (body[..start].trim_end(), Some(detail.trim()))
}

/// 严格解析事件行前缀 `- YYYY-MM-DD HH:MM:SS `，返回 `(YYYY-MM-DD HH:MM:SS, 正文)`。
///
/// 只接受零填充的 ASCII 数字、固定分隔符与合法日期时间；先按字节校验形状再切片，
/// 时间戳区间全是 ASCII，切点必然落在字符边界上。旧时间线里多行思考详情的续行
/// （以 `- ` 开头的中文/英文列表项、普通正文行等）与空行都不会匹配，更不会 panic。
///
/// 必须保留日期：同一会话可能跨午夜（例如 20:46 创建、次日 05:20 交付），前端把
/// 聊天记录与时间线合并成一条流时要按完整时间排序；只给时刻会让次日凌晨的消息排到
/// 前一天晚上之前。
fn parse_event_prefix(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("- ")?;
    let bytes = rest.as_bytes();
    // 至少要有 `YYYY-MM-DD HH:MM:SS `（20 字节）加非空正文。
    if bytes.len() <= 20 {
        return None;
    }
    let digits = |start: usize, end: usize| {
        bytes
            .get(start..end)
            .is_some_and(|part| part.iter().all(u8::is_ascii_digit))
    };
    let shape_ok = bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b' '
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b' ';
    if !shape_ok
        || !digits(0, 4)
        || !digits(5, 7)
        || !digits(8, 10)
        || !digits(11, 13)
        || !digits(14, 16)
        || !digits(17, 19)
    {
        return None;
    }
    // 形状已经保证 0..19 全是 ASCII，再交给 chrono 校验真实日期时间。
    if chrono::NaiveDateTime::parse_from_str(&rest[..19], "%Y-%m-%d %H:%M:%S").is_err() {
        return None;
    }
    let body = &rest[20..];
    if body.trim().is_empty() {
        return None;
    }
    Some((&rest[..19], body))
}

/// 解析 `timeline.md` 的一行，返回 `None` 表示这行不是事件。
///
/// 与写入端一一对应：`## 标题` 是 stage，`- YYYY-MM-DD HH:MM:SS [标签] 正文`
/// 是其余事件；文件头、空行、多行详情的续行（含以 `- ` 开头的中文/英文列表项）
/// 都返回 `None`。旧时间线里的角色动作行仍按 `action` 解析出来，由读取侧用
/// [`TimelineEvent::is_framework_event`] 过滤，保证旧数据不报错也不串进轨迹。
/// 序号计数与 Web 分页都依赖这条对应关系，改写入格式时必须同步改这里。
pub fn parse_line(line: &str, task_id: &str) -> Option<TimelineEvent> {
    let line = line.trim_end();
    if let Some(title) = line.strip_prefix("## ") {
        if title.trim().is_empty() {
            return None;
        }
        return Some(TimelineEvent {
            task_id: task_id.to_string(),
            at: "—".to_string(),
            kind: "stage".to_string(),
            agent: None,
            text: title.to_string(),
            seq: None,
            detail: None,
        });
    }
    let (at, body) = parse_event_prefix(line)?;
    let (tag, body) = match body.strip_prefix('[').and_then(|s| s.split_once("] ")) {
        Some((tag, text)) => (tag, text),
        None => ("调度器", body),
    };
    // `调度器@dev` 这类带角色归属的调度器行：kind 与无归属行一致（仍是框架事件），
    // `agent` 记录事件涉及的角色（pm/dev/test），读取侧按角色过滤下发窗口。
    let (kind, agent) = match tag.split_once('@') {
        Some(("调度器", agent)) => ("info", Some(agent.to_string())),
        Some(("警告", agent)) => ("warn", Some(agent.to_string())),
        Some(("错误", agent)) => ("error", Some(agent.to_string())),
        _ => match tag {
            "调度器" => ("info", None),
            "警告" => ("warn", None),
            "错误" => ("error", None),
            other => ("action", Some(other.to_string())),
        },
    };
    let (text, detail) = split_detail(body);
    Some(TimelineEvent {
        task_id: task_id.to_string(),
        at: at.to_string(),
        kind: kind.to_string(),
        agent,
        text: text.to_string(),
        seq: None,
        detail: detail.map(str::to_string),
    })
}

/// `timeline.md` 里的**框架事件**条数（阶段/信息/警告/错误）。
///
/// 角色动作行（旧时间线遗留）、多行详情续行、空行与文件头都不算。这个数同时
/// 用作 SSE 序号基数与 `/activity` 的绝对下标坐标系，两边都只数框架事件。
pub fn event_count(path: &Path) -> u64 {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    text.lines()
        .filter(|line| parse_line(line, "").is_some_and(|event| event.is_framework_event()))
        .count() as u64
}

/// 进程内事件总线：SSE 实时推送 + 最近事件回放。
pub struct EventBus {
    tx: broadcast::Sender<TimelineEvent>,
    ring: Mutex<VecDeque<TimelineEvent>>,
    /// 每个任务的时间线序号发号器。
    ///
    /// 必须由总线持有而不是各个 reporter 自己数：同一会话的「后台长任务」与
    /// 「PM 聊天」可能同时在跑，各数各的会发出重复序号，前端就会把后一条当成
    /// 回放丢掉（轨迹少一行、总数也对不上）。
    seq: Mutex<HashMap<String, Arc<AtomicU64>>>,
}

impl EventBus {
    pub fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(1024);
        Arc::new(Self {
            tx,
            ring: Mutex::new(VecDeque::new()),
            seq: Mutex::new(HashMap::new()),
        })
    }

    /// 取某个任务的下一个时间线序号。
    ///
    /// `base` 只在首次登记时生效（磁盘上已有的事件数）；之后同一个任务的
    /// 所有 reporter 共用同一个发号器。
    pub fn next_timeline_seq(&self, task_id: &str, base: u64) -> u64 {
        let counter = {
            let Ok(mut map) = self.seq.lock() else {
                return base;
            };
            map.entry(task_id.to_string())
                .or_insert_with(|| Arc::new(AtomicU64::new(base)))
                .clone()
        };
        counter.fetch_add(1, Ordering::Relaxed)
    }

    pub fn publish(&self, event: TimelineEvent) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.push_back(event.clone());
            while ring.len() > 800 {
                ring.pop_front();
            }
        }
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TimelineEvent> {
        self.tx.subscribe()
    }

    /// 取某个任务最近的若干条事件，用于新连接的初始回放。
    pub fn recent(&self, task_id: &str, limit: usize) -> Vec<TimelineEvent> {
        let Ok(ring) = self.ring.lock() else {
            return Vec::new();
        };
        let mut items: Vec<TimelineEvent> = ring
            .iter()
            .filter(|event| event.task_id == task_id)
            .cloned()
            .collect();
        if items.len() > limit {
            items = items.split_off(items.len() - limit);
        }
        items
    }
}

pub struct Reporter {
    timeline: Mutex<Option<BufWriter<File>>>,
    scheduler: Mutex<Option<BufWriter<File>>>,
    console: bool,
    bus: Option<Arc<EventBus>>,
    task_id: Option<String>,
    /// 建立 reporter 时磁盘上已有的框架事件数：只在首次登记发号器时用作起点，
    /// 保证 SSE 里的 `seq` 与 `/activity` 分页的偏移量是同一个坐标系。
    seq_base: u64,
}

impl Reporter {
    /// 在任务日志目录下建立时间线文件。
    pub fn new(logs_dir: &Path) -> Result<Arc<Self>> {
        Self::build(logs_dir, None, None)
    }

    /// 带事件总线的 reporter：时间线同时推给 Web。
    pub fn with_bus(logs_dir: &Path, task_id: &str, bus: Arc<EventBus>) -> Result<Arc<Self>> {
        Self::build(logs_dir, Some(task_id.to_string()), Some(bus))
    }

    fn build(
        logs_dir: &Path,
        task_id: Option<String>,
        bus: Option<Arc<EventBus>>,
    ) -> Result<Arc<Self>> {
        std::fs::create_dir_all(logs_dir)
            .with_context(|| format!("创建日志目录失败：{}", logs_dir.display()))?;
        let timeline_path = logs_dir.join("timeline.md");
        let scheduler_path = logs_dir.join("scheduler.log");
        let fresh = !timeline_path.exists();
        // 序号必须接着磁盘上已有的框架事件数走：同一会话会反复新建 reporter
        // （每一轮聊天 / 每个阶段一个），从 0 重来会让 SSE 的 seq 与分页偏移错位。
        let seq_base = event_count(&timeline_path);
        let timeline = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&timeline_path)
            .with_context(|| "打开 timeline.md 失败")?;
        let scheduler = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&scheduler_path)
            .with_context(|| "打开 scheduler.log 失败")?;

        let reporter = Reporter {
            timeline: Mutex::new(Some(BufWriter::new(timeline))),
            scheduler: Mutex::new(Some(BufWriter::new(scheduler))),
            console: true,
            bus,
            task_id,
            seq_base,
        };
        if fresh {
            reporter.write_files("# 任务时间线\n\n", "=== 调度器日志 ===\n");
        }
        Ok(Arc::new(reporter))
    }

    /// 不写文件的控制台输出（doctor 等场景）。
    pub fn console_only() -> Arc<Self> {
        Arc::new(Reporter {
            timeline: Mutex::new(None),
            scheduler: Mutex::new(None),
            console: true,
            bus: None,
            task_id: None,
            seq_base: 0,
        })
    }

    fn emit(&self, kind: &str, agent: Option<&str>, text: &str, detail: Option<&str>) {
        let (Some(bus), Some(task_id)) = (&self.bus, &self.task_id) else {
            return;
        };
        bus.publish(TimelineEvent {
            task_id: task_id.clone(),
            at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind: kind.to_string(),
            agent: agent.map(str::to_string),
            text: text.to_string(),
            seq: Some(bus.next_timeline_seq(task_id, self.seq_base)),
            detail: detail.map(str::to_string),
        });
    }

    fn write_files(&self, markdown: &str, plain: &str) {
        if let Ok(mut guard) = self.timeline.lock() {
            if let Some(writer) = guard.as_mut() {
                let _ = writer.write_all(markdown.as_bytes());
                let _ = writer.flush();
            }
        }
        if let Ok(mut guard) = self.scheduler.lock() {
            if let Some(writer) = guard.as_mut() {
                let _ = writer.write_all(plain.as_bytes());
                let _ = writer.flush();
            }
        }
    }

    fn console_line(&self, text: &str) {
        if self.console {
            println!("{text}");
            let _ = std::io::stdout().flush();
        }
    }

    fn record(&self, markdown: &str, plain: &str) {
        self.write_files(markdown, plain);
    }

    /// 阶段大标题。
    pub fn stage(&self, title: &str) {
        let line = format!("\n━━━━━━ {title} ━━━━━━");
        self.console_line(&line);
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.record(
            &format!("\n## {title}\n\n"),
            &format!("\n[{now}] {title}\n"),
        );
        self.emit("stage", None, title, None);
    }

    /// 调度器的一般信息。
    pub fn info(&self, msg: &str) {
        self.log_kind("info", "[调度器]", None, msg);
    }

    /// 角色归属的信息：只与某一个角色（pm/dev/test）相关的编排动作。
    ///
    /// 落盘为 `[调度器@dev]`，读取侧解析出 `agent`；`/turns` 只把它下发到
    /// 该角色的窗口，别的角色窗口不再被「PM 检查结论」这类事件刷屏。
    pub fn info_agent(&self, agent: &str, msg: &str) {
        self.log_kind("info", &format!("[调度器@{agent}]"), Some(agent), msg);
    }

    pub fn warn(&self, msg: &str) {
        self.log_kind("warn", "[警告]", None, msg);
    }

    pub fn warn_agent(&self, agent: &str, msg: &str) {
        self.log_kind("warn", &format!("[警告@{agent}]"), Some(agent), msg);
    }

    pub fn error(&self, msg: &str) {
        self.log_kind("error", "[错误]", None, msg);
    }

    pub fn error_agent(&self, agent: &str, msg: &str) {
        self.log_kind("error", &format!("[错误@{agent}]"), Some(agent), msg);
    }

    /// 写一行调度器事件：`tag` 是 `[调度器]` / `[调度器@dev]` 这类前缀。
    fn log_kind(&self, kind: &str, tag: &str, agent: Option<&str>, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("{tag} {msg}"));
        self.record(
            &format!("- {now} {tag} {msg}\n"),
            &format!("[{now}] {tag} {msg}\n"),
        );
        self.emit(kind, agent, msg, None);
    }

    // 角色（PM/开发/测试）的思考与工具调用不再写 timeline.md：角色过程只以
    // ACP transcript（sessions/<role>.jsonl）为准。时间线保留阶段标题与调度器
    // 信息/警告/错误这些框架事件；只与单个角色相关的编排动作由调度器用
    // `[调度器@dev]` 落盘带归属，`/turns` 按角色过滤下发。旧时间线里遗留的
    // [pm]/[dev]/[test] 动作行由读取侧过滤（见 [`TimelineEvent::is_framework_event`]），
    // 解析仍兼容。

    /// 对话文件（`chat.jsonl`）刚被追加了一条消息。
    ///
    /// 只推事件总线，**不写 timeline.md**：聊天记录本身不是「行为流水」，
    /// 混进去会让轨迹面板凭空多出一堆重复行。
    ///
    /// 存在的理由：`chat::append` 是纯文件写入，写完没有任何副作用。后台阶段
    /// （交付汇报、检查报告、系统事件）追加消息时状态往往已经不再变化，前端
    /// 既等不到状态迁移、也没有 `chatRunning` 可轮询，那条消息就会一直躺在
    /// 磁盘上不显示，直到用户下次发消息才被顺带读出来。这里补的就是这条
    /// 「写对话必广播」的通道。
    pub fn chat_changed(&self) {
        let (Some(bus), Some(task_id)) = (&self.bus, &self.task_id) else {
            return;
        };
        bus.publish(TimelineEvent {
            task_id: task_id.clone(),
            at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            kind: "sync".to_string(),
            agent: None,
            text: "对话已更新".to_string(),
            seq: None,
            detail: None,
        });
    }
}

/// 读取文件尾部若干行，用于展示时间线。
pub fn tail_lines(path: &Path, count: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(count);
    lines[start..].iter().map(|line| line.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ai-team-timeline-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 回归：后台阶段（交付汇报）追加聊天记录后必须广播一条 `sync`，
    /// 否则前端没有任何理由重读 chat.jsonl，消息会被压住直到用户下次发言。
    ///
    /// 同时钉住两个约束：`sync` 不写 timeline.md（否则轨迹面板凭空多一行），
    /// 且没有总线时静默返回（doctor 等场景不该 panic）。
    #[test]
    fn chat_changed_broadcasts_sync_without_touching_timeline() {
        let dir = temp_dir("sync");
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reporter = Reporter::with_bus(&dir, "task-1", bus.clone()).unwrap();

        reporter.chat_changed();

        let event = rx.try_recv().expect("必须收到一条事件");
        assert_eq!(event.kind, "sync");
        assert_eq!(event.task_id, "task-1");
        assert!(event.agent.is_none(), "sync 不属于某个 agent");

        let timeline = std::fs::read_to_string(dir.join("timeline.md")).unwrap();
        assert!(
            !timeline.contains("对话已更新"),
            "sync 不该写进 timeline.md，实际内容：{timeline}"
        );

        // 没有总线（如 doctor 的 console-only reporter）时不能 panic。
        Reporter::console_only().chat_changed();

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 合法事件行的输出形状：`at` 保留完整日期时间（跨天排序用），stage 的 `at` 为 `—`。
    #[test]
    fn parses_framework_events_with_stable_shape() {
        let stage = parse_line("## 阶段 2/3：开发实现", "task-1").expect("阶段标题应解析");
        assert_eq!(stage.at, "—");
        assert_eq!(stage.kind, "stage");
        assert!(stage.agent.is_none());
        assert_eq!(stage.text, "阶段 2/3：开发实现");
        assert!(stage.is_framework_event());

        let info = parse_line(
            "- 2026-12-18 12:30:11 [调度器] 派工单已写入：assign/ASSIGN.md",
            "task-1",
        )
        .expect("信息行应解析");
        assert_eq!(info.at, "2026-12-18 12:30:11");
        assert_eq!(info.kind, "info");
        assert!(info.agent.is_none());
        assert_eq!(info.text, "派工单已写入：assign/ASSIGN.md");
        assert!(info.detail.is_none());
        assert!(info.is_framework_event());

        let warn = parse_line("- 2026-12-18 12:30:12 [警告] 模型不在可选列表", "task-1")
            .expect("警告行应解析");
        assert_eq!(warn.at, "2026-12-18 12:30:12");
        assert_eq!(warn.kind, "warn");
        assert!(warn.agent.is_none());
        assert!(warn.is_framework_event());

        let err = parse_line(
            "- 2026-12-18 12:30:13 [错误] ACP agent 连接已关闭",
            "task-1",
        )
        .expect("错误行应解析");
        assert_eq!(err.kind, "error");
        assert!(err.is_framework_event());

        // 文件头、空行、畸形前缀、非法时间都不是事件。
        assert!(parse_line("# 任务时间线", "task-1").is_none());
        assert!(parse_line("", "task-1").is_none());
        assert!(parse_line("- 2026-12-18 12:30:14", "task-1").is_none());
        assert!(parse_line("- 2026-12-18 12:30:14 ", "task-1").is_none());
        assert!(parse_line("- 2026-12-18 12:30:14[调度器] 缺空格", "task-1").is_none());
        assert!(parse_line("- 2026-13-40 25:61:61 [调度器] 非法时间", "task-1").is_none());
        assert!(parse_line("- ２０２６-12-18 12:30:14 [调度器] 全角数字", "task-1").is_none());
    }

    /// 回归：跨午夜的会话必须保留日期，否则前端按时刻合并时会把次日 05:20 排到
    /// 前一天 21:20 之前，底部停在旧消息、PM 交付汇报被埋进中间。
    #[test]
    fn event_timestamps_keep_date_for_cross_midnight_ordering() {
        let evening = parse_line("- 2026-12-19 21:20:00 [调度器] 开发开始实现", "task-1")
            .expect("晚间事件应解析");
        let after_midnight = parse_line("- 2026-12-20 05:20:36 [调度器] 交付摘要", "task-1")
            .expect("次日凌晨事件应解析");
        assert_eq!(evening.at, "2026-12-19 21:20:00");
        assert_eq!(after_midnight.at, "2026-12-20 05:20:36");
        assert!(
            evening.at < after_midnight.at,
            "跨天必须按完整日期时间排序，而不是只比时刻"
        );
    }

    /// 角色归属行（`[调度器@dev]`）：kind 与无归属行一致（仍是框架事件、占用同一
    /// 序号坐标系），`agent` 记录事件涉及的角色，供 `/turns` 按角色过滤下发。
    /// 旧时间线的角色动作行（kind=action）仍不算框架事件。
    #[test]
    fn parses_role_attributed_scheduler_lines() {
        let info = parse_line(
            "- 2026-12-31 14:33:01 [调度器@pm] PM 检查结论：通过",
            "task-1",
        )
        .expect("归属信息行应解析");
        assert_eq!(info.kind, "info");
        assert_eq!(info.agent.as_deref(), Some("pm"));
        assert_eq!(info.text, "PM 检查结论：通过");
        assert!(info.is_framework_event(), "归属行仍占框架事件坐标系");

        let warn = parse_line(
            "- 2026-12-31 14:33:02 [警告@dev] 启动开发 agent 失败",
            "task-1",
        )
        .expect("归属警告行应解析");
        assert_eq!(warn.kind, "warn");
        assert_eq!(warn.agent.as_deref(), Some("dev"));
        assert!(warn.is_framework_event());

        let error = parse_line("- 2026-12-31 14:33:03 [错误@test] 测试会话已崩溃", "task-1")
            .expect("归属错误行应解析");
        assert_eq!(error.kind, "error");
        assert_eq!(error.agent.as_deref(), Some("test"));
        assert!(error.is_framework_event());

        // 旧时间线的角色动作行：kind=action，不算框架事件（不进角色窗口坐标）。
        let action = parse_line("- 2026-12-31 14:33:04 [dev] 旧时间线动作行", "task-1")
            .expect("旧动作行应解析");
        assert_eq!(action.kind, "action");
        assert!(!action.is_framework_event());
    }

    /// 角色归属的落盘形状：写出的 markdown 行带 `@` 标签，控制台与 scheduler.log
    /// 同步留痕，总线事件带 agent。
    #[test]
    fn writes_role_attributed_lines_consistently() {
        let dir = temp_dir("agent-tag");
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reporter = Reporter::with_bus(&dir, "task-1", bus.clone()).unwrap();

        reporter.info_agent("pm", "PM 检查用时 206 秒");
        reporter.warn_agent("dev", "开发会话恢复失败");
        reporter.error_agent("test", "测试执行失败（额度/配额耗尽）");

        let e1 = rx.try_recv().expect("应收到第一条事件");
        assert_eq!(e1.agent.as_deref(), Some("pm"));
        assert_eq!(e1.kind, "info");
        let e2 = rx.try_recv().expect("应收到第二条事件");
        assert_eq!(e2.agent.as_deref(), Some("dev"));
        assert_eq!(e2.kind, "warn");
        let e3 = rx.try_recv().expect("应收到第三条事件");
        assert_eq!(e3.agent.as_deref(), Some("test"));
        assert_eq!(e3.kind, "error");

        let timeline = std::fs::read_to_string(dir.join("timeline.md")).unwrap();
        assert!(timeline.contains("[调度器@pm] PM 检查用时 206 秒"));
        assert!(timeline.contains("[警告@dev] 开发会话恢复失败"));
        assert!(timeline.contains("[错误@test] 测试执行失败（额度/配额耗尽）"));
        assert!(
            parse_line(
                "- 2026-12-31 14:33:03 [错误@test] 测试执行失败（额度/配额耗尽）",
                "task-1"
            )
            .is_some_and(|e| e.kind == "error" && e.agent.as_deref() == Some("test"))
        );
        let scheduler = std::fs::read_to_string(dir.join("scheduler.log")).unwrap();
        assert!(scheduler.contains("[调度器@pm]"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 实时 SSE 事件与 `/activity` 历史事件必须同一格式：都带完整日期，前端才能把
    /// 实时追加的新消息和重读出来的旧消息排进同一个跨天时间轴。
    #[test]
    fn live_events_use_full_date_timestamps() {
        let dir = temp_dir("live-at");
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reporter = Reporter::with_bus(&dir, "task-1", bus.clone()).unwrap();
        reporter.info("实时信息");
        let live = rx.try_recv().expect("必须收到实时事件");
        assert_eq!(live.at.len(), 19, "实时事件应带完整日期：{}", live.at);
        assert_eq!(&live.at[4..5], "-", "日期部分应为 YYYY-MM-DD：{}", live.at);
        assert_eq!(&live.at[10..11], " ", "日期与时刻之间应有空格：{}", live.at);

        // 写进文件再读回来，时刻必须与实时事件一致（只是阶段标题保持 `—`）。
        let raw = std::fs::read_to_string(dir.join("timeline.md")).unwrap();
        let line = raw
            .lines()
            .find(|line| line.contains("实时信息"))
            .expect("信息应已写入 timeline.md");
        let parsed = parse_line(line, "task-1").expect("刚写入的事件应能读回");
        assert_eq!(parsed.at, live.at);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 旧时间线里的角色动作行仍可解析（供兼容），但不属于框架事件；行尾详情照旧拆回。
    #[test]
    fn legacy_role_actions_parse_but_are_not_framework_events() {
        let command = "cd \"F:/Project/demo\" && grep -n \"(x|y)\" sdk/GCCE.mk | head -20";
        let line = format!(
            "- 2026-12-18 12:30:11 [dev] 查 GCCE 配置 {DETAIL_OPEN}{command}{DETAIL_CLOSE}"
        );
        let event = parse_line(&line, "task-2").expect("旧动作行应能解析");
        assert_eq!(event.at, "2026-12-18 12:30:11");
        assert_eq!(event.kind, "action");
        assert_eq!(event.agent.as_deref(), Some("dev"));
        assert!(!event.is_framework_event());
        assert_eq!(event.text, "查 GCCE 配置");
        assert_eq!(event.detail.as_deref(), Some(command));

        let plain = parse_line(
            "- 2026-12-18 12:30:12 [pm] 调用工具：读取 README.md",
            "task-2",
        )
        .expect("旧动作行应能解析");
        assert_eq!(plain.kind, "action");
        assert_eq!(plain.agent.as_deref(), Some("pm"));
        assert!(plain.detail.is_none(), "没有详情的事件不能凭空多出一块");
        assert!(!plain.is_framework_event());
    }

    /// 回归：旧时间线把 PM 思考（多行）写进 `timeline.md`，续行里有以 `- ` 开头的
    /// 中文/英文列表项。旧解析器按字节硬切 `rest[11..19]`，遇到多字节字符直接 panic。
    /// 现在这些续行一律返回 `None`，任何一行都不能 panic，也不能被算成事件。
    #[test]
    fn bullets_and_multiline_details_never_parse_as_events() {
        let lines = [
            // 这一行长度远超 20 字节，且第 11 字节落在汉字中间：旧代码会 panic。
            "- 中文列表项：这就是多行思考详情里的第一条要点，长度远超二十字节",
            "- English list item that is long enough to trigger old slicing logic",
            "Key facts:",
            "Let me write it.⟫",
            "  - 缩进的中文列表项：同样不能被当成事件",
            "- ２０２６-12-18 12:30:14 [调度器] 全角数字时间戳",
        ];
        for line in lines {
            assert!(
                parse_line(line, "task-1").is_none(),
                "续行/列表项不应被解析成事件：{line}"
            );
        }
    }

    /// 多行详情：首行仍是旧角色动作（能解析出来但不属于框架事件），后续续行一律
    /// `None`；详情结束后的下一条框架事件仍能正常解析。
    #[test]
    fn multiline_action_detail_continuations_are_not_events() {
        let raw = "\
- 2026-12-18 12:30:11 [pm] 思考过程 ⟪Let me read the delivery-related files.
Let me check README for run instructions and confirm.

Key facts:
- Deliverable: GET /api/version public endpoint returning {\"version\":\"1.0.0\"}, README API table row
- 中文列表项：多行思考详情里的第一条要点，长度远超二十字节
- English list item that is long enough to trigger old slicing logic
Let me write it.⟫
- 2026-12-18 12:35:45 [调度器] PM 上下文已压缩：Compaction completed.
";
        let lines: Vec<&str> = raw.lines().collect();
        let parsed: Vec<Option<TimelineEvent>> = lines
            .iter()
            .map(|line| parse_line(line, "task-1"))
            .collect();
        let first = parsed[0]
            .as_ref()
            .expect("首行是带时间戳的旧角色动作，仍可解析");
        assert_eq!(first.kind, "action");
        assert_eq!(first.agent.as_deref(), Some("pm"));
        assert!(!first.is_framework_event());
        for (offset, event) in parsed[1..8].iter().enumerate() {
            let line_no = offset + 2;
            assert!(
                event.is_none(),
                "第 {line_no} 行是多行详情续行，不应被解析成事件：{}",
                lines[offset + 1]
            );
        }
        let last = parsed[8]
            .as_ref()
            .expect("详情结束后的下一条框架事件应正常解析");
        assert_eq!(last.kind, "info");
        assert_eq!(last.at, "2026-12-18 12:35:45");
        assert!(last.is_framework_event());
    }

    /// `event_count` 只数框架事件：SSE 的 `seq_base` 与 `/activity` 的 `total`/`offset`
    /// 必须同一坐标系，旧时间线里的角色动作行和多行续行不能把序号顶歪。
    #[test]
    fn event_count_counts_only_framework_events() {
        let dir = temp_dir("count");
        let path = dir.join("timeline.md");
        let raw = "\
# 任务时间线

- 2026-12-18 12:00:00 [调度器] 会话已创建

## 阶段 2/3：开发实现

- 2026-12-18 12:00:01 [警告] 模型不在可选列表
- 2026-12-18 12:00:02 [错误] ACP agent 连接已关闭
- 2026-12-18 12:00:03 [pm] 思考过程 ⟪Let me think.
- 中文列表项：多行思考详情里的第一条要点，长度远超二十字节
- English list item that is long enough to trigger old slicing logic
Let me write it.⟫
- 2026-12-18 12:00:04 [dev] 调用工具：读取 README.md
- 2026-12-18 12:00:05 [调度器] 开发会话 ID 已记录：dev-1
";
        std::fs::write(&path, raw).unwrap();
        // 框架事件：创建信息、阶段标题、警告、错误、开发会话 ID = 5 条。
        assert_eq!(event_count(&path), 5);
        let framework: Vec<TimelineEvent> = raw
            .lines()
            .filter_map(|line| parse_line(line, "task-7"))
            .filter(TimelineEvent::is_framework_event)
            .collect();
        assert_eq!(framework.len(), 5);
        assert_eq!(
            framework
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["info", "stage", "warn", "error", "info"]
        );
        assert!(framework.iter().all(|event| event.agent.is_none()));

        // 只有角色动作行、没有框架事件时计数为 0，旧动作行不能顶出序号。
        let action_only = dir.join("actions.md");
        std::fs::write(
            &action_only,
            "- 2026-12-18 12:00:03 [dev] 调用工具：读取 README.md\n",
        )
        .unwrap();
        assert_eq!(event_count(&action_only), 0);
        // 文件不存在时按 0 处理。
        assert_eq!(event_count(&dir.join("missing.md")), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 回归：轨迹条数必须能对上「SSE 事件的 seq」与「/activity 的绝对下标」。
    ///
    /// 同一会话会反复新建 reporter（每轮聊天、每个阶段各一个），序号必须接着
    /// 磁盘上已有的**框架事件**数继续；旧时间线里的角色动作行与多行续行不能
    /// 参与计数，否则新事件的 seq 会比 `/activity` 的下标多出一截。
    #[test]
    fn timeline_seq_continues_from_file_and_counts_events() {
        let dir = temp_dir("seq");
        let path = dir.join("timeline.md");
        // 预置一份旧时间线：两条框架事件 + 一条带多行详情的角色动作。
        std::fs::write(
            &path,
            "\
# 任务时间线

- 2026-12-18 12:00:00 [调度器] 旧信息
- 2026-12-18 12:00:01 [pm] 思考过程 ⟪第一行
- 中文列表项：多行思考详情里的第一条要点，长度远超二十字节
- English list item that is long enough to trigger old slicing logic
⟫
- 2026-12-18 12:00:02 [警告] 旧警告
",
        )
        .unwrap();
        assert_eq!(event_count(&path), 2, "旧时间线只数框架事件");

        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reporter = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        reporter.stage("阶段一");
        reporter.info("一条信息");
        // 已有 2 条框架事件：新事件从 2 开始，和 /activity 的绝对下标一致。
        let seqs: Vec<Option<u64>> = (0..2).map(|_| rx.try_recv().unwrap().seq).collect();
        assert_eq!(seqs, vec![Some(2), Some(3)]);
        assert_eq!(event_count(&path), 4);

        // 新 reporter 接着文件里的框架事件数继续，不能从 0 重来，也不能把旧动作行算进去。
        let second = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        second.info("第二轮");
        assert_eq!(rx.try_recv().unwrap().seq, Some(4));
        assert_eq!(event_count(&path), 5);

        // 并发场景：后台长任务与 PM 聊天各持一个 reporter，发号器挂在总线上，
        // 两条流交错写入也不能发出重复序号（否则前端会把后一条当回放丢掉）。
        let chat = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        let job = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        chat.info("聊天侧动作");
        job.info("任务侧动作");
        let interleaved: Vec<Option<u64>> = (0..2).map(|_| rx.try_recv().unwrap().seq).collect();
        assert_eq!(interleaved, vec![Some(5), Some(6)]);
        assert_eq!(event_count(&path), 7);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
