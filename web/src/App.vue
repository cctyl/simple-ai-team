<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  api,
  type ActivityEvent,
  type ChatMessage,
  type FileEntry,
  type Task,
  type Workspace,
} from './api'
import SessionSidebar from './components/SessionSidebar.vue'
import StatusBar from './components/StatusBar.vue'
import ChatPanel from './components/ChatPanel.vue'
import RightPanel from './components/RightPanel.vue'
import FilePreviewModal from './components/FilePreviewModal.vue'
import DiffModal from './components/DiffModal.vue'
import SettingsPanel from './components/SettingsPanel.vue'
import WorkspacePicker from './components/WorkspacePicker.vue'

const tasks = ref<Task[]>([])
const workspaces = ref<Workspace[]>([])
const currentId = ref<string | null>(null)
const current = ref<Task | null>(null)
const messages = ref<ChatMessage[]>([])
const events = ref<ActivityEvent[]>([])
const files = ref<FileEntry[]>([])
const tab = ref<'tele' | 'files' | 'code' | 'diff'>('tele')
const selectedPath = ref<string | null>(null)
/** 正在预览的项目目录文件，与会话数据文件分开记，避免高亮串台。 */
const codePath = ref<string | null>(null)
const previewScope = ref<'task' | 'code'>('task')
/** 图片预览地址；非空时弹窗显示图片而不是文本。 */
const previewImage = ref<string | null>(null)

const IMAGE_EXTS = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'avif', 'svg']
function isImagePath(path: string): boolean {
  const ext = path.split('.').pop()?.toLowerCase() ?? ''
  return IMAGE_EXTS.includes(ext)
}
const fileContent = ref('')
const truncated = ref(false)
const loadingFile = ref(false)
const showFilePreview = ref(false)
const loadingTasks = ref(true)
const creating = ref(false)
/** 正在哪个工作区下建会话（按钮文案用）。 */
const creatingIn = ref<string | null>(null)
const showPicker = ref(false)
const sending = ref(false)
const pendingMessage = ref('')
/** 「发送中」属于哪个会话：切走再切回时不能把气泡算到别的会话头上。 */
const pendingTaskId = ref('')
/** 当前会话是否正在等 PM 回复（乐观气泡只属于发起它的那个会话）。 */
const sendingHere = computed(
  () => sending.value && Boolean(currentId.value) && pendingTaskId.value === currentId.value,
)
const pendingForCurrent = computed(() => (sendingHere.value ? pendingMessage.value : ''))
const toast = ref('')
const showPanel = ref(true)
const showSettings = ref(false)

/* ---- 右侧面板宽度：拖动分隔条调整，记住上次的值 ---- */

const PANEL_MIN = 300
const PANEL_MAX = 760
const PANEL_DEFAULT = 380
const PANEL_STORE_KEY = 'ai-team.panel-width'

/** 面板最多占掉窗口的一半，剩下的留给聊天区。 */
function clampPanelWidth(value: number): number {
  const ceiling = Math.max(PANEL_MIN, Math.min(PANEL_MAX, window.innerWidth - 560))
  return Math.round(Math.min(Math.max(value, PANEL_MIN), ceiling))
}

function readPanelWidth(): number {
  try {
    const saved = Number(window.localStorage.getItem(PANEL_STORE_KEY))
    if (Number.isFinite(saved) && saved > 0) return clampPanelWidth(saved)
  } catch {
    /* 隐私模式下读不到存储，用默认值 */
  }
  return clampPanelWidth(PANEL_DEFAULT)
}

const panelWidth = ref(readPanelWidth())
const resizingPanel = ref(false)
let resizeStartX = 0
let resizeStartWidth = 0

function persistPanelWidth() {
  try {
    window.localStorage.setItem(PANEL_STORE_KEY, String(panelWidth.value))
  } catch {
    /* 存不上就算了，不影响本次使用 */
  }
}

/* ---- 上次打开的会话：刷新后优先回到它，而不是按「最近更新」重挑 ---- */

const LAST_TASK_KEY = 'ai-team.last-task'

function readLastTaskId(): string {
  try {
    return window.localStorage.getItem(LAST_TASK_KEY) ?? ''
  } catch {
    return ''
  }
}

function persistLastTaskId(id: string) {
  try {
    window.localStorage.setItem(LAST_TASK_KEY, id)
  } catch {
    /* 隐私模式下写不了 localStorage，退化为按规则挑一个 */
  }
}

function startPanelResize(event: PointerEvent) {
  if (event.button !== 0) return
  resizingPanel.value = true
  resizeStartX = event.clientX
  resizeStartWidth = panelWidth.value
  document.body.classList.add('panel-resizing')
  window.addEventListener('pointermove', onPanelResize)
  window.addEventListener('pointerup', stopPanelResize)
  window.addEventListener('pointercancel', stopPanelResize)
}

