//! 任务通知：交付 / 被停止 / 出错 / 打回上限触发反思 / 需要人接管。
//!
//! 事件写在一份全局 JSONL 里（`<配置目录>/data/notifications.jsonl`），和具体
//! 会话目录无关，手机端换工作区也能收到。手机端按 `seq` 增量拉取：在线时轮询到
//! 就弹一条系统通知，离线期间错过的事件下次上线一次性补发——这正是「手机不在线，
//! 上线后弹出通知」的实现方式，不需要推送服务。
//!
//! 它只服务补发，不是永久台账：超过 [`MAX_EVENTS`] 条时整体重写，只留最近的。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 最多保留多少条：手机端只补发最近的事件，再老的对用户没有意义。
pub const MAX_EVENTS: usize = 500;

/// 追加写要串行：多个 Runner 可能同时交付/停止，读-改-写必须原子。
static FEED_LOCK: Mutex<()> = Mutex::new(());

/// 一条终态通知。字段名与手机端 DTO 一一对应（camelCase）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyEvent {
    pub seq: u64,
    pub at: String,
    pub task_id: String,
    pub title: String,
    /// `done` / `stopped` / `error` / `reflection` / `takeover`
    pub kind: String,
    pub text: String,
    pub status_label: String,
}

/// 通知文件位置：跟设置库同一个 `data/` 目录。
pub fn feed_path(base_dir: &Path) -> PathBuf {
    base_dir.join("data").join("notifications.jsonl")
}

/// 读全部事件；文件不存在、某行坏掉都不算错误（坏行直接跳过）。
fn read_all(path: &Path) -> Vec<NotifyEvent> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<NotifyEvent>(line).ok())
        .collect()
}

/// 追加一条通知并返回它（含分配到的 `seq`）。
pub fn emit(
    base_dir: &Path,
    task_id: &str,
    title: &str,
    kind: &str,
    text: &str,
    status_label: &str,
) -> Result<NotifyEvent> {
    let path = feed_path(base_dir);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("创建通知目录失败：{}", dir.display()))?;
    }
    let _guard = FEED_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());

    let mut events = read_all(&path);
    let seq = events.last().map(|event| event.seq).unwrap_or(0) + 1;
    let event = NotifyEvent {
        seq,
        at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        task_id: task_id.to_string(),
        title: title.to_string(),
        kind: kind.to_string(),
        text: text.to_string(),
        status_label: status_label.to_string(),
    };
    events.push(event.clone());
    if events.len() > MAX_EVENTS {
        let drop = events.len() - MAX_EVENTS;
        events.drain(..drop);
    }
    write_all(&path, &events)?;
    Ok(event)
}

/// 整体重写：先写 `.tmp` 再改名，避免手机端读到半截文件。
fn write_all(path: &Path, events: &[NotifyEvent]) -> Result<()> {
    let mut body = String::new();
    for event in events {
        body.push_str(&serde_json::to_string(event)?);
        body.push('\n');
    }
    let tmp = path.with_extension("jsonl.tmp");
    fs::write(&tmp, body).with_context(|| format!("写通知临时文件失败：{}", tmp.display()))?;
    // Windows 上目标被瞬时占用时 rename 会失败，退一步删旧再改名。
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)
            .with_context(|| format!("替换通知文件失败（{err}）：{}", path.display()))?;
    }
    Ok(())
}

/// 增量读取：`since` 为 `None` 时只返回当前最大序号（供客户端首次初始化），
/// 否则返回 `seq > since` 的事件。
pub fn since(base_dir: &Path, since: Option<u64>) -> Result<(u64, Vec<NotifyEvent>)> {
    let path = feed_path(base_dir);
    let events = read_all(&path);
    let last = events.last().map(|event| event.seq).unwrap_or(0);
    let picked = match since {
        Some(after) => events
            .into_iter()
            .filter(|event| event.seq > after)
            .collect(),
        None => Vec::new(),
    };
    Ok((last, picked))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ai-team-notify-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn emit_assigns_increasing_seq_and_filters_by_since() {
        let dir = temp_dir("seq");
        emit(&dir, "t1", "标题", "done", "已完成", "已交付").unwrap();
        let second = emit(&dir, "t2", "标题2", "error", "出错", "需求讨论中").unwrap();
        assert_eq!(second.seq, 2);

        let (last, all) = since(&dir, Some(0)).unwrap();
        assert_eq!(last, 2);
        assert_eq!(all.len(), 2);

        let (last, newer) = since(&dir, Some(1)).unwrap();
        assert_eq!(last, 2);
        assert_eq!(newer.len(), 1);
        assert_eq!(newer[0].task_id, "t2");

        // 不传 since：只给客户端初始化用的最大序号，不回放历史。
        let (last, none) = since(&dir, None).unwrap();
        assert_eq!(last, 2);
        assert!(none.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_feed_reports_zero_and_ignores_broken_lines() {
        let dir = temp_dir("broken");
        let (last, events) = since(&dir, Some(0)).unwrap();
        assert_eq!(last, 0);
        assert!(events.is_empty());

        let path = feed_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not json}\n").unwrap();
        let (last, events) = since(&dir, Some(0)).unwrap();
        assert_eq!(last, 0);
        assert!(events.is_empty());

        let event = emit(&dir, "t1", "标题", "stopped", "已停止", "需求讨论中").unwrap();
        assert_eq!(event.seq, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn feed_keeps_only_the_newest_events() {
        let dir = temp_dir("trim");
        // 直接写入超过上限的伪造行，比真的 emit 500 次快得多。
        let path = feed_path(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut body = String::new();
        for seq in 1..=(MAX_EVENTS as u64 + 3) {
            body.push_str(&format!(
                "{{\"seq\":{seq},\"at\":\"\",\"taskId\":\"t\",\"title\":\"\",\"kind\":\"done\",\"text\":\"\",\"statusLabel\":\"\"}}\n"
            ));
        }
        fs::write(&path, body).unwrap();

        let event = emit(&dir, "t", "标题", "done", "已完成", "已交付").unwrap();
        assert_eq!(event.seq, MAX_EVENTS as u64 + 4);
        let (_, events) = since(&dir, Some(0)).unwrap();
        assert_eq!(events.len(), MAX_EVENTS);
        // 写入了 MAX_EVENTS + 3 条，再 emit 一条后只留最新的 MAX_EVENTS：
        // 被丢掉的是前 4 条，所以首条 seq 是 5。
        assert_eq!(events.first().unwrap().seq, 5);
        let _ = fs::remove_dir_all(&dir);
    }
}
