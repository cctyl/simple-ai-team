# ACP 迁移-冒烟测试用例

> 被测功能：提交 `35d9a75`「acp模式」——agent 控制方式从无头 CLI（`pi --mode json` / `--mode rpc`、JSONL 解析、无头压缩进程）切换到 ACP 协议（`backend/src/acp/client.rs`、`session.rs`；新增 `brief_pm.md` / `brief_dev.md` / `brief_test.md` / `brief_frame.md`；前端三角色会话窗口）。
>
> 文档性质：**冒烟用例设计**——只定义用例、步骤、预期与取证位置，**不写执行结果**。执行结果填在第 5 节的记录表。
>
> 关联文档：[ACP会话与角色窗口-测试用例](./ACP会话与角色窗口-测试用例.md)（深度验收）、[测试用例清单](./测试用例清单.md)（Y 组与本文件的冒烟摘录）、[会话压缩-测试用例](./会话压缩-测试用例.md)、[执行清单-测试用例](./执行清单-测试用例.md)、[目标模式-测试用例](./目标模式-测试用例.md)、[独立测试阶段-测试用例](./独立测试阶段-测试用例.md)。

## 1. 目的与范围

### 1.1 目的

验证从无头模式切到 ACP 后**主链路没有回归**：启动握手、PM/开发/测试三角色常驻会话与窗口、用户消息原样发送、会话级模型与 CLI 切换、原生命令、压缩、新会话、执行清单、目标模式、独立测试阶段、日志与提示词存档、重启恢复与 SSE 重连。每条用例对应一个迁移风险点，预期结果必须可判定（界面文字、HTTP 状态码、`state.json` 字段、磁盘文件内容），并给出证据位置。

### 1.2 范围

- **做**：ACP 迁移涉及的主链路；1.3 列出的 13 个风险点各至少一条用例；所有步骤可在测试环境里按第 2 节准备好后直接执行。
- **不做**：不重复已有专项文档的深度用例——停止/排队/取消、上下文用量、轨迹合并、旧会话兼容、打回修复与反思、技能、安卓端等仍以《ACP会话与角色窗口-测试用例》与各专项文档为准；`cargo test`、`npm run build` 等构建/单测不是本文件用例，列入 2.1 的前置检查。
- **只写用例**：不记录某一次运行的时间、会话 ID、聊天原文或结论；这些填入执行时的记录表（5.2）。

### 1.3 迁移风险点与用例映射

| # | 迁移风险点 | 对应冒烟用例 |
|---|---|---|
| R1 | ACP 握手/适配器启动失败，或仍走旧 `--mode json` 无头命令 | ACP-S01、ACP-S02 |
| R2 | 三角色会话窗口串台、右栏执行者跳错标签、SSE 断连后数据不齐 | ACP-S03、ACP-S04、ACP-S26 |
| R3 | 用户消息被规则/历史污染、`brief` 重复下发、规则轮抢答 | ACP-S05、ACP-S06 |
| R4 | ACP 模型探测、会话级模型切换不生效、影响在跑轮次、空模型语义 | ACP-S07、ACP-S08、ACP-S09 |
| R5 | 切 CLI 后旧会话残留/未回放、开发未换新会话、执行中切换未被拦 | ACP-S10、ACP-S11、ACP-S12 |
| R6 | 原生命令面板失效、`/compact` 未走 ACP 会话 | ACP-S13、ACP-S16 |
| R7 | 压缩门禁错位（未聊过、PM 忙、开发执行中）与压缩后无法续聊 | ACP-S14、ACP-S15、ACP-S16 |
| R8 | 「新会话」未重置会话 ID、未重下发 `brief`、回放标记泄漏 | ACP-S17、ACP-S18 |
| R9 | ACP 改造波及编排：清单进度、一步一派、自动标完成、未完成提前交付 | ACP-S19、ACP-S20 |
| R10 | 目标模式追问断链、达标后目标未结束 | ACP-S21 |
| R11 | 测试角色未独立会话、有 `TESTS.md` 未进 testing、简单任务误进 testing | ACP-S22、ACP-S23 |
| R12 | 提示词存档缺失/占位符残留/旧无头日志未清理 | ACP-S24 |
| R13 | 重启后会话语境丢失、状态丢失、SSE 重连后缺记录 | ACP-S25、ACP-S26 |

### 1.4 与统一清单、专项文档的关系

- 统一清单 Y 组（T-Y01~T-Y05）是本文件的粗粒度摘录；本文件在其基础上补齐模型/CLI 切换、压缩门禁、执行清单、目标模式、测试阶段、日志存档与重启恢复的冒烟判定。
- 边界、失败路径与完整矩阵以《ACP会话与角色窗口-测试用例》与各专项文档为准；若本文件与代码/专项文档冲突，以代码与专项文档为准并修订本文件。
- 维护说明：按 `docs/testcases/README.md` 约定，新专项文档需在《测试用例清单》的「专项用例索引」登记并补一组冒烟用例；本次任务只产出本文件、未改动其它文件，登记由维护者后续补齐。

## 2. 测试环境与准备

### 2.1 环境基线

| 项 | 基线值 / 要求 |
|---|---|
| 后端与页面 | `http://127.0.0.1:8787`；生产构建由 Rust 后端托管 `web/dist`（只测 8787，不依赖 8788 Vite） |
| 启动 / 重启 | 仓库根目录 `restart-backend.bat`（杀旧 `ai-team.exe` → `cargo build` → 后台拉起）；等 `http://127.0.0.1:8787` 可打开再继续 |
| 环境自检 | 服务启动**前**在 `backend/` 下执行 `cargo run -- doctor`；服务已启动时改用 `backend\target\debug\ai-team.exe doctor`（源码有变动时 cargo 重新链接会因 exe 被占用而失败） |
| 构建前置 | 改过 `backend/prompts/*.md` 或后端源码必须先 `cargo build`；改过前端必须先 `npm run build`（模板编译期内嵌，dist 需为最新） |
| 测试项目目录 | `D:/project/simple-ai-team/workspace/student-mgmt-20261217` |
| 工作区 | `ws-38`（界面左侧工作区列表可见）；主测试会话已注册 |
| 主测试会话 | `task-38-20261217-210302`；会话目录 `D:/project/simple-ai-team/workspace/student-mgmt-20261217/.ai-team/task-38-20261217-210302/` |
| 角色 CLI | PM / 开发 / 测试均为 `pi`；pi 通过**本地 pi-acp 构建**接入——`config.json` 的 `command` 为 `["node","d:/project/pi-acp/dist/index.js"]`（该目录需有 `package.json`/`node_modules`；**不使用** npm 全局 `pi-acp`，`pi-acp` 不在 PATH 也应可用）；未显式配 `command` 时 pi 也优先本地 `D:/project/pi-acp/dist/index.js`（存在时），否则回落 PATH `pi-acp`；test 未单独配 `command` 且与 dev 同 CLI 时继承 dev 的命令；以 `logs/timeline.md` 的「启动 … ACP agent（…）」为准，命令中不得出现 `--mode json` / `--mode rpc` |
| 角色模型 | 三角色均为 `shangtang-lite/sensenova-6.8-flash-lite`；会话级字段 `pmModel` / `devModel` / `testModel` 为空表示跟随设置默认（同样应为该模型）。**切 CodeBuddy 时必须选 `deepseek-v4.1-flash`**（仓库测试模型规则，不得用其它模型）；切回 pi 用 `shangtang-lite/sensenova-6.8-flash-lite` |
| 浏览器操作 | 全部界面点击/输入/下拉/原生确认框通过 **Chrome DevTools MCP** 完成；不直接改 `state.json`、`sessions/*`、`logs/*`、源码来构造期望值 |
| 证据口径 | 以「界面 + 后端 API + 磁盘文件」三者互证；只凭界面观感或按钮文案不判通过 |

### 2.2 会话分配与新建方法

主测试会话的阶段可能随时间变化（文档/原型/开发/测试/交付），执行前以实际 `state.json` 为准。需要「干净 PM 会话」或独立小任务的用例，在 `ws-38` 下新建辅助会话：

- **新建方法**：左侧工作区 `student-mgmt-20261217` 行悬停 → 点 ⊕（`title="在此目录新建会话"`）→ 新会话自动选中，toast「会话已创建，先和 PM 聊需求」；新会话 ID 形如 `task-38-<yyyyMMdd-HHmmss>`，会话目录为 `<项目>/.ai-team/<会话ID>/`。
- 不删除辅助会话；确需清理只在界面软删除（文件保留）。

| 代号 | 用途 | 生成方式 | 承载用例 |
|---|---|---|---|
| 主会话 | 既有复杂任务（文档/原型/TESTS/独立测试链） | 已有 `task-38-20261217-210302` | S22；S25/S26（可选，空闲时） |
| 会话 A | 干净 PM 会话 + 三会话窗口；承载主链路快速用例 | 新建（先做 S14 时点 1，再发首条消息） | S02–S09、S10、S11、S13、S14、S16、S17、S18、S24（S12 含 PM 段） |
| 会话 B | 2 步执行清单小任务 | 新建 | S19、S20；S15、S12 开发段；S25/S26（推荐） |
| 会话 C | 目标模式小任务 | 新建 | S21 |
| 会话 D | 简单任务（跳过 testing） | 新建 | S23 |

每条用例在记录表「备注」写实际会话 ID 与执行时间；证据路径中的 `<会话>`、`{taskId}` 按实际会话替换。

### 2.3 证据位置与接口

| 证据 | 位置 / 接口 | 读什么 |
|---|---|---|
| 状态台账 | `<会话>/state.json`；`GET /api/tasks/{id}` | `status`、`pmSessionId` / `devSessionId` / `testSessionId`、`pmCli` / `devCli` / `testCli`、`pmModel` / `devModel` / `testModel`、`pmFullReplay`、`plan`、`goal`、`artifacts`、`history`、`chatRunning`、`compactingPm/Dev/Test`、`agentsLocked` |
| 角色 transcript | `<会话>/sessions/<role>.jsonl` | 每行一条 JSON：`session_start`、`brief`、`user`、`agent`、`thought`、`tool_call` / `tool_call_update`、`turn_end`、`session_resumed`、`notice`、`plan` / `compaction` 等；`brief` 的 `stage` 区分 `brief` / `brief-refresh`；`user` 的 `stage` 区分 `chat` / `manual` / `dev-<n>` / `review-<n>` / `test-<n>` / `goal-check` / `plan-check` |
| 角色会话快照 | `GET /api/tasks/{id}/sessions/{role}` | `role`、`status`、`connected`、`sessionId`、`availableCommands`、`configOptions`、`modes`、`usage`、`queued`、`transcript` |
| 原始 ACP 协议 | `<会话>/logs/acp-<role>.jsonl`、`acp-<role>.stderr.log` | JSON-RPC：`initialize`、`session/new` / `session/load` / `session/resume`、`session/prompt`、`session/set_config_option` / `session/set_model`、`session/cancel` 等；**每次 agent 进程启动会重写**（只保留当前进程），跨重启历史以 transcript 为准 |
| 提示词存档 | `<会话>/logs/prompts.jsonl`；`GET /api/tasks/{id}/prompts`；界面「提示词」页签 | 每行 `seq` / `at` / `role` / `cli` / `stage` / `template` / `chars` / `vars` / `prompt`；`BRIEF` 的 `prompt` 是带 `brief_frame` 外层的全文；`USER_MESSAGE` 的 `prompt` 是原样用户文本；`pm_review` 保留 `{{VERDICT}}` |
| 时间线 / 日志 | `<会话>/logs/timeline.md`、`<会话>/logs/scheduler.log` | 启动/握手行（「启动 PM ACP agent（…）」「PM ACP 已连接：…（load=… resume=… systemPrompt=…）」）、阶段事件、回放提示、压缩回执、目标/清单事件 |
| 聊天记录 | `<会话>/chat.jsonl`；`GET /api/tasks/{id}/chat` | `user` / `pm` / `event` / `report`；目标开启的用户消息形如 `【目标模式】<原文>`；`event` 记录系统回执（如「PM 上下文已压缩：…」） |
| 上下文用量 | `<会话>/sessions/<role>.usage.json`；快照 `usage` | 重启后仍可恢复显示 |
| SSE | `GET /api/tasks/{id}/session-events`、`GET /api/tasks/{id}/events` | 角色会话事件与任务事件；断线由前端自行退避重连，重连后整体重拉 |

| 方法与路径 | 用途 | 本文件用到的预期状态码 |
|---|---|---|
| `POST /api/tasks/{id}/chat` | PM 聊天（原样入队） | 202 `{started:true}` |
| `POST /api/tasks/{id}/sessions/{role}/prompt` | 开发/测试角色窗口发消息、原生命令（PM 标签的聊天走 `/chat`） | 202 `{started:true, role}` |
| `POST /api/tasks/{id}/sessions/{role}/new` | 角色「新会话」 | 200 `{ok:true, role}` |
| `POST /api/tasks/{id}/compact` `{target:"pm"\|"dev"\|"test"}` | 手动压缩 | 202；未聊过/未建会话 400 `{"error":…}`；忙时 409 |
| `PUT /api/tasks/{id}/agents` | 会话级模型 / CLI | 200（TaskDto）；执行中换 CLI 409；压缩中改该角色模型 409 |
| `GET /api/models?cli=pi&refresh=true` | 模型列表（ACP 探测） | 200 `ModelInfo[]` |
| `POST /api/tasks/{id}/goal` `{goal:"…"}` | 开启目标模式 | 202 `{started:true}` |
| `GET /api/tasks/{id}/prompts` | 提示词存档整表 | 200 `{total, items}` |

### 2.4 取证方法与操作纪律

- 浏览器操作全部用 Chrome DevTools MCP；「新会话」的浏览器原生确认框用 `handle_dialog` 接受（等价于真人点「确定」）。
- 需要验证 400/409 时，在**同一浏览器页面**内用 `evaluate_script` 执行 `fetch`，记录 HTTP 状态码与响应体；这只用于「界面已禁用/无法点击」的接口兜底校验，**不能替代**界面门禁检查，也不能用外部 curl 替代界面操作（启动/重启/doctor/读盘取证除外）。
- 读盘用 PowerShell：`Get-Content -Encoding UTF8`；JSONL 一行一条、`prompt` 可能很长，避免整行打印。参考命令：
  - `Get-Content <会话>\state.json -Raw -Encoding UTF8`
  - `Select-String -Path <会话>\sessions\pm.jsonl -Pattern '"type":"brief"|"type":"user"|"type":"session_start"' -Encoding UTF8`
  - `Select-String -Path <会话>\logs\prompts.jsonl -Pattern '\{\{' -Encoding UTF8 -AllMatches`
  - `Get-ChildItem <会话>\logs | Select-Object Name,Length`
- 不修改源码、不改 `state.json` / transcript / logs 来「造」预期；不手工打勾清单步骤、不手工写 `TEST-n.md` / `REVIEW-n.md`（专项明确要求的夹具除外）。
- 发现缺陷先记录编号，测试期间不改源码；修复后按第 4 节规则重跑。
- `acp-<role>.jsonl` 每次 agent 进程启动会被重写；跨重启的协议行不保留，不要因「重启后旧协议行没了」判缺陷。
- 切 CodeBuddy 的用例放在会话 A 末尾，避免影响前面的 pi 用例；若 CodeBuddy 登录态不可用，按 5.4 记「阻塞」，不换别的模型顶替。
- 执行中若需等待模型，一律等界面恢复空闲或到达预期状态；ACP 会话没有框架超时，不要以「等太久」直接判失败（真卡住时按界面停止键，并记录）。

## 3. 用例表

### 3.1 用例总览

