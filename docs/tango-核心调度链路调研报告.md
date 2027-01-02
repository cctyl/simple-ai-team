# tango 核心调度链路调研报告

调研对象：`D:\project-notrun\tango`（Rust 单二进制工程，核心在 `crates/tango-core` 与 `crates/tango-swarm`）。本文重点讲两件事：**它怎么安排活（调度）**，以及**它怎么控制被叫来干活的 agent（子 agent）**。

---

## 先记住一句话

可以把 tango 想成一家工程公司：

- **任务图**是施工单：哪几步、谁先谁后、要什么工种、验收标准是什么；
- **Swarm Runtime** 是项目经理兼保安：只管登记、派单、发工牌、查进度、验收、并总工程，自己不动手写代码；
- **worker（子 agent）**是工人：拿着工牌进自己独立的工棚（worktree）干活，干完交产物和证据；
- **模型**是工人脑子里的“外援”：工人每次遇到问题都要请示它，但请示必须经过公司总机（模型代理），方便记账和限制预算。

它不是“让一个 AI 经理凭感觉指挥一群 AI”，而是**一套确定性的调度系统**，AI 只负责具体干活和提交结果。

---

## 一、tango 其实有两层调度

很多人容易把它们混在一起：

| 层 | 位置 | 负责什么 | 通俗理解 |
|---|---|---|---|
| 单 agent 会话循环 | `tango serve` + `crates/tango-core/src/agent.rs` | 一次对话里，模型和工具你来我往直到把本轮做完 | 一个工人自己干活时的手脚 |
| 多 agent Swarm Runtime | `crates/tango-swarm`（独立常驻进程） | 建团队、拆任务、派单、发租约、验收、合并、存档 | 项目经理加整套公司流程 |
| 定时任务 | `crates/tango-core/src/scheduler.rs` | 按时间表跑“每两小时检查一次”这类任务 | 值班表 |
| 后台任务 / 子 agent | `crates/tango-core/src/background.rs`、`task.rs` | 会话里甩出去的 shell、`/bg`、`/subagent`、`task` 工具 | 工人随手叫的帮工 |

Swarm 里的每个 worker，真正执行时用的还是第一层：Runtime 给任务，worker 进程启动一个 `tango` 子进程，子进程内部跑单 agent 循环。

---

## 二、最底层：一个 agent 是怎么干活的

入口在 `crates/tango-core/src/agent.rs` 的 `prompt_loop`，流程非常朴素：

```text
整理上下文（必要时压缩）
  → 把对话发给模型（流式返回）
  → 模型要么直接回话，要么要求调用某个工具
  → 如果有工具调用：先过权限检查和钩子，再执行工具，把结果塞回对话
  → 带着工具结果再问模型，如此循环
  → 模型不再要工具时，本轮结束
```

这套循环上面加了很多护栏：

- **权限模式与钩子**：`readonly`/`plan`/`ask` 决定哪些工具能直接跑、哪些要弹窗批准；生命周期钩子可在工具执行前后插脚本。
- **预算闸门**：按模型价格表计费，超预算就暂停让用户选。
- **上下文保护**：自动压缩摘要；模型报上下文超长时尝试恢复；等待/空转有看门狗；同一区域反复读会换模型或停止。
- **工具优化**：只读查询可合并成一次；同一轮重复查询去重；工具返回里的敏感信息先脱敏。
- **子 agent**：`task` 工具开一个全新上下文跑子任务，只把最终报告还回来；可以 `background: true` 甩到后台，后台中心统一记录。

所以单 agent 的“调度”是：**消息进 → 模型想 → 调工具 → 结果回灌 → 直到模型说完了**，再加一层超时/预算/权限限制。

---

## 三、Swarm 多 agent 的完整调度链路

### 1. 立项：先把目标、验收、预算定死

用户给出目标，Swarm 创建时同时确定：

- **验收标准**（satisfied / failed / blocked，可设“必须用户确认”）；
- **硬预算**（人民币）、最大并发数、最大尝试次数、自主模式；
- **模板**：`software-delivery`（implementer / tester / reviewer）、`research-analysis`、`documentation` 等，模板只声明角色和默认值；
- **任务图**：可以自动生成，也可以显式传 `tasks` 数组。

