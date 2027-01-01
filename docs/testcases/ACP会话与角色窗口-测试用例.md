# ACP 会话与角色窗口-测试用例

## 结论速览

端到端全链路已实测通过（T-E01、T-E02：聊天→派开发→实现→检查→交付，独立测试角色与重启恢复）；与界面交互相关的 T-A 用例（标签窗口、原生命令面板、模型/模式切换、停止按钮、用量展示等）待逐项界面回归。覆盖：ACP 客户端运行时、三角色常驻会话、用户消息原样发送（不重复注入角色规则）、角色窗口/原生命令/配置切换、压缩与原会话恢复。

## 被测行为

- 后端作为 ACP v1 客户端，为每个任务的 `pm` / `dev` / `test` 各启动一个常驻 ACP agent 会话；`POST /chat` 与 `POST /sessions/{role}/prompt` 发送的消息正文就是 `session/prompt` 的 `prompt` 文本。
- 固定角色规则只通过 `brief_pm.md` / `brief_dev.md` / `brief_test.md` 在会话建立时下发一次（`systemPrompt` 能力支持则随 `session/new`，否则**并入会话首条消息**：外层 `brief_merged.md`，规则在前、本轮指令在后，无独立确认轮）；压缩后（非 systemPrompt 会话）挂到下一条 prompt 重发，切换 agent、切换会话时重新下发一次。
- 中栏 `PM / 开发 / 测试` 三个角色标签页各自展示会话 transcript、输入框与原生命令（`available_commands_update`）、会话级 `configOptions`/`modes`、停止与新会话按钮。

## 前置条件

- `backend/config.json` 为实际使用的 ACP 命令：pi 使用本地构建 `["node","d:/project/pi-acp/dist/index.js"]`（该目录需有 `package.json`/`node_modules`；不使用 npm 全局 `pi-acp`）；`test` 未单独配 `command` 且与开发同 CLI 时继承开发的启动命令；pi 在无显式 `command` 时也优先本地 dist（存在时），否则回落 PATH `pi-acp`；codebuddy 用默认 `codebuddy --acp`。以 `doctor` 输出的「启动命令（ACP）」为准。
- 测试模型按仓库规则：pi = `shangtang-lite/sensenova-6.8-flash-lite`，codebuddy = `deepseek-v4.1-flash`。
- 测试项目在 `workspace/` 下；工作区已登记并新建会话。

## 用例

