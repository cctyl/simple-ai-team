<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  api,
  type AcceptanceItem,
  type ActivityEvent,
  type ChatMessage,
  type FileEntry,
  type Task,
  type Workspace,
} from './api'
import SessionSidebar from './components/SessionSidebar.vue'
import StatusBar from './components/StatusBar.vue'
import ActionBar from './components/ActionBar.vue'
import ChatPanel from './components/ChatPanel.vue'
import RightPanel from './components/RightPanel.vue'
import FilePreviewModal from './components/FilePreviewModal.vue'
import DiffModal from './components/DiffModal.vue'
import SettingsPanel from './components/SettingsPanel.vue'
import WorkspacePicker from './components/WorkspacePicker.vue'

interface RejectModal {
  text: string
  target: 'dev' | 'docs'
  items: AcceptanceItem[]
  selected: string[]
  loading: boolean
}

interface NewRequirementModal {
  title: string
  requirement: string
  saving: boolean
}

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
const canGenerateDocs = computed(() => {
  const lastConversation = [...messages.value]
    .reverse()
    .find((message) => message.role === 'user' || message.role === 'pm')
  return lastConversation?.role === 'pm'
})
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
const modal = ref<RejectModal | null>(null)
const newRequirementModal = ref<NewRequirementModal | null>(null)
const showSettings = ref(false)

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

function notify(text: string) {
  toast.value = text
  window.clearTimeout(toastTimer)
  toastTimer = window.setTimeout(() => (toast.value = ''), 4000)
}

function closeStream() {
  source?.close()
  source = null
}

function openStream(id: string) {
  closeStream()
  source = new EventSource(`/api/tasks/${id}/events`)
  source.onmessage = (message) => {
    try {
      const event = JSON.parse(message.data) as ActivityEvent
      const last = events.value[events.value.length - 1]
      if (!last || last.at !== event.at || last.text !== event.text) {
        events.value.push(event)
      }
      if (events.value.length > 400) events.value.splice(0, events.value.length - 400)
      if (event.kind !== 'action') scheduleRefresh()
    } catch {
      /* ignore malformed event */
    }
  }
}

function scheduleRefresh() {
  window.clearTimeout(refreshTimer)
  refreshTimer = window.setTimeout(() => {
    if (currentId.value) void loadTask(currentId.value)
  }, 400)
}

function startPolling() {
  window.clearInterval(pollTimer)
  pollTimer = window.setInterval(() => {
    if (currentId.value && current.value?.busy) void loadTask(currentId.value)
  }, 2500)
}

