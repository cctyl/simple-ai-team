# ACP 模式迁移测试报告

> 测试时间：2026-12-17 20:30 ～ 2026-12-19 16:40（Asia/Shanghai）
> 被测版本：`simple-ai-team` HEAD `35d9a75`（acp模式）；测试期间在本地工作树修复了发现的问题（见第 6 节，未提交）。
> 测试方式：Chrome DevTools MCP 模拟真人操作（打开 `http://127.0.0.1:8787`，真实点击/输入/等待），辅以后端 API、`state.json`、`sessions/<role>.jsonl`、`logs/*.jsonl`、`logs/acp-*.jsonl`、`report/*` 取证。
> 测试模型：PM / 开发 / 测试均为 `pi` CLI + `shangtang-lite/sensenova-6.8-flash-lite`；仅切 CodeBuddy 时按仓库规则使用 `deepseek-v4.1-flash`，验证后切回 pi + sensenova。
> ACP 适配器：按用户要求使用**本地构建** `D:\project\pi-acp\dist\index.js`（本地 `package.json` 标记 `pi-acp@0.0.0-local`），**不使用 npm 全局安装**；`pi-acp@0.0.36` 已卸载且 `pi-acp` 不在 PATH，仍通过 `doctor` 与实跑。E2E 与冒烟主体执行时本地 dist 尚未提供，曾临时使用 npm `pi-acp@0.0.36`；用户要求改回本地构建后，已恢复 `config.json` 指向本地 dist、补装本地依赖并卸载 npm 包，对受影响路径复测（见 6.3）。
> 后续变更（2026-12-19）：按用户确认，**角色过程（思考、工具调用、框架指令、计划）不再写入 `timeline.md`**，唯一来源是 ACP transcript，并在界面上按「轮」折叠展示；`timeline.md` 只保留框架事件（不可折叠、直接穿插）。同时修复导致的卡死缺陷 F17（多行中文思考被 timeline 解析器当事件切片而 panic，清单追问任务崩溃、`chatRunning` 残留）。详见 6.4。
> 补充（2026-12-19 09:14–16:40）：pi provider 密钥恢复后，用**全新宠物领养平台「暖爪」**（用户端 + 管理端 + 持久化）完整重跑 PM→开发→检查→独立测试→交付；暴露并修复 F18（同轮多 PM 长任务覆盖/轮询自锁）、F19（ACCEPTANCE 标题格式不被校验接受）、F20（思考排在工具之后），并发现/修复 6 项产品/流程缺陷 D-01～D-06。完整结果见 `docs/宠物领养平台-全流程验收测试报告.md`，本报告 6.5 仅摘录框架侧结论。

## 1. 结论摘要

| 项 | 结果 |
|---|---|
| 全链路（学生管理系统：PM 原型/文档/用例 → 开发 → 检查 → 独立测试 → 交付） | **通过**：4 步执行清单全部完成、打回 0 次、独立测试 `TEST-1.md` 全过、`DELIVERY.md` 已生成、状态 `delivered`；测试者独立按 AC 复验通过 |
| 全新 E2E 复测（宠物领养平台，2026-12-19 09:14–16:40） | **通过**：4/4 步、打回 1 次（UI 缺陷）、5 次检查、独立测试 `TEST-1.md` **34/34 TC 通过**、已交付；用户端/管理端/持久化/双视口真实点击验收通过；暴露 D-01～D-06 + F18–F20 全部修复/闭环；交付数据重置于 6 只全 pending、0 申请。详见 `docs/宠物领养平台-全流程验收测试报告.md` |
| ACP 迁移冒烟（`docs/testcases/ACP迁移-冒烟测试用例.md` 26 条） | **通过**：P0 21/21；P1 5/5（其中 S09 因模型约束未执行、S12/S14 的 PM 忙段与界面禁用态见备注口径）；详见该文档 5.2 记录表 |
| 安卓端 ACP 兼容性（真机 OnePlus 3） | **通过**：加载/工作区/ACP 聊天/轨迹与详情/完整记录/ACP 模型列表/切 CLI 与模型/停止均可用；发现并修复 2 处需同步的安卓端缺陷（F14 测试模型不回显、F15 独立测试停止目标错误），修复后在设备上复测；切本地适配器后启动复测仍可加载并显示本地适配器回复（8.2） |
| 本地 `pi-acp` 构建切换 | **通过**：`backend/config.json` 指向 `D:\project\pi-acp\dist`，依赖装在本地 `node_modules`；卸载 npm `pi-acp` 且 PATH 中无 `pi-acp` 后，`doctor`、新会话、`session/resume` 续聊、109,575 tokens 手动压缩、独立测试、会话级 CLI 往返均通过（见 6.3） |
| 角色过程折叠与 timeline 收口（2026-12-19） | **通过（实时新轮次受 pi 401 阻塞，见 6.4）**：timeline 只保留框架事件；角色思考/工具/框架指令只来自 transcript，按轮折叠默认收起、两级内联展开；旧任务 `/activity` 25 条全为框架事件、原 panic 不再出现、`chatRunning` 复位；浏览器实测 PM/开发折叠块、步骤与详情正常 |
| 发现缺陷 | 框架 20 项（F1–F20）全部已定位并修复：P0 级 2 项（F1 环境/配置阻断、F17 清单追问 panic 导致任务卡死）、P1 级 6 项（F3/F4/F5/F16/F18/F19）、P2 级 12 项；另本轮 E2E 发现 6 项产品/流程缺陷（D-01～D-06，均 P1）与 2 次报告覆盖提醒（D-07，P2），全部修复/闭环；详见第 5 节与宠物报告 4.1 |
| 修复后回归 | `cargo test` **206 passed / 0 failed**；`cargo fmt -- --check` 通过；`npm run build` 通过；`android:assembleDebug` 通过并装到真机；`doctor` 退出码 0；受影响路径逐项复测通过（见 6.2、6.3、6.4、6.5）；宠物领养平台完整重跑 E2E 通过（6.5） |
| 遗留风险 | 第 7 节既有 11 项 + 本轮新增 P2/P3 建议（见宠物报告第 8 节：步骤验收字段锁定、测试角色无控制令牌、admin 390 容器内滚动、`clearError` 旧文案、PM 回复含内部推理口吻等）；均不阻断 |

**总体判定：ACP 迁移主链路可用，可以进入提交前回归。** 建议提交前：（1）把本报告的修复 commit；（2）E2E 全链路已在修复后完整重跑（宠物领养平台，6.5），目标模式（Goal）仍为基线构建上的旧跑，建议提交前补一次完整重跑；（3）按第 7 节处理或登记遗留项。

## 2. 测试范围与环境

### 2.1 范围

1. **全链路测试（学生管理系统）**：在干净项目 `workspace/student-mgmt-20261217` 上，由 PM 出原型图、需求/验收/交接文档、测试用例；再派开发实现；PM 按用例验收；独立测试角色复验；最终交付。验收标准：学生能登录并只查看本人信息；教师能登录并对学生做增删改查；PM 产出原型图、需求文档、测试用例；完整走完 PM → 开发 → 检查 → 独立测试 → 交付。
2. **ACP 迁移冒烟测试**：围绕从无头模式切到 ACP 后受影响的功能：启动与握手、三角色角色窗口、用户消息原样发送与规则只下发一次、模型切换（ACP configOptions）、CLI/agent 切换、原生命令、会话压缩、执行清单、目标模式、独立测试阶段、简单任务跳过测试、提示词存档与旧无头日志残留、重启恢复与 SSE 重连。用例见 `docs/testcases/ACP迁移-冒烟测试用例.md`（26 条，含逐条结果记录表）。
3. **安卓端 ACP 兼容性**：检查 `android/` 客户端是否需随 ACP 迁移同步改变，在已连接真机（OnePlus 3 / Android 9）上覆盖加载、工作区、聊天、模型/CLI 切换、轨迹、完整记录、停止等；详见第 8 节与 `docs/testcases/安卓客户端-测试用例.md`。

### 2.2 环境基线

| 项 | 值 |
|---|---|
| 后端 | `backend/target/debug/ai-team.exe serve`，`http://127.0.0.1:8787`（后端直托 `web/dist`；本次重新执行 `npm run build`） |
| ACP 适配器 | **本地构建** `D:\project\pi-acp\dist\index.js`（`D:\project\pi-acp\package.json` 标记 `pi-acp@0.0.0-local`；依赖装在同目录 `node_modules`：`@agentclientprotocol/sdk@0.26.0`、`cross-spawn@7.1.2`、`zod@3.25.76`）；npm 全局 `pi-acp@0.0.36` 已卸载（`pi-acp` 不在 PATH）；`pi` CLI 1.7.0；CodeBuddy 2.191.1 |
| 配置 | `backend/config.json`：pm/dev 的 `command` 为 `["node","d:/project/pi-acp/dist/index.js"]`；测试角色未显式配 `command` 且与开发同 CLI 时继承开发的启动命令（F16）；CodeBuddy 仍走默认 `--acp`；自定义 `command` 为显式覆盖 |
| 测试项目 | `D:/project/simple-ai-team/workspace/student-mgmt-20261217`（ws-38） |
| 会话 | 主会话（E2E）`task-38-20261217-210302`；会话 A（角色窗口/模型/切换/压缩/重连）`task-38-20261218-002232`；会话 B（简单任务/门禁/重启）`task-38-20261218-021537`；会话 C（目标模式）`task-38-20261218-023519` |
| 模型 | 默认设置已改为三角色 `pi` + `shangtang-lite/sensenova-6.8-flash-lite`（DB `agent_settings`） |
| 浏览器 | Chrome DevTools MCP，页面 `http://127.0.0.1:8787` |

### 2.3 测试环境注意事项（非仓库缺陷）

- **pi 的 `chrome-devtools` MCP 与测试者的 MCP 共用同一 `user-data-dir`**（`D:\soft\chrome-devtool-mcp-data`）：独立测试角色运行浏览器验收时，会占用/重启该 Chrome，导致测试者自己的 MCP 报「browser already running」。本次通过关闭占用该 profile 的 Chrome 后重连解决。建议测试期间给 pi 的 MCP 配独立 profile，或错开测试者与测试角色的浏览器使用。
- 在 Windows 控制台/`Get-Content` 下中文可能显示为乱码，文件本身是 UTF-8；取证统一用 UTF-8 读取或 Node 解析。
- 长会话的模型回合可能因上下文很大而耗时数分钟（如 `session/load` 大 transcript、161k 上下文压缩约 56s），ACP 语义上无超时；测试中不以「等太久」判失败。
- **本地 `pi-acp` 目录完整性**：`D:\project\pi-acp\dist` 是未打包 ESM 构建，直接 `node dist/index.js` 需要能解析 `@agentclientprotocol/sdk` 与 `cross-spawn`；仅有 `dist/` 时会报 `ERR_MODULE_NOT_FOUND: Cannot find package '@agentclientprotocol/sdk'`。本次在 `D:\project\pi-acp` 补了 `package.json`（`type: module` + 固定版本依赖）并 `npm install`，`dist/index.js` 本体未改动。

