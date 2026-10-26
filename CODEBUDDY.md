# CODEBUDDY.md This file provides guidance to CodeBuddy when working with code in this repository.

## 常用命令

### 后端（Rust，edition 2024，需 Rust 1.85+）

```powershell
cd backend
cargo build                                   # 构建（二进制名 ai-team）
cargo test                                    # 全部单元测试
cargo test <名称子串>                          # 只跑匹配的测试，如 cargo test verdict
cargo run -- doctor                           # 环境自检：探测 pi/codebuddy 命令、模型配置、工作区可写（不消耗模型额度）
cargo run -- run --requirement "需求文本"       # 命令行闭环：需求→PM 文档→开发→检查→打回→交付
cargo run -- run --requirement-file ..\workspace\req.md   # 从文件读需求（推荐，长度不受限）
cargo run -- run                              # 从标准输入粘贴需求（Ctrl+Z 回车结束）
cargo run -- list                             # 列出历史任务
cargo run -- show [任务ID] --tail 60           # 查看任务状态、产物、时间线尾部
cargo run -- serve --port 8787                # 启动 Web 服务（只绑 127.0.0.1，优先托管 web/dist）
```

退出码：`0` 交付完成，`3` 已暂停（需人工介入），`1` 调度器错误。调试开关（`--help` 隐藏）：`--simulate-reject N` 强制前 N 次检查判 FAIL，用于验证打回修复链路。

### 前端（Vue 3 + TypeScript + Vite，Node 18.20+）

```powershell
cd web
npm install            # 首次安装依赖
npm run dev            # 开发服务器 http://127.0.0.1:8788，/api 代理到 8787
npm run build          # vue-tsc -b（类型检查）+ vite build，产物在 web/dist
```

### Windows 一键脚本（项目根目录）

- `restart-backend.bat`：结束占用 8787 的旧进程 → `cargo build` → 后台隐藏启动服务，日志写 `logs/backend.log`
- `restart-frontend.bat`：结束占用 8788 的旧进程 → 必要时 `npm install` → 后台启动 Vite，日志写 `logs/frontend.log`

### 配置

两层，职责不同：

- **`backend/config.json`（静态配置，跟仓库走）**：相对配置文件目录解析 `workspaceRoot`；`pm`/`dev` 各自可配 `cli`（`pi` / `codebuddy`，省略时从 `command` 首参数推断，再兜底角色默认值）、`command`（字符串或数组，`null` = 自动探测）、`timeoutMinutes`（默认 20/60）、`extraArgs`；`maxRejectCount`（默认 5）、`artifactRetry`（默认 2）、`settingsDb`（设置库位置，默认 `data/ai-team.db`）。**不放模型**（`model` 键仅为兼容旧配置保留，库里有行时以库为准）。命令行可覆盖：`--config 其他.json --workspace D:\目录 --max-reject 3`。
- **设置库 SQLite（`backend/data/ai-team.db`，已 gitignore）**：设置面板里改的 CLI 类型、模型、超时存这里，一个角色一行。加载时先读 `config.json`，再用库里的行逐项覆盖；库里没有该角色的行就沿用文件值，库读不出来只打警告、退回文件配置。**保存设置不再改写 `config.json`**，所以改模型不会让版本库里的文件变脏。

Web 端有 `GET/PUT /api/config`（设置面板），保存前校验、单事务写设置库、热加载进内存，执行中的操作持旧快照。

## 架构

> 调度流程与状态机的权威文档是 `docs/初步流程.md`，它随实现持续更新；改动任何流程、状态、产物约定相关的代码前，先读该文档的最新版本。本节是帮助快速入门的摘要，可能滞后于该文档。

### 大图：调度器 + 两个 CLI agent + 共享目录

本仓库是一个 **AI 团队调度器**：PM 和开发各是一个 CLI agent（`pi` / `codebuddy` 可配置），Rust 程序 `ai-team` 当调度器。核心机制：

