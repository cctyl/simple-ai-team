//! 角色会话窗口的数据源：把 ACP transcript 解析成「按轮折叠」的轻量结构。
//!
//! 设计约束（2026-12-23 重构，取代「一次拉 tail=5000 全量原始记录」）：
//! - **无状态**：每个请求独立读文件解析，不在后端进程里留索引或缓存；
//! - **分层**：轮次响应只带轮次摘要 + 步骤单行文本（不含 rawInput/rawOutput 大字段），
//!   工具详情由 `GET /sessions/{role}/step` 按字节偏移单独取，点开才传；
//! - **增量**：transcript 是 append-only 的 jsonl，条目在文件内的起始字节偏移就是稳定
//!   ID；`afterOffset` 只回传新增条目折叠出的轮次/气泡，客户端按 ID 合并（跨窗口的
//!   运行轮由客户端按「唯一的 running 轮」并入既有轮）。

use crate::chat::ChatMessage;
use crate::timeline::TimelineEvent;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

/// 轮次轨迹里的一步：思考、工具调用、框架指令、执行计划、系统事件。
///
/// `text` 是折叠列表里的一行摘要（含「（执行中）」这类状态尾巴）；完整内容靠
/// `offsets`（条目在文件里的起始偏移）走详情接口取，不随轮次响应下发。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoleStep {
    pub id: String,
    pub at: String,
    /// thought / tool / plan / command / brief / notice
    pub kind: String,
    /// pm / dev / test / frame
    pub agent: String,
    pub text: String,
    /// 仅框架事件：timeline 的 `detail` 本来就小，直接带上，省一次请求。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 详情条目的起始偏移；详情接口按这串偏移回读。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offsets: Vec<u64>,
    pub has_detail: bool,
    /// 排序用的时间戳（`YYYY-MM-DD HH:MM:SS`，transcript 的 `T` 分隔已归一成空格）。
    #[serde(skip_serializing)]
    pub stamp: String,
}

/// 一次连续的 agent 执行轮（从 user/框架指令到 turn_end），折叠时只显示 summary。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoleTurn {
    /// `t<start_offset>`：起始条目（user/框架指令）的文件偏移，稳定不变。
    pub id: String,
    /// running / done / failed / cancelled
    pub state: String,
    pub start_at: String,
    pub end_at: Option<String>,
    pub start_offset: u64,
    /// 本轮最后一个条目的偏移；增量过滤与翻页都以它为准。
    pub end_offset: u64,
    pub summary: String,
    /// 步骤总数（含懒加载的 tool/thought）：折叠摘要行显示的条数以它为准。
    pub step_count: usize,
    pub steps: Vec<RoleStep>,
    /// 步骤是否被窗口截断（afterOffset 增量窗口的常态，客户端要合并而不是替换）。
    pub truncated: bool,
    /// 增量窗口从这一轮中间开始（游标落在轮内）：这是一段续写片段，客户端要把
    /// 步骤并入既有轮次，而不是当作一轮新轨迹替换。首屏/翻页的完整轮为 false。
    #[serde(default)]
    pub partial: bool,
}

/// 开发/测试窗口的用户/角色气泡（PM 的气泡来自 chat.jsonl，由既有 /chat 接口提供）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoleBubble {
    /// `s<offset>`：条目起始偏移。
    pub id: String,
    /// user / dev / test
    pub role: String,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    pub text: String,
    pub truncated: bool,
}

/// 角色窗口一屏数据：按轮折叠的轨迹 + 气泡 + 独立框架通知 + 窗口游标。
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoleFeed {
    pub turns: Vec<RoleTurn>,
    pub bubbles: Vec<RoleBubble>,
    /// 不属于任何轮次的框架通知（轮次之间的编排事件、transcript 里的孤立
    /// 系统事件）：按自己的时间独立渲染，不再吸进最近的一轮。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<RoleStep>,
    /// 窗口内最大条目偏移（下一次增量轮询的 afterOffset）。
    pub end_offset: u64,
    /// 窗口内最小条目偏移（向上翻页的 beforeOffset）。
    pub window_start: u64,
    /// 是否已读到文件开头（false 表示文件里还有更早的轮次没进窗口）。
    pub reached_start: bool,
    /// 还有没有更早的轮次可翻页（窗口没到文件头，或返回前被 limit 截断）。
    pub has_more: bool,
}

/// 单条 transcript 条目与其在文件内的起始字节偏移。
#[derive(Debug, Clone)]
pub struct IndexedEntry {
    pub offset: u64,
    pub value: Value,
}

// ---------------------------------------------------------------------------
// 文本工具
// ---------------------------------------------------------------------------

/// transcript 的 `at` 是 `YYYY-MM-DDTHH:MM:SS`，chat/timeline 是空格分隔；
/// 统一成空格，客户端与排序都只认一种格式。
pub fn normalize_at(raw: &str) -> String {
    if raw.len() >= 11 && raw.as_bytes().get(10) == Some(&b'T') {
        let mut out = raw.to_string();
        // SAFETY：只把位置 10 的 ASCII 'T' 换成空格，不移动任何 UTF-8 边界。
        unsafe { out.as_bytes_mut()[10] = b' ' };
        return out;
    }
    raw.to_string()
}

fn stamp_ms(at: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M:%S")
        .map(|dt| dt.and_utc().timestamp_millis())
        .unwrap_or(0)
}

fn clock_stamp(at: &str) -> i64 {
    chrono::NaiveTime::parse_from_str(at, "%H:%M:%S")
        .or_else(|_| chrono::NaiveTime::parse_from_str(at, "%H:%M"))
        .map(|t| {
            use chrono::Timelike;
            (t.hour() as i64 * 3600 + t.minute() as i64 * 60 + t.second() as i64) * 1000
        })
        .unwrap_or(0)
}

/// 取第一行非空行做摘要，超长截断。
fn brief_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|item| !item.is_empty())
        .unwrap_or("");
    if line.chars().count() > max {
        let mut out: String = line.chars().take(max).collect();
        out.push('…');
        out
    } else {
        line.to_string()
    }
}

fn format_elapsed(start_at: &str, end_at: &str) -> String {
    let start = stamp_ms(start_at);
    let end = stamp_ms(end_at);
    if start <= 0 || end <= 0 || end < start {
        return String::new();
    }
    let mut sec = ((end - start) as f64 / 1000.0).round() as i64;
    let h = sec / 3600;
    sec -= h * 3600;
    let m = sec / 60;
    sec -= m * 60;
    if h > 0 {
        format!("{h} 小时 {m} 分 {sec} 秒")
    } else if m > 0 {
        format!("{m} 分 {sec} 秒")
    } else {
        format!("{sec} 秒")
    }
}

fn turn_summary(state: &str, start_at: &str, end_at: Option<&str>, step_count: usize) -> String {
    if state == "running" {
        return format!("已 {step_count} 步");
    }
    let elapsed = end_at
        .map(|end| format_elapsed(start_at, end))
        .unwrap_or_default();
    let steps = if step_count > 0 {
        Some(format!("{step_count} 步"))
    } else {
        None
    };
    let suffix = if elapsed.is_empty() {
        None
    } else {
        Some(format!("用时 {elapsed}"))
    };
    let parts: Vec<String> = [steps, suffix].into_iter().flatten().collect();
    if parts.is_empty() {
        "本轮无步骤".to_string()
    } else {
        parts.join(" · ")
    }
}

fn tool_action_name(kind: &str, tool_name: &str) -> String {
    match kind {
        "execute" => "执行命令".to_string(),
        "read" => "读取文件".to_string(),
        "write" => "写入文件".to_string(),
        "edit" => "编辑文件".to_string(),
        // 方言给出了真实工具名但不在常见分类里：直接显示工具名，比笼统的「调用工具」有用。
        _ if !tool_name.trim().is_empty() => format!("调用 {}", tool_name.trim()),
        _ => "调用工具".to_string(),
    }
}

fn tool_step_text(summary: &str, kind: &str, status: &str, tool_name: &str) -> String {
    let head = tool_action_name(kind, tool_name);
    let title = if summary.is_empty() {
        String::new()
    } else {
        format!(" · {}", brief_line(summary, 60))
    };
    let tail = match status {
        "failed" => "（失败）",
        "in_progress" => "（执行中）",
        "pending" => "（等待中）",
        _ => "",
    };
    format!("{head}{title}{tail}")
}

