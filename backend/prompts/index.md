# 提示词模板索引

所有发给 CLI/ACP agent 的提示词正文只能存在于本目录的 `.md` 模板中，代码通过 `prompts.rs` 的 `include_str!` 内嵌并做 `{{KEY}}` 替换。新增/修改/删除模板必须同步本索引，并跑 `cargo test every_template_placeholder_is_provided`。

## 角色规则（每个 ACP 会话仅下发一次）

| 模板 | 用途 | 占位符 | 使用时机 |
|---|---|---|---|
| `brief_pm.md` | PM 固定规则：职责、控制接口、目录、行为约束、技能 | `CONTROL_RULE` `SKILL_BRIEF` `TASK_DIR` `WORK_DIR` `DOCS_DIR` `PROTOTYPE_DIR` `TESTS_FILE` `TASK_ID` `CONTROL_URL` `CONTROL_TOKEN` | 新建 PM ACP 会话时下发一次：agent 支持 `sessionCapabilities.systemPrompt` 则随 `session/new` 以 append 传入，否则并入会话首条消息；压缩后（非 systemPrompt 会话）挂到下一条 prompt 重发 |
| `brief_dev.md` | 开发角色固定规则：目录边界、工程约定（按真实规模评估方案、成本放在正确的层，前后端通用的判断原则）、每轮流程、报告格式、信号接口、长跑进程、技能 | `WORK_DIR` `TASK_DIR` `SIGNAL_BASE` `SIGNAL_TOKEN` `BACKGROUND_RULE` `SKILL_BRIEF` | 新建/切换开发 ACP 会话时下发一次，规则同 `brief_pm` |
| `brief_test.md` | 测试角色固定规则：只写测试报告、正式验收逐条执行、探索摸底自由探索、报告格式与 CHECK 结论、信号接口、长跑进程、技能 | `WORK_DIR` `TASK_DIR` `ASSIGN_FILE` `SIGNAL_BASE` `SIGNAL_TOKEN` `BACKGROUND_RULE` `SKILL_BRIEF` | 新建/切换测试 ACP 会话时下发一次，规则同 `brief_pm` |

**注意**：用户聊天消息原样作为 `session/prompt` 发送，不再包裹任何固定提示词或历史块；只有「压缩后 / 切换 agent / 切换会话」时才会重新下发对应 `brief_*`。

## 主模板（每轮只含本轮动态内容）

| 模板 | 用途 | 主要占位符 | 使用时机 |
|---|---|---|---|
| `pm_docs.md` | 需求文档产出 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `GOAL` | `/plan` 触发的文档阶段；校验失败重试追加 `retry_docs.md` |
| `pm_prototype.md` | 原型图与交接规格 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `PROTOTYPE_DIR` `GOAL` | `/prototype` 触发；校验失败重试追加 `retry_prototype.md` |
| `pm_context.md` | 生成/增量更新项目 `AGENTS.md` | `WORK_DIR` `AGENTS_FILE` `EXISTING_RULE` | `POST /context`；失败重试追加 `retry_context.md` |
| `pm_review.md` | 检查与裁定，写 `REVIEW-n.md` 与 `CHECK` 行；含反模式规范检查清单（过滤下推/连接管理/持久化/复用/依赖），命中判不通过 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `ASSIGN_FILE` `REVIEW_DIR` `REVIEW_NO` `REPORT_FILE` `PREV_REPORT_FILE` `PREV_REVIEW_FILE` `STEP_SCOPE` `VERDICT` | 开发发来 `done` 信号且报告校验通过后由框架运行检查环节；有清单时注入 `review_step_scope.md`，用例不合格时追加 `pm_tests_invalid.md`，缺报告/缺结论/缺用例表时补发 `pm_review_remind.md` / `pm_recheck.md` / `pm_review_tests_remind.md` |
| `pm_replan.md` | （旧自动打回链路遗留，新信号流程不再调用）检查/测试未通过后的规划 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `TEST_FILE` `ASSIGN_FILE` `REVIEW_FILE` `REPORT_FILE` `PREV_REVIEW_FILE` `PREV_REPORT_FILE` `GOAL` | 旧会话/兼容保留 |
| `pm_goal_check.md` | 目标模式下追问目标是否达成（末行 `GOAL: DONE`）；需要用户拍板时调 `/control/blocked` 挂起等用户（不结束目标） | `GOAL` `PLAN_BLOCK` `TASK_DIR` `WORK_DIR` `DOCS_DIR` | 目标模式开启时及每个长任务正常结束后 |
| `pm_plan_check.md` | 执行清单推进下一步；卡住或需要用户拍板时调 `/control/blocked` 挂起等用户 | `PLAN_BLOCK` `TASK_DIR` `WORK_DIR` `DOCS_DIR` | 清单进行中且非目标模式，每个长任务正常结束后（当前步已卡住时不再追问） |
| `pm_deliver.md` | 交付后向用户汇报 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `REVIEW_LIST` `REPORT_FILE` `FIRST_REPORT_FILE` | 检查（与测试）通过并写 `DELIVERY.md` 后；目标模式跳过 |
| `dev_implement.md` | 开发首次实现本轮指令 | `ASSIGN_FILE` `WORK_DIR` `REPORT_FILE` `STEP_BRIEF` `HARD_RULES` | DevRunning 首次派单（末行 `DEV: DONE`） |
| `dev_fix.md` | 开发打回修复本轮指令 | `REJECT_COUNT` `DEV_INSTRUCTION` `ASSIGN_FILE` `WORK_DIR` `REPORT_FILE` `PREV_REPORT_FILE` `REVIEW_FILE` `STEP_BRIEF` `HARD_RULES` | 开发修复轮（末行 `DEV: FIXED`） |
| `test_exec.md` | 独立测试验收本轮指令 | `DOCS_DIR` `ASSIGN_FILE` `WORK_DIR` `TEST_FILE` `TEST_NO` | 检查 PASS 且存在 `TESTS.md` 时；报告缺失补发 `test_remind.md` |
| `test_direct.md` | PM 直接派发的探索/摸底测试（不经过开发与检查，不要求 TC/AC 条目） | `TASK_DIR` `WORK_DIR` `TESTS_FILE` `TESTS_CONTENT` `TEST_FILE` `TEST_NO` | `/control/test`（PM 直接派测试摸底）；报告缺失补发 `test_remind.md` |
| `pm_test_result.md` | 直接测试完成后的结果通知：通知 PM 测试结果已生成、去接收并读报告继续处理（不交付、不打回） | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `TESTS_FILE` `TEST_FILE` `VERDICT` | 直接测试发来 `done` 信号并校验报告后，由框架调用 PM |

