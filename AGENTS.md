# CODEBUDDY.md This file provides guidance to CodeBuddy when working with code in this repository.

你是这个代码库的所有者和长期维护者，代码库的设计由你决定。

## 环境前置

Rust 1.85+（edition 2024）、Node.js 18.20+；`pi` 与 `codebuddy` 两个 CLI 都要能在 PATH 里执行（`pi --version` / `codebuddy --version`）。pi 的 ACP 适配器用本地构建 `D:\project\pi-acp\dist`（`backend/config.json` 的 `command` 指定；无显式 `command` 时 pi 默认解析也优先该本地构建；该目录需有 `package.json`/`package-lock.json` 与 `node_modules`，`dist/index.js` 是未打包 ESM、缺依赖会 `ERR_MODULE_NOT_FOUND`）；**不要**依赖 npm 全局安装的 `pi-acp`。根目录 `.bat` 脚本还依赖 `pythonw`。首次部署先跑 `cargo run -- doctor` 自检，不消耗模型额度。

`backend/README.md` 是权威的启动与接口说明；`docs/README.md` 中「初步流程 / 设计方案」等链接指向已不存在的文件，`docs/prototype/v2_*/README.md` 描述的是旧版 REQ/Patch/Ops 状态机，都与当前聊天驱动实现不符，以代码和 `backend/README.md` 为准。

## 常用命令

### 后端（在 `backend/` 下执行）

| 命令 | 说明 |
|---|---|
| `cargo build` | 编译出 `target/debug/ai-team.exe`，即 `restart-backend.bat` 与 `scripts/launch.py` 期望的可执行文件。 |
| `cargo run -- doctor` | 环境自检：CLI 可执行性、模型列表、目录可写；不启动服务、不调用模型。加 `--dir <路径>` 顺带检查该目录。失败退出码 2。 |
| `cargo run -- serve --port 8787` | 启动唯一的常驻进程（axum），默认监听 `0.0.0.0`（手机端要连；只本机用加 `--host 127.0.0.1`）。`--static-dir` 可覆盖默认的 `../web/dist`。打开 `http://127.0.0.1:8787`。 |
| `cargo run -- list` / `cargo run -- show <任务ID> --tail 30` | 只读查看跨工作区会话列表，或单个会话的状态、会话 ID、产物、状态迁移与时间线尾部。排查线上状态时优先用它们，不要手改 `state.json`。 |
| `cargo test` | 运行后端全部单元测试（集中在 `protocol` / `prompts` / `state` / `workspace` / `procs` / `config` / `server` 等模块的 `#[cfg(test)]`）。 |
| `cargo test <名称过滤>` | 跑单个测试，例如 `cargo test every_template_placeholder_is_provided`；加 `-- --nocapture` 看输出。改动 `backend/prompts/*.md` 后必须跑该测试，它保证所有 `{{KEY}}` 占位符都被提供。 |
| `cargo fmt -- --check` / `cargo clippy` | 仓库没有自定义 rustfmt/clippy 配置，用标准 Rust 工具做格式与静态检查。 |

### 前端（在 `web/` 下执行）

| 命令 | 说明 |
|---|---|
| `npm ci` | 依据 `package-lock.json` 安装依赖（`restart-frontend.bat` 用的是 `npm install`，仅在 `node_modules` 不存在时执行）。 |
| `npm run dev` | Vite 开发服务器 `0.0.0.0:8788`（同一局域网可用电脑 IP 访问），`/api` 代理到 8787。必须与后端同时运行。 |
| `npm run build` | 实际是 `vue-tsc -b && vite build`，输出到 `web/dist`，由 Rust 后端以 SPA fallback 托管，生产环境同源、无需代理。这是前端唯一的类型检查关口。 |
| `npm run preview` | 本地预览 `web/dist`。 |

`package.json` 没有 lint 与 test 脚本，前端没有测试用例；`tsconfig.app.json` 开启 `noUnusedLocals` / `noUnusedParameters` / `erasableSyntaxOnly`，未使用变量会直接让 build 失败。

### 根目录一键脚本（Windows）

| 命令 | 说明 |
|---|---|
| `restart-backend.bat` | `taskkill /F /T /IM ai-team.exe` → `cargo build` → `pythonw scripts/launch.py backend`（分离进程、隐藏窗口），日志追加到 `logs/backend.log`。 |
| `restart-frontend.bat` | 按 8788 端口找到并杀掉旧进程 → 必要时 `npm install` → `pythonw scripts/launch.py frontend`，日志 `logs/frontend.log`，本机 `http://127.0.0.1:8788`、局域网 `http://<电脑IP>:8788`。 |
| `python scripts/launch.py backend\|frontend` | 单独后台拉起某一端；backend 直接执行 `ai-team.exe serve`，端口取 CLI 默认值。 |

**关键约束：不要在脚本里 `set PORT=…`。** 该变量会被子进程继承并传给 agent 及它启动的项目进程，导致用户项目绑到框架端口；`procs.rs` 在启动托管进程前会显式 `env_remove("PORT")`。端口 8787（后端）、8788（Vite）、10000 起（被开发产品自用，由 PM 在 HANDOFF 中分配）。

## 测试
模型的选择情况，你如果要修改的话，你只能修改为这些：pi必须选用 shangtang-lite/sensenova-6.8-flash-lite， codebuddy必须选用 deepseek-v4.1-flash 。不能用其他模型去测试。剩下的，随你切换agent和角色。
测试项目建立在 项目根目录/workspace 下。