/// 方言给出的真实工具名（`toolName`，如 CodeBuddy 的 `Bash`/`Edit`）到统一步骤分类的映射。
fn kind_of_tool_name(tool_name: &str) -> Option<&'static str> {
    match tool_name.trim().to_ascii_lowercase().as_str() {
        "bash" | "execute" | "shell" | "terminal" => Some("execute"),
        "read" | "readfile" => Some("read"),
        "write" | "writefile" => Some("write"),
        "edit" | "multiedit" | "editfile" => Some("edit"),
        _ => None,
    }
}

/// content 字段（文本块数组）收拢成纯文本：工具详情里优先用它，terminal 输出除外。
pub fn content_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(content_text)
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("text") {
                return text.clone();
            }
            if let Some(content) = map.get("content") {
                return content_text(content);
            }
            value.to_string()
        }
        _ => String::new(),
    }
}

fn entry_text(value: &Value) -> &str {
    value.get("text").and_then(|v| v.as_str()).unwrap_or("")
}

fn field_str(value: &Value, name: &str) -> String {
    value
        .get(name)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn tool_summary_of(meta: &ToolMeta) -> String {
    let title = meta.title.trim();
    let generic = title.is_empty()
        || title == meta.kind
        || title == "bash"
        || title == "read"
        || title == "write"
        || title == "edit";
    if !generic {
        return title.to_string();
    }
    if meta.kind == "execute" && !meta.command.trim().is_empty() {
        return meta.command.trim().to_string();
    }
    if !meta.path.trim().is_empty() {
        let trimmed = meta.path.trim();
        return trimmed
            .rsplit(['\\', '/'])
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(trimmed)
            .to_string();
    }
    String::new()
}

#[derive(Debug, Default, Clone)]
struct ToolMeta {
    title: String,
    kind: String,
    status: String,
    path: String,
    command: String,
    /// 方言从扩展字段取出的真实工具名（如 `Bash`、`Edit`）；title 只是调用输入时用来判断动作类型。
    tool_name: String,
}

// ---------------------------------------------------------------------------
// 轮次构建
// ---------------------------------------------------------------------------

/// 一个工具步骤的聚合状态：tool_call 与后续 tool_call_update 分散在多个条目里。
#[derive(Debug, Default)]
struct ToolAgg {
    meta: ToolMeta,
    offsets: Vec<u64>,
    has_detail: bool,
    at: String,
}

#[derive(Debug, Default)]
struct TurnBuild {
    start_at: String,
    start_offset: u64,
    end_offset: u64,
    /// 轮内步骤按出现顺序；工具步骤先占位，结束时从聚合表回填文本。
    steps: Vec<StepSlot>,
    tools: HashMap<String, ToolAgg>,
    /// 工具步骤在 steps 里的下标，按 toolCallId 找回占位。
    tool_slots: HashMap<String, usize>,
}

#[derive(Debug)]
enum StepSlot {
    Direct(RoleStep),
    Tool { id: String, tool_call_id: String },
}

impl TurnBuild {
    fn finish(self, end_at: Option<String>, end_offset: u64, state: &str) -> Option<RoleTurn> {
        if self.steps.is_empty() {
            return None;
        }
        let mut steps: Vec<RoleStep> = Vec::with_capacity(self.steps.len());
        for slot in self.steps {
            match slot {
                StepSlot::Direct(step) => steps.push(step),
                StepSlot::Tool { id, tool_call_id } => {
                    let Some(agg) = self.tools.get(&tool_call_id) else {
                        continue;
                    };
                    steps.push(RoleStep {
                        id,
                        at: agg.at.clone(),
                        kind: "tool".to_string(),
                        agent: String::new(),
                        text: tool_step_text(
                            &tool_summary_of(&agg.meta),
                            &agg.meta.kind,
                            &agg.meta.status,
                            &agg.meta.tool_name,
                        ),
                        detail: None,
                        offsets: agg.offsets.clone(),
                        has_detail: agg.has_detail,
                        stamp: normalize_at(&agg.at),
                    });
                }
            }
        }
        let start_at = self.start_at;
        let end_ref = end_at.as_deref();
        let step_count = steps.len();
        Some(RoleTurn {
            id: format!("t{}", self.start_offset),
            state: state.to_string(),
            summary: turn_summary(state, &start_at, end_ref, step_count),
            start_at,
            end_at,
            start_offset: self.start_offset,
            end_offset,
            step_count,
            steps,
            truncated: false,
            partial: false,
        })
    }
}

/// 只保留时间不早于 `start_at` 的框架事件与聊天事件。
///
/// 不变量：**事件窗口必须和条目窗口一致**。增量（afterOffset）只读了窗口起点的
/// 新条目，这里必须同步裁掉更早的历史事件，否则 `build_role_feed` 会把它们全部
/// 挂到窗口里唯一的新轮次上，把该轮步数放大成几百步。
/// `start_at` 为空（窗口没有带时刻的条目）时原样保留，用于兼容无时间戳输入。
pub fn filter_side_channels_since(
    events: &[TimelineEvent],
    messages: &[ChatMessage],
    start_at: &str,
    created_at: &str,
) -> (Vec<TimelineEvent>, Vec<ChatMessage>) {
    if start_at.is_empty() {
        return (events.to_vec(), messages.to_vec());
    }
    // timeline 的阶段标题没有时刻（`at == "—"`），合并时沿用上一条事件的时刻；
    // 过滤时也要按同样的“沿用”规则算出有效时刻，否则 `"—"` 会被字符串比较误当成最新。
    let mut last_stamp = normalize_at(created_at);
    let mut kept_events = Vec::new();
    for event in events {
        let raw = normalize_at(&event.at);
        let effective = if stamp_ms(&raw) > 0 {
            last_stamp = raw.clone();
            raw
        } else {
            last_stamp.clone()
        };
        if effective.as_str() >= start_at {
            kept_events.push(event.clone());
        }
    }
    let kept_messages = messages
        .iter()
        .filter(|message| {
            let at = normalize_at(&message.at);
            stamp_ms(&at) > 0 && at.as_str() >= start_at
        })
        .cloned()
        .collect();
    (kept_events, kept_messages)
}

/// 某个角色窗口应显示的时间线事件：全局框架事件（无角色归属的阶段/状态流转、
/// 任务级失败）+ 本角色归属的事件（`[调度器@dev]` / `[错误@test]` 等）。
///
/// 别的角色专属事件不进来：测试执行失败不该出现在开发/PM 窗口，反之亦然。
pub fn filter_events_for_role(events: &[TimelineEvent], role: &str) -> Vec<TimelineEvent> {
    events
        .iter()
        .filter(|event| event.agent.as_deref().is_none_or(|agent| agent == role))
        .cloned()
        .collect()
}

pub struct FeedInput<'a> {
    pub role: &'a str,
    pub entries: &'a [IndexedEntry],
    /// timeline 框架事件（已跳过 sync/chat）。
    pub events: &'a [TimelineEvent],
    /// chat.jsonl 全量（PM 用来把 event 行并入轮次轨迹，其余角色不读）。
    pub messages: &'a [ChatMessage],
    /// 任务创建时间：timeline 阶段标题没有时刻，从它开始沿用上一条事件的时刻。
    pub created_at: &'a str,
}