| 编号 | 目的 | 步骤 | 预期 |
|---|---|---|---|
| T-A01 | doctor ACP 握手 | 服务启动前执行 `cargo run -- doctor` | 对当前配置的角色完成 ACP `initialize`，输出协议版本与 agent 名称，不调用模型；退出码 0（失败为 2） |
| T-A02 | PM 会话建立与规则只下发一次 | 新建会话，发送一条文字消息并等回复 | `sessions/pm.jsonl` 中 `brief` 只出现一次且在首轮；`user` 条目 `text` 等于用户原话（无固定规则/HISTORY/RECENT 包裹）；`logs/prompts.jsonl` 的 user 轮 prompt 与原话一致 |
| T-A03 | 同会话第二轮不再重发规则 | 同一会话继续发送第二条消息 | 不开新会话；`sessions/pm.jsonl` 不新增 `brief`；`acp-pm.jsonl` 中 `session/prompt` 的 `prompt` 仅为第二条消息 |
| T-A04 | 三角色标签页与右栏跳转 | 打开会话，依次点击中栏 `PM / 开发 / 测试`，点击右栏「执行者」三行 | 三个标签页共用同一个 `ChatPanel` 会话窗口（页签、头部工具栏、时间轴、气泡、坐标条、输入区完全一致）；三个标签页都显示：角色过程按轮折叠块（默认收起）、对话气泡、不可折叠的框架事件；开发/测试窗口展示各自 transcript、上下文用量、config/mode 下拉、刷新/新会话与输入框；PM 的过程折叠来自 PM transcript、气泡来自 `chat.jsonl`；切换与会话记录不串台；右栏点击跳到对应标签 |
| T-A05 | 原生命令面板与发送 | 在开发/PM 输入框键入 `/` | 出现该 agent 宣告的 `available_commands_update` 命令列表；命令面板必须在输入框上方**可见**地弹出（不能只检查 DOM 是否存在：`document.querySelector('.slash-menu')` 有元素但定位错到视口外也算失败；`getBoundingClientRect()` 的 y/bottom 应落在视口内、紧贴 `.composer` 上沿）；选中后填入或发送；回答/回执出现在会话 transcript |
| T-A06 | 会话级配置切换 | 在角色窗口切换模型下拉（如 pi 的 `shangtang-lite/sensenova-6.8-flash-lite`）或模式 | `session/set_config_option` 成功，AI 后续回复使用新配置；失败时界面提示错误且不静默成功 |
| T-A07 | 停止与队列 | 角色正在执行时再发一条消息，再点停止 | 新消息排队（界面显示排队数）；停止发送 `session/cancel`，当前 turn 以 `cancelled` 结束；队列随后继续执行 |
| T-A08 | 新会话与规则重发 | 在角色窗口点「新会话」并确认 | 旧 transcript 保留；`state.json` 对应 role 的会话 ID 被清空/重置；下一次执行新建 ACP 会话并重新下发一次 `brief_*` |
| T-A09 | 压缩后规则补发 | 对角色窗口执行原生命令 `/compact`（或点输入区压缩按钮 / 触发 agent 自动压缩） | 上下文压缩记录出现在 transcript；三个角色窗口的压缩按钮分别调用 `POST /tasks/{id}/compact` 的 `target=pm/dev/test`；非 systemPrompt 会话（如 pi-acp）在下一轮前补发一次角色规则；手动压缩接口不再启动无头进程 |
| T-A10 | 旧会话兼容 | 打开升级前的旧任务并发送消息 | 旧无头会话 ID 无法恢复时自动新建 ACP 会话并下发角色规则；旧 `chat.jsonl` 仍可查看；状态机不报错 |
| T-A11 | 框架阶段指令精简 | 触发 `/plan` 或 `/dev`，检查 `logs/prompts.jsonl` 与 `sessions/<role>.jsonl` | 阶段轮 prompt 只含本轮动态内容（目标/路径/轮次/硬约束等），不再重复 `CONTROL_RULE`、角色规则墙与历史 |
| T-A12 | 工具调用与流式 | 让开发/PM 执行一个读文件或命令的动作（可含多次 tool_call_update） | 该轮只出现**一个默认收起**的折叠块（块头显示「已完成，用时 X」；运行中为「执行中…」）；展开后可见「思考 · …」「执行命令/读取文件/调用工具 · …」等步骤；点击某条步骤再展开**内联详情**（完整思考正文 / 具体命令与输出）；同一工具调用按 `toolCallId` 合并为一条，不因多个 `tool_call_update` 重复铺行；文本/思考流式增量实时显示，turn 结束后聚合为完整消息气泡；最终回复在折叠块之外 |
| T-A13 | 对话、折叠轮次与框架事件合并展示 | PM 标签页观察一次带工具调用的聊天；在 PM/开发/测试标签间切换 | 不再有独立的「轨迹」页签；**框架事件**（阶段标题、状态迁移、检查/验证/系统提示等，来自 `timeline.md`）与 `chat.jsonl` event 行由服务端 `/turns` 归位：落在轮次区间内的并入该轮轨迹步骤（`agent=frame`），区间外的（轮次之间的编排动作）作为独立「框架」通知行按各自时间插进流里，都不重复；**角色过程**（思考、工具调用、框架指令、角色规则、计划）收进对应轮次的折叠块，默认收起；用户/角色回复仍以气泡显示在折叠块之外；PM 上翻可加载更早轮次，新消息/动作到达时停在底部则自动跟随；开发/测试窗口同样合并框架事件并按轮折叠；验证：`cargo test turns`（含事件归轮、时间插入顺序） |
| T-A22 | 角色过程按轮折叠（三角色统一） | 在 PM / 开发 / 测试各自跑过至少一轮（含思考 + 多次工具调用）后分别打开对应标签 | 每轮一个折叠块，默认全部收起；块头显示「已完成，用时 X」（失败/取消时为「失败/已取消，用时 X」；未结束为「执行中…」）；展开后按顺序列出该轮步骤；每条有详情的步骤（思考、执行命令、框架指令、角色规则、计划）默认收起，点开在行内显示详情；切换会话/角色后所有折叠恢复默认收起 |
| T-A23 | timeline 只存框架事件与旧数据兼容 | 查看 `<会话>/logs/timeline.md` 与 `GET /api/tasks/{id}/activity`；对旧 ACP 任务（timeline 里已有 `[pm]/[dev]/[test]` 动作行）执行同样检查与页面刷新 | 新跑的角色轮次不再向 `timeline.md` 写入思考/工具/计划/框架指令（只写 `sessions/<role>.jsonl`）；timeline 仅框架事件；`/activity` 与页面的框架事件计数只含框架事件（旧角色动作行与多行详情续行被忽略）；旧任务 `/activity` 不报错、角色过程仍可从 transcript 的折叠块看到；`chat.jsonl` 同文事件只显示一次 |
| T-A14 | 聊天回复正常落盘 | 发送一条普通消息并等 PM 完成 | `sessions/pm.jsonl` 有完整 `agent` 文本与 `turn_end (end_turn)`；`chat.jsonl` 同时出现 `user` 与对应 `pm` 回复；界面显示回复，不出现「PM 没有回复这条消息」重试条 |
| T-A15 | ACP 模型列表 | 设置面板分别对 `pi`、`codebuddy` 点「刷新模型列表」 | 后端通过 ACP `initialize` + `session/new` 返回模型（pi 来自 `configOptions.model`、codebuddy 来自 `models.availableModels`）；列表非空、不出现「未解析到任何模型」；选中模型后会话 `session/set_config_option` 或 `session/set_model` 成功 |
| T-A31 | 模型列表后端自动刷新 | 清空设置库 `model_lists` 表（或删除 `backend/data/ai-team.db` 的该表）后启动后端；保持后端持续运行跨过本地时间 07:00；前端打开页面并在后端刷新完成后不点 ↻ 观察模型下拉 | 后端启动后先在后台刷新当前配置用到的 CLI，持续运行到本地 07:00 自动再刷新一次，刷新成功写入 `model_lists` 表并通过 `GET /api/models/events` 推送快照；前端即使中途关闭，后端仍能按计划刷新，页面重新打开或保持打开时自动收到新列表并更新会话弹层/设置面板下拉；无缓存或缓存早于最近一次 07:00 的 CLI 被读取时也会后台补拉；手动 ↻ 仍可立即强制刷新 |
| T-A16 | 三角色上下文用量 | 分别让 PM/开发/测试跑一轮后查看角色标签与各自会话窗口 | 标签与三个窗口共用头部工具栏均显示该角色 `上下文 used / size`（如 `20k / 256k`），随 `usage_update` 实时刷新；重启后端或刷新页面后用量仍可读（`sessions/<role>.usage.json`） |
| T-A17 | 会话窗口始终停在最新 | 在 PM 对话里上翻后切到开发/测试标签再切回 PM；在 PM 的「对话」「提示词」页签间来回切换 | 重新进入/切回后停在最新消息底部，不再跳到最上面；用户停留在底部时新消息/轨迹到达自动跟随 |
| T-A18 | 手动停止聊天正确中断 | PM 正在回复时点停止键，等几秒 | ACP turn 收到 `session/cancel` 并立即以 `cancelled` 结束；`chat.jsonl` 追加「用户停止了 PM 这一轮回复」；不再继续产出回复；重试条文案显示「这一轮回复已被停止（用户中断）」，不显示「PM 没有回复这条消息」 |
| T-A19 | PM 主动调测试 | 已交付且检查 PASS 的任务，用户让 PM「让测试去测一下」 | 没有 `docs/TESTS.md` 时 PM 先写好合法用例再调 `/control/retest`；聊天中调用返回 202 `queued:true` 并等本轮回复结束后自动启动测试角色，产出 `report/TEST-n.md`；不得报 409「任务正在执行」也不得由 PM 手工跑测试代替 |
| T-A20 | 开发/测试窗口停止 | 开发或测试角色正在执行时，分别在角色窗口点输入区停止键/头部停止键，以及右栏执行者停止键 | 请求发送到对应角色的取消通道：开发整链的测试阶段也能被测试停止键终止（不误停其它阶段）；当前 ACP turn 以 `cancelled` 结束，`chat.jsonl` 出现「用户停止了开发/测试执行」，状态回到讨论态且不会继续下一阶段；用户暂停不弃用会话（`devSessionId`/`testSessionId` 保留），随后在窗口里再发消息续用同一会话，`sessions/<role>.jsonl` 不新增 `brief`、不重新下发角色规则（只有 PM 控制接口叫停才换新会话） |
| T-A21 | 角色规则下发不抢答 | 新建任务或调用「新会话」后，在首次进入某角色窗口/首次发消息前观察该角色 session | 若 agent 不支持 `systemPrompt`，首条规则消息外层带「会话初始化，不是用户提问」，模型只回复确认；transcript 与界面只出现一次「角色规则」记录，不出现模型回复、思考或工具动作；该角色随后处理用户消息时只回答一次 |
| T-E01 | 全链路端到端（聊天→开发→检查→交付） | 新建任务，发送一条可直接派开发的需求（明确无需文档与原型），等流程走到终态 | 全链路自动完成并到达 `delivered`：`sessions/pm.jsonl` 仅 1 条 `brief`，用户条目 `text` 等于原话；`sessions/dev.jsonl` 仅 1 条 `brief` 后接 `dev_implement` 轮；磁盘产出 `assign/ASSIGN.md`、`report/REPORT-1.md`、`report/REVIEW-1.md`（含 `CHECK: PASS`）、`report/DELIVERY.md` 与工作目录内实现文件；`chat.jsonl` 含交付汇报且无「PM 没有回复」；`logs/prompts.jsonl` 的 `template` 记录为 `pm_review` / `dev_implement` 等模板名且 `vars` 非空；`logs/` 不出现旧无头模式的 `<阶段>.jsonl` / `.prompt.md`；`state.json` 中 PM/开发会话 ID 为 ACP agent 返回的 `sessionId`，打回 0 次 |
| T-A24 | 同轮多个 PM 长任务不互相覆盖 | PM 在同一轮先调 `/control/plan` 再调 `/control/prototype`（或反序） | 第二个不同类型的长任务返回 409「上一项任务…已受理…请先结束本轮」，先受理的意图保留并在本轮聊天结束后执行；同类型重复登记仍以最后一次为准；提示词明确「同一轮只登记一个 PM 长任务、调用后立即结束本轮、不要 sleep/轮询」。验证：单测 `conflicting_pm_long_intents_are_kept_instead_of_overwritten`、`control_rule_serializes_pm_long_tasks` + E2E 现场（PM 只提交单一 `/plan` 并立即结束本轮；文档阶段随后执行） |
| T-A25 | ACCEPTANCE 的 AC 条目兼容列表/表格/标题写法 | `ACCEPTANCE.md` 用 `- AC-n：`、表格行（`\| AC-n \| … \|`）、`## AC-n：` 或 `### AC-n：` 写验收项，执行文档校验 | 三种写法均能统计为 AC 条目（去重、按编号）；`validate_docs` 的 `ac_count > 0` 成立；TESTS 的 AC 引用断言可基于解析结果；同一文档混合写法不重复计数。验证：单测 `counts_unique_ac_numbers`、`parses_acceptance_items` 的标题断言 + E2E 文档阶段「三份文档齐备，AC 共 12 条」 |
| T-A26 | 思考先于工具/计划落盘 | 跑一轮含思考 + 工具调用（`tool_call`/`tool_call_update`）的 dev/test 轮，查看 `sessions/<role>.jsonl` 顺序与折叠块展开顺序 | 思考在对应工具调用之前写入 transcript（工具到达前先 flush）；turn_end 不重复写；折叠块展开后「思考」位于其后的工具/计划之前；纯思考无工具时仍在最终 agent 之前。验证：单测 `flush_turn_buffers_writes_thought_before_agent`、`flush_pending_thought_writes_once_before_tools` + E2E dev 轮 transcript 实跑 |
| T-A27 | 超大 transcript 分层按需加载与增量 | 选择一个开发会话 `sessions/dev.jsonl` 已上百 MB 的任务，从 PM 切到开发标签；展开末尾大轮次并翻步骤页；点开一个工具步骤；再执行一次增量轮询 | 首屏只请求 `GET /sessions/{role}/turns?limit=3`（响应只含 3 轮摘要 + 轻步骤，不含 tool/thought 单行；`task-27` dev 首屏约 36KB，PM 约 7KB），客户端不再下载/解析原始 transcript；向上翻页带 `beforeOffset`、滚动到底部自动加载更早轮次；展开某轮时才请求 `/steps?turn=t<offset>&offset=&limit=50`（只返回一页 50 条，约 10KB，不再一次下载整轮 1209 条），翻页时按新 offset 再取 50 条；点步骤才请求 `/step?offsets=...` 回读完整 rawInput/rawOutput（64KB 封顶）；运行中自动展开、结束后自动折叠；增量轮询只带 `afterOffset`，无新增时响应约百字节；时间线事件不单独铺行，已并入轮次步骤；验证：`cargo test turns`（解析/轮次/分页/裁剪/详情）、`npm run build` |
| T-A28 | 实时思考归入运行轮次与详情完整展示 | 开发/测试/PM 运行中进入思考阶段，观察时间轴；待思考落盘后在展开的轨迹列表点击该「思考」步骤（以及任一带省略号的工具步骤） | 流式思考显示在当前运行轮次折叠块内部末尾（标「思考中…」），不再作为独立消息行游离在轮次外；点击实时思考可看当前全文；思考落盘/轮结束自动折叠后由正式「思考」步骤替换且不重复；点击轨迹步骤弹出的「轨迹详情」必须显示 `/step?offsets=` 返回的完整正文（不再只有行内 60 字省略预览），超过 64KB 才提示截断；验证：`npm run build` + 浏览器实测（task-27 dev `s140037211` 思考详情 10433 字全量显示） |
| T-A29 | 原生命令列表在重启/空闲后恢复 | 后端重启后（或打开 ACP 进程已退出的旧任务、尚未跑过的角色），不先发消息，切到 PM/开发/测试角色标签并读取 `GET /tasks/{id}/sessions/{role}/meta`，再在输入框键入 `/` | `meta` 的 `commands`/`availableCommands` 仍为 agent 宣告的命令（pi-acp 10 条）；输入 `/` 立即弹出命令面板（含 `/compact`）；旧任务从 `logs/acp-<role>.jsonl` 尾部恢复或在无 meta 时做一次 `initialize+session/new` 能力探测（等待异步 `available_commands_update`，不调模型）并落盘，meta 的 `commandsKnown=true` 后不再重复探测；验证：`cargo test acp::session::tests` + 浏览器实测（task-27-20261220-185328 修复前无面板、修复后 10 条；task-29-20261210-110113 无 meta 首次探测三角色均 10 条） |
| T-A30 | 后台发起的 PM 轮收尾后界面不残留运行态 | 不发送任何用户消息，触发一个后台 PM 轮（如直接测试完成后的 `pm_test_result` 分析、交付汇报、信号通知），等待 PM 回复出现在聊天流 | 回复出现后 `GET /api/tasks/{id}` 的 `chatRunning=false` 且前端任务快照同步刷新：不再显示「PM 正在回复」/停止按钮消失、输入框恢复可直接发送，无需刷新页面；PM 角色快照若曾为 running 也同步回 idle；验证：`npm run build` + task-27-20261227-203815 实测（修复前 11:00 回复完成后界面仍卡在 PM 运行中，刷新才好；修复后 SSE `chat` 收尾即刷新任务快照） |
| T-A32 | 区间外框架事件独立渲染（时间线不乱序） | 任务已交付后，在开发/测试角色窗口触发一次其他角色的编排动作（如让 PM 重测）再随手发一条闲聊（如 `/cost`）；等该闲聊轮结束后展开末尾轮次卡片 | 闲聊轮卡片只含自己时间段的内容（启动本角色的框架前奏 + 本轮步骤），卡片位置与内容时间一致；轮次之间的编排事件（启动测试、交付通知等）显示为独立的「框架」通知行、按各自时间插在流里，不再被吸进闲聊轮导致「卡片排在最新消息之后、时间戳却更旧」的乱序观感；Web 与安卓端一致。验证：`cargo test turns::tests::idle_events_far_from_turns_are_not_absorbed`、`turns::tests::event_before_turn_becomes_standalone_notice` + `npm run build` |
| T-A33 | 权限模式统一免询问、界面不暴露 | 新建并运行会话（codebuddy 默认 plan 的历史会话也覆盖），切换 PM/开发/测试窗口查看顶部工具栏；并尝试 `POST /sessions/{role}/config` 提交 `modeId:"plan"` | 顶部工具栏不再出现「会话模式 / Permission Mode」下拉，模型与思考等级仍可见；开发/测试会话启动或恢复后 `sessions/<role>.meta.json` 的 `currentMode` 与 `configOptions.mode.currentValue` 均为 `bypassPermissions`（codebuddy）/`build`（opencode），pi 的 thinking `currentMode` 不受影响；`logs/acp-<role>.jsonl` 在新进程启动后有 `session/set_mode`（codebuddy=`bypassPermissions`）；手动提交权限模式返回 400「权限模式固定为自动放行（免询问）…」，`session/request_permission` 仍自动批准；验证：`cargo test acp::session::tests::bypass_mode_selection_is_adapted_per_cli`、`manual_permission_mode_switching_is_rejected_but_thinking_is_allowed` |
| T-A34 | 角色标签运行态不依赖切换页签 | 停在 PM 页签，让测试/开发角色启动一轮执行（不点开对应标签），观察顶部角色标签；等该轮结束再看一次 | 未切到测试/开发标签前，对应标签在 `status=connecting/running` 期间即显示转圈（`.role-tab-busy`）、排队时有数字，结束后转圈消失；`GET /api/tasks/{id}` 的 `roleStatus.<role>` 与之一致（`{status,queued}`，无存活 actor 的角色为 `idle/0`），并随 `session-events` 的 `status` 事件实时变化；验证：`cargo test server::tests::role_status_defaults_to_idle_without_actor`、`npm run build` |
| T-A35 | 角色说话与轨迹的先后顺序 | 让开发/测试角色跑一轮「先输出一段说明，再连续调用多个工具，最后给结论」的执行，运行中观察角色窗口；结束后再看同一轮；另在 PM 窗口发一条会触发思考+长回复的消息，结束后观察回复气泡与该轮折叠块的先后 | 运行中：已经说完的说明作为气泡出现在运行中轨迹折叠块**上方**，底部只保留正在流式输出的当前文本，不会再把一段早已说完的话固定在不断更新的轨迹下面；工具调用前的文本在 `sessions/<role>.jsonl` 中已经是独立的 `agent` 条目（位于对应 `tool_call` 之前），整轮合并回复仍与聊天/信号判断一致；结束后折叠块与回复气泡位置保持同一时间顺序；PM 的回复气泡时间戳与 `turn_end` 同秒时，气泡同样排在轨迹折叠块**下方**（同秒平局轮次优先，Web/Android 一致）；验证：`cargo test acp::session::tests::flush_pending_agent_writes_once_before_tools_and_keeps_full_reply`、`npm run build` |
| T-A36 | 额度耗尽等模型接口错误识别后直接停止 | 让测试角色在一轮 `test_exec` 中触发模型额度/限流错误（如 codebuddy 返回 `Quota exceeded: 429` 且 `data.category=quota`、`data.code=6004`），观察 `logs/prompts.jsonl`、`sessions/test.jsonl` 与任务状态 | 该轮 `turn_end` 的 `errorKind=quota_exhausted`；框架直接停止并写明「额度/配额耗尽」与原始错误，不再补发 `test_remind`，也不新建测试会话重发 `BRIEF`+`test_exec`（提醒轮/重跑轮若命中同样停止）；其他 Agent 返回通用额度/限流文案（如 `insufficient_quota`、`rate limit`、`insufficient balance`）同样识别；验证：`cargo test acp::errors::tests` |
| T-A37 | 非 systemPrompt 会话首条消息合并规则与指令 | 新建会话（codebuddy/pi 均可）触发一次派单或聊天，检查 `logs/prompts.jsonl` 首条记录、`sessions/<role>.jsonl` 开头与 `timeline.md` 的连接日志 | `prompts.jsonl` 首条记录模板为 `brief+<工作单模板>`（如 `brief+dev_implement`），`prompt` 全文以「会话初始化 + 本轮任务」开头且规则正文排在正式指令之前；transcript 依次为 `brief` 条目 → 首条 `user` 条目 → 本轮动作，**没有**独立的「只回已了解」静默确认轮（不存在 brief 专属 turn_end）；首条消息的模型回复/工具调用正常进 transcript 与界面（第一轮就是工作轮）；`systemPrompt` 能力协商不受影响（声明了能力的 agent 仍走 `session/new` 传入）；压缩后下一条 prompt 再次带上规则（模板再次为 `brief+…`）；验证：`cargo test prompts::tests::brief_merged_keeps_rules_before_prompt`、`cargo test acp::session::tests::merged_first_prompt_keeps_rules_before_work_order` |
| T-E02 | 独立测试角色与重启恢复 | 在已交付任务的聊天中让 PM 补写 `docs/TESTS.md` 并调用 `/control/retest`；测试结束后重启后端并再观察一轮 | PM 在聊天中受理重测（202），先写合法 `TESTS.md` 再调接口；`test` 角色未单独配置、或仅在设置库配了 CLI/模型时，完整继承开发的 ACP 启动命令并成功启动（不退回 PATH 里不存在的 `pi-acp`）；`sessions/test.jsonl` 仅 1 条 `brief` 后接 `test_exec` 轮；`report/TEST-1.md` 含逐条结果与 `CHECK: PASS`，测试通过后回到 `delivered` 并写交付摘要；重启后端后 PM 收尾轮记为 `session_resumed`（本地 pi-acp 声明 resume 时走 `session/resume`），不再重发 `brief` |

