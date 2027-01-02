export type Status =
  | 'chatting'
  | 'docsGenerating'
  | 'prototyping'
  | 'contextGenerating'
  | 'devRunning'
  | 'reviewing'
  | 'testing'
  | 'devFixing'
  | 'delivered'

/** 当前正在执行的长任务（一行状态用）。 */
export interface JobInfo {
  kind:
    | 'docs'
    | 'prototype'
    | 'context'
    | 'dev'
    | 'review'
    | 'replan'
    | 'fix'
    | 'deliver'
    | 'goal'
    | 'plan-check'
    | 'test'
  agent: 'pm' | 'dev' | 'test'
  label: string
  startedAt: string
  elapsedSec: number
}

export interface Artifacts {
  inputRequirement?: string | null
  requirementDoc?: string | null
  acceptanceDoc?: string | null
  handoffDoc?: string | null
  codeDir?: string | null
  /** 本轮原型目录（如 `docs/prototype/20261111-首页轮播图`）。 */
  prototypeDir?: string | null
  /** 原型入口（本轮目录下的 index.html）。 */
  prototypeEntry?: string | null
  /** 原型设计说明（docs/prototype/DESIGN.md）。 */
  designSpec?: string | null
  /** 设计令牌（docs/prototype/tokens.css）。 */
  designTokens?: string | null
  devReport?: string | null
  /** 复杂任务的测试用例文件（会话目录 docs/TESTS.md）。 */
  testsDoc?: string | null
  /** 测试报告（report/TEST-<n>.md），按轮次累计。 */
  testReports?: string[]
  reviews: string[]
  delivery?: string | null
}

export interface HistoryItem {
  at: string
  from: Status
  to: Status
  reason: string
}

export interface Workspace {
  id: string
  name: string
  /** 目标项目目录（旧布局分组下是任务根目录）。 */
  path: string
  exists: boolean
  legacy: boolean
  sessionCount: number
  lastOpenedAt?: string | null
}

export interface DirEntry {
  name: string
  path: string
}

export interface Breadcrumb {
  name: string
  path: string
}

export interface BrowseResult {
  path: string
  parent?: string | null
  breadcrumb: Breadcrumb[]
  entries: DirEntry[]
  drives: string[]
  hasMeta: boolean
}

/** 目标模式的状态：`active` 推进中，`ended` 已结束（达成或出错，原因见 `endedReason`）。 */
export interface GoalInfo {
  /** 用户开启时填的目标原文。 */
  text: string
  status: 'active' | 'ended'
  startedAt: string
  endedAt?: string | null
  endedReason?: string | null
}

/** 执行清单单步状态：待做 / 进行中 / 已完成 / 卡住。 */
export type PlanStepStatus = 'pending' | 'doing' | 'done' | 'blocked'

export interface PlanStepInfo {
  id: number
  title: string
  /** 关联的验收项（如 `AC-8`）。 */
  acceptance?: string | null
  status: PlanStepStatus
  /** 标记完成时提交的证据路径（相对会话目录或项目目录）。 */
  evidence: string[]
  /** PM 的说明；卡住时写清需要用户做什么。 */
  note: string
  doneAt?: string | null
  /** 归属的开发轮次（报告编号），框架派这一步时写入。 */
  devRound?: number | null
  /** 归属的检查报告编号，框架在这一步通过时写入。 */
  reviewNo?: number | null
}

/** 会话级执行清单：独立于目标模式，没有目标也能用。 */
export interface PlanInfo {
  status: 'active' | 'completed' | 'abandoned'
  steps: PlanStepInfo[]
  createdAt: string
  updatedAt: string
  completedAt?: string | null
}

