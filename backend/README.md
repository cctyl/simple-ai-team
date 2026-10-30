# ai-team：AI 团队调度器

Pi 当项目经理，CodeBuddy 当开发，调度器负责传话、判状态、落文件、留日志。
一条命令跑完：**需求 → PM 产出文档 → 开发实现 → PM 检查 → 打回修复 → 再检查 → 交付**。

同时提供 Web 界面：聊天、确认文档、查看实时进度与验收。暂不包含 HTML 原型环节。

## 1. 它到底怎么"通讯"

三个铁律：

1. **agent 之间不直接通讯**，一切经调度器转发。
2. **对话会遗忘，文件才是事实**：所有结论落盘成文件，调度器只认文件。
3. **记忆靠会话 ID**：角色（PM/开发）与 CLI 类型（pi / codebuddy）是两个独立维度，可任意组合（Pi+Pi、CodeBuddy+CodeBuddy 都行）。会话策略跟 CLI 走：pi 用固定 `--session-id`（存在则续、不存在则建）；codebuddy 首次调用记下 `session_id`，之后 `--resume` 续聊。

```
你 ──打开目录──> ai-team 调度器 ──spawn──> Pi（PM）
                         │            └──spawn──> CodeBuddy（开发）
                         └── 目标项目目录（工作区）：代码在这里，会话数据在 .ai-team/task-*/（文件即事实）
```

> **代码不在调度器的仓库里跑。** 打开哪个目录，开发就在哪个目录改代码；`backend/workspace` 只是旧布局任务的历史存放地。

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

它会打印：两个 CLI 最终会执行的完整命令、是否能启动、模型配置、已登记的工作区是否还在。加 `--dir D:\你的项目` 可以顺带检查该目录是否可写。

## 3. 跑一次

```powershell
cd backend

# 方式一：直接给需求文本（--dir 指定目标项目目录，省略时用当前目录）
cargo run -- run --dir D:\projects\my-app --requirement "做一个单文件待办事项网页，支持新增/完成/删除/筛选，数据存 localStorage"

# 方式二：从文件读（推荐，长度不受限）
cargo run -- run --dir D:\projects\my-app --requirement-file ..\req.md

# 方式三：从标准输入粘贴（Ctrl+Z 回车结束）
cargo run -- run --dir D:\projects\my-app
```

跑完控制台会给出：

```
━━━━━━ 交付完成 ━━━━━━
[调度器] 任务：task-1-20261024-104336（...）
[调度器] 会话数据目录：D:\projects\my-app\.ai-team\task-1-20261024-104336
[调度器] 代码目录：D:\projects\my-app（3 个文件，12.4 KB）；打回 0 次
[调度器] 检查报告：report/iterations/REQ-001/REVIEW-1.md
[调度器] 交付摘要：report/iterations/REQ-001/DELIVERY.md
[调度器] 变更记录：docs/CHANGELOG.md
[调度器] 时间线：logs/timeline.md
```

退出码：`0` 交付完成，`3` 已暂停（需人工介入），`1` 调度器自身错误。

## 4. 目录长什么样

一个工作区 = 一个你打开的真实项目目录，同一个目录下的所有会话共用它：

```
D:\projects\my-app\                 # 工作区（目标项目目录）
├── .ai-team/
│   ├── .gitignore                  # `*` + `!.gitignore`，会话数据不进你的版本库
│   └── task-1-20261024-104336/     # 一个会话的调度器数据
│       ├── input/REQUIREMENT.md    # 你给的原始需求（调度器写）
│       ├── docs/
│       │   ├── CHANGELOG.md        # 已验收需求摘要（调度器追加）
│       │   └── iterations/REQ-001/
│       │       ├── REQUIREMENT.md  # 需求文档（PM 写）
│       │       ├── ACCEPTANCE.md   # 验收标准，AC-1 起编号（PM 写）
│       │       └── HANDOFF.md      # 技术建议与边界（PM 写）
│       ├── changes/CHG-001.md      # 后续变更单（调度器写）
│       ├── report/                 # REPORT / REVIEW-n / DELIVERY（见下）
│       ├── logs/                   # 事件流、提示词存档、时间线、调度器日志
│       ├── chat.jsonl
│       └── state.json              # 状态台账（工作区、代码目录、会话 ID、打回次数、迁移历史）
└── src/  package.json  README.md … # 项目源码：开发直接改这里
```