/// 把一个窗口的 transcript 条目解析成按轮折叠的轻量结构。
///
/// 单次线性扫描（与前端旧实现同语义）：user/框架指令开轮、turn_end 收轮、
/// tool_call(_update) 按 toolCallId 聚合；timeline/chat 事件落在轮次区间内的
/// 归入该轮步骤，区间外的与轮次之间的孤立 transcript 通知一起进 `notices`
/// 独立渲染，不再吸给「最近的一轮」。
/// PM 的气泡不在这里产出（用 chat.jsonl），开发/测试的气泡来自 transcript。
pub fn build_role_feed(input: &FeedInput) -> RoleFeed {
    let pm = input.role == "pm";
    let mut turns: Vec<RoleTurn> = Vec::new();
    let mut bubbles: Vec<RoleBubble> = Vec::new();
    let mut current: Option<TurnBuild> = None;
    // 不在任何轮次区间里的通知（会话建立/恢复、压缩等）：独立渲染，不归属轮次。
    let mut orphan_steps: Vec<RoleStep> = Vec::new();
    let mut window_start = u64::MAX;
    let mut end_offset = 0u64;

    let mut push_notice = |text: &str,
                           at: &str,
                           offset: u64,
                           current: &mut Option<TurnBuild>,
                           orphan_steps: &mut Vec<RoleStep>| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        // PM 的 transcript 级系统事件不展示（时间线与 chat 事件已覆盖同样的信息）。
        if pm {
            return;
        }
        let step = RoleStep {
            id: format!("sys{offset}"),
            at: normalize_at(at),
            kind: "notice".to_string(),
            agent: "frame".to_string(),
            text: trimmed.to_string(),
            detail: None,
            offsets: Vec::new(),
            has_detail: false,
            stamp: normalize_at(at),
        };
        if let Some(turn) = current.as_mut() {
            turn.end_offset = turn.end_offset.max(offset);
            turn.steps.push(StepSlot::Direct(step));
        } else {
            // 不在任何轮次里：作为独立通知行渲染，不吸给下一轮。
            orphan_steps.push(step);
        }
    };

    for entry in input.entries {
        window_start = window_start.min(entry.offset);
        end_offset = end_offset.max(entry.offset);
        let value = &entry.value;
        let at = normalize_at(&field_str(value, "at"));
        let entry_type = field_str(value, "type");
        let text = entry_text(value);

        match entry_type.as_str() {
            "session_start" | "session_resumed" => {
                if !pm {
                    let cli = field_str(value, "cli");
                    let label = if entry_type == "session_start" {
                        if cli.is_empty() {
                            "会话已建立".to_string()
                        } else {
                            format!("会话已建立（{cli}）")
                        }
                    } else {
                        "会话已恢复".to_string()
                    };
                    push_notice(&label, &at, entry.offset, &mut current, &mut orphan_steps);
                }
            }
            "brief" => {
                let brief = brief_line(text, 90);
                let label = if brief.is_empty() {
                    "角色规则（会话开始时下发一次）".to_string()
                } else {
                    format!("角色规则（会话开始时下发一次） · {brief}")
                };
                let step = RoleStep {
                    id: format!("s{}", entry.offset),
                    at: at.clone(),
                    kind: "brief".to_string(),
                    agent: "frame".to_string(),
                    text: label,
                    detail: None,
                    offsets: vec![entry.offset],
                    has_detail: !text.trim().is_empty(),
                    stamp: at.clone(),
                };
                if let Some(turn) = current.as_mut() {
                    turn.steps.push(StepSlot::Direct(step));
                } else {
                    orphan_steps.push(step);
                }
            }
            "user" => {
                let source = field_str(value, "source");
                let stage = field_str(value, "stage");
                if source == "framework" || source == "system" {
                    let label = if stage.is_empty() {
                        "框架指令".to_string()
                    } else {
                        format!("框架指令 · {stage}")
                    };
                    let step = RoleStep {
                        id: format!("s{}", entry.offset),
                        at: at.clone(),
                        kind: "command".to_string(),
                        agent: "frame".to_string(),
                        text: label,
                        detail: None,
                        offsets: vec![entry.offset],
                        has_detail: !text.trim().is_empty(),
                        stamp: at.clone(),
                    };
                    start_turn(&mut turns, &mut current, &at, entry.offset, Some(step));
                } else {
                    if !pm {
                        bubbles.push(user_bubble(entry.offset, value, &at, &stage));
                    }
                    start_turn(&mut turns, &mut current, &at, entry.offset, None);
                }
            }
            "agent" => {
                if !pm {
                    let stage = field_str(value, "stage");
                    bubbles.push(agent_bubble(input.role, entry.offset, value, &at, &stage));
                }
            }
            "thought" => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let step = RoleStep {
                    id: format!("s{}", entry.offset),
                    at: at.clone(),
                    kind: "thought".to_string(),
                    agent: input.role.to_string(),
                    text: format!("思考 · {}", brief_line(trimmed, 60)),
                    detail: None,
                    offsets: vec![entry.offset],
                    has_detail: true,
                    stamp: at.clone(),
                };
                add_step(&mut current, step, &at, entry.offset);
            }
            "tool_call" | "tool_call_update" => {
                let tool_call_id = field_str(value, "toolCallId");
                let turn = ensure_turn(&mut current, &at, entry.offset);
                turn.end_offset = turn.end_offset.max(entry.offset);
                let slot_key = if tool_call_id.is_empty() {
                    format!("idx-{}", entry.offset)
                } else {
                    tool_call_id.clone()
                };
                if !turn.tool_slots.contains_key(&slot_key) {
                    let index = turn.steps.len();
                    turn.steps.push(StepSlot::Tool {
                        id: if tool_call_id.is_empty() {
                            format!("s{}", entry.offset)
                        } else {
                            format!("tool:{tool_call_id}")
                        },
                        tool_call_id: slot_key.clone(),
                    });
                    turn.tool_slots.insert(slot_key.clone(), index);
                    turn.tools.insert(
                        slot_key.clone(),
                        ToolAgg {
                            at: at.clone(),
                            ..Default::default()
                        },
                    );
                }
                let agg = turn
                    .tools
                    .get_mut(&slot_key)
                    .expect("tool slot just inserted");
                let title = field_str(value, "title");
                if !title.trim().is_empty() {
                    agg.meta.title = title.trim().to_string();
                }
                let kind = field_str(value, "kind");
                if !kind.is_empty() {
                    agg.meta.kind = kind;
                }
                let tool_name = field_str(value, "toolName");
                if !tool_name.trim().is_empty() {
                    agg.meta.tool_name = tool_name.trim().to_string();
                }
                let status = field_str(value, "status");
                if !status.is_empty() {
                    agg.meta.status = status;
                }
                if let Some(raw) = value.get("rawInput").and_then(|v| v.as_object()) {
                    if let Some(path) = raw.get("path").and_then(|v| v.as_str()) {
                        if !path.trim().is_empty() {
                            agg.meta.path = path.trim().to_string();
                        }
                    }
                    if let Some(command) = raw.get("command").and_then(|v| v.as_str()) {
                        if !command.trim().is_empty() {
                            agg.meta.command = command.trim().to_string();
                        }
                    }
                }
                if agg.meta.kind.is_empty() {
                    if let Some(kind) = kind_of_tool_name(&agg.meta.tool_name) {
                        agg.meta.kind = kind.into();
                    } else if agg.meta.title == "bash" {
                        agg.meta.kind = "execute".into();
                    } else if agg.meta.title == "read" {
                        agg.meta.kind = "read".into();
                    } else if agg.meta.title == "write" {
                        agg.meta.kind = "write".into();
                    } else if agg.meta.title == "edit" {
                        agg.meta.kind = "edit".into();
                    } else if !agg.meta.command.is_empty() {
                        agg.meta.kind = "execute".into();
                    }
                }
                agg.offsets.push(entry.offset);
                if agg.offsets.len() > 400 {
                    agg.offsets.truncate(400);
                }
                agg.has_detail = agg.has_detail
                    || value.get("rawInput").is_some_and(|v| !v.is_null())
                    || value.get("rawOutput").is_some_and(|v| !v.is_null())
                    || !content_text(value.get("content").unwrap_or(&Value::Null)).is_empty();
            }
            "plan" | "plan_update" | "plan_removed" => {
                let items = value
                    .get("entries")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let done = items
                    .iter()
                    .filter(|item| item.get("status").and_then(|v| v.as_str()) == Some("completed"))
                    .count();
                let label = if entry_type == "plan_removed" {
                    "执行计划已移除".to_string()
                } else {
                    format!("执行计划 · {done}/{} 完成", items.len())
                };
                let step = RoleStep {
                    id: format!("s{}", entry.offset),
                    at: at.clone(),
                    kind: "plan".to_string(),
                    agent: input.role.to_string(),
                    text: label,
                    detail: None,
                    offsets: vec![entry.offset],
                    has_detail: !items.is_empty(),
                    stamp: at.clone(),
                };
                add_step(&mut current, step, &at, entry.offset);
            }
            "turn_end" => {
                let error = field_str(value, "error");
                let cancelled = value
                    .get("cancelled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let stop_reason = field_str(value, "stopReason");
                let state = if !error.is_empty() {
                    "failed"
                } else if cancelled {
                    "cancelled"
                } else {
                    "done"
                };
                if !pm {
                    if !error.is_empty() {
                        push_notice(
                            &format!("本轮失败：{error}"),
                            &at,
                            entry.offset,
                            &mut current,
                            &mut orphan_steps,
                        );
                    } else if cancelled {
                        push_notice(
                            "本轮已取消",
                            &at,
                            entry.offset,
                            &mut current,
                            &mut orphan_steps,
                        );
                    } else if !stop_reason.is_empty() && stop_reason != "end_turn" {
                        push_notice(
                            &format!("本轮结束（{stop_reason}）"),
                            &at,
                            entry.offset,
                            &mut current,
                            &mut orphan_steps,
                        );
                    }
                }
                finish_turn(&mut turns, &mut current, Some(at), entry.offset, state);
            }
            "notice" => {
                push_notice(text, &at, entry.offset, &mut current, &mut orphan_steps);
            }
            other => {
                if other.starts_with("compaction") {
                    let trimmed = text.trim();
                    let label = if trimmed.is_empty() {
                        "上下文已压缩".to_string()
                    } else {
                        format!("上下文已压缩：{}", brief_line(trimmed, 120))
                    };
                    push_notice(&label, &at, entry.offset, &mut current, &mut orphan_steps);
                }
            }
        }
    }

    // 还没等到 turn_end 的轮次：作为「执行中」展示（客户端自动展开、结束后折叠）。
    if let Some(turn) = current.take() {
        if let Some(built) = turn.finish(None, end_offset, "running") {
            turns.push(built);
        }
    }

    let mut feed = RoleFeed {
        turns,
        bubbles,
        notices: orphan_steps,
        end_offset,
        window_start: if window_start == u64::MAX {
            0
        } else {
            window_start
        },
        reached_start: true, // 由调用方按窗口是否截断改写
        has_more: false,
    };
    merge_events_into_turns(&mut feed, input);
    feed
}