export interface Task {
  id: string
  title: string
  status: Status
  statusLabel: string
  actor: string
  busy: boolean
  rejectCount: number
  maxRejectCount: number
  pmSessionId: string
  devSessionId?: string | null
  /** 测试角色的独立会话；没跑过测试为 null。 */
  testSessionId?: string | null
  /** 测试角色绑定的 CLI 类型（没单独配时跟随开发）。 */
  testCli?: CliKind
  /** 测试角色的会话级模型（空串 = 跟随设置面板「测试」一栏）。 */
  testModel?: string
  /** 会话绑定的 PM / 开发 CLI 类型（建立会话时写死）。 */
  pmCli: CliKind
  devCli: CliKind
  /** 会话实际使用的模型（空串 = 交给 CLI 自选）。 */
  pmModel: string
  devModel: string
  /** true = 正在执行，此时不能换 agent（改模型不受限）。 */
  agentsLocked: boolean
  /** true = 刚换过 PM agent、新 agent 还没聊过，没有可压缩的新会话。 */
  pmFullReplay?: boolean
  /** 所属工作区；旧会话固定为 legacy。 */
  workspaceId: string
  /** 代码所在的目标目录。 */
  workDir: string
  hidden: boolean
  /** 正在执行的长任务；空闲时为 null。 */
  job?: JobInfo | null
  createdAt: string
  updatedAt: string
  lastError?: string | null
  artifacts: Artifacts
  history: HistoryItem[]
  hasChat: boolean
  /** PM 正在后台回复聊天（刷新页面后据此恢复「PM 正在思考」）。 */
  chatRunning?: boolean
  /** 正在手动压缩哪个角色（刷新页面、切走再切回都据此恢复「压缩中」）。 */
  compactingPm?: boolean
  compactingDev?: boolean
  compactingTest?: boolean
  /** 目标模式：没开过为 null；开了之后按 `status` 区分进行中 / 已结束。 */
  goal?: GoalInfo | null
  /** 执行清单：没提交过为 null；与目标模式相互独立。 */
  plan?: PlanInfo | null
  /** 各角色最近一次上下文用量（随任务详情常驻下发，角色标签开局就显示）。 */
  roleUsage?: { pm: RoleUsage | null; dev: RoleUsage | null; test: RoleUsage | null }
  /** 各角色会话运行态与排队数（随任务详情常驻下发，不用加载角色快照）。 */
  roleStatus?: { pm: RoleRuntime; dev: RoleRuntime; test: RoleRuntime }
  /** 提示词注入记录条数；徽标不用等「提示词」页签整表加载。 */
  promptCount?: number
}

/** 单个角色的会话运行态：`idle`/`connecting`/`running`/`error` + 排队数。 */
export interface RoleRuntime {
  status: string
  queued?: number
}

/** 单个角色的上下文用量：只有 used / size 两个数字。 */
export interface RoleUsage {
  used: number
  size?: number
}

export interface ChatMessage {
  role: 'user' | 'pm' | 'event' | 'report'
  text: string
  at: string
  /** 随消息附带的可点击文件（相对会话目录），点了直接弹预览。 */
  files?: string[]
  /** 随消息粘贴的图片（相对会话目录，落在 input/images/ 下）。 */
  images?: string[]
}

/** 粘贴上传后的图片：`path` 回传给发消息接口，`url` 直接给 `<img src>`。 */
export interface UploadedImage {
  path: string
  name: string
  size: number
  url: string
}

/** 草稿里挂着的一张图：后端已经把路径换算成可直接预览的地址。 */
export interface ChatDraftImage {
  path: string
  name: string
  url: string
}

/** 一个会话没发出去的输入内容。 */
export interface ChatDraft {
  text: string
  images: ChatDraftImage[]
}

export type RoleKey = 'pm' | 'dev' | 'test'

export interface SlashCommand {
  name: string
  description: string
  /** 命令类别：`skill` 表示该命令是 Agent 技能而非内置命令（由后端方言适配标注）。 */
  kind?: string
  input?: { hint?: string } | null
}

export interface ConfigOptionChoice {
  value: string
  name: string
  description?: string | null
}

export interface SessionConfigOption {
  id: string
  name: string
  type?: string
  category?: string
  description?: string | null
  currentValue?: string | boolean
  options?: ConfigOptionChoice[]
}

export interface SessionModeOption {
  id: string
  name: string
  description?: string | null
}

/** 角色 ACP 会话快照 + 本地 transcript 条目（结构化 JSON，字段随事件类型变化）。 */
export interface RoleSessionSnapshot {
  role: RoleKey
  status: string
  connected: boolean
  sessionId?: string | null
  agentInfo?: { name?: string; title?: string; version?: string } | null
  capabilities?: Record<string, unknown> | null
  commands: SlashCommand[]
  availableCommands?: SlashCommand[]
  configOptions: SessionConfigOption[]
  modes: SessionModeOption[]
  currentMode?: string | null
  usage?: { used?: number; size?: number; cost?: unknown } | null
  queued: number
  error?: string | null
  transcript: Record<string, unknown>[]
  /** 分段加载模式：full=整份；tail=末尾 N 条；live=旧后端下由本次实时事件拼出。 */
  transcriptMode?: 'full' | 'tail' | 'live' | string
  /** 是否还有更早的记录没有随本次响应下发。 */
  transcriptTruncated?: boolean
}

/** 角色窗口的一步：思考 / 工具调用 / 框架指令 / 执行计划 / 系统事件（一行摘要）。 */
export interface RoleStep {
  id: string
  at: string
  kind: string
  agent: string
  text: string
  /** 内联详情（框架事件本就小，直接带；工具详情走 getRoleStepDetail）。 */
  detail?: string | null
  /** 详情条目在 transcript 文件里的字节偏移，按需取详情时用。 */
  offsets?: number[]
  hasDetail: boolean
}