`report/` 结构与旧版一致：根目录 `REPORT.md` 是当前 REQ 的工作副本（完成后归档到 `report/iterations/REQ-xxx/REPORT.md`），`report/iterations/REQ-xxx/REVIEW-n.md` 是 PM 的检查报告，`DELIVERY.md` 是交付摘要，`report/changes/CHG-xxx.md` 是补丁报告。

历史任务保留旧布局 `workspaceRoot/task-<时间戳>/`，代码在该目录的 `code/` 下；调度器按目录名自动识别两种布局，旧数据零搬迁。后端仍会为旧布局生成 `legacy` 虚拟工作区，但网页已不再展示这类会话。

验收就看三样：`docs/iterations/REQ-001/ACCEPTANCE.md`（靶子）、项目目录里的实现、`report/iterations/REQ-001/REVIEW-*.md`（PM 的逐条判定）。

会话可以在网页左侧删除（软删除）：只打 `hidden` 标记，会话目录、文档和项目代码都保留。执行中的会话要先暂停才能删。

Ops 的 git 提交由调度器执行，提交目标是**项目目录本身的仓库**：任务开始前后各拍一次目录快照，差集就是本次改动的文件，只 `git add` 这些路径（`.ai-team/` 永远排除），禁止 push、force 和 reset；PM 自己不允许执行 shell 或 git 命令。项目目录不是 git 仓库时直接报错并暂停，调度器不会自动 `git init` 去污染你的仓库。

## 5. 常用命令

```powershell
# 跨工作区列出所有会话（按更新时间倒序）
cargo run -- list

# 看某个会话（省略任务 ID 则看最近更新的）
cargo run -- show
cargo run -- show task-1-20261024-104336 --tail 60
```

`show` 会打印状态、打回次数、两个会话 ID、会话数据目录、代码目录、产物是否齐备、最近状态迁移、时间线尾部。

调试用（不对外暴露，`--help` 里看不到）：

```powershell
# 强制前 1 次检查判 FAIL，用来验证「打回 → 续聊修复 → 再检查」链路
# 会在 report/iterations/REQ-001/REVIEW-1.md 末尾追加一段明确标注的「调度器模拟打回项」
cargo run -- run --requirement-file ..\workspace\simple-requirement.md --simulate-reject 1 --max-reject 2
```

## 5.1 Web 界面

不再只有命令行，可以在浏览器里完成：**新建会话 → 和 PM 聊需求 → 生成文档 → 确认/退回 → 自动开发 + 复审 → 待验收 → 通过或打回**。

### 启动

```powershell
# 1) 构建前端（只需一次，改动前端后重新构建）
cd web
npm install
npm run build

# 2) 启动服务（只监听 127.0.0.1）
cd ../backend
cargo run -- serve --port 8787
```

浏览器打开 `http://127.0.0.1:8787`。

Windows 下也可以直接双击项目根目录的两个脚本（后台启动，不留黑窗口）：

- `restart-backend.bat`：结束 8787 旧进程 → `cargo build` → 隐藏启动服务，日志写 `logs/backend.log`
- `restart-frontend.bat`：结束 8788 旧进程 → 隐藏启动 Vite，日志写 `logs/frontend.log`

前端开发模式（热更新）：

```powershell
cd web
npm run dev
# 打开 http://127.0.0.1:8788，/api 已代理到 8787
```

### 界面

- **左侧**：先按工作区（你打开的项目目录）分组，组内是会列表；可以折叠分组，可以重命名和删除会话。状态点表示进行中/待你操作/已暂停/已完成。「打开目录」会弹出目录浏览器，逐级点选或直接粘贴绝对路径。打开目录后该目录已有会话就选中最近的，否则直接建一个新会话。
- **中间**：阶段 ribbon（REQ/Patch/Ops 三条轨道常驻；默认空闲，PM 判断出类型后才点亮对应轨道并显示进度，跑完停在该轨道末尾；含当前执行者、打回次数）+「对话 / 轨迹」双页签（对话放与 PM 的消息与系统事件，轨迹放 agent 的 read/write/bash 动作流水；执行中顶部有一条原地刷新的实时状态）+ 输入区与操作按钮。
- **右侧**：遥测面板（PM/开发执行状态、阶段进度、文档/报告/交付摘要等硬证据清单，可点击直达文件预览）与文件面板实时预览。
- **顶栏**：「设置」弹层可在线修改 PM 与开发的 CLI 类型（pi / codebuddy）、模型与单次超时；模型输入框带候选下拉（点 ↻ 按需从 CLI 获取并存储在浏览器本地，也可手动输入），保存后对新任务、新阶段生效。