1. **agent 之间不直接通讯**。PM 和开发都是临时启动的无面子进程，干完即退；一切"对话"经调度器转发，实际发生在磁盘上：PM 写 `docs/`、README、CHANGELOG，开发读；开发写 `code/` 和 `report/`，PM 读。后续变更先由调度器记 `changes/CHG-xxx.md`，再按 Patch/Ops/新需求分流。
2. **文件即事实**。调度器只认硬性证据，不认模型自称完成：文档 = 三份文件存在且各 ≥80 字节、`ACCEPTANCE.md` 有 ≥1 条 `AC-<数字>`；开发 = 退出码 0 且 `report/REPORT.md` ≥50 字节；检查 = `REVIEW-n.md` 里的 `CHECK: PASS/FAIL` 行；交付摘要由调度器自己写。`DOCS: DONE` / `DEV: DONE` 只是日志提示。
3. **记忆靠会话 ID**。角色（PM/开发）与 CLI 类型（`CliKind`：pi/codebuddy）是两个正交维度，可任意组合。会话策略跟 CLI 走：pi 用固定会话 ID（PM=`<task-id>-pm`、开发=`<task-id>-<REQ>-dev`，`--session-id` 既建立也续聊）；codebuddy 首次从事件流抓 `session_id` 存入 `state.json`，后续 `--resume` 续聊，拿不到 ID 才退回 `--continue`（PM=codebuddy 时同样抓 ID 回写 `pm_session_id`）。
4. **同一套状态机，两个入口**。CLI（`run`）全自动；Web（`serve`）多了聊天、人工确认文档、人工验收。`orchestrator::Runner` 把各阶段拆成可单独调用的方法（`generate_docs` / `dev_and_review` / `accept` / `reject_acceptance`），CLI 顺序调用，HTTP 层按用户操作调用。

任务目录 `workspace/task-<时间戳>/`：`input/REQUIREMENT.md`（调度器写）、`docs/iterations/REQ-00x/`（PM 写三份文档，按 REQ 隔离）、`changes/CHG-xxx.md`（后续变更单，调度器写）、`code/`（开发写，跨 REQ 共用）、`report/iterations/REQ-00x/REVIEW-n.md`（检查报告，编号扫描目录取 max+1，与打回次数无关）、`report/changes/CHG-xxx.md`（补丁报告，开发写）、`logs/`（`<阶段>.jsonl` 事件流、`<阶段>.prompt.md` 提示词存档、`timeline.md` 中文时间线、`scheduler.log`）、`chat.jsonl`（user/pm/event，`event` 是页面系统通知、不进 PM 上下文）、`state.json`（状态台账，tmp+rename 原子写）。

### 一条需求的完整旅程

CLI 与 Web 共用同一套阶段，差异只在确认点和终态：

```
CLI:  InputReady → DocsGenerating → DocsReady → DevRunning → Reviewing ⇄ DevFixing → Delivered
Web:  Chatting → DocsGenerating → AwaitingDocConfirm → DevRunning → Reviewing ⇄ DevFixing → AwaitingAcceptance → Accepted
（任何自动处理不了的异常 → Paused）
```