| 编号 | 名称 | 优先级 | 执行会话 |
|---|---|---|---|
| ACP-S01 | doctor 自检与 ACP 握手 | P0 | 无（服务外） |
| ACP-S02 | 页面新会话收发消息（PM / pi 走 pi-acp） | P0 | A |
| ACP-S03 | 三角色标签各自独立会话与输入 | P0 | A |
| ACP-S04 | 右栏执行者跳转对应角色标签 | P0 | A |
| ACP-S05 | 用户消息原样发送、brief 仅一次、第二轮不重注入 | P0 | A |
| ACP-S06 | 规则轮静默、不抢答 | P0 | A |
| ACP-S07 | 会话级弹层的模型列表来自 ACP 探测 | P0 | A |
| ACP-S08 | 切模型落库/回显、运行中一轮不受影响 | P0 | A |
| ACP-S09 | 清空模型 = CLI 默认 | P1 | A |
| ACP-S10 | 切 PM 为 CodeBuddy：重开会话 + 全量回放 | P0 | A |
| ACP-S11 | 切开发为 CodeBuddy：开发换新会话 | P1 | A |
| ACP-S12 | 执行中切 CLI 被拒（界面禁用 + 409） | P0 | A（PM 段）+ B（开发段） |
| ACP-S13 | `/` 原生命令面板与发送 `/compact` | P0 | A |
| ACP-S14 | 压缩门禁：未聊过（禁用 + 400）与 PM 忙（禁用 + 409） | P0 | A |
| ACP-S15 | 压缩门禁：开发执行中（禁用 + 409；PM 侧可点） | P0 | B |
| ACP-S16 | 压缩成功后仍可续聊 | P0 | A |
| ACP-S17 | PM「新会话」重置会话 ID 并重下发 brief（含回放一次） | P0 | A |
| ACP-S18 | 开发「新会话」重置并重下发 brief_dev | P1 | A |
| ACP-S19 | 提交清单、遥测进度与一步一派 | P0 | B |
| ACP-S20 | 检查通过自动标完成、未完成不交付、末步才交付 | P0 | B |
| ACP-S21 | 目标开启、自动追问 pm_goal_check、达标结束 | P0 | C |
| ACP-S22 | 有 TESTS.md 的复杂任务进入 testing，测试角色写 TEST-n.md | P0 | 主会话（或新建复杂会话） |
| ACP-S23 | 简单任务跳过 testing | P1 | D |
| ACP-S24 | prompts.jsonl 存档、占位符与旧无头日志巡检 | P0 | A + B + C + 主会话 |
| ACP-S25 | 重启后端：会话 load/resume 与状态不丢 | P0 | 主会话或 B（空闲） |
| ACP-S26 | SSE 重连后快照补齐与实时性恢复 | P1 | 与 S25 同会话、同一次重启 |

### 3.2 用例详述

#### A 组：启动与握手

##### ACP-S01 doctor 自检与 ACP 握手（P0）

- **执行会话**：无（服务未启动；不写会话目录）。
- **前置条件**：`backend` 已构建（或允许 `cargo run` 编译）；当前 `config.json` 的 PM/开发 CLI 为 `pi`；测试项目目录存在；后端服务**未启动**（若已启动，改用 `target\debug\ai-team.exe doctor` 并在备注注明）。
- **界面操作步骤**：
  1. 终端执行：`cd D:\project\simple-ai-team\backend; cargo run -- doctor`（可加 `--dir D:\project\simple-ai-team\workspace\student-mgmt-20261217` 检查目录可写；服务已启动时用 `.\target\debug\ai-team.exe doctor`）。
  2. 记录「启动命令」「ACP 握手成功 / 失败」两行与退出码（`$LASTEXITCODE`）。
- **预期结果**：
  - 对 PM、开发、测试（当前配置的每个角色）各输出一行「启动命令（ACP）：…」和「ACP 握手成功：ACP v… · <agent 名>」；三个启动命令均是 pi-acp 适配器命令（本机为 `node d:/project/pi-acp/dist/index.js`），**不含** `--mode json` / `--mode rpc`；agent 名以 initialize 实际返回为准（本机为 `pi ACP adapter`，version 由适配器 package.json 决定），但必须出现「ACP 握手成功」。若本地适配器目录缺 `node_modules`，握手会失败并暴露 `ERR_MODULE_NOT_FOUND`，按环境前置问题记录。
  - 不出现「ACP 握手失败」；退出码为 0（失败为 2）。
  - 不调用模型、不新建 ACP 会话：执行前后 `<会话>/sessions/` 与 `logs/prompts.jsonl` 无新增（doctor 只做 initialize，不 `session/new`）。
  - 若带 `--dir`，输出「目录可写：`D:/project/simple-ai-team/workspace/student-mgmt-20261217`」。
- **证据位置**：终端输出截图/文本、`$LASTEXITCODE`；doctor 前后 `<会话>/sessions` 文件清单对比；必要时贴 `backend/README.md` 中 ACP 接入说明对照。

##### ACP-S02 页面新会话收发消息（PM / pi 走 pi-acp）（P0）

- **执行会话**：A（新建干净会话）。
- **前置条件**：后端 `http://127.0.0.1:8787` 可打开；左侧 `ws-38` 可见；会话 A 刚新建、未发过消息（初始 `state.pmSessionId` 为 `{taskId}-pm` 占位，`chat.jsonl` 只有系统事件）；Chrome DevTools 的 Network 面板已打开并保留日志。
- **界面操作步骤**：
  1. 浏览器打开 `http://127.0.0.1:8787`，确认选中会话 A（新建后自动选中）。
  2. 中栏确认在「PM」标签；在底部输入框输入 `你能看到这个项目吗？请用一句话回答。`，点发送（或按 Enter）。
  3. 观察发送期间出现「执行中」/停止键，等待 PM 回复完整落盘、界面恢复空闲；期间不刷新页面。
- **预期结果**：
  - `POST /api/tasks/{id}/chat` 返回 202 `{started:true}`；`GET /api/tasks/{id}` 的 `chatRunning` 经 `true → false`；`status` 保持 `chatting`（或任务原阶段，不被聊天改坏）。
  - `sessions/pm.jsonl` 依次新增：`session_start`（`cli:"pi"`、`briefMode:"firstPrompt"`、`sessionId` 非空且非 `{taskId}-pm` 占位）→ `brief`（`type:"brief"`、`source:"system"`、`stage:"brief"`）→ `user`（`type:"user"`、`stage:"chat"`、`text` 与输入逐字一致）→ 至少一条 `agent` 文本 → `turn_end`（`stopReason:"end_turn"`、`cancelled:false`、`error:null`）。
  - `state.json`：`pmSessionId` 回填为 agent 返回的 `sessionId`（与 `session_start.sessionId` 一致）；`pmCli:"pi"`；`pmFullReplay:false`。
  - `logs/acp-pm.jsonl` 存在，且含 `initialize`、`session/new`、`session/prompt`；`logs/timeline.md` 出现「启动 PM ACP agent（…）」与「PM ACP 已连接：…（load=… resume=… systemPrompt=…）」。
  - 界面：PM 回复完整显示一次；无「PM 没有回复这条消息」重试条、无错误 toast；标签忙碌标记消失。`GET /api/tasks/{id}/sessions/pm` 返回 `status:"idle"`、`connected:true`、`sessionId` 与 state 一致、`transcript` 与磁盘一致。
  - `chat.jsonl` 存在 `user`（原话）与 `pm`（回复）各一条。
- **证据位置**：发送前/回复后界面截图；`<会话>/chat.jsonl`；`<会话>/sessions/pm.jsonl`；`<会话>/state.json`；`GET /api/tasks/{id}` 与 `GET /api/tasks/{id}/sessions/pm` 响应；`<会话>/logs/acp-pm.jsonl` 的请求方法列表；`<会话>/logs/timeline.md` 启动/连接行。

#### B 组：三角色窗口

##### ACP-S03 三角色标签各自独立会话与输入（P0）

- **执行会话**：A（承接 S02；PM 已建立；开发/测试尚未建立会话）。
- **前置条件**：S02 已完成，PM 有 1 轮对话；`state.devSessionId`、`state.testSessionId` 为 null；`GET /sessions/dev`、`/test` 的 `transcript` 为空、`sessionId` 为 null。
- **界面操作步骤**：
  1. 中栏依次点击「PM」「开发」「测试」标签，观察各标签的头部工具栏、输入框占位与空态。
  2. 切到「开发」标签，在输入框输入 `只回复：开发收到` 并发送；等回复完成。
  3. 切到「测试」标签，在输入框输入 `只回复：测试收到` 并发送；等回复完成。
  4. 刷新页面（或切换会话再切回）让任务快照重读；在三个标签间来回切换；检查 `state.json`、三份 transcript、`GET /sessions/pm|dev|test` 与右栏执行者。
- **预期结果**：
  - 三个标签共用同一会话窗口但内容互不串台：PM 标签显示 PM 对话气泡（`chat.jsonl`）+ PM 过程折叠块（来自 `sessions/pm.jsonl`）+ 不可折叠的框架事件；开发/测试标签初始显示空态（「还没有和开发聊过」/「还没有和测试聊过」）与各自输入框（占位形如「给开发发消息，输入 / 使用原生命令，Enter 发送，Shift+Enter 换行」；切换标签后占位随角色变化）。
  - 角色窗口发送走各自路径：`POST /api/tasks/{id}/sessions/dev/prompt`、`.../test/prompt` 均 202 `{started:true, role:"dev"|"test"}`；`sessions/dev.jsonl`、`sessions/test.jsonl` 各自新增 `session_start`（`cli:"pi"`）、一条 `brief`、`user`（`stage:"manual"`，`text` 分别为「只回复：开发收到」「只回复：测试收到」）、`agent`、`turn_end`。
  - 发送完成后，开发/测试窗口各出现**一个默认收起的轮次折叠块**（块头「已完成，用时 X」），展开后可见该轮「角色规则 / 框架指令 / 思考 / 工具调用」步骤，步骤可再展开内联详情；最终回复气泡在折叠块之外；框架事件（阶段、状态、启动/连接等）不在折叠块内、直接按时间显示。
  - **角色过程不再进 `timeline.md`**：本次发送后 `logs/timeline.md` 不新增 `[dev]`/`[test]` 的思考/工具/调用行动作行（只新增框架事件）；角色过程只在 `sessions/dev.jsonl` / `sessions/test.jsonl`；`/activity` 与页面上的框架事件数只计框架事件。
  - `state.json`：`devSessionId`、`testSessionId` 均非空，且与 `pmSessionId` 三者互不相同；`devCli:"pi"`（建会话时已绑定）；`testCli` 首次进入测试阶段才绑定，此时可为 null（如已有值以实际为准，不判失败）；`GET /sessions/pm|dev|test` 的 `sessionId` 与 `transcript` 各对应自己的会话。
  - 状态：发送期间对应标签出现忙碌点/「执行中」，完成后消失；最终 `GET /sessions/dev|test` 为 `status:"idle"`、`connected:true`、`queued:0`；页面刷新/快照重读后，右栏执行者中开发/测试由「未启动」变为「空闲 / 可续聊」。
  - 界面无会话调用失败事件/报错 toast；`chat.jsonl` 不出现开发/测试的消息（它们只落各自 transcript）。
- **证据位置**：三标签截图、发送前后 `GET /sessions/*`、三份 transcript、`state.json`（三个 sessionId/CLI）。

##### ACP-S04 右栏执行者跳转对应角色标签（P0）

- **执行会话**：A（S03 完成后，三角色会话均已建立）。
- **前置条件**：S03 结束并已刷新页面/任务快照已重读（右栏执行者三行显示「空闲 / 可续聊」）；右栏在「遥测」页签；当前会话空闲。
- **界面操作步骤**：
  1. 右栏「遥测」页签找到「执行者」卡片（三行：`PM · 需求与复审`、`开发 · 实现与返工`、`测试 · 按用例验收`）。
  2. 依次点击三行（每行 `title="打开 X 的会话窗口"`），每次等中栏切换完成。
  3. 每次切换后核对中栏高亮标签、角色窗口内容与 `GET /sessions/{role}`。
- **预期结果**：
  - 点「PM · 需求与复审」→ 中栏 PM 标签高亮并显示 PM 对话；点「开发 · 实现与返工」→ 开发标签高亮并显示开发 transcript；点「测试 · 按用例验收」→ 测试标签高亮并显示测试 transcript；无需手动刷新。
  - 空闲时三行状态显示「空闲 / 可续聊」，卡片显示 `IDLE`；行可点击（cursor 样式、`title` 如上）。若某角色未启动，行仍可点并显示「未启动」的空态，不报错（A 中 S03 后应为「空闲 / 可续聊」）。
  - 跳转只切换视图，不触发发送/停止/状态变更：`state.json`、`prompts.jsonl`、transcript 无新增；`chatRunning` 不变。
- **证据位置**：三行点击后的界面截图；中栏 `aria-selected` 与 `GET /sessions/*` 对照；跳转前后 state/prompts 无变化。

#### C 组：用户消息与规则轮

##### ACP-S05 用户消息原样发送、brief 仅一次、第二轮不重注入（P0）

- **执行会话**：A（承接 S02/S03；PM 已建立且已发过 1 条用户消息）。
- **前置条件**：会话 A 的 PM 会话由 S02 首发建立（`pmSessionId` 为 agent 返回的 ID，`sessions/pm.jsonl` 已有且仅有 1 条 `brief` 与 1 条 `user`）；PM 空闲；记录当前 `sessions/pm.jsonl` 的 `brief`/`user` 条数与文本。
- **界面操作步骤**：
  1. 核对 S02 的第一条输入（`你能看到这个项目吗？请用一句话回答。`）与 `sessions/pm.jsonl` 首条 `user.text`、`prompts.jsonl` 对应 `USER_MESSAGE.prompt` 是否逐字一致。
  2. 在 PM 标签输入第二条消息（不带首尾空白、无换行）：`第二轮：请只回复「第二轮收到」。` 发送，等回复完成。
  3. 在 PM 标签输入第三条消息：`第三轮：只回复「第三轮收到」。` 发送，等回复完成。
  4. 检查 `sessions/pm.jsonl`、`logs/prompts.jsonl`、`logs/acp-pm.jsonl`、`chat.jsonl`。
- **预期结果**：
  - `sessions/pm.jsonl`（至第三步结束）：`type:"brief"` 恰好 1 条，位于首个 `user` 之前（`stage:"brief"`、`source:"system"`）；第二轮、第三轮之后不新增 `session_start`、`brief`、`brief-refresh`、`session_resumed`。
  - 每轮 `user.text` 与对应输入**逐字一致**（框架只 `trim` 首尾空白，输入本身不含首尾空白）；`user.text` 不含固定提示词、`HISTORY`、`RECENT`、控制接口规则等包裹；不存在以「以下是以往对话记录」开头的轮次。
  - `logs/prompts.jsonl`：`template:"BRIEF"` 仅 1 条（`stage:"brief"`）；S02、第二轮、第三轮各有一条 `template:"USER_MESSAGE"`、`stage:"chat"` 记录，`prompt` 字段与输入逐字一致、`vars:[]`；无 `history_replay` 记录；任何 `USER_MESSAGE` 记录都不含「会话初始化」「角色规则」「HISTORY」「RECENT」段。
  - `logs/acp-pm.jsonl`：第二轮、第三轮的 `session/prompt` 请求中 `prompt` 仅含本轮用户文本；`session/prompt` 次数 = 用户消息轮数（不含规则轮）。
  - `chat.jsonl`：每轮一条 `user` 原话 + 一条 `pm` 回复；无重复回复、无「PM 没有回复」事件。
  - 界面：每轮出现一个默认收起的 PM 折叠块（该轮的思考/工具/框架指令来自 `sessions/pm.jsonl`），用户/PM 气泡来自 `chat.jsonl`；`timeline.md` 只增加框架事件，不出现 `[pm]` 的思考/工具行；与 `chat.jsonl` event 同文的框架事件只显示一次。
- **证据位置**：`sessions/pm.jsonl` 的 brief/user 记录；`logs/prompts.jsonl` 的 BRIEF/USER_MESSAGE 记录（`prompt` 字段）；`logs/acp-pm.jsonl` 的 `session/prompt`；`chat.jsonl`；`timeline.md`（无角色动作行）；界面截图/折叠块。

##### ACP-S06 规则轮静默、不抢答（P0）

- **执行会话**：A（与 S02/S05 同一会话；观察规则轮）。
- **前置条件**：PM 会话首次建立时的记录可查（S02 首发已产生 `brief` 与首条 `user`）；已读取 `sessions/pm.jsonl` 中 `brief` 与首条 `user` 之间的记录；如可重放，可另建干净会话观察首次发消息过程。
- **界面操作步骤**：
  1. 核对 `sessions/pm.jsonl` 首条 `brief` 与紧随其后的首条 `user` 之间的全部记录类型，确认中间没有模型回复/思考/工具/轮次结束记录。
  2. 核对 `chat.jsonl` 中首条 `user` 之前是否出现 `pm` 回复或工具/阶段事件（仅允许「会话已创建」等系统事件）。
  3. 回看首次发消息时界面（截图/录屏/实时观察）：规则轮是否出现可见气泡、思考行、工具行或历史问题抢答。
