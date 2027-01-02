# ai-team：AI 团队调度器（纯聊天版）

Pi 当项目经理，CodeBuddy 当开发。**只有网页一个入口**：你在聊天里说需求，
PM 判断自己做还是交给开发，框架通过 ACP（Agent Client Protocol）驱动三个角色（PM / 开发 / 测试）的常驻会话、校验文件、推进状态。

## 1. 三个铁律

1. **agent 之间不直接通讯**，一切经框架中转。
2. **文件才是事实**：文档、`REPORT-<n>.md`、`REVIEW-<n>.md` 的 `CHECK:` 行是唯一完成证据，
   模型说“我做完了”不算。每轮开发（实现与打回修复）各写一份新的 `REPORT-<n>.md`，
   框架只认本轮那份；旧报告不会充数，不写就判本轮未完成。
3. **记忆靠 ACP 会话 ID**：角色（PM/开发/测试）与 CLI/agent 类型（pi / codebuddy / opencode）是两个独立维度。
   后端是 ACP 客户端，每个任务每个角色一个常驻 ACP agent 进程与会话；用户消息原样发送，
   角色规则只在会话建立（及压缩/换 agent/换会话）时下发一次。

```
你 ──聊天──> 框架 ai-team（ACP client）──> PM 会话：写文档、判断派发、检查
                    │
                    ├──> 开发会话：在项目目录改代码
                    └──> 测试会话：按用例独立验收
```

代码不在调度器仓库里跑：打开哪个目录，开发/测试会话的 cwd 就在哪个目录。

## 2. 环境要求

| 依赖 | 说明 |
|---|---|
| Rust | 1.85+（edition 2024） |
| Node.js | 18.20+（pi / codebuddy 靠它跑，opencode 有独立二进制） |
| `pi` | PM CLI；通过本地 ACP 适配器 `D:\project\pi-acp\dist` 接入（`config.json` 的 `command` 指定；该目录需有 `package.json`/`package-lock.json` 与 `node_modules`；**不使用 npm 全局 `pi-acp`**） |
| `codebuddy` | 开发 CLI，原生 `codebuddy --acp` |
| `opencode` | 可选的第三家 CLI，原生 `opencode acp` |

三个 CLI 装哪个用哪个：`cargo run -- doctor` 只检查当前配置里实际用到的那些（对 ACP 启动命令做 `initialize` 握手）。pi 的本地 `dist/index.js` 是未打包 ESM，缺 `node_modules` 时 ACP 握手会失败（stderr 可见 `ERR_MODULE_NOT_FOUND: Cannot find package '@agentclientprotocol/sdk'`）；`config.json` 未显式给 pi 写 `command` 时，后端也优先本地 `D:/project/pi-acp/dist/index.js`（存在时），否则才回落 PATH 的 `pi-acp`。

## 3. 启动

```powershell
cd backend

cargo run -- doctor                 # 环境自检，不消耗模型额度
cargo run -- doctor --dir D:\项目    # 顺带检查目录可写
cargo run -- serve --port 8787      # 启动 Web（默认监听 0.0.0.0，手机端可连）
```

打开 `http://127.0.0.1:8787`。同局域网的安卓端填 `http://<电脑IP>:8787`（服务启动时会打印局域网地址）；
只希望本机访问时加 `--host 127.0.0.1`。前端开发模式：

```powershell
cd web
npm run dev        # 8788，监听 0.0.0.0，/api 代理到 8787
```

另有只读命令：`cargo run -- list`、`cargo run -- show <任务ID>`。

## 4. 一次交互

1. 左侧「打开目录」→ 新建会话（状态 `Chatting`）。
2. 和 PM 聊需求。PM 只读回答、可以改文档，不改源码。
   聊天由后台执行：`POST /chat`（含重试、暂停后继续聊天）立即返回 202，
   回复经 SSE 的 `chat` 事件与轮询收取；**刷新页面不会中断 PM 回复**。
   讨论/交付阶段的暂停会被下一句聊天自动唤醒；被开发等执行阶段打断的暂停只读回答，需显式继续。
3. PM 判断：
   - 文档/README/CHANGELOG/文案类 → 自己动手；
   - 需要改代码 → 先把任务整理成任务书（目标 / 范围 / 不做 / 验收），再调 `POST /control/dev` 派发。