fn start_turn(
    turns: &mut Vec<RoleTurn>,
    current: &mut Option<TurnBuild>,
    at: &str,
    offset: u64,
    prompt: Option<RoleStep>,
) {
    if current.is_some() {
        finish_turn(turns, current, Some(at.to_string()), offset, "done");
    }
    let mut turn = TurnBuild {
        start_at: at.to_string(),
        start_offset: offset,
        end_offset: offset,
        ..Default::default()
    };
    if let Some(prompt) = prompt {
        turn.steps.push(StepSlot::Direct(prompt));
    }
    *current = Some(turn);
}

fn ensure_turn<'a>(current: &'a mut Option<TurnBuild>, at: &str, offset: u64) -> &'a mut TurnBuild {
    if current.is_none() {
        let turn = TurnBuild {
            start_at: at.to_string(),
            start_offset: offset,
            end_offset: offset,
            ..Default::default()
        };
        *current = Some(turn);
    }
    current.as_mut().expect("just ensured")
}

fn add_step(current: &mut Option<TurnBuild>, step: RoleStep, at: &str, offset: u64) {
    let turn = ensure_turn(current, at, offset);
    turn.end_offset = turn.end_offset.max(offset);
    turn.steps.push(StepSlot::Direct(step));
}

fn finish_turn(
    turns: &mut Vec<RoleTurn>,
    current: &mut Option<TurnBuild>,
    end_at: Option<String>,
    end_offset: u64,
    state: &str,
) {
    if let Some(turn) = current.take() {
        let end = turn.end_offset.max(end_offset);
        if let Some(built) = turn.finish(end_at, end, state) {
            turns.push(built);
        }
    }
}

/// 气泡文本上限：正文（开发/测试的最终回复）超过就截断并打标记。
const BUBBLE_TEXT_LIMIT: usize = 24_000;

fn clip_bubble_text(text: &str) -> (String, bool) {
    if text.chars().count() <= BUBBLE_TEXT_LIMIT {
        return (text.to_string(), false);
    }
    let mut out: String = text.chars().take(BUBBLE_TEXT_LIMIT).collect();
    out.push_str("\n…（内容过长，已截断）");
    (out, true)
}

fn user_bubble(offset: u64, value: &Value, at: &str, stage: &str) -> RoleBubble {
    let (text, truncated) = clip_bubble_text(entry_text(value));
    RoleBubble {
        id: format!("s{offset}"),
        role: "user".to_string(),
        at: at.to_string(),
        stage: if stage.is_empty() || stage == "manual" {
            None
        } else {
            Some(stage.to_string())
        },
        text,
        truncated,
    }
}

fn agent_bubble(role: &str, offset: u64, value: &Value, at: &str, stage: &str) -> RoleBubble {
    let (text, truncated) = clip_bubble_text(entry_text(value));
    RoleBubble {
        id: format!("s{offset}"),
        role: role.to_string(),
        at: at.to_string(),
        stage: if stage.is_empty() {
            None
        } else {
            Some(stage.to_string())
        },
        text,
        truncated,
    }
}

// ---------------------------------------------------------------------------
// 框架事件并入轮次
// ---------------------------------------------------------------------------

fn event_agent(agent: Option<&str>) -> &'static str {
    match agent.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "dev" | "开发" => "dev",
        "test" | "测试" => "test",
        "pm" => "pm",
        _ => "frame",
    }
}

/// 时间戳落在哪一轮：只认「区间内」——事件发生在轮次的 [start, end] 里才是
/// 这一轮的（running 轮没有终点，start 之后都算）。
///
/// 区间外的编排事件（其他角色的启动/完成、交付通知、两次轮次之间的间隔）
/// 不属于任何一轮，由调用方放进 [`RoleFeed::notices`] 独立渲染：硬塞给
/// 「最近的一轮」会让轮次卡片里全是几十分钟前的时间戳——卡片排在最新
/// 消息之后、内容却更旧，时间线看起来就像顺序颠倒了。
fn turn_containing_stamp<'a>(turns: &'a [RoleTurn], stamp: &str) -> Option<&'a RoleTurn> {
    let event_ms = stamp_ms(stamp);
    let event_clock = clock_stamp(stamp);
    let ev = if event_ms > 0 { event_ms } else { event_clock };
    if ev <= 0 {
        return None;
    }
    turns.iter().find(|turn| {
        let start = stamp_ms(&turn.start_at);
        if start <= 0 {
            return false;
        }
        let end = turn.end_at.as_deref().and_then(|at| {
            let ms = stamp_ms(at);
            if ms > 0 { Some(ms) } else { None }
        });
        ev >= start && end.is_none_or(|end| ev <= end)
    })
}

fn insert_step_by_stamp(steps: &mut Vec<RoleStep>, step: RoleStep) {
    let stamp = step.stamp.clone();
    let mut index = steps.len();
    while index > 0 && steps[index - 1].stamp > stamp {
        index -= 1;
    }
    steps.insert(index, step);
}

/// 稳定 id 用的内容哈希：增量窗口里列表下标会变，只有内容不变。
fn text_hash(text: &str) -> u32 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish() as u32
}

/// timeline 框架事件（以及 PM 的 chat event 行）：区间内的归入那一轮的轨迹
/// 步骤，区间外的进 [`RoleFeed::notices`] 独立渲染。
fn merge_events_into_turns(feed: &mut RoleFeed, input: &FeedInput) {
    if input.events.is_empty()
        && !(input.role == "pm" && input.messages.iter().any(|m| m.role == "event"))
    {
        return;
    }

    // 候选事件步骤：先按时间排好，再逐轮插入。
    let mut candidates: Vec<(String, RoleStep)> = Vec::new();
    let mut sys_texts: std::collections::HashSet<String> = std::collections::HashSet::new();

    if input.role == "pm" {
        for message in input.messages.iter().filter(|m| m.role == "event") {
            let trimmed = message.text.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            sys_texts.insert(trimmed.clone());
            let stamp = normalize_at(&message.at);
            // id 用时刻+内容哈希而不是列表下标：增量窗口只带新增消息，
            // 下标会变，客户端按 id 去重就会失效（同一条事件合并成两条）。
            candidates.push((
                stamp.clone(),
                RoleStep {
                    id: format!("chat:{}:{:08x}", stamp, text_hash(&trimmed)),
                    at: stamp.clone(),
                    kind: "notice".to_string(),
                    agent: "frame".to_string(),
                    text: trimmed,
                    detail: None,
                    offsets: Vec::new(),
                    has_detail: false,
                    stamp,
                },
            ));
        }
    }

    let mut last_stamp = normalize_at(input.created_at);
    for event in input.events {
        if event.kind == "sync" || event.kind == "chat" {
            continue;
        }
        let at = normalize_at(&event.at);
        if stamp_ms(&at) > 0 {
            last_stamp = at.clone();
        }
        let stamp = if stamp_ms(&at) > 0 {
            at
        } else {
            last_stamp.clone()
        };
        // 与 chat event 行同文的时间线事件只保留一份（chat 那条已并入）。
        if sys_texts.contains(event.text.trim())
            && matches!(event.kind.as_str(), "info" | "warn" | "error")
        {
            continue;
        }
        let step = RoleStep {
            id: match event.seq {
                Some(seq) => format!("ev:{seq}"),
                None => format!("ev:{}:{:08x}", stamp, text_hash(&event.text)),
            },
            at: stamp.clone(),
            kind: "notice".to_string(),
            agent: event_agent(event.agent.as_deref()).to_string(),
            text: event.text.trim().to_string(),
            detail: event.detail.clone(),
            offsets: Vec::new(),
            has_detail: false,
            stamp,
        };
        candidates.push((step.stamp.clone(), step));
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0));

    // 区间内的候选按 stamp 插进该轮步骤序列；区间外的放进独立通知行，
    // 不再吸给「最近的一轮」（卡片里全是旧时间戳，时间线看起来像乱序）。
    let mut by_turn: HashMap<String, Vec<RoleStep>> = HashMap::new();
    let mut loose: Vec<RoleStep> = Vec::new();
    let turn_refs: Vec<RoleTurn> = feed.turns.clone();
    for (stamp, step) in candidates {
        match turn_containing_stamp(&turn_refs, &stamp) {
            Some(target) => {
                by_turn.entry(target.id.clone()).or_default().push(step);
            }
            None => loose.push(step),
        }
    }

    for turn in feed.turns.iter_mut() {
        if let Some(extras) = by_turn.remove(&turn.id) {
            for step in extras {
                insert_step_by_stamp(&mut turn.steps, step);
            }
            turn.step_count = turn.steps.len();
            turn.summary = turn_summary(
                &turn.state,
                &turn.start_at,
                turn.end_at.as_deref(),
                turn.step_count,
            );
        }
    }
    if !loose.is_empty() {
        feed.notices.extend(loose);
    }
    if feed.notices.len() > 1 {
        feed.notices.sort_by(|a, b| a.stamp.cmp(&b.stamp));
    }
}