## 3. 全链路测试（学生管理系统）

### 3.1 执行过程（主会话 `task-38-20261217-210302`）

| 时间 | 阶段 | 结果 | 证据 |
|---|---|---|---|
| 21:20 | 用户经界面发需求（含原型/文档/测试用例要求） | 已受理 | `chat.jsonl` user 原文与输入逐字一致；`sessions/pm.jsonl` 首条 `brief` 仅 1 次；`logs/acp-pm.jsonl` 启动 pi-acp |
| 21:22–21:32 | PM 产出原型图 | 通过 | `docs/prototype/20261217-学生管理/`：`index.html`、`login.html`、`teacher-students.html`、`student-profile.html`、`tokens.css`、`DESIGN.md`（8 节 15KB）；`@page` 机读行；`prompts` 记 `pm_prototype` |
| 21:48–21:56 | 用户确认原型；PM 写文档与测试用例 | 通过 | `docs/REQUIREMENT.md`、`ACCEPTANCE.md`（AC-1~AC-6）、`HANDOFF.md`、`TESTS.md`（12 条 TC，`对应：AC-n`，AC-1~AC-6 全覆盖）；`prompts` 记 `pm_docs` |
| 21:59–22:00 | PM 提交 4 步执行清单并派第 1 步 | 通过 | `state.plan` 4 步 active；`assign/ASSIGN.md`「第 1 步 / 共 4 步」；dev 提示词只给任务书、无 REQUIREMENT/ACCEPTANCE/HANDOFF 路径；`prompts` 记 `pm_plan_check`/`dev_implement` |
| 22:00–22:10 | 开发第 1 步（骨架 + 数据层 + 登录鉴权） | 通过 | `sessions/dev.jsonl` 仅 1 条 `brief` + `dev-1`；`REPORT-1.md`；ACP `session/new` → `set_config_option` 到 sensenova |
| 22:10–22:16 | PM 检查第 1 次 | 通过（含框架提醒） | `REVIEW-1.md` 初稿漏 7 条 TC 的「测试用例执行」→ 框架发 `pm_review_tests_remind` → PM 补齐后 `CHECK: PASS`；框架自动标记第 1 步 done（证据 `report/REVIEW-1.md`） |
| 22:16–22:19 | 清单追问 `pm_plan_check` | 通过 | PM 同轮自动派第 2 步；开发沿用同一会话（`dev-2`，未重发 brief） |
| 22:19–22:38 | 开发第 2 步（教师 CRUD + 列表页）→ 检查 | 通过 | `REPORT-2.md`、`students.html`、`styles.css`、`public/`；服务由托管进程启动；`REVIEW-2.md` PASS → 第 2 步 done |
| 22:38–22:54 | 开发第 3 步（学生端 + 越权拦截）→ 检查 | 通过 | `REPORT-3.md`；`REVIEW-3.md` PASS → 第 3 步 done |
| 22:54–23:05 | 开发第 4 步（持久化 + README + 端到端）→ 检查 | 通过 | `REPORT-4.md`、`README.md`、`server.test.js`；`REVIEW-4.md` PASS |
| 23:05–23:21 | 独立测试角色（`test`） | 通过 | 新 ACP 会话：`sessions/test.jsonl` 1 条 `brief` + `test-1`；`prompts` 记 `test_exec`；测试模型经 `set_config_option` 为 sensenova；`report/TEST-1.md` TC-1~TC-12 全部通过 + `CHECK: PASS`；测试角色用真实 curl + 浏览器跑通登录/CRUD/越权，8 张截图在 `report/shots/` |
| 23:21–23:24 | 交付 | 通过 | 框架写 `report/DELIVERY.md`（执行清单 4/4 步全部完成）与 `docs/CHANGELOG.md`；PM 同会话汇报；`plan.status=completed`、`state=delivered`、`rejectCount=0` |

### 3.2 流程完整性判定

**通过。** 关键事实：

- **PM 产出齐全**：原型 6 文件（含 DESIGN.md/tokens.css）、需求/验收/交接文档、`docs/TESTS.md`（12 条 TC）。
- **只用 ACP**：`logs/` 仅 `acp-{pm,dev,test}.jsonl`、`prompts.jsonl`、`timeline.md`、`scheduler.log`、`task.txt`；无 `--mode json`、无旧 `<stage>.jsonl`、无 `.prompt.md`。timeline 启动行为 `启动 PM/开发/测试 ACP agent（node …\pi-acp\dist\index.js）` 与 `已连接：pi ACP adapter（load=true … systemPrompt=false）`；E2E 执行时适配器为 npm `0.0.36`（`resume=false`），切本地构建后为 `resume=true`（6.3）。
- **三角色会话**：`pmSessionId`、`devSessionId`、`testSessionId` 均为 pi-acp 返回的 UUID；各角色 transcript `brief` 各 1 次；开发 4 轮共用同一会话（`dev-1`~`dev-4`，brief 不重发）；测试 1 条 brief + 1 轮 `test_exec`。
- **提示词存档**：`prompts.jsonl` 22 条（E2E 结束时，`seq` 1..22 连续）；无 `{{` 残留（除 `pm_review` 保留的 2 处 `{{VERDICT}}`）；`USER_MESSAGE` 的 prompt 与用户原话一致。
- **检查/测试标记**：`REVIEW-1~4` 均含「测试用例执行」表与 `CHECK: PASS`；`TEST-1.md` 逐条结果 + `CHECK: PASS`。
- **交付**：`DELIVERY.md` 注明 4/4 步；`docs/CHANGELOG.md` 已写；`state.status=delivered`。
- **附加观察**：E2E 末期 PM 触发了一次 pi 自动压缩（`Context nearing limit, running automatic compaction...`），当时跑在修复前构建上，提示文本混入了 PM 最终回复、框架未记录压缩（即 F4/F5，已修复，见第 6 节；修复后在会话 A/E2E 上复测了自动/手动压缩识别与补发规则）。

### 3.3 测试者独立验收（不依赖 PM/测试报告）

测试者在浏览器中亲自操作交付物 `http://127.0.0.1:10000`：

| 验收点 | 操作 | 结果 |
|---|---|---|
| AC-1 | `teacher` + 错密码 → 登录；再 `teacher/123456` | 停留登录页、提示「账号或密码错误」（接口 401）；正确密码跳转 `/students.html`（教师：王老师） |
| AC-2 | 教师列表页；搜索「李」；点「+ 新增学生」填 S2026999/验收同学/计算机2401/男/13900001111 保存 | 三行五字段（S2026001 张三 / S2026002 李四 / S2026003 王五）；搜索「李」只剩李四；新增后列表出现 S2026999 行、toast「已保存」 |
| AC-3 | 点 S2026999「编辑」改姓名/电话保存 | 列表显示「验收同学改 / 13900002222」；`data/students.json` 同步为新值；重启后仍在新值由 `REVIEW-4`/`TEST-1` 实测覆盖 |
| AC-4 | 点 S2026999「删除」并确认 | 列表回到 3 行、该学生不再出现、toast「已删除」 |
| AC-5 | `student/123456` 登录 → `/profile.html`；访问 `/profile.html?no=S2026002` | 只显示本人五项（S2026001 张三/计算机2401/男/13800000001），无列表/编辑入口；访问他人学号显示「无权查看该学生信息」（接口 403），无他人数据 |
| AC-6 | 按 README 运行在 10000 端口，`/` 登录页可用 | 通过；README 含 `npm install`/`npm start`/预置账号/端口/接口/持久化说明 |

收尾：验收新增/编辑/删除后已恢复为种子 3 名学生（`data/students.json` 核对通过）；验收后停止 10000 端口服务。

> 说明：测试者验收时 chrome-devtools MCP 的 `fill`/`type_text` 在该页面出现输入注入不稳定（部分 ASCII 未生效），属于测试工具问题而非交付物缺陷；新增/编辑/删除改为在页面内用 `dispatchEvent` 设值 + 触发页面自身提交逻辑验证通过，并用接口与磁盘数据交叉确认。

## 4. ACP 迁移冒烟测试

按 `docs/testcases/ACP迁移-冒烟测试用例.md` 执行 26 条用例（会话分配：主会话 E2E / 会话 A / 会话 B / 会话 C，简单任务复用会话 B）。逐条结果与证据见该文档 **5.2 执行信息与逐用例记录表**。摘要：

- **通过（24 条）**：S01–S08、S10–S13、S15–S26（其中 S12/S14 见备注口径）。
- **未触发（1 条）**：S09（清空模型=CLI 默认）——为遵守「测试统一用 sensenova」未清空模型发起调用；仅确认弹层留空可保存、state 记 null 时按设置默认执行。
- **部分取证（并入通过口径，备注写明）**：S12 的 PM 忙段与界面 CLI 禁用态、S14 的 PM 回复中门禁未单独抓到时间窗（接口兜底 409 与开发段已证）；S15 的框架长任务运行窗口内界面按钮禁用未单独截图（接口 409 已证）。

重点验证到的 ACP 行为：

- **启动/握手**：`doctor` 三角色输出实际 ACP 命令并握手成功；timeline 记录 `pi-acp`/`codebuddy.cmd --acp` 启动行。
- **会话与角色窗口**：三角色独立会话、输入框、用量与标签；右栏执行者点击跳转对应标签；开发/测试手动消息建立独立 ACP 会话；规则轮静默、用户消息原样。2026-12-19 起角色过程（思考/工具/框架指令）由各自 transcript 提供的**按轮折叠块**展示（默认收起，块头「已完成，用时 X」，展开后步骤可再展开内联详情）；框架事件来自 `timeline.md`、不可折叠、按时间直接穿插（6.4）。
- **模型/Agent 切换**：ACP 探测模型列表（pi 10 个 / CodeBuddy 17 个）；弹层与头部下拉切换均生效且与 state 一致；PM 换 CodeBuddy 重开会话 + 全量回放 7 条一次；开发换 CodeBuddy 新会话 + 重发 brief；执行中换 CLI 被 409 拒绝。
- **原生命令与压缩**：`/` 面板列出 pi-acp 宣告命令；`/compact` 门槛（未聊过 400、忙 409、空态禁用）；52k 上下文手动压缩成功（`Compaction completed…`、`compaction=true`、`brief-refresh`、事件、之后 `RESUME2` 续聊）；小会话压缩失败有明确事件且界面不卡死；切本地构建后另在 109,575 tokens 的 PM 会话复测成功（6.3）。
- **执行清单**：4 步清单、一步一派、任务书只给当前步、检查通过自动 done、清单未完成不交付、末步测试通过才交付。
- **目标模式**：`pm_goal_check` 开启/交付后各一次，中间经历检查 FAIL → replan → dev_fix → 复审 PASS → 独立测试 → 交付（目标保持 active），最终 `GOAL: DONE` 被解析、目标 `ended`、聊天事件「目标已达成」、正文不含 `GOAL: DONE`。
- **独立测试**：`testing` 状态、独立 test ACP 会话（brief 1 + test_exec）、`TEST-1.md` 逐条 + `CHECK: PASS`；简单任务（会话 B）无 TESTS.md → 跳过 testing 直接交付。
- **重启与重连**：重启后端后状态/会话 ID/模型/产物完整；下一轮 `session_resumed`（同 sessionId，不重发 brief）；E2E 阶段 npm `0.0.36` 走 `session/load`，切本地构建后（声明 `resume`）实走 `session/resume`（6.3）；SSE 自动重连后实时收到回复，用量恢复。
- **提示词存档**：4 会话 71 条记录无残留占位符（除 `{{VERDICT}}`）；无旧无头产物。

