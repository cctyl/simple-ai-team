# CodeBuddy 方言适配-测试用例

## 结论速览

被测功能是 `backend/src/acp/dialect.rs` 里的 CodeBuddy 方言适配（7 项：隐藏切换内部会话的命令、技能命令标记、Bash 工具结果结构化与非零退出码判失败、流式工具参数不展示、`toolName` 取自 `_meta`、权限模式优先 `fullAccess`、思考等级按当前模型的 `_meta.effortOptions` 收窄；另含启动参数预设与错误规则并入方言）。统一清单冒烟用例见 **Y 组 T-Y11**；本文档是逐项深度验收。

状态：单元测试已通过（`cargo test` 269 passed，其中 `acp::dialect` 7 个）；真实 CodeBuddy 2.192.0 会话实测发现的缺陷（Bash 尾行、切换 CLI 残留、技能徽标、步骤详情、`/compact` 识别）已修复，待复测。

## 被测行为

- 命令列表在进入框架前按方言过滤：CodeBuddy 的 `clear` / `new` / `fork` / `branch` 不进入 `commands`、`/` 面板与落盘 meta（它们会让 CodeBuddy 切到新内部会话，导致框架 `state.json` 里的 sessionId 脱节）；`_meta.type = "skill"` 的命令附加 `kind: "skill"`，界面显示「技能」标记。
- `tool_call` / `tool_call_update` 的 update 体按方言归一化后再写 transcript / SSE：
  - 参数流式生成阶段（无 `status`、无 `rawOutput`、只有 `content`）剥掉 `content`，不把半截 JSON 当输出展示；
  - Bash 调用的 `rawOutput` 整段文本（`Stdout: …\nStderr: …\nExit Code: N\nSignal: …`，后面可能还有 `Wall Time: …` 等附加行）拆成 `{stdout, stderr?, exitCode}`，退出码非 0 时 `status` 改判 `failed`（CodeBuddy 原生无论退出码都报 `completed`），并去掉重复的文本 `content` 块（含描述性文本块）；解析不了的形态原样保留（方言返回「无需改动」，调用方使用原始 update，不额外拷贝）；工具步骤详情优先展示 `{stdout, stderr, exitCode}` 结构化输出，不被 `content` 里的工具描述遮住；
  - 有 `_meta["codebuddy.ai/toolName"]` 时，transcript 条目追加 `toolName` 字段，`/turns` 的轮次步骤用它判定动作类型（`Bash`→「执行命令」、`Read`→「读取文件」等；不在常见分类里的工具显示「调用 <工具名>」）。
- 免询问权限模式候选顺序按方言决定：CodeBuddy 优先 `fullAccess`（`Bypass Permissions` 遇到危险命令仍会询问），没有时回退 `bypassPermissions`；`session/set_mode` 失败时按候选顺序尝试下一个并记录日志。
- 会话 `configOptions` 写入快照前按方言处理：CodeBuddy 的 `thought_level` 选项按当前模型项的 `_meta.effortOptions` 收窄，保留当前值与 `enabled`（使用模型默认档位）；收窄前的完整选项记在**会话记忆**（落盘 meta 的 `dialectMemory` 字段，独立于配置项，不写进 `configOptions`）里，模型切换只改 `currentValue`（响应不带完整 `configOptions` 时）也能从原始集合重算/放宽，切到没有 `effortOptions` 的模型时恢复完整菜单；发给前端的 `config` 事件与 `configOptions` 里不出现内部记忆字段。
- 落盘 meta（`sessions/<role>.meta.json`）记录所属 CLI（`cli` 字段），读取时按方言归一化命令与配置项；旧 meta 没有该字段时，由能力探测 / live 落盘 / 会话配置修改入口按当前绑定补上并回写，旧会话的 `clear/new/fork/branch` 与未收窄的思考等级选项会被修正；切换到另一个 CLI 时旧 CLI 的命令、配置项、权限模式与思考等级立即失效（live 会话轮换、meta 清空后按新 CLI 能力探测重填）。
- 启动参数预设与错误规则也登记在方言里：未显式配置启动命令时 CodeBuddy 补 `--acp`、opencode 补 `acp`；错误识别走 `AcpDialect::error_rules`（CodeBuddy 额度错误 `data.category=quota` / `data.code=6004`），通用服务商规则仍在 `errors.rs` 兜底。
- 其他 CLI（pi / opencode）不受影响：命令不过滤、不加 `kind`、工具 update 原样透传（不做拷贝）、权限模式候选顺序与思考等级行为不变。