### 操作约定

- 聊天记录存在任务目录的 `chat.jsonl`，刷新/重启后仍可翻阅；发送消息会立即显示你的气泡，PM 回复后自动替换为最终记录。PM 没回复最后一条用户消息时可一键重试；阶段异常暂停后按失败前阶段重试，不会一律重新生成文档。Agent 执行中支持手动暂停；空闲等待阶段不能暂停。暂停会终止执行中的 agent，继续时从原阶段接上。创建新 REQ 和关键阶段完成都只写 `event` 系统通知，PM 复审完成会把 AC/回归结果摘要和完整审查报告贴进聊天。这些内容不伪造用户或 PM 对话，也不会进入 PM 上下文。
- 文档产出后进入「待确认文档」，你可以看三份文档；要改直接在聊天里告诉 PM，PM 会修改文档并说明，确认前会自动校验。
- 开发/返工期间可以和 PM 聊天，PM 根据最近进度只读回答，不会改文件；文档生成和复审期间 PM 正忙，输入框仍锁定。
- 复审 PASS 后进入「待验收」：点「验收通过」写交付摘要并结束；点「打回修改」会列出 AC 供勾选，并让你选择「打回开发修复」或「退回 PM 调整文档」。前者开发在原会话里修复后重新复审，后者重写文档后需要重新确认与开发；退回意见会进入聊天，PM 完成后会在聊天里说明改了什么。待验收阶段也可以先聊后续需求，PM 只暂存建议，不建 REQ；打回时草稿暂停，重新待验收后恢复。
- 已交付后可以直接在聊天里说下一个需求，PM 会判断 Patch / Feature / Module / Ops，并在聊天下方给出变更建议卡片；Patch 与 Ops 确认后直接执行，Feature/Module 一键创建 `REQ-002` 并保留旧文档。也可以在「开始下一个需求」里手动创建；创建新 REQ 后 PM 会自动开场，确认需求边界，无补充时回复「确认」再生成文档。
- 新会话（还没交付过需求）里提出纯文档请求（写 README / CHANGELOG / 说明文档）时，PM 只会提 `ops`，确认后由 PM 直接写入，不生成 REQ 三件套；要改代码或加功能仍必须先走一轮 REQ。小任务结束后状态回到「需求讨论」。
- 新 REQ 开发和复审时会自动带上已验收旧 REQ 的 `ACCEPTANCE.md` 作为回归清单，旧 AC 只读；回归失败会阻塞本轮检查。
- 旧任务（命令行创建的）也能在列表里看到，只是没有聊天记录。

### 接口一览（便于排查）

