//! 提示词模板：编译期内嵌，运行时只做占位符替换。

/// 角色规则（每个 ACP 会话仅下发一次；优先 systemPrompt，不支持时作为首条内部消息）。
/// 固定规则从 pm_chat / control_rule / dev_* / test_exec 的固定段合并而来。
pub const BRIEF_PM: &str = include_str!("../prompts/brief_pm.md");
pub const BRIEF_DEV: &str = include_str!("../prompts/brief_dev.md");
pub const BRIEF_TEST: &str = include_str!("../prompts/brief_test.md");
/// 不支持 `systemPrompt` 的 agent（如 pi-acp）把角色规则当普通提示词下发时的外层说明：
/// 明确告知这是会话初始化规则，不要当成用户提问或任务指令去执行。
pub const BRIEF_MERGED: &str = include_str!("../prompts/brief_merged.md");

pub const PM_DOCS: &str = include_str!("../prompts/pm_docs.md");
pub const PM_PROTOTYPE: &str = include_str!("../prompts/pm_prototype.md");
/// 项目说明书（`AGENTS.md`）：PM 通读项目后产出给 AI 的上下文文件。
pub const PM_CONTEXT: &str = include_str!("../prompts/pm_context.md");
pub const PM_REVIEW: &str = include_str!("../prompts/pm_review.md");
/// 检查不通过后的规划环节：PM 在检查报告里写《本轮开发指令》与“下一步”。
pub const PM_REPLAN: &str = include_str!("../prompts/pm_replan.md");
pub const PM_RECHECK: &str = include_str!("../prompts/pm_recheck.md");
pub const PM_REVIEW_REMIND: &str = include_str!("../prompts/pm_review_remind.md");
/// 检查报告缺「测试用例执行」表时要求 PM 补写（TESTS.md 存在才触发）。
pub const PM_REVIEW_TESTS_REMIND: &str = include_str!("../prompts/pm_review_tests_remind.md");
/// TESTS.md 校验不合格时注入检查提示词：本轮按 AC 自查并记录「用例需修订」。
pub const PM_TESTS_INVALID: &str = include_str!("../prompts/pm_tests_invalid.md");
/// 测试报告缺失/缺结论时要求测试补写（只发一次）。
pub const TEST_REMIND: &str = include_str!("../prompts/test_remind.md");
/// 测试未通过时的规划补充说明：检查已 PASS，只针对测试失败做决定。
pub const PM_TEST_FAIL_NOTE: &str = include_str!("../prompts/pm_test_fail_note.md");
pub const PM_DELIVER: &str = include_str!("../prompts/pm_deliver.md");
/// 目标模式：长任务结束后追问 PM「目标达成了吗」，它据此决定派活还是宣告达成。
pub const PM_GOAL_CHECK: &str = include_str!("../prompts/pm_goal_check.md");
/// 执行清单：没有目标模式时，长任务结束后按清单提醒 PM 推进当前步。
pub const PM_PLAN_CHECK: &str = include_str!("../prompts/pm_plan_check.md");
/// 执行清单片段：清单表 + 当前步 + 标卡住/改清单的调用方式。
pub const PLAN_BLOCK: &str = include_str!("../prompts/plan_block.md");
/// 本轮范围片段：第几步 / 共几步、标题、验收、「只做这一步」。
pub const STEP_BRIEF: &str = include_str!("../prompts/step_brief.md");
/// 检查范围片段：有清单时本轮只判当前步，后续步没做不算不通过。
pub const REVIEW_STEP_SCOPE: &str = include_str!("../prompts/review_step_scope.md");
pub const DEV_IMPLEMENT: &str = include_str!("../prompts/dev_implement.md");
pub const DEV_FIX: &str = include_str!("../prompts/dev_fix.md");
/// 独立测试阶段：按 `TESTS.md` 逐条执行并写 `report/TEST-<n>.md`。
pub const TEST_EXEC: &str = include_str!("../prompts/test_exec.md");
/// PM 直接派发的独立测试：不经过开发与检查，按 `TESTS.md` 执行并写 `report/TEST-<n>.md`。
pub const TEST_DIRECT: &str = include_str!("../prompts/test_direct.md");
/// 直接测试完成后把报告交回 PM 分析（给用户方案建议，不交付、不打回）。
pub const PM_TEST_RESULT: &str = include_str!("../prompts/pm_test_result.md");

