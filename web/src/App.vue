<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  api,
  type AcceptanceItem,
  type ActivityEvent,
  type ChatMessage,
  type FileEntry,
  type Task,
} from './api'
import SessionSidebar from './components/SessionSidebar.vue'
import StatusBar from './components/StatusBar.vue'
import ActionBar from './components/ActionBar.vue'
import ChatPanel from './components/ChatPanel.vue'
import RightPanel from './components/RightPanel.vue'
import FilePreviewModal from './components/FilePreviewModal.vue'
import SettingsPanel from './components/SettingsPanel.vue'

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
const currentId = ref<string | null>(null)
const current = ref<Task | null>(null)
const messages = ref<ChatMessage[]>([])
const events = ref<ActivityEvent[]>([])
const files = ref<FileEntry[]>([])
const tab = ref<'activity' | 'files'>('activity')
const selectedPath = ref<string | null>(null)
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
const sending = ref(false)
const pendingMessage = ref('')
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
    tasks.value = await api.listTasks()
  } catch (error) {
    notify((error as Error).message)
  } finally {
    loadingTasks.value = false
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
  await Promise.all([loadTask(id), loadChat(id), loadFiles(id), loadActivity(id)])
  openStream(id)
  startPolling()
  if ((current.value as Task | null)?.status === 'chatting') tab.value = 'activity'
}

function newRequestId(): string {
  const uuid = globalThis.crypto?.randomUUID?.()
  return uuid ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`
}

async function createTask() {
  // 建会话期间锁住入口：点击无响应时再点一次不会变成两个会话。
  if (creating.value) return
  creating.value = true
  try {
    const task = await api.createTask(undefined, newRequestId())
    if (!tasks.value.some((item) => item.id === task.id)) tasks.value.unshift(task)
    notify('会话已创建')
    await selectTask(task.id)
  } catch (error) {
    notify((error as Error).message)
  } finally {
    creating.value = false
  }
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
  if (selectedPath.value) await openFile(selectedPath.value)
}

async function sendMessage(text: string) {
  if (!currentId.value) return
  const id = currentId.value
  sending.value = true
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
    sending.value = false
  }
}

async function retryLastChat() {
  if (!currentId.value || sending.value) return
  const id = currentId.value
  sending.value = true
  pendingMessage.value = messages.value.at(-1)?.text ?? ''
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
    tab.value = 'activity'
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
    tab.value = 'activity'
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
  await loadTasks()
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
      :tasks="tasks"
      :current-id="currentId"
      :loading="loadingTasks"
      :creating="creating"
      @select="selectTask"
      @create="createTask"
      @rename="renameTask"
    />

    <main class="main">
      <header class="topbar">
        <div class="title-block">
          <h2>{{ current?.title || 'AI Team 调度台' }}</h2>
          <p class="sub">
            {{ current ? current.id : '选择左侧会话，或新建一个开始聊需求' }}
          </p>
        </div>
        <div class="top-actions">
          <span v-if="toast" class="toast">{{ toast }}</span>
          <button type="button" class="btn ghost small" @click="showSettings = true">
            ⚙ 设置
          </button>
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
        :pending-message="pendingMessage"
        :sending="sending"
        @send="sendMessage"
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
      :events="events"
      :files="files"
      :selected-path="selectedPath"
      @tab="tab = $event"
      @open-file="openFile"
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
      v-if="showFilePreview && selectedPath"
      :path="selectedPath"
      :content="fileContent"
      :truncated="truncated"
      :loading="loadingFile"
      @close="showFilePreview = false"
    />

    <SettingsPanel
      v-if="showSettings"
      @close="showSettings = false"
      @saved="onSettingsSaved"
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