## 5. 缺陷清单

> 编号 F1–F20；"修复"列对应第 6 节改动（F14/F15 为安卓端，F16 为本地适配器切换补修，F17 为 timeline 解析/清单追问卡死及角色过程折叠收口，F18–F20 为宠物领养平台 E2E 复测暴露的框架缺陷）。详细复现与根因见 5.1。

### 5.1 已修复缺陷

| 编号 | 级别 | 现象 | 根因 | 修复 |
|---|---|---|---|---|
| F1 | P0 | 冷启动 `doctor` 报 `ACP 握手失败：initialize 失败：ACP agent 连接已关闭`，ACP 模式不可用 | 首次测试时 `backend/config.json` 写死的 `["node","d:/project/pi-acp/dist/index.js"]` 路径尚不存在（`D:\project\pi-acp` 未提供）；当时临时改为 PATH `pi-acp` 并全局安装 `pi-acp@0.0.36`。用户要求改回本地构建后，本地 `dist` 已就位，但缺少 `node_modules`/`package.json`，直接运行报 `ERR_MODULE_NOT_FOUND: Cannot find package '@agentclientprotocol/sdk'` | 保留/恢复 `config.json` 的本地 `command`；在 `D:\project\pi-acp` 补 `package.json`（`type: module`、固定依赖版本）并安装本地依赖（`dist` 本体未改）；卸载 npm `pi-acp@0.0.36`，确认 `pi-acp` 不在 PATH 时 `doctor` 三角色仍握手成功（6.3） |
| F2 | P2 | `doctor` 展示的「启动命令」是 pi CLI 本体而非实际握手的 `pi-acp`；且不检查测试角色 | `doctor` 用 `command::resolve`，ACP 运行时用 `resolve_acp_command` | `doctor` 改用 ACP 同一解析函数并展示「启动命令（ACP）」；增加测试角色检查 |
| F3 | P1 | 角色窗口极短/报错的回合（如小会话 `/compact`）结束后，界面一直显示「执行中 / 正在处理… / 停止键」，需手动刷新才恢复空闲 | 发消息后立即 `GET /sessions/{role}` 的快照请求与 SSE `status=idle` 竞态，迟到的旧快照（running）覆盖了较新的 idle | 去掉 `sendRoleMessage` 的立即拉取；`loadRoleSession` 增加事件代次守卫：拉取期间有 SSE 事件到达则丢弃旧快照并短延迟重拉 |
| F4 | P1 | pi 的自动/手动压缩无 ACP `compaction_update`：压缩后不补发角色规则、无 compaction 记录；压缩结果/事件不完整 | `pi-acp`（npm `0.0.36` 与本地构建均如此；已实测本地构建的 `/compact` 仍发 `agent_message_chunk` 文本）把压缩开始/结束与手动结果都发成普通文本；框架只认 `compaction_update`/`compaction_summary_chunk` | 识别 pi-acp 的自动压缩通知（不拼进正文、记 compaction 轨迹）与 `Compaction completed.` 结果（保留文本）；置 `compaction_seen`，回合后补发 `brief-refresh` |
| F5 | P1 | 压缩回合的尾随通知被丢：dev 手动压缩 161k 实际成功，但框架只显示「开发上下文已压缩：完成」、`turn_end compaction=false`、无 agent 文本、无 brief 补发 | `run_prompt_turn` 用 `select!` 等「响应」与「通知」；JSON-RPC 响应先就绪时会直接 break，通道里紧挨着 end_turn 到达的 `agent_message_chunk`/`usage_update` 被丢弃 | 收到响应后先 `try_recv` 排空本轮已入队通知再收尾 |
| F6 | P2 | 头部 Model 下拉切换后，`state.pmModel`/弹层仍显示旧模型；重启/新会话会回到旧模型 | `/sessions/{role}/config` 只改 live `config_options`，不写 state；`applied_model` 也不更新 | 头部改 `model` 成功后把模型同步回 `state`（`patch_agents`），与弹层口径一致 |
| F7 | P2 | 遥测右栏停止键对「角色窗口手动发起的开发/测试回合」返回 409（`/tasks/{id}/stop` 只找长任务/聊天句柄） | `stop_task` 只调 `signal_stop_targeted`，无 job/chat 时不回退 ACP cancel | 无句柄时回退 `SessionManager::cancel`（与 `/sessions/{role}/cancel` 同通道） |
| F8 | P2 | 没有 `config.json` 或旧配置写 `command:"pi"/"codebuddy"` 时，pi 直接跑成 CLI 本体、CodeBuddy 不带 `--acp`，ACP 握手失败 | 内置默认 `command` 仍是无头时代的 `pi`/`codebuddy`；`resolve_acp_command` 把任何显式 command 当自定义适配器 | 默认 `command` 改为 `None`；`resolve_acp_command` 把「CLI 本体配名」视为按预设补齐（pi→pi-acp、codebuddy→`--acp`，保留附加参数），仅真正自定义命令才算显式 |
| F9 | P2 | 模型输出截断（ACP `max_tokens`/`max_turn_requests`）时不再弃用开发会话（旧逻辑只认 `length`） | ACP 把 pi 的 `length` 映射为 `stopReason: max_tokens`，`orchestrator` 仍匹配 `"length"` | 新增 `is_output_truncated`（length / max_tokens / max_turn_requests / max output），两处修复轮判断复用 |
| F10 | P2 | PM 页签回合结束后不显示思考行（只有直播时可见）；开发/测试窗口思考行排在回复之后 | `agent_thought_chunk` 只进 transcript，不进 PM 合并流来源（timeline）；`flush_turn_buffers` 先写 agent 再写 thought | thought 先于 agent 落盘；PM 的思考另记一条 timeline 动作（「思考过程」，详情为思考正文） |
| F11 | P2 | 开发/测试窗口点工具行详情为空或只有 `terminalId` 占位，看不到命令/路径/输出 | transcript 的 tool 条目只存 `content`；pi-acp 的 `rawInput`/`rawOutput`/`locations` 在 `tool_call_update` 里且未落盘；前端只读 `content` | transcript 增存 `rawInput`/`rawOutput`/`locations`；前端按 `toolCallId` 预汇总并在 tool/update 行展示 |
| F12 | P2 | 在 PM 窗口用 `/` 选 `/compact` 会被当普通聊天发进 `chat.jsonl`，污染需求记录，且不走压缩门禁/事件 | PM 统一发送出口走 `/chat`；斜杠命令只在开发者工具侧被识别 | 前端 `send()` 对 PM 的 `/compact` 改发 `compact` 事件（走 `POST /compact`），不进聊天 |
| F13 | P2 | `logs/acp-<role>.jsonl` 只有 agent→client 方向，`initialize`/`session/prompt`/`set_config_option`/`session/cancel` 等请求不落盘，测试无法从原始日志证明「走了什么」 | 日志文件只在 stdout 读取任务里写；stdin 发送路径不记日志 | stdout/stdin 共享同一日志句柄，两个方向都落盘（请求带 `id`+`method`，与响应/通知同格式） |
| F14 | P2 | 安卓端「模型与 Agent」弹层的测试卡片始终显示「默认模型」，对不上测试角色实际模型 | ACP 后后端 `TaskDto` 已有 `testModel`（会话级测试模型），安卓 `Api.kt` 的 `TaskDto` 未接该字段，测试卡片 `model` 写死为空串 | `android/.../data/Api.kt` 增加 `testModel`；`Sheets.kt` 测试卡片传 `task.testModel`（真机复测显示 `pi · sensenova-6.8-flash-lite`） |
| F15 | P2 | 安卓端对「独立测试/重测」任务点停止会把目标发成 `dev`，后端 409（独立测试句柄登记名是 `test`） | `StopDialog` 与 `suggestedStopTarget` 把 `dev`/`test` 都映射为 `dev`；后端 `stop_labels` 里只有 `target="test"` 才能命中独立测试句柄 | 安卓按 `job.agent` 分派：`dev→dev`、`test→test`、其余 `pm`；`stop()` 提示按目标区分（后端契约已核对） |
| F16 | P1 | 设置库里有 `test` 行（只存 CLI/模型）时，测试角色不再整体继承开发配置，`command` 为空而回落到 PATH 的 `pi-acp`；卸载 npm 包后测试角色启动失败（或误用 PATH 上的旧版适配器），本地 `dist` 只对 PM/开发生效 | `LoadedConfig::load` 仅在「配置文件与设置库都没有 test」时 `config.test = config.dev.clone()`；设置库一旦有 test 行就只套用 CLI/模型，自定义 `command` 丢失。另：`resolve_acp_command` 对 pi 的默认解析只认 PATH `pi-acp`，本地 `dist` 未被作为默认候选 | ① 新增 `inherit_dev_command_for_test`：test 无自己的 `command` 且与 dev 同 CLI 时继承 dev 的 ACP 启动命令（不同 CLI 或 test 自己配了命令时不继承）；② `resolve_acp_command` 在 pi 无显式命令时优先本地 `D:/project/pi-acp/dist/index.js`（存在时），否则回落 PATH `pi-acp`，适配器单测不再依赖 npm 包在 PATH；补 3 个 config 单测（`cargo test` 197 passed） |
| F17 | P0 | 任务在清单第 1 步检查通过后卡死：`task-27-20261218-112656` 16:57:17 后 PM 再无动作、`chatRunning=true` 持续约 2 小时、`/activity` 请求 panic；`backend.log` 6 次 `panicked at src/timeline.rs:77:18: byte index 11 is not a char boundary ... '已'` | ① F10 把 PM 多行思考写进 `timeline.md`，其中中文 Markdown 列表项以 `- ` 开头；`timeline::parse_line` 把任何 `- ` 开头行当作事件并做 `rest[11..19]` 字节切片，切在中文 UTF-8 中间→panic；② 第 1 步完成后 `spawn_advance_check` 先 `register_chat`（置 `chatRunning=true`）再 `Runner::open → Reporter::build → event_count → parse_line`，panic 使任务未走到 `begin_job`/发 PM 提示词/`clear_chat`；③ 旧 PM/DEV 动作行也混入 `/activity` 与 `recent_timeline`，角色过程与框架事件职责不清 | ① 角色思考/工具/框架指令不再写 `timeline.md`，只进 `sessions/<role>.jsonl`；`timeline` 只留框架事件；② `parse_event_prefix` 严格校验 ASCII 时间戳前缀并安全切片，非事件行/续行返回 `None`；③ `event_count`/`/activity`/`recent_timeline` 只认框架事件（旧角色动作行被过滤，seq 与分页对齐）；④ 前端三角色统一：角色过程按轮折叠（默认收起、两级内联展开、工具按 toolCallId 合并）、框架事件不可折叠直接穿插、PM 气泡仍取 `chat.jsonl`；⑤ 补 timeline/recent 回归测试，`cargo test` 202 passed（详见 6.4） |
| F18 | P1 | 同一轮 PM 先 `/plan` 后 `/prototype` 时，`/plan` 被静默覆盖、文档阶段整段消失；PM 在轮内 `sleep`/轮询等文档导致本轮不结束（自锁），最后自行写 docs/TESTS 并提前画原型；prompt 未禁止同轮多个 PM 长任务或轮询 | `server.rs` intents 为单值 HashMap、`set_intent` 重复登记以最新为准（last-wins）；`/plan`、`/prototype` 都要等本轮结束才执行，PM 轮内轮询使任务无法启动；`control_rule.md` 未写「调用后立即结束本轮」「同轮只登记一个长任务」 | ① `server.rs` 新增 `pending_intent_kind` + `conflicting_pm_intent`：同一轮不同类型的 PM 长任务（Plan/Prototype/Test）后者返回 409、保留先受理者；同类型仍允许覆盖；② `control_rule.md` 新增 4.1「长任务时序硬规则」；`brief_pm.md` 同步；③ 新增单测 `conflicting_pm_long_intents_are_kept_instead_of_overwritten`、`control_rule_serializes_pm_long_tasks`；详见 6.5 |
| F19 | P1 | ACCEPTANCE 用 `## AC-1：…` 标题写法时，`count_ac_items`/`parse_acceptance_items` 计 0 条 AC，`validate_docs` 会判失败；而 TESTS 解析接受 `### TC-n` 标题，两套解析口径不一致 | `workspace.rs` 两个 AC 解析器只剥列表/表格前缀与空白、不剥 `#`（首轮 PM 手写 ACCEPTANCE 即标题写法，被 AI 评审发现） | 两个解析器均剥 `#`；新增/扩展单测覆盖 `## AC-4`/`### AC-5` 标题与重复；真实 `/plan` 重跑通过（AC 12 条）；详见 6.5 |
| F20 | P2 | 思考在折叠块里排在所有工具之后，与真实发生顺序相反（acp 日志思考在首个 tool_call 前，transcript 却只有一个 turn_end 才写的 thought） | `session.rs` 只在 `flush_turn_buffers`（turn_end）把累计 `thought_text` 落盘；轮内工具调用先于它写 | 新增 `flush_pending_thought`，在 `tool_call`/`plan` 事件到达前先落盘并清空；`flush_turn_buffers` 复用 `write_thought_entry`；新增 2 个单测（thought 先于 agent、工具前 flush 只写一次）；详见 6.5 |

