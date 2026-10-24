# ai-team：AI 团队调度器（第一期）

Pi 当项目经理，CodeBuddy 当开发，调度器负责传话、判状态、落文件、留日志。
一条命令跑完：**需求 → PM 产出文档 → 开发实现 → PM 检查 → 打回修复 → 再检查 → 交付**。

第一期只做后端命令行，不做 Web 界面，不做 HTML 原型环节。

## 1. 它到底怎么"通讯"

三个铁律：

1. **agent 之间不直接通讯**，一切经调度器转发。
2. **对话会遗忘，文件才是事实**：所有结论落盘成文件，调度器只认文件。
3. **记忆靠会话 ID**：PM 全程同一个 `--session-id`；开发首次调用记下 `session_id`，打回时 `--resume` 续聊。

```
你 ──命令──> ai-team 调度器 ──spawn──> Pi（PM）
                    │            └──spawn──> CodeBuddy（开发）
                    └── 共享工作区 workspace/<task-id>/（文件即事实）
```

## 2. 环境要求

| 依赖 | 说明 |
|---|---|
| Rust | 1.85+（本项目用 edition 2024，本机 1.99.1） |
| Node.js | 18.20+（两个 CLI 都靠它跑） |
| `pi` | 项目经理 CLI，`pi --version` 能输出版本 |
| `codebuddy` | 开发 CLI，`codebuddy --version` 能输出版本 |

首次使用先自检（不消耗模型额度）：

```powershell
cd backend
cargo run -- doctor
```

它会打印：两个 CLI 最终会执行的完整命令、是否能启动、模型配置、工作区是否可写。

## 3. 跑一次

```powershell
cd backend

# 方式一：直接给需求文本
cargo run -- run --requirement "做一个单文件待办事项网页，支持新增/完成/删除/筛选，数据存 localStorage"

# 方式二：从文件读（推荐，长度不受限）
cargo run -- run --requirement-file ..\workspace\my-requirement.md

# 方式三：从标准输入粘贴（Ctrl+Z 回车结束）
cargo run -- run
```

跑完控制台会给出：

```
━━━━━━ 交付完成 ━━━━━━
[调度器] 任务：task-20261024-104336（...）
[调度器] 任务目录：...\workspace\task-20261024-104336
[调度器] 代码：code/（3 个文件，12.4 KB）；打回 0 次
[调度器] 检查报告：report/REVIEW-1.md
[调度器] 交付摘要：report/DELIVERY.md
[调度器] 时间线：logs/timeline.md
```

退出码：`0` 交付完成，`3` 已暂停（需人工介入），`1` 调度器自身错误。

## 4. 任务目录长什么样

```
workspace/task-20261024-104336/
├── input/REQUIREMENT.md      # 你给的原始需求（调度器写）
├── docs/
│   ├── REQUIREMENT.md        # 需求文档（PM 写）
│   ├── ACCEPTANCE.md         # 验收标准，AC-1 起编号（PM 写）
│   └── HANDOFF.md            # 技术建议与边界（PM 写）
├── code/                     # 代码（开发写）
├── report/
│   ├── REPORT.md             # 开发完成报告（开发写）
│   ├── REVIEW-1.md           # 第 1 次检查报告（PM 写）
│   ├── REVIEW-2.md           # 打回后才出现
│   └── DELIVERY.md           # 交付摘要（调度器写）
├── logs/
│   ├── docs-1.jsonl          # PM 原始事件流
│   ├── dev-1.jsonl           # 开发原始事件流
│   ├── fix-1.jsonl           # 打回修复事件流
│   ├── *.prompt.md           # 每次调用实际发给模型的提示词（可复盘）
│   ├── *.stderr.log          # 各环节 stderr
│   ├── timeline.md           # 中文动作时间线（谁、何时、读了什么、改了什么、跑了什么）
│   └── scheduler.log         # 调度器日志
├── logs/task.txt             # 任务标题
└── state.json                # 状态台账（含会话 ID、打回次数、迁移历史）
```

验收就看三样：`docs/ACCEPTANCE.md`（靶子）、`code/`（实现）、`report/REVIEW-*.md`（PM 的逐条判定）。

## 5. 常用命令

```powershell
# 列出所有任务
cargo run -- list

# 看某个任务（省略任务 ID 则看最新的）
cargo run -- show
cargo run -- show task-20261024-104336 --tail 60
```

`show` 会打印状态、打回次数、两个会话 ID、产物是否齐备、最近状态迁移、时间线尾部。

调试用（不对外暴露，`--help` 里看不到）：

```powershell
# 强制前 1 次检查判 FAIL，用来验证「打回 → 续聊修复 → 再检查」链路
# 会在 report/REVIEW-1.md 末尾追加一段明确标注的「调度器模拟打回项」
cargo run -- run --requirement-file ..\workspace\simple-requirement.md --simulate-reject 1 --max-reject 2
```

## 6. 配置（`backend/config.json`）