1. **发起任务**。CLI：`run --requirement "..."` / `--requirement-file` / 标准输入粘贴（取首行做标题），创建 `workspace/task-<时间戳>/`，把需求原文写入 `input/REQUIREMENT.md`，随后自动进入文档阶段。Web：新建会话初始为 `Chatting`；没有任何聊天记录、也没有需求原文时，点「生成文档」会被拒绝——不跳过讨论。
2. **聊需求（仅 Web）**。PM 的权限随状态变化，规则由 `chat_inner` 按状态拼装提示词：讨论期只聊不写任何文件；`AwaitingDocConfirm` 期用户说要改，PM 直接改 `docs/` 三份文档并在聊天里说明改了哪些文件、哪些 AC 变化，调度器比对文档指纹并重新校验，确认开始开发前还会再校验一次；`DevRunning`/`DevFixing` 期可只读聊天，PM 依据 `timeline.md` 最近进度回答、不改文件；`DocsGenerating`/`Reviewing`/`PatchRunning`/`OpsRunning` 期 PM 正忙，拒绝聊天。点「生成文档」时，调度器先把 `chat.jsonl` 里所有 user 消息汇总进 `input/REQUIREMENT.md` 作为正式输入。`chat.jsonl` 中 `user`/`pm` 是真实对话，`event` 只是页面系统通知，不进 PM 上下文。
3. **PM 产出文档**。用同一个 PM 会话调用 PM 配置的 CLI（默认 `pi`），无人值守、不反问（信息不足写成「假设」），在 `docs/iterations/REQ-00x/` 产出三份：`REQUIREMENT.md`（背景、功能清单 `F-1`/`F-2` 编号、非功能要求、假设、范围边界）、`ACCEPTANCE.md`（逐条可检查，`- AC-1：` 格式连续编号，建议 5～12 条，至少一条「如何运行/启动」，禁止「体验良好」类不可判定描述）、`HANDOFF.md`（推荐技术栈、目录约定、做什么/不做什么、风险、实现顺序、自测方式、端口分配）。调度器校验：三份存在、各 ≥80 字节、能数出 AC 编号；不过则带失败原因重试（`artifactRetry`，默认 2 次共 3 次），仍不过 → `Paused` 并留 `lastError`。
4. **确认文档**。CLI 无人工确认点，校验通过即开发；Web 进入 `AwaitingDocConfirm`，用户在右侧文件面板查看三份文档，要改直接在聊天里说（走第 2 步的改文档链路），确认时调度器再校验一次，不合格拒绝并说明原因。
5. **开发实现**。新会话启动开发配置的 CLI（默认 `codebuddy`，可配 `pi`），提示词要求按序读 `input/REQUIREMENT.md` 和三份文档；代码和临时自测脚本一律写 `code/`（自测预算 10 分钟）；写 `report/REPORT.md`，固定格式为 AC 编号 → 实现情况 → 对应文件 → 验证方式，外加「如何运行」「测试结果」「已知问题」；禁止按进程名批量杀进程，只能结束自己记录过 PID 的进程。调度器从事件流抓开发会话 ID 存入 `state.json`。完成判定见上文「文件即事实」，不满足直接 `Paused`，不让 PM 检查一个没有交付物的实现。报告通过后归档到 `report/iterations/REQ-00x/REPORT.md`（同一 REQ 返工更新这份，根目录只留最新副本）。注意 `code/` 是提示词软约束、无法强制，PM 检查时对照 `code/` 判定。
6. **PM 检查**。用同一个 PM 会话（它记得自己写的文档），读需求、AC、HANDOFF、开发报告和 `code/` 里的真实代码，逐条 AC 判定并把证据（文件或行号）写进 `report/iterations/REQ-00x/REVIEW-n.md`；可以跑构建/测试命令（可能产生缓存），但不得改 `code/` 源码；报告最后一行是 `CHECK: PASS` 或 `CHECK: FAIL`。REVIEW 编号 = 扫描当前 REQ 报告目录取最大编号 +1，与打回次数解耦——用户验收打回不会覆盖上一轮 PM 的 PASS 报告，不同 REQ 的报告也不混放。结论读取顺序：`REVIEW-n.md` 里的 `CHECK:` 行 → PM 最终回复 → 补发一次 `PM_RECHECK`（只要求输出结论行）→ 仍无则 `Paused`，不猜。新 REQ 的开发和检查提示词会带入所有已验收旧 REQ 的 `ACCEPTANCE.md` 作为回归清单（旧 AC 只读），回归失败阻塞本轮检查。
7. **打回与返工**。FAIL → `reject_count + 1`，超过 `maxRejectCount`（默认 5）→ `Paused` 等人工仲裁；否则 `DevFixing`，拿最新 `REVIEW-n.md` 当返工单，`--resume` 原开发会话续聊，修真实原因、更新 `REPORT.md`，门槛同首次开发，修完回到 `Reviewing` 生成下一份检查报告，循环直到 PASS、超限或出错。
8. **交付与验收**。PASS 后：CLI → `Delivered`；Web → `AwaitingAcceptance`。`DELIVERY.md`（任务信息、打回次数、代码文件数与体积、检查报告列表、如何验收）和 `docs/CHANGELOG.md` 条目由调度器统计后自己写，不让模型写以免夸大；同一 REQ 重复验收时 CHANGELOG 幂等。Web 验收通过 → `Accepted`；验收打回二选一：**打回开发**（意见写成一份结论为 FAIL 的新 `REVIEW-n.md`，开发在原会话修复后重新复审）或**退回 PM 调整文档**（重写三份文档 → 重新确认 → 开发 → 复审），两者都计入打回次数；待验收时暂存的后续建议会先挂起，修复并重新通过后恢复。
9. **后续变更**。`Accepted`/`Delivered` 后 PM 输出 `change` 块，调度器落 `CHG-xxx` 并给卡片：