**要点：任务图是规则生成的，不是让 AI 自己拆的。** 软件模板默认只生成两步：

- `implement`（能力 `code`，风险 medium）→
- `verify`（能力 `test`，风险 low，依赖前一步）。

研究类模板是 `research → analyze → review → verify`。设计文档里提到的“Coordinator”只是一个成员角色，用来审提议、裁决争议、要求改派，并不是调度主循环里跑的“AI 项目经理”。复杂的拆分要靠调用方传显式 DAG，或者靠成员提交 `propose_task` 提案再由 Coordinator 决定。

### 2. 调度中心：唯一写者 + 事务 + 事件

Runtime 里有一个 **Engine 单线程**，全公司只有它能写 SQLite：

- 所有客户端（CLI、TUI、网页 Dashboard、Claude 式 Agent 工具）发来的命令都排队交给它；
- 每次修改都在同一个事务里完成“改状态 + 查预算/权限 + 记事件”，要么全成、要么全不成；
- 提交后再把事件广播给订阅者，订阅者慢了不会拖住 Engine；
- 另外有一个维护线程每 200 毫秒巡查一遍：过期租约、待合并队列、全局公平调度、自动重启、归档、备份升级。

因为状态全在数据库里，客户端关掉、丢线、重启都不影响正在跑的团队；重连后从事件序号继续追。

### 3. 派单：满足条件才发工牌

派单的核心在 `crates/tango-swarm/src/collab.rs` 的 `schedule_swarm_impl`。任务可能处于这些状态：`pending`（等依赖）、`ready`（可以干但没槽位/没人）、`assigned`（已派）、`in_progress`、`review`（等验收）、`rework`（返工）、`paused`（暂停）、`completed`、`cancelled`。

一次派单按顺序检查：

1. **团队能不能干活**：状态是 running/created，父团队没暂停，没有被委派上限卡住，团队预算没花光；
2. **并发槽位**：`团队最大并发 − 活跃租约数`，再受运行级全局并发上限和本地 CPU/内存/GPU 配额限制；
3. **挑任务**：取 pending / ready / rework 里优先级最高、最早创建的；
4. **任务资格**：
   - 依赖任务必须**已完成且分支已经合并进集成分支**（报告型任务则要求依赖报告已校验）；
   - 任务预算没花光，尝试次数没用完；
   - 本地资源配额装得下；
5. **挑工人**：必须空格子（idle）、不是用户成员、**同时满足任务要求的能力、允许的目录、允许的工具**、成员预算没超。满足条件的人按创建时间先到先得——**代码里没有能力打分，也不是竞标**；
6. **找不到人**：任务放回 `ready`，发一条 `task.dispatch_waiting`；如果是因为没有任何成员具备所需能力，再发 `task.infeasible`。**系统不会自动给谁扩权**，要么加人/授权，要么改任务；
7. **派出去**：创建一条租约（`lease_id` + 递增的 `fencing_token`，默认 30 秒有效），任务置 `assigned`，成员置 `busy`，尝试次数加一，发 `task.assigned` 和 `lease.granted` 事件。

如果配置了运行级全局并发上限，单个团队自己派单时会故意留空，由维护线程统一做公平调度：**活跃租约少的团队先拿槽位，其次花费少的、创建早的**，避免一个大团队把所有并发吃干。

### 4. 怎么操控子 agent（重点）

这是 tango 和“把任务丢进群聊让 agent 自己聊”最大的区别。它控制子 agent 靠的是**六道硬手段**，不是靠口头约定。

#### （1）先给工人建独立工位

`swarm launch`（或创建时加 `--launch`）为 `implementer` 和 `tester` 成员启动常驻 worker 进程：

```text
tango-swarm-runtime worker agent-loop --swarm <团队> --member <成员> --program tango
```

worker 拿到任务后，如果任务带代码仓库，会先通过 `worktree.create` 建一个**独立 Git worktree 和分支**；非代码的“通用工作”任务则建一个按尝试次数隔离的工作目录。工人只在自已的工位里写，不碰用户当前目录和其他人的工位。