// ---------------------------------------------------------------------------
// 详情
// ---------------------------------------------------------------------------

/// 单份详情的上限：点开弹层才传一次，64KB 足够排查绝大多数现场。
pub const STEP_DETAIL_LIMIT: usize = 64 * 1024;

/// 归一化后的 shell 结果（`{stdout, stderr?, exitCode}`）渲染成可读文本；
/// 其他形态返回 None（仍走 content / raw 通用逻辑）。
fn structured_shell_detail(raw: &Value) -> Option<String> {
    let obj = raw.as_object()?;
    let exit_code = obj.get("exitCode")?.as_i64()?;
    let stdout = obj.get("stdout").and_then(Value::as_str).unwrap_or("");
    let stderr = obj.get("stderr").and_then(Value::as_str).unwrap_or("");
    if !obj.contains_key("stdout") && !obj.contains_key("stderr") {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    if !stdout.is_empty() {
        lines.push(stdout.to_string());
    }
    if !stderr.is_empty() {
        lines.push(stderr.to_string());
    }
    lines.push(format!("Exit Code: {exit_code}"));
    Some(lines.join("\n"))
}

/// 工具详情：结构化 shell 输出优先；否则 rawInput/rawOutput 逐条累积去重，
/// content（terminal 除外）优先。
fn tool_detail_text(entries: &[Value]) -> String {
    let mut shell_parts: Vec<String> = Vec::new();
    let mut shell_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for value in entries {
        let Some(raw) = value.get("rawOutput") else {
            continue;
        };
        if let Some(text) = structured_shell_detail(raw)
            && shell_seen.insert(text.clone())
        {
            shell_parts.push(text);
        }
    }
    if !shell_parts.is_empty() {
        return shell_parts.join("\n");
    }
    let mut parts: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for value in entries {
        for field in ["rawInput", "rawOutput"] {
            let Some(raw) = value.get(field) else {
                continue;
            };
            if raw.is_null() {
                continue;
            }
            let text = match raw {
                Value::String(text) => text.clone(),
                other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
            };
            if text.is_empty() || !seen.insert(text.clone()) {
                continue;
            }
            parts.push(text);
        }
    }
    let raw_detail = parts.join("\n");
    let content_detail = entries
        .iter()
        .map(|value| content_text(value.get("content").unwrap_or(&Value::Null)))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if !content_detail.is_empty() && !content_detail.contains("\"terminalId\"") {
        content_detail
    } else {
        raw_detail
    }
}

/// 详情文本：按第一条条目的类型选择拼法（工具聚合 / 思考正文 / 计划条目 / 事件正文）。
pub fn step_detail_text(entries: &[Value]) -> String {
    let Some(first) = entries.first() else {
        return String::new();
    };
    let entry_type = field_str(first, "type");
    match entry_type.as_str() {
        "tool_call" | "tool_call_update" => tool_detail_text(entries),
        "plan" | "plan_update" | "plan_removed" => {
            let items = first
                .get("entries")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            items
                .iter()
                .map(|item| {
                    let status = item
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("pending");
                    let content = item
                        .get("content")
                        .and_then(|v| v.as_str())
                        .or_else(|| item.get("title").and_then(|v| v.as_str()))
                        .unwrap_or("");
                    format!("[{status}] {content}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => {
            let text = entry_text(first);
            if text.is_empty() {
                tool_detail_text(entries)
            } else {
                text.to_string()
            }
        }
    }
}

/// 裁剪详情到上限，返回（文本, 是否截断）。
pub fn clip_step_detail(text: &str) -> (String, bool) {
    if text.chars().count() <= STEP_DETAIL_LIMIT {
        return (text.to_string(), false);
    }
    let mut out: String = text.chars().take(STEP_DETAIL_LIMIT).collect();
    out.push_str("\n…（输出过长，已截断）");
    (out, true)
}

// ---------------------------------------------------------------------------
// 窗口裁剪
// ---------------------------------------------------------------------------

/// 窗口解析用的瘦条目：只反序列化需要的小字段，`rawOutput` / `content` 用
/// `IgnoredAny` 跳过（只扫描不分配），大 transcript 的全量窗口解析不再被
/// 几 MB 的工具输出拖慢。
#[derive(serde::Deserialize)]
struct SlimEntry {
    #[serde(rename = "type", default)]
    ty: Option<String>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(rename = "toolCallId", default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(rename = "rawInput", default)]
    raw_input: Option<SlimRawInput>,
    #[serde(rename = "rawOutput", default)]
    raw_output: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    content: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    entries: Option<Vec<SlimPlanItem>>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    cancelled: Option<bool>,
    #[serde(rename = "stopReason", default)]
    stop_reason: Option<String>,
    #[serde(default)]
    cli: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SlimRawInput {
    Obj {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        command: Option<String>,
    },
    Text(String),
}

#[derive(serde::Deserialize)]
struct SlimPlanItem {
    #[serde(default)]
    status: Option<String>,
}

/// 把一行 transcript 解析成瘦条目（窗口读取专用；详情回读要完整字段，不走这里）。
pub fn parse_slim_entry(line: &str) -> Option<Value> {
    let entry: SlimEntry = serde_json::from_str(line).ok()?;
    let mut obj = serde_json::Map::new();
    let put = |key: &str, value: Option<String>, obj: &mut serde_json::Map<String, Value>| {
        if let Some(text) = value {
            if !text.is_empty() {
                obj.insert(key.to_string(), Value::String(text));
            }
        }
    };
    put("type", entry.ty, &mut obj);
    put("at", entry.at, &mut obj);
    put("role", entry.role, &mut obj);
    put("source", entry.source, &mut obj);
    put("stage", entry.stage, &mut obj);
    if let Some(text) = entry.text {
        if !text.trim().is_empty() {
            obj.insert("text".into(), Value::String(clip_chars(&text, 24_000)));
        }
    }
    let tool_call_id = entry.tool_call_id.unwrap_or_default();
    if !tool_call_id.is_empty() {
        obj.insert("toolCallId".into(), Value::String(tool_call_id));
    }
    put("title", entry.title, &mut obj);
    put("kind", entry.kind, &mut obj);
    put("status", entry.status, &mut obj);
    if let Some(raw) = entry.raw_input {
        match raw {
            SlimRawInput::Obj { path, command } => {
                let mut slim = serde_json::Map::new();
                if let Some(path) = path {
                    if !path.trim().is_empty() {
                        slim.insert("path".into(), Value::String(path));
                    }
                }
                if let Some(command) = command {
                    if !command.trim().is_empty() {
                        slim.insert("command".into(), Value::String(command));
                    }
                }
                obj.insert("rawInput".into(), Value::Object(slim));
            }
            SlimRawInput::Text(text) => {
                obj.insert("rawInput".into(), Value::String(clip_chars(&text, 2048)));
            }
        }
    }
    if entry.raw_output.is_some() {
        obj.insert("rawOutput".into(), Value::String("…".into()));
    }
    if entry.content.is_some() {
        obj.insert("content".into(), Value::String("…".into()));
    }
    if let Some(items) = entry.entries {
        let slim: Vec<Value> = items
            .iter()
            .map(|item| serde_json::json!({ "status": item.status }))
            .collect();
        obj.insert("entries".into(), Value::Array(slim));
    }
    put("error", entry.error, &mut obj);
    if let Some(cancelled) = entry.cancelled {
        obj.insert("cancelled".into(), Value::Bool(cancelled));
    }
    put("stopReason", entry.stop_reason, &mut obj);
    put("cli", entry.cli, &mut obj);
    if obj.is_empty() {
        return None;
    }
    Some(Value::Object(obj))
}

/// 截断到最多 `max` 个字符，尾上加省略号。
fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("…");
    out
}

/// 只保留 `limit` 个最新的轮次；气泡按 afterOffset 过滤。
///
/// `after_offset`：增量轮询——只回传该偏移之后新出现的轮次/气泡（跨界的运行轮
/// 会带 `truncated: true`，客户端把步骤并入既有轮，而不是替换）。
/// `before_offset`：向上翻页——只回传整体更早的轮次。
pub fn clip_feed(
    feed: &mut RoleFeed,
    limit: usize,
    after_offset: Option<u64>,
    before_offset: Option<u64>,
) {
    if let Some(after) = after_offset {
        feed.turns.retain(|turn| turn.end_offset > after);
        feed.bubbles
            .retain(|bubble| bubble_id_offset(bubble) > after);
    }
    if let Some(before) = before_offset {
        feed.turns.retain(|turn| turn.start_offset < before);
        // 气泡只在首屏/增量场景携带；翻历史页时开发/测试的老气泡跟随轮次一起翻，
        // 这里同样按偏移裁掉新于翻页点的。
        feed.bubbles
            .retain(|bubble| bubble_id_offset(bubble) < before);
    }
    if feed.turns.len() > limit {
        let cut = feed.turns.len() - limit;
        feed.turns.drain(..cut);
        feed.has_more = true;
    }
    if !feed.reached_start {
        feed.has_more = true;
    }
    // 翻页游标：保留窗口里最旧一轮（或最旧气泡）的偏移，客户端拿它作为下次 beforeOffset。
    if let Some(first) = feed.turns.first() {
        feed.window_start = first.start_offset;
    } else if let Some(first) = feed.bubbles.first() {
        feed.window_start = bubble_id_offset(first);
    }
    // 首屏/翻页（没有 afterOffset 过滤）时，气泡跟随保留的轮次：比最旧保留轮更早的
    // 气泡没有对应轮次可交错，一并裁掉；一个轮都没有就兜底留最近 20 条。
    // 通知行不按轮次边界裁：轮次开始前的会话建立/派工单等前奏就在最旧保留轮
    // 之前，裁掉会把上下文丢掉；数据量与旧行为（并进轮次步骤）等同。
    if after_offset.is_none() {
        match feed.turns.first() {
            Some(oldest) => {
                let boundary = oldest.start_offset;
                feed.bubbles
                    .retain(|bubble| bubble_id_offset(bubble) >= boundary);
            }
            None => {
                let cut = feed.bubbles.len().saturating_sub(20);
                feed.bubbles.drain(..cut);
                let cut = feed.notices.len().saturating_sub(20);
                feed.notices.drain(..cut);
            }
        }
    }
}

fn bubble_id_offset(bubble: &RoleBubble) -> u64 {
    bubble
        .id
        .strip_prefix('s')
        .and_then(|rest| rest.parse::<u64>().ok())
        .unwrap_or(0)
}

/// 首屏/翻页响应里去掉重的步骤（tool / thought 单行文本）：完整步骤由客户端
/// 展开该轮时走 `/steps?turn=` 按需取，事件/框架指令这类轻步骤留在列表里，
/// 时间线事件随它们一起返回，展开后的合并只按 id 去重即可。
///
/// `afterOffset` 增量响应不裁：那里的步骤本来就是新增内容，裁了会把
/// running 轮次的实时更新丢掉。
pub fn strip_heavy_steps(feed: &mut RoleFeed) {
    for turn in feed.turns.iter_mut() {
        turn.steps
            .retain(|step| !matches!(step.kind.as_str(), "tool" | "thought"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(offset: u64, value: Value) -> IndexedEntry {
        IndexedEntry { offset, value }
    }

    fn at_time(text: &str) -> String {
        format!("2026-12-23 {text}")
    }

    fn feed_of(role: &str, entries: &[IndexedEntry]) -> RoleFeed {
        let input = FeedInput {
            role,
            entries,
            events: &[],
            messages: &[],
            created_at: "2026-12-23 00:00:00",
        };
        let mut feed = build_role_feed(&input);
        clip_feed(&mut feed, 50, None, None);
        feed
    }

    #[test]
    fn folds_turn_with_tools_and_bubbles() {
        let entries = vec![
            entry(
                0,
                json!({"type": "session_start", "at": at_time("10:00:00"), "cli": "Pi"}),
            ),
            entry(
                10,
                json!({"type": "user", "at": at_time("10:01:00"), "source": "user", "stage": "", "text": "帮我看下日志"}),
            ),
            entry(
                20,
                json!({"type": "thought", "at": at_time("10:01:05"), "text": "先找日志文件\n再决定怎么读"}),
            ),
            entry(
                30,
                json!({"type": "tool_call", "at": at_time("10:01:10"), "toolCallId": "call-1", "title": "bash", "kind": "execute", "rawInput": {"command": "ls logs"}}),
            ),
            entry(
                40,
                json!({"type": "tool_call_update", "at": at_time("10:01:12"), "toolCallId": "call-1", "status": "completed", "rawOutput": "a.log\nb.log"}),
            ),
            entry(
                50,
                json!({"type": "agent", "at": at_time("10:01:30"), "text": "日志里有两条记录。"}),
            ),
            entry(
                60,
                json!({"type": "turn_end", "at": at_time("10:01:31"), "stopReason": "end_turn"}),
            ),
        ];
        let feed = feed_of("dev", &entries);
        assert_eq!(feed.turns.len(), 1);
        let turn = &feed.turns[0];
        assert_eq!(turn.state, "done");
        assert_eq!(turn.id, "t10");
        assert_eq!(turn.summary, "2 步 · 用时 31 秒");
        // 思考 + 工具 = 2 步（agent 回复是气泡，不进轨迹）；轮次开始前的
        // 「会话已建立」不属于这一轮，进独立通知行。
        assert_eq!(turn.steps.len(), 2);
        assert!(turn.steps[0].text.starts_with("思考 · 先找日志文件"));
        assert_eq!(turn.steps[1].kind, "tool");
        assert_eq!(turn.steps[1].text, "执行命令 · ls logs");
        assert_eq!(turn.steps[1].offsets, vec![30, 40]);
        assert!(turn.steps[1].has_detail);
        assert_eq!(feed.notices.len(), 1);
        assert_eq!(feed.notices[0].text, "会话已建立（Pi）");
        assert_eq!(feed.bubbles.len(), 2);
        assert_eq!(feed.bubbles[0].role, "user");
        assert_eq!(feed.bubbles[0].text, "帮我看下日志");
        assert_eq!(feed.bubbles[1].role, "dev");
        assert_eq!(feed.bubbles[1].text, "日志里有两条记录。");
        assert_eq!(feed.end_offset, 60);
        // 翻页游标最早保留轮的起始偏移（轮起点是 user 的 10）。
        assert_eq!(feed.window_start, 10);
        assert!(!feed.has_more);
    }

    #[test]
    fn tool_name_from_dialect_marks_action_when_title_is_call_input() {
        let entries = vec![
            entry(
                10,
                json!({"type": "user", "at": at_time("10:01:00"), "source": "user", "stage": "", "text": "跑一下"}),
            ),
            entry(
                20,
                json!({"type": "tool_call", "at": at_time("10:01:05"), "toolCallId": "call-1", "title": "`ls -la`", "toolName": "Bash", "rawInput": {"command": "ls -la"}}),
            ),
            entry(
                30,
                json!({"type": "tool_call_update", "at": at_time("10:01:06"), "toolCallId": "call-1", "status": "completed"}),
            ),
            entry(
                40,
                json!({"type": "tool_call", "at": at_time("10:01:10"), "toolCallId": "call-2", "title": "抓取网页", "toolName": "WebFetch"}),
            ),
            entry(
                50,
                json!({"type": "tool_call_update", "at": at_time("10:01:11"), "toolCallId": "call-2", "status": "completed"}),
            ),
            entry(
                60,
                json!({"type": "turn_end", "at": at_time("10:01:12"), "stopReason": "end_turn"}),
            ),
        ];
        let feed = feed_of("dev", &entries);
        let turn = &feed.turns[0];
        assert_eq!(turn.steps.len(), 2);
        // title 是调用输入时，用方言给出的 toolName 判断动作类型。
        assert_eq!(turn.steps[0].text, "执行命令 · `ls -la`");
        // 未知工具直接显示工具名，比笼统的「调用工具」有用。
        assert_eq!(turn.steps[1].text, "调用 WebFetch · 抓取网页");
    }

    #[test]
    fn framework_prompt_starts_turn_with_command_step() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "framework", "stage": "dev-1", "text": "请开始第 1 轮实现"}),
            ),
            entry(
                10,
                json!({"type": "thought", "at": at_time("10:00:05"), "text": "读一下现有结构"}),
            ),
            entry(
                20,
                json!({"type": "turn_end", "at": at_time("10:00:20"), "stopReason": "end_turn"}),
            ),
        ];
        let feed = feed_of("dev", &entries);
        let turn = &feed.turns[0];
        assert_eq!(turn.steps.len(), 2);
        assert_eq!(turn.steps[0].text, "框架指令 · dev-1");
        assert_eq!(turn.steps[0].kind, "command");
        assert_eq!(turn.steps[0].offsets, vec![0]);
        // 框架指令是步骤不是气泡。
        assert!(feed.bubbles.is_empty());
    }

    #[test]
    fn cancelled_turn_keeps_notice_step() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "framework", "stage": "dev-1", "text": "干活"}),
            ),
            entry(
                10,
                json!({"type": "tool_call", "at": at_time("10:00:05"), "toolCallId": "c1", "title": "bash", "status": "in_progress"}),
            ),
            entry(
                20,
                json!({"type": "turn_end", "at": at_time("10:00:40"), "cancelled": true, "stopReason": "cancelled"}),
            ),
        ];
        let feed = feed_of("dev", &entries);
        let turn = &feed.turns[0];
        assert_eq!(turn.state, "cancelled");
        let last = turn.steps.last().unwrap();
        assert_eq!(last.text, "本轮已取消");
        assert_eq!(last.kind, "notice");
    }

    #[test]
    fn running_turn_without_end_is_marked_running() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "framework", "stage": "dev-2", "text": "继续"}),
            ),
            entry(
                10,
                json!({"type": "thought", "at": at_time("10:00:05"), "text": "先想想"}),
            ),
        ];
        let feed = feed_of("dev", &entries);
        assert_eq!(feed.turns.len(), 1);
        assert_eq!(feed.turns[0].state, "running");
        assert_eq!(feed.turns[0].summary, "已 2 步");
    }

    #[test]
    fn pm_has_no_bubbles_or_session_notices() {
        let entries = vec![
            entry(
                0,
                json!({"type": "session_start", "at": at_time("10:00:00"), "cli": "Pi"}),
            ),
            entry(
                10,
                json!({"type": "user", "at": at_time("10:01:00"), "source": "framework", "stage": "pm-goal", "text": "检查目标"}),
            ),
            entry(
                20,
                json!({"type": "thought", "at": at_time("10:01:05"), "text": "想想"}),
            ),
            entry(
                30,
                json!({"type": "turn_end", "at": at_time("10:01:06"), "stopReason": "end_turn"}),
            ),
        ];
        let feed = feed_of("pm", &entries);
        assert!(feed.bubbles.is_empty());
        let turn = &feed.turns[0];
        // PM：会话建立不进轨迹（时间线里已有），只有框架指令 + 思考。
        assert_eq!(turn.steps.len(), 2);
        assert_eq!(turn.steps[0].text, "框架指令 · pm-goal");
    }

    #[test]
    fn timeline_event_attaches_to_nearest_turn() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "framework", "stage": "dev-1", "text": "干活"}),
            ),
            entry(
                10,
                json!({"type": "thought", "at": at_time("10:00:05"), "text": "想"}),
            ),
            entry(
                20,
                json!({"type": "turn_end", "at": at_time("10:00:10"), "stopReason": "end_turn"}),
            ),
        ];
        let events = vec![TimelineEvent {
            task_id: "t".into(),
            at: at_time("10:00:03"),
            kind: "info".into(),
            agent: None,
            text: "开发会话已建立".into(),
            seq: Some(3),
            detail: Some("node dist/index.js".into()),
        }];
        let input = FeedInput {
            role: "dev",
            entries: &entries,
            events: &events,
            messages: &[],
            created_at: "2026-12-23 00:00:00",
        };
        let mut feed = build_role_feed(&input);
        clip_feed(&mut feed, 50, None, None);
        let turn = &feed.turns[0];
        // 事件按时间戳插进轮内步骤序列：框架指令(10:00:00) → 事件(10:00:03) → 思考(10:00:05)。
        assert_eq!(turn.steps.len(), 3);
        assert_eq!(turn.steps[0].kind, "command");
        assert_eq!(turn.steps[1].text, "开发会话已建立");
        assert_eq!(turn.steps[1].detail.as_deref(), Some("node dist/index.js"));
        assert_eq!(turn.steps[2].kind, "thought");
        assert_eq!(turn.summary, "3 步 · 用时 10 秒");
    }

    /// 空闲期的编排事件（离所有轮次都远）不再被吸进最近的一轮：
    /// 不然闲聊轮卡片排在最新消息之后、内容却全是几十分钟前的时间戳，
    /// 时间线看起来就像顺序颠倒了。
    #[test]
    fn idle_events_far_from_turns_are_not_absorbed() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "framework", "stage": "dev-1", "text": "干活"}),
            ),
            entry(
                20,
                json!({"type": "turn_end", "at": at_time("10:00:10"), "stopReason": "end_turn"}),
            ),
        ];
        let events = vec![
            TimelineEvent {
                task_id: "t".into(),
                at: at_time("10:58:00"),
                kind: "info".into(),
                agent: None,
                text: "启动 测试 ACP agent".into(),
                seq: Some(4),
                detail: None,
            },
            TimelineEvent {
                task_id: "t".into(),
                at: at_time("11:20:00"),
                kind: "info".into(),
                agent: None,
                text: "启动 开发 ACP agent".into(),
                seq: Some(5),
                detail: None,
            },
        ];
        let input = FeedInput {
            role: "dev",
            entries: &entries,
            events: &events,
            messages: &[],
            created_at: "2026-12-23 00:00:00",
        };
        let mut feed = build_role_feed(&input);
        clip_feed(&mut feed, 50, None, None);
        let turn = &feed.turns[0];
        assert_eq!(turn.steps.len(), 1, "远离轮次的事件不并入");
        assert_eq!(turn.steps[0].kind, "command");
        // 不并入不等于丢弃：作为独立通知行按自己的时间渲染。
        assert_eq!(feed.notices.len(), 2);
        assert_eq!(feed.notices[0].text, "启动 测试 ACP agent");
        assert_eq!(feed.notices[1].text, "启动 开发 ACP agent");
    }

    /// 轮次开始前的框架前奏（派工单在开轮指令之前）：不属于任何轮次区间，
    /// 进独立通知行按自己的时间渲染，不再吸进下一轮。
    #[test]
    fn event_before_turn_becomes_standalone_notice() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:10"), "source": "framework", "stage": "dev-1", "text": "干活"}),
            ),
            entry(
                20,
                json!({"type": "turn_end", "at": at_time("10:00:20"), "stopReason": "end_turn"}),
            ),
        ];
        let events = vec![TimelineEvent {
            task_id: "t".into(),
            at: at_time("10:00:05"),
            kind: "info".into(),
            agent: None,
            text: "派工单已写入".into(),
            seq: Some(6),
            detail: None,
        }];
        let input = FeedInput {
            role: "dev",
            entries: &entries,
            events: &events,
            messages: &[],
            created_at: "2026-12-23 00:00:00",
        };
        let mut feed = build_role_feed(&input);
        clip_feed(&mut feed, 50, None, None);
        let turn = &feed.turns[0];
        assert_eq!(turn.steps.len(), 1);
        assert_eq!(turn.steps[0].kind, "command");
        assert_eq!(feed.notices.len(), 1);
        assert_eq!(feed.notices[0].text, "派工单已写入");
    }

    /// 回归：带角色归属的框架事件（`[调度器@test]` / `[错误@test]`）只进该角色窗口，
    /// 全局事件（阶段/状态流转、任务级失败）三个窗口都看得到；测试失败不能混进开发窗口。
    #[test]
    fn role_scoped_events_only_reach_their_own_window() {
        let raw = [
            "- 2027-01-02 15:58:00 [调度器] 状态：检查中 → 测试中",
            "- 2027-01-02 15:58:10 [调度器@test] 测试会话已建立",
            "- 2027-01-02 15:58:13 [错误@test] 测试执行失败（额度/配额耗尽）",
            "- 2027-01-02 15:58:20 [调度器@pm] PM 检查结论：PASS",
            "- 2027-01-02 15:58:30 [错误] 项目目录不存在",
        ];
        let events: Vec<TimelineEvent> = raw
            .iter()
            .map(|line| crate::timeline::parse_line(line, "task-1").expect("事件行应能解析"))
            .collect();

        let feed_for = |role: &str| {
            let scoped = filter_events_for_role(&events, role);
            build_role_feed(&FeedInput {
                role,
                entries: &[],
                events: &scoped,
                messages: &[],
                created_at: "2027-01-02 15:00:00",
            })
        };

        let dev_texts: Vec<String> = feed_for("dev")
            .notices
            .iter()
            .map(|notice| notice.text.clone())
            .collect();
        assert_eq!(
            dev_texts,
            vec!["状态：检查中 → 测试中", "项目目录不存在"],
            "开发窗口只能看全局事件，测试/PM 专属事件不进来"
        );

        let test_texts: Vec<String> = feed_for("test")
            .notices
            .iter()
            .map(|notice| notice.text.clone())
            .collect();
        assert_eq!(
            test_texts,
            vec![
                "状态：检查中 → 测试中",
                "测试会话已建立",
                "测试执行失败（额度/配额耗尽）",
                "项目目录不存在"
            ],
            "测试窗口应看到自己的事件与全局事件，不该看到 PM 专属事件"
        );
    }

    #[test]
    fn incremental_window_drops_side_channel_events_before_it() {
        let entries = vec![
            entry(
                100,
                json!({"type": "user", "at": at_time("10:04:00"), "source": "user", "text": "新问题"}),
            ),
            entry(
                110,
                json!({"type": "thought", "at": at_time("10:04:05"), "text": "想一想"}),
            ),
            entry(
                120,
                json!({"type": "turn_end", "at": at_time("10:04:10"), "stopReason": "end_turn"}),
            ),
        ];
        let old_event = TimelineEvent {
            task_id: "t".into(),
            at: at_time("09:00:00"),
            kind: "info".into(),
            agent: None,
            text: "很久以前的事件".into(),
            seq: Some(1),
            detail: None,
        };
        let new_event = TimelineEvent {
            task_id: "t".into(),
            at: at_time("10:04:06"),
            kind: "info".into(),
            agent: None,
            text: "本轮事件".into(),
            seq: Some(2),
            detail: None,
        };
        let old_message = ChatMessage {
            role: "event".into(),
            text: "很久以前的框架事件".into(),
            at: at_time("09:00:01"),
            files: Vec::new(),
            images: Vec::new(),
            injected: false,
        };
        let (events, messages) = filter_side_channels_since(
            &[old_event, new_event],
            &[old_message],
            "2026-12-23 10:04:00",
            "2026-12-23 00:00:00",
        );
        let input = FeedInput {
            role: "pm",
            entries: &entries,
            events: &events,
            messages: &messages,
            created_at: "2026-12-23 00:00:00",
        };
        let feed = build_role_feed(&input);
        let turn = &feed.turns[0];
        // 3 条本轮步骤：用户开轮（PM 用户消息不产步骤时是 thought + 本轮事件?）
        // 关键断言：历史事件没有被挂进这一轮，步数远小于历史事件数量。
        assert_eq!(events.len(), 1);
        assert!(messages.is_empty());
        assert_eq!(turn.steps.len(), 2);
        assert!(turn.steps.iter().all(|step| step.text != "很久以前的事件"));
        assert!(turn.steps.iter().any(|step| step.text == "本轮事件"));
        assert_eq!(turn.step_count, 2);
    }

    #[test]
    fn after_offset_keeps_only_new_turns_and_bubbles() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "user", "text": "第一问"}),
            ),
            entry(
                10,
                json!({"type": "agent", "at": at_time("10:00:05"), "text": "第一答"}),
            ),
            entry(
                20,
                json!({"type": "turn_end", "at": at_time("10:00:06"), "stopReason": "end_turn"}),
            ),
            entry(
                30,
                json!({"type": "user", "at": at_time("10:01:00"), "source": "user", "text": "第二问"}),
            ),
            entry(
                40,
                json!({"type": "thought", "at": at_time("10:01:05"), "text": "想"}),
            ),
        ];
        let input = FeedInput {
            role: "dev",
            entries: &entries,
            events: &[],
            messages: &[],
            created_at: "",
        };
        let mut feed = build_role_feed(&input);
        clip_feed(&mut feed, 50, Some(20), None);
        // 只剩 running 的第二轮（第一轮整体在 offset 20 之前已发过）。
        assert_eq!(feed.turns.len(), 1);
        assert_eq!(feed.turns[0].state, "running");
        assert_eq!(feed.bubbles.len(), 1);
        assert_eq!(feed.bubbles[0].text, "第二问");
        assert_eq!(feed.end_offset, 40);
    }

    #[test]
    fn strip_heavy_steps_keeps_count_and_light_steps() {
        let entries = vec![
            entry(
                0,
                json!({"type": "user", "at": at_time("10:00:00"), "source": "framework", "stage": "dev-1", "text": "干活"}),
            ),
            entry(
                10,
                json!({"type": "thought", "at": at_time("10:00:05"), "text": "想"}),
            ),
            entry(
                20,
                json!({"type": "tool_call", "at": at_time("10:00:10"), "toolCallId": "c1", "title": "bash", "kind": "execute", "rawInput": {"command": "ls"}, "rawOutput": "x"}),
            ),
            entry(
                30,
                json!({"type": "turn_end", "at": at_time("10:00:40"), "stopReason": "end_turn"}),
            ),
        ];
        let mut feed = feed_of("dev", &entries);
        assert_eq!(feed.turns[0].step_count, 3);
        strip_heavy_steps(&mut feed);
        let turn = &feed.turns[0];
        // 重步骤被裁掉，但总数保留：折叠行仍显示 3 步。
        assert_eq!(turn.step_count, 3);
        assert_eq!(turn.steps.len(), 1);
        assert_eq!(turn.steps[0].kind, "command");
    }

    #[test]
    fn step_detail_prefers_content_over_terminal_noise() {
        let entries = vec![
            json!({"type": "tool_call", "toolCallId": "c1", "title": "read", "rawInput": {"path": "a.txt"}}),
            json!({"type": "tool_call_update", "toolCallId": "c1", "status": "completed", "rawOutput": {"terminalId": "t1", "output": "file content"}, "content": [{"type": "text", "text": "文件内容在这里"}]}),
        ];
        let detail = step_detail_text(&entries);
        assert!(detail.contains("文件内容在这里"));
    }

    #[test]
    fn step_detail_shows_structured_shell_output_over_tool_description() {
        let entries = vec![
            json!({"type": "tool_call", "toolCallId": "c1", "title": "`exit 3`", "rawInput": {"command": "exit 3"}}),
            json!({
                "type": "tool_call_update",
                "toolCallId": "c1",
                "status": "failed",
                "rawOutput": {"stdout": "部分输出", "stderr": "boom", "exitCode": 3},
                "content": [{"type": "content", "content": {"type": "text", "text": "Runs a shell command"}}]
            }),
        ];
        let detail = step_detail_text(&entries);
        assert!(detail.contains("部分输出"));
        assert!(detail.contains("boom"));
        assert!(detail.contains("Exit Code: 3"));
        assert!(!detail.contains("Runs a shell command"));
    }

    #[test]
    fn normalize_at_converts_t_separator() {
        assert_eq!(normalize_at("2026-12-23T08:48:14"), "2026-12-23 08:48:14");
        assert_eq!(normalize_at("2026-12-23 08:48:14"), "2026-12-23 08:48:14");
    }

    #[test]
    fn clip_feed_limits_newest_turns() {
        let mut entries = Vec::new();
        let mut offset = 0u64;
        for i in 0..5 {
            let at = format!("2026-12-23 10:0{i}:00");
            entries.push(entry(
                offset,
                json!({"type": "user", "at": at, "source": "user", "text": format!("问{i}")}),
            ));
            offset += 10;
            entries.push(entry(
                offset,
                json!({"type": "thought", "at": at, "text": "想一想"}),
            ));
            offset += 10;
            entries.push(entry(
                offset,
                json!({"type": "turn_end", "at": at, "stopReason": "end_turn"}),
            ));
            offset += 10;
        }
        let input = FeedInput {
            role: "dev",
            entries: &entries,
            events: &[],
            messages: &[],
            created_at: "",
        };
        let mut feed = build_role_feed(&input);
        clip_feed(&mut feed, 2, None, None);
        assert_eq!(feed.turns.len(), 2);
        // 只保留最新两轮：问3 / 问4 开的轮。
        assert_eq!(feed.bubbles.len(), 2);
        assert_eq!(feed.bubbles[0].text, "问3");
        assert_eq!(feed.bubbles[1].text, "问4");
    }
}
