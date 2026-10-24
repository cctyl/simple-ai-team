# CodeBuddy CLI 无头模式（Headless）与会话恢复指南

> 信息来源：CodeBuddy 官方文档（https://www.codebuddy.cn/docs/cli/）
> 抓取方式：Chrome DevTools 实际打开页面并提取正文
> 抓取日期：2026-10-24
> 主要页面最后更新：《无头模式》2026-09-17、《概述》2026-01-20
> 涉及页面：无头模式、CLI 参考、常见工作流、交互模式、斜杠命令、检查点、`.codebuddy` 目录结构、故障排查、SDK 会话管理、Daemon 模式、HTTP API

---

## 目录

1. [无头模式是什么](#1-无头模式是什么)
2. [前置条件：`-y` 是硬要求](#2-前置条件y-是硬要求)
3. [基本用法](#3-基本用法)
4. [关键 CLI 参数速查](#4-关键-cli-参数速查)
5. [输出格式](#5-输出格式)
6. [输入格式](#6-输入格式)
7. [会话是怎么存的（恢复的前提）](#7-会话是怎么存的恢复的前提)
8. [恢复上次会话：核心章节](#8-恢复上次会话核心章节)
9. [回退 / 截断：`--rewind-files`、`--resume-session-at`、运行时 rewind](#9-回退--截断rewind-files-resume-session-at运行时-rewind)
10. [检查点（/rewind）与恢复的关系](#10-检查点rewind与恢复的关系)
11. [后台会话与 Daemon 的恢复方式](#11-后台会话与-daemon-的恢复方式)
12. [SDK 中恢复会话](#12-sdk-中恢复会话)
13. [HTTP API 恢复会话](#13-http-api-恢复会话)
14. [完整实战示例](#14-完整实战示例)
15. [最佳实践](#15-最佳实践)
16. [限制与坑位清单](#16-限制与坑位清单)
17. [资料索引](#17-资料索引)

---

## 1. 无头模式是什么

无头模式（Headless Mode）允许通过命令行脚本和自动化工具**以编程方式**运行 CodeBuddy Code，**无需任何交互式 UI**。

官方原文要点：

- 通过 `--print`（`-p`）在非交互模式下运行并打印最终结果，适合脚本、CI/CD、Agent 集成。
- 无头模式同样支持**定时任务**能力：在脚本、SDK 或服务端集成场景中，可用 `CronCreate`、`CronList`、`CronDelete` 等工具创建、查看、取消定时任务。
- 遵循 Unix 哲学：支持管道输入（`git log | codebuddy "分析这些提交"`），可组合进 shell 脚本与自动化工具链。

---

## 2. 前置条件：`-y` 是硬要求

> ⚠️ 官方重要提示（原文语义）：`-y`（或 `--dangerously-skip-permissions`）是非交互模式的**必需参数**。

- 使用 `-p/--print` 非交互执行时，**必须**加 `-y`，才能执行需要授权的操作（文件读写、命令执行、网络请求等）；否则这些操作会被**阻止**。
- 只加 `-y` 时，**HIGH/CRITICAL 危险命令仍可能要求确认**。
- 若要在隔离沙箱中真正做到不询问：`export CODEBUDDY_IS_SANDBOX=1 && codebuddy -p -y ...`（官方标注为**高危**，仅对当前进程环境生效）。
- 仅在受信任的环境和明确的任务场景下使用。

```bash
# 官方推荐的非交互完整形式
codebuddy -p "分析代码并运行测试" \
  --output-format json \
  -y \
  --allowedTools "Bash,Read,Grep"
```

补充：`--permission-prompt-tool`（用 MCP 工具处理权限提示）在无头模式文档中被标注为**当前不支持**（而 CLI 参考表中仍列出了该参数，两者说明不一致，实际以版本为准）。

---

## 3. 基本用法

```bash
# 最简形态：打印结果后退出
codebuddy -p "解释这个函数"

# 带工具白名单与权限模式
codebuddy -p "暂存我的更改并为它们编写一组提交" \
  --allowedTools "Bash,Read" \
  --permission-mode acceptEdits

# 别名：cbc
cbc -p "帮我优化这个函数的性能"

# 管道输入
cat error.log | codebuddy -p "帮我分析这些错误日志"
git log --oneline | codebuddy "分析这些提交，找出可能的问题"
```

---

## 4. 关键 CLI 参数速查

| 参数 | 说明 | 示例 |
| --- | --- | --- |
| `--print`, `-p` | 非交互模式运行，打印结果后退出 | `codebuddy -p "查询"` |
| `-y`, `--dangerously-skip-permissions` | 跳过大部分权限确认（非交互必需） | `codebuddy -p -y "查询"` |
| `--output-format` | 输出格式：`text` / `json` / `stream-json` | `codebuddy -p --output-format json` |
| `--input-format` | 输入格式：`text` / `stream-json` | `codebuddy -p --input-format stream-json` |
| `--resume`, `-r` | 通过会话 ID 恢复特定会话 | `codebuddy --resume abc123 "查询"` |
| `--continue`, `-c` | 加载**当前目录**最近的对话 | `codebuddy --continue` |
| `--verbose` | 详细日志（打印/交互模式均可） | `codebuddy --verbose` |
| `--append-system-prompt` | 在默认系统提示词后追加文本 | `codebuddy --append-system-prompt "始终使用 TypeScript"` |
| `--system-prompt` / `--system-prompt-file` | 整体替换系统提示词（文件形式仅打印模式） | `codebuddy -p --system-prompt-file ./p.txt "查询"` |
| `--allowedTools` | 免提示允许的工具列表（空格或逗号分隔） | `codebuddy --allowedTools "Bash(npm install),mcp__filesystem"` |
| `--disallowedTools` | 禁止使用的工具列表 | `codebuddy --disallowedTools "Bash(git commit),mcp__github"` |
| `--tools` | 限制内置工具白名单，支持 `Defer(X)` / `NoDefer(X)` | `codebuddy --tools "Bash,Read,Defer(Glob)"` |
| `--json-schema` | 用 JSON Schema 约束结构化输出 | 见“结构化 JSON 输出” |
| `--settings` | 从 JSON 文件或 JSON 字符串加载设置 | `codebuddy -p --settings '{"model":"gpt-5"}' "查询"` |
| `--setting-sources` | 指定设置源：`user,project,local` | `codebuddy -p --setting-sources project,local "查询"` |
| `--mcp-config` | 从 JSON 文件加载 MCP 服务器 | `codebuddy --mcp-config servers.json` |
| `--max-turns` | 限制非交互模式的 Agent 轮次 | `codebuddy -p --max-turns 3 "查询"` |
| `--model` | 指定模型（别名或全名） | `codebuddy --model gpt-5` |
| `--permission-mode` | `default`/`acceptEdits`/`auto`/`dontAsk`/`plan`/`bypassPermissions` | `codebuddy --permission-mode acceptEdits` |
| `--include-partial-messages` | 输出部分流式事件（需 `-p` + `stream-json`） | `codebuddy -p --output-format stream-json --include-partial-messages` |
| `--no-session-persistence` | 会话仅存内存，不写本地 transcript；**仍可只读加载已有会话** | `codebuddy -p --no-session-persistence "查询"` |
| `--bg` / `--name` | 后台运行会话 / 后台会话命名 | `codebuddy --bg --name feature-x "实现登录页面"` |

完整参数见 [CLI 参考](https://www.codebuddy.cn/docs/cli/cli-reference)。

---

## 5. 输出格式

### 5.1 文本（默认）

```bash
codebuddy -p "解释文件 src/components/Header.tsx"
# 输出：这是一个 React 组件，显示...
```

### 5.2 JSON

返回包含元数据的结构化数据（**含会话 ID**、用量等）：

```bash
codebuddy -p "数据层是如何工作的?" --output-format json
```

配合 `jq` 取值（官方示例）：

```bash
codebuddy -p "总结这个项目" --output-format json | jq -r '.result'
```

> 🔑 恢复会话的关键：从 JSON 输出中取 `.session_id` 并持久化，后续用 `--resume` 恢复。

### 5.3 流式 JSON（stream-json）

```bash
codebuddy -p "构建一个应用程序" --output-format stream-json
```

- 每个对话以 `init` 系统消息开始（含 `session_id`），随后是 user/assistant 消息列表，最后是带统计信息的 `result` 系统消息。
- 每条消息是独立的 JSON 对象（JSONL）。

### 5.4 结构化 JSON（`--json-schema`）

```bash
codebuddy -p "提取 auth.py 中的主要函数名称" \
  --output-format json \
  --json-schema '{"type":"object","properties":{"functions":{"type":"array","items":{"type":"string"}}},"required":["functions"]}' \
  | jq '.structured_output'
```

结构化结果位于 `structured_output` 字段（另有 `session_id`、usage 等元数据）。

### 5.5 后台任务事件（stream-json 上的 system 事件）

模型用 `run_in_background: true` 启动后台命令 / 后台工作流 / 后台 Agent 时，CLI 在 stream-json 输出流上为每个任务发独立 `system` 事件，带唯一 `task_id` 与关联 `tool_use_id`：

| 阶段 | subtype |
| --- | --- |
| 任务启动 | `task_started` |
| 任务进度（仅 sub-agent / workflow；shell 任务不发） | `task_progress`（带 `usage`） |
| 状态变迁 | `task_updated`（带 `patch`） |
| 完成 / 失败 / 停止 | `task_notification` |

要点：

- 终态可能**只来** `task_updated`（`patch.status` 为终态）而没有 `task_notification`，消费方应对二者一视同仁。
- 长连接场景（`--input-format stream-json --output-format stream-json`）下，任务可能在触发它的那轮 `result` 之后才结束，CLI 会把 `task_notification` 主动推回同一输出流——**不要在收到第一个 `result` 后停止读取**。
- 纯 `-p` 单发模式（进程随首个 `result` 结束）**不支持后台任务**，会返回明确错误。
- 可用 `CODEBUDDY_CODE_DISABLE_BACKGROUND_TASKS=1` 禁用后台任务（`run_in_background` 从工具 schema 中隐藏）。

---

## 6. 输入格式

### 6.1 文本（默认）

```bash
codebuddy -p "解释这段代码"
echo "解释这段代码" | codebuddy -p
```

### 6.2 流式 JSON 输入（长驻多轮）

需同时使用 `-p`、`--input-format stream-json`、`--output-format stream-json`。每行一个完整 JSON 对象（JSONL）：

```bash
echo '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"解释这段代码"}]}}' | \
  codebuddy -p --input-format=stream-json --output-format=stream-json --verbose

# 单条消息带图片（base64 不含协议前缀）
echo '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"参考以下图片的文案"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"<base64>"}}]}}' | \
  codebuddy -p --input-format stream-json --output-format stream-json

# 多轮（同一进程持续发送）
printf '%s\n' \
  '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"第一问"}]}}' \
  '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"第二问"}]}}' | \
  codebuddy -p --input-format stream-json --output-format stream-json --verbose
```

可选的 `_meta` 幂等 ID（每个用户轮次）：

```json
{"type":"user","message":{"role":"user","content":"解释这段代码"},"_meta":{"codebuddy.ai/conversationRequestId":"0198a1b2c3d47e5f8a9b0c1d2e3f4a5b"}}
```

要求：小写、无连字符的 32 位 UUIDv7 十六进制字符串；省略由 CLI 生成；CLI 不做碰撞检测，调用方保证唯一；接纳后的值出现在本轮输出的 `_requestId`。

> 💡 长驻 stream-json 模式本身就等价于“在同一个进程内持续会话”，是另一种避免反复 `--resume` 的手段。

---

## 7. 会话是怎么存的（恢复的前提）

来自 [.codebuddy 目录结构说明](https://www.codebuddy.cn/docs/cli/codebuddy-dir)：

```
~/.codebuddy/
├── projects/          # 各项目的会话与子代理运行时数据（会话记录 .jsonl、tool-results/）
├── sessions/          # 活跃会话数据 / PID 注册表
├── history.jsonl      # 全局对话历史（用于 /resume 恢复）
├── file-history/      # 每个会话中操作过的文件快照，用于 /rewind 回退
├── logs/              # 运行日志
├── debug/             # 调试信息
└── ...
```

结合 [Daemon 文档](https://www.codebuddy.cn/docs/cli/daemon) 中给出的精确路径：

| 类型 | 路径 | 内容 |
| --- | --- | --- |
| transcript | `~/.codebuddy/projects/{id}/{sessionId}.jsonl` | 对话历史（始终写入） |
| debug | `~/.codebuddy/debug/{sessionId}.txt` | 详细调试信息（需 `--debug`） |
| process | `~/.codebuddy/logs/{name}.log` | 后台/守护进程 stdout+stderr |
| PID 注册表 | `~/.codebuddy/sessions/{pid}.json` | 含 `pid`、`sessionId`、`cwd`、`kind`、`startedAt` 等 |

（`{id}` 是项目维度的标识，即会话按**项目目录**归档——这解释了为什么 `--continue` 是“当前目录最近的对话”。）

**恢复依赖三样东西**：会话 JSONL transcript + `history.jsonl` 索引 + 会话所属的项目目录（cwd）。因此删掉其中任何一项，恢复都会失败。

---

## 8. 恢复上次会话：核心章节

### 8.1 三种官方方式一览

| 方式 | 命令 | 适用场景 |
| --- | --- | --- |
| 继续最近一次会话 | `codebuddy --continue`（`-c`） | 就在刚才的目录里接着干，无需知道 ID |
| 按会话 ID 恢复 | `codebuddy --resume <session-id>`（`-r`） | 要精确定位某次会话（脚本/自动化必用） |
| 交互式选择器 | `codebuddy --resume`（不带 ID） | 人工挑选历史会话 |

官方对两者的定位（《常见工作流》）：

- `--continue`：自动继续最近的对话。
- `--resume`：显示对话选择器，列出**会话摘要（或初始提示）**、**元数据（经过时间、消息数、git 分支）**，方向键选择 + Enter，Esc 退出。
- 恢复时你会**先看到完整对话历史**，再继续；恢复的对话以**与原始相同的模型和配置**启动。
- 恢复会还原：完整消息历史（反序列化）、之前的工具调用及其结果、全部上下文。

### 8.2 场景 A：无头模式 → 无头模式（脚本自动化最常用）

第一步：跑一次并**保存 session_id**（官方“多轮法律助手”示例同款）：

```bash
# 用 jq 从 JSON 输出里取 session_id
session_id=$(codebuddy -p "开始审查会话" --output-format json -y | jq -r '.session_id')

# 后续多轮都基于同一个会话
codebuddy -p --resume "$session_id" "审查 contract.pdf 的责任条款" -y
codebuddy -p --resume "$session_id" "检查 GDPR 要求的合规性" -y
codebuddy -p --resume "$session_id" "生成风险执行摘要" -y
```

PowerShell 版本：

```powershell
$json = codebuddy -p "开始审查会话" --output-format json -y | ConvertFrom-Json
$sessionId = $json.session_id

codebuddy -p --resume $sessionId "审查 contract.pdf 的责任条款" -y
codebuddy -p --resume $sessionId "检查 GDPR 要求的合规性" -y
```

> 官方另提供 `--resume "<id>" "<prompt>" -p` 的写法（参数顺序不敏感）：
> ```bash
> codebuddy --resume 550e8400-e29b-41d4-a716-446655440000 "修复所有 linting 问题" -p
> ```

也可以从 stream-json 的 `init` 消息取 ID：

```bash
codebuddy -p "开始" --output-format stream-json -y \
  | head -n 1 | jq -r 'select(.type=="system" and .subtype=="init") | .session_id'
```

### 8.3 场景 B：无头模式 → 交互模式

```bash
codebuddy --resume 550e8400-e29b-41d4-a716-446655440000   # 进入 TUI 继续
codebuddy -c                                              # 或者直接接最近一次
```

### 8.4 场景 C：交互模式 → 无头模式

```bash
# 先交互式用一轮（或在 TUI 里 /clear 前记下会话）
codebuddy

# 之后在“同一个项目目录”用 -c 接着跑自动化
codebuddy -c -p "检查类型错误" -y
```

### 8.5 场景 D：在会话内部切换 / 恢复

斜杠命令（[斜杠命令文档](https://www.codebuddy.cn/docs/cli/slash-commands)）：

| 命令 | 说明 |
| --- | --- |
| `/resume [list \| session-id]` | 恢复之前的会话。不带参数打开交互面板；`list` 列出所有会话；带 `session-id` 直接切换 |
| `/clear` | 开启全新对话（**旧对话仍可用 `/resume` 恢复**） |
| `/fork [name]` | `/branch` 别名：复制活跃对话历史并沿用会话设置，切到新分支；可通过 `/resume` 回到原对话 |
| `/rewind` | 回退对话到某条消息点（见第 9、10 节） |
| `/export` | 导出当前对话到文件或剪贴板（Web UI 下载 ZIP） |

### 8.6 恢复时的“续聊”行为细节

- **非交互模式必须带 `-y`**：恢复会话也是非交互执行，涉及授权操作时同样需要。
- **输出格式可自由切换**：恢复时重新指定 `--output-format json` / `stream-json` 不受原会话限制。
- **模型与配置跟随会话**：官方说明“恢复的对话以与原始相同的模型和配置开始”；如需换模型，用 `--model` 显式覆盖。
- **cwd 决定 `--continue` 的命中对象**：`--continue` 加载的是**当前目录**最近的对话（CLI 参考原文）。跨目录恢复请用 `--resume <id>`。
- **未持久化会话不可恢复**：若启动时用了 `--no-session-persistence`，会话不写 transcript，无法后续恢复（但仍可只读加载已有会话）。

### 8.7 恢复失败的排查清单

| 现象 / 原因 | 说明与处置 |
| --- | --- |
| `--continue` 恢复了“不是你以为的那次”会话 | `--continue` 按**当前目录**取最近一次；换目录或改用 `--resume <id>` |
| 指定 session-id 提示找不到会话 | 会话按项目归档在 `~/.codebuddy/projects/{id}/`，需在**同一项目目录**下执行；或 ID 来自别的机器（会话不跨机同步） |
| 会话内容“缺一段” | 该段可能是本地 shell 模式（`!` 前缀）产生的：命令与输出只在 TUI 内瞬态展示，**不入模型上下文、不写 JSONL**，`/btw`、`/fork` 同样看不到 |
| 会话彻底消失 | 可能执行过 `codebuddy project purge`：它会清理该项目的 transcript、子代理 transcript 关联产物、任务列表、debug 日志、文件编辑历史，以及 `history.jsonl` 中属于该项目的行 |
| 恢复后上下文变短 | 自动/手动 `/compact` 压缩过历史；被压缩内容不再逐条回放 |
| 进程直接崩溃（OOM） | 超长会话可能触发 V8 堆上限；官方建议 `/clear` 或多轮/多会话拆分，必要时 `NODE_OPTIONS=--max-old-space-size=8192`（仅缓解） |

诊断辅助：

```bash
codebuddy --debug            # 开启调试
# 会话级调试日志：~/.codebuddy/debug/{sessionId}.txt
codebuddy -p "诊断" --verbose
```

交互模式下还可用 `/debug [issue description]`、`/status`、`/stats`。

---

## 9. 回退 / 截断：`--rewind-files`、`--resume-session-at`、运行时 rewind

来自《无头模式》“会话回退（Rewind）”章节：把“工作区文件”和/或“对话历史”恢复到某条历史用户消息**发送之前**的状态。命名与协议对齐 Anthropic Claude Code v2.1.88，并针对上游（如 CloudAgent）做了扩展。

### 9.1 命令行 flag（`--print` 家族启动时）

| Flag | 作用 | 约束 |
| --- | --- | --- |
| `--rewind-files <user-message-id>` | 把工作区文件恢复到该 user 消息发送前的快照，然后**立即退出** | 需配合 `--resume`/`-c`；**不能**同时带 prompt |
| `--resume-session-at <message-id>` | 恢复会话时只保留到该消息（含）为止的历史（`slice(0, index+1)`），再继续对话 | 需配合 `--resume`/`-c` |
| `--dry-run` | 与 `--rewind-files` 组合时只预览文件差异，不改磁盘 | — |

```bash
# 回退文件并退出
codebuddy -p --resume <sessionId> --rewind-files <userMessageUuid>

# 只预览
codebuddy -p --resume <sessionId> --rewind-files <userMessageUuid> --dry-run

# 恢复会话但把历史截断到某条消息，再发新 prompt
codebuddy -p --resume <sessionId> --resume-session-at <messageUuid> "换个方式重做这一步"
```

> 这三个是**隐藏 flag**（不出现在 `--help`），仅供 SDK / 上游平台脚本化调用；在所有 `--print` 变体（一次性、`--output-format json`、`--input-format stream-json` 长驻）启动时生效。

### 9.2 长驻模式下的控制协议（不重启进程即可回退）

在 `--input-format stream-json` 长驻模式下，通过 `control_request` 触发：

| subtype | 回退范围 |
| --- | --- |
| `rewind_files` | 仅文件（对齐 Claude Code，只回退磁盘，不动对话历史） |
| `rewind` | 由 `scope` 决定（cbc 扩展）：`Code` / `Conversation` / `CodeAndConversation`（默认） |

```jsonc
// 仅回退文件
{"type":"control_request","request_id":"r1","request":{"subtype":"rewind_files","user_message_id":"<uuid>","dry_run":false}}

// 文件 + 对话历史（scope 省略即默认）
{"type":"control_request","request_id":"r2","request":{"subtype":"rewind","user_message_id":"<uuid>","dry_run":false}}

// 仅回退对话历史（保留磁盘文件）
{"type":"control_request","request_id":"r3","request":{"subtype":"rewind","user_message_id":"<uuid>","scope":"Conversation"}}
```

成功响应：

```jsonc
{"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{
  "canRewind":true,"filesChanged":["src/a.ts"],"insertions":12,"deletions":5}}}

// rewind 额外带 historyRewound；部分成功时带 fileRewindError
{"type":"control_response","response":{"subtype":"success","request_id":"r2","response":{
  "canRewind":true,"filesChanged":["src/a.ts"],"insertions":12,"deletions":5,"historyRewound":true}}}
```

关键语义：

- **文件回退失败不阻塞历史回退**：先尽力回退文件（失败只记 `fileRewindError`），再回退历史（必须成功）。所以即便文件被占用/权限不足，会话上下文仍能回到目标点。
- `user_message_id` 的获取：stream-json 输出中 `file-history-snapshot` 消息的 `snapshot.messageId`，或 `type:"user"` 消息的 `uuid`。
- `dry_run: true`：只返回 `filesChanged`/`insertions`/`deletions` 预览，不改磁盘、不截断历史（`historyRewound:false`）。
- 与 Claude Code 差异：运行时 `rewind`（含 `scope:"Conversation"`）、部分成功语义 `fileRewindError` 是 cbc 扩展能力。

---

## 10. 检查点（/rewind）与恢复的关系

来自 [检查点文档](https://www.codebuddy.cn/docs/cli/checkpointing)：

- 每次用户提示都会创建一个检查点，自动捕获编辑前的代码状态。
- **检查点会跨会话持久保存**，因此可以在**恢复的对话**中访问它们。
- 检查点随会话在 **30 天后自动清理（可配置）**。
- 入口：终端 `/rewind` 或输入框连续按两次 `Esc`；Web UI 中鼠标悬停某条用户消息 →「回退到这里」。两处同一套语义。
- 三种回退范围：仅对话（保留代码，消息回填输入框）、仅代码（保留对话）、两者都回退。
- 限制：不跟踪 Bash 命令造成的文件改动（`rm`/`mv`/`cp`）；不跟踪会话外或并发会话的外部修改；不能替代 Git。

> 与“恢复上次会话”的分工：`--resume`/`-c` 恢复**会话与上下文**；`/rewind` 或 `--resume-session-at` 恢复**状态点**（含文件）。

---

## 11. 后台会话与 Daemon 的恢复方式

后台任务本身就是无头模式（`--bg` 以 `--print -y` 运行，无 TUI）：

```bash
codebuddy --bg "实现登录页面"
codebuddy --bg --name feature-login "实现登录页面"   # 命名便于查找

codebuddy ps                       # 列出所有活跃 Worker
codebuddy logs feature-login -f    # 跟踪日志（~/.codebuddy/logs/{name}.log）
codebuddy attach feature-login     # 附加到后台会话（继续交互）
codebuddy kill feature-login       # 终止
```

- Worker 通过 PID 文件注册在 `~/.codebuddy/sessions/`，文件内含 `sessionId`、`cwd`、`kind`（`interactive`/`bg`/`daemon`）。
- 进程存活用 `kill -0` 检测；手动添加的远程 Worker 用心跳超时（2 分钟）检测。
- Daemon 可注册为系统服务，实现登录自启与崩溃自动恢复（KeepAlive / `Restart=on-failure`）。

---

## 12. SDK 中恢复会话

来自 [SDK 会话管理](https://www.codebuddy.cn/docs/cli/sdk-sessions)（要求 Agent SDK v0.1.0+）：

| 能力 | TypeScript | Python |
| --- | --- | --- |
| 拿 session_id | `init` 消息的 `message.session_id`；v2 用 `session.sessionId` | `SystemMessage.data['session_id']` |
| 恢复指定会话 | `options: { resume: savedSessionId }` | 对应 options |
| 继续最近会话 | `options: { continue: true }` | `continue_conversation` |

```typescript
import { query } from '@tencent-ai/agent-sdk';

const q = query({
  prompt: '继续我们之前的工作',
  options: { model: 'deepseek-v3.1', resume: 'abc123-xyz789' }
});
for await (const message of q) console.log(message);
```

文档中“多轮对话”的固定套路：第一轮从 `init` 取 `session_id`，之后每轮 `resume: sessionId`；或改用 `unstable_v2_createSession` 在同一个 session 对象上连续 `send()`。

> 注意：SDK 的 `query()` 单发用法会自动注入 `CODEBUDDY_CODE_DISABLE_BACKGROUND_TASKS=1`（因为它在首个 `result` 处停止，无法接收跨轮回推）。

---

## 13. HTTP API 恢复会话

`codebuddy --serve --port 8080` 暴露 REST API（[HTTP API (Beta)](https://www.codebuddy.cn/docs/cli/http-api)）：

| 方法 | 端点 | 说明 |
| --- | --- | --- |
| GET | `/api/v1/sessions` | 会话列表，支持 `?cwd=` / `?cwd=*` / `?projectId=` |
| DELETE | `/api/v1/sessions/:id` | 删除会话 |
| POST | `/api/v1/sessions/:id/rename` | 重命名 |
| GET | `/api/v1/jobs/resumable` | 获取**可恢复为实例的历史对话**（支持 `cwd`、`includeAttached=1`） |
| POST | `/api/v1/jobs/resume` | **从历史对话恢复为智能体实例**，请求体 `{ "sessionId": "..." }`，可带 `?cwd=` |
| POST | `/api/v1/jobs/:id/respawn` | 重启实例并恢复其对话 |
| GET | `/api/v1/jobs/:id/transcript` | 一次性返回最近最多 1000 行 ACP replay 对话（只读，不启 worker） |

补充：HTTP API 文档示例中出现过 `codebuddy --serve --port 8080 --session-id my-session`（固定会话 ID），但 `--session-id` **未列入 CLI 参数表**，使用前请以本机 `codebuddy --help` 为准。

---

## 14. 完整实战示例

### 14.1 可恢复的 CI 审查机器人（bash）

```bash
#!/bin/bash
set -euo pipefail

STATE_FILE=".codebuddy-session-id"

# 首次运行：新建会话并落盘 session_id
if [ ! -f "$STATE_FILE" ]; then
  result=$(codebuddy -p "开始 PR 安全审查会话" --output-format json -y)
  echo "$result" | jq -r '.session_id' > "$STATE_FILE"
fi

SESSION_ID=$(cat "$STATE_FILE")

# 后续每次都在同一会话上累积上下文
gh pr diff "$1" | codebuddy -p --resume "$SESSION_ID" -y \
  --append-system-prompt "你是安全工程师，审查漏洞、不安全模式与合规问题。" \
  --output-format json \
  | jq -r '.result'
```

### 14.2 定时巡检 + 续聊

```bash
# 每天同一会话继续（会话 ID 存于状态文件或配置）
SESSION_ID=$(cat /etc/codebuddy/session-id)
codebuddy -p --resume "$SESSION_ID" "巡检昨天的告警，给出处理建议" \
  --output-format json -y --allowedTools "Read,Grep,Bash(git log:*)" \
  > /var/log/codebuddy/patrol-$(date +%F).json
```

无头模式内也可用定时任务工具：`CronCreate` / `CronList` / `CronDelete`。

### 14.3 结构化输出 + 恢复

```bash
SCHEMA='{"type":"object","properties":{"functions":{"type":"array","items":{"type":"string"}}},"required":["functions"]}'

sid=$(codebuddy -p "提取 auth.py 中的主要函数名称" -y \
  --output-format json --json-schema "$SCHEMA" | jq -r '.session_id')

codebuddy -p --resume "$sid" "为这些函数各写一条单测" -y \
  --output-format json --json-schema "$SCHEMA" | jq '.structured_output'
```

### 14.4 一次错误改动后的回滚（文件 + 历史）

```bash
# 1) 预览要回退的文件
codebuddy -p --resume "$sid" --rewind-files "$msg_uuid" --dry-run

# 2) 确认后真正回退文件（执行完立即退出）
codebuddy -p --resume "$sid" --rewind-files "$msg_uuid"

# 3) 需要连历史一起回到那一步再重做
codebuddy -p --resume "$sid" --resume-session-at "$msg_uuid" "换个方式重做这一步" -y
```

---

## 15. 最佳实践

官方给出的无头模式实践：

1. **用 JSON 输出做程序化解析**（`--output-format json` + `jq` 取 `.result`、`.total_cost_usd`、`.session_id`）。
2. **优雅处理错误**：检查退出码与 stderr。

   ```bash
   if ! codebuddy -p "$prompt" 2>error.log; then
       echo "发生错误:" >&2; cat error.log >&2; exit 1
   fi
   ```
3. **用会话管理维护多轮上下文**（`--continue` / `--resume <id>`）。
4. **为长任务设超时**：`timeout 300 codebuddy -p "$prompt" || echo "5 分钟后超时"`。
5. **遵守速率限制**：多次请求之间加延迟。
6. **`-y` 必需，但只在可信环境用**；需要更彻底放行时用 `CODEBUDDY_IS_SANDBOX=1`（高危）。
7. 会话卫生：新任务 `/clear`、长对话 `/compact`、用 `@filename` 引用文件——同时也降低 OOM 风险。

---

## 16. 限制与坑位清单

- `-p` 非交互**不带 `-y` 会导致需要授权的操作被阻止**（不是报错，而是行为被挡）。
- `-y` 仍可能对 HIGH/CRITICAL 命令要求确认；`CODEBUDDY_IS_SANDBOX=1` 才是真正不询问（高危、仅进程环境）。
- `--permission-prompt-tool`：无头模式文档标注**当前不支持**。
- 纯 `-p` 单发模式**不支持后台任务**；需要后台任务请用长驻 stream-json，或直接 `--bg`。
- `--no-session-persistence` 的会话**不可后续恢复**（不写 transcript）。
- `--rewind-files` **不能**同时带 prompt；`--rewind-files` / `--resume-session-at` 必须配合 `--resume`/`-c`；三者均为隐藏 flag。
- Bash 命令产生的文件改动**不在检查点/回退范围内**。
- 检查点 30 天清理（可配置），长期归档请用 `/export` 或 Git。
- `codebuddy project purge` 会**永久删除**该项目的 transcript 与历史索引，恢复能力随之消失。
- 会话不跨机器同步：`~/.codebuddy/projects/{id}/*.jsonl` 不在这台机器上就无法 `--resume`。
- Windows 上 `--bg` 会话仍随所属 CLI 退出（Daemon 文档注明）。
- PowerShell 下 `--json-schema` 的内联 JSON 建议用单引号包裹，避免转义问题（实践建议，非文档原文）。

---

## 17. 资料索引

| 主题 | 链接 |
| --- | --- |
| 无头模式 | https://www.codebuddy.cn/docs/cli/headless |
| CLI 参考（参数表） | https://www.codebuddy.cn/docs/cli/cli-reference |
| 常见工作流（恢复之前的对话） | https://www.codebuddy.cn/docs/cli/common-workflows |
| 交互模式（快捷键、Esc+Esc 回退） | https://www.codebuddy.cn/docs/cli/interactive-mode |
| 斜杠命令（`/resume`、`/clear`、`/fork`、`/rewind`） | https://www.codebuddy.cn/docs/cli/slash-commands |
| 检查点 | https://www.codebuddy.cn/docs/cli/checkpointing |
| .codebuddy 目录结构 | https://www.codebuddy.cn/docs/cli/codebuddy-dir |
| 故障排查与最佳实践 | https://www.codebuddy.cn/docs/cli/troubleshooting |
| SDK 会话管理 | https://www.codebuddy.cn/docs/cli/sdk-sessions |
| Daemon 模式与后台会话 | https://www.codebuddy.cn/docs/cli/daemon |
| HTTP API (Beta) | https://www.codebuddy.cn/docs/cli/http-api |

---

### 一句话总结

无头模式 = `codebuddy -p ... -y`（+ `--output-format json` 拿 `.session_id`）；**恢复上次会话 = 同目录 `codebuddy -c -p "..."` 或跨目录/跨时间 `codebuddy --resume <session_id> -p "..."`**；需要把文件也退回去，再叠加 `--resume-session-at` / `--rewind-files`（隐藏 flag）或运行时 `rewind` 控制请求。