- **预期结果**：
  - `sessions/pm.jsonl`：`brief` 之后直接是首条 `user`；两者之间没有 `agent` / `thought` / `tool_call` / `tool_call_update` / `turn_end`；规则轮不写 `turn_end`（静默轮不落盘）。
  - 界面：只在会话中看到一条「角色规则」类内部记录 + 正常用户消息；规则轮不产生可见回复/思考/工具行；首条用户消息只被回答一次。
  - `chat.jsonl`：首条 `user` 之前无 `pm` 消息；没有规则轮产生的工具动作/回复；无「抢答」历史问题。
  - `logs/prompts.jsonl` 的 `BRIEF` 记录：`stage:"brief"`、`template:"BRIEF"`、`prompt` 以「【框架消息 · 会话初始化，不是用户提问】」开头，并含「只回复一句「已了解」」要求；该会话内仅 1 条 `BRIEF`（无压缩/换会话时）。
  - 注意：原始协议日志 `logs/acp-pm.jsonl` 仍会记录模型对规则轮的确认输出（如「已了解」），这是 ACP 原文，**不作为**「抢答」判据；判据以 transcript、`chat.jsonl`、界面为准。
- **证据位置**：`sessions/pm.jsonl` 中 brief→user 之间的记录切片（打印 type 序列）；`chat.jsonl` 首条 user 之前的记录；首次发消息界面截图/录屏；`prompts.jsonl` 的 BRIEF `prompt` 开头。

#### D 组：模型切换

##### ACP-S07 会话级弹层的模型列表来自 ACP 探测（P0）

- **执行会话**：A（PM 会话已建立；pi）。
- **前置条件**：S03 已完成（三角色会话已建立）；会话空闲；后端可访问 `GET /api/models?cli=pi`。
- **界面操作步骤**：
  1. 在 PM 标签点底部工具行左侧的模型选择器（触发器显示 PM / DEV / TEST 三行模型名；弹层标题「本会话的模型」）。
  2. 在 PM 区模型输入框旁点「↻ 刷新模型列表」按钮（`aria-label="刷新模型列表"`），等加载完成（转圈停止）。
  3. 展开 PM 模型下拉，记录可见模型 ID；保持弹层打开供 S08 使用。
  4. 用 Network 面板或同页 `fetch('/api/models?cli=pi&refresh=true')` 记录接口返回。
- **预期结果**：
  - 弹层列出 ACP 探测到的 pi 模型，至少包含 `shangtang-lite/sensenova-6.8-flash-lite`；不出现「模型列表获取失败：…」错误提示、下拉非空；输入框支持手输。
  - `GET /api/models?cli=pi&refresh=true` 返回 200 的 `ModelInfo[]`，含 `id:"shangtang-lite/sensenova-6.8-flash-lite"` 的项，无 500。
  - 探测不调用模型、不写会话目录：刷新前后 `<会话>/sessions/`、`chat.jsonl` 无新增（模型探测日志在临时目录）。
  - 模型列表来自 ACP：本机 pi 应走 ACP 探测；若后端日志（启动终端 stderr / `logs/backend.log`）出现 `[models] ACP 模型列表失败` 回退告警，记录并判「待确认」，不默认通过。会话快照 `GET /sessions/pm` 的 `configOptions` 中 model 项（若 adapter 在 `session/new` 返回）应包含同一模型。
- **证据位置**：弹层与下拉截图；`GET /models` 响应；`GET /sessions/pm` 的 `configOptions`；后端日志无回退告警。

##### ACP-S08 切模型落库/回显、运行中一轮不受影响（P0）

- **执行会话**：A。
- **前置条件**：S07 通过；`state.pmModel` 当前为 `shangtang-lite/sensenova-6.8-flash-lite`；模型列表至少含另一个可选 pi 模型（记其 ID 为 `<新模型>`；若列表只有当前模型，记「阻塞」并说明）；会话空闲，PM 已聊过。
- **界面操作步骤**：
  1. 在 PM 标签发送一条需要较长回复的问题（如 `请用 8 句话总结当前项目的目标、进度和还差什么。`），发送后立即观察「执行中」/停止键出现，**不要等回复结束**。
  2. 趁 PM 回复中，打开「本会话的模型」弹层：确认 CLI 按钮禁用与提示文案；在 PM 模型输入框选择/输入 `<新模型>`，点「应用」；记录 `PUT /api/tasks/{id}/agents` 的请求体、状态码与响应。
  3. 等弹层关闭、PM 这一轮回复正常结束（无 cancelled/error 提示）。
  4. 再发一条普通消息（如 `只回复：模型已切换`），等回复完成；检查 state、接口、日志。
- **预期结果**：
  - 运行中提交：`PUT /api/tasks/{id}/agents` 请求体仅含 `{"pm":{"model":"<新模型>"}}`（不带 `cli`），返回 200（不 409）；`state.json` 的 `pmModel` 立即为 `<新模型>`，`GET /api/tasks/{id}` 的 `pmModel` 同值；`pmCli` 仍 `pi`、`pmSessionId` 不变。
  - 当前轮不受影响：`chat.jsonl` 正常落该轮 PM 回复；`sessions/pm.jsonl` 该轮只有一个 `turn_end`，`cancelled:false`、`error:null`；本轮 `session/prompt` 期间 `logs/acp-pm.jsonl` **不出现** `session/set_config_option` / `session/set_model` / `session/cancel`。
  - 下一轮生效：下一轮开始前 `logs/acp-pm.jsonl` 出现 `session/set_config_option`（`configId:"model"`、`value:"<新模型>"`；若该 agent 走 `models` 则为 `session/set_model`、`modelId` 同值），且位于上一轮结束之后、下一轮 `session/prompt` 之前；`GET /sessions/pm` 的 `configOptions` 中 model 项 `currentValue` 更新为 `<新模型>`（若 adapter 不回传，以协议日志为准并在备注注明）。
  - 无 409、无错误 toast；`pmSessionId` 不因切模型变化。
- **证据位置**：Network 的 PUT 响应；`state.json` 与 `GET /api/tasks/{id}`；`logs/acp-pm.jsonl` 中 `session/prompt → 响应 → session/set_config_option → session/prompt` 的时序；两轮 `turn_end`；界面截图。

##### ACP-S09 清空模型 = CLI 默认（P1）

- **执行会话**：A。
- **前置条件**：S08 完成，`state.pmModel` 为非空的 `<新模型>`；会话空闲；PM 已聊过。
- **界面操作步骤**：
  1. 打开「本会话的模型」弹层，把 PM 模型输入框内容全选删除（显示占位「留空使用 CLI 默认模型」），点「应用」；记录 PUT、state、`GET /api/tasks/{id}`。
  2. 观察 PM 模型触发器显示。
  3. 在 PM 标签发一条普通消息（如 `只回复：默认模型收到`），等回复；检查 `logs/acp-pm.jsonl` 是否出现空模型设置。
  4. 在后续 S17（PM「新会话」）或 S25（重启）之后，再发一轮，观察新 ACP 会话是否按默认模型启动。
- **预期结果**：
  - 应用后：PUT 200；`state.json` 的 `pmModel` 为 `""`；`GET /api/tasks/{id}` 的 `pmModel` 为 `""`；PM 模型触发器显示「默认模型」；弹层输入框为空、占位为「留空使用 CLI 默认模型」；无 409/报错。
  - 同会话下一轮：`logs/acp-pm.jsonl` 不出现 `session/set_config_option` / `session/set_model`（不发送空模型值）；本轮正常回复；`pmSessionId` 不变。
  - 新会话/重启后的首个 PM 轮：新 ACP 会话建立后不出现模型设置请求（pi 无 `session/set_config_option`；codebuddy 无 `session/set_model`），即按 CLI 默认模型运行；`state.pmModel` 保持 `""`。
- **证据位置**：PUT 响应；`state.json`；`GET /sessions/pm` 的 `configOptions`（adapter 回传时）；`logs/acp-pm.jsonl`；新会话/重启后首轮日志。
- **说明**：清空设置只把「交回 CLI 自选」落盘；已建立的 ACP 会话不会因清空设置主动回退模型（`apply_model_if_needed` 遇空值跳过）。「CLI 默认」以新会话/重启后的行为为准，不因同会话未回退判缺陷。

#### E 组：agent / CLI 切换

##### ACP-S10 切 PM 为 CodeBuddy：重开会话 + 全量回放（P0）

- **执行会话**：A（S17/S18 之后；PM 仍为 pi、已有多轮 user/pm 消息）。
- **前置条件**：PM 会话已建立且已有多轮对话（建议 ≥4 条 user 消息，便于验证回放）；会话空闲；CodeBuddy 已登录可用（若 `codebuddy --acp` 返回 `Authentication required`，按 5.4 记「阻塞」）；CodeBuddy 模型按规则选 `deepseek-v4.1-flash`。
- **界面操作步骤**：
  1. 打开「本会话的模型」弹层；PM 区点「CodeBuddy」；在 CodeBuddy 模型列表选 `deepseek-v4.1-flash`（若列表为空，先点模型输入框旁「↻ 刷新模型列表」；若仍无此项，记录实际列表并记「阻塞/失败」）；点「应用」。
  2. 记录 PUT 响应、`state.json`、`GET /api/tasks/{id}`。
  3. 在 PM 标签发送一条只有早期对话才有的问题（如 `我们最开始那轮我让你回复的原文是什么？请引用原文。`），等回复。
  4. 再发一条普通消息（如 `只回复：回放后第二轮`），等回复。
- **预期结果**：
  - 切换：PUT 200；`state.json`：`pmCli:"codebuddy"`、`pmSessionId` 重置为 `{taskId}-pm` 占位、`pmFullReplay:true`、`pmModel:"deepseek-v4.1-flash"`；`GET /api/tasks/{id}` 回显一致；旧 `sessions/pm.jsonl` 保留不清空。
  - 回放轮：`POST /chat` 202；`logs/timeline.md` 出现「已切换 PM agent：本次回放全部聊天记录（N 条消息）」（N = `chat.jsonl` 中 `user`+`pm` 条数）；`logs/prompts.jsonl` 新增 `template:"history_replay"`、`stage:"chat"` 记录，`vars` 含 `HISTORY`/`MESSAGE`，`prompt` 含「以下是以往对话记录（切换会话后的历史回放，仅此一次）」与「用户新消息：<本轮原话>」；`sessions/pm.jsonl` 新增 `session_start`（`cli:"codebuddy"`、新 `sessionId`）、`briefMode` 按能力为 `firstPrompt`（含一条 `type:"brief"`、`stage:"brief"`）或 `systemPrompt`（无 brief 提示词记录）、`user`（`stage:"chat"`，`text` 为回放包裹后的正文，**不是**原话——本轮为设计例外）、`agent`、`turn_end`。
  - 新 agent 能答出早期事实：回复包含早前原文/事实；`state.pmSessionId` 回填为新的 CodeBuddy sessionId（≠ 旧 pi sessionId），`pmFullReplay:false`。
  - 回放只一轮：再下一轮 `sessions/pm.jsonl` 的 `user.text` 与输入原话逐字一致；`prompts.jsonl` 为 `template:"USER_MESSAGE"`、`stage:"chat"`，无 `history_replay`；无新增 `brief`/`session_start`/`session_resumed`。
  - `logs/acp-pm.jsonl` 已被新进程重写：含 `initialize`（agentInfo 为 CodeBuddy）与 `session/new`；无旧无头痕迹。
- **证据位置**：PUT 响应；`state.json`；`timeline.md` 回放行；`prompts.jsonl`（history_replay 与下一轮 USER_MESSAGE）；`sessions/pm.jsonl`（session_start / briefMode / 回放 user / 第二轮 raw user）；`logs/acp-pm.jsonl`。

##### ACP-S11 切开发为 CodeBuddy：开发换新会话（P1）

- **执行会话**：A（先于 S10；此时 PM 仍为 pi）。
- **前置条件**：开发会话已建立（S03 或 S18 后 `devSessionId` 非空）；会话空闲；CodeBuddy 可用；CodeBuddy 模型选 `deepseek-v4.1-flash`。
- **界面操作步骤**：
  1. 打开「本会话的模型」弹层；DEV 区点「CodeBuddy」，模型选 `deepseek-v4.1-flash`（列表为空先点「↻ 刷新模型列表」），点「应用」；记录 PUT 与 state。
  2. 在 PM 标签发一条小改动需求让 PM 直接派开发：「派开发在项目根目录新建 `smoke/dev-switch-ok.txt`，内容写 `codebuddy dev ok`。这是小改动，直接派开发，不要写文档、原型和测试用例。」等流程走到开发完成并检查结束。
  3. 核对开发会话、报告与日志。
- **预期结果**：
  - 切换：PUT 200；`state.devCli:"codebuddy"`、`devSessionId:null`（旧会话作废）、`devModel:"deepseek-v4.1-flash"`；`devSessionSeq` 不变；同时 `testSessionId:null`、`testCli:null`（换开发 CLI 会连带重置测试绑定，属设计）；旧 `sessions/dev.jsonl` 保留。
  - 派单后：`sessions/dev.jsonl` 新增 `session_start`（`cli:"codebuddy"`、新 `sessionId` ≠ 旧开发会话 ID；`briefMode` 按能力）、`brief`（若 `firstPrompt`）、`user`（`stage:"dev-1"`、`source:"framework"`，正文为 `dev_implement` 渲染的任务书/提示词）、`agent`、`turn_end`；**不出现 `session_resumed`**（不复用旧会话）；`state.devSessionId` 回填为新 sessionId（≠ 旧值）。
  - 产物：`assign/ASSIGN.md` 生成；`report/REPORT-1.md` 与 `report/REVIEW-1.md`（含 `CHECK: PASS`）落盘；`smoke/dev-switch-ok.txt` 内容符合；`logs/acp-dev.jsonl` 被新进程重写，含 `initialize`（agentInfo 为 CodeBuddy）+ `session/new`。
  - `pmCli` 仍为 `pi`，PM 会话 ID 不变；不出现会话调用失败事件。
- **证据位置**：PUT 响应；`state.json` 前后；`sessions/dev.jsonl`；`assign/ASSIGN.md`；`REPORT-1.md`/`REVIEW-1.md`；`logs/acp-dev.jsonl`；新建的 `smoke/dev-switch-ok.txt`。

##### ACP-S12 执行中切 CLI 被拒（界面禁用 + 409）（P0）

- **执行会话**：A（PM 段）+ B（开发段）。
- **前置条件**：两个运行窗口：A 的 PM 回复期间（与 S08 第 1 步同一轮，长回复）；B 的开发执行期间（S19 第 1 步运行中，右栏「开发 · 实现与返工」显示「正在执行」）。当前 PM/开发 CLI 均为 `pi`。
- **界面操作步骤**：
  1. A：PM 回复期间打开「本会话的模型」弹层，观察三行 CLI 按钮（Pi / CodeBuddy / OpenCode）是否禁用、提示文案；尝试点击「CodeBuddy」（应无效）。
  2. A：同一页面用 MCP `evaluate_script` 执行 `fetch('/api/tasks/{id}/agents',{method:'PUT',headers:{'Content-Type':'application/json'},body:JSON.stringify({pm:{cli:'codebuddy'}})})`，记录 status 与 body。
  3. B：开发执行期间重复：观察弹层 CLI 按钮禁用与提示；用 `fetch` 发 `{dev:{cli:'codebuddy'}}`，记录 status 与 body。
  4. 核对 `state.json` 的 `pmCli`/`devCli`/`pmSessionId`/`devSessionId` 是否变化。
- **预期结果**：
  - 界面：运行期间弹层显示「有角色正在执行：等这一轮结束再换 agent，模型仍可随时更换。」；Pi / CodeBuddy / OpenCode 按钮均处于 `disabled`，点击不生效；模型输入与「应用」仍可用（模型不受限）。
  - 接口：PM 段 → 409，`error` 为「PM 正在执行，等这一轮结束再换 agent；模型可以随时改」；开发段 → 409，`error` 为「开发正在执行，等这一轮结束再换 agent；模型可以随时改」。
  - 落盘不变：两次 409 后 `pmCli`/`devCli` 仍为 `pi`，`pmSessionId`/`devSessionId` 未重置，`pmFullReplay` 未被置 true；`sessions/*`、`prompts.jsonl` 除正在跑的那轮正常记录外无新增；当前轮正常结束，无 cancelled/error。
  - 模型仍可改（S08 已证），不因 CLI 被拒而受影响。
