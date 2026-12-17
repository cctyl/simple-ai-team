# ACP 会话与角色窗口-测试用例

## 结论速览

端到端全链路已实测通过（T-E01、T-E02：聊天→派开发→实现→检查→交付，独立测试角色与重启恢复）；与界面交互相关的 T-A 用例（标签窗口、原生命令面板、模型/模式切换、停止按钮、用量展示等）待逐项界面回归。覆盖：ACP 客户端运行时、三角色常驻会话、用户消息原样发送（不重复注入角色规则）、角色窗口/原生命令/配置切换、压缩与原会话恢复。

## 被测行为

- 后端作为 ACP v1 客户端，为每个任务的 `pm` / `dev` / `test` 各启动一个常驻 ACP agent 会话；`POST /chat` 与 `POST /sessions/{role}/prompt` 发送的消息正文就是 `session/prompt` 的 `prompt` 文本。
- 固定角色规则只通过 `brief_pm.md` / `brief_dev.md` / `brief_test.md` 在会话建立时下发一次（`systemPrompt` 能力支持则随 `session/new`，否则作为新会话首条内部消息）；压缩后（非 systemPrompt 会话）、切换 agent、切换会话时重新下发一次。
- 中栏 `PM / 开发 / 测试` 三个角色标签页各自展示会话 transcript、输入框与原生命令（`available_commands_update`）、会话级 `configOptions`/`modes`、停止与新会话按钮。

## 前置条件

- `backend/config.json` 为实际使用的 ACP 命令：pi 配置 `["node","d:/project/pi-acp/dist/index.js"]`；codebuddy 用默认 `codebuddy --acp`。
- 测试模型按仓库规则：pi = `shangtang-lite/sensenova-6.8-flash-lite`，codebuddy = `deepseek-v4.1-flash`。
- 测试项目在 `workspace/` 下；工作区已登记并新建会话。

## 用例