**新增或修改功能必须同步维护测试用例**：统一清单在 `docs/testcases/测试用例清单.md`，每次提示词 / 模板 / 通用改动后按它执行回归（只写用例与结果，不在文档里堆执行流水账）；改动提示词模板时，还要确认「覆盖模板」列与 L 组存档巡检项仍然对得上。测试用例分两层：只影响主链路的改动直接进统一清单；有独立入口、独立状态或专门失败路径的复杂功能，另建 `docs/testcases/<功能名>-测试用例.md` 专项文档，在统一清单的「专项用例索引」登记并补一组冒烟用例。

## 架构总览

这是一个「AI 团队调度器」：网页是唯一入口，用户在聊天里提需求，PM（默认 `pi` ACP）判断自己做文档/原型还是派发给开发（可配），框架通过 ACP（Agent Client Protocol）驱动常驻角色会话、校验文件、推进状态。**调度器自身不在目标项目里跑代码**——开发会话的 cwd 是用户在界面里打开的目录。

三条铁律贯穿全部设计（`backend/README.md`）：agent 之间不直接通讯，一切经框架中转；**文件才是事实**，文档、`REPORT-<n>.md`、`REVIEW-<n>.md` 的 `CHECK:` 行是唯一完成证据，模型口头说「做完了」不算；记忆靠 ACP 会话 ID，角色（PM/开发/测试）与 CLI/agent 类型（pi/codebuddy/opencode）是两个正交维度。开发每轮（实现或打回修复）各写一份新的 `REPORT-<n>.md`，框架只认本轮那份，旧报告不能顶替。

角色之间只能经框架发**固定信号**（开发/测试 → PM：`done` / `blocked`；PM → 角色：既有 `/control/dev`、`/control/test`、`/control/retest`、`/control/deliver`、`/control/adjust`），不能带自由文字；内容一律走文件（`assign/ASSIGN.md`、`report/REPORT-<n>.md`、`report/REVIEW-<n>.md`、`docs/TESTS.md`、`report/TEST-<n>.md`、`assign/ADJUST-<n>.md`）。信号是唯一的完成宣告与流程驱动：框架不自动检查/打回/测试/交付，只做路由、校验、催促与账目；下一步永远由 PM 主动调接口发起。

### ACP 会话运行时（`backend/src/acp/`）

后端是 ACP v1 客户端：每个任务每个角色（`pm`/`dev`/`test`）一个常驻 ACP agent 子进程 + 一个会话 actor（`SessionManager`，进程级共享实例）。连接走 stdio NDJSON JSON-RPC 2.0；`initialize` 声明 `protocolVersion: 1` 与 `session.compaction`，不声明 `fs`/`terminal` 代理。会话 actor 负责：懒启动与 `session/resume` / `session/load` / `session/new` 重连；**每会话 FIFO prompt 队列 + 单活 turn**（框架阶段指令与角色窗口用户输入都入队，`session/cancel` 取消）；`session/update` 映射（`agent_message_chunk`/`agent_thought_chunk` 流式聚合、`tool_call(_update)`/`plan`/`notice`/`compaction`/`usage_update`/`available_commands_update`/`config_option_update`/`current_mode_update` 写角色 transcript 与 SSE；角色的思考、工具调用、计划等过程只进 `sessions/<role>.jsonl`，不再写入 `logs/timeline.md`）；`session/request_permission` 自动批准；**权限模式不由用户选择**，界面不展示模式切换，后端在会话启动/恢复后按 CLI 适配统一切到免询问模式（codebuddy→优先 `fullAccess`，旧版无则回退 `bypassPermissions`；opencode→`build`；pi 无权限模式、按其 `modes` 是思考等级跳过），候选失败会按顺序回退下一个，并通过 `/config` 拒绝手动切换权限模式（详见 `backend/README.md`「ACP 接入方式」）。各 Agent 对 ACP 的非标准扩展与差异（启动参数、命令过滤/技能标记、工具调用归一化、权限模式候选、思考等级收窄、错误规则）集中在 `acp/dialect.rs` 的 `AcpDialect` trait（默认实现即 ACP 标准行为，按 CLI 取方言；`session.rs` / `errors.rs` 只调用统一接口）。ACP 错误响应保留完整 `{code, message, data}`，由 `acp/errors.rs` 按协议码 + 方言错误规则（`AcpDialect::error_rules`）与通用模型/服务商规则归一化成 `AgentErrorKind`（额度/配额耗尽、认证失效）；这类致命错误由 `orchestrator::stop_on_fatal_turn_error` 直接停止，不补发提醒也不换新会话重试，适配新 Agent/模型时在方言里登记 `error_rules` 与补 `COMMON_QUOTA_*`。agent 启动命令按方言预设（codebuddy 加 `--acp`，opencode 加 `acp`，pi 用配置的 ACP 适配器命令如 `["node","d:/project/pi-acp/dist/index.js"]`；`config.json` 的 `command` 为显式覆盖；测试角色未单独配 `command` 且与开发同 CLI 时继承开发的启动命令）。会话持久化：`<task>/sessions/<role>.jsonl` 为角色 transcript，`logs/acp-<role>.jsonl` + `.stderr.log` 为原始协议日志；`state.json` 沿用 `pmSessionId`/`devSessionId`/`testSessionId` 等字段。会话连接状态、消息与能力经 `GET /api/tasks/{id}/sessions/{role}` 与 `GET /api/tasks/{id}/session-events` SSE 暴露给前端。