## 结果记录表

| 日期 | 环境 | 模型 | 结果 | 备注 |
|---|---|---|---|---|
| 2026-12-17 | Windows 本地临时实例；三角色均用 `pi`（`pi-acp` + node） | pi=`shangtang-lite/sensenova-6.8-flash-lite`（三角色同模型；`codebuddy` 因沙箱读不到本机登录态未参与本次实测） | T-E01、T-E02 通过；T-A 系列界面项待执行 | 实测发现并修复两处未切换 ACP 的残留：`test` 角色未单独配置时未继承开发的 ACP 启动命令而退回 PATH 的 `pi-acp`；自定义命令（如 `["node","…/pi-acp/dist/index.js"]`）被误判为属于其他 CLI 而丢弃 |
| 2026-12-18 12:10–13:40 | 本地构建 `D:\project\pi-acp\dist`（`0.0.0-local`）；npm `pi-acp@0.0.36` 已卸载、PATH 无 `pi-acp`；会话 A/B/C | pi=`shangtang-lite/sensenova-6.8-flash-lite`；切 CodeBuddy 时 `deepseek-v4.1-flash` | T-E02 重测通过（会话 C `POST /control/retest`：test 继承开发本地命令并产出 `TEST-2.md` 4/4 PASS、`delivered`）；T-A01 doctor 通过；T-A02 新会话（会话 A `LOCAL-OK`）、T-A09 压缩（会话 C 109,575 tokens）、重启恢复（会话 B `session/resume` + `LOCAL-RESUME`）通过 | 修复 F16：设置库已有 `test` 行时 `config.test` 不再整体继承 dev，需按同 CLI 继承 dev 的 `command`（否则卸载 npm 后 test 回退 PATH `pi-acp` 失败）；本地构建 `resume=true`，重启恢复由 `session/load` 变为 `session/resume`（两者框架都支持） |
| 2026-12-19 08:20–08:45 | 本地构建 `D:\project\pi-acp\dist`；后端新二进制；浏览器访问 8787；EKA2L1 任务 `task-27-20261218-112656`（旧 timeline 含多行 PM 思考） | 会话原有模型（sensenova-lite）；**本次实时模型调用受 pi provider 401（`unknown pool key`）阻塞，未产生新成功模型轮次** | T-A04/T-A12/T-A13/T-A22 通过（页面实测）：PM/开发折叠块默认收起、展开后 55/186 条步骤、思考与工具详情内联展开、最终回复在折叠块外；T-A23 通过：`/activity` 25 条且全为框架事件（`agent` 全空）、旧 `[pm]/[dev]` 动作行被忽略、`第 1 步已完成` 只显示一次、旧任务不再 panic；T-A01 doctor 通过 | 修复 F17（timeline 解析多行中文列表 panic 导致清单追问任务崩溃、`chatRunning` 残留、任务卡在 1/3）；角色过程改由 transcript 按轮折叠；旧 timeline 角色动作行读取时过滤；见 `docs/ACP迁移测试报告.md` 6.4 |
| 2026-12-19 09:14–16:40 | 本地构建 `D:\project\pi-acp\dist`；后端新二进制（F18–F20）；全新宠物领养平台 `task-39-20261219-091728`（工作区 `pet-adoption-20261219`） | 三角色均 `pi` + `shangtang-lite/sensenova-6.8-flash-lite`（密钥已恢复；无 401/panic） | T-A22/T-A23 通过：三角色折叠默认收起、两级内联展开、工具按 toolCallId 合并、timeline 104 条框架事件 + 16 阶段标题、`/activity` 120 条全框架、无角色动作行；T-A24 通过：F18 单测覆盖同轮冲突 + E2E 现场 PM 只提交单一 `/plan`、立即结束本轮、文档阶段随后执行；T-A25 通过：AC 标题/列表/表格解析单测 + 文档阶段 AC=12；T-A26 通过：dev/test transcript 思考在对应工具前（实跑）；T-A01/T-E01/T-E02 通过（4/4 步、独立测试 34/34、交付） | 修复 F18（同轮 `/plan` 被 `/prototype` 覆盖 + 轮询自锁）、F19（`## AC-n` 标题不被解析）、F20（思考排在工具后）；另见 6 项产品/流程缺陷 D-01～D-06；详见 `docs/宠物领养平台-全流程验收测试报告.md` |