function onPanelResize(event: PointerEvent) {
  if (!resizingPanel.value) return
  panelWidth.value = clampPanelWidth(resizeStartWidth - (event.clientX - resizeStartX))
}

function stopPanelResize() {
  if (!resizingPanel.value) return
  resizingPanel.value = false
  document.body.classList.remove('panel-resizing')
  window.removeEventListener('pointermove', onPanelResize)
  window.removeEventListener('pointerup', stopPanelResize)
  window.removeEventListener('pointercancel', stopPanelResize)
  persistPanelWidth()
}

/** 双击分隔条复位默认宽度。 */
function resetPanelWidth() {
  panelWidth.value = clampPanelWidth(PANEL_DEFAULT)
  persistPanelWidth()
}

/** 分隔条聚焦时用左右方向键微调。 */
function nudgePanelWidth(delta: number) {
  panelWidth.value = clampPanelWidth(panelWidth.value + delta)
  persistPanelWidth()
}

function onWindowResize() {
  panelWidth.value = clampPanelWidth(panelWidth.value)
}

let source: EventSource | null = null
let pollTimer: number | undefined
let refreshTimer: number | undefined
let toastTimer: number | undefined

const panelVisible = computed(() => showPanel.value && Boolean(current.value))

/** 当前会话所属工作区，用于顶栏徽标。 */
const currentWorkspace = computed<Workspace | null>(() => {
  const id = current.value?.workspaceId
  if (!id) return null
  return workspaces.value.find((workspace) => workspace.id === id) ?? null
})

const currentWorkspacePath = computed(
  () => currentWorkspace.value?.path ?? current.value?.workDir ?? '',
)

/** 外部打开：文件管理器 / VS Code / 终端。 */
const openMenu = ref(false)
const openingApp = ref('')
const OPEN_TARGETS = [
  { key: 'explorer', label: '文件管理器', hint: '默认' },
  { key: 'vscode', label: 'VS Code', hint: '' },
  { key: 'terminal', label: '终端', hint: '' },
] as const

const OPEN_LABELS: Record<string, string> = {
  explorer: '文件管理器',
  vscode: 'VS Code',
  terminal: '终端',
}

function toggleOpenMenu() {
  openMenu.value = !openMenu.value
}

async function openIn(target: 'explorer' | 'vscode' | 'terminal') {
  openMenu.value = false
  const workspace = currentWorkspace.value
  if (!workspace) {
    notify('当前会话没有关联工作区')
    return
  }
  if (openingApp.value) return
  openingApp.value = target
  try {
    await api.openInApp(workspace.id, target)
    notify(`已用${OPEN_LABELS[target] ?? target}打开：${workspace.path}`)
  } catch (err) {
    notify(err instanceof Error ? err.message : '打开失败')
  } finally {
    openingApp.value = ''
  }
}

/** 产物面板：用默认文件管理器打开本会话的 `.ai-team/task-*` 目录。 */
async function openArtifactDir() {
  const id = currentId.value
  if (!id || openingApp.value) return
  openingApp.value = 'dir'
  try {
    await api.openArtifactDir(id)
    notify('已用文件管理器打开产物目录')
  } catch (err) {
    notify(err instanceof Error ? err.message : '打开失败')
  } finally {
    openingApp.value = ''
  }
}

function notify(text: string) {
  toast.value = text
  window.clearTimeout(toastTimer)
  toastTimer = window.setTimeout(() => (toast.value = ''), 4000)
}

/* ---------- 手动压缩会话上下文 ---------- */

/**
 * 压缩状态按会话记：`taskId → { pm, dev }`。
 *
 * 之前用两个全局布尔，切走会话就清空，回来时后台还在压却显示空闲（点了会撞 409），
 * 完成提示也收不到。现在本地只做「乐观登记」的兜底，真正的状态由后端快照
 * （`task.compactingPm / compactingDev`）决定，刷新页面也能恢复。
 */
type CompactTarget = 'pm' | 'dev'

const pendingCompact = ref<Record<string, Partial<Record<CompactTarget, boolean>>>>({})
/** 每个 task+角色一个兜底定时器：SSE 与快照都失效时别让按钮永远转圈。 */
const compactTimers = new Map<string, number>()

/** 后端回执文案的前缀：`PM 上下文已压缩：…` / `开发上下文压缩失败：…`。 */
const COMPACT_PREFIX: Record<CompactTarget, string> = {
  pm: 'PM 上下文',
  dev: '开发上下文',
}

function timerKey(id: string, target: CompactTarget): string {
  return `${id}|${target}`
}