模型列表同样走 ACP：`GET /api/models?cli=…` 启动对应角色的 ACP agent 完成 `initialize` + `session/new`，从 `configOptions` 的 `model` 项（pi-acp / opencode）或 `models.availableModels`（codebuddy）读取可选模型，不调用模型、不消耗额度；`models.availableModels` 会被合成为 `configOptions` 的 `model` 项，切换模型时按来源走 `session/set_config_option` 或 `session/set_model`。只有在 ACP 探测失败时才回退旧 CLI 解析（pi 固定用 PATH 里的 `pi --list-models`，不把 `--list-models` 喂给 ACP 适配器）。

### 一次请求的真实链路

没有轮询式 scheduler loop，系统完全由 HTTP 驱动。`server.rs` 是唯一的常驻进程（`AppState` 持有任务锁、聊天锁、`jobs`/`chats` 两套独立的 watch 取消通道、PM 串行门、幂等键、意图表；ACP 会话由进程级 `SessionManager::global()` 管理）。`POST /chat` 立即返回 202，后台把用户消息**原样**入队 PM 会话（`session/prompt` 只带本轮消息，不再包裹固定提示词/HISTORY/RECENT）；PM 在 `brief_pm.md` 规则指引下用 `curl` 调用 `/api/tasks/{id}/control/*`（头 `X-AiTeam-Token`，令牌在会话目录 `control.token`），`register_intent()` 只把意图存进 `AppState.intents` 就返回 202；**等 PM 本轮 turn 结束后**，后台任务 `take_intent()` 再 `tokio::spawn` 长任务交给 `orchestrator::Runner`。因此 `/dev`、`/plan`、`/prototype` 的 202 只代表「已受理/排队」，真正执行在本轮聊天结束之后；`CONTROL_RULE` 硬性禁止 PM 把 202 说成「已完成」。**同一轮只允许挂起一个不同类型的 PM 长任务**（`/plan`、`/prototype`、`/retest`、`/test`）：后者与前一项类型不同时返回 409、保留先受理者（同类型仍 last-wins，`/dev` 不占槽）；调用后 PM 必须立即结束本轮，`sleep`/轮询会自锁（本轮不结束、意图不执行）；文档/原型完成后停在讨论态等用户审核，**不会自动唤醒 PM 续跑**（目标模式除外）。聊天回复经 SSE 的 `chat` 事件与前端轮询收取，刷新页面不中断。

`Runner`（`orchestrator.rs`）是阶段执行的唯一枢纽，状态定义在 `state.rs`：`Chatting → DocsGenerating / Prototyping / ContextGenerating → DevRunning → Reviewing → Testing → Delivered`。**旧的自动分流（`review_loop`：FAIL 自动 replan/fix、PASS 自动测试/交付）已停用**，只保留 `review_only` 按信号跑单轮检查；打回由 PM 调 `/control/dev` 发起，正式测试由 PM 调 `/control/retest` 发起，交付由 PM 调 `/control/deliver` 发起。打满 `maxRejectCount`（默认 3：按步骤统计——完成一步清零，无清单任务按任务整体；目标模式同样适用）时在 PM 打回派单前触发反思重排（不设次数上限，见「打回上限与反思重试」）。转移写 history 与 `updated_at`；`state.json` 是唯一台账，`Runner::save()` 是集中写入口，落盘走 `.json.tmp` → rename 覆盖（Windows 上被瞬时占用时先重试、再退回删旧+rename），且落盘前把「只有外部会改」的字段（模型、CLI、目标、执行清单、信号与提醒状态）以磁盘为准。若 `state.json` 缺失但 `.json.tmp` 完整，加载时按中断恢复：回讨论态、清 job，并把仍 active 的目标结束。**只读聊天阶段刻意不写 `state.json`**，避免覆盖并发状态。启动时 `stop_interrupted_tasks` 把残留 busy 任务转回讨论态，并结束仍在进行中的目标；`resume_pending_reflections` 补跑没来得及执行的反思。

### 角色信号与 PM 决策