/// 片段模板：由 orchestrator 按运行时状态选择或追加。正文同样只存在于 md，
/// 代码只负责判断「发不发、发哪份」并填占位符；索引见 backend/prompts/index.md。
/// 目标模式进行中的聊天提醒：PM 在聊天里不许宣布「已完成」，进度以目标追问为准。
/// 执行清单进行中的聊天提醒：清单没做完时不许在聊天里宣布全部完成。
pub const BACKGROUND_RULE: &str = include_str!("../prompts/background_rule.md");
pub const CONTROL_RULE: &str = include_str!("../prompts/control_rule.md");
pub const RETRY_DOCS: &str = include_str!("../prompts/retry_docs.md");
pub const RETRY_PROTOTYPE: &str = include_str!("../prompts/retry_prototype.md");
pub const RETRY_CONTEXT: &str = include_str!("../prompts/retry_context.md");
pub const CHAT_IMAGE_ONLY_NOTE: &str = include_str!("../prompts/chat_image_only_note.md");
pub const CHAT_IMAGE_ENTRY: &str = include_str!("../prompts/chat_image_entry.md");
pub const CHAT_IMAGE_LIST: &str = include_str!("../prompts/chat_image_list.md");
pub const CONTEXT_EXISTING_MERGE: &str = include_str!("../prompts/context_existing_merge.md");
pub const CONTEXT_EXISTING_CREATE: &str = include_str!("../prompts/context_existing_create.md");
/// 技能简介段：清单是运行时数据（`skills::brief_lines`），这里只有固定规则文字。
pub const SKILL_BRIEF: &str = include_str!("../prompts/skill_brief.md");
/// 空清单时的技能段：明确告诉 agent「本项目没启用技能」，
/// 否则被问「你有什么技能」时它会拿自己的内置能力瞎答。
pub const SKILL_NONE: &str = include_str!("../prompts/skill_brief_none.md");
/// 打回到上限后，框架「以用户口吻」发进聊天的那句追问。
///
/// 它不是系统提示词：PM 看到的就是一条普通用户消息（`chat_injected` 只多写
/// 一个 `injected` 标记，不进需求归档），所以措辞必须是用户会说的话。
pub const USER_CAP_REFLECT: &str = include_str!("../prompts/user_cap_reflect.md");
/// 换 PM 会话后把旧聊天记录一次性回放给新会话（仅此一次，不是每轮注入）。
pub const HISTORY_REPLAY: &str = include_str!("../prompts/history_replay.md");
/// 角色信号与 PM 决策通知模板。
pub const ROUND_END_REMIND: &str = include_str!("../prompts/round_end_remind.md");
pub const ROLE_REPORT_MISSING: &str = include_str!("../prompts/role_report_missing.md");
pub const ROLE_ADJUST: &str = include_str!("../prompts/role_adjust.md");
pub const PM_SIGNAL_ACTION_REMIND: &str = include_str!("../prompts/pm_signal_action_remind.md");
pub const PM_REVIEW_FAIL: &str = include_str!("../prompts/pm_review_fail.md");
pub const PM_REVIEW_PASS_NEXT_STEP: &str = include_str!("../prompts/pm_review_pass_next_step.md");
pub const PM_REVIEW_PASS_TEST: &str = include_str!("../prompts/pm_review_pass_test.md");
pub const PM_REVIEW_PASS_DELIVER: &str = include_str!("../prompts/pm_review_pass_deliver.md");
pub const PM_TEST_PASS: &str = include_str!("../prompts/pm_test_pass.md");
pub const PM_TEST_FAIL: &str = include_str!("../prompts/pm_test_fail.md");
pub const PM_SIGNAL_BLOCKED: &str = include_str!("../prompts/pm_signal_blocked.md");
pub const PM_SIGNAL_LEVEL2: &str = include_str!("../prompts/pm_signal_level2.md");

/// 占位符替换：`{{KEY}}` -> value。仅接受调度器生成的内部值，不拼接用户原话。
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (key, value) in vars {
        out = out.replace(&format!("{{{{{key}}}}}"), value);
    }
    out
}