/** 一轮连续的角色执行（user/框架指令 → turn_end），折叠时只显示 summary。 */
export interface RoleTurn {
  id: string
  state: 'running' | 'done' | 'failed' | 'cancelled' | string
  startAt: string
  endAt?: string | null
  startOffset: number
  endOffset: number
  summary: string
  /** 步骤总数（含未随列表下发的 tool/thought）：折叠行的步数以它为准。 */
  stepCount: number
  steps: RoleStep[]
  /** afterOffset 增量窗口的常态：步骤被窗口起点截断，客户端要合并进既有轮。 */
  truncated?: boolean
  /** 增量游标落在轮内：这是续写片段，客户端并入既有轮次。 */
  partial?: boolean
  /** 仅客户端维护：本轮出现过的全部步骤 id（含已折叠的 tool/thought），用于增量去重计数。 */
  knownStepIds?: string[]
}

/** 开发/测试窗口的用户与角色气泡（PM 的气泡来自 chat.jsonl，走既有 /chat）。 */
export interface RoleBubble {
  id: string
  role: string
  at: string
  stage?: string | null
  text: string
  truncated?: boolean
}

/** 角色窗口一屏数据：按轮折叠的轨迹 + 气泡 + 独立框架通知 + 增量游标。 */
export interface RoleFeed {
  turns: RoleTurn[]
  bubbles: RoleBubble[]
  /** 不属于任何轮次的框架通知（轮次之间的编排事件、会话建立等）：按时间独立渲染。 */
  notices?: RoleStep[]
  /** 窗口内最大条目偏移：下一次增量轮询的 afterOffset。 */
  endOffset: number
  /** 窗口内最小条目偏移：向上翻更早轮次的 beforeOffset。 */
  windowStart: number
  /** 是否已读到 transcript 开头（false 表示还有更早的轮次没进窗口）。 */
  reachedStart: boolean
  /** 还有没有更早的轮次可翻页（窗口没到文件头，或返回前被 limit 截断）。 */
  hasMore: boolean
}

/** 一轮步骤的一页（默认 20 条）：展开/翻页时才向 /steps 取这一页。 */
export interface RoleStepWindow {
  offset: number
  total: number
  steps: RoleStep[]
  loading: boolean
  error?: string | null
}

/** 角色窗口在 App 层的完整状态：feed 数据 + 每轮步骤的分页窗口。 */
export interface RoleFeedState {
  feed: RoleFeed
  /** 正在向上翻更早的轮次。 */
  loadingOlder: boolean
  /** 每轮当前展示的步骤页（按 turnId 存，默认 20 条一页）。 */
  stepWindows: Record<string, RoleStepWindow>
}

/** 角色会话 SSE 事件（delta / entry / status / commands / config / usage / compaction）。 */
export interface SessionEvent {
  taskId: string
  role: RoleKey
  at: string
  kind: string
  payload: Record<string, unknown>
}

export interface ActivityEvent {
  taskId: string
  at: string
  /** `sync` 是「对话文件有新消息，重读一次」的纯同步信号，不进轨迹面板。 */
  kind: 'stage' | 'info' | 'warn' | 'error' | 'action' | 'chat' | 'sync' | 'event'
  agent?: string | null
  /** 轨迹行上那一句话。工具调用带 `description` 时就是它，否则是「工具名 + 参数」。 */
  text: string
  /**
   * 弹窗里补看的完整内容（目前是工具调用的原始命令）。
   *
   * 行内只放得下一句话，长命令放这里；没有值时弹窗只显示 `text`。
   */
  detail?: string | null
  /**
   * 该事件在会话 `timeline.md` 里的绝对序号（从 0 起）。
   *
   * 只有真正落进时间线的事件才有：`sync` / `chat` 这类纯信号没有序号，
   * 前端据此把它们排除在轨迹条数之外，也用它判断分页窗口是否首尾相接。
   */
  seq?: number
}

/** 轨迹分页结果：`total` 是整条时间线的事件总数，`offset` 是本页首条的绝对序号。 */
export interface ActivityPage {
  total: number
  offset: number
  events: ActivityEvent[]
}

/**
 * 一条提示词注入记录：框架每次给 PM / 开发注入提示词时在 `logs/prompts.jsonl` 留下的一行。
 *
 * 排查「agent 到底收到了什么」用：模板名说明这轮发的是哪份模板，
 * `vars` 是注入的占位符，`prompt` 是 agent 实际收到的渲染后全文。
 */
export interface PromptRecord {
  /** 本会话内的递增序号（从 1 起）。 */
  seq: number
  /** 注入时刻（本地时间，含日期）。 */
  at: string
  /** 角色：pm / dev / test。 */
  role: 'pm' | 'dev' | 'test'
  /** 实际启动的 CLI：pi / codebuddy / opencode … */
  cli: string
  /** 日志阶段名（chat、dev-2、review-1 …）。 */
  stage: string
  /** 主模板名（prompts.rs 的常量名）。 */
  template: string
  /** 提示词正文字符数。 */
  chars: number
  /** 注入的占位符变量（键值对）。 */
  vars: [string, string][]
  /** 渲染后的完整提示词。 */
  prompt: string
}