function setPendingCompact(id: string, target: CompactTarget, on: boolean) {
  const entry = { ...(pendingCompact.value[id] ?? {}) }
  if (on) entry[target] = true
  else delete entry[target]
  pendingCompact.value = { ...pendingCompact.value, [id]: entry }

  const key = timerKey(id, target)
  window.clearTimeout(compactTimers.get(key))
  compactTimers.delete(key)
  if (on) {
    compactTimers.set(
      key,
      window.setTimeout(() => setPendingCompact(id, target, false), 15 * 60 * 1000),
    )
  }
}

/** 当前会话的压缩态：本地乐观值 ∪ 后端快照。 */
const compactFlags = computed(() => {
  const id = currentId.value ?? ''
  const local = id ? pendingCompact.value[id] : undefined
  return {
    pm: Boolean(local?.pm) || Boolean(current.value?.compactingPm),
    dev: Boolean(local?.dev) || Boolean(current.value?.compactingDev),
  }
})
const compactingPm = computed(() => compactFlags.value.pm)
const compactingDev = computed(() => compactFlags.value.dev)

async function compactSession(target: CompactTarget) {
  const id = currentId.value
  if (!id) return
  if (target === 'pm' ? compactingPm.value : compactingDev.value) return
  setPendingCompact(id, target, true)
  try {
    await api.compactTask(id, target)
    notify(
      target === 'pm'
        ? '已开始压缩 PM 上下文，完成后提示结果'
        : '已开始压缩开发上下文，完成后提示结果',
    )
  } catch (error) {
    setPendingCompact(id, target, false)
    notify((error as Error).message)
  }
}

/** 快照说已经压完了就把本地的乐观值撤掉（哪怕当时不在这个会话上）。 */
function syncCompactState(task: Task) {
  if (task.compactingPm === false) setPendingCompact(task.id, 'pm', false)
  if (task.compactingDev === false) setPendingCompact(task.id, 'dev', false)
}

/** 压缩结束的 info 事件收尾：只清对应会话的转圈，并原样提示结果。 */
function finishCompactIfDone(text: string, taskId: string): boolean {
  for (const target of ['pm', 'dev'] as const) {
    if (!text.startsWith(COMPACT_PREFIX[target])) continue
    setPendingCompact(taskId, target, false)
    notify(text)
    return true
  }
  return false
}

/** 点击顶栏的会话 ID 复制，方便用命令行 `show <id>` 查这条会话。 */
async function copySessionId() {
  const id = current.value?.id
  if (!id) return
  try {
    await navigator.clipboard.writeText(id)
    notify(`会话 ID 已复制：${id}`)
  } catch {
    const box = document.createElement('textarea')
    box.value = id
    box.style.position = 'fixed'
    box.style.opacity = '0'
    document.body.appendChild(box)
    box.select()
    const copied = document.execCommand('copy')
    box.remove()
    notify(copied ? `会话 ID 已复制：${id}` : `会话 ID：${id}`)
  }
}

function closeStream() {
  source?.close()
  source = null
}

// 事件去重键：timeline.md（activity 接口）和 SSE 回放（bus.recent）是同一批事件的
// 两个来源，只比较最后一条挡不住「整段回放」，必须按内容建索引，否则轨迹整段翻倍。
function eventKey(event: ActivityEvent): string {
  return `${event.kind}|${event.agent ?? ''}|${event.at}|${event.text}`
}

const eventKeys = new Set<string>()

function openStream(id: string) {
  closeStream()
  source = new EventSource(`/api/tasks/${id}/events`)
  source.onmessage = (message) => {
    try {
      const event = JSON.parse(message.data) as ActivityEvent
      const key = eventKey(event)
      if (!eventKeys.has(key)) {
        eventKeys.add(key)
        events.value.push(event)
      }
      if (events.value.length > 400) events.value.splice(0, events.value.length - 400)
      // 手动压缩的收尾回执：结束转圈、弹结果，并刷新一次快照。
      // 必须刷新：`task.compactingPm` 是上一份快照里的 true，不取新的会一直转圈。
      if (event.kind === 'info' && finishCompactIfDone(event.text, id)) {
        scheduleRefresh()
        // 结果同时是一条对话事件，重拉对话才能立刻看到那一行。
        void loadChat(id)
        return
      }
      // 后台聊天收尾：结束「PM 正在思考」，刷新对话。
      if (event.kind === 'chat') void finishChatIfDone(id)
      else if (event.kind !== 'action') scheduleRefresh()
    } catch {
      /* ignore malformed event */
    }
  }
}

function scheduleRefresh() {
  window.clearTimeout(refreshTimer)
  refreshTimer = window.setTimeout(() => {
    const id = currentId.value
    if (!id) return
    void loadTask(id)
    // 轨迹也要重拉：收尾只推一条事件，列表不会自己长出来。
    void loadActivity(id)
  }, 400)
}