4. 框架把任务书落成 `assign/ASSIGN.md`（旧的归档成 `ASSIGN-00N.md`），立即启动开发；固定开发规则在 `brief_dev.md` 中会话建立时下发一次，每轮结束前开发必须调用 `POST /api/tasks/{id}/signal` 发 `done` 或 `blocked`（开发/测试各有自己的令牌 `control-dev.token` / `control-test.token`，信号只收固定枚举，不能带自由文字）。用户原话只汇总进 `input/REQUIREMENT.md` 当背景，不会转给开发。任务书里的 `## 硬约束` 会**原文注入**开发本轮指令（`{{HARD_RULES}}`）。
5. **信号驱动（框架不再自动打回/自动测试/自动交付）**：开发发 `done` 且报告校验通过 → 框架跑一轮 `pm_review.md` 检查 → 生成 `REVIEW-<n>.md` 的 `CHECK: PASS/FAIL` → 给 PM 发固定通知（`pm_review_fail.md` 等），**PM 自己调接口决定下一步**：FAIL 调 `/control/dev` 打回并写新任务书（打回计数在此累计；打满 `maxRejectCount`（默认 3，按步骤统计：完成一步清零，目标模式同样适用）先触发反思重排，不设反思次数上限）；PASS 有清单下一步调 `/control/dev`；需正式验收调 `/control/retest`（独立测试角色写 `report/TEST-<n>.md`，完成后发 `done`，框架通知 PM 决策：PASS 调 `/control/deliver`，FAIL 由 PM 选改代码/改用例/接受风险）；不需要正式测试调 `/control/deliver`（框架写 `DELIVERY.md`/`docs/CHANGELOG.md` 并让 PM 汇报）。`blocked` 信号会通知 PM 并附该角色最后 20 条会话动作摘要。
   **防遗忘**：开发/测试轮次正常结束但没发信号 → L1 框架直接提醒该角色补信号；下一轮仍无信号 → L2 通知 PM（附动作摘要）；再不行 → L3 停下并 `takeover` 通知用户。PM 收到通知后只回复文字不调接口也会被提醒最多 2 次后停下通知用户。同一角色连续 5 次信号但没有新产出文件也会停下通知用户。信号接口与轮次状态都在 `state.json`（`devSignal`/`testSignal`、`devWatchdogLevel`/`testWatchdogLevel`、`signalBurst` 等）。
   **卡住挂起**：PM 判断卡在用户侧（缺设备/授权/密钥/信息）时调 `/control/blocked`（或 `/control/steps/{n}` 标 `blocked`），任务挂起等用户：`state.json.blockedNote` 记卡点、聊天与时间线留事件、发一条 `takeover` 通知；挂起期间框架不再催办（信号通知轮、清单追问、目标追问全部跳过），不写 `last_error`、不判停摆、不结束目标；PM 下一次派活即解除。`GET /api/tasks/{id}` 额外下发 `blockedNote` 与 `waitingForUser`。
   中途调整已派出角色走 `/control/adjust`：内容先落盘 `assign/ADJUST-<n>.md`，再排队注入（不打断当前 turn）。检查报告仍是 PM 的审计/裁定记录（含「测试用例执行」「本轮进展判定」等）；PM 可改 `HANDOFF.md`/`ASSIGN.md`/`TESTS.md`，不能改需求/验收标准/源码。

## 5. 控制接口（PM 用 curl 调用）

前缀 `/api/tasks/{id}/control`，请求头 `X-AiTeam-Token`（令牌在会话目录 `control.token`）。`/exec*` 额外接受开发/测试角色令牌（角色提示词只带自己的角色令牌），其余 `/control/*` 仍只认 PM 令牌。

| 方法 | 路径 | 行为 |
|---|---|---|
| GET | `/status` | 查询运行态（idle/running/paused/delivered） |
| POST | `/dev` | 派发开发/打回修复，`goal` 是任务书正文；有执行清单时带 `step`（省略自动绑当前步，编号不符 409）；运行中替换旧单；`goal` 不足 20 字 400 |
| POST | `/plan` | 只写三份文档（复杂任务另出一份 `TESTS.md` 测试用例），写完停下等审核；`goal` 作为本次范围写进提示词 |
| POST | `/prototype` | 只画原型，写完停下等审核；`goal` 作为页面清单写进提示词 |
| POST | `/steps` | 提交 / 替换执行清单（只提交未完成的部分，已完成的自动保留）；1–20 步 |
| GET | `/steps/current` | 查当前该做哪一步（第几步 / 共几步 / 标题 / 验收 / 前几步证据）；停止后、换会话后用它接上下文 |
| POST | `/steps/{n}` | 只接受 `blocked`（写清卡在哪）；`done` 返回 400——完成由框架按检查结论自动标记；标 `blocked` 等价于 `/blocked`（挂起等用户） |
| POST | `/blocked` | PM 宣告「卡住、需要用户做什么」：body `{"note":"卡在哪 + 需要用户做什么"}`（必填，上限 2000 字）；任务挂起等用户——框架停止信号/清单/目标三处催办、不写 `last_error`、不判停摆、不结束目标，并发一条 `takeover` 手机通知；有执行清单时同时把当前步标成 `blocked`；PM 下一次派活（`/dev`、`/plan`、`/prototype`、`/test`、`/retest`、`/deliver`、`/adjust`）自动解除；任务正在执行时 409 |
| POST | `/test` | 直接把测试派给独立测试角色（不经过开发与检查）；要求 `docs/TESTS.md` 存在非空；测完回讨论态并把报告交回 PM 分析，不交付、不打回；测试需发 `done` 信号 |
| POST | `/retest` | 正式验收测试（检查 PASS 后调用；要求最近一次检查 PASS 且 `TESTS.md` 通过格式校验）；跑完发信号通知 PM 决策，不自动交付/打回 |
| POST | `/deliver` | PM 主动交付；要求最近检查 PASS、清单无后续未完成步骤、有合规测试用例时最近正式测试 PASS；正式测试 FAIL 须显式带 body `{"accept_test_risk":true}` 确认风险；框架写 `DELIVERY.md`/`CHANGELOG.md` 并让 PM 汇报 |
| POST | `/adjust` | 中途调整已派出角色：body `{"target":"dev"|"test","content":"..."}`；内容落盘 `assign/ADJUST-<n>.md` 后排队等待当前轮次释放任务锁再注入 |
| POST | `/signal`（不在 `/control` 前缀下） | 开发/测试专用信号接口（`/api/tasks/{id}/signal`），用角色自己的 `control-dev.token` / `control-test.token`；body 只收 `{"signal":"done"}` 或 `{"signal":"blocked","kind":"任务书矛盾|环境问题|外部依赖"}` |
| POST | `/commit` | 受控 git 提交；body 必填 `comment`（一句话说明改了什么，原样作为 commit message） |
| GET | `/exec` | 列出框架托管的后台进程（`running` + 日志路径） |
| POST | `/exec` | 托管启动长跑进程：`cmd` 必填，`name`/`cwd`/`port` 可选；同名在跑 409 |
| POST | `/exec/stop` | 停止指定（`name`）或全部后台进程 |