## 前置条件

- 后端重新 `cargo build` 并启动（本改动为源码改动，需新二进制生效）；`cargo run -- doctor` 退出码 0。
- 测试项目在仓库根目录 `workspace/` 下；已登记工作区并新建会话。
- 测试模型按仓库规则：`codebuddy` 选 `deepseek-v4.1-flash`，`pi` 选 `shangtang-lite/sensenova-6.8-flash-lite`。
- 本机 CodeBuddy 版本需为 2.121.0 以上（才有 `fullAccess` 模式）；本文档按 2.192.0 的会话返回结构编写（`modes` 含 `bypassPermissions` 与 `fullAccess`，`thought_level` 选项为 low / high / max / enabled，`deepseek-v4.1-flash` 的 `_meta.effortOptions` 为 low / high / max，单档模型为 `hy4.1-flash`，`minimax-m4` 为 low / medium / high / xhigh / max）。
- 记住测试任务的会话目录 `<项目>/.ai-team/task-*/`，后续证据都从这里读：`sessions/<role>.meta.json`、`sessions/<role>.jsonl`、`logs/acp-<role>.jsonl`。

## 观察点定义

- **meta**：`sessions/<role>.meta.json`（会话能力快照：`commands`、`configOptions`、`modes`、`currentMode`、`thinkingLevel`）。
- **transcript**：`sessions/<role>.jsonl`（每行一条记录，工具调用为 `type: "tool_call"` / `"tool_call_update"`）。
- **原始协议日志**：`logs/acp-<role>.jsonl`（未经方言处理的原始 ACP 报文，用来对照「过滤前 / 过滤后」）。
- **界面**：角色标签窗口的 `/` 命令面板、折叠块里的工具步骤详情、头部工具栏的模型与思考等级下拉。

## 用例

