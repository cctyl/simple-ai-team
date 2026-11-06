//! 会话聊天记录：chat.jsonl（每行一条消息），供 Web 回放与提示词上下文。

use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    /// user / pm / event / report；event 是系统通知，report 是 agent 产出的完整文档快照，都不会进入模型上下文。
    pub role: String,
    pub text: String,
    pub at: String,
    /// 随消息附带的可点击文件（相对会话目录）；前端渲染成按钮，点开就是预览弹窗。
    /// 老记录没有这个字段，默认空数组。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl ChatMessage {
    pub fn new(role: &str, text: &str) -> Self {
        Self {
            role: role.to_string(),
            text: text.to_string(),
            at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            files: Vec::new(),
        }
    }

    /// 带附件的消息：`code:` 前缀表示相对项目目录，其余相对会话目录；
    /// 前端把 `.html` 交给系统默认浏览器，其余走应用内预览。
    pub fn with_files(role: &str, text: &str, files: Vec<String>) -> Self {
        Self {
            files,
            ..Self::new(role, text)
        }
    }
}

pub fn load(path: &Path) -> Vec<ChatMessage> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<ChatMessage>(line).ok())
        .collect()
}

pub fn append(path: &Path, message: &ChatMessage) -> Result<()> {
    let line = serde_json::to_string(message).context("序列化聊天消息失败")?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("打开聊天记录失败：{}", path.display()))?;
    writeln!(file, "{line}").context("写入聊天记录失败")?;
    Ok(())
}

/// 从聊天记录开头找第一条用户消息；只读文件头，避免长会话整文件解析。
pub fn first_user_text(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 16 * 1024];
    let read = file.read(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf[..read]);
    for line in text.lines() {
        if let Ok(msg) = serde_json::from_str::<ChatMessage>(line) {
            if msg.role == "user" && !msg.text.trim().is_empty() {
                return Some(msg.text);
            }
        }
    }
    None
}

/// 取最近若干轮，拼成给 PM 的上下文。
/// event/report 只用于页面展示，不进入模型上下文，避免系统动作或长文档重复占用上下文。
pub fn transcript(messages: &[ChatMessage], limit: usize) -> String {
    let conversational: Vec<&ChatMessage> = messages
        .iter()
        .filter(|msg| msg.role != "event" && msg.role != "report")
        .collect();
    let start = conversational.len().saturating_sub(limit);
    conversational[start..]
        .iter()
        .map(|msg| {
            let who = if msg.role == "user" { "用户" } else { "PM" };
            format!("{who}：{}", msg.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 把用户消息拼成一份可追溯的「原始需求」（用于 input/REQUIREMENT.md）。
pub fn requirement_dump(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .filter(|msg| msg.role == "user")
        .map(|msg| format!("- {}", msg.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 找最后一条还没有 PM 回复的用户消息；event/report 不打断这轮对话。
pub fn last_pending_user(messages: &[ChatMessage]) -> Option<&ChatMessage> {
    messages
        .iter()
        .rev()
        .find(|msg| msg.role == "user" || msg.role == "pm")
        .filter(|msg| msg.role == "user")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_with_files_round_trips_and_old_lines_still_parse() {
        let msg = ChatMessage::with_files(
            "pm",
            "文档已生成",
            vec!["docs/iterations/REQ-001/REQUIREMENT.md".to_string()],
        );
        let line = serde_json::to_string(&msg).unwrap();
        assert!(line.contains("REQUIREMENT.md"));
        let back: ChatMessage = serde_json::from_str(&line).unwrap();
        assert_eq!(back.files.len(), 1);

        // 老记录没有 files 字段，仍然要能读，且序列化时不再写空数组。
        let old: ChatMessage =
            serde_json::from_str(r#"{"role":"user","text":"旧消息","at":"2026-10-01 10:00:00"}"#)
                .unwrap();
        assert!(old.files.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("files"));
    }

    #[test]
    fn transcript_skips_event_and_report_messages() {
        let messages = vec![
            ChatMessage::new("user", "做一个计数器"),
            ChatMessage::new("pm", "需求确认"),
            ChatMessage::new("event", "已创建 REQ-002"),
            ChatMessage::new("report", "REVIEW-1 明细"),
            ChatMessage::new("user", "再加一个 -1"),
        ];
        let text = transcript(&messages, 10);
        assert!(!text.contains("REQ-002"));
        assert!(!text.contains("REVIEW-1 明细"));
        assert!(text.contains("[用户]") || text.contains("用户："));
        assert!(text.contains("再加一个 -1"));
        assert_eq!(requirement_dump(&messages), "- 做一个计数器\n- 再加一个 -1");
    }

    #[test]
    fn finds_pending_user_after_events_and_reports() {
        let messages = vec![
            ChatMessage::new("user", "做一个计数器"),
            ChatMessage::new("pm", "需求确认"),
            ChatMessage::new("event", "用户手动暂停"),
            ChatMessage::new("report", "REVIEW-1"),
            ChatMessage::new("user", "再加一个 -1"),
            ChatMessage::new("event", "PM 调用被暂停"),
        ];
        assert_eq!(
            last_pending_user(&messages).map(|msg| msg.text.as_str()),
            Some("再加一个 -1")
        );

        let answered = vec![
            ChatMessage::new("user", "再加一个 -1"),
            ChatMessage::new("pm", "已确认"),
            ChatMessage::new("event", "文档已生成"),
        ];
        assert!(last_pending_user(&answered).is_none());
    }
}