| 编号 | 目的 | 步骤 | 预期 |
|---|---|---|---|
| T-A01 | doctor ACP 握手 | 服务启动前执行 `cargo run -- doctor` | 对当前配置的角色完成 ACP `initialize`，输出协议版本与 agent 名称，不调用模型；退出码 0（失败为 2） |
| T-A02 | PM 会话建立与规则只下发一次 | 新建会话，发送一条文字消息并等回复 | `sessions/pm.jsonl` 中 `brief` 只出现一次且在首轮；`user` 条目 `text` 等于用户原话（无固定规则/HISTORY/RECENT 包裹）；`logs/prompts.jsonl` 的 user 轮 prompt 与原话一致 |
| T-A03 | 同会话第二轮不再重发规则 | 同一会话继续发送第二条消息 | 不开新会话；`sessions/pm.jsonl` 不新增 `brief`；`acp-pm.jsonl` 中 `session/prompt` 的 `prompt` 仅为第二条消息 |
| T-A04 | 三角色标签页与右栏跳转 | 打开会话，依次点击中栏 `PM / 开发 / 测试`，点击右栏「执行者」三行 | 三个标签页共用同一个 `ChatPanel` 会话窗口（页签、头部工具栏、时间轴、气泡、坐标条、输入区完全一致）；开发/测试窗口展示各自 transcript、上下文用量、config/mode 下拉、刷新/新会话与输入框；切换与会话记录不串台；右栏点击跳到对应标签 |
| T-A05 | 原生命令面板与发送 | 在开发/PM 输入框键入 `/` | 出现该 agent 宣告的 `available_commands_update` 命令列表；选中后填入或发送；回答/回执出现在会话 transcript |
| T-A06 | 会话级配置切换 | 在角色窗口切换模型下拉（如 pi 的 `shangtang-lite/sensenova-6.8-flash-lite`）或模式 | `session/set_config_option` 成功，AI 后续回复使用新配置；失败时界面提示错误且不静默成功 |
| T-A07 | 停止与队列 | 角色正在执行时再发一条消息，再点停止 | 新消息排队（界面显示排队数）；停止发送 `session/cancel`，当前 turn 以 `cancelled` 结束；队列随后继续执行 |
| T-A08 | 新会话与规则重发 | 在角色窗口点「新会话」并确认 | 旧 transcript 保留；`state.json` 对应 role 的会话 ID 被清空/重置；下一次执行新建 ACP 会话并重新下发一次 `brief_*` |
| T-A09 | 压缩后规则补发 | 对角色窗口执行原生命令 `/compact`（或点输入区压缩按钮 / 触发 agent 自动压缩） | 上下文压缩记录出现在 transcript；三个角色窗口的压缩按钮分别调用 `POST /tasks/{id}/compact` 的 `target=pm/dev/test`；非 systemPrompt 会话（如 pi-acp）在下一轮前补发一次角色规则；手动压缩接口不再启动无头进程 |
| T-A10 | 旧会话兼容 | 打开升级前的旧任务并发送消息 | 旧无头会话 ID 无法恢复时自动新建 ACP 会话并下发角色规则；旧 `chat.jsonl` 仍可查看；状态机不报错 |
| T-A11 | 框架阶段指令精简 | 触发 `/plan` 或 `/dev`，检查 `logs/prompts.jsonl` 与 `sessions/<role>.jsonl` | 阶段轮 prompt 只含本轮动态内容（目标/路径/轮次/硬约束等），不再重复 `CONTROL_RULE`、角色规则墙与历史 |
| T-A12 | 工具调用与流式 | 让开发/PM 执行一个读文件或命令的动作 | 角色时间轴出现工具调用/思考轨迹行（与 PM 轨迹行同款：标题/状态/详情，点击打开详情弹窗）；文本/思考流式增量实时显示，turn 结束后聚合为完整消息气泡 |
| T-A13 | 对话与轨迹合并展示 | PM 标签页观察一次带工具调用的聊天；在 PM/开发/测试标签间切换 | 三个标签页共用同一套对话与轨迹合并流，不再有独立的「轨迹」页签；工具动作、阶段与系统事件按时间交错出现在对话流中，点击轨迹行仍能打开详情弹窗；PM 上翻可加载更早轨迹，新消息/动作到达时停在底部则自动跟随；开发/测试窗口中的框架指令、角色规则、思考、工具调用也以同款轨迹行展示 |
| T-A14 | 聊天回复正常落盘 | 发送一条普通消息并等 PM 完成 | `sessions/pm.jsonl` 有完整 `agent` 文本与 `turn_end (end_turn)`；`chat.jsonl` 同时出现 `user` 与对应 `pm` 回复；界面显示回复，不出现「PM 没有回复这条消息」重试条 |
| T-A15 | ACP 模型列表 | 设置面板分别对 `pi`、`codebuddy` 点「刷新模型列表」 | 后端通过 ACP `initialize` + `session/new` 返回模型（pi 来自 `configOptions.model`、codebuddy 来自 `models.availableModels`）；列表非空、不出现「未解析到任何模型」；选中模型后会话 `session/set_config_option` 或 `session/set_model` 成功 |
| T-A16 | 三角色上下文用量 | 分别让 PM/开发/测试跑一轮后查看角色标签与各自会话窗口 | 标签与三个窗口共用头部工具栏均显示该角色 `上下文 used / size`（如 `20k / 256k`），随 `usage_update` 实时刷新；重启后端或刷新页面后用量仍可读（`sessions/<role>.usage.json`） |
| T-A17 | 会话窗口始终停在最新 | 在 PM 对话里上翻后切到开发/测试标签再切回 PM；在 PM 的「对话」「提示词」页签间来回切换 | 重新进入/切回后停在最新消息底部，不再跳到最上面；用户停留在底部时新消息/轨迹到达自动跟随 |
| T-A18 | 手动停止聊天正确中断 | PM 正在回复时点停止键，等几秒 | ACP turn 收到 `session/cancel` 并立即以 `cancelled` 结束；`chat.jsonl` 追加「用户停止了 PM 这一轮回复」；不再继续产出回复；重试条文案显示「这一轮回复已被停止（用户中断）」，不显示「PM 没有回复这条消息」 |
| T-A19 | PM 主动调测试 | 已交付且检查 PASS 的任务，用户让 PM「让测试去测一下」 | 没有 `docs/TESTS.md` 时 PM 先写好合法用例再调 `/control/retest`；聊天中调用返回 202 `queued:true` 并等本轮回复结束后自动启动测试角色，产出 `report/TEST-n.md`；不得报 409「任务正在执行」也不得由 PM 手工跑测试代替 |
| T-A20 | 开发/测试窗口停止 | 开发或测试角色正在执行时，分别在角色窗口点输入区停止键/头部停止键，以及右栏执行者停止键 | 请求发送到对应角色的取消通道：开发整链的测试阶段也能被测试停止键终止（不误停其它阶段）；当前 ACP turn 以 `cancelled` 结束，`chat.jsonl` 出现「用户停止了开发/测试执行」，状态回到讨论态且不会继续下一阶段 |
| T-A21 | 角色规则下发不抢答 | 新建任务或调用「新会话」后，在首次进入某角色窗口/首次发消息前观察该角色 session | 若 agent 不支持 `systemPrompt`，首条规则消息外层带「会话初始化，不是用户提问」，模型只回复确认；transcript 与界面只出现一次「角色规则」记录，不出现模型回复、思考或工具动作；该角色随后处理用户消息时只回答一次 |
| T-E01 | 全链路端到端（聊天→开发→检查→交付） | 新建任务，发送一条可直接派开发的需求（明确无需文档与原型），等流程走到终态 | 全链路自动完成并到达 `delivered`：`sessions/pm.jsonl` 仅 1 条 `brief`，用户条目 `text` 等于原话；`sessions/dev.jsonl` 仅 1 条 `brief` 后接 `dev_implement` 轮；磁盘产出 `assign/ASSIGN.md`、`report/REPORT-1.md`、`report/REVIEW-1.md`（含 `CHECK: PASS`）、`report/DELIVERY.md` 与工作目录内实现文件；`chat.jsonl` 含交付汇报且无「PM 没有回复」；`logs/prompts.jsonl` 的 `template` 记录为 `pm_review` / `dev_implement` 等模板名且 `vars` 非空；`logs/` 不出现旧无头模式的 `<阶段>.jsonl` / `.prompt.md`；`state.json` 中 PM/开发会话 ID 为 ACP agent 返回的 `sessionId`，打回 0 次 |
| T-E02 | 独立测试角色与重启恢复 | 在已交付任务的聊天中让 PM 补写 `docs/TESTS.md` 并调用 `/control/retest`；测试结束后重启后端并再观察一轮 | PM 在聊天中受理重测（202），先写合法 `TESTS.md` 再调接口；`test` 角色未单独配置时完整继承开发的 ACP 启动命令并成功启动（不退回 PATH 里不存在的 `pi-acp`）；`sessions/test.jsonl` 仅 1 条 `brief` 后接 `test_exec` 轮；`report/TEST-1.md` 含逐条结果与 `CHECK: PASS`，测试通过后回到 `delivered` 并写交付摘要；重启后端后 PM 收尾轮记为 `session_resumed`，不再重发 `brief` |

