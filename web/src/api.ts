export type Status =
  | 'inputReady'
  | 'chatting'
  | 'docsGenerating'
  | 'docsReady'
  | 'awaitingDocConfirm'
  | 'devRunning'
  | 'reviewing'
  | 'devFixing'
  | 'patchRunning'
  | 'opsRunning'
  | 'delivered'
  | 'awaitingAcceptance'
  | 'accepted'
  | 'paused'

export interface Artifacts {
  inputRequirement?: string | null
  requirementDoc?: string | null
  acceptanceDoc?: string | null
  handoffDoc?: string | null
  codeDir?: string | null
  devReport?: string | null
  reviews: string[]
  delivery?: string | null
}

export interface HistoryItem {
  at: string
  from: Status
  to: Status
  reason: string
}

export interface Iteration {
  id: string
  projectId: string
  title: string
  kind: 'feature' | 'module' | 'refactor'
  status: Status
  devSessionId?: string | null
  docsDir: string
  createdAt: string
  acceptedAt?: string | null
}

export type ChangeKind = 'patch' | 'feature' | 'module' | 'project' | 'ops'

export interface ChangeProposal {
  id: string
  kind: ChangeKind
  title: string
  reason: string
  requirement: string
  status?: 'proposed' | 'running' | 'done' | 'rejected' | 'superseded'
  /** PM 同一轮里还有待用户回答的问题：调度器不会自动执行。 */
  needsAnswer?: boolean
  /** 具体待回答的问题。 */
  questions?: string[]
  result?: string | null
  commit?: boolean
  createdAt: string
}

export type ActionKind = 'generateDocs' | 'startDev' | 'accept' | 'rejectAcceptance'

export interface ActionProposal {
  id: string
  kind: ActionKind
  reason: string
  target?: 'dev' | 'docs' | null
  acs: string[]
  note?: string | null
  createdAt: string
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
  /** 所属工作区；旧会话固定为 legacy。 */
  workspaceId: string
  /** 代码所在的目标目录。 */
  workDir: string
  hidden: boolean
  projectId: string
  iterationId?: string | null
  iterations: Iteration[]
  pendingChange?: ChangeProposal | null
  pendingAction?: ActionProposal | null
  suspendedChange?: ChangeProposal | null
  changePhase?: 'patchDocs' | 'patchDev' | 'ops' | null
  pausedFrom?: Status | null
  createdAt: string
  updatedAt: string
  lastError?: string | null
  artifacts: Artifacts
  history: HistoryItem[]
  hasChat: boolean
}

export interface ChatMessage {
  role: 'user' | 'pm' | 'event' | 'report'
  text: string
  at: string
  /** 随消息附带的可点击文件（相对会话目录），点了直接弹预览。 */
  files?: string[]
}

export interface ActivityEvent {
  taskId: string
  at: string
  kind: 'stage' | 'info' | 'warn' | 'error' | 'action'
  agent?: string | null
  text: string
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

export type CliKind = 'pi' | 'codebuddy'

export interface AgentSettings {
  cli: CliKind
  model?: string | null
  timeoutMinutes?: number | null
}

export interface AppConfig {
  /** config.json：静态配置（工作区、命令、打回上限等）。 */
  path: string
  /** 设置库（SQLite）：CLI/模型/超时的实际存储。 */
  settingsDb: string
  pm: AgentSettings
  dev: AgentSettings
}

export interface ModelInfo {
  id: string
  provider?: string
  context?: string
  thinking?: boolean
  images?: boolean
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

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(`/api${path}`, {
    headers: { 'Content-Type': 'application/json' },
    ...init,
  })
  if (!res.ok) {
    let message = `请求失败（${res.status}）`
    try {
      const body = await res.json()
      if (body?.error) message = body.error
    } catch {
      /* ignore */
    }
    throw new Error(message)
  }
  if (res.status === 202 || res.status === 204) {
    return undefined as T
  }
  return (await res.json()) as T
}

export const api = {
  getConfig: () => request<AppConfig>('/config'),
  saveConfig: (config: { pm: AgentSettings; dev: AgentSettings }) =>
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
  /** 软删除：任务目录保留在 .ai-team 下，只从列表移除。 */
  deleteTask: (id: string) => request<Task>(`/tasks/${id}`, { method: 'DELETE' }),
  createIteration: (
    id: string,
    input: { title: string; requirement: string; kind?: 'feature' | 'module' | 'refactor' },
  ) =>
    request<Task>(`/tasks/${id}/iterations`, {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  confirmChange: (id: string) =>
    request<Task>(`/tasks/${id}/change/confirm`, { method: 'POST' }),
  dismissChange: (id: string) =>
    request<Task>(`/tasks/${id}/change`, { method: 'DELETE' }),
  confirmAction: (id: string) =>
    request<void>(`/tasks/${id}/action/confirm`, { method: 'POST' }),
  dismissAction: (id: string) =>
    request<Task>(`/tasks/${id}/action`, { method: 'DELETE' }),
  chat: (id: string) => request<ChatMessage[]>(`/tasks/${id}/chat`),
  sendChat: (id: string, message: string) =>
    request<{ reply: string }>(`/tasks/${id}/chat`, {
      method: 'POST',
      body: JSON.stringify({ message }),
    }),
  retryChat: (id: string) =>
    request<{ reply: string }>(`/tasks/${id}/chat/retry`, { method: 'POST' }),
  activity: (id: string, limit = 300) =>
    request<ActivityEvent[]>(`/tasks/${id}/activity?limit=${limit}`),
  files: (id: string) => request<FileEntry[]>(`/tasks/${id}/files`),
  acceptance: (id: string) => request<AcceptanceItem[]>(`/tasks/${id}/acceptance`),
  file: (id: string, path: string) =>
    request<{ path: string; content: string; truncated: boolean }>(
      `/tasks/${id}/file?path=${encodeURIComponent(path)}`,
    ),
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
  generateDocs: (id: string, feedback?: string) =>
    request<void>(`/tasks/${id}/docs`, {
      method: 'POST',
      body: JSON.stringify({ feedback: feedback ?? null }),
    }),
  confirmDocs: (id: string) => request<void>(`/tasks/${id}/docs/confirm`, { method: 'POST' }),
  pauseTask: (id: string, reason?: string) =>
    request<void>(`/tasks/${id}/pause`, {
      method: 'POST',
      body: JSON.stringify({ reason: reason ?? null }),
    }),
  resumeTask: (id: string) => request<void>(`/tasks/${id}/resume`, { method: 'POST' }),
  rejectDocs: (id: string, feedback: string) =>
    request<void>(`/tasks/${id}/docs/reject`, {
      method: 'POST',
      body: JSON.stringify({ feedback }),
    }),
  accept: (id: string) => request<Task>(`/tasks/${id}/accept`, { method: 'POST' }),
  reject: (id: string, feedback: string, target: 'dev' | 'docs' = 'dev') =>
    request<void>(`/tasks/${id}/reject`, {
      method: 'POST',
      body: JSON.stringify({ feedback, target }),
    }),
}