| 编号 | 目的 | 步骤 | 预期 | 判定 |
|---|---|---|---|---|
| TC-01 | 单元测试与构建基线 | 在 `backend/` 下执行 `cargo test`、`cargo fmt -- --check`；在 `web/` 下执行 `npm run build` | `cargo test` 全部通过（当前 269 个，含 `acp::dialect` 7 个）；格式检查通过；前端类型检查 + 构建通过 | 通过 / 失败 |
| TC-02 | 隐藏切换内部会话的命令 | 把 PM（或开发/测试）切到 `codebuddy`，新建会话并触发一次对话；读 meta 的 `commands`，并在该角色输入框键入 `/` 看面板；对照 `logs/acp-<role>.jsonl` 中最近的 `available_commands_update` | 原始协议日志里若宣告了 `clear` / `new` / `fork` / `branch`，则 meta 的 `commands` 与 `/` 面板中**均不出现**这四个命令（含带 `/` 前缀与大小写变体）；`model`、`compact`、`skill:*` 等其他命令保留；`commandsKnown` 为 `true` | 通过 / 失败 |
| TC-03 | 技能命令标记 | 找一条 `_meta.type = "skill"` 的命令（可在 `logs/acp-<role>.jsonl` 的 `available_commands_update` 中确认，常见为 `skill:xxx`）；查看 meta 的 `commands` 与 `/` 面板 | meta 中该命令带 `"kind": "skill"`（普通命令无 `kind` 字段）；`/` 面板中该命令名前显示「技能」标记；原始协议日志里没有 `kind` 字段（证明是方言补的）。账号下没有任何技能命令时记「不适用」并说明 | 通过 / 失败 / 不适用 |
| TC-04 | Bash 工具结果结构化与失败判定 | 让 `codebuddy` 角色跑一轮包含两条命令的执行：一条成功命令（如 `echo ACP-DIALECT-OK`）、一条失败命令（如 `exit 3`，原始报文带 `Wall Time: 0.2s` 尾行）；读 transcript 中对应的 `tool_call_update` 条目；展开界面折叠块里的这两条工具步骤 | 成功命令：`rawOutput` 为对象 `{stdout: "ACP-DIALECT-OK", exitCode: 0}`（不含 `Stdout:` 前缀、`Exit Code:` 尾行，空流为 `""`），`stderr` 为空时省略该字段，`status` 保持原生值（如 `completed`）；失败命令：`status` 为 `"failed"`，`rawOutput` 为 `{stdout: "", stderr: "（空则省略）", exitCode: 3}`；两条的 `content` 数组中都不再保留重复的文本块（只留 diff 等其他块）；界面步骤详情显示解析后的 stdout/stderr 与 `Exit Code: N`（即使 `content` 里有工具描述也不被遮住）、失败步骤呈失败状态。若某条命令的 `rawOutput` 不是该文本格式（如非 Bash 工具），应原样保留不被改写 | 通过 / 失败 |
| TC-05 | 流式工具参数不显示半截 JSON | 让 `codebuddy` 角色执行一个参数较大的工具调用（如写入一个较长文件或一条长命令），运行中观察该轮的折叠块；结束后读 transcript | 运行中折叠块里不出现形如 `{"command":`、`{"file_path":` 的半截 JSON 文本作为工具步骤输出；transcript 中流式阶段（无 `status`、无 `rawOutput`、只有 `content`）的 `tool_call_update` 条目没有 `content` 字段；最终结果条目正常带 `rawOutput` / `content` | 通过 / 失败 |
| TC-06 | 工具名取自 `_meta` 并体现在步骤文案 | 在 TC-04 的同一轮里，读 transcript 的 `tool_call` / `tool_call_update` 条目；看该轮折叠块里的工具步骤文本（或 `GET /tasks/{id}/sessions/{role}/turns` 返回的 `steps[].text`） | 条目带 `toolName` 字段（如 `Bash`、`Edit`、`Read`），与 `_meta["codebuddy.ai/toolName"]` 一致；`title` 仍是调用输入（如 `` `echo hello` ``），未被替换；轮次步骤文本按 `toolName` 判定动作：`Bash` 显示「执行命令 · …」、`Read` 显示「读取文件 · …」，不在常见分类的工具显示「调用 <工具名> · …」；非 CodeBuddy 角色（pi/opencode）的 transcript 条目不出现 `toolName` 字段 | 通过 / 失败 |
| TC-07 | 权限模式优先 `fullAccess` 且失败可回退 | 用 `codebuddy` 新建会话（或恢复旧会话）并启动一轮；读 meta 的 `currentMode` 与 `configOptions` 里 `mode` 项的 `currentValue`；在 `logs/acp-<role>.jsonl` 查 `session/set_mode`；再尝试 `POST /api/tasks/{id}/sessions/{role}/config` 提交 `{"modeId":"plan"}`；如环境能构造 `fullAccess` 被拒（例如受限版本），观察是否回退 `bypassPermissions` | meta 的 `currentMode` 与 `configOptions.mode.currentValue` 均为 `fullAccess`；原始日志中有 `session/set_mode` 且 `modeId` 为 `fullAccess`；手动提交权限模式仍返回 409「权限模式固定为自动放行（免询问）…」；需要权限确认的操作仍被自动批准（`session/request_permission` 正常）；若 `fullAccess` 被 agent 拒绝，日志记录失败后回退尝试 `bypassPermissions` 并最终切到它 | 通过 / 失败 |
| TC-08 | 思考等级按模型收窄且可逆 | 在 `codebuddy` 角色的会话（模型为单档的 `hy4.1-flash`）读 meta 的 `thought_level` 项；再把模型切到 `deepseek-v4.1-flash`（effortOptions 为 low / high / max），等切换生效（空闲时直接生效；运行中切换会在下一轮开始前生效）后重读 meta；再切到没有 `effortOptions` 的模型（如 `plain` 一类）重读；再切回 `hy4.1-flash` 重读；界面同步观察思考等级下拉；另验证「响应不带完整 configOptions」的路径（如 `session/set_model` 或切模型响应只有 `currentValue` 变化） | `hy4.1-flash`：`thought_level.options` 收窄为该模型支持的那一档与 `enabled`（保留当前值），`enabled` 始终保留；切到 `deepseek-v4.1-flash`：选项放宽为 `low` / `high` / `max` / `enabled`（与 `thought_level` 原选项的交集）；切到没有 `effortOptions` 的模型：恢复完整选项（`low` / `high` / `max` / `enabled`），不能停在旧模型的收窄集合；切回单档模型后再次收窄；即使 Agent 响应没带完整 `thought_level` 选项、只改了模型 `currentValue`，菜单也能按当前模型重新计算（收窄前的完整选项记在会话记忆 `dialectMemory`，不写进 `configOptions`）；`/sessions/{role}` 接口与 SSE `config` 事件里 `configOptions` 不含内部记忆字段；界面下拉选项与 meta 一致（不出现该模型不支持的档位） | 通过 / 失败 |
| TC-09 | 切换 CLI 清理旧能力与非 CodeBuddy 回归 | 先把角色切到 `codebuddy` 跑一轮，再在会话设置里把同一角色切到 `pi`（`shangtang-lite/sensenova-6.8-flash-lite`）；**在启动新会话/发消息之前**先读 `/sessions/{role}/meta` 与 `sessions/<role>.meta.json`，再跑一轮含工具调用的执行重读；然后再切 `opencode` 检查权限模式与启动参数 | 切换后立即读：meta 的 `cli` 为 `pi`，不再残留 CodeBuddy 的命令（无 `kind` 字段）与 `currentMode=fullAccess`，旧 live 快照已轮换；新 CLI 能力探测得到 pi 自己的命令（约 10 条）或清空后重新探测；跑一轮后：`pi` 命令列表不因本改动被过滤、不出现 `kind` 字段；工具条目无 `toolName` 字段，`rawOutput` 与原生一致未被改写；思考等级行为不变（`currentMode` 按原有 thinking 逻辑）；`opencode`：免询问模式仍选 `build`（不因 CodeBuddy 的 `fullAccess` 优先而改变），启动参数仍预设 `acp` | 通过 / 失败 |
| TC-10 | 旧会话与重启恢复 | 打开一个升级前就存在的 `codebuddy` 会话（meta 里可能含 `clear` 等命令、`currentMode` 为 `bypassPermissions`、没有 `cli` 字段），重启后端后再触发一轮；读 meta 与原始日志 | 打开会话（`/sessions/{role}` 或 `/meta`）时 meta 被补上 `cli: "codebuddy"` 并归一化回写：四个隐藏命令被过滤、思考等级按当前模型收窄；恢复/启动后权限模式被切到 `fullAccess`（日志有对应 `session/set_mode`）；收到新的 `available_commands_update` 后 meta 中的四个隐藏命令被过滤掉；旧 transcript 可正常查看、不报错；`thinking_level` 等既有选择不丢失 | 通过 / 失败 |

