//! 提示词模板：编译期内嵌，运行时只做占位符替换。

pub const PM_CHAT: &str = include_str!("../prompts/pm_chat.md");
pub const PM_DOCS: &str = include_str!("../prompts/pm_docs.md");
pub const PM_PROTOTYPE: &str = include_str!("../prompts/pm_prototype.md");
/// 项目说明书（`AGENTS.md`）：PM 通读项目后产出给 AI 的上下文文件。
pub const PM_CONTEXT: &str = include_str!("../prompts/pm_context.md");
pub const PM_REVIEW: &str = include_str!("../prompts/pm_review.md");
pub const PM_RECHECK: &str = include_str!("../prompts/pm_recheck.md");
pub const PM_REVIEW_REMIND: &str = include_str!("../prompts/pm_review_remind.md");
pub const PM_DELIVER: &str = include_str!("../prompts/pm_deliver.md");
pub const DEV_IMPLEMENT: &str = include_str!("../prompts/dev_implement.md");
pub const DEV_FIX: &str = include_str!("../prompts/dev_fix.md");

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
    fn chat_prompt_carries_control_interface() {
        let rendered = render(
            PM_CHAT,
            &[
                ("TASK_DIR", "D:/proj/.ai-team/task-1"),
                ("WORK_DIR", "D:/proj"),
                ("DOCS_DIR", "D:/proj/.ai-team/task-1/docs"),
                ("PROTOTYPE_DIR", "D:/proj/docs/prototype"),
                ("STATUS", "需求讨论中"),
                ("TASK_ID", "task-1"),
                ("CONTROL_URL", "http://127.0.0.1:8787"),
                ("CONTROL_TOKEN", "abc"),
                ("DOC_EDIT_RULE", "RULE-DOC"),
                ("ACTION_RULE", "RULE-ACTION"),
                ("RECENT", "RECENT"),
                ("HISTORY", "HISTORY"),
                ("MESSAGE", "开始开发吧"),
            ],
        );
        assert!(rendered.contains("RULE-DOC"));
        assert!(rendered.contains("RULE-ACTION"));
        assert!(rendered.contains("task-1"));
        assert!(rendered.contains("开始开发吧"));
        assert!(!rendered.contains("{{"));
    }

    #[test]
    fn docs_prompt_points_to_flat_docs_dir() {
        let rendered = render(
            PM_DOCS,
            &[
                ("TASK_DIR", "D:/proj/.ai-team/task-1"),
                ("WORK_DIR", "D:/proj"),
                ("DOCS_DIR", "D:/proj/.ai-team/task-1/docs"),
                ("GOAL", "G"),
            ],
        );
        assert!(rendered.contains("D:/proj/.ai-team/task-1/docs/ACCEPTANCE.md"));
        assert!(!rendered.contains("{{"));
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
            ("ASSIGN_FILE", "AF"),
            ("TITLE", "I"),
            ("REASON", "N"),
            ("HISTORY", "H"),
            ("MESSAGE", "M"),
            ("RECENT", "E"),
            ("STATUS", "S"),
            ("TASK_ID", "T1"),
            ("CONTROL_URL", "U"),
            ("CONTROL_TOKEN", "K"),
            ("DOC_EDIT_RULE", "1"),
            ("ACTION_RULE", "2"),
            ("REJECT_COUNT", "4"),
            ("REVIEW_NO", "5"),
            ("VERDICT", "PASS"),
            ("PROTOTYPE_DIR", "P"),
            ("GOAL", "G"),
            ("REVIEW_LIST", "RL"),
            ("AGENTS_FILE", "A"),
            ("TODAY", "2026-01-01"),
            ("EXISTING_RULE", "X"),
            ("BACKGROUND_RULE", "B"),
            ("REPORT_FILE", "report/REPORT-1.md"),
            ("PREV_REPORT_FILE", "report/REPORT-1.md"),
            ("FIRST_REPORT_FILE", "report/REPORT-1.md"),
        ];
        for template in [
            PM_CHAT,
            PM_DOCS,
            PM_PROTOTYPE,
            PM_CONTEXT,
            PM_REVIEW,
            PM_RECHECK,
            PM_REVIEW_REMIND,
            PM_DELIVER,
            DEV_IMPLEMENT,
            DEV_FIX,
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