阶段动作另走 `action` 块：PM 只提案，写入 `state.pendingAction`（`ACT-xxx`），用户点「确认执行」后才调用 `generate_docs` / `dev_and_review` / `accept` / `reject_acceptance`。当前支持 `generate_docs`、`start_dev`、`accept`、`reject_acceptance`；动作必须匹配当前状态，取消只清空提案。
   - `patch`：不新建 REQ；PM 先补当前 REQ 文档，开发沿用原 REQ 会话修改，写 `report/changes/CHG-xxx.md`，追加 CHANGELOG；进度为 `patchDocs → patchDev`。
   - `ops`：不启动开发；PM 只改 README/docs/CHANGELOG，禁用 shell；用户明确要求提交时由调度器在任务目录独立 git 仓库提交，不允许 PM 自己跑 git。
   - `feature`/`module`：创建 `REQ-00x+1`，新文档/报告目录、新开发会话，旧 REQ 冻结。
   - `project`：已收敛为新需求，不再自动新建项目。
   `code/` 跨 REQ 共用、持续修改，不随 REQ 拆分。

进入 `Paused` 的条件：找不到 `pi`/`codebuddy` 或启动失败、单次调用超时（超时杀进程树）、退出码非 0 或被异常终止、文档重试后仍不合格、开发未产出合格 `REPORT.md`、补丁未更新文档或缺少补丁报告、Ops 提交失败、检查补发后仍无 `CHECK` 结论、打回超限。调度器自身错误（如写状态文件失败）直接中止本次执行并报错，不把失败伪装成成功。Web 模式下暂停后仍可和 PM 聊天、重新生成文档、查看日志与错误原因；CLI 模式修掉原因后重新 `run` 一次。

### 后端模块（backend/src）

- `orchestrator.rs`：状态机主循环。`run()` 是 CLI 闭环；`Runner` 面向 Web，旅程的第 3～9 步分别对应 `generate_docs` / `dev_and_review` / `fix_round` / `chat` / `accept` / `reject_acceptance` / `start_iteration`。每阶段先落状态再干活，异常统一 `pause()` 并写 `lastError`。
- `state.rs`：`StageStatus` 状态枚举（`is_busy()` = `DocsGenerating`/`DevRunning`/`Reviewing`/`DevFixing`/`PatchRunning`/`OpsRunning`，前端据此锁输入框；`actor()` 驱动状态条）、`TaskState`（`state.json` 台账）、`Project`/`Iteration`、`ChangeProposal`/`ChangeStatus`、`ActionProposal`/`ActionKind`。`pending_action` 存当前动作卡，`change_phase` 记录补丁子阶段（`patchDocs`/`patchDev`/`ops`）。一个任务 = 一个项目、只有一个活动迭代 `REQ-00x`；`begin_iteration` 开新 REQ，`regression_context()` 收集已验收旧 AC。
- `workspace.rs`：目录约定 + 产物校验 + 路径安全。`resolve_inside()` 拒绝绝对路径和 `..`；`file_entries()` 过滤 `state.json`、`*.jsonl`、`*.prompt.md`、`node_modules`/`target`/`dist`；`next_review_round()` 扫描报告目录取 max+1。
- `agent/`：进程适配层。`mod.rs` 启动子进程、**提示词一律走 stdin**（规避命令行长度/转义）、并发解析 stdout JSONL 并落盘、超时杀进程树（Windows `taskkill /PID /T /F`）。`pi.rs` / `codebuddy.rs` 构造命令行并解析事件流（pi 用 `--mode json`；codebuddy 用 `-p -y --permission-mode bypassPermissions --output-format stream-json`），按 `CliKind` 选择，与角色无关；会话续接统一走 `agent::Session`（`New`/`Resume`/`ContinueLatest`）。`command.rs` 解析启动命令：显式路径 → `PATH` → npm 全局目录回退；Windows `.cmd` shim 尽量解析 JS 入口用 `node` 直连，否则 `cmd /C` 包一层并加 `CREATE_NO_WINDOW`。
- `prompts.rs` + `prompts/*.md`：模板编译期内嵌（`include_str!`），运行时只替换占位符（`{{TASK_DIR}}`、`{{DOCS_DIR}}`、`{{HISTORY}}`、`{{MESSAGE}}`、`{{REGRESSION}}`、`{{REVIEW_NO}}`、`{{REVIEW_FILE}}`、`{{REJECT_COUNT}}`、`{{CHANGE_ID}}`、`{{TITLE}}`、`{{REASON}}`、`{{PM_GUIDE}}`、`{{ACTION_RULE}}`）。agent 的行为规则（端口分配、禁批量杀进程、文档格式、AC 写法、补丁/Ops 边界、动作提案）全在这些 md 里，属提示词软约束；Rust 测试里有对模板内容的断言。
- `server.rs`：axum REST + SSE。每任务一把内存锁（重复触发 409）；长操作校验状态后 `tokio::spawn` 后台执行、立即返回 202，进度走 SSE；聊天同步等 PM 回复。CORS 只放行 Vite 源（8788），只绑 `127.0.0.1`。
- `timeline.rs` / `protocol.rs` / `chat.rs` / `doctor.rs` / `config.rs` / `store.rs`：`Reporter` 三路输出（控制台 / `timeline.md` / `scheduler.log`）并向 `EventBus`（broadcast + 800 条环形缓冲，SSE 新连接补发 300 条）发事件；`CHECK` 结论行解析；`chat.jsonl` 读写（`transcript` 排除 `event`）；环境自检；配置加载与默认值；设置库（SQLite，表 `agent_settings(role, cli, model, timeout_minutes, updated_at)`，用 `PRAGMA user_version` 做 schema 版本，连接短开短关，不放进 axum 共享状态）。

