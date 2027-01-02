通知：**第 {{TEST_NO}} 次独立测试未通过（CHECK: FAIL）。**

- 测试报告：`{{TEST_FILE}}`
- 检查报告：`{{REVIEW_FILE}}`
- 测试用例：`{{TESTS_FILE}}`
- 项目目录：`{{WORK_DIR}}`
- 文档目录：`{{DOCS_DIR}}`

# 你要做的事

1. 读 `{{TEST_FILE}}` 与 `{{TESTS_FILE}}`，判断失败是代码问题、用例问题还是可接受风险。
2. 由你决定并**立刻调用控制接口**：
   - 改代码：整理修复任务书，调用 `POST /control/dev` 打回开发（goal 写清要做/不做/验收）；
   - 改用例：先在 `{{TESTS_FILE}}` 里修订并在回复里写清依据（不许为通过而放宽 AC），再调用 `POST /control/retest` 重跑正式测试；
   - 接受风险并继续：确认可交付时调用 `POST /control/deliver`，请求体带 `{"accept_test_risk":true}` 显式确认，并在回复里说明理由；
   - 无法继续（卡在用户侧：缺设备/授权/密钥/信息）：调用 `POST /control/blocked`，body `{"note":"卡在哪 + 需要用户做什么"}`，框架挂起任务等用户、不再催你；然后在聊天里向用户说明卡在哪与建议。
3. 检查报告已经 PASS 不许改写或改成 FAIL；`CHECK` 行不要动。

# 规则

- 只回复文字而不调用接口，框架会提醒直至停下通知用户；不要自己执行 git。