### 5.2 修复前后关键对比（回归证据）

| 项 | 修复前 | 修复后 |
|---|---|---|
| `doctor` | 握手失败 / 显示 pi CLI | 三角色 `启动命令（ACP）：C:\Program Files\nodejs\node.exe d:/project/pi-acp/dist/index.js` + `ACP 握手成功`，退出码 0；卸载 npm `pi-acp` 后复跑仍通过 |
| 适配器来源 | npm 全局 `pi-acp@0.0.36`（PATH） | 本地 `D:\project\pi-acp\dist` + 本地 `node_modules`；npm 包已卸载、`pi-acp` 不在 PATH；进程命令行、`initialize.agentInfo`（`pi-acp / 0.0.0-local`）与 ACP 日志均为本地构建（6.3） |
| 小会话 `/compact` 报错后界面 | 卡在「执行中 / 正在处理…」直至手动刷新 | 自动回到空闲，placeholder 恢复；`liveChip=false` |
| dev 压缩 161k | 事件「完成」、`compaction=false`、无 brief 补发 | PM 52k 压缩复测：agent 文本完整、`turn_end compaction=true`、`brief-refresh`（prompts seq25）、事件含 `Compaction completed. Tokens before: 52142…`；切本地构建后 PM 109,575 tokens 复测同样成功（6.3） |
| 头部切模型 | live=flash，state/弹层=lite | state 与 live 同步变化、切回同步恢复 |
| 右栏停止手动 dev 回合 | 409「开发当前没有在执行」 | 202；`turn_end cancelled=true`、`stopReason=cancelled`、状态 idle |
| PM `/compact` | 写入 `chat.jsonl` 成用户需求、PM 回复「Compaction completed…」 | 不进 `chat.jsonl`；走压缩接口（事件/门禁/规则补发），`prompts` 记 `manual /compact` |
| dev 工具行详情 | 空 / `{"terminalId":…}` | read 行显示 `{"limit":2,"path":"…/README.md"}` 与输出内容 |
| PM 思考行 | 回合结束消失 | PM 页签出现「思考过程」轨迹行，详情为思考正文；transcript 顺序 thought→agent |
| ACP 原始日志 | 0 个客户端请求 | `initialize`/`session/new`/`set_config_option`/`session/prompt`（含原话 `/compact`）均可见 |
| 同轮 `/plan` + `/prototype` | `/plan` 被 `/prototype` 静默覆盖，文档阶段不执行 | 后者 409、先受理的 `/plan` 保留执行；prompt 要求调用后立即结束本轮、不轮询；单测覆盖冲突矩阵 |
| ACCEPTANCE 标题写法 | `## AC-n：` 计 0 条，`validate_docs` 失败 | `##`/`###` 标题与 `-`/表格写法均可解析；本轮文档阶段 AC=12 校验通过 |
| 折叠块思考顺序 | thought 在全部工具之后（turn_end 才落盘） | 工具/计划前先 flush thought；dev 轮 transcript 中思考在对应工具前，前端按文件顺序列出 |

## 6. 修复改动与回归

### 6.1 改动文件（工作树，未提交）

