# Pi CLI 无头模式（Headless）与会话恢复指南

> 信息来源：Pi 官方文档（https://pi.dev/docs/latest），用 Chrome DevTools 实际打开页面提取正文
> 抓取日期：2026-10-24
> 实测环境：pi 0.87.1、Windows 11 + PowerShell Core、工作目录 `D:\project\simple-ai-team`
> 涉及页面：Overview、CLI（Command Line）、CLI Integration、Sessions and Context、JSON Event Stream、RPC Commands、Session File Format、Quickstart、Session Picker/Keybindings
> 说明：文中「实测」为本次真实执行结果；「文档」为官方文档原文语义；「推断」为本指南给出但官方未明写的经验结论。

---

## 目录

1. [结论速览](#1-结论速览)
2. [术语对齐：Pi 没有 "headless" 这个开关](#2-术语对齐pi-没有-headless-这个开关)
3. [安装与前置](#3-安装与前置)
4. [三种无头模式对比](#4-三种无头模式对比)
5. [Print 模式（最常用的「CLI 直接提问」）](#5-print-模式最常用的cli-直接提问)
6. [JSON 模式（结构化输出）](#6-json-模式结构化输出)
7. [RPC 模式（长驻进程控制）](#7-rpc-模式长驻进程控制)
8. [会话是怎么存的（恢复的前提）](#8-会话是怎么存的恢复的前提)
9. [恢复上次会话：核心章节](#9-恢复上次会话核心章节)
10. [交互式下的分支与切换（对照参考）](#10-交互式下的分支与切换对照参考)
11. [实测记录（pi 0.87.1 / Windows）](#11-实测记录pi-0871--windows)
12. [完整实战示例](#12-完整实战示例)
13. [最佳实践](#13-最佳实践)
14. [限制与坑位清单](#14-限制与坑位清单)
15. [资料索引](#15-资料索引)

---

## 1. 结论速览

| 你想做的事 | 命令 |
| --- | --- |
| 一次性提问并拿到最终回答（无头） | `pi -p "你的问题"` |
| 把管道内容喂给 Pi | `git diff \| pi -p "Review this change"` |
| 只要结构化事件流 | `pi --mode json "任务" > events.jsonl` |
| **继续本项目上一次会话** | `pi -p -c "接着上面的问题"` |
| **按 ID 精确恢复某次会话** | `pi -p --session <id或路径> "新问题"` |
| **脚本里最稳的「固定会话」做法** | `pi -p --session-id my-task-001 "问题"`（存在则续、不存在则建） |
| 从某个历史会话分叉出新会话 | `pi -p --fork <id或路径> "新方向"` |
| 不留任何会话记录（不可恢复） | `pi -p --no-session "问题"` |
| 导出会话为 HTML | `pi --export <会话文件> [输出.html]` |

关键结论：

- Pi **没有** `--headless` 之类开关；「无头」= 用 `--print` / `--mode json` / `--mode rpc` 选择非交互界面（官方称 break 成 Print / JSON / RPC 三种）。
- **Print 模式与 JSON 模式都是一次性进程**，但会话照样落盘，所以**每一次 `pi -p` 都可以续上一次的上下文**。这点和「交互式聊天才能记住历史」的直觉相反，是本文重点。
- 恢复的三种粒度：`-c`（最近一次，按 cwd 分组）、`--session <id|path>`（指定）、`--session-id <id>`（幂等固定 ID，脚本首选）。
- `-r/--resume` 是**交互式选择器**，不适合无头场景。

---

## 2. 术语对齐：Pi 没有 "headless" 这个开关

官方 Overview 中的原文（语义）：

- 用 **print mode** 做一次性、脚本化任务；
- 用 **JSON event stream mode** 消费单次运行的结构化事件；
- 用 **RPC mode** 控制一个独立的 Pi 进程；
- 用 TypeScript SDK 把 Pi 嵌进应用。

CLI Integration 页把四种模式列成一张表（文档原文）：

| Mode | Interface | Lifetime | Use it when |
| --- | --- | --- | --- |
| Interactive | Terminal UI | 直到用户退出 | 人直接在终端里干活 |
| **Print** | 最终文本写到 stdout | 一次调用 | 脚本只要最终助手回复 |
| **JSON** | JSONL 事件写到 stdout | 一次调用 | 进程需要结构化进度 |
| **RPC** | JSONL 命令/响应/事件 | 长驻 | 进程需要双向控制 |

> 原文要点：All four modes use the same agent, sessions, resources, and tools. The mode determines how input enters Pi, how output is exposed, and whether the process remains available for more commands.
> 即：**模式只影响 I/O 形态，不影响会话持久化**——这是「无头也能恢复会话」的官方依据。
> 原文还有：CLI options still select the working directory, model, tools, resources, and session persistence **independently of the mode**.

术语映射表（便于从其它 CLI 迁移）：

| 其它工具的说法 | Pi 的等价物 |
| --- | --- |
| `--print` / headless run / one-shot prompt | `pi -p "..."` |
| `--output-format json` | `pi --mode json "..."` |
| `--continue` / `--resume`（恢复上次） | `pi -c` / `pi --session <id>` |
| `--resume <session-id>`（指定会话） | `pi --session <id>` 或 `pi --session-id <id>` |
| ACP / 双向 JSON 协议 | `pi --mode rpc` + RpcClient |

---

## 3. 安装与前置

官方 Quickstart（文档原文）：

```bash
# macOS / Linux 安装器（锁定依赖，用 pi update 升级）
curl -fsSL https://pi.dev/install.sh | sh

# 或者 npm（需要 Node.js >= 22.19，不锁定传递依赖）
npm install -g --ignore-scripts @earendil-works/pi-coding-agent

# Nix
nix profile add github:earendil-works/pi/stable

# 验证
pi --version
```

要点：

- 需要在**目标工作目录**里运行；工作目录同时决定项目配置、资源发现和**会话分组**（对 `-c` 至关重要）。
- 需要先配置模型凭据：交互式里 `/login`，或用环境变量 / `/model` 选择。无头脚本建议在执行前先做一次凭据健康检查：

```bash
pi auth check --provider anthropic --json
# 输出 ready / not_ready / invalid，退出码 0 / 1 / 2
```

`pi auth` 相关子命令（都可以无头调用，适合 CI 前置校验）：

| 命令 | 作用 |
| --- | --- |
| `pi auth check` | 输出 `ready`/`not_ready`/`invalid`，退出码 0/1/2；`--json` 结构化、`--credentials` 带凭据、`--no-refresh` 不刷新 OAuth、`--min-expiry 30m` 校验剩余有效期 |
| `pi auth print-api-key` | 打印解析后的 API key |
| `pi auth print-bearer-token` | 打印解析后的 OAuth bearer token |

---

## 4. 三种无头模式对比

| 维度 | Print (`-p/--print`) | JSON (`--mode json`) | RPC (`--mode rpc`) |
| --- | --- | --- | --- |
| 输入 | 命令行消息、`@file`、管道 stdin | 同 Print | stdin 上的 JSONL 命令 |
| 输出 | 最终助手文本 → stdout，诊断 → stderr | 会话头 + 事件流 → stdout | 响应 + 事件 → stdout |
| 生命周期 | 跑完退出 | 跑完退出 | 长驻，直到 shutdown |
| 中途事件 | 不暴露 | 全量暴露 | 全量暴露 |
| 失败信号 | 非零退出码（error / aborted / length） | **不保证**非零，需要检查事件 | 看响应 + 事件 |
| `@file` 参数 | 支持 | 支持 | **拒绝**（文档明确） |
| 会话持久化 | 支持（除 `--no-session`） | 支持 | 支持 |
| 典型场景 | CI、命令替换、Agent 工具链 | 进度可视化、审计、逐 token 渲染 | IDE/GUI 后端、多轮双向编排 |

> 「无头自动降级」：文档说明，当 stdin **或** stdout 被重定向、且没有显式选 JSON/RPC 时，Pi 会**自动进入 print mode**。所以 `echo hi | pi` 就已经是无头了。

---

## 5. Print 模式（最常用的「CLI 直接提问」）

### 5.1 基本用法

```bash
# 最简单的无头提问
pi -p "Summarize this repository"

# 管道输入（内容会拼到第一个 prompt 前面）
git diff | pi -p "Review this change"

# 显式指定长选项
pi --print "解释 @src/main.ts 的作用"
```

文档原文的输入规则：

| 输入形态 | 行为 |
| --- | --- |
| `message` 位置参数 | 作为初始 prompt |
| `@path` | 把文本文件或图片加入第一个 prompt |
| 管道 stdin | 内容**前置**到第一个 prompt |
| `--` | 终止选项解析，让 prompt 能以 `-` 开头 |

`@path` 从**当前工作目录**解析。

### 5.2 输出与退出码（无头自动化的关键）

文档原文语义：

- Print 模式把**最终助手文本**写到 stdout，然后退出；中间事件不暴露。
- 错误写到 **stderr**。
- 最终回答的 stop reason 为 error 或 aborted → **非零退出码**。
- 回答在模型输出 token 上限被截断（length stop reason）→ 仍然会把**部分文本**写到 stdout、往 stderr 写警告，并返回**非零退出码**。
- `--mode text` 只是选择文本输出界面；**在 stdin/stdout 都是终端时它不会强制一次性退出**，要一次性必须用 `--print`。

因此脚本判定的正确姿势：

```bash
if ! out=$(pi -p "检查代码并给出结论" 2>err.log); then
  echo "Pi 运行失败或被截断"; cat err.log; exit 1
fi
echo "$out"
```

### 5.3 常用参数组合（都在无头模式下生效）

```bash
# 限定工具白名单（只读审计场景）
pi -p --tools read,grep,find,ls "Review this project"

# 关闭所有工具，纯文本推理
pi -p --no-tools "解释这段报错：$(cat err.log)"

# 关掉扩展/MCP/技能，追求可复现
pi -p -ne --no-mcp -ns "生成一份提交信息"

# 指定模型 + 思考等级
pi -p --model sonnet:high "分析这段 diff"

# 追加系统提示（可重复）
pi -p --append-system-prompt ./instructions.md "按规范重构 @a.ts"

# 替换系统提示
pi -p --system-prompt "你是一名安全审计员" "审查 @auth.ts"

# 信任项目本地配置（无头无人值守时需要）
pi -p -a "执行项目的检查脚本"
```

> `-a/--approve`（信任项目本地配置与资源）与 `-na/--no-approve` 都属于「项目信任」，注意它**不是沙箱**：官方 Security 页明确「Project trust controls which project resources Pi loads, but it does not sandbox tool calls」。无人值守前务必读 Security。

---

## 6. JSON 模式（结构化输出）

### 6.1 用法

```bash
pi --mode json "Inspect this repository" > events.jsonl
```

文档原文要点：

- 第一条记录恒为**会话头（session header）**，之后是事件流，跑完退出。
- 这是**事件流**，不是「一个 JSON 结果」，也不约束模型回答的格式。
- 所有 prompt 必须在启动时给出；进程不会接受后续命令（要双向就用 RPC）。
- **失败的助手回答也会出现在事件流里，但不会自动产生非零退出码**（只有调用本身抛错才非零）——所以「退出码 0」≠「任务成功」。
- stdout 只放 JSONL，诊断/日志走 stderr。

### 6.2 会话头长这样（含会话 ID）

```json
{"type":"session","version":3,"id":"uuid","timestamp":"2024-12-03T14:00:00.000Z","cwd":"/path"}
```

> 这意味着：**JSON 模式可以在第一次运行后把 `id` 抓出来，后续用 `--session <id>` 精确恢复**，无需依赖 `-c` 的「最近一次」语义。

### 6.3 主要事件

| 事件 | 关键字段 | 含义 |
| --- | --- | --- |
| `agent_start` / `agent_end` | `messages`、`willRetry` | 一次低层 agent 运行的开始/结束（可能还有重试、压缩、排队） |
| `agent_settled` | `aborted` | Pi 不会再有自动后续工作——**真正可以认为「跑完了」** |
| `turn_start` / `turn_end` | `message`、`toolResults` | 一轮助手回复 + 其工具调用 |
| `message_start` / `message_end` | `message` | 消息开始/结束，`message_end.message` 是权威值 |
| `message_update` | `usage`、`assistantMessageEvent` | 增量 delta（`text_delta`/`thinking_delta`/`toolcall_delta` 等） |
| `tool_execution_start/update/end` | `toolCallId`、`args`、`result`、`isError`、`durationMs` | 工具生命周期 |
| `queue_update` | `steering`、`followUp` | 排队消息变化 |
| `compaction_start` / `compaction_end` | `reason`、`result` | 上下文压缩（`manual`/`threshold`/`overflow`） |
| `auto_retry_start` / `auto_retry_end` | `attempt`、`errorMessage` | 自动重试 |
| `session_info_changed` | `name` | 会话名变化 |
| `entry_appended`、`thinking_level_changed` | — | 扩展条目 / 思考等级变化 |

### 6.4 解析注意事项（文档明确）

- **严格 JSONL 分帧**：每条记录一行、以 `\n` 结束；只在 LF 上切分，可去掉前面可选的 `\r`。Unicode 行/段分隔符（`\u2028`/`\u2029`）在 JSON 字符串里合法，**不是**记录边界。
- **不要用 Node.js 的 `readline`**（它会把上面的 Unicode 分隔符也当换行）——用字节流/UTF-8 解码后按 LF 切。
- 必须**持续读 stdout**，读得慢会因管道缓冲填满而卡住 Pi。
- `message_update` 是**纯增量**，要自己按 `contentIndex` 拼；收到 `text_end`/`toolcall_end`/`message_end` 时用权威内容覆盖。

### 6.5 常用 jq 片段

```bash
# 只打印已完成的助手消息
pi --mode json "List files" 2>/dev/null | jq -c 'select(.type == "message_end")'

# 取最终助手文本
pi --mode json "总结仓库" 2>/dev/null \
  | jq -r 'select(.type=="message_end" and .message.role=="assistant")
           | .message.content[]? | select(.type=="text") | .text'

# 抓会话 ID（供后续 --session 恢复）
SID=$(pi --mode json "开始一个新任务" 2>/dev/null | head -1 | jq -r '.id')

# 等真正结束
pi --mode json "长任务" 2>/dev/null | jq -c 'select(.type=="agent_settled")'
```

PowerShell 版本：

```powershell
$sid = (pi --mode json "开始一个新任务" 2>$null | Select-Object -First 1 | ConvertFrom-Json).id
pi -p --session $sid "继续刚才的任务"
```

---

## 7. RPC 模式（长驻进程控制）

```bash
pi --mode rpc --no-session
```

文档原文要点：

- stdin 写 JSON 命令，stdout 出 JSON 响应/事件，**每条一行**（严格 JSONL，本页与 JSON 页共用事件定义）。
- 需要关联的命令加 `id`，响应会回带同一个 `id`。
- `prompt` 响应成功只表示「已接受/排队/处理」，**不代表跑完**；要判断完成请消费事件直到 `agent_settled`。
- RPC 模式**拒绝 `@file` 参数**。
- RPC 没有 session header 记录，取当前会话用 `get_state`。
- Node/TypeScript 集成优先用 `RpcClient`（`@earendil-works/pi-coding-agent`），`RpcClient.promptAndWait()` 会先挂监听再发 prompt，避免竞态。
- 只能交互式用的 TUI 内建命令（`/settings`、`/hotkeys` 等）**不会**出现在 `get_commands`，也不该通过 `prompt` 发送。

### 7.1 与会话恢复直接相关的 RPC 命令

| 命令 | 参数 | 用途 |
| --- | --- | --- |
| `get_state` | — | 返回 `sessionFile`、`sessionId`、`sessionName`、`messageCount`、模型、流状态等 |
| `switch_session` | `sessionPath` | **切换到另一个会话文件**（可按 `session_before_switch` 扩展事件被取消） |
| `new_session` | 可选 `parentSession` | 开新会话（可记录父会话） |
| `fork` | `entryId` | 从某条历史 user 消息分叉，返回该消息文本 |
| `clone` | — | 复制当前分支为新会话 |
| `get_fork_messages` | — | 列出可分叉的 user 消息（`entryId` + `text`） |
| `get_entries` | 可选 `since` | 按追加顺序取条目；`entryId` 可做**持久游标**（跨客户端重启有效），含压缩前历史与废弃分支 |
| `get_tree` | — | 取整棵树（`{entry, children, label?}`），附 `leafId` |
| `get_session_stats` | — | 消息数、工具调用数、token 用量、cost、`contextUsage` |
| `export_html` | 可选 `outputPath` | 导出会话 HTML |
| `set_session_name` | `name` | 设置显示名（也支持启动时 `-n`） |

示例：在一个长驻 RPC 进程里「恢复上次会话」

```jsonc
// 1) 启动时就恢复：pi --mode rpc --continue   或   pi --mode rpc --session <id>
// 2) 运行中切到另一个会话文件：
{"id":"r1","type":"switch_session","sessionPath":"C:/Users/me/.pi/agent/sessions/--D--project-demo--/2026-10-24T01-50-25-586Z_headless-demo-1.jsonl"}
// → {"id":"r1","type":"response","command":"switch_session","success":true,"data":{"cancelled":false}}

// 3) 确认当前会话
{"type":"get_state"}
// → data.sessionFile / data.sessionId / data.messageCount ...

// 4) 发问
{"id":"r2","type":"prompt","message":"继续把我们刚才的结论整理成清单"}
```

> 注意：`switch_session` 收的是**会话文件路径**，不是 ID。想按 ID 恢复，要么启动参数用 `--session <id>`，要么先用 `get_state` / 目录遍历拿到文件路径。

---

## 8. 会话是怎么存的（恢复的前提）

### 8.1 存储位置与命名（文档 + 实测一致）

```
~/.pi/agent/sessions/--<path>--/<timestamp>_<session-id>.jsonl
```

- `<path>`：把工作目录去掉前导分隔符，并把 `/`、`\`、`:` 替换为 `-`。
- `<session-id>`：默认 UUID；可用 `--session-id` 指定自定义 ID。
- 更新时间戳前缀是**创建时间**，改的是文件内容。

实测（Windows，工作目录 `D:\project\simple-ai-team`）：

```
C:\Users\<user>\.pi\agent\sessions\--D--project-simple-ai-team--\2026-10-24T01-50-25-586Z_headless-demo-1.jsonl
C:\Users\<user>\.pi\agent\sessions\--D--project-simple-ai-team--\2026-10-24T01-50-12-077Z_01a16b99-ec6d-7759-...jsonl
```

覆盖存储位置的优先级（高 → 低）：

1. `--session-dir <dir>`
2. `PI_CODING_AGENT_SESSION_DIR` 环境变量
3. `sessionDir` 设置项

配置文件根目录可用 `PI_CODING_AGENT_DIR` 覆盖（默认 `~/.pi/agent`）。

### 8.2 文件结构要点

- 纯 JSONL：每行一个对象，带 `type` 字段。
- 第一行是 `SessionHeader`：`{"type":"session","version":3,"id":"<uuid>","timestamp":"...","cwd":"..."}`；fork/clone 产生的会话多一个 `parentSession` 字段。
- 其余条目是**树**：`{type, id, parentId, timestamp, ...}`（`id` 通常是 8 位 hex，也可能回退为完整 UUID）。
- 版本：v1 线性（加载时自动迁移）、v2 引入 `id/parentId` 树、v3 把 `hookMessage` 角色改名为 `custom`；加载时自动升到 v3。
- **删除会话** = 删对应的 `.jsonl` 文件；交互式里也可在 `/resume` 中选中后按 `Ctrl+D` 确认删除（有 trash CLI 时走回收站）。

### 8.3 模型实际看到什么

Pi 只把**当前分支（active branch）**发给模型，不是文件里所有分支。再叠加系统提示、发现的上下文文件（AGENTS.md/CLAUDE.md 等）、已声明工具、已加载技能描述。

---

## 9. 恢复上次会话：核心章节

### 9.1 参数总表（全部来自 CLI 参考页）

| 参数 | 作用 | 无头场景说明 |
| --- | --- | --- |
| `-c, --continue` | 继续**当前项目**最近一次会话 | 直接可用，`pi -p -c "..."`（**已实测**） |
| `-r, --resume` | 打开会话选择器 | 交互式 UI，无头不适用 |
| `--session <path\|id>` | 按文件路径 / 完整 ID / **部分 ID** 打开；优先在当前项目搜索，跨项目命中会**提示是否 fork** | 无头可用；跨项目命中时那个「提示」在无 TTY 下行为需谨慎（推断） |
| `--session-id <id>` | 打开**精确的项目会话 ID**，不存在则创建 | **脚本首选**：幂等、可预测（已实测） |
| `--fork <path\|id>` | 把已有会话 fork 成当前项目的新会话 | 无头可用，适合「在历史基础上换方向」 |
| `--session-dir <dir>` | 覆盖存储与查找目录（优先级最高） | 无头可用，适合隔离 CI 运行 |
| `--no-session` | 内存会话，不落盘 | **不可恢复**，慎用于需要续聊的场景 |
| `-n, --name <name>` | 会话显示名 | 配合 `--session-id`，便于人在 `/resume` 里认出 |

约束（文档明确）：

- 会话 ID 必须以**字母或数字开头和结尾**；允许字母、数字、`.`、`_`、`-`。
- `--fork` 不能与 `--session`、`--continue`、`--resume`、`--no-session` 同用。
- `--session-id` 不能与 `--session`、`--continue`、`--resume` 同用；可与 `--fork` 组合来指定新 ID。

### 9.2 三种恢复方式怎么选

**A. 人在终端里接着聊（最简单）**

```bash
pi -c            # 继续本项目最近一次会话（进入交互式）
pi -p -c "继续"   # 无头：读上下文、答一次、退出
```

要点：`-c` 的「最近一次」是按**工作目录分组**判定的。所以脚本里必须 `cd` 到同一个项目目录，否则会命中另一个项目的会话，或者新建一个。

**B. 按 ID / 路径精确打开（可复现）**

```bash
# 完整 ID、部分 ID 或绝对文件路径都行
pi -p --session 01a16b99 "把刚才的结论整理成表格"
pi -p --session "C:/Users/me/.pi/agent/sessions/--D--project-demo--/2026-10-24T01-50-12-077Z_01a16b99-....jsonl" "..."
```

**C. 固定 ID 幂等续写（自动化首选）**

```bash
# 第一次：创建（不存在时会告警「No project session found with id ...; creating a new session with that id.」）
pi -p --session-id my-task-001 --name "my task" "开始处理需求文档"

# 之后任意时刻：同一个 ID 即续写同一会话
pi -p --session-id my-task-001 "第二步：列出风险点"
```

优点：不依赖「最近一次」的时间顺序，不受别的任务插队影响；缺点：ID 需要自己保证唯一/有意义。

### 9.3 会话 ID 从哪来

| 场景 | 获取方式 |
| --- | --- |
| JSON 模式 | 第一条 `{"type":"session","id":"..."}` 记录（**已实测**） |
| RPC 模式 | `get_state` → `data.sessionId` / `data.sessionFile` |
| 交互式 | `/session` 显示当前会话文件、ID、消息数、token 用量、cost |
| 文件系统 | 遍历 `~/.pi/agent/sessions/--<cwd>--/`，文件名 `*_<id>.jsonl` |
| 自己指定 | `--session-id <id>` |

### 9.4 「恢复上次会话」的完整推荐流程

```bash
#!/usr/bin/env bash
set -euo pipefail
cd /path/to/project            # 必须固定工作目录（决定会话分组）
SID="nightly-review-2026-10-24"   # 也可以从文件读

# 1) 前置：确认模型可用（退出码 0/1/2）
pi auth check --provider anthropic >/dev/null

# 2) 第一轮（存在同 ID 会话时不会重置上下文）
pi -p --session-id "$SID" -n "nightly review" "收集昨天以来的改动摘要" > step1.txt

# 3) 第二轮：同一会话继续
pi -p --session-id "$SID" "基于上面的摘要，输出待修问题清单" > step2.txt

# 4) 需要留档时导出
pi --export "$(ls -t ~/.pi/agent/sessions/--*--/*"$SID".jsonl | head -1)" review.html
```

Windows PowerShell 等价写法：

```powershell
Set-Location D:\project\simple-ai-team
$sid = "nightly-review"
pi -p --session-id $sid "收集昨天以来的改动摘要" | Out-File step1.txt
pi -p --session-id $sid "基于上面的摘要，输出待修问题清单" | Out-File step2.txt
$f = Get-ChildItem -Recurse "$env:USERPROFILE\.pi\agent\sessions" -Filter "*_$sid.jsonl" |
     Sort-Object LastWriteTime -Descending | Select-Object -First 1
pi --export $f.FullName review.html
```

### 9.5 上下文压缩对「恢复」的影响

- 恢复会话 ≠ 全量重放。模型只收到**当前分支**；接近上下文窗口时 Pi 会自动压缩（compaction）：加一条摘要 + 保留近期消息，**不删除原始条目**。
- 压缩可能因 provider 不可用而失败；修好后可 `/compact` 重试（交互式）。会话文件里 `compaction_start/end` 事件会出现在 JSON 事件流中。
- 因此「恢复很久以前的会话」时，早期细节可能只以摘要形式存在；关键决策建议通过 `--append-system-prompt`、AGENTS.md 或显式再贴一次来保证不丢。

---

## 10. 交互式下的分支与切换（对照参考）

即便主任务是写脚本，这些概念能帮你理解「会话树」，也是排查恢复问题的抓手。

| 动作 | 结果 | 何时用 |
| --- | --- | --- |
| `/resume` | 打开会话选择器（可搜索、重命名、删除、改排序、只看命名会话） | 人选择恢复哪个 |
| `/new` | 开新会话 | 换话题 |
| `/tree` | 在当前会话文件内移动 | 相关备选方案应留在一起 |
| `/fork` | 从更早的 user 消息创建**新会话** | 备选方案要独立成工作线 |
| `/clone` | 把当前分支复制成**新会话** | 要一份当前状态的副本 |
| `/name`、`/session` | 命名 / 查看会话文件、ID、消息数、token、cost | 定位与核对 |
| `/compact` | 手动压缩上下文（可附加指令） | 上下文紧张 |
| `/export`、`/share` | 导出 HTML/JSONL、上传生成查看链接 | 留档、协作 |
| `/bug [描述]` | 生成私有问题报告（可含会话记录） | 上报缺陷 |

`/tree` 的交互细节：选中一条 user 消息会把它的文本放回编辑器，编辑并提交即产生另一条分支；选中助手回复或其他条目则在该条目之后继续，编辑器为空。离开分支时，Pi 可以**对被放弃的分支生成摘要**并挂到进入的分支上——这就是 `compaction` 之外的「分支摘要」。

> 安全提示（官方原文语义）：导出的会话和 `/share`、`/bug` 内容可能包含 prompt、模型回答、工具参数、命令输出、文件内容，**分享前先检查**。

---

## 11. 实测记录（pi 0.87.1 / Windows）

以下命令均在本机真实执行，用于验证文档结论。

**1）无头单次提问**

```powershell
PS> pi -p "Reply with exactly: OK"
OK
```

**2）`-c` 在 print 模式下恢复上一次会话（关键验证）**

```powershell
PS> pi -p -c "What did I just ask you to reply with? Answer in one short sentence."
You asked me to reply with exactly "OK".
```

结论：**`-c` 与 `-p` 可以组合，且能读到上一次 `pi -p` 的上下文。**

**3）用固定 `--session-id` 创建会话**

```powershell
PS> pi -p --session-id headless-demo-1 --name "headless demo" "Remember the code word: BLUE-HARBOR. Just acknowledge."
Warning: No project session found with id 'headless-demo-1'; creating a new session with that id.
Acknowledged. BLUE-HARBOR.
```

**4）同一 `--session-id` 续接**

```powershell
PS> pi -p --session-id headless-demo-1 "What is the code word? Reply with just the code word."
BLUE-HARBOR
```

结论：**固定 ID 幂等续写成立**；「不存在则创建」的告警走 stderr。

**5）JSON 模式首行即会话头，可用于抓 ID**

```powershell
PS> pi --mode json --session-id headless-demo-1 "Reply with: ok" 2>$null | Select-Object -First 1
{"type":"session","version":3,"id":"headless-demo-1","timestamp":"2026-10-24T01:50:25.586Z","cwd":"D:\\project\\simple-ai-team"}
```

**6）部分 ID 也能精确恢复（无需完整 ID）**

```powershell
PS> pi -p --session headless-demo "What is the code word?"
BLUE-HARBOR
```

**7）`--export` 在无头模式下直接把会话导成 HTML**

```powershell
PS> pi --export "$env:USERPROFILE\.pi\agent\sessions\--D--project-simple-ai-team--\2026-10-24T01-50-25-586Z_headless-demo-1.jsonl" "$env:TEMP\pi-export-test.html"
Exported to: C:\Users\<user>\AppData\Local\Temp\pi-export-test.html
```

**8）落盘位置**

```powershell
PS> Get-ChildItem -Recurse "$env:USERPROFILE\.pi\agent\sessions" -Filter *.jsonl |
    Sort-Object LastWriteTime -Descending | Select-Object -First 2 FullName
C:\Users\<user>\.pi\agent\sessions\--D--project-simple-ai-team--\2026-10-24T01-50-25-586Z_headless-demo-1.jsonl
C:\Users\<user>\.pi\agent\sessions\--D--project-simple-ai-team--\2026-10-24T01-50-12-077Z_01a16b99-ec6d-7759-....jsonl
```

> 顺带发现：本机 `pi --help` 里 `--tui-mode` 写的是 `regular (default)`，而文档页写 `fullscreen (default)`。属于版本差异，不影响无头用法；拿不准时以 `pi --help` 为准。

---

## 12. 完整实战示例

### 12.1 CI 里做一次「只读审查」，失败即失败

```bash
#!/usr/bin/env bash
set -euo pipefail
cd "$CI_PROJECT_DIR"

pi auth check --provider anthropic >/dev/null || { echo "凭据未就绪"; exit 2; }

if ! pi -p -a \
    --tools read,grep,find,ls \
    --session-dir "$CI_PROJECT_DIR/.pi-ci-sessions" \
    --session-id "ci-$CI_PIPELINE_ID" \
    "审查本次改动的安全风险，只输出结论清单" > review.txt 2>review.err; then
  echo "Pi 执行失败（见 review.err）"; cat review.err; exit 1
fi

cat review.txt
```

要点：用 `--session-dir` 把 CI 会话隔离到工作区；用 `--session-id` 让**同一 pipeline 的重试能续上同一会话**；只给只读工具，避免无人值守改文件。

### 12.2 多轮「无头对话」脚本（带 JSON 进度）

```bash
#!/usr/bin/env bash
set -euo pipefail
SID="refactor-$(date +%Y%m%d)"

run() {  # run <prompt>
  pi --mode json --session-id "$SID" "$1" 2>/dev/null \
    | jq -r 'select(.type=="message_end" and .message.role=="assistant")
             | .message.content[]? | select(.type=="text") | .text'
}

run "扫描仓库，列出 3 个最值得重构的模块" | tee plan.txt
run "针对第 1 个模块给出可执行的改造步骤"   | tee steps.txt
```

### 12.3 从历史会话分叉（保留原历史）

```bash
# 原会话保持不动，新会话以它为父
pi -p --fork 01a16b99 "换一个方案：改用事件驱动重写这一部分"
```

### 12.4 恢复 + 导出留档

```bash
pi -c            # 交互式接着上次聊
# 结束后在 Pi 里：/export  或  /share
# 非交互式：
pi --export ~/.pi/agent/sessions/--home-me-proj--/2026-10-24T01-50-25-586Z_headless-demo-1.jsonl ./session.html
```

---

## 13. 最佳实践

1. **自动化里优先 `--session-id`，不要依赖 `-c`**：`-c` 是「本项目最近一次」，多个任务并发或中途跑过别的命令就会串味；固定 ID 幂等、可审计、可重试。
2. **始终固定工作目录**：会话按 cwd 分组，`cd` 错了就等于换了一个会话空间。
3. **给会话命名**：`--session-id task-x -n "task x"`，人回到 `/resume` 时能一眼认出。
4. **区分「接受」与「完成」**：JSON/RPC 用 `agent_settled` 判定结束，别用 `agent_end`。
5. **不要只看退出码**：JSON 模式失败的助手回答也是退出码 0；要么检查 `message_end.message.stopReason`，要么切 print 模式拿退出码。
6. **stdout 只放协议数据**：脚本里把 stderr 单独收集（`2>err.log`），否则告警会污染解析。
7. **CI 用独立 `--session-dir`**：避免污染本地 `~/.pi/agent/sessions`，也便于缓存/清理。
8. **需要「一次性、无痕」就用 `--no-session`**：但要清楚它不可恢复。
9. **无人值守前读 Security**：项目信任不是沙箱；用 `--tools` 白名单 + 只读工具收窄权限面。
10. **长期会话注意压缩**：关键决定写进 AGENTS.md / `--append-system-prompt`，别指望几十轮前的原话还在活跃上下文里。

---

## 14. 限制与坑位清单

| 坑 | 说明 / 规避 |
| --- | --- |
| 以为有 `--headless` | 没有；用 `-p`、`--mode json`、`--mode rpc` |
| `-r/--resume` 用在脚本里 | 它是交互式选择器；脚本用 `-c` 或 `--session` |
| `-c` 命中错会话 | 会话按 cwd 分组；脚本里显式 `cd`，或改用具名 `--session-id` |
| `--session-id` 与 `-c`/`--session`/`-r` 同用 | 文档明确不允许 |
| `--fork` 与会话选择类参数同用 | 文档明确不允许 |
| 会话 ID 含非法字符 | 只能字母数字及 `.` `_` `-`，且首尾必须是字母/数字 |
| `--session` 跨项目命中 | 会「提示是否 fork」；无头无 TTY 时行为不确定（推断），建议显式传绝对路径 |
| RPC 传 `@file` | RPC 模式拒绝 `@file` 参数 |
| `--mode text` 以为是一发即走 | 终端下仍会开 TUI；要一次性必须 `-p/--print` |
| JSON 模式输出被日志污染 | 日志走 stderr；脚本里 `2>err.log` / `2>$null` |
| 用 `readline` 解析事件流 | 会被 `\u2028/\u2029` 切断；按 LF 切字节流 |
| 读得慢导致 Pi 卡住 | 持续消费 stdout，别让管道缓冲填满 |
| 认为退出码 0 = 成功 | JSON 模式失败回答仍退出 0；检查事件/`stopReason` |
| 以为恢复=全量重放 | 只发当前分支，且可能已被压缩成摘要 |
| 忘了会话会落盘 | 敏感内容会留在 `~/.pi/agent/sessions`；必要时 `--no-session` 或删 `.jsonl` |
| 并发同 `--session-id` 写同一文件 | 官方未承诺并发写入语义（推断），同一会话请串行 |
| `--tui-mode` 默认值 | 文档写 fullscreen，本机 0.87.1 帮助写 regular；以 `pi --help` 为准 |

---

## 15. 资料索引

| 主题 | 链接 |
| --- | --- |
| 文档总览 | https://pi.dev/docs/latest |
| 快速开始（安装/登录） | https://pi.dev/docs/latest/quickstart |
| 命令行参考（全部参数） | https://pi.dev/docs/latest/cli |
| CLI 集成（四种模式选型） | https://pi.dev/docs/latest/cli-integration |
| 会话与上下文（续接/分叉/压缩） | https://pi.dev/docs/latest/sessions |
| JSON 事件流参考 | https://pi.dev/docs/latest/json |
| RPC 协议 | https://pi.dev/docs/latest/rpc |
| RPC 命令集（含 session 管理） | https://pi.dev/docs/latest/rpc-commands |
| 会话文件格式（路径/树/版本） | https://pi.dev/docs/latest/session-format |
| 压缩与分支摘要 | https://pi.dev/docs/latest/compaction |
| 设置（sessionDir、defaultTools 等） | https://pi.dev/docs/latest/settings |
| 环境变量（`PI_CODING_AGENT_SESSION_DIR` 等） | https://pi.dev/docs/latest/environment-variables |
| 安全（项目信任≠沙箱） | https://pi.dev/docs/latest/security |
| 终端使用（交互式能力） | https://pi.dev/docs/latest/usage |
| SDK | https://pi.dev/docs/latest/sdk |
| 源码（文档 markdown） | https://github.com/earendil-works/pi/tree/main/packages/coding-agent/docs |