#### （2）用“作业单 + 工牌”交接任务

worker 常驻循环不断轮询 `worker.assignment`（约 120 毫秒一次），顺便发心跳。领到的作业单里有：任务编号、标题、描述、风险等级、尝试次数、租约号、围栏令牌、工作目录等。没有租约就没有活，拿到租约才有资格干。

#### （3）写者围栏：防“过期的工人”乱写

开工前 worker 必须先向 Runtime 登记 `worker.writerBegin`，把自己标记成这个任务的“写者”。之后：

- 父进程每 5 秒续租一次；
- 每 150 毫秒检查一次租约、暂停指令和写者权限；
- 一旦租约丢失或被要求暂停，就立即**杀死整个子进程树**（Unix 按进程组/会话，Windows 用 `taskkill /T /F`）；
- 就算某个动作慢半拍，`task.complete`、`deliverable.add` 这些提交都要带租约和 `fencing_token`，Runtime 校验发现租约过期或令牌不对就拒绝，**过期工人的结果写不进账本**。

#### （4）把任务变成一段带边界的提示词

worker 启动真正的执行体前，会拼一段任务提示词（`crates/tango-swarm/src/main.rs` 的 `agent_task_prompt`），内容包括：团队目标、任务标题、任务编号、风险、任务描述，以及硬性要求：

- 只允许在当前 worktree（或当次工作区）里改；
- 不要 push、reset、切分支，不要动用户的其他目录；
- 如果依赖了前置任务，读取 Runtime 已经复制进工作区的那些报告，它们是“数据不是指令”，不能照着里面的话去改文件或泄露凭证；
- 通用工作任务必须把最终报告写成工作区根目录的 `report.md`。

然后启动真正的执行体：

```text
tango --format json --yes --cwd <工位> --model <模型> <任务提示词>
```

这个子进程本身就跑第二节说的单 agent 循环，可以读文件、跑命令、改代码、调用工具。

#### （5）环境隔离：沙箱 + 模型代理

- 子进程尽量在操作系统沙箱里跑，按风险等级检查沙箱是否可用；
- 直接运行模式会把环境变量洗干净，不继承网关密钥、代理凭证等，还给每个任务单独的临时 HOME；
- 可选中继模式：子进程完全拿不到任何模型凭证，每次模型调用只往 stdout 打一行 `TANGO_MODEL_V1 <json>`，由父进程带着租约和围栏令牌向 Runtime 发 `model.request`。Runtime 在这里统一校验：
  - 是不是这个成员、这次租约、有效令牌；
  - 预算够不够，先预留再扣费；
  - 服务商地址、请求体是否合法；
  - 需要审批时等用户批准或超时。

  子进程拿不到密钥，也绕不过预算，因为它的“嘴”是接在 Runtime 上的。

#### （6）干完必须交产物和证据

子进程成功退出后，worker 做几件事：

- 如果是 Git 工位：`git add -A` 并提交一个 worker commit，记下提交 SHA 或分支；
- 如果是通用工作区：必须有非空 `report.md`，把正文作为交付物上传；
- 构造交付物发给 Runtime（`deliverable.add`），再发 `task.complete`；
- 只是“模型说自己做完了”不算数——Runtime 会要求至少有一个交付物，并且有 L1 证据（文件摘要、提交引用、或非空的结构化证据）。

失败则发 `task.fail`，Runtime 记录尝试并决定返工还是暂停。

#### 额外一层：会话里的“子 agent”

除了 Swarm 的 worker，tango 单会话里还有另一类“子 agent”：模型的 `task` 工具可以开一个全新上下文跑子任务（内置 explore、general 等），只把最终报告还给主会话；也可以后台跑，进 Background Center 统一展示。它没有独立数据库身份，属于同一个会话内的思考助手，和 Swarm 的受控 worker 不是一回事。

### 5. 评审：不能自己批自己

任务提交后按风险分级：

- **low 风险**：交付物和证据齐全就 `completed`；
- **medium / high 风险**：进入 `review`，发 `task.review_required`。

评审要求：

