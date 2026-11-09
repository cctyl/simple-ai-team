//! 可观测性：控制台进度 + 中文时间线（logs/timeline.md）+ 调度器日志（logs/scheduler.log）。

use anyhow::{Context, Result};
use chrono::Local;
use serde::Serialize;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// 推给 Web 前端的结构化时间线事件。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    pub task_id: String,
    pub at: String,
    /// stage / info / warn / error / action / chat / sync
    pub kind: String,
    pub agent: Option<String>,
    pub text: String,
}

/// 进程内事件总线：SSE 实时推送 + 最近事件回放。
pub struct EventBus {
    tx: broadcast::Sender<TimelineEvent>,
    ring: Mutex<VecDeque<TimelineEvent>>,
}

impl EventBus {
    pub fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(1024);
        Arc::new(Self {
            tx,
            ring: Mutex::new(VecDeque::new()),
        })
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
        })
    }

    fn emit(&self, kind: &str, agent: Option<&str>, text: &str) {
        let (Some(bus), Some(task_id)) = (&self.bus, &self.task_id) else {
            return;
        };
        bus.publish(TimelineEvent {
            task_id: task_id.clone(),
            at: Local::now().format("%H:%M:%S").to_string(),
            kind: kind.to_string(),
            agent: agent.map(str::to_string),
            text: text.to_string(),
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
        self.emit("stage", None, title);
    }

    /// 调度器的一般信息。
    pub fn info(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[调度器] {msg}"));
        self.record(
            &format!("- {now} [调度器] {msg}\n"),
            &format!("[{now}] [调度器] {msg}\n"),
        );
        self.emit("info", None, msg);
    }

    pub fn warn(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[警告] {msg}"));
        self.record(
            &format!("- {now} [警告] {msg}\n"),
            &format!("[{now}] [警告] {msg}\n"),
        );
        self.emit("warn", None, msg);
    }

    pub fn error(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[错误] {msg}"));
        self.record(
            &format!("- {now} [错误] {msg}\n"),
            &format!("[{now}] [错误] {msg}\n"),
        );
        self.emit("error", None, msg);
    }

    /// agent 的动作流水（读取文件、写代码、跑命令……）。
    ///
    /// `agent` 只能是英文 id（`pm` / `dev`）：事件流与 `timeline.md` 一律存英文，
    /// 中文标签由前端映射，避免同一字段两套写法。
    pub fn action(&self, agent: &str, detail: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[{agent}] {detail}"));
        self.record(
            &format!("- {now} [{agent}] {detail}\n"),
            &format!("[{now}] [{agent}] {detail}\n"),
        );
        self.emit("action", Some(agent), detail);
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
}