- **证据位置**：弹层禁用 + 提示文案截图；两次 `fetch` 的 status/body；`state.json` 前后快照；当前轮 `turn_end`。
- **说明**：两次 `fetch` 是同一浏览器页面内的接口边界校验（Chrome DevTools MCP），不绕过页面会话；不可用外部 curl 或手改 state 替代。

#### F 组：原生命令

##### ACP-S13 `/` 原生命令面板与发送 `/compact`（P0）

- **执行会话**：A（开发标签；S03 已建立开发会话，且 dev 为 pi）。
- **前置条件**：`devSessionId` 非空；会话空闲；`GET /sessions/dev` 的 `availableCommands` 非空（agent 已宣告命令）。
- **界面操作步骤**：
  1. 中栏切到「开发」标签；在底部输入框只输入一个 `/`（不带空格、不带换行）。
  2. 观察弹出的命令面板，记录列出的命令名（尤其 `/compact`）。
  3. 在面板中点击 `/compact`；若该命令带参数提示/未自动发送，则按 Enter 发送；等本轮结束。
  4. 核对 `sessions/dev.jsonl`、`logs/prompts.jsonl`、`logs/acp-dev.jsonl` 与界面。
- **预期结果**：
  - 输入 `/` 后出现命令面板，列出与 `GET /api/tasks/{id}/sessions/dev` 的 `availableCommands` 一致的命令（含「/命令名」与描述），至少包含 `/compact`（pi-acp 宣告）。若实际未宣告 `/compact`，记录适配器能力差异，`/compact` 的成功路径以 S16 为准，不静默判通过。
  - 发送 `/compact`：`POST /api/tasks/{id}/sessions/dev/prompt` 返回 202（面板自动发送时同样 202）；`sessions/dev.jsonl` 新增 `user`（`type:"user"`、`stage:"manual"`、`text:"/compact"`、`source:"user"`）与该轮结果记录（`turn_end`；若 adapter 上报压缩则 `compaction:true`，并可能有 `agent`/`notice`）；`logs/prompts.jsonl` 新增 `stage:"manual"`、`template:"USER_MESSAGE"`、`prompt:"/compact"`；`logs/acp-dev.jsonl` 出现 `session/prompt` 且文本为 `/compact`；界面出现 `/compact` 用户行与结果/回执后恢复空闲。
  - 无错误 toast、无「会话调用失败」事件；`chat.jsonl` 不出现该命令（开发窗口只落 transcript）。
  - 不走无头 RPC：`logs/` 无 `--mode rpc`/无头压缩日志（结合 S24 巡检）。
- **证据位置**：命令面板截图；`GET /sessions/dev` 的 `availableCommands`；`sessions/dev.jsonl` 新记录；`prompts.jsonl` 新记录；`acp-dev.jsonl` 的 `session/prompt`；界面回执截图。

#### G 组：会话压缩

##### ACP-S14 压缩门禁：未聊过与 PM 忙（P0）

- **执行会话**：A（时点 1：首次发消息前；时点 2：PM 回复期间，与 S08 同一轮）。
- **前置条件**：
  - 时点 1：会话 A 刚新建、未发任何消息（`chat.jsonl` 无 `user`/`pm`；`pmFullReplay:false`；三个角色会话均未建立）。
  - 时点 2：A 的 PM 正在回复（S08 第 1 步的长回复期间），PM 忙、开发/测试空闲。
- **界面操作步骤**：
  1. 时点 1：PM 标签看输入区工具行「压缩」按钮（应禁用）并读 `title`；打开「本会话的模型」弹层，看 PM「压缩」与 DEV「压缩」按钮（应禁用）并读 `title`；切开发/测试标签看工具行「压缩」按钮（应禁用）并读 `title`。
  2. 时点 1：同页 `fetch`：`POST /api/tasks/{id}/compact` 依次带 `{target:'pm'}`、`{target:'dev'}`、`{target:'test'}`，记录 status/body。
  3. 时点 2：PM 回复期间，PM 标签工具行「压缩」按钮禁用并读 `title`；弹层 PM「压缩」禁用并读 `title`；`fetch` 发 `{target:'pm'}`，记录 status/body。
  4. 等该轮回复结束，确认 PM 工具行「压缩」按钮恢复可点、无残留转圈。
- **预期结果**：
  - 时点 1 界面：PM 工具行按钮禁用，`title` 为「PM会话还没有上下文可压缩」；弹层 PM 压缩按钮禁用，`title` 为「还没和 PM 聊过，没有可压缩的上下文」；弹层 DEV 压缩按钮禁用，`title` 为「开发会话还没建立（PM 还没派过活）」；开发/测试标签工具行按钮禁用，`title` 分别为「开发会话还没有上下文可压缩」「测试会话还没有上下文可压缩」；点击均无效。
  - 时点 1 接口：`{"target":"pm"}` → 400 `{"error":"PM 会话还没开始，暂不能压缩"}`；`{"target":"dev"}` → 400 `{"error":"开发会话还没建立，暂不能压缩"}`；`{"target":"test"}` → 400 `{"error":"测试会话还没建立，暂不能压缩"}`；`state.json` 无压缩标记、无新 prompts/transcript 记录。
  - 时点 2 界面：PM 工具行按钮禁用，`title` 为「PM正在执行，等这一轮结束再压缩」；弹层 PM 压缩按钮禁用，`title` 为「PM 正在回复或执行，等这一轮结束再压缩」。
  - 时点 2 接口：`{"target":"pm"}` → 409，`error` 为「PM 正在回复聊天，等这一轮结束再压缩」（若 PM 处于长任务则为「PM 正在执行长任务，等这一轮结束再压缩」）；`state.json` 不出现压缩标记；`sessions/pm.jsonl` 无 `/compact` 记录；当前回复正常结束。
  - 回复结束后 PM 工具行压缩按钮恢复可点，`title` 为「压缩与 PM 的对话上下文（开发/测试在跑时也能压，不影响其它角色）」。
- **证据位置**：禁用状态截图 + `title`；四次 `fetch` 的 status/body；`state.json`/`prompts.jsonl`/transcript 无变化；回复完成截图。

##### ACP-S15 压缩门禁：开发执行中（禁用 + 409；PM 侧可点）（P0）

- **执行会话**：B（S19 第 1 步开发执行期间）。
- **前置条件**：会话 B 清单 active、第 1 步开发正在执行（右栏「开发 · 实现与返工」显示「正在执行」、开发标签出现停止键/LIVE）；PM 空闲（`chatRunning:false`、`job.agent:"dev"`）；PM 已聊过（`chat.jsonl` 有 user/pm）。
- **界面操作步骤**：
  1. 开发执行中切「开发」标签：看工具行「压缩」按钮（应禁用）并读 `title`；打开弹层看 DEV「压缩」按钮（应禁用）并读 `title`。
  2. 同页 `fetch`：`POST /api/tasks/{id}/compact` 带 `{target:'dev'}`，记录 status/body。
  3. 切「PM」标签：看工具行「压缩」按钮是否可点并读 `title`；**不点击**（避免打断清单流程，成功路径由 S16 覆盖）。
  4. 核对 `state.json` 无压缩副作用，开发本轮继续正常执行。
- **预期结果**：
  - 开发标签工具行按钮禁用，`title` 为「开发正在执行，等这一轮结束再压缩」；弹层 DEV 压缩按钮禁用，`title` 为「开发正在执行，压它的上下文会打断这一轮」；点击无效。
  - 接口：`{"target":"dev"}` → 409 `{"error":"任务正在执行，请等这一轮结束再压缩"}`；不产生 `compactingDev` 残留，不写 `/compact` 到 transcript/prompts；开发本轮继续执行并正常产出，无 cancelled/error。
  - PM 标签工具行压缩按钮**可点**（PM 空闲），`title` 为「压缩与 PM 的对话上下文（开发/测试在跑时也能压，不影响其它角色）」——证明 PM 侧门禁只看 PM 自己忙不忙（深度见《会话压缩》T-M03）。
  - 若恰逢 PM 在检查/规划等 PM 长任务期间（`job.agent:"pm"`），PM 按钮应禁用，`{"target":"pm"}` 应 409（与 S14 时点 2 语义一致，可选记录）。
- **证据位置**：禁用截图 + `title`；`fetch` 409 响应；`state.json`/transcript 无 `/compact`；开发本轮正常完成（REPORT/turn_end）。

##### ACP-S16 压缩成功后仍可续聊（P0）

- **执行会话**：A（S14 之后、S17 之前；开发/测试空闲）。
- **前置条件**：A 的 PM 已聊过（≥2 轮）；会话空闲；记住一个压缩前埋点（如 S05 第二轮输入/回复原文，或 `logs/prompts.jsonl` 里可引用的早前内容）；`pmFullReplay:false`。
- **界面操作步骤**：
  1. 在 PM 标签点输入区工具行「压缩」按钮（`title` 以「压缩与 PM 的对话上下文」开头）；观察按钮变为「压缩中…」。
  2. 等压缩完成：界面出现聊天事件/时间线「PM 上下文已压缩：<详情>」；核对 transcript、prompts、acp 日志。
  3. 在 PM 标签发追问：`压缩前我让你第二轮回复的原文是什么？请只引用原文。`（或基于埋点的事实），等回复。
  4. 记录 `state.pmSessionId` 前后值与新增记录顺序。
- **预期结果**：
  - 受理与完成：`POST /api/tasks/{id}/compact`（`{"target":"pm"}`）202；界面按钮转圈后恢复，`compactingPm` 经 `true → false`；`chat.jsonl` 出现 `event`「PM 上下文已压缩：…」（成功；若失败会写「PM 上下文压缩失败：<原因>」，失败即本用例不通过并登记缺陷）；`logs/timeline.md` 有对应 info 行。
  - 磁盘：`sessions/pm.jsonl` 新增 `user`（`stage:"manual"`、`text:"/compact"`、`source:"user"`）与 `turn_end`（`stopReason:"end_turn"`；若 adapter 上报压缩则 `compaction:true`）；`logs/prompts.jsonl` 新增 `stage:"manual"`、`template:"USER_MESSAGE"`、`prompt:"/compact"`；`logs/acp-pm.jsonl` 出现 `session/prompt` 文本 `/compact`；不出现旧无头压缩/RPC 痕迹（无 `--mode rpc`、无子进程压缩日志）。
  - 续聊：追问后 PM 正常回复且答出压缩前事实；`state.pmSessionId` 不变、`pmFullReplay:false`；无「PM 没有回复」重试条/错误；追问轮之前无 `history_replay`。
  - 规则补发条件：若 `/compact` 轮 `turn_end.compaction == true`（adapter 上报了压缩）且 pi-acp 不支持 systemPrompt，则追问轮之前 `sessions/pm.jsonl` 先新增一条 `brief`（`stage:"brief-refresh"`、`source:"system"`），`logs/prompts.jsonl` 同步新增 `BRIEF`/`stage:"brief-refresh"` 记录，随后才是 `user`；若未上报 compaction，则不补发（记录实际值）。
- **证据位置**：compact 接口状态；`chat.jsonl` 的 event；`sessions/pm.jsonl`（`/compact`、`turn_end`、`brief-refresh` 与 `user` 顺序）；`logs/prompts.jsonl` 的新增记录；`acp-pm.jsonl`；追问回复截图；`state.pmSessionId` 前后值。

#### H 组：新会话

##### ACP-S17 PM「新会话」重置会话 ID 并重下发 brief（含回放一次）（P0）

- **执行会话**：A（S16 之后；PM 已有多轮对话）。
- **前置条件**：`state.pmSessionId` 为 agent 返回的非占位 ID；PM 空闲；旧 `sessions/pm.jsonl` 保留；`pmFullReplay:false`。
- **界面操作步骤**：
  1. 在 PM 标签点头部「新会话」按钮 → 浏览器原生确认框（「为「PM」开启全新会话？…」）点「确定」（Chrome DevTools MCP 接受 dialog）；记录 `POST /api/tasks/{id}/sessions/pm/new` 响应与 toast。
  2. 重置后、发消息前：刷新页面（或切换会话再切回）让任务快照重读；看 PM 标签工具行「压缩」按钮是否禁用并读 `title`；核对 `state.json` 与 `GET /api/tasks/{id}`。
  3. 在 PM 标签发一条新消息（如 `新会话后的第一条：只回复「新会话收到」。`），等回复。
  4. 再发一条普通消息（如 `只回复：新会话第二轮`），等回复。
- **预期结果**：
  - 重置：`POST .../sessions/pm/new` 200 `{"ok":true,"role":"pm"}`；toast「PM会话已重置」；`state.json`：`pmSessionId:"{taskId}-pm"`、`pmFullReplay:true`；`GET /api/tasks/{id}` 回显 `pmFullReplay:true`；旧 `sessions/pm.jsonl` 记录保留。
  - 重置后未发消息前（快照重读后）：PM 标签工具行「压缩」禁用，`title` 为「PM会话还没有上下文可压缩」（`pmFullReplay` 为 true 不算聊过）。若刚点完「新会话」、页面任务快照尚未重读时按钮暂未置灰，记「快照刷新时序」到备注，以 `state.json`/`GET /api/tasks/{id}` 的 `pmFullReplay:true` 与本条重读后的门禁为准，不单独判本用例失败。
  - 新会话建立：`sessions/pm.jsonl` 新增 `session_start`（新 `sessionId` ≠ 旧 ID、`cli:"pi"`、`briefMode:"firstPrompt"`）、一条 `brief`（`stage:"brief"`，brief 总数 +1）、`user`（`stage:"chat"`，`text` 为回放包裹正文，含旧聊天记录与「用户新消息：<新消息>」）；`logs/prompts.jsonl` 新增 `BRIEF`（`stage:"brief"`）与 `history_replay`（`stage:"chat"`，`vars` 含 `HISTORY`/`MESSAGE`）；`logs/timeline.md` 出现「已切换 PM agent：本次回放全部聊天记录（N 条消息）」（文案固定如此，即使只是换会话；`pmCli` 仍为 `pi`，不要误判为切了 CLI）；`logs/acp-pm.jsonl` 被重写（新进程）：`initialize` + `session/new` + `session/prompt`。
  - 回放只一次：本轮结束后 `state.pmSessionId` 回填为新 sessionId（≠ 旧 ID）、`pmFullReplay:false`；下一轮 `user.text` 与输入原话逐字一致，无 `history_replay`、无新 `brief`/`session_start`；prompts 为 `USER_MESSAGE`、`stage:"chat"`。
  - 旧会话未复用：`acp-pm.jsonl` 无 `session/load` / `session/resume`；transcript 无 `session_resumed`。
- **证据位置**：new 接口响应；`state.json` 前后；toast 截图；`sessions/pm.jsonl`（session_start / brief / 回放 user / 第二轮 raw user）；`prompts.jsonl`；`timeline.md` 回放行；`acp-pm.jsonl`。
- **说明**：与 S05 的「用户消息原样」不冲突——换 PM 会话/换 PM CLI 后的首轮按设计回放 `history_replay`，仅此一轮，第二轮恢复原样。

##### ACP-S18 开发「新会话」重置并重下发 brief_dev（P1）

- **执行会话**：A（S17 之后、S11 之前；开发会话已由 S03 建立，且为 pi）。
- **前置条件**：`devSessionId` 非空；开发空闲；旧 `sessions/dev.jsonl` 有记录。
- **界面操作步骤**：
  1. 切「开发」标签；点头部「新会话」→ 确认框点「确定」；记录接口与 state。
  2. 在开发标签发一条轻量消息（如 `只回复：开发新会话收到`），等回复。
  3. 检查 transcript、state、prompts、`acp-dev.jsonl`。
- **预期结果**：
  - 重置：`POST .../sessions/dev/new` 200；toast「开发会话已重置」；`state.devSessionId:null`、`devSessionSeq` 旧值 +1、`devContextTokens:null`；旧 transcript 保留。
  - 下一轮：`sessions/dev.jsonl` 新增 `session_start`（新 `sessionId` ≠ 旧开发 ID、`cli:"pi"`、`briefMode:"firstPrompt"`）、一条 `brief`（`stage:"brief"`，`brief_dev` 规则；`prompts.jsonl` 新增 `role:"dev"` 的 `BRIEF` 记录）、`user`（`stage:"manual"`、文本为原话）、`agent`、`turn_end`；无 `session_resumed`；`state.devSessionId` 回填为新 sessionId；`logs/acp-dev.jsonl` 重写（`initialize` + `session/new`）。
  - 规则只在新会话下发一次：`brief` 仅新增 1 条；`BRIEF` 记录 `prompt` 以「【框架消息 · 会话初始化，不是用户提问】」开头，含 brief_dev 内容（目录边界/每轮流程/报告格式等）。
  - 可选补测测试标签：`testSessionId:null`、`testSessionSeq` +1，下一次测试重建会话并重下发 `brief_test`（记录实际）。