## 结果记录表

| 用例 | 日期 | 环境（版本/模型） | 结果 | 证据位置（meta / transcript 行号 / 截图） | 备注 |
|---|---|---|---|---|---|
| TC-01 |  |  |  |  |  |
| TC-02 |  |  |  |  |  |
| TC-03 |  |  |  |  |  |
| TC-04 |  |  |  |  |  |
| TC-05 |  |  |  |  |  |
| TC-06 |  |  |  |  |  |
| TC-07 |  |  |  |  |  |
| TC-08 |  |  |  |  |  |
| TC-09 |  |  |  |  |  |
| TC-10 |  |  |  |  |  |

## 判定标准

- TC-01 ~ TC-10 全部「通过」（TC-03 允许记「不适用」并写明原因）；任一失败按缺陷记录、修复后整套重跑。
- 重点回归：TC-02（会话 ID 不能脱节）、TC-04（失败命令必须显示为失败）、TC-07（权限模式必须免询问）、TC-08（思考等级菜单随模型收窄）。
- 证据以磁盘产物为准：meta、transcript、原始协议日志三者对照，不只依赖界面观感。

## 已知边界

- 只在 `codebuddy` 会话上做方言处理；`pi` / `opencode` 走 trait 默认实现，行为应与改动前完全一致（TC-09 覆盖）。
- 若 CodeBuddy 升级后改变了 `_meta` 字段名（如 `codebuddy.ai/toolName`、`codebuddy.ai/rawResponse`）或 `rawOutput` 文本格式，相关解析会退回「原样保留」而不是报错；届时需按新协议更新 `backend/src/acp/dialect.rs` 并回归本组用例。
- 思考等级的收窄依赖 CodeBuddy 在模型切换时提供模型项的 `_meta.effortOptions`；收窄前的完整选项会记在会话记忆（落盘 meta 的 `dialectMemory`，由 `Live` / `PersistedSessionMeta` 持有，不进 `configOptions`）里，因此即使 Agent 响应只改 `currentValue`、没重发完整选项也能从原始集合重算；模型没有 `effortOptions` 时恢复完整菜单；若未来版本连 `effortOptions` 都不再返回，则保持原选项不再收窄（不会报错）。
- 模型切换在会话运行中会排队到下一轮开始前生效（既有 pending 机制），TC-08 需等下一轮开始后再读 meta。
- `session/steer`（运行中插话注入）与 `ExitPlanMode` 计划审批未纳入本次适配，不在本文档范围。