| 文件 | 改动 |
|---|---|
| `backend/config.json` | 测试期间曾删掉 pm/dev 的 `command` 走 PATH；切回本地构建后恢复为 HEAD 的 `["node","d:/project/pi-acp/dist/index.js"]`（**最终无净改动**；`config.json` 不写 test，test 由继承逻辑/本地默认回退拿命令） |
| `backend/src/config.rs` | 内置默认 agent 不再写死 `command`（pi/codebuddy）；补 `inherit_dev_command_for_test`：test 仅配了 CLI/模型且与 dev 同 CLI 时继承 dev 的 ACP 启动命令（F16）；新增 3 个单测 |
| `backend/src/acp/session.rs` | `resolve_acp_command` 识别裸 CLI 名并按预设补齐、pi 无显式命令时优先本地 `D:/project/pi-acp/dist/index.js`（存在时，否则 PATH `pi-acp`）+ `acp_command_preview`；pi 压缩文本识别（自动通知不拼正文、手动结果保留并标记）；响应后排空尾随通知；thought 先于 agent 落盘；tool 条目保存 rawInput/rawOutput/locations；**F17 收口：角色 tool_call/tool_call_update 与 PM 思考不再写 timeline，只进 transcript**（清理 reporter 传递链与旧 action 辅助）；新增 2 个单测（适配器预设单测改为不依赖 PATH 上的 `pi-acp`）；**F20**：`flush_pending_thought` 在 `tool_call`/`plan` 前把思考落盘，`write_thought_entry` 复用；新增 2 个单测（thought 先于 agent、工具前 flush 只写一次） |
| `backend/src/timeline.rs` | **F17**：`parse_event_prefix` 严格校验 `- YYYY-MM-DD HH:MM:SS ` ASCII 前缀并安全切片，非事件行/多行详情续行返回 `None`（不再 panic）；`TimelineEvent::is_framework_event()`；`event_count` 只计框架事件；删除写侧 `action/action_with_detail`，保留旧行解析兼容；新增/调整 timeline 单测（共 7 条） |
| `backend/src/acp/client.rs` | acp 原始日志双方向落盘（stdin 请求 + stdout 响应/通知共享句柄） |
| `backend/src/doctor.rs` | 用 ACP 解析结果展示「启动命令（ACP）」；增加测试角色自检 |
| `backend/src/server.rs` | `/sessions/{role}/config` 改模型后同步 state；`/tasks/{id}/stop` 无句柄时回退 ACP `session/cancel`；**`/activity` 只收集框架事件**（旧角色动作行不返回）；**F18**：新增 `pending_intent_kind`/`conflicting_pm_intent`，同轮不同类型 PM 长任务 409 保护 + 单测 `conflicting_pm_long_intents_are_kept_instead_of_overwritten` |
| `backend/src/workspace.rs` | **`recent_timeline` 只返回最近 N 条框架事件的原始行**（跳过旧角色动作与续行）；**F19**：`count_ac_items`/`parse_acceptance_items` 兼容 `##/### AC-n：` 标题 + 标题用例回归测试 |
| `backend/src/orchestrator.rs` | 截断判断 `is_output_truncated`（length/max_tokens/max_turn_requests）；新增 1 个单测 |
| `backend/src/agent/command.rs` | `via_fallback` 标注 `#[allow(dead_code)]`（doctor 不再直接使用） |
| `web/src/App.vue` | 角色消息发送不立即拉快照；`loadRoleSession` 事件代次守卫 + 有限重试；会话事件计数 `roleEventSeq` |
| `web/src/components/ChatPanel.vue` | PM `/compact` 走压缩接口；工具详情汇总 `rawInput`/`rawOutput`（按 toolCallId 预扫描）；**F17 收口：三角色统一按轮折叠角色过程（默认收起、块头「已完成，用时 X」、两级内联展开、工具按 toolCallId 合并为一条）；PM 气泡取 `chat.jsonl`、过程取 PM transcript；框架事件不可折叠直接穿插；`traceHasOlder/Newer` 对三角色生效；滚动跟随同时监听 transcript 与 events** |
| `web/src/style.css` | 一轮折叠块、步骤行、内联详情与展开箭头样式（默认收起、悬停/焦点态） |
| `android/app/src/main/java/com/aiteam/mobile/data/Api.kt` | `TaskDto` 接入 `testModel`（ACP 会话级测试模型） |
| `android/app/src/main/java/com/aiteam/mobile/ui/Sheets.kt` | 测试卡片显示 `task.testModel`；StopDialog 停止目标按 `job.agent` 分派（`test→test`） |
| `android/app/src/main/java/com/aiteam/mobile/AppViewModel.kt` | 停止提示区分 test；`suggestedStopTarget` 同步为 `dev→dev/test→test` |
| `docs/ACP迁移测试报告.md`（新增） | 本报告 |
| `docs/testcases/ACP迁移-冒烟测试用例.md`（新增） | 26 条 ACP 冒烟用例与执行记录表；补 2026-12-19 折叠/timeline 收口复测与 S03/S05/S24/5.4 口径 |
| `docs/testcases/ACP会话与角色窗口-测试用例.md` | pi ACP 命令前置改为本地构建 `D:\project\pi-acp\dist`；补 `test` 命令继承与 `resume` 说明；更新 T-A04/T-A12/T-A13，新增 T-A22（按轮折叠）/T-A23（timeline 只存框架事件与旧数据兼容）及复测记录 |
| `docs/testcases/安卓客户端-测试用例.md` | 增补 ACP 迁移回归记录、A-1/A-2 缺陷、已知边界（角色窗口/压缩/原生命令仍走网页端）；补本地适配器复测记录 |
| `docs/testcases/测试用例清单.md` | 新增 P7（本地 pi ACP 适配器）、Y 组 T-Y06/T-Y07（角色过程折叠、timeline 只存框架事件） |
| `AGENTS.md`、`backend/README.md` | 环境前置与 ACP 接入说明补充：pi 用本地 `D:\project\pi-acp\dist` 构建（目录内需有 `node_modules`），不使用 npm 全局 `pi-acp`；test 同 CLI 继承 dev 命令；**角色过程只进 transcript、timeline 只存框架事件、前端按轮折叠**的架构与数据边界 |
| `backend/prompts/control_rule.md`、`brief_pm.md`、`index.md` | **F18**：新增 4.1「长任务时序硬规则」——同一轮只登记一个 PM 长任务、调用 `/plan`/`/prototype` 后立即结束本轮（不 sleep/轮询）、文档/原型完成不会自动续跑；`brief_pm` 同步；索引描述更新 |
| `docs/宠物领养平台-全流程验收测试报告.md`（新增）、`docs/testcases/宠物领养平台-全流程验收测试用例.md`（新增）、`docs/testcases/测试用例清单.md`（Z 组）、`docs/testcases/README.md` | 宠物领养平台全新 E2E 的用例（P-01～P-16）、记录表、报告与证据索引；`docs/evidence/pet-adoption-20261219/` 归档 66 张截图（测试者 + 开发/PM r4/r5 与缺陷前后） |
| `docs/testcases/ACP会话与角色窗口-测试用例.md` | 新增 T-A24（同轮多 PM 长任务冲突不覆盖）、T-A25（AC 标题/列表兼容校验）、T-A26（思考先于工具落盘）与 2026-12-19 E2E 复测记录 |
| 仓库外：`D:\project\pi-acp\package.json` / `package-lock.json` / `node_modules\` | 为本地 `dist/index.js` 补齐 ESM 包元数据与运行时依赖（SDK/cross-spawn/zod）；`dist/index.js` 本体未修改 |

### 6.2 回归验证结果

| 验证 | 结果 |
|---|---|
| `cargo build`（backend） | 成功 |
| `cargo test`（backend） | **206 passed / 0 failed**（F17 后 202；本轮 F18–F20 新增 4：同轮 PM 长任务冲突 1、长任务时序 prompt 1、thought 先于 agent 1、工具前 flush thought 1；另 F19 扩展/新增 AC 标题断言） |
| `npm run build`（web，vue-tsc + vite） | 成功 |
| `ai-team.exe doctor` | 退出码 0；三角色 ACP 握手成功 |
| 修复后复测 S01 | 通过（见上） |
| 修复后复测 S13/S16（压缩） | 会话 A 小会话 `/compact` 报错后界面自动回空闲；E2E PM 52k 压缩成功（agent 文本 + compaction=true + brief-refresh + 事件）；E2E dev 161k 在修复前压缩、修复后以 `session/load` 恢复后再压（PM 路径验证）；切本地构建后 PM 109,575 tokens 复测成功（6.3） |
| 修复后复测 S08（头部模型） | state 与 live 同步（flash↔lite） |
| 修复后复测 S25/S26 | 重启后 `session_resumed`（同 sessionId、不重发 brief）；E2E 阶段用 npm `0.0.36` 走 `session/load`，切本地构建后走 `session/resume`（6.3）；页面不刷新自动重连并实时收到 `RESUME` |
| 修复后复测 S10/S11/S17/S18 | 切 CodeBuddy（PM/开发）与切回 pi、PM/开发新会话重置与 brief 重发、回放一次均通过；切本地构建后复测会话级 PM CLI 往返（CodeBuddy → pi）通过（6.3） |
| 修复后复测 F16（测试角色命令继承） | `doctor` 测试角色显示本地 `d:/project/pi-acp/dist/index.js`；会话 C 独立测试重测由本地适配器启动并产出 `TEST-2.md`（6.3） |
| 修复后复测 F7（右栏停止） | 开发长回合中 `POST /stop {target:"dev"}` → 202；`turn_end cancelled=true`；状态 idle；界面空闲 |
| 修复后复测 F10/F11/F12 | PM 页签「思考过程」行与详情；read 工具详情含 path + 输出；PM `/compact` 不进 chat.jsonl、走压缩接口 |
| 修复后复测 F13 | `logs/acp-dev.jsonl` 出现 `initialize`/`session/new`/`set_config_option`/`session/prompt`（含原话与 `/compact`） |
| 安卓端 ACP 回归（真机） | `assembleDebug` 通过并覆盖安装；在 ACP 后端上跑通 A1/A2/B1/C2/C3(接口+弹层)/C4/D1/D2/E1/E2：ACP 聊天发送与回复（`ANDROID-OK`）、模型列表来自 ACP（pi 10 / CodeBuddy 18）、切 PM→CodeBuddy+`deepseek-v4.1-flash` 并切回、轨迹 48 条与 `/activity` 一致并打开思考详情、完整记录 16 条与 `chat.jsonl` 一致 |
| 安卓端修复复测（F14/F15） | 测试卡片显示 `pi · sensenova-6.8-flash-lite`（修复前「默认模型」）；停止目标映射 `test→test` 已改并核对后端 `stop_labels` 契约；PM 停止接口在 ACP 下实测 202 + `turn_end cancelled=true` + 事件「用户停止了 PM 这一轮回复」 |
| 修复后复测 F17（折叠/timeline 收口） | 后端 202 passed；旧任务 `/activity` 仅框架事件、无 panic、`chatRunning` 复位；浏览器实测 PM/开发折叠块、两级内联展开、框架事件直接穿插；详见 6.4 |
| 修复后复测 F18/F19/F20（宠物 E2E） | 206 passed；F18 同轮冲突矩阵单测 + prompt 时序断言通过；E2E 重跑时 PM 只提交单一 `/plan` 并立即结束本轮，文档阶段通过（AC 12 条、TC 33 条）；F19 标题解析回归通过；F20 后 dev/test transcript 思考位于对应工具前；详见 6.5 |
| 完整重跑（修复后） | **E2E 已完整重跑**：宠物领养平台 4/4 步、打回 1 次、5 次检查、独立测试 34/34、交付、交付后重置干净基线（6.5）；目标模式（Goal）仍为基线构建上的旧跑，提交前建议补跑 |
| 未整套重跑 | 目标模式（会话 C，02:38–02:58）在基线构建上执行；修复后未重跑；其余受影响路径已逐项回归，E2E 已完整重跑 |

### 6.3 本地 `pi-acp` 构建切换复测（2026-12-18 12:10–13:40）

用户要求 pi-acp 使用本地构建 `D:\project\pi-acp\dist`、不要 npm 安装版本。处理与复测如下：

**适配器侧**

- 本地 `D:\project\pi-acp\dist\index.js`（144,763 字节，2026-12-17 07:45）为未打包 ESM 构建，直接运行缺依赖报 `ERR_MODULE_NOT_FOUND: Cannot find package '@agentclientprotocol/sdk'`。
- 在 `D:\project\pi-acp` 新增 `package.json`：`name: "pi-acp"`、`version: "0.0.0-local"`、`type: "module"`、`private: true`，固定依赖 `@agentclientprotocol/sdk@0.26.0`、`cross-spawn@7.1.2`、`zod@3.25.76`；`npm install` 装入本地 `node_modules`（8 个包）；生成 `package-lock.json`。`dist/index.js` 本体未改。
- 本地构建比 npm `0.0.36` 新（源文件 diff：+403 / −103 行），差异含 `src/acp/extension-ui-form.ts`、扩展发现、`session/list`/`fork`/`resume` 能力声明与 `resumeSession`；`initialize.agentInfo` 为 `pi-acp` / `0.0.0-local`，能力 `loadSession=true`、`sessionCapabilities={list,close,delete,fork,resume}`。
- 卸载全局 npm 包：`npm uninstall -g pi-acp`（移除 9 个包），`Get-Command pi-acp` 为空、`%APPDATA%\npm\node_modules\pi-acp` 不存在。
- `backend/config.json` 恢复 pm/dev 的 `command: ["node","d:/project/pi-acp/dist/index.js"]`；新增 F16 修复使设置库已有 `test` 行时测试角色仍继承开发的启动命令；并让 `resolve_acp_command` 在 pi 无显式命令时也优先本地 `dist`（存在时），避免任何路径回落到 PATH 的旧 `pi-acp`。
- `cargo test`：197 passed / 0 failed（新增 config 3 条；适配器预设单测改为不依赖 PATH 上的 `pi-acp`）；`cargo build` 成功；后端 12:13 重启，13:35 再次重建并重启（含本地默认回退改动）。

**实跑复测**

| 项 | 结果 | 证据 |
|---|---|---|
| `doctor`（npm 已卸载后） | 通过 | PM/开发/测试三角色均 `启动命令（ACP）：C:\Program Files\nodejs\node.exe d:/project/pi-acp/dist/index.js` + `ACP 握手成功：ACP v1 · pi ACP adapter`，退出码 0 |
| 进程与协议 | 本地构建 | 进程 `"C:\Program Files\nodejs\node.exe" d:/project/pi-acp/dist/index.js`（父进程 `ai-team.exe`）；会话 A/B/C 的 `logs/acp-pm.jsonl` `initialize` 响应 `agentInfo={"name":"pi-acp","version":"0.0.0-local"}` |
| 模型列表（ACP 探测） | 通过 | `GET /api/models?cli=pi&refresh=true` 返回 10 个模型（本地适配器经 `initialize` + `session/new` 读取 `configOptions.model`，不调用模型） |
| 新会话 + 历史回放（会话 A） | 通过 | 12:21:38 `POST /chat` 202 → 「已切换 PM agent：本次回放全部聊天记录（20 条消息）」→ 启动本地适配器、`已连接 …（load=true resume=true systemPrompt=false）`；`acp-pm.jsonl` 方法序列 `initialize → session/new → session/set_config_option → session/prompt`；12:21:46 回复 `LOCAL-OK`，新 sessionId `01a28762-5bfe-756f-8f6c-db6bdd73bcb6` |
| 重启后 `session/resume`（会话 B） | 通过 | 12:23:57 发消息 → `acp-pm.jsonl` 为 `initialize → session/resume → session/set_config_option → session/prompt`（**无** `session/load`/`session/new`）；`sessions/pm.jsonl` 新增 `session_resumed`（同 sessionId `01a2853b-20e2-741c-9efb-e2fb727d1572`）、无 `brief`；12:24:02 回复 `LOCAL-RESUME` |
| 手动压缩（会话 C PM） | 通过 | 12:35:45 `POST /compact {target:"pm"}` 202（会话经 `session/resume` 恢复）→ 事件「PM 上下文已压缩：Compaction completed. Tokens before: 109575 …」；`sessions/pm.jsonl`：`user /compact` → `agent Compaction completed…` → `turn_end compaction=true` → `brief-refresh`；`acp-pm.jsonl` 含 `session/resume` 与 `/compact` prompt |
| 独立测试角色（会话 C 重测） | 通过 | 12:26:10 `POST /control/retest` 202 → 「启动 测试 ACP agent（…d:/project/pi-acp/dist/index.js）」「测试 ACP 已连接…（load=true resume=true…）」；`acp-test.jsonl`：`initialize → session/new → session/set_config_option → session/prompt`，`agentInfo` 为本地构建；12:29:11 `TEST-2.md` 4 条 TC 全部通过 + `CHECK: PASS`，回到 `delivered` |
| 会话级 CLI 往返（会话 B PM） | 通过 | 12:40 `PUT /agents {pm:{cli:"codebuddy",model:"deepseek-v4.1-flash"}}` → 启动 `codebuddy.cmd --acp`、回复 `CB-LOCAL-OK`；12:42 切回 `pi` + `sensenova-6.8-flash-lite` → 启动本地 `d:/project/pi-acp/dist/index.js`、回放 14 条、回复 `PI-LOCAL-OK`；证明自定义 `command` 不会妨碍会话级 CLI 切换 |
| 重建后复测（13:36，会话 B） | 通过 | 含本地默认回退改动的最终二进制重启后发消息：`initialize → session/resume → session/set_config_option → session/prompt`，回复 `FINAL-OK`（确认最终构建仍走本地适配器与 `resume`） |
| 安卓端（真机） | 通过（启动显示） | 12:49 启动 App，会话 A 显示本地适配器新回复 `LOCAL-OK`（`workspace/android-acp-20261218/30-local-adapter-launch.png`）；后端 API 契约未变，未重复整套安卓回归 |
| 小会话压缩失败路径 | 通过 | 会话 B 33k 上下文 `POST /compact {target:"pm"}` 返回 202 后记警告「Nothing to compact (session too small)」，无卡死；与 F4/F5 修复后语义一致 |

**未在本地构建上重跑的部分**：E2E 全链路（约 3 小时）与目标模式完整流程、安卓端整套交互回归。它们此前在 npm `pi-acp@0.0.36` 上执行；本地构建在本次覆盖的路径上行为一致或更优（`session/resume`）。建议提交/发布前用本地构建分别完整重跑一次 E2E 与目标流程。

### 6.4 角色过程折叠 + timeline 收口复测（2026-12-19 08:20–08:45）

**背景与根因（F17）**

- 2026-12-18 16:57:17 任务 `task-27-20261218-112656` 第 1 步检查通过后，PM 再无动作、`chatRunning=true` 持续约 2 小时；`/api/tasks/{id}/activity` 读取也会 panic。
- `backend.log` 有 6 次 `panicked at src/timeline.rs:77:18: byte index 11 is not a char boundary ... '已'`，最后一次紧接 16:57:17「第 1 步已完成」日志之后。
- 直接原因：F10 把 PM 的多行思考写进 `timeline.md`（`timeline.md:412` 起），其中中文 Markdown 列表项以 `- ` 开头（如 L545 `- 只使用已连接设备…`）；旧 `parse_line()` 把所有 `- ` 行当事件并做 `rest[11..19]` 字节切片，切在「已」字中间 → panic。
- 致命路径：第 1 步完成 → `after_advance_check` → `spawn_advance_check` 先 `register_chat`（`chatRunning=true`）→ `Runner::open` → `Reporter::build` → `event_count` → `parse_line` panic；任务未执行到 `begin_job`/PM 追问提示词/`clear_chat`，于是卡在 1/3 且 `chatRunning` 残留。当时 PM ACP 会话本身 `status=idle`、`running=false`、`queued=0`（最后 prompt id=6 `end_turn`），并非模型或 ACP 挂起。

**改动**

- `timeline.md` 只存框架事件：`session.rs` 删除 `tool_call` / `tool_call_update` / PM 思考写 timeline 的三处调用；角色过程（思考/工具/框架指令/计划）只写 `sessions/<role>.jsonl`（+ SSE）。
- `parse_line` 改为严格校验 `- YYYY-MM-DD HH:MM:SS ` ASCII 前缀并安全切片；多行详情续行、中英文 `- ` 列表项返回 `None`；旧 `[pm]/[dev]/[test]` 行仍可解析但由读取侧过滤。
- `event_count` / `/activity` / `recent_timeline` 只认框架事件（`agent.is_none()`）；旧 timeline 里的角色动作行与续行不再进入分页/序号，`seq_base` 与 `/activity` 对齐。
- 前端三角色统一：角色过程按「轮」折叠（默认收起，块头「已完成，用时 X」；失败/取消/执行中对应状态；展开后每个步骤默认收起、可再展开内联详情；`tool_call`+`tool_call_update` 按 `toolCallId` 合并为一条；框架指令/角色规则/计划也是步骤）。框架事件来自 timeline、不可折叠、直接按时间顺序穿插；PM 气泡取 `chat.jsonl`、过程取 PM transcript；开发/测试气泡与过程取各自 transcript；`chat.jsonl` 同文事件只显示一次。

**复测结果**

| 项 | 结果 | 证据 |
|---|---|---|
| 编译/单测 | 通过 | `cargo test --quiet` **202 passed / 0 failed**；`cargo fmt -- --check` 通过；`cargo build` 成功；`npm run build` 成功 |
| doctor | 通过 | 三角色 `启动命令（ACP）：…d:/project/pi-acp/dist/index.js` + `ACP 握手成功`，退出码 0 |
| 旧任务解卡 | 通过 | 重启后 `task-27-20261218-112656`：`chatRunning=false`、`status=chatting`、`updatedAt` 仍 16:57:17、清单仍 1/3 done；`/activity` 返回 25 条、`agent` 全空、无新 panic；旧 `[pm] 思考过程` / `[dev] 调用工具` 行被过滤 |
| 浏览器折叠（Chrome DevTools MCP） | 通过 | PM 页签 2 个折叠块「已完成，用时 36 分 13 秒」「已完成，用时 5 分 27 秒」，默认收起；展开第一个 55 步（`brief` 1 / `thought` 1 / `tool` 53）；开发页签 1 个折叠块「已完成，用时 1 小时 23 分 9 秒」，展开 186 步（`brief` 1 / `command` 1 / `thought` 1 / `tool` 183，按 toolCallId 合并）；最终回复气泡都在折叠块外 |
| 步骤详情 | 通过 | 展开「思考 · …」后内联显示完整思考正文（`详情标签=思考内容`）；展开「执行命令 · …」后显示具体命令/输出（`工具详情`）；外层/内层均默认收起 |
| 框架事件/去重 | 通过 | 开发页签 25 条 `.row.r-trace` 全为 `SYS`（无角色动作行）；`第 1 步已完成（1/3）` 在页面只出现 1 次；PM/开发页签均直接穿插阶段、状态、检查、启动/连接等框架事件 |
| 新轮次写入 | 部分（环境阻塞） | 对会话 B 发「读 README 前 3 行」：pi 返回 `Authentication required: 401: unknown pool key`（`sk-pool-lite` 与本机 8001 代理不匹配），transcript 记录 `user` + `turn_end error`；`timeline.md` 只追加 `[警告] Authentication required…`，未写任何 `[pm]` 工具/思考行。未按规则换用其它模型顶替；新写入路径由 `session.rs` 改动 + 202 单测覆盖 |
| 旧数据兼容 | 通过 | 旧 timeline 多行中文详情不再 panic；旧角色动作行不参与 `/activity` 计数与页面显示；角色过程仍可从旧 transcript 折叠查看；旧文件未删除 |

**未完成/待办**

- `task-27` 重启后仅复位了 `chatRunning`；清单第 2/3 步的自动追问不会在启动时补跑，需用户再发一句触发（或 PM 侧再派单）。未擅自替用户发送后续指令。
- 本机 pi provider 401（`unknown pool key`）导致未能做「新轮次执行后 timeline 无角色动作、transcript 有 tool/thought」的完整实跑；恢复 pi 池密钥后建议补跑一次读文件轮并复核。
- 安卓端 `轨迹` 读 `/activity`；本次改动后安卓轨迹只显示框架事件（角色过程在网页角色窗口折叠块）。未改安卓代码，也未重复整套安卓真机回归；这是本次数据边界变化的已知影响，需产品确认是否接受。

### 6.5 全新 E2E 复测：宠物领养平台（2026-12-19 09:14–16:40）

pi provider 密钥恢复后，按用户要求用全新项目「暖爪宠物领养平台」完整重跑（PM→开发→检查→独立测试→交付），并全程用 Chrome DevTools MCP 做真实用户点击/截图验收。完整记录见 `docs/宠物领养平台-全流程验收测试报告.md` 与 `docs/testcases/宠物领养平台-全流程验收测试用例.md`，这里只列框架侧结论。

**运行与环境**

- 项目 `workspace/pet-adoption-20261219`、会话 `task-39-20261219-091728`；后端 8787 生产 dist（本轮未改前端）；模型 PM/DEV/TEST 均 `pi` + `shangtang-lite/sensenova-6.8-flash-lite`（`acp-test.jsonl` 的 `set_config_option` 同值）；无 401/unknown pool、无 panic。
- 流程：09:17 创建；09:25 首条需求；09:42 原型；10:13 文档阶段通过（AC 12 条、TC 33 条）；清单 4 步；10:20–13:15 四步开发（第 2 步换单、第 3 步修复 1 次）；13:20–13:44 独立测试 34/34；13:44:52 交付；13:55–13:57 用户指出数据问题后重置基线。

**本轮暴露并修复的框架缺陷**

| 编号 | 结论 |
|---|---|
| F18 | 首轮 PM 同轮 `/plan`+`/prototype`，`/plan` 被单槽 intents 覆盖、文档阶段未执行；PM 轮内 sleep 轮询自锁。修复：同轮不同类型 PM 长任务 409 保留先受理者 + prompt 4.1 时序规则 + 2 单测。回归：用户反馈后 PM 重走 `/plan`，10:13 文档阶段通过；后续 PM 只提交单长任务、立即结束本轮。 |
| F19 | 首轮 PM 手写 ACCEPTANCE 用 `## AC-n：` 标题，旧 AC 解析器计 0 条；修复为兼容 `##/###` 标题并扩展单测；真实 `/plan` 重跑 AC=12 通过。 |
| F20 | 思考只在 turn_end 落盘，折叠块中排在工具之后；修复为 `tool_call`/`plan` 前 flush；dev/test transcript 顺序恢复；2 单测。 |

