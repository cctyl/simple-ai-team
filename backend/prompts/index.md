# 提示词索引

本目录下所有 `.md` 都是**运行时会发给 CLI 的提示词模板**，经 `backend/src/prompts.rs` 的 `include_str!` 编译期内嵌，`render()` 只做 `{{KEY}}` 替换。改完模板需重新编译后端（`cargo build`）才生效，并跑 `cargo test every_template_placeholder_is_provided` 保证占位符不漏。

**维护规则：新增、修改、删除任何模板文件，必须同步更新本索引。**

## 主模板（每个阶段一份固定正文）

| 文件 | 用途 | 占位符 | 使用位置 |
| --- | --- | --- | --- |
| `pm_chat.md` | PM 聊天 / 只读问答入口 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `PROTOTYPE_DIR` `STATUS` `TASK_ID` `CONTROL_URL` `CONTROL_TOKEN` `DOC_EDIT_RULE` `ACTION_RULE` `GOAL_NOTE` `PLAN_NOTE` `SKILL_BRIEF` `RECENT` `HISTORY` `MESSAGE` | `orchestrator.rs::chat_inner`，每轮聊天整体重渲染 |
| `pm_docs.md` | 生成三份需求文档，并额外产出复杂任务的测试用例 `TESTS.md` | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `GOAL` | 文档生成阶段，校验失败重试时配合 `retry_docs.md` |
| `pm_prototype.md` | 生成原型交接包（HTML + tokens.css + DESIGN.md） | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `PROTOTYPE_DIR` `GOAL` | 原型生成阶段，校验失败重试时配合 `retry_prototype.md` |
| `pm_context.md` | 生成/更新项目 `AGENTS.md` | `WORK_DIR` `AGENTS_FILE` `EXISTING_RULE` | 说明书阶段，校验失败重试时配合 `retry_context.md` |
| `pm_review.md` | PM 验收检查并写 `REVIEW-n.md`；有执行清单时只判当前步；按 `TESTS.md` 逐条执行测试用例并写「测试用例执行」表；这是审计/裁定记录，不是给开发的施工单；截图类 AC 必须检查界面元素完整性 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `ASSIGN_FILE` `REPORT_FILE` `PREV_REPORT_FILE` `PREV_REVIEW_FILE` `REVIEW_DIR` `REVIEW_NO` `VERDICT` `STEP_SCOPE` | 验收阶段 |
| `pm_replan.md` | 检查不通过后的规划：在 `REVIEW-n.md` 里写四节《本轮开发指令》（本轮只做 / 怎么做 / 验收 / 不要做，≤1,200 字）和 `## 决策依据（审计）`，并决定打回/结束；可修订写错的 `TESTS.md`（须留痕） | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `ASSIGN_FILE` `REVIEW_FILE` `REPORT_FILE` `PREV_REVIEW_FILE` `PREV_REPORT_FILE` `GOAL` | 验收不通过后、开发修复前 |
| `pm_recheck.md` | 未解析到 CHECK 结论时补发格式要求 | `REVIEW_FILE` | 验收阶段补发 |
| `pm_review_remind.md` | 提醒 PM 补写检查报告文件 | `REVIEW_FILE` `REVIEW_NO` `WORK_DIR` | 验收阶段补发 |
| `pm_review_tests_remind.md` | 检查报告缺「测试用例执行」表时要求 PM 逐条补写（TESTS.md 存在才触发） | `TASK_DIR` `WORK_DIR` `REVIEW_FILE` `TESTS_FILE` `MISSING` | 验收阶段自动补写，仍缺则停止 |
| `pm_tests_invalid.md` | TESTS.md 校验不合格时注入检查提示词：本轮按 AC 自查并在「其他建议」写「用例需修订」 | `REASONS` | 检查阶段追加在 `pm_review.md` 渲染结果之后 |
| `test_remind.md` | 测试报告缺失/缺结论时要求测试补写 | `TASK_DIR` `WORK_DIR` `TESTS_FILE` `TEST_FILE` `TEST_NO` | 测试阶段补发一次，仍缺则停止 |
| `pm_test_fail_note.md` | 测试未通过时的规划补充：检查已 PASS 不许改，只决定改代码/改用例/接受风险 | `REVIEW_FILE` `TEST_FILE` `TESTS_FILE` | 测试 FAIL 后追加在 `pm_replan.md` 渲染结果之后 |
| `pm_deliver.md` | 交付后向用户汇报 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `REPORT_FILE` `FIRST_REPORT_FILE` `REVIEW_LIST` | 交付阶段（非目标模式；目标模式由 `pm_goal_check.md` 一并汇报） |
| `pm_goal_check.md` | 目标模式追问：对照目标核对成果，宣告达成（末行 `GOAL: DONE`）或安排下一步；有执行清单时一并注入清单片段 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `GOAL` `PLAN_BLOCK` `RECENT` `HISTORY` | 目标开启时追问一次；此后每个长任务正常结束后追问一次 |
| `pm_plan_check.md` | 执行清单追问：当前步结束后让 PM 派下一步（一次只派一步，只写这一步范围）；完成由框架按检查结论自动标记，PM 不打勾 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `PLAN_BLOCK` `RECENT` `HISTORY` | 清单进行中且无目标时，每个长任务正常结束后追问一次 |
| `dev_implement.md` | 开发首次实现（一页：本轮范围 + 工作目录 + 先读任务书 + 硬约束 + 任务 + 四段报告）；**不含需求文档路径**；任务书「## 硬约束」原文直接注入 | `TASK_DIR` `WORK_DIR` `ASSIGN_FILE` `REPORT_FILE` `HARD_RULES` `STEP_BRIEF` `BACKGROUND_RULE` | 开发实现阶段，渲染后追加 `dev_delivery_boundary.md` |
| `dev_fix.md` | 开发按《本轮开发指令》修复（一页 + 四段报告）；指令、本轮范围与硬约束直接注入，开发不再通读 `REVIEW-n.md`，也不给需求文档 | `WORK_DIR` `ASSIGN_FILE` `REPORT_FILE` `PREV_REPORT_FILE` `REVIEW_FILE` `DEV_INSTRUCTION` `HARD_RULES` `REJECT_COUNT` `STEP_BRIEF` `BACKGROUND_RULE` | 打回修复阶段 |
| `test_exec.md` | 独立测试：用例正文直接注入，按 TC 逐条执行并写 `report/TEST-<n>.md`（表 + CHECK 结论），不改源码/文档/用例 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `TESTS_CONTENT` `ASSIGN_FILE` `TEST_FILE` `TEST_NO` `VERDICT` `SKILL_BRIEF` | 检查 PASS 且存在 `TESTS.md` 时 |

