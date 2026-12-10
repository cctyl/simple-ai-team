//! 机器可判定的输出协议：结论行、完成标记、文本工具。

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckVerdict {
    Pass,
    Fail,
}

impl CheckVerdict {
    pub fn label(self) -> &'static str {
        match self {
            CheckVerdict::Pass => "通过",
            CheckVerdict::Fail => "不通过",
        }
    }
}

/// 从文本里解析 `CHECK: PASS` / `CHECK: FAIL`（从后往前找，容忍大小写与空白）。
pub fn parse_check_verdict(text: &str) -> Option<CheckVerdict> {
    for line in text.lines().rev() {
        let normalized = line
            .trim()
            .trim_matches('`')
            .trim_matches('*')
            .trim()
            .to_ascii_uppercase();
        if !normalized.contains("CHECK") {
            continue;
        }
        // 先判 FAIL，避免 "CHECK: FAIL" 被其他规则误伤。
        if normalized.contains("FAIL") || normalized.contains("不通过") {
            return Some(CheckVerdict::Fail);
        }
        if normalized.contains("PASS") || normalized.contains("通过") {
            return Some(CheckVerdict::Pass);
        }
    }
    None
}

/// 优先从检查报告文件里取结论，取不到再由调用方回退到 stdout。
pub fn verdict_from_file(path: &Path) -> Option<CheckVerdict> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_check_verdict(&text)
}

/// 判断文本里是否出现某个完成标记（如 `DOCS: DONE`）。
pub fn has_marker(text: &str, marker: &str) -> bool {
    text.to_ascii_uppercase()
        .contains(&marker.to_ascii_uppercase())
}

/// 检查不通过后，PM 规划环节给出的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextStep {
    /// 打回开发，按检查报告里的“下一轮安排”修。
    Fix,
    /// 结束当前任务，不再启动开发。
    End,
}

/// 从检查报告里解析 `下一步：打回开发` / `下一步：结束任务`。
///
/// 从后往前找最后一个有效行，容忍全角冒号、空白、反引号与加粗包裹。
/// 没有写或写了无法识别的值时返回 `None`，由调用方决定默认行为。
pub fn parse_next_step(text: &str) -> Option<NextStep> {
    for line in text.lines().rev() {
        let normalized = line.trim().trim_matches('`').trim_matches('*').trim();
        if !normalized.contains("下一步") {
            continue;
        }
        let after = normalized
            .split_once("下一步")
            .map(|(_, rest)| rest)
            .unwrap_or("");
        let after =
            after.trim_start_matches(|ch: char| ch == ':' || ch == '：' || ch.is_whitespace());
        // 先判“结束任务”，避免同一行同时提到两者时误判成打回。
        if after.contains("结束任务") {
            return Some(NextStep::End);
        }
        if after.contains("打回开发") {
            return Some(NextStep::Fix);
        }
    }
    None
}

/// 目标模式的达成标记。PM 判定目标达成时，回复的最后一行必须单独输出它。
pub const GOAL_DONE: &str = "GOAL: DONE";

/// 某一行是不是达成标记行：容忍大小写、首尾空白与常见的引号/加粗包裹。
fn is_goal_done_line(line: &str) -> bool {
    let normalized = line
        .trim()
        .trim_matches('`')
        .trim_matches('*')
        .trim_matches('"')
        .trim()
        .to_ascii_uppercase();
    normalized == GOAL_DONE
}

/// PM 最终回复是否宣告「目标已达成」。
///
/// 只认最后一行：正文里顺口提到 `GOAL: DONE` 不算，避免把解释性文字误判成结论。
pub fn goal_done(text: &str) -> bool {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .is_some_and(is_goal_done_line)
}

/// 剥掉末尾的达成标记行，返回给用户看的正文。
///
/// 标记是框架与 PM 之间的协议，不进聊天记录：用户看到的应该是成果汇报，
/// 而不是一行给机器读的结论。
pub fn strip_goal_marker(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let Some(last) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return String::new();
    };
    if is_goal_done_line(lines[last]) {
        lines[..last].join("\n").trim().to_string()
    } else {
        text.trim().to_string()
    }
}

/// 按字符截断，避免切坏中文。
pub fn truncate(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// 取第一行非空内容并截断，用于任务标题。
#[allow(dead_code)]
pub fn first_meaningful_line(text: &str, max_chars: usize) -> String {
    for line in text.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches('#')
            .trim_start_matches(['-', '*', '>', ' '])
            .trim();
        if !trimmed.is_empty() {
            return truncate(trimmed, max_chars);
        }
    }
    "未命名任务".to_string()
}

/// 单行压缩：把多行文本压成一行，便于放进时间线。
pub fn one_line(text: &str, max_chars: usize) -> String {
    let flattened = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&flattened, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_verdict_from_tail() {
        let text = "## 逐条判定\n- AC-1 通过\n\nCHECK: PASS\n";
        assert_eq!(parse_check_verdict(text), Some(CheckVerdict::Pass));
        assert_eq!(
            parse_check_verdict("结论：CHECK: FAIL"),
            Some(CheckVerdict::Fail)
        );
        assert_eq!(parse_check_verdict("没有结论"), None);
    }

    #[test]
    fn parses_next_step_before_check_line() {
        let fix = "## 下一轮安排\n\n下一步：打回开发\n\nCHECK: FAIL\n";
        assert_eq!(parse_next_step(fix), Some(NextStep::Fix));

        let end = "## 下一轮安排\n\n**下一步：结束任务**\n\nCHECK: FAIL\n";
        assert_eq!(parse_next_step(end), Some(NextStep::End));

        // 全角冒号、半角冒号、前后空白都容忍。
        assert_eq!(
            parse_next_step("  下一步：  打回开发  \nCHECK: FAIL"),
            Some(NextStep::Fix)
        );
        assert_eq!(
            parse_next_step("下一步: 结束任务\nCHECK: FAIL"),
            Some(NextStep::End)
        );
    }

    /// 取最后一个有效行；无关文本与缺失都返回 None。
    #[test]
    fn next_step_uses_last_valid_line_and_defaults_to_none() {
        let text = "下一步：打回开发\n下一步：结束任务\nCHECK: FAIL";
        assert_eq!(parse_next_step(text), Some(NextStep::End));
        assert_eq!(parse_next_step("下一步：再看看\nCHECK: FAIL"), None);
        assert_eq!(parse_next_step("没有下一步\nCHECK: FAIL"), None);
        assert_eq!(parse_next_step(""), None);
    }

    #[test]
    fn truncates_by_chars() {
        assert_eq!(truncate("一二三四", 2), "一二…");
    }

    /// 达成标记只看最后一行，容忍包裹符号；正文里提到不算。
    #[test]
    fn goal_done_reads_only_the_last_line() {
        assert!(goal_done("做完了，以下是成果\n\nGOAL: DONE"));
        assert!(goal_done("做完了\n\n`goal: done`\n"));
        assert!(!goal_done("GOAL: DONE 这个标记我等下再输出\n还有一段正文"));
        assert!(!goal_done("还没做完"));
        assert!(!goal_done(""));
    }

    /// 标记行要从给用户看的正文里剥掉，其余内容原样保留。
    #[test]
    fn goal_marker_is_stripped_from_visible_text() {
        assert_eq!(
            strip_goal_marker("第一段\n\n第二段\n\nGOAL: DONE"),
            "第一段\n\n第二段"
        );
        assert_eq!(strip_goal_marker("GOAL: DONE"), "");
        assert_eq!(strip_goal_marker("还没做完"), "还没做完");
    }
}