- **信号接口**：`POST /api/tasks/{id}/signal`，头 `X-AiTeam-Token` 用角色自己的令牌（`control-dev.token` / `control-test.token`，与 PM 的 `control.token` 分开；令牌文件在会话目录，新建/Runner 打开时按需生成并写入 `state.json` 的 `devControlToken`/`testControlToken`）。开发/测试提示词里的 `BACKGROUND_RULE` 只给各自的角色令牌，`/control/exec*` 接受三种令牌，其余 `/control/*` 只认 PM 令牌（提示词层面不泄露；文件系统层面仍是协作边界）。请求体严格只收两种固定格式：`{"signal":"done"}`、`{"signal":"blocked","kind":"任务书矛盾"|"环境问题"|"外部依赖"}`，多字段/非法值 400；同一轮重复信号忽略并记警告。无自由文字字段。
- **完成宣告**：开发/测试每轮结束前必须发信号（规则在 `brief_dev.md` / `brief_test.md` 的「信号接口」一节）。`done` 到达先写聊天事件并暂存 `state.json` 的 `devSignal`/`testSignal`，等该角色 turn 真正结束后由 `role_turn_finished` 统一处理：校验本轮报告文件（开发 `report/REPORT-<n>.md` ≥50 字节；测试报告存在且有 `CHECK`）→ 通过则通知 PM（开发触发 `review_only` 单轮检查；测试通知 PM 决策），不通过则回角色提醒补报告；`blocked` 通知 PM 并自动附该角色会话记录最后 20 条动作摘要。
- **框架只做校验与通知，不代劳推进**：检查由 `pm_review.md` 出 `REVIEW-<n>.md` 与 `CHECK`；检查完成后框架给 PM 发固定通知（`pm_review_fail.md` / `pm_review_pass_next_step.md` / `pm_review_pass_test.md` / `pm_review_pass_deliver.md`），PM 必须自己调接口：FAIL 调 `/control/dev` 打回（goal 写修复任务书）、PASS 有清单下一步调 `/control/dev`、需正式验收调 `/control/retest`、否则调 `/control/deliver`。正式测试完成由信号通知 PM（`pm_test_pass.md` / `pm_test_fail.md`），PASS 调 `/control/deliver`，FAIL 由 PM 决定修代码/改用例/接受风险。**只有信号会驱动下一步；框架不会因为文件齐了自动推进**。
- **PM 停摆兜底**：PM 收到信号/检查/测试通知后整轮没调用任何控制接口时，框架再提醒最多 2 次（`pm_signal_action_remind.md`，计数 `signalActionChase`），仍无动作就写 `last_error` 停下并发 `takeover` 通知。
- **卡住挂起（PM 标 blocked 即停下等用户）**：任何环节 PM 判断卡在用户侧（缺设备/授权/密钥/信息）时调 `POST /control/blocked`，body `{"note":"卡在哪 + 需要用户做什么"}`（必填，≤2000 字；任务执行中 409）；有执行清单时同时把当前步标成 `blocked`，等价于 `POST /control/steps/{n}` 的 `{"status":"blocked"}`。落 `state.json.blockedNote` + 聊天事件 + 时间线 + 一条 `takeover` 手机通知，并清零 `signalActionChase` / `chaseMisses`；**挂起期间框架不再催办**（信号通知轮不再发通知与 `pm_signal_action_remind`、`maybe_advance` / `spawn_advance_check` / `after_advance_check` 全部跳过），不写 `last_error`、不判停摆、不结束目标。PM 下一次派活（`/dev`、`/plan`、`/prototype`、`/test`、`/retest`、`/deliver`、`/adjust`）或重排清单、做完一步即自动解除（`begin_stage` / `begin_step` / `replace_plan_tail` / `complete_current_step` 清 `blockedNote`；`merge_external_fields_from_disk` 以磁盘为准，不让 Runner 收尾把标记写回）。`GET /api/tasks/{id}` 下发 `blockedNote` / `waitingForUser`。
- **防遗忘检查（只催不代劳）**：开发/测试轮次**正常结束**（`end_turn`；手动停止/取消或出错不触发）时若本轮没有信号：L1 直接给该角色发 `round_end_remind.md` 催补信号；下一轮仍无信号则 L2 通知 PM（`pm_signal_level2.md` + 动作摘要）；再不行 L3 停下并发 `takeover` 通知。`state.json` 记 `devWatchdogLevel` / `testWatchdogLevel` 与 `devSignalConsumed` / `testSignalConsumed`（防止信号接口与轮次收尾并发重复处理）。直接角色窗口的手动轮同样检查（`task-27-20261225-124539` 的手动轮断链由此闭环）。
- **交付接口** `POST /control/deliver`：PM 主动交付；前置 = 最近检查 PASS、清单没有后续未完成步骤、有合规 `TESTS.md` 时最近一次正式测试 PASS；正式测试 FAIL 时须在请求体显式带 `{"accept_test_risk":true}` 由 PM 确认接受风险才能交付，并留事件；由 `deliver_approved()` 标完成最后一步、写 `DELIVERY.md` / `docs/CHANGELOG.md` 并让 PM 汇报，然后走目标追问（若开启目标）。
- **中途调整** `POST /control/adjust`：body `{"target":"dev"|"test","content":"..."}`；内容先落盘 `assign/ADJUST-<n>.md`，再排队注入角色会话（`role_adjust.md`，不打断当前 turn；一直等当前轮次释放任务锁，不再 30 秒超时丢弃）。
- **预算护栏**：同一角色连续 5 次信号但没有新产出文件（按报告/检查/测试/任务书轮次指纹判断）→ 停下、留事件并发 `takeover` 通知，避免空转烧额度。

### 目标模式

用户在聊天输入区设一个目标（`POST /api/tasks/{id}/goal`，目标是弹窗里填的，不是「下一条消息」），PM 自己拆解安排，框架在每个长任务**正常结束**后追问一次（`pm_goal_check.md`）：PM 回末行 `GOAL: DONE` 即结束，否则继续派活；没派活则保持进行中等人。**出错（停止 / 失败）直接结束目标并写原因**，目标模式同样受打回上限约束（打满触发反思重排，不结束目标），但跳过交付汇报（汇报并在追问里）。目标状态在 `state.json` 的 `goal` 字段，只由 API 层与 `end_goal()` 改。

### 执行清单

清单是 **PM 自己的分步安排**，不交给用户审。任务复杂时 PM 在**第一次派开发之前**调 `POST /control/steps` 提交 3–10 步，每步写清「做完是什么样」和验收；框架只记条数与原文，**不做语义校验**（不做关键词匹配）。清单位于 `state.json` 的 `plan`，不依赖目标模式。