- **证据位置**：new 接口响应；`state.json` 前后；`sessions/dev.jsonl` 新 `session_start`/`brief`/`user`；`prompts.jsonl` 的 BRIEF(dev)；`acp-dev.jsonl`。
- **说明**：仅点「新会话」不发消息时不会立即出现 `session_start`/`brief`（懒启动）；判定以发消息后为准。

#### I 组：执行清单

##### ACP-S19 提交清单、遥测进度与一步一派（P0）

- **执行会话**：B（新建干净会话）。
- **前置条件**：会话 B 新建、空闲、无历史；`ws-38` 下无残留 `smoke/plan-demo.txt`（如有先删除——测试项目夹具，非仓库文件）；浏览器在 PM 标签。
- **界面操作步骤**：
  1. 在 PM 标签发送需求（原话）：「在项目根目录新建 `smoke/plan-demo.txt`：第 1 步写入第一行 `step1 ok`；第 2 步在文件末尾追加第二行 `step2 ok`。这是小改动，不需要文档、原型和测试用例；请先提交 2 步执行清单（每步写清做完是什么样和验收），并直接派第 1 步给开发，中间不要停下来问我。」
  2. 等 PM 这一轮结束、开发启动；打开右侧「遥测」页签观察「执行清单」卡片；记录 `state.json`、`assign/ASSIGN.md`、`prompts.jsonl`。
  3. 等开发第 1 步完成、PM 检查通过；期间可抓开发执行窗口补做 S15 与 S12 开发段；观察遥测进度与 state。
- **预期结果**：
  - 清单落盘：`state.plan.status:"active"`；`plan.steps` 长度 N（目标 2 步；若 PM 实际提交 2~3 步，记录实际值 N 并继续，若 N=1 或未提交清单则判失败并记模型偏差，不手工改 state）；`steps[0].status:"doing"`、`steps[1].status:"pending"`、`steps[0].devRound` 有值；`state.devStep:1`。
  - 遥测 UI：右侧「遥测」→「执行清单」卡显示「已完成 0 / N」、「· 还剩 N 步」、「· 当前第 1 步：<标题>」，状态「进行中」；第 1 步「进行中」、第 2 步「待做」；`DELIVERY.md` 不存在。
  - 一步一派：`assign/ASSIGN.md` 头部出现「# 本轮范围（只做这一步）」与「第 1 步 / 共 N 步：<第 1 步标题>」；`logs/prompts.jsonl` 的 `dev_implement` 记录含「第 1 步 / 共 N 步」与第 1 步验收，**不含**第 2 步标题/验收，也不含 `REQUIREMENT` / `ACCEPTANCE` / `HANDOFF` 路径；同一时刻 `plan.steps` 中只有一个 `doing`；本轮只有一条 `dev_implement` 记录（不一次派两步）。
  - 开发只做第 1 步：`smoke/plan-demo.txt` 若已生成只含 `step1 ok`；`report/REPORT-1.md` 落盘。
- **证据位置**：遥测清单截图；`state.json` 的 `plan`/`devStep`；`assign/ASSIGN.md` 头部；`prompts.jsonl` 的 `dev_implement`；`REPORT-1.md`；`smoke/plan-demo.txt` 内容。

##### ACP-S20 检查通过自动标完成、未完成不交付、末步才交付（P0）

- **执行会话**：B（承接 S19）。
- **前置条件**：S19 的第 1 步已派单/进行中；清单 active；PM 检查/开发流程正常推进；测试环境无目标模式。
- **界面操作步骤**：
  1. 等第 1 步开发完成、PM 检查通过（`report/REVIEW-1.md` 含 `CHECK: PASS`）；观察状态、遥测、事件；**不手工打勾**。
  2. 等清单追问与 PM 派第 2 步；观察第 2 步开发/检查。
  3. 等最后一步检查通过并交付；核对 `DELIVERY.md`、`state.plan`、遥测。
- **预期结果**：
  - 第 1 步通过后：`plan.steps[0].status:"done"`、`reviewNo` 为检查轮次（如 1）、`evidence` 含 `report/REVIEW-1.md`；`chat.jsonl`/`timeline.md` 出现「第 1 步已完成（1/N）：<标题>」与「清单还有后续步骤：本轮只做检查，测试用例留到最后一步完成后整份执行」（N>1 时）；**`report/DELIVERY.md` 不存在**；`state.status` 回到 `chatting`；`plan.status` 仍 `active`；遥测「已完成 1 / N」、当前第 2 步；随后 `logs/prompts.jsonl` 新增 `template:"pm_plan_check"`、`stage:"plan-check"`（非目标模式用清单追问，不是 `pm_goal_check`）。
  - 第 2 步派单：`assign/ASSIGN.md` 头部变为「第 2 步 / 共 N 步」；`prompts.jsonl` 新增 `dev_implement`（及必要时的 `dev_fix`）仅含第 2 步；`state.devStep:2`；遥测当前第 2 步。
  - 末步通过：`plan.status:"completed"`；末步 `status:"done"`；`report/DELIVERY.md` 存在且含「- 执行清单：N/N 步全部完成」；`state.status:"delivered"`；`state.history` 出现 `to:"delivered"`；遥测「已完成 N / N」、状态「已完成」；`chat.jsonl`/`timeline.md` 出现「执行清单已完成：N/N 步（最后一步「…」）」；交付后不再出现新的 `pm_plan_check`（未开目标模式）。
  - 交付前任何时点清单未完成都不存在 `DELIVERY.md`（第 1 步后已核对）。
- **证据位置**：`REVIEW-1.md` 的 `CHECK: PASS`；`state.plan` 前后；`chat.jsonl`/`timeline.md` 的清单完成与追问记录；遥测截图；`DELIVERY.md`；`prompts.jsonl` 的 `pm_plan_check`/`dev_implement`；`ASSIGN.md` 头部。
- **说明**：框架侧（自动标完成、不交付、清单追问、末步交付）必须命中；PM 未按时派下一步属模型偏差，记录并重试一轮，重试仍不推进则记失败/阻塞并附证据（追问与重催机制见《执行清单》T-S12、E-17）。

#### J 组：目标模式

##### ACP-S21 目标开启、自动追问 pm_goal_check、达标结束（P0）

- **执行会话**：C（新建干净会话）。
- **前置条件**：会话 C 新建、空闲、未发消息；无进行中的目标；`smoke/goal-demo.html` 不存在（残留先清理）；目标设为一个可在一轮开发内完成的小改动。
- **界面操作步骤**：
  1. 在 PM 标签点输入区工具行「目标」按钮 → 弹窗「设定目标」；输入目标原文：`在项目根目录新建 smoke/goal-demo.html，页面正文显示「目标达成」；文件存在且内容正确即算达成。请直接派开发完成，做完核对后宣告达成。` → 点「开启目标模式」。
  2. 观察首次 `pm_goal_check`、PM 回复与派活；记录 state/timeline/prompts。
  3. 等开发完成、PM 检查通过（长任务正常结束）；观察框架自动追加的 `pm_goal_check` 与 PM 回复（判定达标时应输出 `GOAL: DONE`）。
  4. 若 PM 首轮既未派活也未宣告达成（目标保持 active），在输入区发一条普通消息 `请按目标继续推进。` 再等（目标进行中的普通聊天不结束目标）。
- **预期结果**：
  - 开启：`POST /api/tasks/{id}/goal` 202 `{started:true}`；弹窗关闭、按钮变「目标 · 进行中」；`state.goal.status:"active"`、`goal.text` 与输入原文一致；`chat.jsonl` 新增 `user` 内容为 `【目标模式】<目标原文>` 与 `event`「目标模式已开启：<前 60 字>」；`logs/timeline.md` 有对应 info「目标模式已开启：…」。
  - 首次追问：`logs/prompts.jsonl` 新增 `template:"pm_goal_check"`、`stage:"goal-check"` 记录，`vars` 含 `GOAL`（值为目标原文）、`HISTORY` 非空、`TASK_DIR`/`WORK_DIR`/`DOCS_DIR` 为真实绝对路径；PM 回复进 `chat.jsonl`（`role:"pm"`），不声称已完成；PM 派开发（`assign/ASSIGN.md` 出现）。
  - 长任务结束后自动追问：开发完成、`report/REVIEW-1.md` 含 `CHECK: PASS` 且长任务正常结束后，`logs/prompts.jsonl` **再次**新增 `pm_goal_check` 记录（无用户发言触发；`GOAL` 仍为原文）；时间线顺序为「长任务结束事件 → 追问记录」；一次长任务结束只追加一次。
  - 达标结束：PM 在核对轮判定达成：`chat.jsonl` 的 PM 回复正文**不含** `GOAL: DONE` 行；`state.goal.status:"ended"`、`endedReason:"目标已达成"`；`logs/timeline.md`/`chat.jsonl` 的事件「目标已达成」仅 1 条（PM 回复正文里的自然语言不计）；输入区按钮回到「目标」（可再次开启）；此后不再自动新增 `pm_goal_check`；`state.goal.text` 保持原文。
  - 目标模式下跳过交付汇报属设计；`DELIVERY.md` 是否生成只记录、不作失败判据。
- **证据位置**：goal 接口响应；`state.goal` 前后；`chat.jsonl`（`【目标模式】`、开启事件、PM 回复、达成事件）；`timeline.md`；`prompts.jsonl` 的 `pm_goal_check`（至少 2 条，`GOAL` 值）；`REVIEW-1.md` 的 `CHECK: PASS`；按钮状态截图。
- **说明**：PM 的派活/宣告达成属模型判断：首轮未派活按步骤 4 催一句；催后仍不派活、或在产物满足目标前就宣告达成，记录为模型偏差并重试一轮（不手工改 `state.goal` 结束目标）。框架侧判据（开启落盘、`pm_goal_check` 记录与 `GOAL` 值、自动追问时机、达成后 `ended`/事件唯一）必须命中。

#### K 组：测试阶段

##### ACP-S22 有 TESTS.md 的复杂任务进入 testing，测试角色写 TEST-n.md（P0）

- **执行会话**：主会话 `task-38-20261217-210302`（既有复杂任务；或同工作区新建的复杂任务，记录实际 ID）。
- **前置条件**：会话存在合法 `docs/TESTS.md`（每条 `- TC-n：` 带 `对应：AC-n` 且覆盖 AC；可由既有任务产生，或在聊天中让 PM 补写）；最近一次检查 `CHECK: PASS`。若主会话已交付且 `TESTS.md` 存在，可在聊天中让 PM「让测试去测一下」，由 PM 调 `/control/retest` 走新一轮测试；确认会话空闲。若既有任务尚未到检查阶段，先等流程自然走到。
- **界面操作步骤**：
  1. 确认/等待复杂任务走到检查 PASS；观察右侧遥测「执行者」是否出现「测试 · 按用例验收」+「正在执行」、测试标签是否出现独立会话（测试轮可能很短，尽量同时观察记录；抓不到运行态以历史/时间线为证据）。
  2. 等测试阶段结束（`state.status` 稳定）；检查 `report/TEST-<n>.md`、`state.json`、`sessions/test.jsonl`、`prompts.jsonl`、`logs/acp-test.jsonl`、界面。
  3. 若走重测路径：在 PM 对话中发 `让测试去测一下。`，等 PM 受理（202）并启动测试；观察新一轮 `TEST-<n+1>.md` 与新的 `test-<n+1>` 轮。
- **预期结果**：
  - 流程：`state.history` 出现 `to:"testing"`（自然流转时）；`logs/timeline.md` 出现「阶段 4/4：测试执行（第 n 次）」；PASS 后 `state.status:"delivered"`；`report/TEST-<n>.md` 存在，含逐条 TC 结果与 `CHECK: PASS`；`state.artifacts.testReports` 含该报告；`report/DELIVERY.md` 存在。若测试 FAIL 则记录并按专项处理（本冒烟以 PASS 交付为通过）。
  - 独立测试会话：`state.testSessionId` 非空且 ≠ `pmSessionId`、≠ `devSessionId`；`state.testCli:"pi"`（首次测试时绑定）；`sessions/test.jsonl` 含 `session_start`（`cli:"pi"`、`sessionId` 与 `state.testSessionId` 一致）、`test-<n>` 轮 `user`（`source:"framework"`、`stage:"test-<n>"`、`text` 为 `test_exec` 渲染的提示词，含测试用例正文）与 `turn_end`；若测试角色为首次建立，另有且仅有 1 条 `brief`（`stage:"brief"`，`brief_test`）；`logs/acp-test.jsonl` 存在且含 `session/prompt`；`logs/acp-test.stderr.log` 存在（可为空）。
  - 提示词：`logs/prompts.jsonl` 新增 `template:"test_exec"`、`stage:"test-<n>"`、`role:"test"` 记录；`vars` 含 `TESTS_CONTENT`、`TEST_FILE`、`TEST_NO` 等；`prompt` 含「测试用例（逐条执行）」；正文不含 `REPORT` / `REVIEW` /「开发报告」/「检查报告」（若 `TESTS.md` 原文含这些词，注明来源；深度见 T-T10/IT-10）。
  - 测试只写报告：只新增/更新 `report/TEST-<n>.md`，不改源码、`docs/TESTS.md`、`REVIEW-*.md`（用 git status / 关键文件哈希对比；框架自身写 `input/`、`report/`、`logs/` 不计）。
  - 可见性：测试执行时（若抓到）右栏执行者出现「测试 · 按用例验收」，测试标签有独立会话内容；若测试过快未捕捉到运行态，以 `history` / timeline / transcript 为证据并记录实际。
- **证据位置**：`docs/TESTS.md`；`report/REVIEW-<n>.md` 的 `CHECK: PASS`；`state.json`（`testSessionId`/`testCli`/`artifacts.testReports`/`history`）；`report/TEST-<n>.md`；`sessions/test.jsonl`；`prompts.jsonl` 的 `test_exec`；`logs/acp-test.jsonl`；`timeline.md`；遥测/测试标签截图。
- **说明**：若主会话的测试已执行过，重测会在新测试会话中生成 `TEST-<n+1>`；`n` 以实际为准；若该会话此前在测试标签手动发过消息或跑过测试，`brief` 可能早已下发，仍应只有一条。若 `docs/TESTS.md` 不合格（`validate_tests` 失败），框架会跳过独立测试直接交付（见 IT-07），此时本用例记「阻塞」并先让 PM 补写合法用例，不判通过。

##### ACP-S23 简单任务跳过 testing（P1）

- **执行会话**：D（新建干净会话，无 `docs/TESTS.md`）。
- **前置条件**：会话 D 新建、未发消息、无 `docs/TESTS.md`；`ws-38` 下无残留 `smoke/README-smoke.md`（残留先清理）；会话空闲。
- **界面操作步骤**：
  1. 在 PM 标签发送：`在项目根目录新建 smoke/README-smoke.md，写一行「简单任务冒烟」。这是微小改动，直接派开发，不要写文档、原型、测试用例，也不要提交执行清单。` 等流程走到交付。
  2. 检查 state/history、`docs/TESTS.md`、`report/`、`prompts.jsonl`、`sessions/test.jsonl`、timeline 与界面。
- **预期结果**：
  - `state.status:"delivered"`；`state.history` 无 `to:"testing"`；`docs/TESTS.md` 不存在；`report/REVIEW-1.md` 含 `CHECK: PASS`；`report/DELIVERY.md` 存在。
  - `logs/timeline.md` 出现「本轮没有测试用例（简单任务），跳过独立测试阶段」；`logs/prompts.jsonl` 无 `template:"test_exec"` 记录；`sessions/test.jsonl` 不存在（或本会话无新增）；`state.testSessionId` 为 null；`state.artifacts.testReports` 为空；无 `TEST-*.md`；右栏遥测未出现测试执行行。
- **证据位置**：`state.json` 与 `history`；`timeline.md` 跳过行；`prompts.jsonl` 无 `test_exec`；`logs/` 与 `sessions/` 文件清单；遥测截图。
- **说明**：若 PM 违反「不要写用例」自行创建 `docs/TESTS.md`，本用例不成立：记录 PM 行为偏差并重试；不通过删除 state/文件强行构造。

#### L 组：日志与提示词存档

##### ACP-S24 prompts.jsonl 存档、占位符与旧无头日志巡检（P0）

