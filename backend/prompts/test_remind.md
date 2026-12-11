调度器没有在 `{{TEST_FILE}}` 找到可用的测试报告。

- 测试用例：`{{TESTS_FILE}}`
- 检查报告：`{{REVIEW_FILE}}`
- 项目工作目录：`{{WORK_DIR}}`

现在请立刻按 `{{TESTS_FILE}}` 逐条执行，并把完整报告写入上面的 `{{TEST_FILE}}`：

- 报告必须含「## 逐条结果」表，每条 TC 一行，带判定与真实证据；
- 结论行 `CHECK: PASS` 或 `CHECK: FAIL` 必须是报告最后一行；
- 只写 `{{TEST_FILE}}`，不要改源码、`docs/`、`TESTS.md` 或检查报告；
- 没有真实执行证据的条目一律判「不通过」，不许编造。