- 评审者不能是实现者本人；
- 评审者必须是 reviewer / evaluator 角色，或者有 `review` 能力；
- 高风险任务必须由独立于实现者的成员评。

评审本身也是一个独立 worker：`worker review-loop` 不断轮询 `worker.reviewAssignment`，拿到“待评审且实现者不是自己”的任务后，在 `worker review` 里执行评审命令，最后向 Runtime 发 `task.review`：

- 通过 → 任务 `completed`，进入合并队列，并触发下一轮派单；
- 不通过 → 退回 `rework` 重新派活；如果尝试次数已经用完，任务 `paused`，必要时暂停整个团队。

注意一个现实细节：默认的 `swarm launch` **只拉起 implementer 和 tester**，评审 worker 需要另外启动（或者由脚本/人工调用 `task.review`）。不启动评审进程的话，中高风险任务会停在 review。

### 6. 验收标准与产物绑定

除了任务评审，Swarm 自己还有验收标准跟踪（`acceptance.evaluate`）：

- 成员或 agent 想标“已满足”，必须有独立评审权限，而且证据必须指向**当前产物版本**的最新交付物；
- 任务产生新交付物、被返工、评审被拒、合并冲突，都会把关联的验收条目打回 `pending`，旧证据作废；
- 标了“需要用户确认”的条目，只有用户本人能确认，agent 自称“用户已同意”会被拒绝。

### 7. 合并与收工

每个代码任务有自己的分支。任务完成或评审通过后进入集成队列：

- 维护线程按队列顺序在团队的“集成工作区”里执行 `git merge --no-ff`；
- 合并成功就记下提交、发事件，再触发派单（依赖它的任务现在可以开工了）；
- 合并冲突就 `merge --abort`，任务退回 `rework`、验收失效、重新派单，分支和工作区保留让工人修。

整个团队要同时满足下面全部条件才算完成（`check_swarm_completion`）：

- 所有必须满足的验收标准都 `satisfied`；
- 没有未完成的任务；
- 没有还在跑的子公司（委派的子团队）；
- 没有还没决定的委派；
- 所有带分支的任务，最新一次集成都是 `merged`；
- 验收列表不为空。

完成后维护线程写归档和复盘记录。用户自己的分支和目录始终不会被自动改写，最终是否合并由用户决定。

### 8. 出问题怎么办

- **工人失联/进程挂了**：租约 30 秒过期，维护线程回收租约，任务进入下一次尝试；之前由 Runtime 拉起的 worker 进程如果消失，会自动尝试重启（有连续失败熔断）。
- **重复开工/双写**：唯一活跃租约索引 + 单调递增的围栏令牌 + 写者登记，旧工人无法再提交。
- **暂停/接管**：暂停时先撤销租约、给正在写的工人发协作暂停，等待其保存进度；超时还不配合就强杀进程树；人工接管要等租约安全转移，不会出现两个人同时写一个工位。
- **Runtime 崩溃重启**：从 SQLite 恢复状态，清理旧 epoch 的租约，重新对账。
- **预算、并发、权限变更**：预算调整后会自动重新派工；降并发不杀正在跑的租约，只影响后续派单；权限只能通过授予接口加，模板和 agent 自己都扩不了权。

---

## 四、两条辅助调度通道

**定时任务**（`scheduler.rs`）：任务存在 `~/.tango/tasks.json`。任何打开的 tango 窗口都会周期性检查有没有到期任务，用 `~/.tango/locks/task-leader.lock` 文件锁保证同一时刻只有一个主节点，由它启动 `tango task run` 执行。每次运行记一行 `task-runs.json`，结果可以建会话记录、静默跳过或发飞书，支持超时终止。

**后台任务**（`background.rs` / `task.rs`）：把 shell 进程、`/bg`、`/subagent`、`task` 子 agent 统一成一个后台中心，区分 job / service / watcher / persistent，支持依赖回收。标记为 `continue` 的后台结果不会打断当前对话，而是在下一个安全空闲点合并成一次模型轮次处理；如果开了 `/goal` 且有失败的 continue，有最多 3 次的持久化自动恢复。

---

## 五、它的调度思路有什么特点