接口**一律立即返回**，长任务在后台执行，进度走 SSE。`/dev` 受理即启动（不等聊天结束）；
`/plan`、`/prototype`、`/retest`、`/test`、`/deliver` 在 PM 聊天/通知回合内调用时登记意图、本轮结束后执行；
所有 **202 只代表“已受理/已排队”**，PM 不能宣布“已生成/已完成/已交付”，完成以框架事件或文件为准。

### 执行清单（与目标模式相互独立）

清单是 PM 自己的分步安排，不交给用户审。任务复杂时 PM 在第一次派开发之前调 `/control/steps`
提交 3–10 步，每步写「做完是什么样」和验收；框架只记条数与原文，不做语义校验。

- **一步 = 一次能独立验收的派单**：`/dev` 带 `step`（省略自动绑当前步，编号不符 409），
  任务书头部由框架写「第 n 步 / 共 m 步 + 验收」，**开发只拿到这一步**——需求文档路径与后续
  步骤都不给它；
- **完成由框架标记**：检查通过时框架按结论标当前步 `done`（最后一步且需正式测试时等测试 PASS 后由 `/control/deliver` 标完成），证据 = `REVIEW-n.md`（有测试再加 `TEST-n.md`），`/steps/{n}` 只接受 `blocked`；清单没走完不交付，最后一步完成且 PM 调 `/control/deliver` 才写 `DELIVERY.md`；
- 清单和目标模式可以同时用：`pm_goal_check.md` 注入同一份清单，**清单没做完时 `GOAL: DONE` 会被驳回**；
- 停止开发只暂停清单（当前步退回待做），PM 的聊天提示词里带当前步与上一步证据；
  用户可调 `POST /api/tasks/{id}/plan/stop` 手动结束，交付摘要注明剩余步数。
- **追问不会无声断掉**：每轮清单追问结束后，PM 既没派活也没推进步骤时框架再催一次
  （最多 2 次，计数在 `state.json.chaseMisses`，真派活 / 标完成一步 / 提交新清单都清零）；
  连催两次还不派活就写 `last_error` 停下、留一条聊天事件并发 `takeover` 手机通知，等用户发话。
  **当前步已被 PM 标成 `blocked`（或任务级 `blockedNote` 非空）时不再追问**：挂起等用户，
  PM 再次派活即解除。
  判断「已经有活在跑」按任务句柄而不是台账状态：开发从 `/control/dev` 受理到真正落地要等
  PM 串行门与压缩，这段窗口里状态还是讨论态，再催就会催出一次重复派单（实测把刚压缩好的
  开发会话顶掉）。

### 测试用例（提示词层，无状态机校验）

复杂任务由 PM 在第一次 `/dev` 前写 `docs/TESTS.md`（`TC-n：` + `对应：AC-n` + 前置/步骤/预期/证据），走文档流程时随三份文档一起产出；提示词里给的是**绝对路径**（`{{TESTS_FILE}}`），因为只给相对路径时 PM 会写到项目目录。检查阶段 `pm_review.md` 要求逐条执行，并在 `REVIEW-n.md` 写「测试用例执行」表。**框架会硬校验**：`TESTS.md` 格式/覆盖不合格按 `artifactRetry` 重试，检查报告漏表或漏判 TC 会补发 `pm_review_tests_remind.md`，仍缺则停止。用例写错或过时只能由规划回合（`pm_replan.md`）修订并留痕，不许为了让用例通过而放宽 AC。

### 独立测试阶段（Testing）