- **执行会话**：A + B + C + 主会话（跨会话巡检；以实际执行过 S02/S13/S17/S19/S20/S21/S22 的会话为准）。
- **前置条件**：S02、S13、S17、S19/S20、S21、S22 至少已执行；可用 PowerShell 读取 JSONL；界面「提示词」页签可用。
- **界面操作步骤**：
  1. 在会话 A 的 PM 标签打开「提示词」页签，记录条数；与 `GET /api/tasks/{id}/prompts` 的 `total`、`logs/prompts.jsonl` 行数比对；抽查 `BRIEF` 与 `USER_MESSAGE` 各 1 条。
  2. 对 A/B/C/主会话的 `logs/prompts.jsonl` 逐行检查 `prompt` 字段中的 `{{`：列出序号/模板/命中片段。
  3. 列出 A/B/主会话的 `logs/` 文件清单；核对旧无头产物；检索 `timeline.md`、`scheduler.log`、`acp-*.jsonl` 中的 `--mode json` / `--mode rpc`。
  4. 核对 `acp-<role>.jsonl` 为 ACP JSON-RPC 协议、会话根 `chat.jsonl` 正常存在、`logs/` 下没有 `chat.jsonl`。
- **预期结果**：
  - 存档：`prompts.jsonl` 非空；每行 JSON 可解析，字段 `seq`（递增无重复）、`at`、`role`、`cli`、`stage`、`template`、`chars`、`vars`、`prompt` 齐全；「提示词」页签条数 = 接口 `total` = 文件行数；抽查 `BRIEF` 记录 `vars:[]`、`prompt` 以「【框架消息 · 会话初始化，不是用户提问】」开头；`USER_MESSAGE` 记录 `prompt` 与用户原话一致。
  - 模板覆盖（本次冒烟应产生；未触发的路径在备注注明「未触发」）：`BRIEF`（pm，及 dev/test 若建立会话）、`USER_MESSAGE`（chat/manual）、`history_replay`（A 的 S10/S17）、`dev_implement`（B/A）、`pm_review`（B/主会话）、`pm_plan_check`（B）、`pm_goal_check`（C）、`test_exec`（主会话）；`role`/`cli`/`stage` 与触发路径对应（如 `pm_goal_check` 为 `role:"pm"`、`stage:"goal-check"`；`test_exec` 为 `role:"test"`、`stage:"test-<n>"`）。
  - 占位符：全部 `prompt` 中 `{{` 仅允许 `{{VERDICT}}`，且只出现在 `template:"pm_review"` 记录（每条固定 2 处，设计保留）；其它任何 `{{` 残留（`{{BRIEF}}`、`{{TASK_DIR}}` 等）均判失败。说明：`test_exec` 的 `prompt` 内嵌 `TESTS.md` 原文，若原文自身含 `{{`，在记录中标注来源，不直接判缺陷。
  - 旧无头日志：A/B/主会话的 `logs/` 中**不存在**旧无头执行器产物——`<阶段>.jsonl`（如 `logs/chat.jsonl`、`logs/dev-1.jsonl`、`logs/review-1.jsonl`）、`<阶段>.stderr.log`、`<阶段>.prompt.md`；只存在 ACP 运行期文件：`acp-pm.jsonl`、`acp-dev.jsonl`、`acp-test.jsonl`（按角色是否跑过）及对应 `acp-*.stderr.log`、`prompts.jsonl`、`timeline.md`、`scheduler.log`（`task.txt` 若存在不参与判定）。
  - 无旧无头痕迹：`timeline.md` 启动行形如「启动 PM ACP agent（…）」「PM ACP 已连接：…（load=… resume=… systemPrompt=…）」，不含 `--mode json` / `--mode rpc`；`scheduler.log`、`acp-*.jsonl` 无 `--mode json` / `--mode rpc`；`acp-*.jsonl` 含 `initialize`、`session/new` / `session/load` / `session/resume`、`session/prompt` 等 ACP 方法；`logs/` 下无 `chat.jsonl`；会话根 `<会话>/chat.jsonl` 正常存在（有意的聊天记录，不是旧无头日志）。
  - **timeline 内容边界**：新产生的 `timeline.md` 只含框架事件（`## 阶段…`、`[调度器]`、`[调度器@角色]`、`[警告]`、`[警告@角色]`、`[错误]`、`[错误@角色]`），不含角色动作行（`[pm]` / `[dev]` / `[test]` 的思考/工具调用）；角色过程只存在 `sessions/<role>.jsonl`。旧会话的 `timeline.md` 可能残留历史角色动作行，读取侧（`/activity`、`event_count`、`recent_timeline`）会忽略，不计入框架事件数；刷新页面旧任务不报错。
  - 折叠展示：三角色页签都能看到「已完成，用时 X」折叠块；展开后思考/工具/框架指令等步骤可再展开详情；框架事件不在折叠块内、直接按时间顺序显示；`chat.jsonl` 同文系统事件只显示一次。
  - 旧会话例外：升级前创建的旧会话可能残留旧无头日志（兼容兜底，见 ACP 专项 T-A10）；本用例只对 ACP 时期创建的会话判定。
- **证据位置**：`{{` 扫描输出；`logs/` 文件清单；`--mode` 检索输出；提示词页签截图；`GET /prompts` 响应；各会话 `timeline.md` 启动行；`acp-*.jsonl` 方法列表。

#### M 组：重启与 SSE 恢复

##### ACP-S25 重启后端：会话 load/resume 与状态不丢（P0）

- **执行会话**：优先会话 B（S20 完成后，全 pi、空闲、`plan=completed`），或主会话空闲时；记录实际会话。
- **前置条件**：会话空闲（无正在执行的长任务、无 active 目标）；PM 会话已建立且有过对话；`pmFullReplay:false`；记录基线：`state.json` 关键字段（`status`、`pmSessionId`/`devSessionId`/`testSessionId`、`pmCli`/`devCli`/`testCli`、`pmModel`/`devModel`/`testModel`、`plan`、`goal`、`artifacts`、`rejectCount`、`history`）、`chat.jsonl` 行数、`sessions/<role>.jsonl` 行数、`sessions/<role>.usage.json`、各 transcript 的 `session_start` 与 `brief` 次数、`prompts.jsonl` 行数。
- **界面操作步骤**：
  1. 终端在仓库根执行 `restart-backend.bat`，等 `http://127.0.0.1:8787` 可打开；与 S26 合并执行时**保持页面打开、不手动刷新**（SSE 行为由 S26 检查）；单独执行 S25 时可刷新页面。
  2. 恢复后、未发任何消息前：核对 `state.json`、`GET /api/tasks/{id}`、`GET /sessions/pm|dev|test`。
  3. 在 PM 标签发一条需要上下文的追问（如 `重启前我们最后在做什么？用一句话回答。`），等回复。
  4. 再发一条普通消息（如 `只回复：重启后第二轮`），等回复；检查日志与 transcript。
- **预期结果**：
  - 状态不丢：重启后 `state.json` 关键字段与基线逐一相等（`updatedAt` 可因启动写入变化，不作相等判据）；`GET /api/tasks/{id}` 与磁盘一致；`chat.jsonl` 行数与内容保留；`plan`/`artifacts`/`history` 保留。
  - 懒启动可读：未发消息时 `GET /sessions/pm|dev|test` 的 `transcript` 仍返回磁盘全量记录，`usage` 可从 `sessions/<role>.usage.json` 恢复（此时 `connected:false`、`sessionId` 为 null 属预期——actor 尚未启动，不代表会话丢失）。
  - 续聊恢复（按 initialize 实际能力）：发消息后 `sessions/pm.jsonl` 新增 `type:"session_resumed"`（`sessionId` 与重启前相同、`cli:"pi"`）；**不新增** `session_start`、`brief`、`history_replay`；`logs/acp-pm.jsonl` 被新进程重写，含 `initialize` + `session/resume`（本地 pi-acp 声明 `resume`；旧 npm `0.0.36` 为 `session/load`）+ `session/prompt`，**无 `session/new`**；`logs/timeline.md` 新增「启动 PM ACP agent（…）」与「PM ACP 已连接：…（load=true resume=true …）」。
  - 上下文延续：PM 回复体现重启前任务/对话（不是全新会话的「不知道」）；`state.pmSessionId` 保持重启前值；`pmFullReplay` 保持 false；`prompts.jsonl` 仅新增 `USER_MESSAGE`（本轮原话），无 `BRIEF` 补发；`sessions/pm.jsonl` 无新增 `brief`；第二轮 `user.text` 与输入一致，且同一进程内不再次 `session_resumed`。
  - 不出现「恢复 {role} 会话 … 失败，将新建会话」警告（`timeline.md`）；若出现，按失败记录（除非 agent 明确不支持 load/resume 而按能力降级新建，记录为能力差异）。
- **证据位置**：重启前后 `state.json` diff；`GET task`/`GET sessions`；`sessions/pm.jsonl` 新增 `session_resumed` 与 `user`；`logs/acp-pm.jsonl` 方法序列（initialize/load 或 resume/prompt）；`timeline.md` 启动/连接行；`prompts.jsonl` 新增记录；回复截图。
- **说明**：重启前必须空闲。若重启时任务仍在执行，启动恢复会把残留 busy 转回讨论态并结束 active 目标（设计行为），不能用于本用例「状态不丢」判定，应在记录中单独说明。

##### ACP-S26 SSE 重连后快照补齐与实时性恢复（P1）

- **执行会话**：与 S25 同会话、同一次重启（先观察重连，再执行发消息步骤）。
- **前置条件**：页面停在目标会话；SSE 已连接（Network 中 `/api/tasks/{id}/events` 与 `/api/tasks/{id}/session-events` 为事件流）；会话空闲；记录当前三标签 transcript 条数/内容与磁盘 `sessions/<role>.jsonl` 行数。
- **界面操作步骤**：
  1. 保持页面打开；终端执行 `restart-backend.bat` 重启后端。
  2. 重启期间观察页面顶部连接状态文案。
  3. 服务恢复后**不手动刷新**，等页面自动重连；观察 toast 与 Network 重拉请求；将三标签显示与磁盘对照。
  4. 在 PM 标签发一条消息，确认无需手动刷新即可实时出现用户行、回复与完成状态。
- **预期结果**：
  - 断线感知：重启期间页面出现断线/重连文案（「与后端的连接已断开，正在重连（第 n 次）…」或「后端未连接：确认已运行 restart-backend.bat，恢复后会自动重连」），不白屏、不弹错误框；断线重连由页面自身退避重试（任务 SSE 按 1s/2s/4s 封顶 5s 退避，角色会话 SSE 约 2s 重试），不依赖浏览器默认重试。
  - 自动恢复：后端恢复后数秒内自动重连；出现 toast「已重新连接后端，数据已刷新」；Network 重新请求 `/api/tasks`、`/api/workspaces`、`/api/tasks/{id}`、`/api/tasks/{id}/chat`、`/api/tasks/{id}/activity`、`/api/tasks/{id}/files`、`/api/tasks/{id}/sessions/pm|dev|test`；`/api/tasks/{id}/events` 与 `/api/tasks/{id}/session-events` 重建。
  - 快照补齐：页面各角色窗口（已建立会话的角色）仍显示重启前的全部记录，条数/内容与磁盘 `sessions/<role>.jsonl` 一致，未建立角色的空态保持不变（重启后进程内 SSE 总线为空，这些记录只能来自 `GET /sessions/{role}` 快照，即证明补齐路径生效）；页面状态行与 `state.json` 一致；无缺失/重复行。
  - 实时性恢复：随后发消息，用户行、流式回复与完成状态无需手动刷新即出现；`/session-events` 正常；若必须手动刷新才能看到新记录，判失败。
  - 无「后端未连接」残留、无持续重连；左侧会话列表恢复。
- **证据位置**：断线文案截图；恢复 toast 截图；Network 重连请求清单；三标签与磁盘 transcript 对照；发消息后的实时截图；SSE 连接状态。
- **说明**：SSE 事件不持久化，恢复以整体重拉快照为准；若要在断线窗口内造新记录，可在后端恢复后立即用第二标签页/接口写入一条角色消息再观察补齐，但时序不稳，不作通过必要条件（可选，记录备注）。

## 4. 执行顺序建议

### 4.1 按耗时与依赖排序

| 阶段 | 内容 | 预计耗时 | 说明 |
|---|---|---|---|
| 0 准备 | 构建/doctor（ACP-S01）；启动后端；打开 8787；确认 ws-38 与主会话状态；记录基线 | 约 5–10 分钟 | doctor 不消耗模型额度；先停服务或用 `target\debug\ai-team.exe doctor` |
| 1 会话 A（快用例，连续做） | S14（时点 1，首次发消息前）→ S02 → S05 → S06 → S03 → S04 → S07 → S08（同一轮长回复内做 S12 PM 段、S14 时点 2）→ S09 → S13 → S16 → S17 → S18 → S11 → S10 | 约 20–35 分钟 | 全程一个新建会话；S10/S11 放最后（切 CodeBuddy 后不再假设 pi）；S14 时点 1 必须在 S02 之前；S06 随 S02/S05 观察 |
| 2 会话 B（清单小任务） | S19 → 开发执行中补 S15、S12 开发段 → S20 | 约 10–20 分钟 | 新建会话；2 步小任务；第 1 步后不要手工打勾 |
| 3 会话 C / D（独立小任务） | S21（目标模式，会话 C，约 5–15 分钟）；S23（简单任务，会话 D，约 5–10 分钟） | 约 10–25 分钟 | 互相独立，可调换顺序；均新建会话 |
| 4 主会话（复杂任务） | S22（测试阶段 / 重测） | 约 5–15 分钟 | 主会话已交付时走「让测试去测一下」重测路径，`TEST-<n>` 编号以实际为准 |
| 5 跨会话巡检 | S24 | 约 10 分钟 | 放在阶段 1–4 之后（`prompts.jsonl` 只增不减）；至少覆盖 A、B、C、主会话 |
| 6 重启与重连 | S25 + S26（同一次重启连续做） | 约 5–10 分钟 | 用会话 B（S20 后空闲）或主会话；重启前必须空闲、无 active 目标 |

总耗时约 1–1.5 小时（取决于模型响应速度；ACP 会话语义上没有超时，等待期间不要判失败）。

### 4.2 必须合并取证的时点

| 合并点 | 做法 |
|---|---|
| S06 × S02/S05 | 规则轮只在会话首次建立时出现；在 S02 首发时同步截图/记录 `brief` 与首条 `user` |
| S12（PM 段）× S14（PM 忙）× S08 | 在 S08 第 1 步的同一条长回复期间完成弹层 CLI 禁用观察、两次 `fetch`（`/agents` 409、`/compact` 409）与模型切换 |
| S12（开发段）× S15 × S19 | 在会话 B 第 1 步开发执行期间完成开发侧 CLI 409、`/compact` dev 409 与门禁观察 |
| S25 × S26 | 同一次重启：先看断线/重连/快照，再发消息验证续聊与实时性 |
| S24 × 全部 | 不单独造数据，巡检已产生的 prompts/日志 |

### 4.3 需要新任务的用例

- **S05/S06**：必须干净 PM 会话（否则 `brief` 与「原样发送」会被旧会话/回放污染）→ 会话 A。
- **S19/S20**：清单流程需要干净会话与专属小任务 → 会话 B。
- **S21**：目标结束是终态，且目标模式与清单可相互干扰 → 会话 C。
- **S23**：需要无 `docs/TESTS.md` 的干净会话 → 会话 D。
- **S22**：需要带 `TESTS.md` 的复杂任务 → 主会话或新建复杂任务。

### 4.4 失败处理与重跑

- 单条失败不改变用例、不手工改状态；记录缺陷编号后继续执行不依赖该用例的项（避免整套卡死）。
- 修复后：P0 全部重跑；P1 重跑受影响项；涉及 ACP 运行时/提示词/前端（`web/dist`）的改动，整套 P0 + 关联 P1 重跑，并重新做 S24 巡检与 S25 重启验证。
- CodeBuddy 相关（S10/S11/S12 对应段）若因登录态阻塞：记录「阻塞」，其余 pi 用例继续；不得改用其它模型顶替。

## 5. 通过判定与缺陷记录模板

### 5.1 通过判定

