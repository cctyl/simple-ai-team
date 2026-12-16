//! 会话聊天记录：chat.jsonl（每行一条消息），供 Web 回放与提示词上下文。

use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

use crate::prompts;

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
    /// 随消息粘贴的图片（相对会话目录，固定落在 `input/images/` 下）。
    /// 落盘而不是塞进消息正文：PM 用自己的 `read` 工具打开文件读图，
    /// 聊天记录与消息长度都不会被 base64 撑爆。老记录同样默认空数组。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// 框架代用户发的追问（打回到上限后的「停下来反思」）：`role` 仍是 user，
    /// 界面照用户消息显示，但台账里留痕——它不进需求归档，也方便排查是谁说的。
    #[serde(default, skip_serializing_if = "is_false")]
    pub injected: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ChatMessage {
    pub fn new(role: &str, text: &str) -> Self {
        Self {
            role: role.to_string(),
            text: text.to_string(),
            at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            files: Vec::new(),
            images: Vec::new(),
            injected: false,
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

    /// 带图片的用户消息：`images` 是相对会话目录的路径，由服务端落盘时生成。
    pub fn with_images(role: &str, text: &str, images: Vec<String>) -> Self {
        Self {
            images,
            ..Self::new(role, text)
        }
    }

    /// 发给模型的这条消息该长什么样：正文 + 附件清单。
    ///
    /// 图片只给路径不给内容——模型必须自己 `read` 才看得见，
    /// 这份清单就是提示它去看的唯一线索，所以历史回放也要带上。
    pub fn render_for_model(&self) -> String {
        let text = self.text.trim();
        if self.images.is_empty() {
            return text.to_string();
        }
        let mut out = String::new();
        if text.is_empty() {
            out.push_str(prompts::CHAT_IMAGE_ONLY_NOTE);
        } else {
            out.push_str(text);
            out.push('\n');
        }
        out.push_str(&image_list(&self.images));
        out
    }
}

/// 把图片路径渲染成给模型看的清单。
///
/// 路径是任务内相对路径：PM 的 cwd 就是会话目录，`read` 直接能用相对路径。
///
/// 这里刻意不点名具体工具：pi 用 `read` 打开图片，codebuddy 用的是 `ViewImage`
/// （实测），把工具名写死会让另一个 CLI 收到一条指向不存在工具的建议。
/// 说「用你读图片的工具」即可，两个 CLI 都能正确落到自己的实现上。
pub fn image_list(images: &[String]) -> String {
    let entries: String = images
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let no = (index + 1).to_string();
            prompts::render(prompts::CHAT_IMAGE_ENTRY, &[("INDEX", &no), ("PATH", path)])
        })
        .collect();
    let mut out = String::from("\n");
    out.push_str(&prompts::render(
        prompts::CHAT_IMAGE_LIST,
        &[("IMAGE_ENTRIES", &entries)],
    ));
    out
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

/// 逐行扫描聊天记录，`visit` 返回 false 时提前结束。
///
/// 用 `lines()` 而不是固定大小的缓冲区：单条超长消息（粘贴大段日志、整份需求）
/// 不会把缓冲截成半行而解析失败。
fn scan_messages(path: &Path, mut visit: impl FnMut(&ChatMessage) -> bool) {
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<ChatMessage>(&line) else {
            continue;
        };
        if !visit(&msg) {
            return;
        }
    }
}

pub fn first_user_text(path: &Path) -> Option<String> {
    let mut found = None;
    scan_messages(path, |msg| {
        if msg.role == "user" && !msg.text.trim().is_empty() {
            found = Some(msg.text.clone());
            return false;
        }
        true
    });
    found
}

/// 聊天记录里有没有任何一条有效记录（user / pm / event / report 都算）。
///
/// 会话「动过没有」看这个：新建会话会先落一个 0 字节的 `chat.jsonl` 占位，
/// 所以「文件存在」不能当证据；而只要出现过任何一条记录，就说明框架已经和
/// agent 交互过（`/plan`、`/prototype` 这类动作只会写 event，没有 user 行）。
pub fn has_any_record(path: &Path) -> bool {
    let mut found = false;
    scan_messages(path, |_| {
        found = true;
        false
    });
    found
}