检查 PASS 后有 `TESTS.md` 时由 PM 调 `/control/retest` 拉起测试角色（`AgentKind::Test`，独立 ACP 会话，会话 ID 由 agent 生成；CLI/模型/ACP 启动命令在未单独配置时完整跟随开发，设置面板或任务级接口可单独配）执行 `test_exec.md`，写 `report/TEST-<n>.md`；提示词只给用例文件路径与任务书，由测试自己读取，测试的输入里不出现开发报告/检查报告。`Testing` 是独立状态，actor 显示「测试」。测试结束必须发 `done` 信号，框架校验报告后通知 PM 决策（`pm_test_pass.md` / `pm_test_fail.md`）：PASS 由 PM 调 `/control/deliver`，FAIL 由 PM 决定改代码（`/control/dev`）、改用例（改 `TESTS.md` 后 `/control/retest`）或接受风险交付。测试进程启动失败先自动重试一次，仍失败即停止，不会被当成「测试未通过」触发打回。没有 `TESTS.md` 的简单任务跳过该阶段。

### 长跑进程（`/exec`）

ACP agent 是常驻子进程：它自己用 shell 起的服务不归框架托管（会话轮换/退出时随进程树回收，
也不出现在遥测台账里）；agent 的沙箱还可能拦下 `start` / `Start-Process` / WMI 这类“创建分离进程”
的动作。所以会持续占用端口、不返回的进程（dev server、预览服务、数据库）必须交给框架托管：

- 框架直接 spawn（Windows 带 `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`），不在 agent 的进程树里，agent 退出不影响；
- 输出追加到 `<项目>/.ai-team/runtime/<name>.log`，不占用任何管道；进程退出时日志末尾追加 `进程退出（PID x，退出码 y）`；
- PID、命令行、日志路径、`exitCode` 落 `<项目>/.ai-team/runtime/processes.json`——**台账按项目共享**，同一项目的任何会话（用各自的令牌）都能查、能停，不管进程是哪个会话启动的；
- 启动前清掉继承来的 `PORT`：框架自己的端口不该顶掉项目端口；要指定端口就在 `cmd` 里写 `set PORT=8082&&...`；
- `cwd` 缺省为项目目录，显式指定时必须落在项目目录内；`name` 决定日志文件名，同名只能有一个。

202 返回 `pid` 与 `log`；`GET /exec` 每项带 `running`、`exitCode`、`aliveSeconds`。
判断“起来了没有”看这两项 + 日志里的监听证据，而不是“日志有没有字”。

`POST /exec` 的 `port`（数字）是**占端口的服务必须带**的字段（页面、后端接口、数据库、预览
服务都算），只有根本不监听端口的才不填。它在网页遥测面板上渲染成可点链接，不填用户就看不到、
也点不开；但它**只用于展示**，框架不会拿它启动进程，真实监听端口仍由 `cmd` 决定（该写端口照样写）。
台账里的每条记录还带 `taskId`，记录是哪个会话拉起的——只给网页按会话筛选，agent 侧
`GET /exec` 仍是项目全量。

> Windows 注意：**不要**在 `cmd /C` 外面套 `DETACHED_PROCESS`——实测该组合会让 cmd 丢掉子进程的 stdout，日志恒为 0 字节。

另有一个**用户按钮接口**（不由 PM 调用）：`POST /api/tasks/{id}/context`。
让 PM 通读项目目录，在项目根写出 `AGENTS.md`（概览、命令、目录结构、入口、主要流程、
编码约定、改代码注意）；已有该文件时增量合并。校验只看文件（≥400 字节 + 必需章节），
完成后回到进入前的状态，执行中或暂停时返回 409。

同属用户按钮类接口的还有 `POST /api/tasks/{id}/open`：用系统默认文件管理器打开本会话的
产物目录（`.ai-team/task-*/`，即 docs / report / logs 所在处），无请求体，成功返回 204。

遥测面板的「托管进程」卡片走三个同级的用户接口（不需要控制令牌）：

| 方法 | 路径 | 行为 |
|---|---|---|
| GET | `/api/tasks/{id}/processes` | 列**本工作区**正在运行的托管进程（路径里的任务 ID 只用来定位工作区），带 `running`/`exitCode`/`aliveSeconds`/`port`/`cwd`；已退出的记录不返回 |
| POST | `/api/tasks/{id}/processes/stop` | body `{"name":"..."}`，停本工作区的同名进程；进程属于工作区，同工作区任何会话都能停，`name` 为空 400 |
| POST | `/api/tasks/{id}/open-dir` | body `{"path":"..."}`，用资源管理器打开项目目录内的某个**已存在目录**；越界、非目录一律 400 |

打开目录只做展示用途，路径 `canonicalize` 之后必须 `starts_with(项目目录)`，不会变成任意路径的
打开入口。

`PUT /api/tasks/{id}/agents` 改**本会话**的 agent 与模型（聊天输入框右侧的按钮）：
请求体形如 `{"pm":{"cli":"pi","model":"shangtang/glm-5.2"},"dev":{"model":""}}`，
`model` 省略 = 不改、空串 = 交回 CLI 自选；`cli` 省略 = 不改。

- 模型随时可改，**下一轮执行生效**：模型在进程启动时就被取走，所以在开发跑着的时候
  改模型也不会影响正在跑的那一轮，只影响后续轮次（ACP 会话会按最新设置重新下发模型配置）。落盘时
  `Runner::save()` 会保留磁盘上的 `pmModel`/`devModel`/`pmCli`/`devCli`，避免跑完一轮
  把用户刚改的模型写回旧值；接口自身也只改这几个字段（`TaskState::patch_agents`），
  不会冲掉后台任务同时写入的阶段字段；