**一步 = 一次能独立验收的派单。** PM 派单时带 `step`（省略则框架自动绑当前步），`/control/dev` 校验编号必须等于当前步（对不上 409，没有清单却带 step 400）；任务书头部由框架写入「第 n 步 / 共 m 步 + 验收」，**开发只拿到这一步**——不给需求文档路径、不给后续步骤，需要背景由 PM 重述。所以 `dev_implement.md` / `dev_fix.md` 里不出现 `REQUIREMENT` / `ACCEPTANCE` / `HANDOFF`（回归测试 `dev_prompts_do_not_reference_requirement_docs`）。

完成由框架标记：`review_only` 在检查 PASS 时调 `finish_current_step()` 把当前步标 `done`（无测试要求或不是最后一步；最后一步有测试时等正式测试 PASS 后由 `/control/deliver` 的 `deliver_approved()` 标完成），证据是 `REVIEW-n.md`（有测试再加 `TEST-n.md`），**PM 不再手工打勾**（`/control/steps/{n}` 只接受 `blocked`）。清单还有下一步时框架发 `pm_review_pass_next_step.md` 通知 PM 自己调 `/control/dev` 派下一步；**清单没走完不交付**，最后一步完成且 PM 调 `/control/deliver` 才写 `DELIVERY.md`。用户可调 `POST /api/tasks/{id}/plan/stop` 手动结束，交付摘要注明剩余步数。追问链有人看着：追问回合结束后 PM **既没派活也没推进步骤**时，框架再催一次（最多 2 次，计数在 `state.json` 的 `chaseMisses`，成功派活/标完成/提交新清单都会清零）；还催不动就写 `last_error` 停下、留一条事件并发 `takeover` 通知，绝不让链条像什么都没发生一样断掉（实测断掉后任务静默 40 分钟）。判断「有人在跑」按任务句柄（`is_executing`）而不是只看台账状态：开发从「已受理」到真正落地要等 PM 串行门与压缩，这段窗口里不能再催出一次重复派单。当前步被 PM 标成 `blocked`（或任务级 `blockedNote` 非空）时清单追问整体跳过，任务挂起等用户（见「角色信号与 PM 决策」里的「卡住挂起」）。

停止开发只暂停清单：`pause_step()` 把「进行中」的那一步退回「待做」，清单不结束；PM 的聊天提示词里带当前步、验收与上一步证据，也能调 `GET /control/steps/current` 重新接上（换了 PM 会话或模型同样有效）。

`plan` 属于 Runner 也会写的字段：`merge_external_fields_from_disk` 不再无条件用磁盘覆盖，而是比较两边 `updatedAt` 取较新的一份，避免自动标完成被旧快照写回。

### 会话压缩

框架不再自己拉起无头压缩进程；压缩由 ACP agent 原生完成：

- 上下文用量来自 `session/update` 的 `usage_update`，Runner 把最近一次 `used` 写进 `state.devContextTokens`；
- 超过 `compactTokens`（默认 150000）或上一轮开发日志超过 `compactLogBytes` 时，向该角色 ACP 会话发送原生命令 `/compact`（同样走会话队列），失败只记警告不阻断；agent 自己触发的压缩会通过 `compaction_update` 被记录并触发角色规则补发（非 systemPrompt 会话）；
- 手动压缩按钮（`POST /tasks/{id}/compact` 的 `target` 支持 `pm` / `dev` / `test`，三个角色共用同一入口）与反思前压缩也发送 `/compact` 原生命令；`/control/dev` 遇到 `length`、开发没写出报告或换新会话时清空 `devSessionId`，下一次进入全新 ACP 会话并重新下发 `brief_dev.md`。

### 打回上限与反思重试

打满 `maxRejectCount`（默认 3）后，框架不自动停死，而是**每次都转去反思**（不设次数上限）：

1. `Runner::cap_reached()` 把任务停回讨论态、`rejectCount` 清零、`start_new_dev_session()`
   换掉开发会话，并在 `state.json` 写 `capReflectionPending`（`capReflections` 加一），
   同时发一条 `reflection` 手机通知；
2. 后台任务 `spawn_cap_reflection()` 先**压缩 PM 会话**（与手动压缩同一条 CLI 路径、
   同样的 PM 串行锁 + 聊天锁；失败只记事件、不阻断），再用 `chat_injected()` 把
   `prompts/user_cap_reflect.md` **以用户口吻**发进聊天：`chat.jsonl` 里 `role` 仍是
   `user`，只多一个 `injected: true` 供排查；它不进 `input/REQUIREMENT.md`（需求归档
   过滤 `injected`），界面上也照普通用户消息显示；
3. PM 在这一轮里重写方案、重新派单（换不换开发会话由框架先换好）；如果它只交清单
   没派活，反思结束后 `maybe_advance` 会照常发清单追问。

打回次数按步骤统计：`complete_current_step()`（一步检查通过、框架标完成）与
`replace_plan_tail()`（PM 重排清单）都会把 `rejectCount` 清零；无清单任务不经过这些
调用点，仍按任务整体计数。目标模式与普通模式一视同仁：打满同样触发反思，`stop_to_chat`
不结束目标，PM 重排后目标保持 `active`、追问照常。`capReflections` 只记次数（文案
「第 N 次反思」），反思不设上限、不自动停死。反思标记落在 `state.json`
（`capReflectionPending` / `capReflections`），进程重启后 `resume_pending_reflections`
会补跑没来得及执行的反思。

### 任务通知（手机端）