function startPolling() {
  window.clearInterval(pollTimer)
  pollTimer = window.setInterval(() => {
    // 后台聊天轮询兜底（SSE 断开/丢事件时也能收尾）。
    if (pendingTaskId.value) void finishChatIfDone(pendingTaskId.value)
    if (currentId.value && current.value?.busy) void loadTask(currentId.value)
  }, 2500)
}

async function loadTasks() {
  try {
    // 旧布局（workspace/task-*）里的历史会话不再展示。
    const list = (await api.listTasks()).filter((task) => task.workspaceId !== 'legacy')
    tasks.value = list
    // 顺手用列表里的新快照刷新当前会话：后端升级（DTO 多了字段）或状态变化后，
    // 不需要用户重新点一次会话，也不会继续拿旧对象显示「还没开始聊天」。
    if (currentId.value) {
      const fresh = list.find((item) => item.id === currentId.value)
      if (fresh) {
        current.value = fresh
        syncCompactState(fresh)
      }
    }
  } catch (error) {
    notify((error as Error).message)
  } finally {
    loadingTasks.value = false
  }
}

async function loadWorkspaces() {
  try {
    workspaces.value = await api.listWorkspaces()
  } catch (error) {
    notify((error as Error).message)
  }
}

async function loadTask(id: string) {
  try {
    const task = await api.getTask(id)
    if (currentId.value !== id) return
    const previousStatus = current.value?.status
    current.value = task
    syncCompactState(task)
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value[index] = task
    if (previousStatus !== task.status) {
      // 状态变化时刷新文件列表与聊天（文档重写、打回记录都靠这一步）。
      void loadFiles(id)
      void loadChat(id)
    }
    if (!task.busy) {
      window.clearInterval(pollTimer)
      pollTimer = undefined
    }
  } catch (error) {
    notify((error as Error).message)
  }
}

async function loadActivity(id: string) {
  try {
    const list = await api.activity(id)
    // 请求在途时用户可能已经切到别的会话，过期的响应不能覆盖当前面板。
    if (currentId.value !== id) return
    events.value = list
    eventKeys.clear()
    for (const item of list) eventKeys.add(eventKey(item))
  } catch {
    if (currentId.value === id) {
      events.value = []
      eventKeys.clear()
    }
  }
}

async function loadChat(id: string) {
  try {
    const list = await api.chat(id)
    if (currentId.value !== id) return
    messages.value = list
  } catch {
    if (currentId.value === id) messages.value = []
  }
}

async function loadFiles(id: string) {
  try {
    const list = await api.files(id)
    if (currentId.value !== id) return
    files.value = list
  } catch {
    if (currentId.value === id) files.value = []
  }
}

async function openFile(path: string, popup = true) {
  if (!currentId.value) return
  showDiffPreview.value = false
  previewScope.value = 'task'
  codePath.value = null
  previewImage.value = null
  selectedPath.value = path
  tab.value = 'files'
  if (popup) showFilePreview.value = true
  loadingFile.value = true
  try {
    const result = await api.file(currentId.value, path)
    fileContent.value = result.content
    truncated.value = result.truncated
  } catch (error) {
    fileContent.value = `读取失败：${(error as Error).message}`
    truncated.value = false
  } finally {
    loadingFile.value = false
  }
}

/** 点消息里的粘贴图片：会话内资源走 `/file/raw`，直接交给图片预览弹窗。 */
function openChatImage(path: string) {
  if (!currentId.value) return
  showDiffPreview.value = false
  previewScope.value = 'task'
  codePath.value = null
  selectedPath.value = path
  fileContent.value = ''
  truncated.value = false
  loadingFile.value = false
  previewImage.value = api.taskAssetUrl(currentId.value, path)
  showFilePreview.value = true
}

/** 预览项目目录里的文本文件（二进制由后端拒绝，前端也不会发起）。 */
async function openCodeFile(path: string) {
  if (!currentId.value) return
  showDiffPreview.value = false
  previewScope.value = 'code'
  codePath.value = path
  selectedPath.value = null
  showFilePreview.value = true
  truncated.value = false

  // 图片直接交给 <img> 加载，不读成文本。
  if (isImagePath(path)) {
    previewImage.value = api.codeRawUrl(currentId.value, path)
    fileContent.value = ''
    loadingFile.value = false
    return
  }
  previewImage.value = null
  loadingFile.value = true
  try {
    const result = await api.codeFile(currentId.value, path)
    fileContent.value = result.content
    truncated.value = result.truncated
  } catch (error) {
    fileContent.value = `读取失败：${(error as Error).message}`
  } finally {
    loadingFile.value = false
  }
}