| 2026-12-23 | 本地前端 HMR + 后端重启（任务已暂停）；EKA2L1 会话 `task-27-20261220-202814`（dev transcript 约 119MB / 4.1 万条） | 不调用模型（只读会话与单测） | T-A27 验证：`cargo test reads_transcript_tail_from_file_end` 通过；`npm run build` 通过；重启后 `/sessions/dev/transcript?tail=5000` 返回 200（约 8.4MB）；实际界面按原型实现用户消息靠右、运行轨迹展开、完成后折叠、点开前不渲染、超过 50 条只保留 50 条滑动窗口 | 旧后端 404 实时缓存兜底保留；轨迹详情改为弹窗查看 |
| 2026-12-24 | 本地 Vite HMR（不改后端）；浏览器 + task-27 开发运行中 | 不调用模型（只读会话与实测流式渲染） | T-A28 通过：修复详情弹窗对象代理比较 bug 后，思考步骤弹窗显示完整 10433 字（`pre` 长度 66+10433 或完整正文），不再只有 60 字预览；实时思考显示在运行中轮次折叠块内（`.turn-live-step` 位于 `.row.r-turn` 内，独立 `.row.r-trace.live` 为 0）且点击可看当前全文；落盘后由正式步骤替换；`npm run build` 通过 | 不涉及后端改动；Android 端无独立实时思考行，详情 Sheet 已按 key 守卫回填全文，无需改动 |
| 2026-12-25 | 本地 Vite HMR + 后端重新编译重启；浏览器实测 `task-27-20261220-185328`（空闲旧任务）、`task-29-20261210-110113`（无 meta 旧任务）、`task-27-20261220-202814`（已交付，重启后 ACP 进程不在） | 不调用模型（只做 `/meta` 能力探测与命令面板检查） | T-A29 通过：修复前 185328 输入 `/` 无面板（meta `commands=[]`）；修复后 pm/dev/test 的 meta 均 10 条命令，输入 `/` 弹出 8 条匹配（含 `/compact`）；110113 首次探测三角色均 10 条（每次约 1.9s，不调模型）；202814 重启后仍 10 条；`cargo test acp::session::tests` 16 passed | 根因：会话能力探测只读 `session/new` 响应，漏掉 pi-acp 响应后异步发送的 `available_commands_update`；旧任务从日志恢复时也不含 commands。修复：探测等待通知并兼容响应字段、日志恢复解析命令、meta 增加 `commandsKnown` 并对旧 meta 补探测一次 |
| 2026-12-25 08:55 | 本地 8788（Vite）与 8787（生产 dist，重新 `npm run build`）；`task-27-20261220-202814` PM 标签 | 不调用模型 | T-A05 可见性回归通过：修复前 `.slash-menu` 在 DOM 中且 8 条，但 `rect.y=-266`（定位到视口外，屏幕上不可见）；给 `.composer` 补 `position: relative` 后，8788 与 8787 的菜单均在下输入框上方可见（`rect.y=512`，`bottom=772`，视口高 897），截图确认，8 条含 `/compact` | 根因：`.slash-menu` 使用 `position:absolute; bottom:100%`，但 `.composer` 不是定位元素，菜单以 `.layout` 为参照跑到左上角；之前只检查了 DOM 存在，漏掉了可见性 |