**本轮发现的产品/流程缺陷（非框架，详见宠物报告 4.1）**

- D-01（=F18 现场）、D-02（第 1 步 AC-2 提前判通过，REVIEW-2 补验并说明实际完成于第 2 步）、D-03（种子 `p1..p6`/混合状态/类型漂移 → 第 2 步换单统一 `NA-001..006` 全 pending）、D-04（申请 `id=app-uuid`+`code`、响应包裹不一致 → 第 3 步契约对齐）、D-05（`[hidden]` 被 `.btn`/`.modal-mask` 的 display 覆盖：详情常驻「已领养」按钮 + `/admin` 初始双弹层挡登录 → 全局 `[hidden]{display:none!important}`，REVIEW-3 判不通过、修复后 REVIEW-4 通过）、D-06（独立测试改脏数据，PM 交付汇报/REVIEW-5 仍称干净基线 → 用户指出后重置 6 pending/0 申请、更正 `DELIVERY.md`、移除 `code` 别名）；D-07（两次检查报告漏 TC 被框架提醒，当轮补全）。

**框架/时间线/折叠侧证据（最终态）**

- `state`：`delivered`、plan 4/4、reviews 5、testReports 1、delivery 已登记；`sessions/{pm,dev,test}.jsonl` 分别记录思考/工具/计划与 turn（test 独立会话 `01a28cbe-…`）。
- `timeline.md` 154 行 = 104 条框架事件 + 16 阶段标题；无 `[pm]/[dev]/[test]`/角色动作行；`/activity` total=120（104+16）、`agent` 全空、seq 0..119 连续；`backend.log` 09:17 后 0 panic / 0 认证失败（仅 2 条 TC 覆盖提醒）。
- 浏览器：折叠默认收起、块头时长正确（PM 36 分 13 秒、dev 10 分 41 秒、test 等）；两级内联展开；工具按 toolCallId 合并；SYS 直接穿插；无「轨迹」页签；交付态显示「已交付·打回 1 次」「清单 4/4」、TEST-1/DELIVERY 硬证据。
- 交付态：`P-12-delivered-ui.png`、`P-12-final-home-clean.png`；最终基线 6 只全 pending、0 申请、服务 10100 运行。