## 信号与协作模板

| 模板 | 用途 | 占位符 | 使用时机 |
|---|---|---|---|
| `round_end_remind.md` | 防遗忘一级提醒：轮次结束但没有信号，催开发/测试补发 `done`/`blocked` 或继续 | `ROLE_LABEL` `REPORT_FILE` | 开发/测试正常结束但未发信号（L1） |
| `role_report_missing.md` | 角色发了 `done` 但报告文件不存在，要求补报告后重发信号 | `ROLE_LABEL` `REPORT_FILE` | signal `done` 校验报告缺失 |
| `role_adjust.md` | 通知角色读 PM 的中途调整文件 `assign/ADJUST-n.md` | `ADJUST_FILE` | `/control/adjust` 排队注入角色会话 |
| `pm_signal_action_remind.md` | PM 收到信号/检查通知后没调接口的再次提醒（最多 2 次）；动作清单含 `/control/blocked` | `TASK_DIR` | PM 信号响应停摆催办（任务已挂起等用户时不再发） |
| `pm_review_fail.md` | 检查 FAIL 通知：PM 自己调 `/control/dev` 打回，或卡在用户侧时调 `/control/blocked` 挂起等用户 | `TASK_DIR` `WORK_DIR` `DOCS_DIR` `ASSIGN_FILE` `REVIEW_FILE` `REPORT_FILE` `REJECT_COUNT` `MAX_REJECT` | 检查报告 FAIL 后 |
| `pm_review_pass_next_step.md` | 检查 PASS 且有清单下一步通知：PM 调 `/control/dev` 派下一步 | `DOCS_DIR` `WORK_DIR` `REVIEW_FILE` `STEP_ID` `STEP_TITLE` `STEP_TOTAL` | 检查 PASS 且清单还有后续步骤 |
| `pm_review_pass_test.md` | 检查 PASS 且需正式验收通知：PM 调 `/control/retest` | `TESTS_FILE` `REVIEW_FILE` `WORK_DIR` `DOCS_DIR` | 检查 PASS 且用例合规、需跑正式测试 |
| `pm_review_pass_deliver.md` | 检查 PASS 可交付通知：PM 调 `/control/deliver` | `REVIEW_FILE` `WORK_DIR` `DOCS_DIR` | 检查 PASS 且无需正式测试 |
| `pm_test_pass.md` | 正式测试 PASS 通知：PM 调 `/control/deliver` | `TEST_NO` `TEST_FILE` `REVIEW_FILE` `WORK_DIR` `DOCS_DIR` | 正式测试 PASS 后 |
| `pm_test_fail.md` | 正式测试 FAIL 通知：PM 决定修代码/改用例/接受风险，或卡在用户侧时调 `/control/blocked` | `TEST_NO` `TEST_FILE` `REVIEW_FILE` `TESTS_FILE` `WORK_DIR` `DOCS_DIR` | 正式测试 FAIL 后 |
| `pm_signal_blocked.md` | 角色 `blocked` 信号通知 + 会话动作摘要；PM 自己解决不了时调 `/control/blocked` 挂起等用户 | `ROLE_LABEL` `KIND` `TASK_DIR` `WORK_DIR` `ACTIONS` | 收到 `blocked` 信号 |
| `pm_signal_level2.md` | 防遗忘二级通知：角色连续两轮无信号无产出，交给 PM 决策 | `ROLE_LABEL` `TASK_DIR` `WORK_DIR` `REPORT_STATE` `ACTIONS` | 角色 L1 后仍无信号 |