- 改 `cli` 只有在**会话确实还没动过**时才允许，否则返回 409——pi 与 codebuddy 的会话记录
  各自独立存放，换 CLI 后原来的会话 ID 就失效了。有进程正在跑时同样拒绝换 CLI；
- 该角色正在手动压缩时改它的模型返回 409（压缩进程已经把模型读走了）。
  「动过」的判据是 agent 侧可能有会话：`chat.jsonl` 里已有任意一条记录（user / pm /
  event / report 都算，`/plan`、`/prototype` 只写 event），或者 `sessions/<role>.jsonl`、
  `logs/prompts.jsonl`、`logs/acp-*.jsonl` 已落盘（以及旧布局的 `.prompt.md`）。**不看有没有用户发言**——
  没说过话不代表没建立过会话；
- 会话建立时（`Runner::start_session`）会把当时的 CLI 类型写进 `state.json`
  的 `pmCli`/`devCli`，此后设置面板改默认值不再影响已有会话，只影响新建会话；
- 换 CLI 会同时重置该角色的会话 ID 与模型覆盖（`pmModel`/`devModel`）。

| 角色会话窗口 API | 说明 |
|---|---|
| `GET /api/tasks/{id}/sessions/{role}` | 角色 ACP 会话快照（状态、sessionId、可用原生命令 `availableCommands`、`configOptions`/`modes`、`usage`、最近 `transcript`） |
| `POST /api/tasks/{id}/sessions/{role}/prompt` | 向角色会话原样发送用户消息或原生命令（`{"message":"/compact"}` 等），入队串行 |
| `POST /api/tasks/{id}/sessions/{role}/cancel` | 取消该角色当前 turn（`session/cancel`） |
| `POST /api/tasks/{id}/sessions/{role}/new` | 轮换到全新 ACP 会话（清会话 ID，重建后重新下发角色规则） |
| `POST /api/tasks/{id}/sessions/{role}/config` | 切换会话级 config option（如 `model`）或 `modeId` |
| `GET /api/tasks/{id}/session-events` | 角色会话 SSE：`delta`（文本/思考流）、`entry`（完整记录）、`status`、`commands`、`config`、`usage`、`compaction` |

`role` 为 `pm` / `dev` / `test`。PM 的日常聊天仍走 `POST /api/tasks/{id}/chat`（原样入队 PM 会话，回复落 `chat.jsonl` 并广播 `chat` 事件）。

任务详情与列表（`GET /api/tasks/{id}` / `GET /api/tasks`）额外下发两个轻量统计与各角色运行态，前端角色标签与徽标开局即可用，不需要先加载对应角色的会话快照：

- `roleUsage`：`{pm, dev, test}`，每项取自 `sessions/<role>.usage.json` 的 `used` / `size`（会话 actor 每次 `usage_update` 重写该文件），角色没跑过为 `null`；
- `roleStatus`：`{pm, dev, test}`，每项 `{status, queued}`，直接取内存里的 ACP 会话快照（`idle`/`connecting`/`running`/`error` 与排队数），没有存活 actor 的角色为 `idle`/`0`；角色标签的转圈与排队徽标只看它（并随 `session-events` 的 `status` 事件实时更新），停在别的页签也能看到其他角色正在执行；
- `promptCount`：`logs/prompts.jsonl` 的非空行数。

按需加载只留给大体积数据：transcript、`/turns` 轮次与「提示词」页签的整表记录全文。

**数据边界（角色过程 vs 框架事件）**：角色的思考、工具调用、计划、框架指令只写入
`sessions/<role>.jsonl`（ACP transcript），不再写入 `logs/timeline.md`；`timeline.md` 只记
框架事件（阶段、状态迁移、检查/交付、启动/切换 agent、压缩回执、系统提示等）。
`GET /api/tasks/{id}/activity` 与 SSE 的 `seq` 只对应框架事件；旧时间线里遗留的角色动作行
（`[pm]` / `[dev]` / `[test]`）与多行详情续行在读取时被过滤，不再参与分页计数。
前端三个角色页签统一：对话气泡按来源（PM 用 `chat.jsonl`，开发/测试用 transcript），
角色过程按「轮」折叠成默认收起的块（块头显示「已完成，用时 X」），展开后每条思考/调用
还可再展开详情；框架事件不可折叠、直接按时间顺序穿插。旧时间线中的角色动作行已由
`/activity` 忽略，角色过程改由对应 transcript 提供。

### 直接派测试（讨论态即可，不经过开发与检查）

`POST /api/tasks/{id}/control/test`（PM 控制接口，需要 `X-AiTeam-Token`）：用户想「先让测试测一遍
有什么问题，再分析方案、再派开发改」时用。PM 先把「这次要怎么测」写进 `docs/TESTS.md`（沿用
测试用例文件，内容可以是逐条 TC，也可以是开放式的测试目标/关注点，本入口不做 TC 格式校验），
再调本接口。前提：任务空闲（`chatting`/`delivered` 等非 busy 状态）且 `docs/TESTS.md` 存在非空；
受理即 202（PM 正在聊天时登记意图，本轮结束后执行）。

