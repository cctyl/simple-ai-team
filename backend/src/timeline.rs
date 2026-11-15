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
    pub at: String,
    /// stage / info / warn / error / action / chat / sync / event
    pub kind: String,
    pub agent: Option<String>,
    pub text: String,
    /// 该事件在 `timeline.md` 里的绝对序号（从 0 起）。
    ///
    /// 只有真正落进时间线的阶段/信息/警告/错误/动作才有：`sync`、`chat` 这类
    /// 纯信号没有序号。前端据此把它们排除在轨迹条数之外，也用它定位分页窗口。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// 弹窗里补看的完整内容（目前只有工具调用的原始命令）。
    ///
    /// 行内只留一句人话标题，长命令放这里：混进 `text` 就会被撑满、把标题挤没，
    /// 直接丢掉又会让排查失败的现场没了依据。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// 详情在两处格式里的分隔标记：`timeline.md` 事件行尾、解析时按最后一个切分。
///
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

/// 解析 `timeline.md` 的一行，返回 `None` 表示这行不是事件（文件头、空行等）。
///
/// 与写入端一一对应：`## 标题` 是 stage，`- 时间 [标签] 正文` 是其余事件。
/// 序号计数与 Web 分页都依赖这条对应关系，改写入格式时必须同步改这里。
pub fn parse_line(line: &str, task_id: &str) -> Option<TimelineEvent> {
    let line = line.trim_end();
    if let Some(title) = line.strip_prefix("## ") {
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
    let rest = line.strip_prefix("- ")?;
    if rest.len() < 20 {
        return None;
    }
    let at = rest[11..19].to_string();
    let body = &rest[20..];
    let (tag, body) = match body.strip_prefix('[').and_then(|s| s.split_once("] ")) {
        Some((tag, text)) => (tag, text),
        None => ("调度器", body),
    };
    let (kind, agent) = match tag {
        "调度器" => ("info", None),
        "警告" => ("warn", None),
        "错误" => ("error", None),
        other => ("action", Some(other.to_string())),
    };
    let (text, detail) = split_detail(body);
    Some(TimelineEvent {
        task_id: task_id.to_string(),
        at,
        kind: kind.to_string(),
        agent,
        text: text.to_string(),
        seq: None,
        detail: detail.map(str::to_string),
    })
}

/// `timeline.md` 里的事件条数（注意不是行数：空行与文件头不算）。
pub fn event_count(path: &Path) -> u64 {
    let Ok(text) = std::fs::read_to_string(path) else {
        return 0;
    };
    text.lines()
        .filter(|line| parse_line(line, "").is_some())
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
    /// 建立 reporter 时磁盘上已有的事件数：只在首次登记发号器时用作起点，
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
        // 序号必须接着磁盘上已有的事件数走：同一会话会反复新建 reporter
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
            at: Local::now().format("%H:%M:%S").to_string(),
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
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[调度器] {msg}"));
        self.record(
            &format!("- {now} [调度器] {msg}\n"),
            &format!("[{now}] [调度器] {msg}\n"),
        );
        self.emit("info", None, msg, None);
    }

    pub fn warn(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[警告] {msg}"));
        self.record(
            &format!("- {now} [警告] {msg}\n"),
            &format!("[{now}] [警告] {msg}\n"),
        );
        self.emit("warn", None, msg, None);
    }

    pub fn error(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[错误] {msg}"));
        self.record(
            &format!("- {now} [错误] {msg}\n"),
            &format!("[{now}] [错误] {msg}\n"),
        );
        self.emit("error", None, msg, None);
    }

    /// agent 的动作流水（读取文件、写代码、跑命令……）。
    ///
    /// `agent` 只能是英文 id（`pm` / `dev`）：事件流与 `timeline.md` 一律存英文，
    /// 中文标签由前端映射，避免同一字段两套写法。
    pub fn action(&self, agent: &str, text: &str) {
        self.action_with_detail(agent, text, None);
    }

    /// 带补充内容的动作：`text` 是轨迹上那一行，`detail` 只进详情弹窗。
    ///
    /// `detail` 会以 `⟪…⟫` 缀在 `timeline.md` 的事件行尾（同一行，不新增行），
    /// 这样刷新页面后 `/activity` 反解析出来的内容与实时 SSE 完全一致。
    pub fn action_with_detail(&self, agent: &str, text: &str, detail: Option<&str>) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        let extra = detail
            .map(str::trim)
            .filter(|detail| !detail.is_empty())
            .map(|detail| format!("{DETAIL_OPEN}{detail}{DETAIL_CLOSE}"))
            .unwrap_or_default();
        let line = format!("{text}{extra}");
        self.console_line(&format!("[{agent}] {line}"));
        self.record(
            &format!("- {now} [{agent}] {line}\n"),
            &format!("[{now}] [{agent}] {line}\n"),
        );
        self.emit("action", Some(agent), text, detail);
    }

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
            at: Local::now().format("%H:%M:%S").to_string(),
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

    /// 回归：轨迹条数必须能对上「SSE 事件的 seq」与「/activity 的绝对下标」。
    ///
    /// 同一会话会反复新建 reporter（每轮聊天、每个阶段各一个），序号必须接着
    /// 磁盘上已有的事件数继续；从 0 重来会让前端把旧事件当成新事件重复计数。
    #[test]
    fn timeline_seq_continues_from_file_and_counts_events() {
        let dir = temp_dir("seq");
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let reporter = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();

        reporter.stage("阶段一");
        reporter.info("一条信息");
        reporter.action("dev", "读取文件 README.md");

        let seqs: Vec<Option<u64>> = (0..3).map(|_| rx.try_recv().unwrap().seq).collect();
        assert_eq!(seqs, vec![Some(0), Some(1), Some(2)]);

        let path = dir.join("timeline.md");
        assert_eq!(event_count(&path), 3, "空行与文件头不该被算成事件");

        // 新 reporter 接着文件里的序号继续，不能从 0 重来。
        let second = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        second.info("第二轮");
        assert_eq!(rx.try_recv().unwrap().seq, Some(3));
        assert_eq!(event_count(&path), 4);

        // 并发场景：后台长任务与 PM 聊天各持一个 reporter，发号器挂在总线上，
        // 两条流交错写入也不能发出重复序号（否则前端会把后一条当回放丢掉）。
        let chat = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        let job = Reporter::with_bus(&dir, "task-9", bus.clone()).unwrap();
        chat.info("聊天侧动作");
        job.info("任务侧动作");
        let interleaved: Vec<Option<u64>> = (0..2).map(|_| rx.try_recv().unwrap().seq).collect();
        assert_eq!(interleaved, vec![Some(4), Some(5)]);
        assert_eq!(event_count(&path), 6);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 详情（原始命令）写在同一条事件的行尾，刷新后 `/activity` 必须原样拆回来：
    /// 既不能多出一个事件把轨迹条数顶歪，也不能把命令弄丢或切坏。
    #[test]
    fn action_detail_round_trips_within_one_event() {
        let dir = temp_dir("detail");
        let bus = EventBus::new();
        let reporter = Reporter::with_bus(&dir, "task-2", bus.clone()).unwrap();

        let command = "cd \"F:/Project/demo\" && grep -n \"(x|y)\" sdk/GCCE.mk | head -20";
        reporter.action_with_detail("dev", "查 GCCE 配置", Some(command));
        reporter.action("dev", "普通的动作");

        let path = dir.join("timeline.md");
        assert_eq!(event_count(&path), 2, "带详情的一条仍然只算一个事件");

        let raw = std::fs::read_to_string(&path).unwrap();
        let events: Vec<TimelineEvent> = raw
            .lines()
            .filter_map(|line| parse_line(line, "task-2"))
            .collect();
        assert_eq!(events.len(), 2);

        assert_eq!(events[0].text, "查 GCCE 配置");
        assert_eq!(events[0].detail.as_deref(), Some(command));
        assert_eq!(events[1].text, "普通的动作");
        assert!(events[1].detail.is_none(), "没有详情的事件不能凭空多出一块");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