/** 改动弹窗：文件 diff 一律以弹窗展示，不再塞在右下角。 */
const diffPath = ref<string | null>(null)
const diffLines = ref<Array<{ op: 'add' | 'del' | 'ctx'; text: string }>>([])
const diffTruncated = ref(false)
const diffLoading = ref(false)
const showDiffPreview = ref(false)

async function openDiff(path: string) {
  if (!currentId.value) return
  showFilePreview.value = false
  diffPath.value = path
  showDiffPreview.value = true
  diffLoading.value = true
  diffLines.value = []
  diffTruncated.value = false
  try {
    const result = await api.gitDiff(currentId.value, path)
    diffLines.value = result.lines
    diffTruncated.value = result.truncated
  } catch (error) {
    diffLines.value = [{ op: 'ctx', text: `读取失败：${(error as Error).message}` }]
  } finally {
    diffLoading.value = false
  }
}

function closeDiff() {
  showDiffPreview.value = false
}

async function selectTask(id: string) {
  if (currentId.value === id) return
  currentId.value = id
  persistLastTaskId(id)
  current.value = null
  messages.value = []
  events.value = []
  eventKeys.clear()
  files.value = []
  selectedPath.value = null
  fileContent.value = ''
  showFilePreview.value = false
  showDiffPreview.value = false
  diffPath.value = null
  diffLines.value = []
  codePath.value = null
  previewScope.value = 'task'
  previewImage.value = null
  await Promise.all([loadTask(id), loadChat(id), loadFiles(id), loadActivity(id)])
  openStream(id)
  startPolling()
  // 刷新页面后恢复：PM 还在后台回复这条聊天，继续显示「PM 正在思考」。
  if ((current.value as Task | null)?.chatRunning) {
    pendingTaskId.value = id
    pendingMessage.value = ''
    sending.value = true
  }
  if ((current.value as Task | null)?.status === 'chatting') tab.value = 'tele'
}