| 方法 | 路径 | 作用 |
|---|---|---|
| GET/PUT | `/api/config` | 读取 / 保存调度设置（PM 与开发的 CLI 类型、模型、超时），保存后热加载 |
| GET | `/api/models?cli=pi\|codebuddy` | 列出该 CLI 的可用模型（pi 走 `--list-models`，codebuddy 从 `--help` 提取），带 10 分钟缓存；`&refresh=true` 跳过缓存重新执行命令。前端不做自动拉取，由设置面板的 ↻ 按钮按需获取并存 localStorage |
| GET/POST | `/api/workspaces` | 工作区列表（含旧布局分组）/ 打开一个目录（校验存在且可写，同一目录只登记一次） |
| DELETE | `/api/workspaces/{id}` | 移除工作区（只删注册记录，会话与项目目录都保留，重开目录会重新加载历史会话；还有执行中的会话时返回 409） |
| POST | `/api/workspaces/{id}/open` | 用外部程序打开工作区目录：`target` 取 `explorer` / `vscode` / `terminal`，只接受这三种，不允许任意命令 |
| GET | `/api/browse?path=` | 目录浏览：子目录、面包屑、盘符；只返回目录名 |
| GET | `/api/tasks` | 会话列表（不含已软删除的） |
| POST | `/api/tasks` | 在指定 `workspaceId` 下新建会话 |
| GET/PATCH/DELETE | `/api/tasks/{id}` | 会话详情 / 重命名 / 软删除（执行中返回 409） |
| POST | `/api/tasks/{id}/iterations` | 已交付后手动开启下一需求，新建 `REQ-002` |
| POST | `/api/tasks/{id}/change/confirm` | 按变更单类型执行：补丁、Ops 或新建 REQ |
| DELETE | `/api/tasks/{id}/change` | 忽略当前变更单 |
| POST | `/api/tasks/{id}/action/confirm` | 确认当前阶段动作（生成文档、开始开发、验收、打回） |
| DELETE | `/api/tasks/{id}/action` | 取消当前动作提案 |
| GET | `/api/tasks/{id}/chat` | 聊天记录 |
| POST | `/api/tasks/{id}/chat` | 给 PM 发消息（同步返回回复） |
| GET | `/api/tasks/{id}/events` | SSE 实时事件 |
| GET | `/api/tasks/{id}/activity` | 从时间线回放历史动作 |
| GET | `/api/tasks/{id}/files`、`/file?path=` | 文件列表 / 文本预览 |
| GET | `/api/tasks/{id}/code`、`/code/file?path=`、`/code/raw?path=` | 项目目录的文件列表（含 `binary` / `image` 标记）、读取文本文件、读取图片字节（仅图片扩展名，≤12MB）；越界或二进制文本预览返回 400 |
| GET | `/api/tasks/{id}/git`、`/git/diff?path=` | 项目目录的 git 改动列表 / 单文件逐行 diff（只读；用 `gix`（gitoxide）+ `similar` 在进程内算，不启动 `git` 子进程、不要求机器装 Git；项目目录是仓库子目录时只列它下面，`.ai-team/` 永远排除） |
| GET | `/api/tasks/{id}/acceptance` | 验收打回弹窗用的 AC 清单 |
| POST | `/api/tasks/{id}/docs` | 生成文档（202，后台执行） |
| POST | `/api/tasks/{id}/docs/confirm` | 确认文档并开始开发（202） |
| POST | `/api/tasks/{id}/docs/reject` | 兼容接口：退回文档重写（202；前端已改用聊天） |
| POST | `/api/tasks/{id}/accept` | 验收通过 |
| POST | `/api/tasks/{id}/reject` | 验收打回（202，body 可带 `target=dev/docs`） |

## 6. 配置（`backend/config.json` + 设置库 SQLite）

配置分两层，职责不同：

- **`config.json`：静态配置**，跟仓库一起走，只放"装环境时才改"的东西（工作区、启动命令、额外参数、打回上限）。**它不存模型**。
- **设置库（SQLite）：运行期设置**，放设置面板里频繁调整的 CLI 类型、模型、超时。文件在 `<配置文件目录>/data/ai-team.db`（可用 `settingsDb` 改位置），已 gitignore，本地各自一份，不进版本库。

`config.json` 示例：

```json
{
  "workspaceRoot": "../workspace",
  "pm": {
    "cli": "pi",
    "command": null,
    "timeoutMinutes": 20,
    "extraArgs": []
  },
  "dev": {
    "cli": "pi",
    "command": null,
    "timeoutMinutes": 60,
    "extraArgs": []
  },
  "maxRejectCount": 5,
  "artifactRetry": 2,
  "settingsDb": "data/ai-team.db"
}
```

| 字段 | 作用 |
|---|---|
| `workspaceRoot` | **旧布局**任务根目录（`workspaceRoot/task-*`），相对配置文件所在目录解析；新会话的数据写在目标目录的 `.ai-team/` 下，不受它影响 |
| `pm.cli` / `dev.cli` | CLI 类型：`pi` 或 `codebuddy`。省略时从 `command` 首参数推断，再兜底角色默认值（PM=pi、开发=codebuddy）。四种组合都支持，会话策略跟 CLI 走 |
| `pm.command` / `dev.command` | 启动命令，可写字符串（`"pi"`）或数组（`["node", "C:/.../bin/codebuddy"]`）；`null` 表示自动探测 |
| `timeoutMinutes` | 单次调用超时，超时杀进程树并暂停（设置库里没有该角色时生效） |
| `extraArgs` | 追加到命令行的额外参数（高级用法） |
| `maxRejectCount` | 打回上限，超过进入「已暂停」 |
| `artifactRetry` | 文档不合格时的补齐重试次数 |
| `settingsDb` | 设置库位置，相对配置文件所在目录解析；省略时用 `data/ai-team.db`。留空或写错不影响运行，只是退回文件里的设置 |