## 结果记录表

| 日期 | 环境 | 模型 | 结果 | 备注 |
|---|---|---|---|---|
| 2026-12-17 | Windows 本地临时实例；三角色均用 `pi`（`pi-acp` + node） | pi=`shangtang-lite/sensenova-6.8-flash-lite`（三角色同模型；`codebuddy` 因沙箱读不到本机登录态未参与本次实测） | T-E01、T-E02 通过；T-A 系列界面项待执行 | 实测发现并修复两处未切换 ACP 的残留：`test` 角色未单独配置时未继承开发的 ACP 启动命令而退回 PATH 的 `pi-acp`；自定义命令（如 `["node","…/pi-acp/dist/index.js"]`）被误判为属于其他 CLI 而丢弃 |

## 判定标准

- T-A01~T-A21 与 T-E01~T-E02 全部通过；任一失败按缺陷记录并修复后整套重跑。
- 重点回归：T-A02/T-A03（不允许每轮重复注入固定提示词）、T-A05/T-A08（原生命令与新会话）、T-A10（旧任务不崩）。

## 已知边界

- 沙箱/受限环境中 `codebuddy --acp` 可能因读不到本机登录态返回 `Authentication required`，以真实登录环境的结果为准。
- pi 依赖第三方 ACP 适配器；适配器能力（是否支持 `systemPrompt`、是否上报 compaction 事件）随版本变化，按 initialize 实际能力降级即可。
