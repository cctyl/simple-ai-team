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
    fn truncates_by_chars() {
        assert_eq!(truncate("一二三四", 2), "一二…");
    }
}