async function loadTasks() {
  try {
    // 旧布局（workspace/task-*）里的历史会话不再展示。
    tasks.value = (await api.listTasks()).filter((task) => task.workspaceId !== 'legacy')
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
  } catch {
    if (currentId.value === id) events.value = []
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
  current.value = null
  messages.value = []
  events.value = []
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

async function refreshDocView(id: string) {
  await loadFiles(id)
  if (previewScope.value === 'code' && codePath.value) await openCodeFile(codePath.value)
  else if (selectedPath.value) await openFile(selectedPath.value)
}

async function sendMessage(text: string) {
  if (!currentId.value) return
  const id = currentId.value
  sending.value = true
  pendingTaskId.value = id
  pendingMessage.value = text
  try {
    await api.sendChat(id, text)
    await loadTask(id)
    await loadChat(id)
    if (current.value?.status === 'awaitingDocConfirm') await refreshDocView(id)
  } catch (error) {
    notify((error as Error).message)
    if (currentId.value) await loadChat(currentId.value)
    if (current.value?.status === 'awaitingDocConfirm') await refreshDocView(id)
  } finally {
    pendingMessage.value = ''
    pendingTaskId.value = ''
    sending.value = false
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
    await loadChat(id)
    if (current.value?.status === 'awaitingDocConfirm') await refreshDocView(id)
  } catch (error) {
    notify((error as Error).message)
    if (currentId.value) await loadChat(currentId.value)
  } finally {
    pendingMessage.value = ''
    pendingTaskId.value = ''
    sending.value = false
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
  const chatResume = ['chatting', 'awaitingDocConfirm'].includes(
    current.value?.pausedFrom ?? '',
  )
  if (chatResume) sending.value = true
  try {
    await api.resumeTask(id)
    notify('已从暂停阶段继续')
    await loadTask(id)
    await loadChat(id)
    if (current.value?.status === 'awaitingDocConfirm') await refreshDocView(id)
  } catch (error) {
    notify((error as Error).message)
    if (currentId.value) await loadChat(currentId.value)
  } finally {
    sending.value = false
  }
}

async function generateDocs() {
  if (!currentId.value) return
  if (!canGenerateDocs.value) {
    notify('先和 PM 聊聊需求，等 PM 回复后再生成文档')
    return
  }
  if (sending.value || current.value?.busy) {
    notify('PM 还在回复，请等回复完成后再生成文档')
    return
  }
  try {
    await api.generateDocs(currentId.value)
    notify('已开始生成文档，稍后右侧「文件」里可以查看')
    await loadTask(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  }
}

async function confirmDocs() {
  if (!currentId.value) return
  if (sending.value || current.value?.busy) {
    notify('PM 还在处理消息，请完成后再确认文档')
    return
  }
  try {
    await api.confirmDocs(currentId.value)
    notify('已开始开发，进度会实时显示')
    await loadTask(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  }
}

async function acceptTask() {
  if (!currentId.value) return
  try {
    await api.accept(currentId.value)
    notify('验收通过，任务完成')
    await loadTask(currentId.value)
    await loadFiles(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  }
}

function askNewRequirement() {
  if (!current.value) return
  newRequirementModal.value = {
    title: '',
    requirement: '',
    saving: false,
  }
}

async function submitNewRequirement() {
  if (!currentId.value || !newRequirementModal.value) return
  const state = newRequirementModal.value
  const title = state.title.trim()
  if (!title) {
    notify('请填写需求标题')
    return
  }
  const requirement = state.requirement.trim() || title
  state.saving = true
  sending.value = true
  try {
    const task = await api.createIteration(currentId.value, {
      title,
      requirement,
      kind: 'feature',
    })
    current.value = task
    const index = tasks.value.findIndex((item) => item.id === task.id)
    if (index >= 0) tasks.value[index] = task
    newRequirementModal.value = null
    selectedPath.value = null
    fileContent.value = ''
    tab.value = 'tele'
    await Promise.all([loadChat(task.id), loadFiles(task.id), loadActivity(task.id)])
    notify(`已创建 ${task.iterationId}，请确认需求后生成文档`)
  } catch (error) {
    notify((error as Error).message)
  } finally {
    sending.value = false
    if (newRequirementModal.value) newRequirementModal.value.saving = false
  }
}

async function confirmChange() {
  if (!currentId.value || !current.value?.pendingChange) return
  sending.value = true
  try {
    const task = await api.confirmChange(currentId.value)
    current.value = task
    const index = tasks.value.findIndex((item) => item.id === task.id)
    if (index >= 0) tasks.value[index] = task
    selectedPath.value = null
    fileContent.value = ''
    tab.value = 'tele'
    await Promise.all([loadChat(task.id), loadFiles(task.id), loadActivity(task.id)])
    notify(`已按建议创建 ${task.iterationId}`)
  } catch (error) {
    notify((error as Error).message)
  } finally {
    sending.value = false
  }
}

async function dismissChange() {
  if (!currentId.value) return
  try {
    const task = await api.dismissChange(currentId.value)
    current.value = task
    const index = tasks.value.findIndex((item) => item.id === task.id)
    if (index >= 0) tasks.value[index] = task
    notify('已忽略这次变更建议')
  } catch (error) {
    notify((error as Error).message)
  }
}

async function confirmPendingAction() {
  if (!currentId.value || !current.value?.pendingAction) return
  sending.value = true
  try {
    await api.confirmAction(currentId.value)
    notify('已确认，调度器开始执行')
    await loadTask(currentId.value)
    await loadChat(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  } finally {
    sending.value = false
  }
}

async function dismissPendingAction() {
  if (!currentId.value) return
  try {
    const task = await api.dismissAction(currentId.value)
    current.value = task
    const index = tasks.value.findIndex((item) => item.id === task.id)
    if (index >= 0) tasks.value[index] = task
    notify('已取消这次动作')
  } catch (error) {
    notify((error as Error).message)
  }
}

function onSettingsSaved() {
  notify('配置已保存，对新任务、新阶段生效')
}

async function askReject() {
  modal.value = {
    text: '',
    target: 'dev',
    items: [],
    selected: [],
    loading: false,
  }
  if (!currentId.value) return

  const id = currentId.value
  modal.value.loading = true
  try {
    const items = await api.acceptance(id)
    if (currentId.value === id && modal.value) {
      modal.value.items = items
    }
  } catch {
    notify('验收标准读取失败，可以直接填写问题')
  } finally {
    if (modal.value) modal.value.loading = false
  }
}

function toggleAcceptance(id: string) {
  if (!modal.value) return
  const index = modal.value.selected.indexOf(id)
  if (index >= 0) modal.value.selected.splice(index, 1)
  else modal.value.selected.push(id)
}

async function submitReject() {
  if (!currentId.value || !modal.value) return
  const { target } = modal.value
  const text = modal.value.text.trim()

  if (!modal.value.selected.length && !text) {
    notify('请选择不通过的验收项，或填写补充说明')
    return
  }
  const parts: string[] = []
  if (modal.value.selected.length) {
    parts.push('用户验收打回，以下验收项不通过：')
    for (const id of modal.value.selected) {
      const item = modal.value.items.find((entry) => entry.id === id)
      parts.push(`- ${id}${item?.text ? `：${item.text}` : ''}`)
    }
  }
  if (text) parts.push(`补充说明：\n${text}`)
  const feedback = parts.join('\n')

  modal.value = null
  try {
    await api.reject(currentId.value, feedback, target)
    notify(
      target === 'docs'
        ? '已退回 PM 调整文档，完成后会在聊天里回复'
        : '已打回开发修复',
    )
    await loadTask(currentId.value)
  } catch (error) {
    notify((error as Error).message)
  }
}

watch(
  () => current.value?.busy,
  (busy) => {
    if (busy) startPolling()
    else window.clearInterval(pollTimer)
  },
)

onMounted(async () => {
  await Promise.all([loadTasks(), loadWorkspaces()])
  const first = tasks.value.find((task) => task.status !== 'accepted') ?? tasks.value[0]
  if (first) await selectTask(first.id)
})

onUnmounted(() => {
  closeStream()
  window.clearInterval(pollTimer)
  window.clearTimeout(refreshTimer)
})
</script>

<template>
  <div class="layout">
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
        @send="sendMessage"
        @open-file="openFile"
        @retry="retryLastChat"
        @pause="pauseTask"
        @confirm-action="confirmPendingAction"
        @dismiss-action="dismissPendingAction"
        @confirm-change="confirmChange"
        @dismiss-change="dismissChange"
      >
        <template v-if="current" #actions>
          <ActionBar
            :task="current"
            :running="sending"
            :docs-ready="canGenerateDocs"
            :pending-action="Boolean(current.pendingAction)"
            @docs="generateDocs"
            @confirm="confirmDocs"
            @resume="resumeTask"
            @accept="acceptTask"
            @reject-accept="askReject"
            @new-requirement="askNewRequirement"
          />
        </template>
      </ChatPanel>
    </main>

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
    />

    <div v-if="modal" class="modal-mask" @click.self="modal = null">
      <div class="modal">
        <h3>验收打回：选择问题并说明</h3>

        <div class="reject-target">
            <label class="target-option" :class="{ active: modal.target === 'dev' }">
              <input v-model="modal.target" type="radio" value="dev" />
              <span>
                <strong>打回开发修复</strong>
                <small>实现与验收标准不符，开发在原会话里修</small>
              </span>
            </label>
            <label class="target-option" :class="{ active: modal.target === 'docs' }">
              <input v-model="modal.target" type="radio" value="docs" />
              <span>
                <strong>退回 PM 调整文档</strong>
                <small>需求或交接说明有问题，先改文档再重新开发</small>
              </span>
            </label>
          </div>

          <p v-if="modal.target === 'docs'" class="modal-hint">
            文档会按你的意见重写，之后需要重新确认、开发和复审。
          </p>

          <div v-if="modal.loading" class="modal-hint">正在读取验收标准…</div>
          <div v-else-if="modal.items.length" class="ac-list">
            <label v-for="item in modal.items" :key="item.id" class="ac-item">
              <input
                type="checkbox"
                :checked="modal.selected.includes(item.id)"
                @change="toggleAcceptance(item.id)"
              />
              <span><code>{{ item.id }}</code> {{ item.text }}</span>
            </label>
          </div>
          <p v-else class="modal-hint">没有读取到验收标准，可以直接在下面填写问题。</p>

        <textarea
          v-model="modal.text"
          rows="4"
          placeholder="补充说明（可选），例如：AC-3 在手机宽度下按钮溢出。"
        ></textarea>

        <div class="modal-actions">
          <button type="button" class="btn ghost" @click="modal = null">取消</button>
          <button type="button" class="btn danger" @click="submitReject">提交</button>
        </div>
      </div>
    </div>

    <FilePreviewModal
      v-if="showFilePreview && (selectedPath || codePath)"
      :path="selectedPath ?? codePath ?? ''"
      :content="fileContent"
      :image-url="previewImage"
      :truncated="truncated"
      :loading="loadingFile"
      @close="showFilePreview = false"
    />

    <DiffModal
      v-if="showDiffPreview && diffPath"
      :path="diffPath"
      :lines="diffLines"
      :truncated="diffTruncated"
      :loading="diffLoading"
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

    <div
      v-if="newRequirementModal"
      class="modal-mask"
      @click.self="newRequirementModal = null"
    >
      <div class="modal">
        <h3>开始下一个需求</h3>
        <p class="modal-hint">
          旧需求文档和验收标准会保留；新需求会建立新的 REQ 目录，并使用新的开发会话。
        </p>
        <input
          v-model="newRequirementModal.title"
          type="text"
          class="modal-input"
          placeholder="需求标题，例如：增加运行时长统计"
        />
        <textarea
          v-model="newRequirementModal.requirement"
          rows="5"
          placeholder="这次要做什么？写清楚新增功能、边界和验收要求。"
        ></textarea>
        <div class="modal-actions">
          <button type="button" class="btn ghost" @click="newRequirementModal = null">
            取消
          </button>
          <button
            type="button"
            class="btn primary"
            :disabled="newRequirementModal.saving"
            @click="submitNewRequirement"
          >
            {{ newRequirementModal.saving ? '创建中…' : '创建需求' }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>
