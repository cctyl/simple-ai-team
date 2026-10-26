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
        let regression = "- REQ-001「计数器」：`D:/proj/.ai-team/task-1/docs/iterations/REQ-001/ACCEPTANCE.md`";
        let dev = render(
            DEV_IMPLEMENT,
            &[
                ("TASK_DIR", "D:/proj/.ai-team/task-2"),
                ("WORK_DIR", "D:/proj"),
                ("DOCS_DIR", "D:/proj/.ai-team/task-2/docs/iterations/REQ-002"),
                ("REGRESSION", regression),
            ],
        );
        assert!(dev.contains("REQ-001/ACCEPTANCE.md"));
        assert!(dev.contains("D:/proj"));
        assert!(!dev.contains("{{REGRESSION}}"));
        assert!(!dev.contains("{{WORK_DIR}}"));
        assert!(!dev.contains("{{DOCS_DIR}}"));

        let review = render(
            PM_REVIEW,
            &[
                ("TASK_DIR", "D:/proj/.ai-team/task-2"),
                ("WORK_DIR", "D:/proj"),
                ("DOCS_DIR", "D:/proj/.ai-team/task-2/docs/iterations/REQ-002"),
                ("REGRESSION", regression),
                (
                    "REVIEW_DIR",
                    "D:/proj/.ai-team/task-2/report/iterations/REQ-002",
                ),
                ("REVIEW_NO", "1"),
            ],
        );
        assert!(review.contains("回归检查"));
        assert!(review.contains("REQ-001/ACCEPTANCE.md"));
        assert!(review.contains("report/iterations/REQ-002/REVIEW-1.md"));
        assert!(!review.contains("{{REGRESSION}}"));
        assert!(!review.contains("{{WORK_DIR}}"));

        let kickoff = render(
            PM_KICKOFF,
            &[
                ("TASK_DIR", "D:/proj/.ai-team/task-2"),
                ("WORK_DIR", "D:/proj"),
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

    /// 模板里的占位符必须都能被渲染替换，漏传会原样留在提示词里。
    #[test]
    fn every_template_placeholder_is_provided() {
        let vars = [
            ("TASK_DIR", "T"),
            ("WORK_DIR", "W"),
            ("DOCS_DIR", "D"),
            ("REVIEW_DIR", "R"),
            ("REVIEW_FILE", "F"),
            ("REGRESSION", "G"),
            ("REQ_ID", "Q"),
            ("CHANGE_ID", "C"),
            ("TITLE", "I"),
            ("KIND", "K"),
            ("REASON", "N"),
            ("REQUIREMENT", "U"),
            ("PM_GUIDE", "P"),
            ("HISTORY", "H"),
            ("MESSAGE", "M"),
            ("RECENT", "E"),
            ("STATUS", "S"),
            ("DOC_EDIT_RULE", "1"),
            ("ACTION_RULE", "2"),
            ("CHANGE_RULE", "3"),
            ("REJECT_COUNT", "4"),
            ("REVIEW_NO", "5"),
            ("VERDICT", "PASS"),
        ];
        for template in [
            PM_CHAT,
            PM_KICKOFF,
            PM_DOCS,
            PM_REVIEW,
            PM_RECHECK,
            PM_REVIEW_REMIND,
            PM_PATCH,
            PM_OPS,
            DEV_IMPLEMENT,
            DEV_FIX,
            DEV_PATCH,
        ] {
            let rendered = render(template, &vars);
            assert!(
                !rendered.contains("{{"),
                "模板里还有未替换的占位符：{}",
                rendered
                    .lines()
                    .find(|line| line.contains("{{"))
                    .unwrap_or_default()
            );
        }
    }
}