/** 提示词记录整表：一个会话几十条、单条几 KB，直接整表返回，前端本地筛选。 */
export interface PromptPage {
  total: number
  items: PromptRecord[]
}

/** 遥测面板里的托管进程：本工作区里由框架托管的长跑进程（如 dev server）。 */
export interface ProcessInfo {
  name: string
  /** 完整启动命令行。 */
  command: string
  /** 启动时的工作目录（项目目录内的绝对路径）。 */
  cwd: string
  pid: number
  /** 日志相对会话目录的路径与绝对路径。 */
  log: string
  logPath: string
  startedAt: string
  stoppedAt?: string | null
  /** 进程自己退出的退出码；被框架停掉时可能为空。 */
  exitCode?: number | null
  /** agent 启动时上报的预期端口，仅用于展示与点击访问。 */
  port?: number | null
  /** 拉起它的会话 ID；旧台账没有该字段。 */
  taskId?: string | null
  running: boolean
  aliveSeconds: number
}

export interface FileEntry {
  path: string
  size: number
}

/** 项目目录里的一个文件。 */
export interface CodeFileEntry {
  /** 相对项目目录的路径（正斜杠）。 */
  path: string
  size: number
  /** 二进制文件：不提供文本预览。 */
  binary: boolean
  /** 图片文件：走图片预览。 */
  image: boolean
}

export interface CodeFiles {
  workDir: string
  exists: boolean
  files: CodeFileEntry[]
}

export interface AcceptanceItem {
  id: string
  text: string
}

export type CliKind = 'pi' | 'codebuddy' | 'opencode'

export interface AgentSettings {
  cli: CliKind
  model?: string | null
}

/** 会话内改 agent：`cli` 省略 = 只改模型，`model` 空串 = 交给 CLI 自选。 */
export interface AgentPatch {
  cli?: CliKind
  model?: string
}

export interface AppConfig {
  /** config.json：静态配置（工作区、命令、打回上限等）。 */
  path: string
  /** 设置库（SQLite）：CLI/模型的实际存储。 */
  settingsDb: string
  pm: AgentSettings
  dev: AgentSettings
  /** 独立测试角色：不单独配时跟随开发。 */
  test: AgentSettings
}

export interface ModelInfo {
  id: string
  provider?: string
  context?: string
  thinking?: boolean
  images?: boolean
}

/** `/api/models/events` 推送的单份模型列表快照。 */
export interface ModelListSnapshot {
  cli: CliKind
  models: ModelInfo[]
  fetchedAt: string
  updatedAt: number
}

/** 技能来源：全局库复制而来（global），或项目级原生存放（project）。 */
export type SkillSource = 'global' | 'project'

/** 设置页 / 右侧面板里的一条技能。 */
export interface SkillInfo {
  name: string
  source: SkillSource
  workspaceId?: string | null
  description: string
  files: number
  pmEnabled: boolean
  devEnabled: boolean
  testEnabled: boolean
  /** 登记行是否存在（磁盘上有、库里没登记的目录也会出现在工作区列表里）。 */
  registered: boolean
  onDisk: boolean
  /** SKILL.md 绝对路径；不在磁盘上时为空串。 */
  skillMd: string
}

/** 某工作区最近一次技能副本同步的结果。 */
export interface SkillSyncStatus {
  at: string
  ok: boolean
  message: string
}

/** 项目目录里的一个 git 改动。 */
export interface GitChange {
  /** 相对项目目录的路径（正斜杠）。 */
  path: string
  /** 两字母状态，如 M / A / D / R / ??。 */
  status: string
  /** 中文标签：新增 / 修改 / 删除 / 重命名 / 冲突。 */
  label: string
  /** 未跟踪的新文件：没有 diff，展示全文。 */
  untracked: boolean
}

export interface GitChanges {
  isRepo: boolean
  workDir: string
  /** 项目目录所属仓库的根（项目目录本身就是仓库根时与 workDir 一致）。 */
  repoRoot: string | null
  files: GitChange[]
}

/** 一条提交的摘要。 */
export interface GitCommitInfo {
  /** 短哈希。 */
  hash: string
  /** 提交说明的第一行。 */
  subject: string
  /** 提交时间（UNIX 秒）。 */
  time: number
  /** 作者名。 */
  author: string
}

/** 一个分支的概要。 */
export interface GitBranchInfo {
  /** 短名：本地 `main`，远程 `origin/main`。 */
  name: string
  isRemote: boolean
  /** 是不是 HEAD 当前所在分支。 */
  isCurrent: boolean
  hash: string
  /** 分支最新一条提交的说明。 */
  subject: string
  /** 分支最新一条提交的时间（UNIX 秒）。 */
  time: number
}