**尚未覆盖/环境边界**

- 本轮由测试者（lead）做真实浏览器验收，未把 390px 全部页面重新点一遍；390 证据来自开发 r4 截图、PM 复核与独立测试 TC-32（页面无横滚；`/admin` 宽表在 `.table-scroll` 内滚动）。
- 目标模式（Goal）未在本轮重跑；`task-27` 旧任务仍停在 1/3，未替用户发送后续消息。
- 管理端口令仍为演示口令 `admin123`；`pets`/`applications` 的 `id`/`age`/`gender` 契约、下架/上架、删除级联、401 边界已写进 HANDOFF/ASSIGN/TESTS，并由独立测试与真实用户验收覆盖。

## 7. 遗留风险与未验证项

> 以下为代码静态审查 + 测试观察得到的未修复/未验证项；不阻塞本次结论，建议提交前评估或登记。

| 编号 | 级别 | 内容 | 依据/状态 |
|---|---|---|---|
| K1 | P1 | **运行中「新会话」/ 角色窗口排队消息与 Runner 的 state 写回竞态**：正在跑的 Runner 回合结束后可能把旧 `pmSessionId/devSessionId/testSessionId` 写回；`/sessions/{role}/new` 会等当前 turn 结束才 rotate；开发首轮运行中从开发窗口发消息可能带着过期 `state_session_id=None` 轮换掉刚建立的会话并覆盖 `status/job` | 静态审查（`server.rs` 角色会话接口、`orchestrator.rs` 保存/合并逻辑）；测试未构造出该时序，未复现 |
| K2 | P1 | **旧无头会话兼容**：旧任务确定性 dev/test 会话 ID 可能被 pi-acp 全局扫描到并 `session/load`，不新建会话也不下发 brief；旧 PM 占位 ID 被过滤后新建但旧 `chat.jsonl` 不回放 | 静态审查（旧 state + `~/.pi/agent/sessions` 存在对应会话文件）；未拿旧任务实测 |
| K3 | P2 | `compactLogBytes` 读的是累计 `logs/acp-dev.jsonl` 大小；超过 4MiB 后不会回落，之后每次派开发都会先 `/compact`（修复后日志含双向流量，增长更快） | 静态审查；E2E dev 日志约 2MB 未触发 |
| K4 | P2 | 启动/brief 静默轮不可取消，角色窗口在 brief 轮点停止可能只取消 brief 但仍标 `brief_delivered=true` | 静态审查；未实测 |
| K5 | P2 | `prompts.jsonl` 的 `seq` 计算与追加无跨角色锁，并发（PM chat 与 Dev 长任务同时写）存在重复/交错风险 | 静态审查；本次 71 条记录 seq 连续、未复现 |
| K6 | P2 | 角色会话 SSE 无去重（`entry` 直接 append，快照重载可能重复行）；`session_resumed` 不广播到角色 SSE（重启后需刷新/重拉才见） | 静态审查；本次未观察到重复行；`session_resumed` 在 PM 页签以系统行显示、角色窗口需刷新，属已知差异 |
| K7 | P2 | **文档漂移**：`docs/testcases/测试用例清单.md` L/M/R 组、`会话压缩-测试用例.md`、`打回修复-测试用例.md`、`打回上限反思-测试用例.md`、`docs/提示词位置清单.md` 仍引用已删除的无头产物（`.prompt.md`、`fix-*.prompt.md`、无头 RPC 等）；`backend/README.md`/`AGENTS.md` 仍有旧「聊过锁定」「超时/暂停」等表述 | 静态审查；本次已改 ACP 专项的 pi 命令前置、新增冒烟文档并在 5.4 写明口径；`AGENTS.md`/`backend/README.md` 已补本地 `pi-acp` 与 `resume` 说明；其余旧文未批量改，建议下一轮统一梳理 |
| K8 | P2 | ACP agent 子进程不随任务结束/停止/删除回收（每任务每角色最多 3 个常驻）；长期运行会累积 | 静态审查；现场可观察到多个 pi-acp/node 进程 |
| K9 | P2 | CodeBuddy 的压缩事件（`compaction_update` schema 为 upsert，字段 `compactionId/status/summary/error`，无 `preTokens/tokensBefore`）未实测；代码按每条 update 落一条记录且压缩前 token 取不到 | 静态审查；本机 CodeBuddy 模型切换/对话已实测（S10/S11），压缩未覆盖 |
| K10 | P3 | 其它观察：`session/resume`/`session/load` 120s 超时对超大历史可能触发回退新建；`pm_gate` 多处设置但未实际使用（PM 串行由 ACP actor FIFO 保证）；PM 输入框 `/compact` 修复后带自定义指令的 `/compact xxx` 也走压缩接口（无 instructions 入参）；角色窗口头部 config/mode 下拉运行中未禁用（请求会等 turn 结束才返回）；工具动作行很密（E2E dev 约 540 条 update） | 静态审查/测试观察 |
| K11 | P2 | **设置面板全局切换 CLI 与自定义 `command` 的交互**：`apply_settings` 只清除「能识别为另一个 CLI」的命令；`["node","…/pi-acp/dist/index.js"]` 识别不出，若在设置面板把 pm/dev 全局 CLI 从 pi 改为 CodeBuddy，`command` 不会被清除，可能仍启动 pi 适配器（新任务）；旧任务绑定的 pi 会因 `configured_cli != bound` 丢掉显式命令，但 pi 默认解析现在优先本地 `dist`，仍可启动本地适配器。**会话级切换（「本会话的模型」）不受影响，已实测通过（6.3）** | 静态审查（`config.rs::apply_settings`、`orchestrator.rs::session_agent_cfg`）；既有单测明确要求无法识别的自定义命令保留，未改语义。使用本地 `pi-acp` 时建议用会话级切换，或全局改 CLI 时同步调整 `config.json` 的 `command` |
| K12 | P3 | **旧 timeline 畸形续行的解析边界**：`parse_line` 无状态逐行解析；若旧多行详情的续行恰好以 `## ` 或合法 `- YYYY-MM-DD HH:MM:SS ` 开头，仍会被当成事件（不再 panic，但会多算/错算）。已扫描现有 workspace 5 处多行详情，无此类续行 | 静态审查；新写入不再产生角色多行详情，风险仅限旧 timeline；后续如需彻底消除，应把 timeline 改为结构化存储或给续行强制缩进/转义 |

## 8. 安卓端 ACP 兼容性验证（真机）

网页端跑完后，按同样口径检查了安卓端是否需要随 ACP 迁移同步改变，并在已连接设备（OnePlus 3 / LineageOS Android 9，`adb` 直连）上实测。详细记录见 `docs/testcases/安卓客户端-测试用例.md` 的「ACP 迁移回归」节。

### 8.1 结论

**安卓端无需大改即可在 ACP 后端上使用主链路**；需要同步的只有 2 处展示/契约问题（F14/F15），均已修复并在设备上复测。ACP 的运行时变化（ACP 会话、三角色窗口、压缩、原生命令）对安卓端是透明的——安卓仍走同一套 `/api`：`GET /tasks`、`GET /chat`、`POST /chat`、`POST /stop`、`PUT /agents`、`GET /models`、`GET /activity`、`GET /notifications`。

> 2026-12-19 数据边界变化的影响：安卓端「轨迹」读 `/activity`；timeline 收口后 `/activity` 只返回框架事件，**安卓轨迹不再出现角色思考/工具调用行**（这些过程只在网页角色窗口的折叠块里）。本次未改安卓代码、未在真机重复回归；如需手机端也看角色过程，应另排期从 `/sessions/{role}` 的 transcript 取数。

### 8.2 设备验证结果（`task-38-20261218-002232`，ACP 后端 8787）

| 项 | 结果 | 证据 |
|---|---|---|
| 加载/连接 | 通过 | 冷启动 21 工作区 / 44 会话；连接设置显示 `http://192.168.1.8:8787` 当前已连接；设备侧 `curl /api/tasks` 可达 |
| 工作区切换 | 通过 | 选 `student-mgmt-20261217` → 「4 个会话」，列表按工作区过滤 |
| ACP 聊天发送/回复 | 通过 | 界面发 `Reply with exactly: ANDROID-OK. Do not call any tool.` → `chat.jsonl` 06:09 user/PM；3s 后 PM（ACP pi）回 `ANDROID-OK`，界面「PM 正在回复…」→空闲 |
| 模型列表（ACP 探测） | 通过 | 「模型与 Agent」弹层：pi `10 个可选`（含 sensenova-lite 且当前项高亮）；切 CodeBuddy 后重新加载 `18 个可选`（含 `deepseek-v4.1-flash`） |
| 切 CLI + 模型 | 通过 | PM→CodeBuddy：`state.pmCli=codebuddy`、`pmSessionId` 重置、`pmFullReplay=true`，dev/test 不变；选 `deepseek-v4.1-flash` → `pmModel` 同步；已切回 pi + sensenova-lite，界面 chip 与 state 一致 |
| 轨迹（ACP 事件） | 通过 | 「轨迹 · 48」与 `/activity.total=48` 一致；可见 `启动 PM ACP agent（…pi-acp\dist\index.js）`、`PM ACP 已连接：pi ACP adapter（当时为 npm 0.0.36：load=true resume=false systemPrompt=false）`、`工具完成：read`、`思考过程`、压缩事件；点「详情」弹出思考正文 + 复制 |
| 完整记录 | 通过 | 「共 16 条」= `chat.jsonl` 16 行（含系统事件/报告） |
| 停止 PM（ACP 取消） | 通过 | 运行中顶栏/输入区出现红色停止键；弹窗「停止 PM 回复」；`POST /stop {target:"pm"}` 实测 202 → `chatRunning=false`、PM transcript `turn_end cancelled=true, stopReason=cancelled`、`chat.jsonl` 追加「用户停止了 PM 这一轮回复」 |
| 测试角色模型回显 | 通过（修 F14 后） | 弹层测试卡片胶囊由「默认模型」变为 `pi · sensenova-6.8-flash-lite` |
| 本地 `pi-acp` 切换后复测（12:49） | 通过（启动/显示） | 切回本地构建并卸载 npm 包后冷启动 App：会话 A 显示本地适配器新回复 `LOCAL-OK`、模型胶囊 `pi · sensenova-6.8-flash-lite`，聊天/轨迹入口正常；截图 `workspace/android-acp-20261218/30-local-adapter-launch.png`。未重复整套交互回归；后端 API 契约未变 |
| 角色窗口/压缩/原生命令 | 不适用（已知边界） | 安卓端未提供 ACP 新增的三角色独立会话窗口、压缩入口与 `/` 原生命令，仍走网页端；轨迹仍能看到开发/测试动作（`timeline.md` 同源） |