/// 取最近若干轮，拼成给 PM 的上下文。
/// event/report 只用于页面展示，不进入模型上下文，避免系统动作或长文档重复占用上下文。
///
/// 用户消息带图时走 `render_for_model()`：续聊时 PM 仍然知道那几张图在哪个文件里，
/// 需要回看还能再 `read` 一次，不会因为只看正文而丢掉「图里画的是什么」。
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
            let body = if msg.role == "user" {
                msg.render_for_model()
            } else {
                msg.text.clone()
            };
            format!("{who}：{body}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 把用户消息拼成一份可追溯的「原始需求」（用于 input/REQUIREMENT.md）。
pub fn requirement_dump(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .filter(|msg| msg.role == "user" && !msg.injected)
        .map(|msg| {
            let text = msg.text.trim();
            if msg.images.is_empty() {
                return format!("- {text}");
            }
            let names: Vec<String> = msg
                .images
                .iter()
                .map(|path| path.rsplit('/').next().unwrap_or(path.as_str()).to_string())
                .collect();
            let attachments = format!("（附图：{}）", names.join("、"));
            if text.is_empty() {
                format!("- {attachments}")
            } else {
                format!("- {text}{attachments}")
            }
        })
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

    /// 框架代用户发的反思追问：不进需求归档，也没有图片。
    #[test]
    fn injected_messages_stay_out_of_requirement_dump() {
        let mut injected = ChatMessage::new("user", "试了 3 次都不行，反思一下");
        injected.injected = true;
        let normal = ChatMessage::new("user", "做一个记账页面");
        let dump = requirement_dump(&[normal, injected.clone()]);
        assert!(dump.contains("做一个记账页面"));
        assert!(!dump.contains("反思一下"));

        // 标记只在真的为 true 时才写进 chat.jsonl，旧记录/普通消息不受影响。
        let line = serde_json::to_string(&injected).unwrap();
        assert!(line.contains("\"injected\":true"));
        let plain = ChatMessage::new("user", "普通消息");
        assert!(!serde_json::to_string(&plain).unwrap().contains("injected"));
    }

    /// 回归：首条用户消息超过旧实现 16KB 的缓冲区时会被截成半行解析失败，
    /// 于是「聊过很久」的会话被误判成还没开始聊天。
    #[test]
    fn long_first_message_is_still_detected() {
        let dir = std::env::temp_dir().join(format!("ai-team-chat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.jsonl");

        let long = format!("需求：{}", "日志".repeat(20_000));
        let mut lines = vec![serde_json::to_string(&ChatMessage::new("user", &long)).unwrap()];
        lines.push(serde_json::to_string(&ChatMessage::new("pm", "收到")).unwrap());
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();

        assert!(has_any_record(&path));
        assert_eq!(first_user_text(&path).as_deref(), Some(long.as_str()));

        // 只有 event、没有用户说话的会话：用户没发过言，但会话已经动过。
        let quiet = dir.join("quiet.jsonl");
        std::fs::write(
            &quiet,
            serde_json::to_string(&ChatMessage::new("event", "已开始生成文档")).unwrap() + "\n",
        )
        .unwrap();
        assert!(first_user_text(&quiet).is_none());
        assert!(has_any_record(&quiet), "event 行同样说明会话动过");

        // 新建会话落的是 0 字节占位文件，不能算「动过」。
        let empty = dir.join("empty.jsonl");
        std::fs::write(&empty, "").unwrap();
        assert!(!has_any_record(&empty));

        let _ = std::fs::remove_dir_all(&dir);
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

    /// 图片只落路径、不进正文：老记录照样解析，带图消息要能往返，
    /// 并且历史回放与需求归档都得留下「有图、图在哪」的痕迹。
    #[test]
    fn images_round_trip_and_surface_in_context() {
        let msg = ChatMessage::with_images(
            "user",
            "按这个截图改一下布局",
            vec!["input/images/paste-20261108-203000-01.png".to_string()],
        );
        let line = serde_json::to_string(&msg).unwrap();
        let back: ChatMessage = serde_json::from_str(&line).unwrap();
        assert_eq!(back.images.len(), 1);
        assert_eq!(back.text, "按这个截图改一下布局");

        // 老记录没有 images 字段：读得进，写出去也不多一行空数组。
        let old: ChatMessage =
            serde_json::from_str(r#"{"role":"user","text":"旧消息","at":"2026-10-01 10:00:00"}"#)
                .unwrap();
        assert!(old.images.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("images"));

        let rendered = back.render_for_model();
        assert!(rendered.contains("按这个截图改一下布局"));
        assert!(rendered.contains("input/images/paste-20261108-203000-01.png"));
        assert!(
            rendered.contains("ViewImage"),
            "提示词要覆盖两个 CLI 的读图工具名"
        );
        assert!(rendered.contains("read"));

        // 续聊上下文里也要能看见图片路径，否则 PM 不知道还有图可回看。
        let transcript = transcript(&[msg.clone(), ChatMessage::new("pm", "收到")], 10);
        assert!(transcript.contains("paste-20261108-203000-01.png"));

        // 需求归档用文件名即可，不要把整条相对路径抄进去。
        assert_eq!(
            requirement_dump(&[msg.clone()]),
            "- 按这个截图改一下布局（附图：paste-20261108-203000-01.png）"
        );

        // 只发图不打字：正文留一句说明，别让历史出现空消息。
        let silent = ChatMessage::with_images(
            "user",
            "",
            vec!["input/images/paste-20261108-203000-02.jpg".to_string()],
        );
        assert!(silent.render_for_model().contains("只发了图片"));
        assert_eq!(
            requirement_dump(&[silent]),
            "- （附图：paste-20261108-203000-02.jpg）"
        );
    }

    /// 换 PM agent 后的全量回放：上限传 `usize::MAX` 时一条不截，
    /// event / report 仍然不进上下文。
    #[test]
    fn transcript_with_unlimited_limit_replays_everything() {
        let messages: Vec<ChatMessage> = (0..30)
            .map(|i| {
                if i % 2 == 0 {
                    ChatMessage::new("user", &format!("第 {i} 句用户消息"))
                } else {
                    ChatMessage::new("pm", &format!("第 {i} 句 PM 回复"))
                }
            })
            .collect();
        let mut with_noise = messages.clone();
        with_noise.push(ChatMessage::new("event", "原型已产出"));
        with_noise.push(ChatMessage::new("report", "# REPORT-001.md"));

        let full = transcript(&with_noise, usize::MAX);
        assert!(full.contains("第 0 句用户消息"), "最早的消息也要出现");
        assert!(full.contains("第 29 句 PM 回复"), "最新的消息也要出现");
        assert!(!full.contains("原型已产出"));
        assert!(!full.contains("REPORT-001"));

        // 对照：正常轮次的上限 24 会截掉最早的 6 条。
        let trimmed = transcript(&with_noise, 24);
        assert!(!trimmed.contains("第 0 句用户消息"));
        assert!(trimmed.contains("第 29 句 PM 回复"));
    }
}