```json
{
  "workspaceRoot": "../workspace",
  "pm": {
    "command": "pi",
    "model": "shangtang/glm-5.2",
    "timeoutMinutes": 20,
    "extraArgs": []
  },
  "dev": {
    "command": "codebuddy",
    "model": "deepseek-v4.1-flash",
    "timeoutMinutes": 60,
    "extraArgs": []
  },
  "maxRejectCount": 5,
  "artifactRetry": 2
}
```

| 字段 | 作用 |
|---|---|
| `workspaceRoot` | 任务根目录，相对配置文件所在目录解析 |
| `pm.command` / `dev.command` | 启动命令，可写字符串（`"pi"`）或数组（`["node", "C:/.../bin/codebuddy"]`） |
| `pm.model` / `dev.model` | 每次调用显式传 `--model`，留空则用 CLI 自己的默认模型 |
| `timeoutMinutes` | 单次调用超时，超时杀进程树并暂停 |
| `extraArgs` | 追加到命令行的额外参数（高级用法） |
| `maxRejectCount` | 打回上限，超过进入「已暂停」 |
| `artifactRetry` | 文档不合格时的补齐重试次数 |

命令行还能临时覆盖：`--config 另一个配置.json --workspace D:\其他目录 --max-reject 3`。

## 7. 判断规则（为什么它不会"听 AI 说自己做完了"）

| 环节 | 完成判定 |
|---|---|
| 文档产出 | `docs/` 三份文件都存在、≥80 字节，`ACCEPTANCE.md` 至少有一个 `- AC-<数字>：` 条目 |
| 开发完成 | 退出码 0 **且** `report/REPORT.md` 存在 |
| 检查结论 | `report/REVIEW-n.md` 里的 `CHECK: PASS/FAIL`，取不到再回退模型最后输出；再取不到就补发一次，仍无结论 → 暂停 |
| 交付 | 由调度器自己写 `report/DELIVERY.md`，不交给 AI |

任何自动处理不了的情况（进程崩溃、超时、产物缺失、结论解析失败、打回超限）都会停在「已暂停」，控制台写明原因，`state.json` 里留 `lastError`。

## 8. 常见问题

**Q：`codebuddy` 提示 `Cannot find module './no-orphans.cjs'` 或版本号是 `unknown`？**
全局 npm 安装不完整，重装即可：

```powershell
npm install -g @tencent-ai/codebuddy-code@latest
codebuddy --version   # 应输出具体版本号
```

**Q：doctor 说找不到命令，但终端里能跑？**
把 `command` 改成绝对路径，或数组形式：

```json
"dev": { "command": ["node", "C:/Users/you/AppData/Roaming/npm/node_modules/@tencent-ai/codebuddy-code/bin/codebuddy"] }
```

**Q：PM 检查总是不通过 / 越修越差？**
看 `report/REVIEW-n.md` 和 `logs/*.prompt.md`。常见原因是验收标准写得太虚（无法客观判定），可以在需求里明确"必须能通过什么命令验证"。

**Q：任务停在「已暂停」怎么办？**
修掉原因后直接重新 `run` 一次；第一期不做断点恢复（`state.json` 里保留了完整迁移历史，便于排查）。

**Q：为什么开发把文件写到 `test/` 而不是 `code/`？**
这是 agent 的自由发挥。提示词已要求代码放 `code/`，但无法强制；PM 检查时会对照 `code/` 判定。后续版本会加目录约束校验。

## 9. 端口与进程安全约定

开发 agent 以 `-y --permission-mode bypassPermissions` 运行，**拥有本机命令执行权限**。提示词里已写入下列硬约束：

- 端口由 PM 在 `docs/HANDOFF.md` 中指定；
- 分配规则：从 **10000** 起、每次 **+10**（10000、10010、10020…），使用前检查占用（`netstat -ano | grep :端口` 或 `Test-NetConnection`），被占用继续 +10 直到空闲；
- 开发启动服务前复查占用，实际端口与调整原因记入 `report/REPORT.md`；
- 端口冲突只能换端口，不得终止其他进程；
- 严禁按进程名批量杀进程（`taskkill /IM`、`Stop-Process -Name`、`pkill`、`killall`），只能结束自己启动且记录过 PID 的进程。

注意：这些是**提示词层面的软约束**。真要跑无人值守的生产任务，建议把 agent 放进容器 / 独立机器 / 独立用户下运行，不要和你的模型代理、开发环境共用同一台机器的同一会话。

## 10. 已知限制

- PM 的「只读审查」目前靠提示词约束，没有强制工具白名单（Pi 的工具过滤策略需按版本适配）。
- 不做断点续跑、不做多任务并行；同一时刻只跑一个任务。
- 不做 HTML 原型环节（第二期）。
- 无 Web 界面（第二期），验收看文件。
- Windows 控制台若出现中文乱码，先执行 `chcp 65001`（文件内容本身始终是 UTF-8）。
