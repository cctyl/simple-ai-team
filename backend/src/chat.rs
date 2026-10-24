//! 会话聊天记录：chat.jsonl（每行一条消息），供 Web 回放与提示词上下文。

use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    /// user / pm
    pub role: String,
    pub text: String,
    pub at: String,
}

impl ChatMessage {
    pub fn new(role: &str, text: &str) -> Self {
        Self {
            role: role.to_string(),
            text: text.to_string(),
            at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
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

/// 取最近若干轮，拼成给 PM 的上下文。
pub fn transcript(messages: &[ChatMessage], limit: usize) -> String {
    let start = messages.len().saturating_sub(limit);
    messages[start..]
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