/** 仓库分支总览。 */
export interface GitBranches {
  isRepo: boolean
  workDir: string
  /** HEAD 当前分支短名；HEAD 分离时为 null。 */
  current: string | null
  /** 当前分支的推送远程名（如 origin）；没设置上游时为 null。 */
  pushRemote: string | null
  /** 当前分支在远程上的对应分支名（不含远程前缀）。 */
  upstreamBranch: string | null
  /** 本地分支在前、远程分支在后。 */
  branches: GitBranchInfo[]
}

/** 按分支预览的提交列表。 */
export interface GitCommits {
  branch: string
  /** 看的是不是当前分支。 */
  isCurrent: boolean
  /** 当前分支有没有设置上游。 */
  hasUpstream: boolean
  /** 相对参照（上游或 HEAD）多出/缺少的提交数。 */
  ahead: number
  behind: number
  commits: GitCommitInfo[]
}

/** 一次成功推送的结果。 */
export interface GitPushOutcome {
  branch: string
  remote: string
  upstreamBranch: string
  /** 本次推上去的提交数。 */
  pushed: number
}

/**
 * 统一的请求错误：`status` 是 HTTP 状态码，`0` 表示压根没连上（fetch 直接抛错）。
 *
 * 前端据此区分「业务报错」与「后端没起来 / 正在重启」——后者要自动重连，
 * 不能只弹一个 toast 就当没事发生。
 */
export class ApiError extends Error {
  readonly status: number

  constructor(message: string, status: number) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

/** 后端不可用的判定：网络层直接失败，或代理/网关回了 5xx。 */
export function isOfflineError(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 0 || error.status >= 502)
}

/** 把错误响应翻译成中文提示；Vite 代理在后端没起来时回的是 502 空 body。 */
async function errorMessage(res: Response, action = '请求'): Promise<string> {
  let message =
    res.status >= 502
      ? `后端未就绪（${res.status}），可能正在重启`
      : `${action}失败（${res.status}）`
  try {
    const body = await res.json()
    if (body?.error) message = body.error
  } catch {
    /* 非 JSON 错误体（例如代理的 502 空响应） */
  }
  return message
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  let res: Response
  try {
    res = await fetch(`/api${path}`, {
      headers: { 'Content-Type': 'application/json' },
      ...init,
    })
  } catch {
    // fetch 只在网络层失败时抛错：后端被停掉、正在重启，或端口不通。
    throw new ApiError('后端未连接：无法访问 /api', 0)
  }
  if (!res.ok) {
    throw new ApiError(await errorMessage(res), res.status)
  }
  if (res.status === 202 || res.status === 204) {
    return undefined as T
  }
  return (await res.json()) as T
}