### 8.3 安卓端改动（F14/F15）

- `android/.../data/Api.kt`：`TaskDto` 增加 `testModel`（对齐后端 ACP 后的会话级测试模型字段）。
- `android/.../ui/Sheets.kt`：测试卡片 `model = task.testModel`；`StopDialog` 的停止目标按 `job.agent` 分派（`dev→dev`、`test→test`、其它 `pm`），修掉独立测试/重测任务 409。
- `android/.../AppViewModel.kt`：`suggestedStopTarget` 同步映射；`stop()` 对 `test` 给出对应提示。
- `android` 构建：`gradlew assembleDebug` 成功；设备上覆盖安装（同 Debug 签名）后复测通过。截图与 UI dump 存 `workspace/android-acp-20261218/`。

### 8.4 建议

- 提交时带上安卓端两处改动；后续若希望手机端也支持 ACP 的「三角色角色窗口 / 压缩 / 原生命令」，可作为独立需求排期（当前已知边界已写明）。
- 测试仪器化建议：真机上 Compose 底部弹层打开时 `uiautomator dump` 偶发返回底层窗口快照，自动化脚本应以 `screencap` 截图为主、dump 为辅。

## 9. 结论与建议

1. **结论**：ACP 迁移后主链路（PM → 开发 → 检查 → 独立测试 → 交付）与 ACP 冒烟 P0 全部通过；`pi-acp` 适配器接入、三角色会话、模型/CLI 切换、清单/目标/测试阶段、压缩、重启恢复均可用；**适配器已按用户要求切回本地 `D:\project\pi-acp\dist` 构建，npm 全局包已卸载且 PATH 无 `pi-acp` 仍能完成握手、新会话、`session/resume`、压缩、独立测试与 CLI 往返**；**角色过程（思考/工具/框架指令）已从 `timeline.md` 收口到 ACP transcript，并按轮折叠展示；timeline 只保留框架事件**；**安卓端在 ACP 后端上主链路可用**，仅需同步测试角色模型展示与独立测试停止目标两处（本次数据边界变化使安卓轨迹只显示框架事件，见 8.1）。框架发现的 20 项缺陷（含 2 项 P0：F1 环境/配置阻断、F17 清单追问 panic 导致任务卡死）均已修复并回归；F17 的实时新轮次写入在本轮 pi 池密钥恢复后的宠物 E2E 中实跑验证（6.5）。本轮宠物 E2E 另暴露 6 项产品/流程缺陷（D-01～D-06）与 F18–F20，均已修复/闭环（6.5 与宠物报告 4.1）。
2. **提交前**：
   - 提交本报告的代码修复、文档与测试用例更新（当前工作树未提交；`backend/config.json` 已恢复为 HEAD 的本地 `command`，无净改动），**以及安卓端 3 个文件（Api.kt / Sheets.kt / AppViewModel.kt）的改动**。
   - 本地 `pi-acp` 前置：`D:\project\pi-acp\dist\index.js` + 同目录 `package.json`/`package-lock.json` + `node_modules`（`@agentclientprotocol/sdk@0.26.0`、`cross-spawn@7.1.2`、`zod@3.25.76`）；**不要**再 `npm install -g pi-acp`。换机或 CI 需同步该目录或重装依赖；建议 `doctor` 在握手失败时把适配器 stderr（如 `ERR_MODULE_NOT_FOUND`）带出来，便于定位。
   - E2E 全链路已用本地构建完整重跑（宠物领养平台，6.5）；目标流程（Goal）仍需补跑一次。
   - pi 池密钥已恢复，新轮次「timeline 无角色动作 / transcript 有 tool/thought」已实跑验证（6.5）；`task-27-20261218-112656` 仍停在 1/3，如需继续由用户发一句触发（重启只复位 `chatRunning`，不会自动补跑清单追问）。
   - 按第 7 节评估 K1/K2/K7/K8/K11/K12；尤其是 K1（并发 state 写回）、K7（文档漂移）与 K11（设置面板全局切 CLI + 自定义 `command`）建议在下一轮处理。
3. **测试可维护性**：`docs/testcases/ACP迁移-冒烟测试用例.md`（26 条 + 执行记录表）已补 2026-12-19 折叠/timeline 收口复测；`docs/testcases/ACP会话与角色窗口-测试用例.md` 已更新 T-A04/T-A12/T-A13，新增 T-A22/T-A23（折叠/timeline）与 T-A24/T-A25/T-A26（同轮多长任务冲突/AC 标题解析/思考先于工具）并记录复测；`docs/testcases/宠物领养平台-全流程验收测试用例.md`（P-01～P-16 + 记录表）、`docs/宠物领养平台-全流程验收测试报告.md` 已新增；`docs/testcases/测试用例清单.md` 新增 P7、Y 组 T-Y06/T-Y07、Z 组 T-Z01～T-Z06；`docs/testcases/安卓客户端-测试用例.md` 已补 ACP 回归记录、本地适配器复测与已知边界；建议把 F4/F5/F16/F17/F18/F19（pi 压缩文本识别、响应排空、测试角色命令继承、timeline 解析/折叠、长任务冲突、AC 标题解析）补进专项回归项。

## 10. 证据索引

| 内容 | 位置 |
|---|---|
| 全链路会话（E2E） | `workspace/student-mgmt-20261217/.ai-team/task-38-20261217-210302/`：`state.json`、`docs/`、`report/`（REPORT-1~4、REVIEW-1~4、TEST-1、DELIVERY、shots/）、`sessions/`、`logs/` |
| 全新 E2E 复测（宠物领养平台，2026-12-19） | `workspace/pet-adoption-20261219/.ai-team/task-39-20261219-091728/`：`docs/`、`report/`（REPORT-1~5、REVIEW-1~5、TEST-1、DELIVERY）、`sessions/{pm,dev,test}.jsonl`、`logs/`、`state.json`；项目 `workspace/pet-adoption-20261219/`（`server.js`、`public/`、`data/`、`docs/prototype/`）；报告 `docs/宠物领养平台-全流程验收测试报告.md`；用例 `docs/testcases/宠物领养平台-全流程验收测试用例.md`；截图 `docs/evidence/pet-adoption-20261219/`（66 张） |
| 本轮框架修复回归（F18–F20） | 宠物报告 4.2/6 节；`cargo test` 206 passed；单测 `conflicting_pm_long_intents...`、`control_rule_serializes_pm_long_tasks`、AC 标题用例、`flush_pending_thought` 2 例；`timeline.md`/`/activity` 120 条全框架事件；`backend.log` 0 panic/0 认证失败 |
| 冒烟会话 A/B/C | `.ai-team/task-38-20261218-002232/`、`task-38-20261218-021537/`、`task-38-20261218-023519/` |
| 冒烟用例与逐条结果 | `docs/testcases/ACP迁移-冒烟测试用例.md` 5.2（含 6.3 本地适配器复测、6.4 折叠/timeline 收口复测的逐项记录） |
| 角色过程折叠/timeline 收口复测（2026-12-19） | 任务 `D:\project\EKA2L1\.ai-team\task-27-20261218-112656\`：`logs/timeline.md`（旧多行 PM 思考 + 新框架警告）、`sessions/pm.jsonl`/`dev.jsonl`、`logs/backend.log`（6 次 `panicked at src\timeline.rs`）、`chat.jsonl`、`state.json`；接口 `GET /activity` 返回 25 条框架事件（agent 全空）；浏览器 DOM 实测：PM 折叠 36 分 13 秒 / 5 分 27 秒（55 步）、开发 1 小时 23 分 9 秒（186 步，tool 183）、25 条 trace 全为 SYS |
| 本地 `pi-acp` 适配器与依赖 | `D:\project\pi-acp\dist\index.js`（未改）、`package.json`、`package-lock.json`、`node_modules\`；`doctor` 输出、进程命令行、`logs/acp-{pm,test}.jsonl` 的 `initialize` 响应（`agentInfo=pi-acp/0.0.0-local`） |
| 本地适配器复测证据 | 会话 A `task-38-20261218-002232`（12:21 新会话+回放 `LOCAL-OK`）；会话 B `task-38-20261218-021537`（12:24 `session/resume` `LOCAL-RESUME`；12:40/12:42 CLI 往返 `CB-LOCAL-OK`/`PI-LOCAL-OK`；12:34 小会话压缩失败警告）；会话 C `task-38-20261218-023519`（12:26–12:29 重测 `TEST-2.md`；12:35 PM 109,575 tokens 压缩）；`scheduler.log`、`sessions/*.jsonl`、`logs/acp-*.jsonl` |
| 交付物（学生管理系统） | `workspace/student-mgmt-20261217/`（`server.js`、`public/`、`data/students.json`、`README.md`、`docs/prototype/20261218…` 等） |
| 提示词存档 | 各会话 `logs/prompts.jsonl`；界面「提示词」页签 |
| 原始 ACP 协议（修复后含请求） | 各会话 `logs/acp-{pm,dev,test}.jsonl`、`*.stderr.log` |
| 安卓端验证证据 | `workspace/android-acp-20261218/`：启动/会话/模型弹层/CodeBuddy 模型列表/轨迹详情/完整记录/停止弹窗等截图（`01-launch.png`、`04-session-a.png`、`09-trace.png`、`10-detail.png`、`11-history.png`、`16-codebuddy.png`、`22-stopdialog.png` 等）与 `ui.xml`；本地适配器复测截图 `30-local-adapter-launch.png` |
| 安卓端回归记录 | `docs/testcases/安卓客户端-测试用例.md`「ACP 迁移回归」节（含 A-1/A-2 缺陷、本地适配器复测与已知边界） |
| 外部审查记录（静态审查） | 本报告第 7 节 K1–K12 及第 5 节缺陷清单；详细代码位置见对应文件 |