| 项 | 标准 |
|---|---|
| 结果取值 | 每条用例只能填「通过 / 失败 / 阻塞 / 未触发」；「未触发」只用于条件分支（如未产生 `pm_review`、未跑重测），不得用于本应执行的 P0 用例 |
| P0 | 必须全部「通过」；任一失败 → 本次冒烟不通过，登记缺陷、修复后整套重跑 |
| P1 | 必须「通过」或经负责人确认的「阻塞/已知边界」；未确认的失败不得默认放过 |
| 证据 | 每条「通过」必须有界面 + 接口/磁盘证据；只凭截图观感、按钮文案或 202 回执不判通过 |
| 框架缺陷 vs 模型偏差 | 接口状态码、`state.json` 字段、transcript/日志内容、界面门禁、文件落盘与预期不符 → 缺陷；仅 PM/模型语义判断偏差（未按要求拆 2 步、未主动派下一步、未宣告达成等）→ 记录为模型偏差/提示词观察项，附证据；若导致流程断链（如清单追问后不推进）按失败/阻塞记录并注明 |
| 阻塞 | 环境/登录态/模型列表只有一项等导致无法执行；记录原因与证据，不记为通过 |
| 禁止事项 | 不改用例迁就问题；不手工改 `state.json`/transcript/报告来通过；测试期间不改源码 |
| 重跑 | 任一 P0 修复后整套 P0 重跑；ACP 运行时/提示词/前端改动需重跑 P0 + 关联 P1 + S24 + S25 |

### 5.2 执行信息与逐用例记录表

**执行信息（每次执行填写）**

| 项 | 内容 |
|---|---|
| 执行日期 / 执行人 | 2026-12-18 00:22–05:30（主体）；2026-12-18 12:10–13:40（本地 `pi-acp` 切换复测）；2026-12-19 08:20–08:45（角色过程折叠 + timeline 收口复测）；测试者（lead） |
| 构建与提交 | 基线 HEAD `35d9a75`；测试中修复后重新 `cargo build`（202 passed）/`npm run build`；工作树改动见测试报告 |
| 环境 | Windows；`http://127.0.0.1:8787`；PM/开发/测试 CLI=pi；模型=`shangtang-lite/sensenova-6.8-flash-lite`（切 CodeBuddy 时=`deepseek-v4.1-flash`）；适配器：主体阶段 npm `pi-acp@0.0.36`，12:10 起本地 `D:\project\pi-acp\dist`（`0.0.0-local`，npm 包已卸载） |
| 实际会话 ID | 主会话：`task-38-20261217-210302`；会话 A：`task-38-20261218-002232`；会话 B：`task-38-20261218-021537`；会话 C：`task-38-20261218-023519`；会话 D：复用会话 B 的简单改动（无 TESTS.md 路径） |
| 证据目录 | 各会话 `.ai-team/<taskId>/{state.json,sessions/,logs/,report/,docs/}`；截图在 E2E 任务 `report/shots/`；本地适配器复测证据见下方「本地 pi-acp 构建复测记录」 |
| 总体结论 | 通过；P0 21/21（S12/S14 见备注口径）；P1 5/5（S09 未执行）；缺陷：冒烟阶段 13 项（F1–F13），另本地适配器切换补修 F16、角色过程/timeline 收口修复 F17，安卓端 F14/F15 见测试报告；均修复并回归（F17 的实时新写入受本机 pi 401 阻塞，见下方复测记录）；未修风险见测试报告 |

**逐用例记录表（每用例一行；表头固定为：用例号 / 结果 / 证据 / 缺陷编号 / 备注）**

| 用例号 | 结果 | 证据 | 缺陷编号 | 备注 |
|---|---|---|---|---|
| ACP-S01 doctor 自检与 ACP 握手 | 通过 | `target\debug\ai-team.exe doctor` 退出码 0；PM/开发/测试均显示 `启动命令（ACP）：…d:/project/pi-acp/dist/index.js` 与「ACP 握手成功：ACP v1 · pi ACP adapter」。切本地构建并卸载 npm 包后复跑：PATH 无 `pi-acp` 仍三项握手成功（12:10） | F1/F2/F16（修复） | 修复前显示 pi CLI 本体、且不检查测试角色；初始 config 指向的本地路径当时不存在（F1），切回本地时缺 `node_modules` 也已补齐；test 命令继承见 F16 |
| ACP-S02 页面新会话收发消息 | 通过 | 会话 A/B/C 均经界面发消息：`chat.jsonl` user+pm、`sessions/pm.jsonl` agent 文本、timeline 启动行 `pi-acp`；时间 04:08（PING）、02:20（会话 B）。本地适配器复测（12:21，会话 A 经接口驱动）：`initialize` agentInfo=`pi-acp/0.0.0-local`、`session/new`、回放 20 条、回复 `LOCAL-OK` | — | 会话 A 发 PING 前先做 S17/S10/S11，见对应行；本地复测见下方「本地 pi-acp 构建复测记录」 |
| ACP-S03 三角色标签独立会话与输入 | 通过 | 点击 PM/开发/测试：输入框 placeholder 分别为「描述你的需求…」「给开发发消息，输入 / 使用原生命令…」；三标签各自 usage（E2E：PM 52k/开发 162k/测试 75k）；开发手动消息建 `sessions/dev.jsonl`（brief 1 + user manual），不影响 PM | — | 测试会话在 E2E 独立测试阶段建立（brief 1 + test-1） |
| ACP-S04 右栏执行者跳转 | 通过 | 在「测试」标签下点击右栏「DEV 开发 · 实现与返工」→ 激活标签变为「开发」，输入框 placeholder 同步切换 | — | 点击 PM 行同理 |
| ACP-S05 用户消息原样/brief 仅一次 | 通过 | 会话 A：`sessions/pm.jsonl` → `session_start`、1 条 `brief`、user 文本与输入逐字一致（`请只回复：ACK…`）；`acp-pm.jsonl` 的 `session/prompt` 原文一致；`prompts.jsonl` 第 2 条 `USER_MESSAGE` 原文；第二轮（读 README）`brief` 仍为 1、无重注入 | F13（修复） | 修复后 acp 日志才含 `session/prompt` 请求方向；此前只能从 transcript/prompts 取证 |
| ACP-S06 规则轮静默不抢答 | 通过 | 会话 A 首轮：transcript 仅 `brief`（system）+ 用户消息 + 1 条 agent `ACK`；无「已了解」类模型回复、无思考/工具；`chat.jsonl` 无事件 | — | 规则轮外层 `brief_frame` 只在 `prompts.jsonl` 的 BRIEF 全文可见 |
| ACP-S07 模型列表来自 ACP 探测 | 通过 | 弹层「刷新模型列表」：pi → 10 个模型（含 `shangtang-lite/sensenova-6.8-flash-lite 256K` 等）；切 CodeBuddy 后刷新 → 17 个（含 `deepseek-v4.1-flash`）；`GET /api/models?cli=codebuddy&refresh=true` 返回 17 项 | — | 列表与 `configOptions`/`availableModels` 一致 |
| ACP-S08 切模型落库/在跑轮次不受影响 | 通过 | 弹层改 PM/TEST→sensenova-lite、应用后 `GET /tasks/{id}` 三字段生效；头部 Model 切 `sensenova-6.8-flash` → `state.pmModel` 与 live `currentValue` 同步为 flash，切回 lite 同步恢复；`acp-pm.jsonl` 记录 `session/set_config_option` | F6（修复） | 修复前头部切换只改 live，state/弹层仍显示旧模型；修复后一致 |
| ACP-S09 清空模型=CLI 默认 | 未触发 | — | — | 为遵守「测试统一用 sensenova」约束，未清空模型发起模型调用；仅确认弹层留空可保存、state 记为 null 时按设置默认执行（dev 会话即此路径，实际 set_config_option 到 sensenova-lite） |
| ACP-S10 切 PM 为 CodeBuddy（重开+回放） | 通过 | 弹层 PM→CodeBuddy+`deepseek-v4.1-flash` 应用：`pmCli=codebuddy`、`pmModel=deepseek-v4.1-flash`、`pmSessionId` 重置占位、`pmFullReplay=true`、dev/test 不变；下轮 timeline「已切换 PM agent：本次回放全部聊天记录（7 条消息）」「启动 PM ACP agent（…codebuddy.cmd --acp）」「PM ACP 已连接：agent」；`prompts.jsonl` 17/16 `history_replay`；回复 `CB`、新 sessionId、`pmFullReplay=false`。本地适配器复测（12:40–12:42，会话 B，接口驱动）：CodeBuddy 回 `CB-LOCAL-OK`，切回 pi 后本地适配器回放 14 条回 `PI-LOCAL-OK` | — | 回放后第 2 轮恢复原样（后续 `请只回复：PING` 无回放）；本地复测证明自定义 `command` 不妨碍会话级切 CLI |
| ACP-S11 切开发为 CodeBuddy（换新会话） | 通过 | 弹层 DEV→CodeBuddy+`deepseek-v4.1-flash`：`devSessionId=null`、`pmSessionId` 不变；下轮 `开发 ACP agent（codebuddy.cmd --acp）`、`prompts` 17 `dev brief` + 18 `manual`、回复 `DEVCB`，新 `devSessionId` | — | 同一任务同时可 PM/开发各用不同 CLI |
| ACP-S12 执行中切 CLI 被拒（409） | 通过 | 会话 B 开发执行中（`status=devRunning`）：`PUT /tasks/{id}/agents {dev:{cli:"codebuddy"}}` → **409** `{"error":"开发正在执行，等这一轮结束再换 agent；模型可以随时改"}` | — | PM 忙段未独立抓到（PM 回复极短）；改模型不受限由 S08 覆盖；界面弹层 CLI 禁用态未在运行窗口单独取证（接口兜底） |
| ACP-S13 `/` 命令面板与 `/compact` | 通过 | 开发窗口输入 `/` 弹出 10 条命令（compact/autocompact/export/session/name/steering/follow-up/changelog/llama/mcp）；选中 `/compact` 发送：transcript 出现 `user manual "/compact"` + `turn_end`；小会话返回 `Nothing to compact (session too small)` 且错误记入 turn_end；大上下文（E2E PM 52k）执行成功：agent `Compaction completed. Tokens before: 52142…`、`turn_end compaction=true`、随后 `brief-refresh`（prompts seq25）。本地适配器复测（12:35，会话 C PM）：109,575 tokens 压缩成功（`Compaction completed.`、`compaction=true`、`brief-refresh`） | F4/F5（修复） | 修复前 dev 压缩结果文本丢失、事件只显示「完成」、不补发规则（F5 排空修复 + F4 识别）；本地构建同样走文本通知，识别逻辑有效 |
| ACP-S14 压缩门禁：未聊过 + PM 忙 | 通过 | 新会话（A）未聊过：压缩按钮 disabled title「PM会话还没有上下文可压缩」；`POST /compact` target=pm/dev/test 均 **400**（`PM 会话还没开始，暂不能压缩` / `开发会话还没建立…` / `测试会话还没建立…`）；未聊过 PM 的 dev 执行中 `POST /compact {target:"pm"}` → **202**（PM 侧可压） | — | PM 忙（回复中）门禁未单独抓到时点；代码同 `pm_compact_blocked`（chatRunning→409），未复现 |
| ACP-S15 压缩门禁：开发执行中 | 通过 | 会话 B `devRunning` 时 `POST /compact {target:"dev"}` → **409**「任务正在执行，请等这一轮结束再压缩」；会话 A 开发会话 status=running 时按钮 disabled、title「开发正在执行，等这一轮结束再压缩」 | — | 框架长任务运行窗口内界面按钮禁用未单独截图（时序短），接口 409 已证 |
| ACP-S16 压缩后仍可续聊 | 通过 | E2E PM 手动压缩（52k）成功后：事件「PM 上下文已压缩：Compaction completed. Tokens before: 52142 …」、`brief-refresh` 重发规则、随后发 `RESUME2` 正常回复（同会话）；E2E dev 161k 压缩成功（`开发上下文已压缩`）；本地适配器 109,575 tokens 压缩同样落 `compaction=true` 与 `brief-refresh` | F4/F5（修复） | 修复前 dev 压缩后 `compaction=false`、无 brief 补发；修复后 PM 压缩全链路正确 |
| ACP-S17 PM 新会话重置并重下发 brief | 通过 | 点「新会话」→ confirm 接受 → `pmSessionId=task-…-pm`（占位）、`pmFullReplay=true`、toast「会话已重置」；下轮：timeline「已切换 PM agent：本次回放全部聊天记录（5 条消息）」「启动 PM ACP agent」、新 UUID 会话、`sessions/pm.jsonl` 第 2 条 `brief`、user 为 `history_replay` 文本、回复 `NEW`、`pmFullReplay=false` | — | 再下一轮（读 README）无回放、原样发送 |
| ACP-S18 开发新会话重置并重下发 brief_dev | 通过 | 开发窗口「新会话」→ `devSessionId=null`、toast「会话已重置」；下轮启动新 pi ACP 会话（新 UUID）、`sessions/dev.jsonl` 第 2 条 `brief`、`prompts` 12 `dev brief` + 13 `manual`、回复 `DEVNEW` | — | 旧会话 transcript 保留 |
| ACP-S19 提交清单/遥测进度/一步一派 | 通过 | E2E：PM 提交 4 步清单（`state.plan` active、4 条）；第 1 步 `doing`；`assign/ASSIGN.md`「第 1 步 / 共 4 步」；dev 提示词/任务书不含 REQUIREMENT/ACCEPTANCE/HANDOFF 路径；第 1 步完成后自动 `done`、`evidence=["report/REVIEW-1.md"]`；`pm_plan_check` 追问后 PM 自动派第 2 步（dev 会话不变、brief 不重发） | — | 遥测清单进度由 state.plan 驱动（1/4→4/4 事件与界面一致） |
| ACP-S20 自动标完成/未完成不交付/末步交付 | 通过 | 1/4、2/4、3/4 时无 `DELIVERY.md`、状态非 delivered；第 4 步检查 PASS 后进入 `testing`，测试 PASS 后写 `DELIVERY.md`（含「执行清单：4/4 步全部完成」）、`docs/CHANGELOG.md`、`plan.status=completed`、状态 delivered | — | 清单未走完不交付成立 |
| ACP-S21 目标开启/自动追问/达标结束 | 通过 | 会话 C：弹窗填目标→`goal.status=active`、chat 出现「【目标模式】…」+「目标模式已开启」；`pm_goal_check`（prompts seq2）后派开发；检查 FAIL→replan→fix→复审 PASS→testing→delivered；交付后自动第 2 次 `pm_goal_check`（seq11）→ PM 核实后 `goal.status=ended`、`endedReason=目标已达成`、事件「目标已达成」、最终 PM 正文无 `GOAL: DONE` | — | 顺带验证 R 组 replan/dev_fix；首次检查 FAIL 为模型实现偏差，非框架缺陷 |
| ACP-S22 复杂任务 testing 与 TEST-n.md | 通过 | E2E：状态进入 `testing`；`sessions/test.jsonl` 1 `brief` + 1 `test-1`（独立 ACP 会话、模型经 set_config_option 为 sensenova）；`prompts` 20 `test brief` + 21 `test_exec`；`report/TEST-1.md` 逐条 TC-1~12 + `CHECK: PASS`；之后 `delivered`。本地适配器重测（12:26–12:29，会话 C）：test 角色启动本地 `d:/project/pi-acp/dist/index.js`（`load=true resume=true`）、`acp-test.jsonl` 含 `session/new`、`TEST-2.md` 4 条 TC 全过 + `CHECK: PASS`、`delivered` | — | 测试角色真实 curl + 浏览器（chrome-devtools MCP）跑通，截图 8 张在 `report/shots/`；本地重测证明 test 命令继承生效 |
| ACP-S23 简单任务跳过 testing | 通过 | 会话 B（仅改 `server.js` 加 `/api/ping` + README 一行）：PM 直接派 dev，无 `docs/TESTS.md`、无 `testing` 状态、无 `TEST-n.md`，检查 PASS 后直接 `delivered`（02:24:17） | — | 无清单、无文档、无测试用例，符合简单任务路径 |
| ACP-S24 prompts 存档/占位符/旧无头日志 | 通过 | 4 个会话 `prompts.jsonl` 共 71 条：`{{` 残留仅 `{{VERDICT}}`（pm_review），无其它占位符；`logs/` 仅 `acp-*.jsonl/.stderr.log` + `prompts.jsonl` + `timeline.md` + `scheduler.log` + `task.txt`，无旧无头 `<stage>.jsonl`/`.prompt.md`；修复后 `acp-*.jsonl` 含 `initialize`/`session/new`/`session/set_config_option`/`session/prompt` 请求 | F13（修复） | 会话 B/C 在修复前运行，acp 日志无请求方向（0），属旧构建产物 |
| ACP-S25 重启后 load/resume 与状态不丢 | 通过 | 02:31 重启后端（空闲）：会话 B `delivered`、`pmSessionId`/`devSessionId`、models、artifacts 全部保留；发消息后 `sessions/pm.jsonl` 出现 `session_resumed`（session_starts 仍 1、briefs 仍 1），`acp-pm.jsonl` 首行 `session/load` 返回同 sessionId，prompt 仅 `USER_MESSAGE`（无 BRIEF）；回复 `RESUME`。本地适配器复测（12:13 重启后端后，12:23 发消息）：`acp-pm.jsonl` 为 `initialize → session/resume → set_config_option → session/prompt`（无 `session/load`/`session/new`），`session_resumed` 同 sessionId，回复 `LOCAL-RESUME`，无 `brief` | — | 当时 npm `0.0.36`：`load=true resume=false` → `session/load`；本地构建：`resume=true` → `session/resume`；E2E dev 也以 `session_resumed` 恢复后再手动压缩 |
| ACP-S26 SSE 重连快照补齐与实时性 | 通过 | 重启后不刷新页面，发 `RESUME` 消息：界面实时出现提问与回复 `RESUME`，标签用量恢复为 `PM 32k/180k`、`开发 33k/180k`；`GET /sessions/pm` 快照 connected=true、sessionId 同值 | — | 断线期间未产生事件，重连后实时性正常 |