export const api = {
  /**
   * 轻量探活。`instance` 是后端进程的启动标识：前后两次不同就说明后端重启过，
   * 前端据此知道「总线里的回放不可信，必须整体重拉」。
   */
  health: () => request<{ ok: boolean; instance?: number }>('/health'),
  getConfig: () => request<AppConfig>('/config'),
  saveConfig: (config: { pm: AgentSettings; dev: AgentSettings; test?: AgentSettings }) =>
    request<AppConfig>('/config', { method: 'PUT', body: JSON.stringify(config) }),
  listModels: (cli: CliKind, refresh = false) =>
    request<ModelInfo[]>(`/models?cli=${cli}${refresh ? '&refresh=true' : ''}`),
  listTasks: () => request<Task[]>('/tasks'),
  listWorkspaces: () => request<Workspace[]>('/workspaces'),
  /** 打开目录作为工作区；同一目录重复打开只刷新最近使用时间。 */
  openWorkspace: (path: string, name?: string) =>
    request<Workspace>('/workspaces', { method: 'POST', body: JSON.stringify({ path, name }) }),
  removeWorkspace: (id: string) =>
    request<void>(`/workspaces/${id}`, { method: 'DELETE' }),
  /** 用外部程序打开工作区目录：文件管理器 / VS Code / 终端。 */
  openInApp: (id: string, target: 'explorer' | 'vscode' | 'terminal') =>
    request<void>(`/workspaces/${id}/open`, {
      method: 'POST',
      body: JSON.stringify({ target }),
    }),
  browse: (path?: string) =>
    request<BrowseResult>(`/browse?path=${encodeURIComponent(path ?? '')}`),
  /** requestId 用于幂等：同一次点击重复提交时后端只建一个会话。 */
  createTask: (workspaceId: string, title?: string, requestId?: string) =>
    request<Task>('/tasks', {
      method: 'POST',
      body: JSON.stringify({ workspaceId, title, requestId }),
    }),
  getTask: (id: string) => request<Task>(`/tasks/${id}`),
  renameTask: (id: string, title: string) =>
    request<Task>(`/tasks/${id}`, { method: 'PATCH', body: JSON.stringify({ title }) }),
  /** 会话内改模型（随时）与 agent 类型（仅会话开始前）。 */
  updateTaskAgents: (
    id: string,
    patch: { pm?: AgentPatch; dev?: AgentPatch; test?: AgentPatch },
  ) =>
    request<Task>(`/tasks/${id}/agents`, { method: 'PUT', body: JSON.stringify(patch) }),
  /** 软删除：任务目录保留在 .ai-team 下，只从列表移除。 */
  deleteTask: (id: string) => request<Task>(`/tasks/${id}`, { method: 'DELETE' }),
  chat: (id: string) => request<ChatMessage[]>(`/tasks/${id}/chat`),
  /**
   * 粘贴图片：直接把 Blob 作为请求体发过去，后端按文件头判定类型并存到会话目录。
   *
   * 不用 `request()`：它会强制 `Content-Type: application/json` 并解析 JSON 响应体，
   * 这里要发裸二进制。
   */
  uploadChatImage: async (id: string, blob: Blob): Promise<UploadedImage> => {
    let res: Response
    try {
      res = await fetch(`/api/tasks/${id}/chat/image`, { method: 'POST', body: blob })
    } catch {
      throw new ApiError('后端未连接：无法上传图片', 0)
    }
    if (!res.ok) {
      throw new ApiError(await errorMessage(res, '上传图片'), res.status)
    }
    return (await res.json()) as UploadedImage
  },
  /** 角色 ACP 会话快照 + 全量 transcript（调试用；界面走 meta + turns）。 */
  getRoleSession: (id: string, role: RoleKey) =>
    request<RoleSessionSnapshot>(`/tasks/${id}/sessions/${role}`),
  /** 角色会话轻量快照：连接状态/会话 ID/命令/配置/用量，不带 transcript。 */
  getRoleSessionMeta: (id: string, role: RoleKey) =>
    request<RoleSessionSnapshot>(`/tasks/${id}/sessions/${role}/meta`),
  /** 角色窗口轮次列表：首屏/翻页/增量（afterOffset 只回新增部分，客户端按 id 合并）。 */
  getRoleTurns: (
    id: string,
    role: RoleKey,
    opts: { limit?: number; afterOffset?: number; beforeOffset?: number } = {},
  ) => {
    const params = new URLSearchParams()
    if (opts.limit) params.set('limit', String(opts.limit))
    if (opts.afterOffset !== undefined) params.set('afterOffset', String(opts.afterOffset))
    if (opts.beforeOffset !== undefined) params.set('beforeOffset', String(opts.beforeOffset))
    const query = params.toString()
    return request<RoleFeed>(`/tasks/${id}/sessions/${role}/turns${query ? `?${query}` : ''}`)
  },
  /** 展开单轮/翻步骤页：只取该轮的一页步骤（默认 20 条）。 */
  getRoleTurnSteps: (
    id: string,
    role: RoleKey,
    turnId: string,
    offset?: number,
    limit = 20,
  ) => {
    const query = new URLSearchParams({
      turn: turnId,
      limit: String(limit),
    })
    if (offset !== undefined) query.set('offset', String(offset))
    return request<RoleTurn>(`/tasks/${id}/sessions/${role}/steps?${query.toString()}`)
  },
  /** 单个步骤的完整详情（工具 rawInput/rawOutput、思考正文、计划条目）。 */
  getRoleStepDetail: (id: string, role: RoleKey, offsets: number[]) =>
    request<{ text: string; truncated: boolean }>(
      `/tasks/${id}/sessions/${role}/step?offsets=${offsets.join(',')}`,
    ),
  /** 向角色会话原样发送一条用户消息（dev / test 会话窗口用；PM 仍走 /chat）。 */
  sendRolePrompt: (id: string, role: RoleKey, message: string) =>
    request<{ started: boolean }>(`/tasks/${id}/sessions/${role}/prompt`, {
      method: 'POST',
      body: JSON.stringify({ message }),
    }),
  /** 取消角色会话当前 turn。 */
  cancelRole: (id: string, role: RoleKey) =>
    request<{ accepted: boolean }>(`/tasks/${id}/sessions/${role}/cancel`, {
      method: 'POST',
    }),
  /** 轮换角色会话到全新会话。 */
  newRoleSession: (id: string, role: RoleKey) =>
    request<{ ok: boolean }>(`/tasks/${id}/sessions/${role}/new`, { method: 'POST' }),
  /** 切换角色会话的 config option 或 mode。 */
  setRoleConfig: (
    id: string,
    role: RoleKey,
    patch: { configId?: string; value?: unknown; modeId?: string },
  ) =>
    request<{
      ok: boolean
      result?: {
        configOptions?: SessionConfigOption[]
        modes?: SessionModeOption[]
        currentModeId?: string | null
        /** 角色正在跑本轮：选择已保存，下一轮开始前生效。 */
        pending?: boolean
      }
    }>(`/tasks/${id}/sessions/${role}/config`, {
      method: 'POST',
      body: JSON.stringify(patch),
    }),
  /** 聊天改为后台执行：请求立即返回 202，回复经 SSE/轮询收取。 */
  sendChat: (id: string, message: string, images: string[] = []) =>
    request<{ started: boolean }>(`/tasks/${id}/chat`, {
      method: 'POST',
      body: JSON.stringify({ message, images }),
    }),
  retryChat: (id: string) =>
    request<{ started: boolean }>(`/tasks/${id}/chat/retry`, { method: 'POST' }),
  /**
   * 开启目标模式：目标原文由界面弹窗提交（不是「下一条聊天消息」）。
   * 202 只代表受理，PM 的开场安排在随后的目标追问里。
   */
  setGoal: (id: string, goal: string) =>
    request<{ started: boolean }>(`/tasks/${id}/goal`, {
      method: 'POST',
      body: JSON.stringify({ goal }),
    }),
  /** 取会话草稿（没存过时是空的 text 与 images）。 */
  getChatDraft: (id: string) => request<ChatDraft>(`/tasks/${id}/draft`),
  /**
   * 保存草稿。不用 `request()`：它在失败时会抛错，而草稿是尽力而为的数据，
   * 打字过程中弹个错误框只会打断输入，存不上就等下一次输入再存。
   *
   * `keepalive` 给页面关闭/刷新时的最后一冲：普通请求会随卸载被取消。
   */
  saveChatDraft: async (
    id: string,
    text: string,
    images: string[],
    keepalive = false,
  ): Promise<void> => {
    try {
      await fetch(`/api/tasks/${id}/draft`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ text, images }),
        keepalive,
      })
    } catch {
      /* 后端没起来就算了，草稿丢了不影响别的 */
    }
  },
  /**
   * 手动压缩某个角色的会话上下文（pi / codebuddy / opencode 均支持）。
   * 202 立即返回，结果通过 SSE 的 `info` 事件回来。
   */
  compactTask: (id: string, target: 'pm' | 'dev' | 'test' = 'pm', instructions?: string) =>
    request<void>(`/tasks/${id}/compact`, {
      method: 'POST',
      body: JSON.stringify({ target, instructions }),
    }),
  /**
   * 轨迹分页：`offset` 是首条事件的绝对序号，省略则取最后 `limit` 条。
   * 后端按事件（不是按行）截断，并回传总数供面板显示。
   */
  activity: (id: string, opts: { offset?: number; limit?: number } = {}) => {
    const limit = opts.limit ?? 100
    const offset = opts.offset === undefined ? '' : `&offset=${opts.offset}`
    return request<ActivityPage>(`/tasks/${id}/activity?limit=${limit}${offset}`)
  },
  /** 提示词注入记录整表：框架每次给 PM / 开发注入提示词的完整档案。 */
  prompts: (id: string) => request<PromptPage>(`/tasks/${id}/prompts`),
  files: (id: string) => request<FileEntry[]>(`/tasks/${id}/files`),
  /** 用系统默认文件管理器打开本会话的产物目录（`.ai-team/task-*`）。 */
  openArtifactDir: (id: string) => request<void>(`/tasks/${id}/open`, { method: 'POST' }),
  /** 本工作区里正在跑的托管进程（遥测面板的「托管进程」卡片，同工作区共享）。 */
  processes: (id: string) =>
    request<{ processes: ProcessInfo[] }>(`/tasks/${id}/processes`),
  /** 停掉本工作区的某个托管进程；进程属于工作区，同工作区任何会话都能停。 */
  stopProcess: (id: string, name: string) =>
    request<{ accepted: boolean; stopped: string[] }>(`/tasks/${id}/processes/stop`, {
      method: 'POST',
      body: JSON.stringify({ name }),
    }),
  /** 用系统文件管理器打开项目目录内的某个子目录（进程工作目录）。 */
  openProcessDir: (id: string, path: string) =>
    request<void>(`/tasks/${id}/open-dir`, {
      method: 'POST',
      body: JSON.stringify({ path }),
    }),
  file: (id: string, path: string) =>
    request<{ path: string; content: string; truncated: boolean }>(
      `/tasks/${id}/file?path=${encodeURIComponent(path)}`,
    ),
  /** 会话目录里的图片/资源字节地址（聊天粘贴的图用它做缩略图与大图预览）。 */
  taskAssetUrl: (id: string, path: string) =>
    `/api/tasks/${id}/file/raw?path=${encodeURIComponent(path)}`,
  /** 让 PM 通读项目目录，在项目根生成 AGENTS.md（项目说明书）。 */
  generateContext: (id: string) =>
    request<void>(`/tasks/${id}/context`, { method: 'POST' }),
  /** 项目目录里的文件列表；binary 为真时不给预览。 */
  codeFiles: (id: string) => request<CodeFiles>(`/tasks/${id}/code`),
  codeFile: (id: string, path: string) =>
    request<{ path: string; content: string; truncated: boolean }>(
      `/tasks/${id}/code/file?path=${encodeURIComponent(path)}`,
    ),
  /** 图片字节地址，直接给 `<img src>` 用（`request()` 会补 `/api`，这里自己带上）。 */
  codeRawUrl: (id: string, path: string) =>
    `/api/tasks/${id}/code/raw?path=${encodeURIComponent(path)}`,

  /** 项目目录里的 git 改动（只读）。 */
  gitChanges: (id: string) => request<GitChanges>(`/tasks/${id}/git`),
  gitDiff: (id: string, path: string) =>
    request<{
      path: string
      lines: Array<{ op: 'add' | 'del' | 'ctx'; text: string }>
      truncated: boolean
    }>(`/tasks/${id}/git/diff?path=${encodeURIComponent(path)}`),
  /** 仓库所有分支概览（只读）。 */
  gitBranches: (id: string) => request<GitBranches>(`/tasks/${id}/git/branches`),
  /** 预览某个分支的提交（不切换，只读）；branch 传空串看当前 HEAD。 */
  gitBranchCommits: (id: string, branch: string) =>
    request<GitCommits>(`/tasks/${id}/git/commits?branch=${encodeURIComponent(branch)}`),
  /** 把当前分支推送到它已设置的上游（写操作）。 */
  gitPush: (id: string) =>
    request<GitPushOutcome>(`/tasks/${id}/git/push`, { method: 'POST' }),
  /**
   * 按角色停止：`target: 'pm'` 停 PM 名下正在跑的事（聊天回复，或写文档/
   * 画原型/检查/说明书这类 PM 侧长任务；聊天框旁与遥测面板 PM 行共用），
   * `target: 'dev'` 停开发长任务（遥测面板开发者卡片上的停止键）。
   * 没有「暂停档」：停止即回空闲。
   */
  stopTask: (id: string, target: 'pm' | 'dev' | 'test') =>
    request<void>(`/tasks/${id}/stop`, {
      method: 'POST',
      body: JSON.stringify({ target }),
    }),

  /** 用户手动结束执行清单（清单作废，已完成的步骤记录保留）。 */
  stopPlan: (id: string) =>
    request<void>(`/tasks/${id}/plan/stop`, { method: 'POST' }),

  // ---------- 技能管理 ----------

  /** 全局技能列表。 */
  listSkills: () => request<{ skills: SkillInfo[] }>('/skills'),
  /** 从本地目录导入技能到全局库（目录名即技能名）。 */
  importSkill: (path: string) =>
    request<{ name: string; files: number }>('/skills/import', {
      method: 'POST',
      body: JSON.stringify({ path }),
    }),
  deleteSkill: (name: string) => request<{ ok: boolean }>(`/skills/${encodeURIComponent(name)}`, { method: 'DELETE' }),
  /** 全局技能分配：一处勾选所有项目生效。 */
  assignSkill: (name: string, pm: boolean, dev: boolean, test: boolean) =>
    request<{ ok: boolean }>(`/skills/${encodeURIComponent(name)}/assign`, {
      method: 'PUT',
      body: JSON.stringify({ pm, dev, test }),
    }),
  /** 本工作区已加载的技能副本（右侧面板数据源，磁盘实际内容）。 */
  workspaceSkills: (id: string) =>
    request<{ skills: SkillInfo[]; sync?: SkillSyncStatus | null; skillsDir: string }>(
      `/workspaces/${id}/skills`,
    ),
  /** 导入（带 path）或登记磁盘上已有的项目级技能。 */
  importWorkspaceSkill: (id: string, body: { name?: string; path?: string }) =>
    request<{ name: string }>(`/workspaces/${id}/skills/import`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  deleteWorkspaceSkill: (id: string, name: string) =>
    request<{ ok: boolean }>(`/workspaces/${id}/skills/${encodeURIComponent(name)}`, {
      method: 'DELETE',
    }),
  /** 项目级技能分配：仅本工作区生效。 */
  assignWorkspaceSkill: (id: string, name: string, pm: boolean, dev: boolean, test: boolean) =>
    request<{ ok: boolean }>(`/workspaces/${id}/skills/${encodeURIComponent(name)}/assign`, {
      method: 'PUT',
      body: JSON.stringify({ pm, dev, test }),
    }),
}