## 片段模板（按运行时状态选择或追加，正文同样只存在于 md）

| 文件 | 用途 | 占位符 | 何时使用 |
| --- | --- | --- | --- |
| `chat_doc_rule_readonly.md` | 只读聊天：禁写文件、只许回答 | `STATUS` | 开发/PM 执行中聊天，填入 `pm_chat.md` 的 `{{DOC_EDIT_RULE}}` |
| `chat_action_rule_readonly.md` | 只读聊天：仅允许 `/control/stop` | `BASE` `TOKEN` | 开发/PM 执行中聊天，填入 `{{ACTION_RULE}}` |
| `chat_doc_rule_writable.md` | 可写聊天：可改文档不改源码 | `STATUS` | 空闲聊天，填入 `{{DOC_EDIT_RULE}}` |
| `chat_goal_note.md` | 目标模式进行中的聊天提醒：不宣布「已完成」，进度以目标追问为准 | `GOAL` | 目标进行中时的聊天（只读/可写聊天都注入），填入 `pm_chat.md` 的 `{{GOAL_NOTE}}`；没有目标时为空串 |
| `chat_plan_note.md` | 执行清单进行中的聊天提醒：当前第几步、验收、上一步证据；清单没做完时不宣布全部完成，派单带 `step` | `PLAN_DONE` `PLAN_TOTAL` `STEP_ID` `STEP_TITLE` `STEP_AC` `STEP_EVIDENCE` | 清单进行中时的聊天，填入 `pm_chat.md` 的 `{{PLAN_NOTE}}`；没有清单时为空串 |
| `control_rule.md` | PM 控制接口完整说明（`/dev` `/plan` `/prototype` `/steps` `/status` `/stop` `/commit`、复杂任务的测试用例约定与返回值语义） | `BASE` `TOKEN` `DOCS_DIR` `TASK_DIR` `TESTS_FILE` `BACKGROUND_RULE` | 空闲聊天，填入 `{{ACTION_RULE}}`；内部嵌套已渲染的 `background_rule.md` |
| `plan_block.md` | 执行清单片段：清单表、进度、当前步与验收、上一步证据、标卡住/改清单的调用方式与规则（**不含打勾命令**） | `BASE` `TOKEN` `PLAN_TABLE` `PLAN_DONE` `PLAN_TOTAL` `STEP_ID` `STEP_TITLE` `STEP_AC` `STEP_EVIDENCE` | 填入 `pm_goal_check.md` / `pm_plan_check.md` 的 `{{PLAN_BLOCK}}`；没有进行中的清单时为空串 |
| `step_brief.md` | 本轮范围片段：第几步 / 共几步、标题、验收、「只做这一步」；同时写进任务书头部与开发提示词 | `STEP_ID` `STEP_TOTAL` `STEP_TITLE` `STEP_AC` | 填入 `dev_implement.md` / `dev_fix.md` 的 `{{STEP_BRIEF}}`；无清单时为空串 |
| `review_step_scope.md` | 检查范围片段：只判当前步，不因后续步未做判不通过 | `STEP_ID` `STEP_TOTAL` `STEP_TITLE` `STEP_AC` | 填入 `pm_review.md` 的 `{{STEP_SCOPE}}`；无清单时为空串 |
| `background_rule.md` | 长跑进程托管规则（精简版，PM 与开发共用一份措辞） | `EXEC_BASE` `TOKEN` | ① 嵌入 `control_rule.md`；② 填入 `dev_implement.md` / `dev_fix.md` 的 `{{BACKGROUND_RULE}}` |
| `retry_docs.md` | 文档校验失败补丁 | `REASON` | 文档生成重试轮（attempt > 0）追加在提示词末尾 |
| `retry_prototype.md` | 原型校验失败补丁 | `REASON` | 原型生成重试轮追加 |
| `retry_context.md` | 说明书校验失败补丁 | `REASON` | 说明书生成重试轮追加 |
| `chat_retry_note.md` | 补答说明 | 无 | 聊天补答轮（retried = true）追加 |
| `dev_delivery_boundary.md` | 开发交付边界（只改源码、不动 docs/input、报告路径） | `WORK_DIR` `TASK_DIR` `REPORT_FILE` | 每次拉起开发，追加在 `dev_implement.md` 渲染结果之后 |
| `chat_image_only_note.md` | 用户只发图片、没写文字时的占位文字 | 无 | `chat.rs::render_for_model`，作为 `MESSAGE` 开头 |
| `chat_image_entry.md` | 图片清单的编号行格式 | `INDEX` `PATH` | `chat.rs::image_list` 逐条渲染，拼入 `chat_image_list.md` 的 `{{IMAGE_ENTRIES}}` |
| `chat_image_list.md` | 图片清单头尾说明（读图工具提醒） | `IMAGE_ENTRIES` | 聊天带图片时拼在 `MESSAGE` 末尾 |
| `context_existing_merge.md` | 说明书已存在：先读再增量合并，不推倒重写 | `BYTES` | 项目 `AGENTS.md` 已存在时填入 `pm_context.md` 的 `{{EXISTING_RULE}}` |
| `context_existing_create.md` | 说明书不存在：直接创建 | 无 | 项目 `AGENTS.md` 不存在时填入 `{{EXISTING_RULE}}` |
| `skill_brief.md` | 技能简介段：清单规则文字（按需读 `SKILL.md`，不用不读） | `SKILL_LIST` | `skills::brief_lines` 生成清单后渲染；空清单整段不注入。PM 填入 `pm_chat.md` 的 `{{SKILL_BRIEF}}`；开发在 `dev_implement.md` / `dev_fix.md` 渲染结果之后追加 |
| `user_cap_reflect.md` | 打回上限后的「用户追问」：以用户口吻要求 PM 停下反思、重写方案、换新开发会话再试 | `REJECTS` | 框架在反思轮用 `chat_injected` 发进聊天（`chat.jsonl` 里带 `injected` 标记），**不是系统提示词**；不注入任何模板 |

## 约定

- 「发不发、发哪份」的运行时判断（只读/可写分支、重试轮次、补答标志）留在 `orchestrator.rs`，**判断逻辑不写进模板**；模板只承载文字。
- 动态量（路径、令牌、接口地址、失败原因、状态名）一律用 `{{KEY}}` 占位符，不允许写死示例值。
- 嵌套渲染顺序固定：先渲染 `background_rule.md`，再作为 `{{BACKGROUND_RULE}}` 嵌入 `control_rule.md`。
- `pm_replan.md` 的 `## 本轮开发指令` 是给开发的施工单，由 `orchestrator.rs::extract_dev_instruction` 提取后注入 `dev_fix.md` 的 `{{DEV_INSTRUCTION}}`；`REVIEW-n.md` 其余部分只作审计，不要求开发通读。