### 前端（web/src）

Vue 3 `<script setup>` 单页，三栏：`SessionSidebar` + 中间 `StatusBar`/`ChatPanel` + `RightPanel`（动态流水/文件列表），`ActionBar` 通过插槽放在输入框上方，有 `pendingAction` 时隐藏直接操作并显示动作卡，暂停按钮在输入框右侧；真实文件预览在 `FilePreviewModal`，聊天/文档 Markdown 由 `markdown.ts`（marked + DOMPurify）渲染。顶栏「⚙ 设置」打开 `SettingsPanel` 弹层（读写 `/api/config`，模型输入框带 `/api/models` 候选列表）。`api.ts` 是全部 HTTP 的类型化客户端；`App.vue` 组合 SSE + 执行期间 2.5 秒轮询兜底。`Status` 联合类型与后端 `StageStatus` camelCase 一一对应；`StatusBar` 按 REQ/Patch/Ops 显示不同进度。组件不直连模型，一切经 `/api`。

### 端口约定（三类不要混）

`8787` 后端 `serve`；`8788` Vite 开发服务器；`10000`、`10010`… 是**被开发的产品**的本地端口，由 PM 在 `HANDOFF.md` 分配（从 10000 起每次 +10，用前检查占用），开发不得自行更改。

### 修改代码时的注意点

- 任何"完成判定"必须保持文件证据驱动，模型自述（`DOCS: DONE` / `DEV: DONE`）永远不当门槛。
- `state.json` 必须原子写；新增状态要同步 `StageStatus::label/actor/is_busy` 和前端 `Status` 类型。
- 排查 agent 行为先看 `logs/<阶段>.prompt.md`（实际发出的提示词）和 `logs/<阶段>.jsonl`（原始事件流）。
- 产物路径一律经 `workspace.rs` 的动态解析（按活动迭代走 `iterations/REQ-00x/`，旧任务回退 `docs/` / `report/`），不要硬编码 `docs/`。
- agent 行为规则优先改 `prompts/*.md`（软约束），校验类硬规则改 `workspace.rs::validate_docs` 等处；软约束与硬校验分离是有意设计。
- 文档与代码不一致时以代码为准，并同步更新 `docs/初步流程.md` 与 `backend/README.md`。