function newRequestId(): string {
  const uuid = globalThis.crypto?.randomUUID?.()
  return uuid ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`
}

async function createTask(workspaceId: string) {
  // 建会话期间锁住入口：点击无响应时再点一次不会变成两个会话。
  if (creating.value) return
  creating.value = true
  creatingIn.value = workspaceId
  try {
    const task = await api.createTask(workspaceId, undefined, newRequestId())
    if (!tasks.value.some((item) => item.id === task.id)) tasks.value.unshift(task)
    notify('会话已创建，先和 PM 聊需求')
    await loadWorkspaces()
    await selectTask(task.id)
  } catch (error) {
    notify((error as Error).message)
  } finally {
    creating.value = false
    creatingIn.value = null
  }
}

async function deleteTask(id: string) {
  const task = tasks.value.find((item) => item.id === id)
  if (!task) return
  if (task.busy) {
    notify('会话正在执行，先暂停再删除')
    return
  }
  const ok = window.confirm(
    `从列表删除「${task.title}」？\n\n只移除会话记录：.ai-team 下的文档、报告和项目里的代码都不会被删除。`,
  )
  if (!ok) return
  try {
    await api.deleteTask(id)
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value.splice(index, 1)
    if (currentId.value === id) {
      closeStream()
      current.value = null
      currentId.value = null
      messages.value = []
      events.value = []
      files.value = []
      selectedPath.value = null
      fileContent.value = ''
      const next = tasks.value[index] ?? tasks.value[index - 1] ?? tasks.value[0]
      if (next) await selectTask(next.id)
    }
    await loadWorkspaces()
    notify('会话已从列表删除，文件仍保留在 .ai-team 下')
  } catch (error) {
    notify((error as Error).message)
  }
}

/** 移除整个工作区：只删软件里的记录，目录、会话文件与项目代码都保留，重开目录会重新加载。 */
async function removeWorkspace(id: string) {
  const workspace = workspaces.value.find((item) => item.id === id)
  if (!workspace) return
  const groupTasks = tasks.value.filter((task) => task.workspaceId === id)
  const running = groupTasks.find((task) => task.busy)
  if (running) {
    notify(`会话「${running.title}」正在执行，先暂停再移除工作区`)
    return
  }
  const ok = window.confirm(
    `从列表移除工作区「${workspace.name}」？\n\n只删除 AI Team 里的工作区记录：${workspace.path} 下的会话文档、报告和项目代码都不会被删除。\n\n下次「打开目录」选中这个目录，以前的会话会重新加载出来。`,
  )
  if (!ok) return
  try {
    await api.removeWorkspace(id)
    workspaces.value = workspaces.value.filter((item) => item.id !== id)
    tasks.value = tasks.value.filter((task) => task.workspaceId !== id)
    if (current.value?.workspaceId === id) {
      closeStream()
      current.value = null
      currentId.value = null
      messages.value = []
      events.value = []
      files.value = []
      selectedPath.value = null
      fileContent.value = ''
      const next = tasks.value[0]
      if (next) await selectTask(next.id)
    }
    await loadWorkspaces()
    await loadTasks()
    notify('工作区已移除，重新打开该目录即可找回历史会话')
  } catch (error) {
    notify((error as Error).message)
  }
}

/** 打开目录后：已有会话就选最近的，否则直接开一个新会话。 */
async function onWorkspaceOpened(workspace: Workspace) {
  showPicker.value = false
  if (!workspaces.value.some((item) => item.id === workspace.id)) {
    workspaces.value.unshift(workspace)
  }
  await loadWorkspaces()
  await loadTasks()
  const existing = tasks.value.find((task) => task.workspaceId === workspace.id)
  if (existing) {
    notify(`已打开 ${workspace.path}`)
    await selectTask(existing.id)
    return
  }
  notify(`已打开 ${workspace.path}`)
  await createTask(workspace.id)
}

async function renameTask(id: string, title: string) {
  try {
    const task = await api.renameTask(id, title)
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value[index] = task
    if (currentId.value === id) current.value = task
  } catch (error) {
    notify((error as Error).message)
  }
}

/** 面板打开时取到的最新快照：静默替换，避免页面一直用落后字段。 */
function onTaskRefreshed(task: Task) {
  const index = tasks.value.findIndex((item) => item.id === task.id)
  if (index >= 0) tasks.value[index] = task
  if (currentId.value === task.id) current.value = task
  syncCompactState(task)
}

/** 会话里换了模型 / agent：后端是唯一事实源，把最新快照写回列表与当前会话。 */
function onAgentsSaved(task: Task) {
  const index = tasks.value.findIndex((item) => item.id === task.id)
  if (index >= 0) tasks.value[index] = task
  if (currentId.value === task.id) current.value = task
  syncCompactState(task)
  notify(
    `已更新本会话：PM ${task.pmModel || '默认模型'} / 开发 ${task.devModel || '默认模型'}`,
  )
}

/** 执行中发的消息先排队，当前这条回复结束后按顺序自动发出。 */
const chatQueue = ref<{ taskId: string; text: string; images: string[] }[]>([])
const queuedForCurrent = computed(
  () => chatQueue.value.filter((item) => item.taskId === currentId.value).length,
)

async function sendMessage(text: string, images: string[] = []) {
  if (!currentId.value) return
  const id = currentId.value
  if (sending.value) {
    chatQueue.value.push({ taskId: id, text, images })
    return
  }
  await dispatchChat(id, text, images)
}

/**
 * 后台聊天收尾：PM 的回复由后端落盘，这里轮询/SSE 任一到达后结束「PM 正在思考」。
 * 回复已出现、或后端已不在回复聊天（失败/被暂停）都算结束。
 */
async function finishChatIfDone(id: string) {
  if (pendingTaskId.value !== id) return
  try {
    const [list, task] = await Promise.all([api.chat(id), api.getTask(id)])
    if (pendingTaskId.value !== id) return
    if (currentId.value === id) {
      messages.value = list
      current.value = task
      const index = tasks.value.findIndex((item) => item.id === id)
      if (index >= 0) tasks.value[index] = task
    }
    const last = [...list].reverse().find((message) => message.role === 'user' || message.role === 'pm')
    if (last?.role === 'pm' || !task.chatRunning) {
      pendingMessage.value = ''
      pendingTaskId.value = ''
      sending.value = false
      const next = chatQueue.value.shift()
      if (next) void dispatchChat(next.taskId, next.text, next.images)
    }
  } catch {
    /* 网络抖动留给下一轮轮询 */
  }
}

async function dispatchChat(id: string, text: string, images: string[] = []) {
  sending.value = true
  pendingTaskId.value = id
  // 乐观气泡只画正文；图片是真实落盘的文件，等聊天记录回来再一起渲染，
  // 省得为「发送中的缩略图」再复制一份状态。
  pendingMessage.value = text
  try {
    await api.sendChat(id, text, images)
    // 请求立即返回，PM 在后台回复；先把用户消息刷出来，结果由 finishChatIfDone 收尾。
    if (currentId.value === id) {
      await loadTask(id)
      await loadChat(id)
    }
  } catch (error) {
    notify((error as Error).message)
    pendingMessage.value = ''
    pendingTaskId.value = ''
    sending.value = false
    if (currentId.value === id) await loadChat(id)
  }
}

async function retryLastChat() {
  if (!currentId.value || sending.value) return
  const id = currentId.value
  sending.value = true
  pendingTaskId.value = id
  // 重试的是已经在列表里的那条消息，不能再叠一个乐观气泡。
  pendingMessage.value = ''
  try {
    await api.retryChat(id)
    await loadTask(id)
  } catch (error) {
    notify((error as Error).message)
    pendingMessage.value = ''
    pendingTaskId.value = ''
    sending.value = false
    if (currentId.value) await loadChat(currentId.value)
  }
}

/** 项目说明书：让 PM 通读项目目录并在项目根写 AGENTS.md。 */
const generatingContext = ref(false)
const contextDisabled = computed(
  () => Boolean(current.value?.busy) || current.value?.status === 'paused',
)

async function generateContext() {
  if (!currentId.value || generatingContext.value) return
  generatingContext.value = true
  try {
    await api.generateContext(currentId.value)
    notify('PM 已开始通读项目，完成后在「项目」页签查看 AGENTS.md')
    await loadTask(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  } finally {
    generatingContext.value = false
  }
}

async function pauseTask() {
  if (!currentId.value) return
  try {
    await api.pauseTask(currentId.value)
    notify('已请求暂停，执行中的 agent 会安全终止')
    await loadTask(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  }
}

async function resumeTask() {
  if (!currentId.value) return
  const id = currentId.value
  const chatResume = (current.value?.pausedFrom ?? '') === 'chatting'
  if (chatResume) {
    // 聊天继续也在后台跑，挂起 pending 交给 finishChatIfDone 收尾。
    sending.value = true
    pendingTaskId.value = id
  }
  try {
    await api.resumeTask(id)
    notify('已从暂停阶段继续')
    await loadTask(id)
    await loadChat(id)
  } catch (error) {
    notify((error as Error).message)
    if (chatResume) {
      pendingMessage.value = ''
      pendingTaskId.value = ''
      sending.value = false
    }
    if (currentId.value) await loadChat(currentId.value)
  }
}

function onSettingsSaved() {
  notify('配置已保存，对新任务、新阶段生效')
}

watch(
  () => current.value?.busy,
  (busy) => {
    if (busy) startPolling()
    else window.clearInterval(pollTimer)
  },
)

onMounted(async () => {
  window.addEventListener('resize', onWindowResize)
  await Promise.all([loadTasks(), loadWorkspaces()])
  // 优先恢复上次打开的会话；它被删掉/隐藏了，才按「最近的未交付会话」重挑。
  const savedId = readLastTaskId()
  const saved = savedId ? tasks.value.find((task) => task.id === savedId) : undefined
  const first =
    saved ?? tasks.value.find((task) => task.status !== 'delivered') ?? tasks.value[0]
  if (first) await selectTask(first.id)
})

onUnmounted(() => {
  closeStream()
  window.clearInterval(pollTimer)
  window.clearTimeout(refreshTimer)
  window.removeEventListener('resize', onWindowResize)
  window.removeEventListener('pointermove', onPanelResize)
  window.removeEventListener('pointerup', stopPanelResize)
  window.removeEventListener('pointercancel', stopPanelResize)
  document.body.classList.remove('panel-resizing')
})
</script>

<template>
  <div
    class="layout"
    :class="{ 'panel-hidden': !panelVisible }"
    :style="{ '--panel-width': `${panelWidth}px` }"
  >
    <SessionSidebar
      :workspaces="workspaces"
      :tasks="tasks"
      :current-id="currentId"
      :loading="loadingTasks"
      :creating="creating"
      :creating-in="creatingIn"
      @select="selectTask"
      @create="createTask"
      @rename="renameTask"
      @delete="deleteTask"
      @remove-workspace="removeWorkspace"
      @open-dir="showPicker = true"
      @open-settings="showSettings = true"
    />

    <main class="main">
      <header class="topbar">
        <div class="title-block">
          <h2>{{ current?.title || '调度台' }}</h2>
          <p class="sub">
            <template v-if="current">
              <button
                type="button"
                class="ws-badge"
                :title="`切换工作区（当前 ${currentWorkspacePath}）`"
                @click="showPicker = true"
              >
                <em class="meta-label">工作区</em>{{ currentWorkspace?.name || '未命名' }}
              </button>
              <button
                v-if="current?.id"
                type="button"
                class="session-id"
                :title="`会话 ID：${current?.id}（点击复制，可用于命令行 show）`"
                @click="copySessionId"
              >
                <em class="meta-label">会话 ID</em><span class="session-id-text">{{ current?.id }}</span>
              </button>
              <span class="ws-path-inline" :title="`项目目录：${currentWorkspacePath}`">
                <em class="meta-label">目录</em>{{ currentWorkspacePath }}
              </span>
            </template>
            <template v-else>点左侧「打开目录」，选一个项目目录开始</template>
          </p>
        </div>
        <div class="top-actions">
          <span v-if="current?.busy" class="live-chip"><i></i>执行中</span>
          <span v-if="toast" class="toast">{{ toast }}</span>
          <button
            v-if="current"
            type="button"
            class="btn ghost small"
            :disabled="contextDisabled || generatingContext"
            :title="`让 PM 通读项目目录，在项目根生成 AGENTS.md（给 AI 的项目说明书）：${currentWorkspacePath}`"
            @click="generateContext"
          >
            {{ generatingContext ? '提交中…' : '项目说明书' }}
          </button>
          <div v-if="current && currentWorkspace" class="open-wrap">
            <button
              type="button"
              class="btn ghost small open-trigger"
              :disabled="Boolean(openingApp)"
              :title="`用外部程序打开：${currentWorkspace.path}`"
              @click.stop="toggleOpenMenu"
            >
              <svg viewBox="0 0 24 24" class="i">
                <path d="M3 7h6l2 2h10v9H3z" />
                <path d="M12 16.5V11M9.5 13.5L12 11l2.5 2.5" />
              </svg>
              打开
              <svg viewBox="0 0 24 24" class="caret"><path d="M7 10l5 5 5-5" /></svg>
            </button>
            <div v-if="openMenu" class="menu-scrim" @click="openMenu = false"></div>
            <div v-if="openMenu" class="open-menu">
              <button
                v-for="item in OPEN_TARGETS"
                :key="item.key"
                type="button"
                class="open-item"
                :disabled="Boolean(openingApp)"
                @click="openIn(item.key)"
              >
                <span>{{ item.label }}</span>
                <em v-if="item.hint">{{ item.hint }}</em>
              </button>
            </div>
          </div>
          <button
            v-if="current"
            type="button"
            class="btn ghost small panel-toggle"
            @click="showPanel = !showPanel"
          >
            {{ showPanel ? '隐藏面板' : '显示面板' }}
          </button>
        </div>
      </header>

      <StatusBar v-if="current" :task="current" />

      <ChatPanel
        :task="current"
        :messages="messages"
        :events="events"
        :pending-message="pendingForCurrent"
        :sending="sendingHere"
        :queued="queuedForCurrent"
        :project-root="currentWorkspacePath"
        :compacting-pm="compactingPm"
        :compacting-dev="compactingDev"
        @send="sendMessage"
        @notice="notify"
        @open-file="openFile"
        @open-image="openChatImage"
        @retry="retryLastChat"
        @pause="pauseTask"
        @resume="resumeTask"
        @compact="compactSession"
        @agents-saved="onAgentsSaved"
        @task-refreshed="onTaskRefreshed"
      >
      </ChatPanel>
    </main>

    <div
      v-if="panelVisible"
      class="panel-resizer"
      :class="{ dragging: resizingPanel }"
      role="separator"
      aria-orientation="vertical"
      aria-label="拖动调整右侧面板宽度"
      tabindex="0"
      title="拖动调整右侧面板宽度，双击复位"
      @pointerdown="startPanelResize"
      @dblclick="resetPanelWidth"
      @keydown.left.prevent="nudgePanelWidth(24)"
      @keydown.right.prevent="nudgePanelWidth(-24)"
    ></div>

    <RightPanel
      v-if="panelVisible && current"
      :tab="tab"
      :task="current"
      :files="files"
      :selected-path="selectedPath"
      :diff-path="diffPath"
      :code-path="codePath"
      :work-dir="currentWorkspacePath"
      @tab="tab = $event"
      @open-file="openFile"
      @open-code="openCodeFile"
      @open-diff="openDiff"
      @open-dir="openArtifactDir"
    />

    <FilePreviewModal
      v-if="showFilePreview && (selectedPath || codePath)"
      :path="selectedPath ?? codePath ?? ''"
      :content="fileContent"
      :image-url="previewImage"
      :truncated="truncated"
      :loading="loadingFile"
      :project-root="previewScope === 'code' ? currentWorkspacePath : ''"
      @close="showFilePreview = false"
    />
    <DiffModal
      v-if="showDiffPreview && diffPath"
      :path="diffPath"
      :lines="diffLines"
      :truncated="diffTruncated"
      :loading="diffLoading"
      :task-id="currentId ?? ''"
      :project-root="currentWorkspacePath"
      @close="closeDiff"
    />

    <SettingsPanel
      v-if="showSettings"
      @close="showSettings = false"
      @saved="onSettingsSaved"
    />

    <WorkspacePicker
      v-if="showPicker"
      :initial-path="currentWorkspacePath"
      @close="showPicker = false"
      @opened="onWorkspaceOpened"
    />

  </div>
</template>