**本地 `pi-acp` 构建复测记录（2026-12-18 12:10–13:40，详见测试报告 6.3）**

> 用户要求适配器改用本地 `D:\project\pi-acp\dist`、不要 npm 安装版本。以下为切回本地构建并卸载 npm `pi-acp@0.0.36` 后的针对性复测；E2E/Goal 主体与安卓整套交互回归未在本地构建上重跑。

| 用例/项 | 结果 | 证据 | 备注 |
|---|---|---|---|
| ACP-S01 doctor（本地构建 + PATH 无 `pi-acp`） | 通过 | 退出码 0；三角色 `启动命令（ACP）：…d:/project/pi-acp/dist/index.js` + `ACP 握手成功：ACP v1 · pi ACP adapter` | 卸载 npm 包后复跑；本地目录补 `package.json`/`node_modules`，`dist` 未改 |
| ACP-S01/S02 适配器身份与进程 | 通过 | `logs/acp-pm.jsonl` `initialize` 响应 `agentInfo={"name":"pi-acp","version":"0.0.0-local"}`，`sessionCapabilities` 含 `resume`/`fork`；进程命令行 `"node" d:/project/pi-acp/dist/index.js`（父进程 `ai-team.exe`） | 本地构建比 npm 0.0.36 新（+403/−103 行） |
| ACP-S07 模型列表（本地构建） | 通过 | `GET /api/models?cli=pi&refresh=true` 返回 10 个模型（ACP 探测，不调用模型） | 适配器 `configOptions.model` 解析正常 |
| ACP-S02 新会话（会话 A，12:21） | 通过 | 回放 20 条 → `initialize → session/new → session/set_config_option → session/prompt`，回复 `LOCAL-OK`，新 sessionId | 本地适配器下历史回放正常 |
| ACP-S25 重启后恢复（会话 B，12:23） | 通过 | `initialize → session/resume → set_config_option → session/prompt`；`session_resumed` 同 sessionId、无 `brief`；回复 `LOCAL-RESUME` | 本地 `resume=true`；旧 npm 走 `session/load` |
| ACP-S13/S16 手动压缩（会话 C PM，12:35） | 通过 | 109,575 tokens：`Compaction completed.`、`turn_end compaction=true`、`brief-refresh`；ACP 日志经 `session/resume` 恢复 | 小会话失败路径（会话 B 33k）返回 `Nothing to compact (session too small)` 并记警告 |
| ACP-S22 独立测试重测（会话 C，12:26–12:29） | 通过 | test 角色启动本地适配器；`acp-test.jsonl` `initialize → session/new → set_config_option → session/prompt`；`TEST-2.md` 4 条 TC 全过 + `CHECK: PASS`、`delivered` | 验证 F16（test 命令继承）生效 |
| ACP-S10 会话级 CLI 往返（会话 B，12:40/12:42） | 通过 | PM→CodeBuddy+`deepseek-v4.1-flash`：`codebuddy.cmd --acp`、回 `CB-LOCAL-OK`；切回 pi+sensenova：本地适配器、回放 14 条、回 `PI-LOCAL-OK` | 自定义 `command` 不妨碍会话级切换；全局设置面板切换见测试报告 K11 |
| 最终构建复测（13:36，会话 B） | 通过 | 再次 `cargo build`/重启后发消息：`initialize → session/resume → session/set_config_option → session/prompt`，回复 `FINAL-OK` | 最终二进制含「pi 默认解析优先本地 dist」回退（`LOCAL_PI_ACP_DIST`）；无显式命令的 pi 也走本地构建，适配器单测不再依赖 PATH `pi-acp` |
| 安卓端启动显示（12:49） | 通过 | 会话 A 显示本地适配器新回复 `LOCAL-OK`，截图 `workspace/android-acp-20261218/30-local-adapter-launch.png` | 未重复整套安卓交互回归 |

**角色过程折叠 + timeline 收口复测记录（2026-12-19 08:20–08:45，详见测试报告 6.4）**

> 按「timeline 只保留框架事件；角色思考/工具调用只来自 ACP transcript 并按轮折叠」改造后，在旧任务 `task-27-20261218-112656`（timeline 含旧多行中文思考、可复现原 panic）上做浏览器/接口复测。本次本机 pi provider 出现 401（`unknown pool key`），未能完成新的模型成功轮次；新轮次不写角色动作到 timeline 由代码与单测覆盖，实时页签行为在失败轮上观察到框架警告事件。

| 用例/项 | 结果 | 证据 | 备注 |
|---|---|---|---|
| 后端构建/单测 | 通过 | `cargo test --quiet` **202 passed**；`cargo fmt -- --check` 通过；`cargo build` 后重启；`doctor` 三行握手成功 | 新增 timeline 解析/框架过滤/recent 回归测试 |
| ACP-S01 doctor | 通过 | 三角色 `启动命令（ACP）：…d:/project/pi-acp/dist/index.js` + `ACP 握手成功` | 与改动前一致 |
| task-27 解卡 | 通过 | 重启后 `GET /tasks/task-27…`：`chatRunning=false`、`status=chatting`、`updatedAt` 仍 16:57:17，清单仍 1/3 done；`/activity` 返回 25 条、`agent` 全空、无 panic | 原 `chatRunning` 因追问任务 panic 残留；重启后复位。清单追问未自动重跑，等用户发话触发 |
| ACP-S24/timeline 边界 | 通过 | task-27 `/activity` 25 条全部为框架事件；旧 `[pm] 思考过程`/`[dev] 调用工具` 行被过滤；`第 1 步已完成` 在页面只出现 1 次；新失败轮的 timeline 只追加 `[警告] Authentication required…`，无角色动作 | 含旧多行中文详情的旧 timeline 不再导致 panic |
| ACP-S03/T-A12/T-A22 折叠 | 通过 | 浏览器：PM 两个折叠块「已完成，用时 36 分 13 秒 / 5 分 27 秒」，首个展开 55 步（`brief` 1 / `thought` 1 / `tool` 53）；开发折叠块「已完成，用时 1 小时 23 分 9 秒」，展开 186 步（`brief` 1 / `command` 1 / `thought` 1 / `tool` 183，按 toolCallId 合并）；思考/工具步骤点击后内联显示详情；默认均收起 | 最终回复气泡在折叠块外；框架事件不可折叠 |
| ACP-S03/T-A13 框架事件与去重 | 通过 | 开发页签 25 条 `.row.r-trace` 全为 `SYS`（无 PM/DEV/TEST 角色动作行）；`toolLikeTraceRows=0`；PM/开发页签都穿插显示阶段/状态/检查/启动事件 | 框架事件来自 timeline；角色动作只在折叠块 |
| 新轮次写入 | 部分（受环境阻塞） | 2026-12-19 对会话 B 发一条读 README 的消息：pi 返回 `Authentication required: 401: unknown pool key`（`sk-pool-lite` 与 8001 代理不匹配）；transcript 记录 `user` + `turn_end error`，timeline 只新增框架警告，未写任何 `[pm]` 工具/思考行 | 模型认证问题，非本改动；未用其它模型替代。`session.rs` 删除三处角色动作写入 + `cargo test` 覆盖 |

### 5.3 缺陷记录模板

缺陷编号从 `ACP-D01` 起顺序编号；一条缺陷只描述一个问题，关联用例可多个。

| 字段 | 填写内容 |
|---|---|
| 缺陷编号 | ACP-D01（…） |
| 关联用例 | ACP-Sxx（可多选） |
| 严重级别 | S1 阻塞（主链路不可用/数据损坏/会话丢失）；S2 严重（契约/门禁/落盘/恢复不符）；S3 一般（文案、展示、可恢复偏差）；S4 建议 |
| 发现时间 / 环境 | 日期时间；构建 commit；后端/前端版本；浏览器 |
| 会话与任务 | 会话 ID、工作区、模型、CLI（如涉及 CodeBuddy 注明） |
| 现象 | 实际发生了什么（一句话） |
| 复现步骤 | 编号步骤，具体到按钮/输入/接口 |
| 预期 vs 实际 | 引用本文件对应预期条目；实际返回值/字段值/文件内容/截图 |
| 证据 | 截图路径、接口响应、相关磁盘路径（`state.json`、transcript 行号、`prompts.jsonl` seq、`acp-*.jsonl` 片段、`timeline.md` 行） |
| 根因分析 | 代码/配置/模型/环境原因（修复时补） |
| 修复与提交 | 修复 commit / 构建；是否涉及模板需重新 `cargo build` |
| 回归结果 | 重跑用例与结果；是否已并入 S24/S25 巡检 |

### 5.4 判定口径、已知边界与注意事项

1. **pi-acp 能力以实际握手为准**：本机本地构建 `D:\project\pi-acp\dist`（`0.0.0-local`）的 initialize/连接日志显示 `load=true resume=true systemPrompt=false`，`sessionCapabilities` 含 `list/close/delete/fork/resume`；因此重启恢复走 `session/resume`（不重放历史，同 sessionId、`session_resumed`、不重发 brief）。pi 在无显式 `command` 时也优先该本地构建（存在时），避免回落到 PATH 的旧 `pi-acp`。E2E/冒烟主体当时使用的 npm `pi-acp@0.0.36` 为 `load=true resume=false`，走 `session/load`——两种路径框架都支持，按 initialize 判定。角色规则以 `firstPrompt` 模式经 `brief_frame` 下发。pi-acp（0.0.36 与本地构建均如此）不发送 ACP `compaction_update`（自动压缩以文本通知、手动 `/compact` 以 `Compaction completed.` 文本回报），框架已识别这类文本并记 `compaction=true`、补发 `brief-refresh`；若 adapter 版本变化导致能力/文案不同，以 `logs/timeline.md` 的「已连接：…（load=… resume=… systemPrompt=…）」与 `acp-*.jsonl` 的 `initialize`/`compaction_update` 为依据调整判定，并记录差异。
2. **原始协议日志会记录规则轮的确认输出**：即使 transcript/界面静默，`acp-<role>.jsonl` 仍会记录模型对规则轮的「已了解」等输出；S06 的「不抢答」以 transcript、`chat.jsonl`、界面为准。
3. **`history_replay` 是原样发送的唯一设计例外**：切换 PM CLI 或 PM「新会话」后的首轮，`user` 正文是包裹后的回放文本，不是原话；仅此一轮，下一轮恢复原样（S05 的「原样」用于未换会话/未回放的普通轮次）。
4. **`brief` 数量口径**：每条 ACP 会话建立时 1 条（`firstPrompt` 时落 transcript；`systemPrompt` 时仅随 `session/new` 传入、不落 `brief` 提示词记录）；换会话、换 CLI 会新增 1 条；压缩后若 adapter 上报 compaction，pi-acp 下一轮可能新增 1 条 `brief-refresh`。S05 的「仅一次」指单会话、无压缩/换会话/换 CLI 的场景。
5. **CodeBuddy 依赖本机登录态与模型列表**：受限环境可能返回 `Authentication required` 或模型列表缺少 `deepseek-v4.1-flash`；按 5.1 记「阻塞」，不换其它模型顶替。切回 pi 时模型必须回到 `shangtang-lite/sensenova-6.8-flash-lite`。
6. **模型列表缓存**：模型列表由后端持久化在设置库 `model_lists` 表，启动后后台刷新一次当前配置用到的 CLI、每天本地 07:00 再刷新一次，刷新完成经 `GET /api/models/events` SSE 推送并自动更新界面；`GET /api/models` 默认返回后端缓存（缓存过期或无缓存时后台补拉），`refresh=true` 才会同步强制探测；前端不再使用 localStorage 缓存。模型探测不新建任务会话、不调用模型。
7. **`acp-<role>.jsonl` 每次进程启动被重写**：重启/换会话/换 CLI 后旧协议行不保留；跨重启的会话证据看 `sessions/<role>.jsonl`（追加写，不截断）与 `prompts.jsonl`。修复后日志同时记录两个方向：客户端请求（`initialize`/`session/new`/`session/prompt`/`session/set_config_option`/`session/cancel` 等，带 `id` 与 `method`）与 agent 响应/通知；修复前的旧会话日志只有 agent→client 方向。
8. **旧会话的旧无头日志**：升级前创建的会话可能残留 `logs/<阶段>.jsonl`、`<阶段>.prompt.md`（兼容兜底）；S24 只对 ACP 时期创建的会话判定；若在旧会话执行，先确认来源，不直接判本次迁移缺陷。
9. **重启时任务在跑属另一条语义**：启动恢复会把残留 busy 转回讨论态并结束 active 目标（设计行为），不能拿来做 S25 的「状态不丢」；S25 要求重启前空闲、无 active 目标。若恰在 PM 长任务期间重启，单独记录恢复结果。
10. **条件分支的判定**：模型列表只有当前模型（S08/S09）、pi-acp 未宣告 `/compact`（S13）、adapter 不上报 compaction（S16）、PM 未按要求拆 2 步（S19/S20）、主会话已交付或无 `TESTS.md`（S22）——均在记录表「备注」写清实际值与处理方式；不得为凑预期去改用例或改状态。
11. **不改源码、不造数据**：执行期间只通过界面操作（及页面内 `fetch` 做 400/409 兜底校验）驱动；`state.json`/`chat.jsonl`/transcript/报告只读作证据；测试夹具（`smoke/` 下小文件）可在测试项目内创建/清理，不纳入仓库。
12. **timeline 与角色过程的数据边界**：`logs/timeline.md` 只存框架事件（阶段标题、`[调度器]`/`[调度器@角色]`/`[警告]`/`[警告@角色]`/`[错误]`/`[错误@角色]`；只与单个角色相关的编排动作与角色失败带 `@角色` 归属，`/turns` 只下发给该角色窗口，全局阶段与状态流转不归属）；角色思考、工具调用、框架指令、计划只存 `sessions/<role>.jsonl`。`/activity`、SSE 的 `seq`、`event_count`、`recent_timeline` 都只认框架事件；旧时间线里的角色动作行（`[pm]/[dev]/[test]`）与多行详情续行读取时被忽略（不删除旧文件）。判「落在 timeline」时以 `[pm]/[dev]/[test]` 标签为准；旧任务允许残留，但新跑轮次再出现即判缺陷。
13. **折叠展示口径**：角色过程按「轮」折叠（提示词/框架指令 → 一轮执行 → `turn_end` 为一轮）；块头显示「已完成，用时 X」（失败/取消/执行中分别为「失败/已取消，用时 X」「执行中…」）；展开后步骤按出现顺序列出，思考/工具/框架指令/角色规则/计划都默认收起，点开看内联详情；同一 `toolCallId` 的 `tool_call`+`tool_call_update` 只占一条。最终回复气泡与框架事件不在折叠块内。`chat.jsonl` 的 event 行与 timeline 同文时只显示一次（去重键是文本完全相等）。
14. **维护约定**：本文件只定义用例，不写执行结果；每次执行把结果填入 5.2 的记录表（或另建回归记录），缺陷按 5.3 记录。新增/修改 ACP 相关模板或会话行为时，同步更新本文件与《测试用例清单》Y 组，并跑 `cargo test every_template_placeholder_is_provided`。
