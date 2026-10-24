//! 可观测性：控制台进度 + 中文时间线（logs/timeline.md）+ 调度器日志（logs/scheduler.log）。

use anyhow::{Context, Result};
use chrono::Local;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct Reporter {
    timeline: Mutex<Option<BufWriter<File>>>,
    scheduler: Mutex<Option<BufWriter<File>>>,
    console: bool,
}

impl Reporter {
    /// 在任务日志目录下建立时间线文件。
    pub fn new(logs_dir: &Path) -> Result<Arc<Self>> {
        std::fs::create_dir_all(logs_dir)
            .with_context(|| format!("创建日志目录失败：{}", logs_dir.display()))?;
        let timeline = OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs_dir.join("timeline.md"))
            .with_context(|| "打开 timeline.md 失败")?;
        let scheduler = OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs_dir.join("scheduler.log"))
            .with_context(|| "打开 scheduler.log 失败")?;

        let reporter = Reporter {
            timeline: Mutex::new(Some(BufWriter::new(timeline))),
            scheduler: Mutex::new(Some(BufWriter::new(scheduler))),
            console: true,
        };
        reporter.write_files("# 任务时间线\n\n", "=== 调度器日志 ===\n");
        Ok(Arc::new(reporter))
    }

    /// 不写文件的控制台输出（doctor 等场景）。
    pub fn console_only() -> Arc<Self> {
        Arc::new(Reporter {
            timeline: Mutex::new(None),
            scheduler: Mutex::new(None),
            console: true,
        })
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
        self.record(&format!("\n## {title}\n\n"), &format!("\n[{now}] {title}\n"));
    }

    /// 调度器的一般信息。
    pub fn info(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[调度器] {msg}"));
        self.record(&format!("- {now} [调度器] {msg}\n"), &format!("[{now}] [调度器] {msg}\n"));
    }

    pub fn warn(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[警告] {msg}"));
        self.record(&format!("- {now} [警告] {msg}\n"), &format!("[{now}] [警告] {msg}\n"));
    }

    pub fn error(&self, msg: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[错误] {msg}"));
        self.record(&format!("- {now} [错误] {msg}\n"), &format!("[{now}] [错误] {msg}\n"));
    }

    /// agent 的动作流水（读取文件、写代码、跑命令……）。
    pub fn action(&self, agent: &str, detail: &str) {
        let now = Local::now().format("%Y-%m-%d %H:%M:%S");
        self.console_line(&format!("[{agent}] {detail}"));
        self.record(&format!("- {now} [{agent}] {detail}\n"), &format!("[{now}] [{agent}] {detail}\n"));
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