/// 一次「主模板」渲染的完整档案：模板名、注入变量、渲染结果。
///
/// 「提示词」页签靠它回答两个排查问题：这轮发给 agent 的是哪份模板、
/// 每个占位符注入了什么。`text` 是真正发给 agent 的正文；调用方往正文
/// 追加片段模板（如重试原因、交付边界）时直接改 `text`，记录里以
/// 主模板名为准，追加部分在全文里本来就能看到。
#[derive(Clone)]
pub struct RenderedPrompt {
    pub template: &'static str,
    pub vars: Vec<(String, String)>,
    pub text: String,
}

impl RenderedPrompt {
    /// 追加片段（重试原因、交付边界等）：只改正文，档案里的主模板名不变。
    pub fn push_str(&mut self, extra: &str) {
        self.text.push_str(extra);
    }
}

/// 与 [`render`] 相同，但把主模板名与变量一并留档。
pub fn render_meta(name: &'static str, template: &str, vars: &[(&str, &str)]) -> RenderedPrompt {
    RenderedPrompt {
        template: name,
        vars: vars
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        text: render(template, vars),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docs_prompt_points_to_flat_docs_dir() {
        let rendered = render(
            PM_DOCS,
            &[
                ("TASK_DIR", "D:/proj/.ai-team/task-1"),
                ("WORK_DIR", "D:/proj"),
                ("DOCS_DIR", "D:/proj/.ai-team/task-1/docs"),
                ("TESTS_FILE", "D:/proj/.ai-team/task-1/docs/TESTS.md"),
                ("GOAL", "G"),
            ],
        );
        assert!(rendered.contains("D:/proj/.ai-team/task-1/docs/ACCEPTANCE.md"));
        assert!(!rendered.contains("{{"));
    }

    #[test]
    fn replan_prompt_carries_next_step_and_boundaries() {
        let rendered = render(
            PM_REPLAN,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("TESTS_FILE", "D/TESTS.md"),
                ("TEST_FILE", "R/TEST-1.md"),
                ("ASSIGN_FILE", "AF"),
                ("REVIEW_FILE", "RF"),
                ("REPORT_FILE", "RP"),
                ("PREV_REVIEW_FILE", "PRF"),
                ("PREV_REPORT_FILE", "PRP"),
                ("GOAL", "G"),
            ],
        );
        assert!(rendered.contains("## 本轮开发指令"));
        assert!(rendered.contains("## 决策依据（审计）"));
        assert!(rendered.contains("### 本轮只做"));
        assert!(rendered.contains("### 怎么做"));
        assert!(rendered.contains("### 验收"));
        assert!(rendered.contains("### 不要做"));
        assert!(rendered.contains("1,200 字"));
        assert!(rendered.contains("下一步：打回开发"));
        assert!(rendered.contains("下一步：结束任务"));
        assert!(rendered.contains("不要改源码"));
        assert!(!rendered.contains("{{"));
    }

    /// 开发提示词走一页 + 四段报告；报告不再要求八段大表。
    #[test]
    fn dev_prompts_use_four_section_report() {
        let fix = render(
            DEV_FIX,
            &[
                ("REJECT_COUNT", "2"),
                ("DEV_INSTRUCTION", "DI"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("ASSIGN_FILE", "AF"),
                ("REVIEW_FILE", "RF"),
                ("REPORT_FILE", "R"),
                ("PREV_REPORT_FILE", "PR"),
                ("HARD_RULES", "禁止自建工具链"),
                ("BACKGROUND_RULE", "B"),
                ("STEP_BRIEF", "第 1 步"),
            ],
        );
        assert!(!fix.contains("## 对开发指令的落实"));
        assert!(!fix.contains("## 下一轮建议"));
        assert!(!fix.contains("{{"));
        assert!(BRIEF_DEV.contains("## 本轮做了什么"));
        assert!(BRIEF_DEV.contains("## 证据"));
        assert!(BRIEF_DEV.contains("## 没做完 / 卡住"));
        assert!(BRIEF_DEV.contains("## 需要 PM 决定"));
        assert!(BRIEF_DEV.contains("## 做了什么"));
        assert!(BRIEF_DEV.contains("## AC 完成情况"));
        assert!(BRIEF_DEV.contains("## 证据 / 运行方式"));
        assert!(BRIEF_DEV.contains("## 没做完 / 需要 PM 决定"));
        assert!(!BRIEF_DEV.contains("## 下一轮建议"));
        assert!(!BRIEF_DEV.contains("## 完成清单"));

        let implement = render(
            DEV_IMPLEMENT,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("ASSIGN_FILE", "AF"),
                ("REPORT_FILE", "R"),
                ("HARD_RULES", "禁止自建工具链"),
                ("BACKGROUND_RULE", "B"),
            ],
        );
        assert!(implement.contains("DEV: DONE"));
        assert!(implement.contains("R"));
    }

    /// 截图类 AC 必须检查界面元素，不能只凭数值放行。
    #[test]
    fn review_prompt_requires_visual_completeness() {
        let rendered = render(
            PM_REVIEW,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("TESTS_FILE", "D/TESTS.md"),
                ("ASSIGN_FILE", "AF"),
                ("REPORT_FILE", "R"),
                ("PREV_REPORT_FILE", "PR"),
                ("PREV_REVIEW_FILE", "PV"),
                ("REVIEW_DIR", "RD"),
                ("REVIEW_NO", "1"),
                ("VERDICT", "PASS"),
                ("STEP_SCOPE", "SCOPE"),
            ],
        );
        assert!(rendered.contains("截图类 AC"));
        assert!(rendered.contains("软键"));
        assert!(rendered.contains("状态栏"));
        assert!(rendered.contains("数值达标但界面不完整"));
        assert!(!rendered.contains("{{"));
    }

    /// 执行清单：完成由框架按检查结论标记，PM 不再打勾；一次只推进当前步。
    #[test]
    fn plan_prompts_forbid_manual_done_and_split_steps() {
        let block = render(
            PLAN_BLOCK,
            &[
                ("BASE", "http://b/control"),
                ("TOKEN", "tk"),
                ("PLAN_TABLE", "| 1 | 步骤 | AC-1 | 待做 |"),
                ("PLAN_DONE", "1"),
                ("PLAN_TOTAL", "3"),
                ("STEP_ID", "2"),
                ("STEP_TITLE", "实现登录"),
                ("STEP_AC", "AC-2"),
                ("STEP_EVIDENCE", "report/REVIEW-1.md"),
            ],
        );
        assert!(block.contains("http://b/control/steps/2"));
        assert!(block.contains("完成由框架按检查结论自动标记"));
        assert!(block.contains(r#""status":"blocked""#));
        assert!(block.contains("未完成的部分"));
        assert!(
            !block.contains("evidence"),
            "清单片段不该再教 PM 手工打勾带证据"
        );
        assert!(!block.contains("{{"));

        let plan = render(
            PM_PLAN_CHECK,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("PLAN_BLOCK", &block),
                ("RECENT", "E"),
                ("HISTORY", "H"),
            ],
        );
        assert!(plan.contains("一次只派一步"));
        assert!(plan.contains("不要自己调"));
        assert!(!plan.contains("{{"));
    }

    /// 复杂任务必须先拆执行清单，简单任务才直接派单；这条判据写死在聊天主提示词里。
    #[test]
    fn chat_prompt_gates_complex_tasks_behind_plan() {
        assert!(BRIEF_PM.contains("会不会跑第二轮"));
        assert!(BRIEF_PM.contains("根因不明"));
        assert!(BRIEF_PM.contains("拿不准按复杂处理"));
        assert!(BRIEF_PM.contains("已知道改哪里"));
        assert!(CONTROL_RULE.contains("根因不明要先复现/定位"));
    }

    /// 复杂任务必须随需求一起写测试用例，检查阶段必须逐条执行。
    #[test]
    fn complex_tasks_require_written_test_cases() {
        for template in [BRIEF_PM, PM_DOCS, PM_REVIEW, PM_REPLAN, CONTROL_RULE] {
            assert!(
                template.contains("TESTS_FILE"),
                "模板没有给测试用例的绝对路径占位符：{:?}",
                &template[..template.len().min(40)]
            );
        }
        assert!(PM_DOCS.contains("TC-1"));
        assert!(PM_REVIEW.contains("测试用例执行"));
        assert!(CONTROL_RULE.contains("TC-<n>"));
        assert!(PM_REPLAN.contains("放宽 AC"));
    }

    /// 开发提示词直接注入任务书「硬约束」，不再只丢一条任务书路径。
    #[test]
    fn dev_prompts_inject_hard_rules() {
        assert!(DEV_IMPLEMENT.contains("{{HARD_RULES}}"));
        assert!(DEV_FIX.contains("{{HARD_RULES}}"));
        assert!(CONTROL_RULE.contains("硬约束"));
        assert!(CONTROL_RULE.contains("new_session: true"));
    }

    /// 报告必须在「没做完」时也落盘：这条规则在精简提示词时被删过，
    /// 结果是长任务开发跑到底也不写报告，框架永远进不了检查/测试。
    #[test]
    fn dev_prompts_require_report_even_when_unfinished() {
        assert!(BRIEF_DEV.contains("无论有没有做完"));
        assert!(BRIEF_DEV.contains("没写报告就等于本轮没发生"));
        assert!(BRIEF_DEV.contains("无论有没有修完"));
        assert!(BRIEF_DEV.contains("无论有没有做完（修复轮即无论有没有修完）"));
        assert!(DEV_IMPLEMENT.contains("{{REPORT_FILE}}"));
        assert!(DEV_FIX.contains("{{REPORT_FILE}}"));
    }

    /// 测试阶段提示词：用例正文直接注入、逐条执行、只写测试报告、结论行固定。
    #[test]
    fn test_stage_prompt_executes_each_case() {
        assert!(TEST_EXEC.contains("逐条"));
        assert!(TEST_EXEC.contains("TESTS.md"));
        assert!(TEST_EXEC.contains("CHECK: PASS"));
        assert!(TEST_REMIND.contains("{{TEST_FILE}}"));
        assert!(PM_TEST_FAIL_NOTE.contains("不要改它"));
    }

    /// PM 直接派发的测试：不引用任务书、不引用开发/检查报告；结果回合只分析不交付。
    #[test]
    fn direct_test_prompts_are_self_contained() {
        let direct = render(
            TEST_DIRECT,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("TESTS_FILE", "T/TESTS.md"),
                ("TESTS_CONTENT", "- 把首页点一遍"),
                ("TEST_FILE", "T/TEST-1.md"),
                ("TEST_NO", "1"),
            ],
        );
        assert!(direct.contains("T/TESTS.md"));
        assert!(direct.contains("- 把首页点一遍"));
        assert!(direct.contains("CHECK: PASS"));
        assert!(!direct.contains("{{"));
        assert!(!direct.contains("ASSIGN"));
        for forbidden in ["REPORT", "REVIEW", "检查报告", "开发报告"] {
            assert!(
                !direct.contains(forbidden),
                "直接测试提示词不该出现 {forbidden}"
            );
        }

        let result = render(
            PM_TEST_RESULT,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("TESTS_FILE", "T/TESTS.md"),
                ("TEST_FILE", "T/TEST-1.md"),
                ("VERDICT", "不通过（CHECK: FAIL）"),
            ],
        );
        assert!(result.contains("T/TEST-1.md"));
        assert!(result.contains("不通过（CHECK: FAIL）"));
        assert!(result.contains("请接收结果"));
        assert!(result.contains("不要宣称任务已完成"));
        assert!(!result.contains("{{"));
    }

    /// 信号流程：开发/测试规则必须教 curl 调用，PM 通知模板必须要求调接口。
    #[test]
    fn signal_prompts_point_at_fixed_endpoint() {
        for tpl in [BRIEF_DEV, BRIEF_TEST] {
            assert!(tpl.contains("{{SIGNAL_BASE}}"));
            assert!(tpl.contains("{{SIGNAL_TOKEN}}"));
            assert!(tpl.contains("blocked"));
            assert!(tpl.contains("done"));
        }
        for tpl in [
            PM_REVIEW_FAIL,
            PM_REVIEW_PASS_NEXT_STEP,
            PM_REVIEW_PASS_TEST,
            PM_REVIEW_PASS_DELIVER,
            PM_TEST_PASS,
            PM_TEST_FAIL,
        ] {
            assert!(tpl.contains("/control/") || tpl.contains("`/control/"));
        }
        assert!(CONTROL_RULE.contains("/deliver"));
        assert!(CONTROL_RULE.contains("/adjust"));
    }

    /// 测试用例硬校验用的两个补写/注入模板必须存在且占位符正确。
    #[test]
    fn tests_enforcement_prompts_are_present() {
        assert!(PM_REVIEW_TESTS_REMIND.contains("{{MISSING}}"));
        assert!(PM_REVIEW_TESTS_REMIND.contains("测试用例执行"));
        assert!(PM_TESTS_INVALID.contains("{{REASONS}}"));
        assert!(PM_TESTS_INVALID.contains("用例需修订"));
    }

    /// 会话首条消息模板：规则在前、本轮指令在后，两段用分隔说明隔开。
    #[test]
    fn brief_merged_keeps_rules_before_prompt() {
        let merged = render(
            BRIEF_MERGED,
            &[("BRIEF", "规则正文"), ("PROMPT", "实现登录")],
        );
        assert!(merged.contains("不是用户提问"));
        assert!(merged.contains("本轮正式指令"));
        let rules = merged.find("规则正文").expect("规则正文在场");
        let prompt = merged.find("实现登录").expect("指令在场");
        assert!(rules < prompt, "规则必须排在指令前面");
        assert!(!merged.contains("{{"));
    }

    #[test]
    fn every_template_placeholder_is_provided() {
        let vars = [
            ("TASK_DIR", "T"),
            ("WORK_DIR", "W"),
            ("DOCS_DIR", "D"),
            ("TESTS_FILE", "D/TESTS.md"),
            ("TESTS_CONTENT", "# 测试用例\n- TC-1：登录后能进列表"),
            ("REVIEW_DIR", "R"),
            ("REVIEW_FILE", "F"),
            ("DEV_INSTRUCTION", "DI"),
            ("PREV_REVIEW_FILE", "PF"),
            ("PREV_REPORT_FILE", "PR"),
            ("ASSIGN_FILE", "AF"),
            ("TITLE", "I"),
            ("REASON", "N"),
            ("HISTORY", "H"),
            ("MESSAGE", "M"),
            ("PROMPT", "本轮正式指令"),
            ("RECENT", "E"),
            ("STATUS", "S"),
            ("TASK_ID", "T1"),
            ("CONTROL_URL", "U"),
            ("CONTROL_TOKEN", "K"),
            ("DOC_EDIT_RULE", "1"),
            ("ACTION_RULE", "2"),
            ("GOAL_NOTE", "G"),
            ("PLAN_NOTE", "P"),
            ("SKILL_BRIEF", "3"),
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
            ("CONTROL_RULE", "C"),
            ("REPORT_FILE", "report/REPORT-1.md"),
            ("HARD_RULES", "禁止自建工具链"),
            ("PREV_REPORT_FILE", "report/REPORT-1.md"),
            ("FIRST_REPORT_FILE", "report/REPORT-1.md"),
            ("BASE", "http://base"),
            ("EXEC_BASE", "http://base/exec"),
            ("TOKEN", "tk"),
            ("BYTES", "123"),
            ("INDEX", "1"),
            ("PATH", "p.png"),
            ("MISSING", "TC-2"),
            ("REASONS", "TESTS.md 不合格"),
            ("TEST_FILE", "T/TEST-1.md"),
            ("TEST_NO", "1"),
            ("IMAGE_ENTRIES", "1. p.png\n"),
            (
                "SKILL_LIST",
                "- tdd — 先写测试（D:/p/.ai-team/skills/tdd/SKILL.md）",
            ),
            ("PLAN_BLOCK", "PLAN-BLOCK"),
            ("STEP_BRIEF", "STEP-BRIEF"),
            ("STEP_SCOPE", "STEP-SCOPE"),
            ("PLAN_TABLE", "| 1 | 步骤 | AC-1 | 待做 |"),
            ("PLAN_DONE", "1"),
            ("PLAN_TOTAL", "3"),
            ("STEP_ID", "2"),
            ("STEP_TOTAL", "3"),
            ("STEP_TITLE", "实现登录"),
            ("STEP_AC", "AC-2"),
            ("STEP_EVIDENCE", "report/REVIEW-1.md"),
            ("DONE", "1"),
            ("TOTAL", "3"),
            ("REJECTS", "3"),
            ("BRIEF", "规则正文"),
            ("SIGNAL_BASE", "http://base/signal"),
            ("SIGNAL_TOKEN", "sig"),
            ("ROLE_LABEL", "开发"),
            ("KIND", "环境问题"),
            ("ACTIONS", "1. 跑了构建"),
            ("REPORT_STATE", "report/REPORT-1.md 不存在"),
            ("ADJUST_FILE", "assign/ADJUST-1.md"),
            ("MAX_REJECT", "3"),
        ];
        for template in [
            BRIEF_PM,
            BRIEF_DEV,
            BRIEF_TEST,
            BRIEF_MERGED,
            PM_DOCS,
            PM_PROTOTYPE,
            PM_CONTEXT,
            PM_REVIEW,
            PM_REPLAN,
            PM_RECHECK,
            PM_REVIEW_REMIND,
            PM_REVIEW_TESTS_REMIND,
            PM_TESTS_INVALID,
            TEST_EXEC,
            TEST_DIRECT,
            PM_TEST_RESULT,
            TEST_REMIND,
            PM_TEST_FAIL_NOTE,
            PM_DELIVER,
            PM_GOAL_CHECK,
            PM_PLAN_CHECK,
            PLAN_BLOCK,
            STEP_BRIEF,
            REVIEW_STEP_SCOPE,
            DEV_IMPLEMENT,
            DEV_FIX,
            BACKGROUND_RULE,
            CONTROL_RULE,
            RETRY_DOCS,
            RETRY_PROTOTYPE,
            RETRY_CONTEXT,
            CHAT_IMAGE_ONLY_NOTE,
            CHAT_IMAGE_ENTRY,
            CHAT_IMAGE_LIST,
            CONTEXT_EXISTING_MERGE,
            CONTEXT_EXISTING_CREATE,
            HISTORY_REPLAY,
            SKILL_BRIEF,
            SKILL_NONE,
            USER_CAP_REFLECT,
            ROUND_END_REMIND,
            ROLE_REPORT_MISSING,
            ROLE_ADJUST,
            PM_SIGNAL_ACTION_REMIND,
            PM_REVIEW_FAIL,
            PM_REVIEW_PASS_NEXT_STEP,
            PM_REVIEW_PASS_TEST,
            PM_REVIEW_PASS_DELIVER,
            PM_TEST_PASS,
            PM_TEST_FAIL,
            PM_SIGNAL_BLOCKED,
            PM_SIGNAL_LEVEL2,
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

    /// 片段模板渲染冒烟检查：关键标记出现、嵌套的背景规则成功嵌入。
    #[test]
    fn fragment_templates_render_key_markers() {
        let bg = render(
            BACKGROUND_RULE,
            &[("EXEC_BASE", "http://b/exec"), ("TOKEN", "tk")],
        );
        assert!(bg.contains("http://b/exec"));
        assert!(bg.contains("X-AiTeam-Token: tk"));
        assert!(!bg.contains("{{"));

        let control = render(
            CONTROL_RULE,
            &[
                ("BASE", "http://b"),
                ("TOKEN", "tk"),
                ("DOCS_DIR", "D"),
                ("TASK_DIR", "T"),
                ("TESTS_FILE", "T/D/TESTS.md"),
                ("BACKGROUND_RULE", &bg),
            ],
        );
        assert!(control.contains("# 控制接口（你唯一的执行方式）"));
        assert!(control.contains("-X POST http://b/dev"));
        assert!(control.contains("判定标准只有一条"));
        assert!(!control.contains("{{"));
    }

    /// 开发只看任务书：需求文档、用户原话、用例都不进开发提示词。
    #[test]
    fn dev_prompts_do_not_reference_requirement_docs() {
        for template in [DEV_IMPLEMENT, DEV_FIX] {
            for forbidden in [
                "REQUIREMENT",
                "ACCEPTANCE",
                "HANDOFF",
                "DOCS_DIR",
                "用户原话",
            ] {
                assert!(
                    !template.contains(forbidden),
                    "开发提示词不该出现 {forbidden}（实测会诱导它去读文档）"
                );
            }
            assert!(template.contains("{{STEP_BRIEF}}"));
        }
    }

    /// 本轮范围片段：条数与验收直接可读，且要求只做这一步。
    #[test]
    fn step_brief_names_the_current_step() {
        let brief = render(
            STEP_BRIEF,
            &[
                ("STEP_ID", "2"),
                ("STEP_TOTAL", "5"),
                ("STEP_TITLE", "删除班级带二次确认"),
                ("STEP_AC", "AC-3"),
            ],
        );
        assert!(brief.contains("第 2 步 / 共 5 步"));
        assert!(brief.contains("删除班级带二次确认"));
        assert!(brief.contains("AC-3"));
        assert!(brief.contains("只做这一步"));
        assert!(!brief.contains("{{"));

        let scope = render(
            REVIEW_STEP_SCOPE,
            &[
                ("STEP_ID", "2"),
                ("STEP_TOTAL", "5"),
                ("STEP_TITLE", "删除班级带二次确认"),
                ("STEP_AC", "AC-3"),
            ],
        );
        assert!(scope.contains("只判定这一步"));
        assert!(scope.contains("不能因为整个功能没做完就判不通过"));
        assert!(!scope.contains("{{"));
    }

    /// 测试只吃用例：开发报告、检查报告不许进入测试的输入。
    ///
    /// 实测把报告路径递给测试，它就会去读（`[test] read REPORT-2.md`），
    /// 于是「独立验收」被开发的自述污染。
    #[test]
    fn test_prompt_never_mentions_dev_or_review_reports() {
        let exec = render(
            TEST_EXEC,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("DOCS_DIR", "D"),
                ("TESTS_CONTENT", "# 测试用例\n- TC-1：登录后能进列表"),
                ("ASSIGN_FILE", "T/A.md"),
                ("TEST_FILE", "T/TEST-1.md"),
                ("TEST_NO", "1"),
                ("SKILL_BRIEF", "S"),
            ],
        );
        assert!(
            exec.contains("D/TESTS.md"),
            "测试提示词必须给出测试用例文件的绝对路径：{exec}"
        );
        for forbidden in ["REPORT", "REVIEW", "检查报告", "开发报告"] {
            assert!(
                !exec.contains(forbidden),
                "测试提示词不该出现 {forbidden}，实测会诱导测试去读报告"
            );
        }

        let remind = render(
            TEST_REMIND,
            &[
                ("TASK_DIR", "T"),
                ("WORK_DIR", "W"),
                ("TESTS_FILE", "T/TESTS.md"),
                ("TEST_FILE", "T/TEST-1.md"),
                ("TEST_NO", "1"),
            ],
        );
        assert!(remind.contains("T/TESTS.md"));
        assert!(!remind.contains("{{"));
        assert!(!remind.contains("REVIEW"));
        assert!(!remind.contains("REPORT"));
    }

    /// 「卡住就标 blocked 停下等用户」必须出现在每一条会催 PM 调接口的通知里。
    ///
    /// 之前只有清单追问模板提到 blocked，检查 FAIL / 信号通知没给这个出口，
    /// PM 只能按提示词「做不下去就在聊天里说明」回文字，被框架当成停摆。
    #[test]
    fn notice_templates_offer_blocked_exit() {
        for (name, template) in [
            ("pm_review_fail", PM_REVIEW_FAIL),
            ("pm_signal_action_remind", PM_SIGNAL_ACTION_REMIND),
            ("pm_signal_blocked", PM_SIGNAL_BLOCKED),
            ("pm_test_fail", PM_TEST_FAIL),
            ("pm_goal_check", PM_GOAL_CHECK),
            ("pm_plan_check", PM_PLAN_CHECK),
            ("control_rule", CONTROL_RULE),
        ] {
            assert!(
                template.contains("/blocked"),
                "{name} 没给「卡住就标 blocked 停下等用户」的出口"
            );
        }
    }
}