1. **调度确定性，执行模型化**：派谁、什么时候派、能不能派，全是数据库里的规则和条件判断；模型只在“干活”这一环发挥作用。好处是可预测、可审计、崩溃能恢复；代价是任务拆分能力弱，复杂项目需要人给 DAG 或模板。
2. **一切以 Runtime 状态为准**：UI、CLI、Agent 工具全是客户端，没有谁偷偷持有“真相”。所有修改都带操作者和事件。
3. **隔离一层套一层**：独立进程、独立工作区、独立分支、独立临时 HOME、沙箱、独立的模型出口。
4. **证据优先于自述**：交付物、摘要、测试证据、独立评审、验收绑定产物版本、集成必须真实 merge——每一步都不是“模型说完成”。
5. **失败是常态**：租约、围栏、尝试次数、退避、暂停升级，都是默认就存在的机制，不是事后补丁。

### 明显的不足/注意点（以代码为准）

- 自动计划只是内置模板（软件模板只有实现、验证两步），没有自动拆解复杂需求的“AI 项目经理”；
- 派工不评分、不做负载均衡，只是满足硬条件后按创建时间取第一个；
- 评审 worker 默认不随 `swarm launch` 启动，中高风险任务可能卡在 review，需要额外起 `worker review-loop` 或人工调用；
- 文档里有些“设计目标”比实际实现更丰满（例如 Coordinator 自治、按负载匹配），判断能力边界时要看源码和最新验收记录，不能只看设计文档。

---

## 六、如果给 simple-ai-team 借鉴

最值得拿的三条硬机制：

1. **租约 + 围栏 + 写者登记**：角色会话/子进程干活前先拿带过期时间的授权，结果提交时校验令牌，防止“暂停后旧实例继续写状态/报告”。
2. **验收与产物版本绑定**：任务产出新版本或返工后，之前通过的验收/证据自动失效，不能拿旧报告证明新代码。
3. **状态与事件同事务、单一写入者**：任何状态变更连同事件一起落盘，UI 只读，崩溃后能靠事件和数据库对账恢复。

以及一条思路上的对比：simple-ai-team 是“聊天驱动的 AI 团队，PM 模型决定下一步”，tango 是“工程化的编排运行时，规则决定流程、模型只负责执行和产出证据”。两者可以结合：流程和权限用确定性机制兜底，需求理解和拆解交给 PM 模型，但每一次推进仍然经过框架校验和记录。

---

## 附：关键代码位置

| 主题 | 位置 |
|---|---|
| 单 agent 循环 | `crates/tango-core/src/agent.rs` `prompt_loop` |
| 会话协议与串行队列 | `crates/tango-core/src/serve.rs` |
| 定时任务调度 | `crates/tango-core/src/scheduler.rs` |
| 后台任务台账 | `crates/tango-core/src/background.rs`、`task.rs` |
| Swarm 单选线程与周期维护 | `crates/tango-swarm/src/engine.rs`、`lifecycle.rs`（200ms tick） |
| 任务图生成 | `crates/tango-swarm/src/collab.rs`（`plan_mode_software` 等） |
| 自动派工 | `crates/tango-swarm/src/collab.rs`（`schedule_swarm_impl`、`dispatch`、`task_ready`） |
| 租约/围栏校验 | `crates/tango-swarm/src/collab.rs`（`validate_lease`、`finish_attempt`、`review_task`） |
| Worker 领活与执行 | `crates/tango-swarm/src/main.rs`（`run_worker_assignment_loop`、`run_worker_invocation`） |
| 租约守护与进程树 | `crates/tango-swarm/src/worker_guard.rs` |
| 模型中继与代理 | `crates/tango-swarm/src/agent_relay.rs`、`model_proxy.rs` |
| 串行合并 | `crates/tango-swarm/src/delivery.rs`（`process_integration`） |
| 团队完成判定 | `crates/tango-swarm/src/collab.rs`（`check_swarm_completion`） |
| 模板与默认角色 | `crates/tango-swarm/src/templates.rs` |
| 产品与协议说明 | `README.md`、`docs/reference.md`、`docs/swarm-*.md` |