测试角色按 `test_direct.md` 执行（新的测试会话），报告写到 `report/TEST-<n>.md`（与正式测试相同的
编号与格式，末行 `CHECK: PASS/FAIL`），完成后必须调 `/signal` 发 `done`。信号校验报告有效后，
框架用 `pm_test_result.md` 通知 PM 接收结果分析并给用户方案建议——**不交付、不打回、不消耗打回次数**。
与 `/retest` 的区别：`/retest` 是检查 PASS 后的正式验收测试（结果走 PM 决策通知），`/test` 是任何时候都
能派的摸底测试。

### 正式测试（检查已 PASS）

`POST /api/tasks/{id}/control/retest`（PM 控制接口，需要 `X-AiTeam-Token`）：检查已经 PASS 后由 PM
主动派正式验收测试，或测试阶段崩了/没写出报告时重跑，不重做开发与检查。校验最近一份 `REVIEW-<n>.md`
必须是 `CHECK: PASS` 且 `docs/TESTS.md` 存在并通过格式校验；受理即 202。测试写 `report/TEST-<n>.md`
后必须发 `done` 信号，框架校验通过后通知 PM 决策（`pm_test_pass.md` / `pm_test_fail.md`）：PASS 由
PM 调 `/control/deliver` 交付；FAIL 由 PM 决定修代码/改用例/接受风险。重测一律**从新的测试会话开始**
（测试的输入只有用例、任务书和项目，不需要跨轮记忆），旧测试会话上下文坏掉时不会再把坏上下文拖进来。

测试角色也支持**会话级** CLI 与模型：`PUT /api/tasks/{id}/agents` 的 `test` 字段与 pm/dev 同构，
写入 `state.json` 的 `testCli`/`testModel`；换测试 CLI 会立即换新测试会话，改模型从下一次测试生效（首次进测试阶段绑定的测试 CLI 会落盘，之后只改模型不会误清测试会话）。用户手动暂停一轮测试/开发只结束当前 turn、保留会话，接着发消息续用同一上下文，不重发角色规则。

## 6. 目录

```
<项目目录>/.ai-team/task-N-<时间戳>/
├── assign/ASSIGN.md          本次任务书（PM 写，开发只按它干活）；旧的归档为 ASSIGN-00N.md
├── input/REQUIREMENT.md      框架从聊天汇总（背景与追溯）
├── docs/                     REQUIREMENT / ACCEPTANCE / HANDOFF / CHANGELOG / archive
├── report/                   REPORT-<n>（每轮开发一份）/ REVIEW-<n> / DELIVERY
├── logs/                     timeline.md、acp-<role>.jsonl、acp-<role>.stderr.log、prompts.jsonl、scheduler.log
├── sessions/                 pm.jsonl / dev.jsonl / test.jsonl（ACP transcript）
├── chat.jsonl                user / pm / event / report
├── control.token
└── state.json                状态台账（原子写；若只剩 state.json.tmp，加载时按中断恢复并关闭目标模式）
```

旧会话的 `docs/iterations/REQ-xxx/` 会自动读取最新的那一份，不需要搬迁。

**提示词留档**：框架每次给 PM / 开发注入提示词，都在 `logs/prompts.jsonl` 追加一条
（序号、时刻、角色、CLI、阶段、模板名、注入变量、渲染后全文）；单次存档仍在
`logs/<阶段>.prompt.md`。网页聊天区的「提示词」页签读整张表
（`GET /api/tasks/{id}/prompts`），可按角色、CLI、模板名与内容筛选，用于排查
「agent 到底收到了什么」。记录从本版本起才有，旧会话该文件不存在属正常。

跨会话共享的数据在项目级：`<项目>/.ai-team/runtime/`（后台进程台账与日志），
同一项目的所有会话都能查、能停这些进程。

原型**不在**会话目录：新会话写到项目里的 `docs/prototype/`（用户直接能看到）；
旧会话仍回退读 `.ai-team/task-*/prototype/`。原型完成后，聊天事件附带 HTML 文件名按钮，
按钮指向 `GET /api/file/<项目绝对路径>`（例如
`/api/file/F:/Project/simple-backup/docs/prototype/index.html`），**地址里不含会话 ID**；
后端校验该路径落在某个已登记项目内，再直接返回文件并带上正确 MIME，HTML 里的相对 CSS/JS 也能加载。
旧事件里的相对路径（`/api/file/docs/prototype/...`）仍兼容，按最近打开的项目查找。

## 7. 配置

- `config.json`（静态）：`pm`/`dev`/`test` 各自的 `cli`、`command`（ACP 启动命令，显式覆盖自动预设；pi 可配 `["node","d:/project/pi-acp/dist/index.js"]`）、`extraArgs`，
  `maxRejectCount`（默认 3）、`artifactRetry`（默认 2）、`settingsDb`、
  `compactTokens`（默认 150000）、`compactLogBytes`（默认 4 MiB）。
- 设置库 SQLite（`data/ai-team.db`）：设置面板里改的 CLI 类型、模型。

### 会话压缩