进入终态或触发打回反思时往 `<配置目录>/data/notifications.jsonl` 追加一条通知（`notify.rs`）：
交付 `done`、被停止 `stopped`、出错 `error`、打回上限触发反思 `reflection`、追问链断裂需要接管 `takeover`、PM 标卡住挂起等用户 `takeover`。手机端
`GET /api/notifications?since=<seq>` 增量拉取；文件只保留最近 500 条，够「离线期间
错过的事件下次上线一次补发」用——手机 App 不在后台常驻，不做实时推送。不带 `since`
只返回当前最大序号，客户端首次用它初始化水位，避免补弹历史。

### 测试用例（复杂任务必须有，框架硬校验）

复杂任务由 PM 在派第一轮前写 `<会话>/docs/TESTS.md`：条目 `- TC-n：…`（`### TC-n：…` 这类三级标题同样接受，`parse_test_cases` 会剥掉 `-`/`*`/`#` 前缀），每条标 `对应：AC-n`，再写「前置 / 步骤 / 预期 / 证据」；检查阶段 `pm_review.md` 要求逐条真跑，并在 `REVIEW-n.md` 里写「测试用例执行」表。**框架硬校验**（`workspace.rs::validate_tests` / `review_tests_check`）：文档阶段 `TESTS.md` 不合格按 `artifactRetry` 重试；检查阶段报告缺「测试用例执行」表或漏判某条 TC，会补发 `pm_review_tests_remind.md`，仍缺则停止任务。测试阶段启动时才发现用例不合格（PM 是在文档流程之后才补写的常见情形）**不再停任务**：记一条警告、`testsDoc` 置空、跳过独立测试直接交付，避免「所有检查都过了却因为一份格式不对的用例把成果作废」。覆盖校验只在有 `ACCEPTANCE.md` 时做（任务书的 AC 没有统一格式）。提示词里给的是**绝对路径**（`{{TESTS_FILE}}`，由 `workspace.rs::tests_display()` 生成）：实测只给相对 `docs/TESTS.md` 时，PM 会按项目根拼路径、把文件写到用户项目里，检查阶段读不到。用例写错或过时时，只有规划回合（`pm_replan.md`）能改，且必须在「决策依据」留痕；**不许为了让用例通过而放宽 AC**。这是「PM 唯一裁决 + 执行者独立」的折中：测试只出证据，不直接驱动开发。

### 独立测试阶段（Testing）

检查 PASS 且需要正式验收时，由 PM 调 `/control/retest` 拉起**独立测试角色**（`AgentKind::Test`，独立 ACP 会话，cwd 是用户项目，CLI/模型默认跟随开发、可在设置面板单独配）执行 `test_exec.md`，完成必须调 `/signal` 发 `done`：该轮指令只给测试用例文件绝对路径、任务书、项目目录与报告路径，逐条跑 TC，写 `report/TEST-<n>.md`（表 + `CHECK: PASS/FAIL`），**只写这一份文件**，不改源码/文档/用例；测试角色固定规则（报告格式、只写报告、长跑进程、技能）在 `brief_test.md` 中会话首次下发。测试的输入只有用例、任务书和项目目录：**提示词里不出现开发报告/检查报告**（实测给了路径它就会去读，独立验收被开发自述污染）。`Testing` 是独立状态，actor 显示「测试」，失败不会跳过；测试角色可以像 PM/开发一样分配技能（`skills.test_enabled`），也出现在遥测执行者和轨迹里（`TEST`）。

- 测试 PASS 后由信号通知 PM（`pm_test_pass.md`），PM 调 `/control/deliver` 才交付；FAIL 通知 PM（`pm_test_fail.md`）决定修代码/改用例/接受风险。没有 `TESTS.md`（或不合规被跳过）的任务不跑正式测试，检查 PASS 后由 PM 直接 `/control/deliver`。
- **测试会话按需换新**：pi 的测试会话 ID 是 `{task}-test`，换过会话后带代数后缀（`{task}-test-N`）。换测试 CLI 会立即换新会话；手动 `/control/retest` 也一律从新会话开始（走到重测通常是因为上一轮崩了）；同一条测试轮内，报告缺失先在同会话补发一次指令，仍缺失才换新会话重跑一次，再失败才停。
- **只重跑测试**：检查已经 PASS 后的正式验收测试（或只有测试阶段崩了/没写报告时），PM 调 `POST /api/tasks/{id}/control/retest`（要求最近检查 PASS 且 `TESTS.md` 存在并通过格式校验），不重做开发与检查；测试结束后不再自动交付/打回，按信号流程通知 PM 决策。
- **直接派测试**：讨论态/任意空闲态（不必先派开发与检查）PM 可把测试要求写进既有 `docs/TESTS.md`（可以是逐条用例，也可以是开放式测试目标/关注点，本入口不做 TC 格式校验），调 `POST /api/tasks/{id}/control/test`。测试按 `test_direct.md` 从新会话执行并照常写 `report/TEST-<n>.md`，完成后必须发 `done` 信号；框架校验报告后由 `pm_test_result.md` 分析回合读报告向用户给方案建议——**不交付、不打回、不消耗打回次数**，清单步骤也不自动标记。
- 测试角色支持**会话级** CLI 与模型（`PUT /api/tasks/{id}/agents` 的 `test` 字段，前端「本会话的模型」弹层第三栏）；模型从下一次测试生效，换 CLI 立即换会话。
- **执行清单进行中**：前几步只做检查、不跑整份用例（用例是任务级的，后面几步还没实现，跑了必失败），最后一步完成后才整份执行；按步映射用例留第二期。
- 测试结束由信号通知 PM 决策（`pm_test_pass.md` / `pm_test_fail.md`）；FAIL 时 PM 三选一：调 `/control/dev` 改代码 / 改用例（留痕）后 `/control/retest` / 接受风险后 `/control/deliver`；检查报告的 `CHECK: PASS` 不许改。
- 测试报告缺文件或缺结论：先在同一会话补发一次 `test_remind.md`；仍缺则换新测试会话重跑一次；再缺才停止（不再一次就停）。
- 测试进程启动失败先自动重试一次；仍失败按 `TestOutcome::Stopped` 停止，**不走「测试未通过」的打回流程**（否则一次 `state.json` 占用会白烧一轮开发），`rejectCount` 也不递增。
- 测试角色是独立配置项（`Role::Test`，设置面板「测试」一栏）；没单独配时跟随开发。会话首次进测试阶段时把 CLI 绑定进 `state.testCl`，之后改设置不影响已跑会话。