## 片段模板

| 模板 | 用途 | 占位符 | 使用时机 |
|---|---|---|---|
| `brief_merged.md` | 非 systemPrompt 会话首条消息的外层结构：角色规则在前、本轮正式指令在后，中间分隔说明 | `BRIEF` `PROMPT` | agent 不支持 `systemPrompt` 时，会话首条 prompt（含压缩后的第一条）由它在 `brief_pm` / `brief_dev` / `brief_test` 外层包一层后合并发送；无独立确认轮 |
| `control_rule.md` | PM 控制接口完整说明（嵌入在 `brief_pm` 中；含信号响应决策、`/test` 直接测试、`/retest` 正式测试、`/deliver` 交付、`/adjust` 中途调整、`/blocked` 卡住挂起等用户、同一轮一个 PM 长任务、调用后立即结束本轮等时序硬规则） | `BASE` `TOKEN` `DOCS_DIR` `TASK_DIR` `TESTS_FILE` `BACKGROUND_RULE` | 渲染进 `brief_pm` 的 `CONTROL_RULE` |
| `background_rule.md` | 长跑进程托管规则 | `EXEC_BASE` `TOKEN` | 渲染进 `brief_pm` / `brief_dev` / `brief_test` 的 `BACKGROUND_RULE` |
| `skill_brief.md` / `skill_brief_none.md` | 技能清单段（有/空） | `SKILL_LIST` / 无 | 渲染进各 `brief_*` 的 `SKILL_BRIEF` |
| `history_replay.md` | 切换 PM agent / 轮换会话后的一次性历史回放（与用户新消息一起发送） | `HISTORY` `MESSAGE` | 仅 `pm_full_replay` 为真的那一轮聊天；发完即清标记 |
| `plan_block.md` | 清单表、当前步与卡住/改清单调用 | `BASE` `TOKEN` `PLAN_TABLE` `PLAN_DONE` `PLAN_TOTAL` `STEP_ID` `STEP_TITLE` `STEP_AC` `STEP_EVIDENCE` | 注入 `pm_goal_check` / `pm_plan_check` 的 `PLAN_BLOCK` |
| `step_brief.md` | 当前执行清单步骤范围 | `STEP_ID` `STEP_TOTAL` `STEP_TITLE` `STEP_AC` | 注入 `dev_implement` / `dev_fix` |
| `review_step_scope.md` | 检查阶段只判当前步 | `STEP_ID` `STEP_TOTAL` `STEP_TITLE` `STEP_AC` | 注入 `pm_review` |
| `pm_recheck.md` | 结论行缺失补发 | `REVIEW_FILE` | 检查报告解析不到 `CHECK` 时 |
| `pm_review_remind.md` | 检查报告文件缺失补发 | `REVIEW_FILE` `WORK_DIR` `REVIEW_NO` | 有 CHECK 结论但报告文件不存在时 |
| `pm_review_tests_remind.md` | 补写测试用例执行表 | `REVIEW_FILE` `TESTS_FILE` `MISSING` `WORK_DIR` | `TESTS.md` 存在但检查报告缺执行表时 |
| `pm_tests_invalid.md` | 用例文件校验不合格补充 | `TESTS_FILE` `REASONS` | 追加到 `pm_review` |
| `pm_test_fail_note.md` | 测试未通过的规划补充 | `REVIEW_FILE` `TEST_FILE` `TESTS_FILE` | 追加到 `pm_replan` |
| `retry_docs.md` / `retry_prototype.md` / `retry_context.md` | 产物校验失败重试补丁 | `REASON` | 对应文档/原型/说明书重试轮追加 |
| `context_existing_merge.md` / `context_existing_create.md` | `AGENTS.md` 已存在/不存在说明 | `BYTES` / 无 | 注入 `pm_context` 的 `EXISTING_RULE` |
| `chat_image_entry.md` / `chat_image_list.md` / `chat_image_only_note.md` | 带图消息的路径清单与占位文案 | `INDEX` `PATH` / `IMAGE_ENTRIES` / 无 | `chat.rs` 拼装用户消息附带图片清单时 |
| `user_cap_reflect.md` | 打回上限后的反思追问（以用户口吻写入聊天） | `REJECTS` | 反思重试轮经 `chat_injected` 作为用户消息发送 |