框架不再拉起无头压缩进程，压缩全部通过 ACP 会话完成：`usage_update` 自报的 `used` 写入
`state.devContextTokens`；超过 `compactTokens` 或上一轮开发日志超过 `compactLogBytes` 时，
向该角色 ACP 会话发送原生命令 `/compact`（FIFO 队列），失败只记警告、不阻断派单。
agent 自身触发的压缩通过 `compaction_update` 记录，非 systemPrompt 会话把角色规则挂到下一条 prompt 一起重发（不再单独发确认轮）。
手动压缩接口 `POST /api/tasks/{id}/compact` 的 `target` 支持 `pm` / `dev` / `test`，三个角色共用同一入口。
`/control/dev` 遇到 `length`、或开发没写出报告时弃用当前开发会话（清空 `devSessionId`），
下一次进入全新 ACP 会话并重新下发 `brief_dev.md`。用户手动暂停（取消当前 turn）不弃用会话，
角色规则只在会话建立、切换会话/CLI、或非 systemPrompt 会话压缩后补发一次。

### 打回上限后的反思重试

打满 `maxRejectCount`（默认 3，即第 3 次打回后不再发起第 4 轮）时，框架会：停回讨论态、
清零打回计数、换一个全新开发会话、发一条 `reflection` 通知，然后压缩一次 PM 会话，
再以**用户口吻**发一条追问（`prompts/user_cap_reflect.md`，`chat.jsonl` 里
`role=user` + `injected:true`），要求 PM 复盘方向、重写方案、重新派单。反思不设次数上限
（`capReflections` 只记次数），不会自动停死；目标模式同样触发反思且 `stop_to_chat`
不结束目标。打回计数按步骤统计：完成一步（`complete_current_step`）或 PM 重排清单
（`replace_plan_tail`）时清零，无清单任务按任务整体计数。反思标记落在 `state.json`
的 `capReflectionPending`，进程重启会补跑。

### 任务通知

`GET /api/notifications?since=<seq>` 返回任务通知（`done` / `stopped` / `error` /
`reflection` / `takeover`），字段 `seq`、`at`、`taskId`、`title`、`kind`、`text`、`statusLabel`，
按 `seq` 升序；不带 `since` 只返回 `lastSeq`（客户端初始化水位，不回放历史）。
事件存在 `<配置目录>/data/notifications.jsonl`，保留最近 500 条，供手机端离线补发。


**ACP agent 会话没有超时。** 一轮 PM 聊天、一轮开发跑多久都由 agent 自己决定，框架不按
时间自动杀。真卡住了只有两条出路：用户在界面上点停止（向会话发 `session/cancel`），
或 PM 调 `/control/stop`。ACP 子进程 `kill_on_drop`，会话轮换时先 `session/close`（能力允许时）或杀进程树。

网页「⚙ 设置」读写 `/api/config`；保存不改写 `config.json`。设置里的是**默认值**：
新建会话时写进 `state.json` 的 `pmCli`/`devCli`（模型同理，但只有会话里显式改过才落
`pmModel`/`devModel`），之后在聊天输入框右侧改的是**该会话自己**的配置。

### ACP 接入方式

| | pi | codebuddy | opencode |
|---|---|---|---|
| ACP 启动 | 适配器命令（如 `["node","d:/project/pi-acp/dist/index.js"]`，写进 `config.json` 的 `command`） | 默认 `codebuddy --acp` | 默认 `opencode acp` |
| 能力 | 适配器支持 `loadSession`/`resume`/slash 命令/usage；不支持 `systemPrompt`，角色规则并入新会话首条消息 | 原生 ACP；支持 `loadSession`/slash 命令等（能力按 `initialize` 返回协商） | 原生 ACP |
| 压缩 | 原生命令 `/compact` | 原生命令 `/compact` | 原生命令 `/compact` |
| 权限模式（免询问） | 无权限模式（`modes` 是思考等级，默认即免询问） | 会话启动/恢复后切 `fullAccess`（旧版无该模式时回退 `bypassPermissions`） | 会话启动/恢复后切 `build`（全工具；`plan` 只读不可用） |

**权限模式不向用户暴露**：所有角色、所有 CLI 统一按免询问运行，界面不再渲染模式选择。后端在会话启动/恢复（每次 `ensure_live`）后调用 `apply_bypass_mode`，从 agent 返回的 `modes` 里按方言候选顺序（`AcpDialect::bypass_mode_ids`，忽略大小写）依次尝试免询问模式并 `session/set_mode` 切过去，某个候选失败时记录并回退下一个（codebuddy 优先 `fullAccess`：`Bypass Permissions` 遇到危险命令仍会询问；opencode 用 `build`）；pi 的 `modes` 是思考等级（`is_thinking_modes`），不参与切换。`/sessions/{role}/config` 的 `modeId` 与 `mode` 配置项对权限模式 agent 直接拒绝（避免绕过），思考等级类 `modeId` 仍放行。`session/request_permission` 仍自动批准作为兜底。**适配新 Agent CLI** 时要确认它是否有权限模式（ACP `modes` 或 `configOptions` 的 `mode` 项）及其免询问模式的 id：在 `acp/dialect.rs` 里实现对应 `AcpDialect` 的 `bypass_mode_ids`（或沿用默认候选顺序），并把该 CLI 补进上表「权限模式（免询问）」一列。