### 提示词、子进程与「文件即事实」

**提示词维护规则（硬性）：** 所有发给 CLI 的提示词正文只能存在于 `backend/prompts/*.md` 模板中（含按运行时条件选择/追加的片段模板），**严禁在代码里写死提示词文字**。新增、修改、删除任何模板必须同步更新 `backend/prompts/index.md` 索引（文件、用途、占位符、使用时机），并跑 `cargo test every_template_placeholder_is_provided` 保证占位符不漏。模板是 `include_str!` 编译期内嵌，改完需重新编译后端才生效。

**提示词模型**：固定角色规则只在**会话建立时下发一次**（新建/切换 agent/切换会话；agent 支持 `sessionCapabilities.systemPrompt` 时随 `session/new` 以 append 传入，否则把规则**并入会话首条 prompt**（外层包 `brief_merged.md`：规则在前、本轮指令在后，一条消息一次轮；压缩后同样挂到下一条 prompt 重发），transcript 先落 `brief` 条目再落指令条目。不存在独立的「只回已了解」静默确认轮——独立轮曾被不守约的 agent 拿去直接开工（抢跑 13 分钟全程隐形），合并后第一轮就是可见的工作轮。每条用户聊天消息**原样**作为 `session/prompt` 发送，不包裹任何固定提示词或历史块（`pm_full_replay` 只在换 PM agent / 轮换会话时按 `history_replay.md` 模板回放一次旧聊天记录）；阶段模板只保留本轮动态内容（路径、轮次、报告编号、硬约束、当前步等）。

`prompts.rs` 用 `include_str!` 编译期内嵌 `backend/prompts/` 下的全部模板（角色规则 + 主模板 + 片段模板），`render()` 只做 `{{KEY}}` 替换。`orchestrator.rs` 与 `chat.rs` 只保留「发不发、发哪份」的运行时判断，文字一律来自模板渲染。模板索引见 `backend/prompts/index.md`。

**关键约束直接进开发提示词**：任务书里的 `## 硬约束` 小节由 `workspace.rs::assign_hard_rules()` 提取，原文注入 `dev_implement.md` / `dev_fix.md` 的 `{{HARD_RULES}}`（没有就写「任务书未写硬约束」）。实测把「禁止自建工具链」只写在 ASSIGN 里，开发会照旧去编译 freetype；写进提示词才算约束。PM 通过控制接口叫停开发（`/control/stop`）、输出被截断（`length`）或上一轮没写出报告时，`start_new_dev_session()` 会弃用旧会话（`dev_session_seq+1`），避免失败上下文把下一轮拖回老路；**用户手动暂停不弃用会话**，只结束当前 turn，接着发消息或下一轮继续仍续用同一会话，不新建、不重发角色规则（测试角色同理：只有 PM 叫停 `/control/stop`、换 CLI、`retest`/`direct_test`、报告缺失重跑才换新测试会话）。

旧的 `agent/` 无头 CLI 执行器（pi/codebuddy/opencode 的 JSONL 解析、stdin 灌提示词、RPC 压缩）已全部移除，`backend/src/agent/` 只保留 `AgentKind`/`AgentRunResult`/`PromptRecord` 等公共类型、命令解析与进程树清理工具；ACP 运行时见上文 `backend/src/acp/`。

验收全部落在 `workspace.rs` 的校验函数里：三份文档各 ≥80 字节且含 `AC-<数字>：` 条目，本轮 `REPORT-<n>.md` ≥50 字节，`REVIEW-n.md` 必须真实存在且 `protocol.rs` 倒序解析出 `CHECK: PASS/FAIL`（先判 FAIL，容忍大小写/反引号/中文）；缺结论会补发 `PM_RECHECK` / `PM_REVIEW_REMIND`，仍无文件即 Paused。`PROTOTYPE: DONE`、`DEV: DONE` 之类的标记只是非阻断告警。文档/产物校验失败按 `artifactRetry`（默认 2）重发补写指令；交付时由**调度器自己**写 `DELIVERY.md` 与 `docs/CHANGELOG.md`，再让 PM 用同一会话汇报。

### 数据分层与会话目录

`backend/config.json` 是静态默认值（`workspaceRoot`、pm/dev 的 cli/command/timeout、`maxRejectCount`、`artifactRetry`、`settingsDb`），**永不回写**；设置面板的改动存 SQLite `backend/data/ai-team.db`（`store.rs`，短开短关连接，含 `agent_settings` 与 `workspaces` 表，保存后内存热加载）。工作区路径 canonicalize 后登记为 `ws-N`，删除只移记录。

