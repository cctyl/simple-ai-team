//! 提示词模板：编译期内嵌，运行时只做占位符替换。

pub const PM_CHAT: &str = include_str!("../prompts/pm_chat.md");
pub const PM_KICKOFF: &str = include_str!("../prompts/pm_kickoff.md");
pub const PM_DOCS: &str = include_str!("../prompts/pm_docs.md");
pub const PM_REVIEW: &str = include_str!("../prompts/pm_review.md");
pub const PM_RECHECK: &str = include_str!("../prompts/pm_recheck.md");
pub const PM_REVIEW_REMIND: &str = include_str!("../prompts/pm_review_remind.md");
pub const PM_PATCH: &str = include_str!("../prompts/pm_patch.md");
pub const PM_OPS: &str = include_str!("../prompts/pm_ops.md");
pub const DEV_IMPLEMENT: &str = include_str!("../prompts/dev_implement.md");
pub const DEV_FIX: &str = include_str!("../prompts/dev_fix.md");
pub const DEV_PATCH: &str = include_str!("../prompts/dev_patch.md");

/// 占位符替换：`{{KEY}}` -> value。仅接受调度器生成的内部值，不拼接用户原话。
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, value) in vars {
        out = out.replace(&format!("{{{{{key}}}}}"), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_and_review_prompts_include_regression_context() {
        let regression = "- REQ-001「计数器」：`docs/iterations/REQ-001/ACCEPTANCE.md`";
        let dev = render(
            DEV_IMPLEMENT,
            &[
                ("TASK_DIR", "task"),
                ("DOCS_DIR", "docs/iterations/REQ-002"),
                ("REGRESSION", regression),
            ],
        );
        assert!(dev.contains("REQ-001/ACCEPTANCE.md"));
        assert!(!dev.contains("{{REGRESSION}}"));

        let review = render(
            PM_REVIEW,
            &[
                ("TASK_DIR", "task"),
                ("DOCS_DIR", "docs/iterations/REQ-002"),
                ("REGRESSION", regression),
                ("REVIEW_DIR", "report/iterations/REQ-002"),
                ("REVIEW_NO", "1"),
            ],
        );
        assert!(review.contains("回归检查"));
        assert!(review.contains("REQ-001/ACCEPTANCE.md"));
        assert!(review.contains("report/iterations/REQ-002/REVIEW-1.md"));
        assert!(!review.contains("{{REGRESSION}}"));

        let kickoff = render(
            PM_KICKOFF,
            &[
                ("TASK_DIR", "task"),
                ("REQ_ID", "REQ-002"),
                ("TITLE", "增加导出"),
                ("KIND", "新需求"),
                ("REQUIREMENT", "增加导出功能"),
                ("HISTORY", "用户：增加导出"),
            ],
        );
        assert!(kickoff.contains("REQ-002"));
        assert!(kickoff.contains("增加导出功能"));
        assert!(!kickoff.contains("{{REQ_ID}}"));
        assert!(!kickoff.contains("{{REQUIREMENT}}"));
    }
}