**错误识别与额度耗尽**：ACP 的错误响应统一是 JSON-RPC 2.0 的 `{code, message, data}`，协议只规定了少量协议级错误码（`-32000` 认证、`-32002` 资源不存在、`-32800` 已取消等），额度、限流、余额这类模型/服务商错误没有标准码，不同 Agent / 模型会用各自的 `message` 与 `data` 表达。后端在 `acp/client.rs` 保留完整的 `code`/`message`/`data`，再由 `acp/errors.rs` 按「协议码 + 方言错误规则（`AcpDialect::error_rules`）+ 通用服务商规则」归一化成 `agent::AgentErrorKind`（目前有 `QuotaExhausted` 额度/配额耗尽、`AuthRequired` 需要重新认证），随 `AgentRunResult.error_kind` 交给编排层，`turn_end` 记录也会带 `errorKind`。`orchestrator.rs::stop_on_fatal_turn_error` 对这类致命错误直接停止任务并写明原因：不补发 `test_remind`、不换新测试会话重发 `BRIEF`+`test_exec`，避免额度耗尽时连续发无效请求。**适配新 Agent / 新模型**时在 `acp/dialect.rs` 对应方言的 `error_rules` 登记该 CLI 的结构化字段（示例：codebuddy 的 `data.category = "quota"` / `data.code = "6004"`）与特有文案关键词；各家通用的 OpenAI 风格字段（`error.type = "insufficient_quota"` 等）与中英文额度/限流关键词放在 `COMMON_QUOTA_FIELDS` / `COMMON_QUOTA_KEYWORDS`，新增模型家族的常见文案补这里，并补 `acp::errors::tests` 用例。

会话能力全部按 `initialize` / `session/new` 返回值协商：`session/resume` 优先（不重放历史），
没有 `resume` 时才 `session/load`；`systemPrompt` 能力缺失时角色规则并入会话首条 prompt（外层包 `brief_merged.md`：规则在前、本轮指令在后，一条消息一次轮，无独立确认轮，transcript 仍先落 `brief` 条目供界面显示与审计）；
`available_commands_update` 驱动前端的 `/` 命令面板；`session/request_permission` 自动批准并记入 transcript。
`configOptions`/`modes`/`availableCommands` 会落盘到 `sessions/<role>.meta.json`，后端重启或 ACP 进程还没启动时 `/sessions/{role}/meta` 仍能返回；旧任务没有 meta（或旧版 meta 里 `commands` 为空且 `commandsKnown=false`）时，后端会从 `logs/acp-<role>.jsonl` 恢复，或做一次 `initialize` + `session/new` 能力探测（等待响应后异步到达的 `available_commands_update`，不调用模型），再写回 meta。
`codebuddy`/`opencode` 的 `command` 显式配置时原样使用（需要自行带上 `--acp`/`acp` 等参数），
缺省时由后端按 CLI 预设补齐。测试角色没单独配 `command` 且与开发同 CLI 时继承开发的启动命令
（设置库里的 `test` 行只存 CLI/模型，不存命令；否则 pi 的本地适配器路径只配在 pm/dev 上，测试会回落到 PATH 的 `pi-acp`）。

模型列表（`GET /api/models`）同样通过 ACP 探测：`initialize` + `session/new` 后读取
`configOptions` 中 `category=model` 的选项（pi-acp、opencode）或 `models.availableModels`
（codebuddy），不调用模型；codebuddy 的 `models` 会合成为 `configOptions.model`，切换模型走
`session/set_model`。仅当 ACP 探测失败时回退旧 CLI 列表命令（pi 用 PATH 中的 `pi --list-models`）。

## 8. 端口

| 端口 | 含义 |
|---|---|
| 8787 | 后端服务 |
| 8788 | 前端开发服务器 |
| 10000、10010… | 被开发的产品自己的端口（由 PM 在 HANDOFF 里分配） |

## 9. 失败处理

找不到 CLI、启动失败、超时、退出码非 0、文档重试后仍不合格、开发没有报告、
检查没有 `CHECK` 结论、普通模式打回超限 → 停止并回到讨论态，同时记录原因。

暂停后可聊天、看日志、手动继续；右侧面板有唯一的「暂停 / 继续」按钮。

「继续」有两条路，按暂停前停在哪一档决定（`StageStatus::resume_by_chat()`）：

- 停在 `Chatting` / `Delivered`：用户直接在聊天里说下一句就是继续——`send_chat` 认这个，
  把状态拨回暂停前的阶段再回答，不会出现「PM 在干活、界面还显示已暂停」；
- 停在 `DevRunning` / `Reviewing` / `DocsGenerating` 等执行阶段：那是半截子活儿，
  对话只走 `chat_readonly`，必须点继续（或让 PM 调 `/control/resume`）重跑该阶段。

**展示态必须以 `chatRunning` 为准**：聊天回复不登记 `job`、也不置 `busy`，只靠
`/control/status` 的 `chatRunning` 与 `TaskDto.chatRunning` 暴露。