会话目录在**用户项目**里：`<项目>/.ai-team/task-{工作区序号}-{时间戳}/`，含 `assign/ASSIGN.md`（旧任务书归档为 `ASSIGN-00N.md`）、`input/REQUIREMENT.md`、`docs/`、`report/`、`logs/`（含 `acp-<role>.jsonl` 原始协议日志）、`sessions/<role>.jsonl`（三角色 ACP transcript）、`chat.jsonl`、`control.token`、`state.json`；`.ai-team/.gitignore` 自动写 `*` 以免污染用户仓库。项目级 `<项目>/.ai-team/runtime/processes.json` 是 `/control/exec` 的长跑进程台账，同项目所有会话共享可见可停。原型写到项目 `docs/prototype/`，`POST /context` 让 PM 在项目根生成/增量合并 `AGENTS.md`（≥400 字节 + 5 个必需章节）。旧布局 `<root>/task-*/code`、`docs/iterations/REQ-xxx/`、旧原型 URL、旧 state 值都有兼容兜底，改动目录结构时不要顺手删掉。

### 前端

`web/src/App.vue` 是唯一的容器与状态持有者（无 router、无 Pinia），所有 API 调用、SSE/轮询生命周期、面板拖拽、弹窗都在这里；子组件只留少量本地 UI 状态，真正数据源始终是后端，`loadXxx` 里用 `currentId` 比对防串台。中栏提供 `PM / 开发 / 测试` 角色标签页：三个角色共用同一个 `ChatPanel.vue` 会话窗口与同一套时间轴/气泡/输入区（不分叉组件）。角色过程（思考、工具调用、框架指令、计划等）只来自各自 ACP transcript，按「轮」折叠（默认收起，块头显示「已完成，用时 X」，展开后每条步骤可再展开详情，工具调用按 toolCallId 合并为一条）；框架事件来自 `timeline.md`，不可折叠，按时间顺序直接穿插显示。PM 的对话气泡来自 `chat.jsonl`（过程折叠来自 PM transcript），开发/测试的气泡与折叠来自各自 transcript；与 `chat.jsonl` event 行同文的框架事件在合并流里只显示一次。同一头部工具栏展示会话 config/mode 下拉、上下文用量、排队数、刷新/新会话，输入框共用 `/` 原生命令面板，停止键按当前角色分派（PM 停 PM，开发/测试走各自取消通道），压缩按钮按当前标签页压缩对应角色；右栏「执行者」卡片点击可跳到对应角色标签。会话事件走独立的 `/api/tasks/{id}/session-events` SSE，重连后由 `GET /sessions/{role}` 快照补齐。`api.ts` 把所有请求硬编码前缀 `/api`；`vite.config.ts` 把 8788 的 `/api` 代理到 8787，后端 CORS 白名单也只放 8788 —— 端口或前缀变更必须三处同步。SSE 连接时后端先回放最近 300 条事件再推实时流，而 `/activity` 从 `timeline.md` 反解析出的是同一批事件，所以前端按内容键去重是必需的。`localStorage` 只存 UI 偏好（面板宽度、折叠分组、上次目录、模型列表缓存）；`chatRunning` 是刷新后恢复乐观态的唯一依据。生产构建由 Rust 后端 `ServeDir` + `ServeFile` 作 SPA fallback 托管 `web/dist`，找不到 dist 时只提供 API。

### 跨模块的不变量

- **Windows 进程标志**：所有子进程带 `CREATE_NO_WINDOW`；`/exec` 额外加 `CREATE_NEW_PROCESS_GROUP`。**禁止 `cmd /C` 外套 `DETACHED_PROCESS`**，实测会让子进程 stdout 丢失、日志恒为 0 字节。ACP agent 是后端持有的长驻子进程（每任务每角色最多一个，`kill_on_drop` + 轮换/退出时 `taskkill /T`）；agent 自己用 shell 起的服务仍会随进程树被回收，dev server、预览服务、数据库这类长跑进程必须交给 `/control/exec` 托管。
- **cwd 分工是硬耦合**：PM 的 cwd 是元数据目录 `ws.root`，开发的 cwd 是用户真实项目 `ws.code_dir()`；提示词里 `WORK_DIR` 与 `TASK_DIR` 严格区分，开发模板明令不许改 `docs/` / `input/`。
- **路径与鉴权层层设防**：任务 ID 拒绝路径分隔符与 `..`，`resolve_inside` / `resolve_under` 一律 canonicalize 后 `starts_with(root)`；`/api/file/{*path}` 的绝对路径必须落在已登记工作区内；`/control/*` 校验每会话令牌，UI 侧 `/tasks/{id}/pause|resume` 不需要；服务默认监听 `0.0.0.0`（安卓端依赖局域网访问，`--host 127.0.0.1` 可收紧）。读取有容量上限（文本 512KB、资源 12MB、diff 4000 行）。
- **软删除**：`deleteTask` / `removeWorkspace` 只置 `state.hidden` 或移注册记录，文件、日志、代码全部保留。
- **git 边界**：`git.rs` 的查询（状态/分支/提交/diff）全在进程内用 `gix` + `similar` 完成，不起子进程；写操作只有两处——`workspace.rs::commit_paths`（只暂存实际改动、排除 `.ai-team/`、不自动 `git init`）和 `git.rs::push_current`（走 git CLI，只推 HEAD 所在分支到它已设置的上游，不加 force、不改配置、`GIT_TERMINAL_PROMPT=0` 禁交互凭据）。PM 被明令不许自己执行 git。