## 判定标准

- T-A01~T-A30 与 T-E01~T-E02 全部通过；任一失败按缺陷记录并修复后整套重跑。
- 重点回归：T-A02/T-A03（不允许每轮重复注入固定提示词）、T-A05/T-A08（原生命令与新会话）、T-A10（旧任务不崩）。

## 已知边界

- 沙箱/受限环境中 `codebuddy --acp` 可能因读不到本机登录态返回 `Authentication required`，以真实登录环境的结果为准。
- pi 依赖 ACP 适配器（本机为本地构建 `D:\project\pi-acp\dist`，`pi-acp@0.0.0-local`）；适配器能力（`loadSession`/`resume`/`systemPrompt`/是否上报 compaction、是否宣告 `/compact`）随版本变化，按 initialize 实际能力降级即可。本地构建声明 `load=true resume=true` 但不发 `compaction_update`（压缩以文本通知），框架按文本识别；npm `0.0.36` 无 `resume`，走 `session/load`。
- 角色过程（思考/工具/框架指令/计划）的唯一数据源是 `sessions/<role>.jsonl`；`logs/timeline.md` 只给框架事件。旧会话 timeline 里遗留的角色动作行（`[pm]/[dev]/[test]`）和多行详情续行会被 `/activity`、`event_count`、`recent_timeline` 过滤，不再显示也不再参与序号；旧对话仍能通过 transcript 的折叠块查看角色过程。
- 运行中的流式思考/文本仍按既有 `session-events` 增量显示；其中实时思考贴在当前运行轮次折叠块内部末尾（不再作为独立消息行），思考落盘/一轮结束（`turn_end`）后进入该轮的折叠块。折叠状态是 UI 本地状态，切会话/角色恢复默认收起。
- 本次（2026-12-19）实时模型调用受本机 pi provider 401（`unknown pool key`）阻塞；已用历史 transcript + 旧 timeline 完成 UI/接口回归，新轮次不再写角色动作到 timeline 由代码与单测覆盖。

