<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { api, type ActivityEvent, type ChatMessage, type FileEntry, type Task } from './api'
import SessionSidebar from './components/SessionSidebar.vue'
import StatusBar from './components/StatusBar.vue'
import ActionBar from './components/ActionBar.vue'
import ChatPanel from './components/ChatPanel.vue'
import RightPanel from './components/RightPanel.vue'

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
const loadingTasks = ref(true)
const sending = ref(false)
const toast = ref('')
const showPanel = ref(true)
const modal = ref<{ mode: 'docs' | 'accept'; text: string } | null>(null)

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
      // 状态变化时刷新文件列表（文档产出、代码落盘、报告生成都靠这一步）。
      void loadFiles(id, task.status === 'awaitingDocConfirm' && !selectedPath.value)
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
    events.value = await api.activity(id)
  } catch {
    events.value = []
  }
}

async function loadChat(id: string) {
  try {
    messages.value = await api.chat(id)
  } catch {
    messages.value = []
  }
}

async function loadFiles(id: string, autoOpen = false) {
  try {
    files.value = await api.files(id)
    if (autoOpen && !selectedPath.value) {
      const target =
        files.value.find((file) => file.path === 'docs/REQUIREMENT.md') ??
        files.value.find((file) => file.path.startsWith('docs/')) ??
        files.value[0]
      if (target) await openFile(target.path)
    }
  } catch {
    files.value = []
  }
}

async function openFile(path: string) {
  if (!currentId.value) return
  selectedPath.value = path
  tab.value = 'files'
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
  await Promise.all([loadTask(id), loadChat(id), loadFiles(id), loadActivity(id)])
  openStream(id)
  startPolling()
  if ((current.value as Task | null)?.status === 'chatting') tab.value = 'activity'
}

async function createTask() {
  try {
    const task = await api.createTask()
    tasks.value.unshift(task)
    notify('会话已创建')
    await selectTask(task.id)
  } catch (error) {
    notify((error as Error).message)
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

async function sendMessage(text: string) {
  if (!currentId.value) return
  sending.value = true
  try {
    await api.sendChat(currentId.value, text)
    await loadChat(currentId.value)
  } catch (error) {
    notify((error as Error).message)
    if (currentId.value) await loadChat(currentId.value)
  } finally {
    sending.value = false
  }
}

async function generateDocs() {
  if (!currentId.value) return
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

function askReject(mode: 'docs' | 'accept') {
  modal.value = { mode, text: '' }
}

async function submitReject() {
  if (!currentId.value || !modal.value) return
  const text = modal.value.text.trim()
  if (!text) {
    notify('请填写意见')
    return
  }
  const mode = modal.value.mode
  modal.value = null
  try {
    if (mode === 'docs') {
      await api.rejectDocs(currentId.value, text)
      notify('已退回 PM 重新生成文档')
    } else {
      await api.reject(currentId.value, text)
      notify('已打回开发修复')
    }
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

      <ActionBar
        :task="current"
        @docs="generateDocs"
        @confirm="confirmDocs"
        @reject-docs="askReject('docs')"
        @accept="acceptTask"
        @reject-accept="askReject('accept')"
      />

      <ChatPanel
        :task="current"
        :messages="messages"
        :sending="sending"
        @send="sendMessage"
      />
    </main>

    <RightPanel
      v-if="panelVisible && current"
      :tab="tab"
      :events="events"
      :files="files"
      :selected-path="selectedPath"
      :content="fileContent"
      :truncated="truncated"
      :loading-file="loadingFile"
      @tab="tab = $event"
      @open-file="openFile"
    />

    <div v-if="modal" class="modal-mask" @click.self="modal = null">
      <div class="modal">
        <h3>{{ modal.mode === 'docs' ? '退回文档，说明要改什么' : '打回开发，说明哪里不通过' }}</h3>
        <textarea
          v-model="modal.text"
          rows="5"
          placeholder="尽量具体，例如：AC-3 的空状态没有处理；手机宽度下按钮溢出。"
        ></textarea>
        <div class="modal-actions">
          <button type="button" class="btn ghost" @click="modal = null">取消</button>
          <button type="button" class="btn danger" @click="submitReject">提交</button>
        </div>
      </div>
    </div>
  </div>
</template>