模型（`pm.model` / `dev.model`）不写在 `config.json` 里：它为每个角色存一行于设置库，由设置面板维护。解析器仍能识别 `model` 键（兼容旧配置），但设置库里有该角色的行时一律以库为准。

命令行还能临时覆盖：`--config 另一个配置.json --workspace D:\其他目录 --max-reject 3`。

Web 界面顶栏的「⚙ 设置」面板可以在线修改 PM/开发的 CLI 类型、模型与超时：走 `GET/PUT /api/config`，保存前校验（非法 CLI 类型、越界超时会被拒绝且不落盘），校验通过后单事务写入设置库并热加载进内存；执行中的操作持旧快照，新任务/新阶段即用新配置。**保存不会改写 `config.json`**——改模型这类高频操作只动本地的 SQLite，不会让版本库里的文件变脏。

加载顺序：读 `config.json`（得到启动命令、`cli`、超时等）→ 读设置库里各角色的行，逐项覆盖 `cli` / `model` / `timeoutMinutes`。库里没有该角色的行就沿用文件里的值；模型在文件里没有、库里也没有时，调用不带 `--model`，由 CLI 用自己的默认模型。库读不出来（首次运行、权限问题）打一行警告后继续用文件配置，不会因此卡住调度。`command` 指向另一个 CLI 时（如库里把 CLI 从 codebuddy 改成 pi）自动改回自动探测，避免把参数喂给不匹配的 CLI。

## 7. 判断规则（为什么它不会"听 AI 说自己做完了"）

| 环节 | 完成判定 |
|---|---|
| 文档产出 | `docs/` 三份文件都存在、≥80 字节，`ACCEPTANCE.md` 至少有一个 `- AC-<数字>：` 条目 |
| 开发完成 | 退出码 0 **且** `report/REPORT.md` 存在 |
| 检查结论 | `report/iterations/REQ-xxx/REVIEW-n.md` 里的 `CHECK: PASS/FAIL`，取不到再回退模型最后输出；再取不到就补发一次，仍无结论 → 暂停 |
| 交付 | 由调度器自己写 `report/iterations/REQ-xxx/DELIVERY.md`，并向 `docs/CHANGELOG.md` 追加记录，不交给 AI |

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
看 `report/iterations/REQ-xxx/REVIEW-n.md` 和 `logs/*.prompt.md`。常见原因是验收标准写得太虚（无法客观判定），可以在需求里明确"必须能通过什么命令验证"。

**Q：任务停在「已暂停」怎么办？**
命令行任务修掉原因后重新 `run` 一次；Web 会话可以在暂停状态继续和 PM 沟通，或重新生成文档。`state.json` 里保留了完整迁移历史，便于排查。

**Q：代码到底写在哪？会不会污染调度器自己的仓库？**
不会。开发的工作目录就是你打开的那个项目目录，代码改在那里；调度器的文档、报告、日志收在同目录的 `.ai-team/` 里，并有 `.gitignore` 保证不进你的版本库。`backend/workspace` 只放旧布局的历史会话。

**Q：能不能同时跑多个目录的会话？**
会话之间互相独立，但同一时间只允许一个长操作占用某个会话（每个会话一把锁）。不同会话可以并行触发，进度各自推送。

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
- 暂不做 HTML 原型环节。
- Web 界面不提供逐字流式输出，聊天回复一次性返回；验收仍以 `docs/ACCEPTANCE.md` 和项目目录里的实现为准。
- 删除会话是软删除，界面上没有“恢复已删除会话”的入口（文件还在 `.ai-team/` 下，手工把 `state.json` 的 `hidden` 改回 `false` 即可恢复）。
- 目录浏览接口会列出本机目录结构（只给目录名），因此服务仍只绑 `127.0.0.1`，不要对局域网开放。
- Windows 控制台若出现中文乱码，先执行 `chcp 65001`（文件内容本身始终是 UTF-8）。