- 增量窗口事件过滤：/turns?afterOffset 只保留不早于窗口第一条目时刻的框架/聊天事件（时间线无时刻阶段标题按上一条事件沿用），避免历史事件全部挂到唯一新轮次把步数放大；游标落轮内返回 `partial=true`。
- 步数权威：展开/翻页 `/steps` 返回的 `stepCount` 覆盖本地计数，客户端不再用 maxOf 冻结旧缓存计数。

- 思考等级单一入口与持久化（2026-12-24）：ACP 会话的 configOptions/modes 落盘到 `sessions/<role>.meta.json`（旧任务首次从 `logs/acp-<role>.jsonl` 尾部恢复）；后端重启/会话空闲时 `/meta` 仍返回 last known 配置；Web 头部只渲染一个「✦ 思考」专用下拉（`ThinkingLevelSelect.vue`），不再同时显示 modes 与 thought_level 两个思考开关；切换时后端同步 configOptions/currentMode 并落盘，新会话连接后自动恢复。

- 未启动角色（如尚未进入测试阶段的测试角色）的思考等级入口：`/sessions/{role}/meta` 首次读取时若没有 meta 文件，后端按该角色有效 CLI/模型做一次 ACP `initialize + session/new` 能力探测（不发送 prompt、不消耗模型额度），写入 `sessions/<role>.meta.json` 后返回；测试页签未跑测试前即可看到并切换思考等级。

- 原生命令列表同样随 `sessions/<role>.meta.json` 持久化：`commands` 保存 agent 宣告的命令，`commandsKnown` 区分「agent 确实不宣告命令」与「还没探测到」。`/meta` 遇到旧 meta（`commands` 为空且 `commandsKnown=false`）会补探测一次并落盘；探测会在 `session/new` 响应后短暂等待异步 `available_commands_update`，不调用模型。
