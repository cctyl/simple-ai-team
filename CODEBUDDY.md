# CODEBUDDY.md

This file provides guidance to CodeBuddy when working with code in this repository.

## 常用命令

### 后端（Rust，edition 2024，需 Rust 1.85+）

```powershell
cd backend
cargo build
cargo test                                    # 全部单元测试
cargo test <名称子串>
cargo run -- doctor                           # 环境自检（不消耗模型额度）
cargo run -- doctor --dir D:\某个项目          # 顺带检查目标目录可写
cargo run -- serve --port 8787                 # 启动 Web（只绑 127.0.0.1）
cargo run -- list                             # 列出历史会话
cargo run -- show [任务ID] --tail 60           # 状态、目录、时间线
```

只保留 Web 模式：不再有 `run` 子命令，也不可能一条命令跑完。

### 前端（Vue 3 + TypeScript + Vite，Node 18.20+）

```powershell
cd web
npm install
npm run dev            # http://127.0.0.1:8788，/api 代理到 8787
npm run build          # vue-tsc -b + vite build
```

### Windows 脚本

`restart-backend.bat`（8787）、`restart-frontend.bat`（8788），日志在 `logs/`。

## 测试
在当前目录下的 workspace 目录下，创建测试项目，或选择之前的项目来进行测试。

## 架构

权威流程文档：`docs/初步流程.md`。改动流程/状态/产物前先读它。

### 大图

```
你 ──聊天──> 框架 ai-team（Rust）──spawn──> PM（pi）
                    │                        （写文档、判断派发、检查）
                    └──spawn──> 开发（codebuddy）（改项目目录源码）
```

- **agent 之间不直接通信**，全部经框架 + 磁盘中转。
- **agent 是短命子进程**，记忆靠会话 ID（pi 固定 ID；codebuddy 抓 `session_id` 后 `--resume`）。
- **完成判定只看文件**：三份文档、`report/REPORT.md`、`REVIEW-<n>.md` 的 `CHECK:` 行。

### 唯一状态机

```
Chatting → DocsGenerating → DevRunning → Reviewing → Delivered
                                  ↑           │
                                  └── DevFixing
（异常 → Paused）

旁路：Chatting/Delivered ──按钮「项目说明书」──> ContextGenerating ──> 回到原状态
```

没有文档确认、没有验收确认、没有 REQ/Patch/Ops 三种模式。

### PM 怎么触发开发

框架给 PM 一份提示词，里面写死控制接口：

```
POST {CONTROL_URL}/api/tasks/{TASK_ID}/control/dev
Header: X-AiTeam-Token: {CONTROL_TOKEN}
Body:   {"goal":"<任务书：目标/范围/不做/验收>","reason":"...","fresh":true|false}
```

- `goal` 是 PM 写好的**任务书**，不是用户原话；少于 20 字直接 400。
- 接口**只登记意图并立即返回**（202 / 400 / 409 / 401），不抢任务锁、不跑长任务。
- 等 PM 进程退出、聊天请求收尾后，`server.rs::send_chat` 重新读 `state.json`，
  把锁句柄移交给 `tokio::spawn`：先把任务书写进 `assign/ASSIGN.md`（旧的归档成 `ASSIGN-00N.md`），再「开发 → 检查」。
- 用户原话只汇总进 `input/REQUIREMENT.md` 当背景，不转给开发。
- 开发运行中再次派发 → **409「正在运行中，请先停止开发」**。
- 没有调用接口 = PM 自己处理完了，框架不调度。

### 模块（backend/src）

- `orchestrator.rs`：`Runner` 提供 `chat` / `chat_readonly` / `generate_docs` /
  `dev_and_review` / `run_assigned` / `resume_paused` / `commit`；检查 PASS 直接写交付摘要。
- `state.rs`：`StageStatus`（7 个状态）+ `TaskState`（含 `job` 运行态、`control_token`）；
  旧状态值在反序列化时归一化。
- `server.rs`：REST + SSE；`/control/*` 控制接口；`jobs`/`chats` 两套暂停通道；
  `POST /tasks/{id}/context` 是用户按钮入口（生成 `AGENTS.md`，不经 PM 聊天）；
  `intents` 意图表；每任务一把 `pm_gates` 串行锁，避免只读聊天和后台复审同时调用 PM。
- `agent/mod.rs`：启动子进程、stdin 喂提示词、事件流解析、超时杀进程树；
  暂停只认 `true`，通道关闭不再当成取消。
- `workspace.rs`：目录约定、产物校验、路径安全；`docs_relative()` 优先扁平 `docs/`，
  旧会话回退到最新的 `docs/iterations/REQ-xxx/`；`archive_docs()` 归档旧文档。
- `prompts.rs` + `prompts/*.md`：编译期内嵌。`pm_chat.md` 是唯一入口，
  负责判断"自己做还是派给开发"，并给出 curl 模板。

### 前端（web/src）

- 三栏：`SessionSidebar` + `ChatPanel` + `RightPanel`；右栏宽度可拖动（`.panel-resizer`，
  宽度存 `localStorage` 的 `ai-team.panel-width`，双击复位）。
- `StatusBar.vue` 只有一行文字（状态 + 执行者 + 用时 + 错误）。
- 没有 `ActionBar`，聊天里没有动作卡/变更卡；所有推进靠打字。
- `RightPanel` 顶部有唯一的「暂停 / 继续」控件。
- 「产物 / 项目」两个页签的列表都走 `FileTree.vue`：扁平路径拆成目录树，
  目录可折叠，列表只显示文件名、完整路径放 `title`。
- `api.ts` 是全部 HTTP 的类型化客户端，`Task` 只保留 `job`、`pausedFrom` 等字段。

## 修改代码时的注意点

- 任何"完成判定"必须文件证据驱动，模型自述永远不当门槛。
- `state.json` 原子写；新增状态要同步 `StageStatus::label/actor/is_busy` 与前端 `Status`。
- 排查 agent 行为先看 `logs/<阶段>.prompt.md` 和 `logs/<阶段>.jsonl`。
- 产物路径一律经 `workspace.rs` 动态解析，不要硬编码 `docs/`；代码路径用 `ws.code_dir()`。
- 新字段要 `#[serde(default)]` 兼容旧 `state.json`；会话列表必须过滤 `hidden`。
- 用户输入的目录走 `workspace::canonical_dir()`，展示用 `display_path()`。
- agent 行为规则优先改 `prompts/*.md`（软约束），校验类硬规则改 `workspace.rs`。
- 文档与代码不一致时以代码为准，并同步更新 `docs/初步流程.md` 与 `backend/README.md`。
