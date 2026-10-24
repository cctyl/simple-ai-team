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

interface RejectModal {
  mode: 'docs' | 'accept'
  text: string
  target: 'dev' | 'docs'
  items: AcceptanceItem[]
  selected: string[]
  loading: boolean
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
const loadingTasks = ref(true)
const sending = ref(false)
const toast = ref('')
const showPanel = ref(true)
const modal = ref<RejectModal | null>(null)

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
      void loadFiles(id, task.status === 'awaitingDocConfirm' && !selectedPath.value)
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

async function askReject(mode: 'docs' | 'accept') {
  modal.value = {
    mode,
    text: '',
    target: 'dev',
    items: [],
    selected: [],
    loading: false,
  }
  if (mode !== 'accept' || !currentId.value) return

  const id = currentId.value
  modal.value.loading = true
  try {
    const items = await api.acceptance(id)
    if (modal.value?.mode === 'accept' && currentId.value === id) {
      modal.value.items = items
    }
  } catch {
    notify('验收标准读取失败，可以直接填写问题')
  } finally {
    if (modal.value?.mode === 'accept') modal.value.loading = false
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
  const { mode, target } = modal.value
  const text = modal.value.text.trim()
  let feedback = text

  if (mode === 'accept') {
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
    feedback = parts.join('\n')
  } else if (!text) {
    notify('请填写意见')
    return
  }

  modal.value = null
  try {
    if (mode === 'docs') {
      await api.rejectDocs(currentId.value, feedback)
      notify('已退回 PM 重新生成文档')
    } else {
      await api.reject(currentId.value, feedback, target)
      notify(
        target === 'docs'
          ? '已退回 PM 调整文档，完成后会在聊天里回复'
          : '已打回开发修复',
      )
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
        <h3>
          {{ modal.mode === 'docs' ? '退回文档，说明要改什么' : '验收打回：选择问题并说明' }}
        </h3>

        <template v-if="modal.mode === 'accept'">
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
        </template>

        <textarea
          v-model="modal.text"
          rows="4"
          :placeholder="
            modal.mode === 'docs'
              ? '说明文档要改什么，例如：HANDOFF 里的技术栈和验收标准不一致。'
              : '补充说明（可选），例如：AC-3 在手机宽度下按钮溢出。'
          "
        ></textarea>

        <div class="modal-actions">
          <button type="button" class="btn ghost" @click="modal = null">取消</button>
          <button type="button" class="btn danger" @click="submitReject">提交</button>
        </div>
      </div>
    </div>
  </div>
</template>
