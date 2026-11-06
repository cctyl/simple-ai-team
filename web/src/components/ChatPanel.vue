<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import type { ActivityEvent, ChatMessage, Task } from '../api'
import { renderMarkdown } from '../markdown'
import FileIcon from './FileIcon.vue'

const props = defineProps<{
  task: Task | null
  messages: ChatMessage[]
  /** 动作流水（timeline.md 回放 + SSE），与聊天合并为一条时间轴。 */
  events: ActivityEvent[]
  pendingMessage?: string | null
  sending: boolean
  /** 排队等待发送的消息条数（执行中发消息不再被拦，直接排队）。 */
  queued?: number
  /** 当前项目目录；相对路径的附件用它拼成带项目路径的地址。 */
  projectRoot?: string | null
}>()

const emit = defineEmits<{
  send: [text: string]
  /** 点消息里的附件：交给上层弹预览窗。 */
  openFile: [path: string]
  retry: []
  pause: []
  resume: []
}>()
const draft = ref('')
const scroller = ref<HTMLElement | null>(null)
// 输入框永远可用：执行中发的消息进队列，发出去的那条由 PM 只读回答。
const busy = computed(() => Boolean(props.task?.busy))
// 后台任务在跑，或 PM 正在回这一轮聊天，都算「在干活」，都能暂停。
const canPause = computed(() => busy.value || props.sending)
const canResume = computed(
  () => !canPause.value && props.task?.status === 'paused' && Boolean(props.task?.pausedFrom),
)
const canRetry = computed(() => {
  const lastConversation = [...props.messages]
    .reverse()
    .find((message) => message.role === 'user' || message.role === 'pm')
  return (
    lastConversation?.role === 'user' &&
    !props.sending &&
    !props.task?.busy &&
    ['chatting'].includes(props.task?.status ?? '')
  )
})
const queueHint = computed(() => {
  const queued = props.queued ?? 0
  if (queued > 0) return `已排队 ${queued} 条，当前回复结束后自动发送`
  if (busy.value) return '执行中：消息会排队，PM 会以只读方式回答'
  return ''
})

/* ---------- 对话 / 轨迹 两条信息流 ---------- */

function fmtTime(at: string): string {
  const part = at.includes(' ') ? at.split(' ').pop() ?? at : at.split('T').pop() ?? at
  return part.slice(0, 5) || at
}

/** 对话：chat.jsonl 的消息与事件，按文件顺序（本身就是时间序）。 */
interface ChatRow {
  key: string
  role: 'user' | 'pm' | 'report' | 'sys'
  time: string
  text: string
  /** 消息附带的可点击文件（相对会话目录）。 */
  files: string[]
}

const chatRows = computed<ChatRow[]>(() =>
  props.messages
    .filter((message) => message.text.trim())
    .map((message, index) => ({
      key: `m${index}-${message.at}`,
      role: message.role === 'event' ? 'sys' : message.role,
      time: fmtTime(message.at),
      text: message.text,
      files: message.files ?? [],
    })),
)

/** 附件路径：`code:` 前缀表示相对项目目录，其余相对会话目录。 */
function attachmentPath(file: string): string {
  return file.startsWith('code:') ? file.slice(5) : file
}

/** 附件按钮只显示文件名，完整路径放在 title 里。 */
function baseName(path: string): string {
  const clean = attachmentPath(path)
  return clean.split('/').pop() ?? clean
}

/** 项目内文件走 `/api/file/<项目绝对路径>`，不带会话 ID。 */
function isProjectFile(file: string): boolean {
  return file.startsWith('code:')
}

function encodeSegment(segment: string): string {
  // 保留 Windows 盘符里的冒号，地址看起来就是 F:/Project/...
  return encodeURIComponent(segment).replace(/%3A/gi, ':')
}

function projectFileUrl(file: string): string {
  const path = attachmentPath(file).replace(/\\/g, '/')
  const absolute = path.startsWith('/') || /^[A-Za-z]:\//.test(path)
  const full = absolute
    ? path
    : `${(props.projectRoot ?? '').replace(/\\/g, '/').replace(/\/+$/, '')}/${path}`
  const segments = full.split('/').filter(Boolean).map(encodeSegment)
  return `/api/file/${segments.join('/')}`
}

/** 轨迹：agent 的动作流水，按事件流到达顺序展示。 */
interface TraceRow {
  key: string
  time: string
  text: string
  agent: 'pm' | 'dev'
  kind: string
}

const traceRows = computed<TraceRow[]>(() =>
  props.events.map((event, index) => ({
    key: `e${index}-${event.at}`,
    time: fmtTime(event.at),
    text: event.text,
    agent:
      (event.agent ?? '').toLowerCase().includes('dev') || event.text.includes('开发')
        ? 'dev'
        : 'pm',
    kind: event.kind,
  })),
)

const tab = ref<'chat' | 'trace'>('chat')
const counts = computed(() => ({ chat: chatRows.value.length, trace: traceRows.value.length }))

/* ---------- 实时状态：单行原地刷新，不堆叠 ---------- */

const now = ref(Date.now())
const busySince = ref(Date.now())
let ticker: number | undefined

onMounted(() => {
  ticker = window.setInterval(() => {
    now.value = Date.now()
  }, 1000)
})

onUnmounted(() => {
  if (ticker) window.clearInterval(ticker)
})

watch(
  () => props.task?.busy,
  (busy) => {
    if (busy) busySince.value = Date.now()
  },
)

const liveRow = computed<TraceRow | null>(() => {
  if (!props.task?.busy) return null
  return traceRows.value.length ? traceRows.value[traceRows.value.length - 1] : null
})

const liveElapsed = computed(() => {
  if (!liveRow.value) return ''
  const seconds = Math.max(0, Math.round((now.value - busySince.value) / 1000))
  if (seconds < 60) return `用时 ${seconds} 秒`
  return `用时 ${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`
})

/** 从轨迹文本里取出工具名，例如「调用 write（…）」→ write。 */
function toolName(text: string): string {
  const matched = text.match(/^(?:调用\s*)?([A-Za-z_][A-Za-z0-9_-]*)/)
  return matched ? matched[1] : 'agent'
}

/**
 * 发送中的乐观气泡：如果服务端已经把同一条用户消息写进记录（切走再切回会重新拉取），
 * 就不要再画一遍，否则界面上会出现两条一模一样的消息。
 */
const showPending = computed(() => {
  const pending = (props.pendingMessage ?? '').trim()
  if (!props.sending || !pending) return false
  const lastUser = [...props.messages].reverse().find((message) => message.role === 'user')
  return (lastUser?.text ?? '').trim() !== pending
})

function scrollToBottom() {
  nextTick(() => {
    const el = scroller.value
    if (el) el.scrollTop = el.scrollHeight
  })
}

watch(
  () => props.messages.length,
  () => scrollToBottom(),
)
watch(
  () => props.events.length,
  () => scrollToBottom(),
)
watch(
  () => props.pendingMessage,
  () => scrollToBottom(),
)
watch(
  () => props.task?.id,
  () => {
    tab.value = 'chat'
    scrollToBottom()
  },
)
watch(tab, () => scrollToBottom())

function send() {
  const text = draft.value.trim()
  if (!text || !props.task) return
  emit('send', text)
  draft.value = ''
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Enter' && !event.shiftKey) {
    event.preventDefault()
    send()
  }
}
</script>

<template>
  <section class="chat">
    <div class="chat-tabs">
      <button type="button" class="ctab" :class="{ on: tab === 'chat' }" @click="tab = 'chat'">
        对话 <span class="n">{{ counts.chat }}</span>
      </button>
      <button type="button" class="ctab" :class="{ on: tab === 'trace' }" @click="tab = 'trace'">
        轨迹 <span class="n">{{ counts.trace }}</span>
      </button>
      <span class="spacer"></span>
      <span v-if="task?.busy" class="live-chip"><i></i>执行中</span>
    </div>

    <div ref="scroller" class="stream">
      <!-- 实时状态：单行原地刷新，不堆叠 -->
      <div v-if="liveRow && tab === 'chat'" class="live-line">
        <span class="live-spinner"></span>
        <span class="live-label">正在执行</span>
        <span class="live-text" :title="liveRow.text">{{ liveRow.text }}</span>
        <span class="live-time">{{ liveElapsed }}</span>
      </div>

      <div v-if="!task" class="placeholder">
        <h2>选择一个会话，或新建一个</h2>
        <p>左边是会话，中间是对话与轨迹，右边看遥测和文件。</p>
      </div>

      <!-- 轨迹：agent 的 read / write / bash 等动作，按到达顺序 -->
      <template v-else-if="tab === 'trace'">
        <div v-if="!traceRows.length" class="placeholder">
          <h2>还没有轨迹</h2>
          <p>Agent 执行时的 read、write、bash 等动作会实时出现在这里。</p>
        </div>
        <div
          v-for="row in traceRows"
          :key="row.key"
          class="trace-row"
          :class="[row.kind, { fail: row.text.includes('失败') }]"
        >
          <span class="trace-time">{{ row.time }}</span>
          <span class="trace-tool">{{ toolName(row.text) }}</span>
          <span class="trace-agent">{{ row.agent === 'dev' ? '开发' : 'PM' }}</span>
          <span class="trace-text">{{ row.text }}</span>
        </div>
      </template>

      <!-- 对话：PM/你的消息与事件 -->
      <template v-else>
        <div v-if="!chatRows.length" class="placeholder">
          <h2>和项目经理聊聊你的需求</h2>
          <p>例如：做一个单文件网页版待办清单，双击就能用，数据存本地。</p>
          <p class="hint">聊清楚后直接说「开始做吧」，需要改代码时 PM 会交给开发。</p>
        </div>

        <template v-for="row in chatRows" :key="row.key">
          <!-- 对话 -->
          <div
            v-if="row.role === 'user' || row.role === 'pm'"
            class="row"
            :class="`r-${row.role}`"
          >
            <span class="gut">{{ row.time }}</span>
            <span class="spine"><span class="avatar" :class="row.role">{{ row.role === 'user' ? '你' : 'PM' }}</span></span>
            <div class="cont">
              <div class="row-head">
                <b :class="row.role">{{ row.role === 'user' ? '你' : 'PM' }}</b>
                <span class="tag">{{ row.role === 'user' ? 'user' : 'assistant' }}</span>
                <time>{{ row.time }}</time>
              </div>
              <div class="bubble" :class="row.role">
                <div class="text markdown" v-html="renderMarkdown(row.text)"></div>
              </div>
              <!-- 消息附件：项目内文件点开走 /api/file/...，会话文档弹预览 -->
              <div v-if="row.files.length" class="msg-files">
                <template v-for="file in row.files" :key="file">
                  <a
                    v-if="isProjectFile(file)"
                    class="msg-file"
                    :href="projectFileUrl(file)"
                    target="_blank"
                    rel="noreferrer"
                    :title="projectFileUrl(file)"
                  >
                    <FileIcon :path="attachmentPath(file)" />
                    <span>{{ baseName(file) }}</span>
                  </a>
                  <button
                    v-else
                    type="button"
                    class="msg-file"
                    :title="`预览 ${file}`"
                    @click="emit('openFile', file)"
                  >
                    <FileIcon :path="file" />
                    <span>{{ baseName(file) }}</span>
                  </button>
                </template>
              </div>
            </div>
          </div>

          <!-- 复审报告 -->
          <div v-else-if="row.role === 'report'" class="row r-report">
            <span class="gut">{{ row.time }}</span>
            <span class="spine"><span class="avatar report">
              <svg viewBox="0 0 24 24" class="i"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" /><path d="M14 3v5h5" /></svg>
            </span></span>
            <div class="cont">
              <div class="row-head">
                <b class="report">PM · 审查报告</b>
                <span class="tag">review</span>
                <time>{{ row.time }}</time>
              </div>
              <div class="report-card">
                <div class="text markdown" v-html="renderMarkdown(row.text)"></div>
              </div>
            </div>
          </div>

          <!-- 事件 -->
          <div v-else class="row r-evt">
            <span class="gut">{{ row.time }}</span>
            <span class="spine"><span class="avatar evt-dot"><i></i></span></span>
            <div class="cont">
              <div class="evt-line">
                <span class="evt-kind">事件</span>
                <span class="evt-text">{{ row.text }}</span>
                <time>{{ row.time }}</time>
              </div>
              <!-- 事件附件：原型页面按钮，href 是 /api/file/<相对项目根的路径> -->
              <div v-if="row.files.length" class="msg-files">
                <template v-for="file in row.files" :key="file">
                  <a
                    v-if="isProjectFile(file)"
                    class="msg-file"
                    :href="projectFileUrl(file)"
                    target="_blank"
                    rel="noreferrer"
                    :title="projectFileUrl(file)"
                  >
                    <FileIcon :path="attachmentPath(file)" />
                    <span>{{ baseName(file) }}</span>
                  </a>
                  <button
                    v-else
                    type="button"
                    class="msg-file"
                    :title="`预览 ${file}`"
                    @click="emit('openFile', file)"
                  >
                    <FileIcon :path="file" />
                    <span>{{ baseName(file) }}</span>
                  </button>
                </template>
              </div>
            </div>
          </div>
        </template>

      <!-- 发送中的消息 -->
        <div v-if="showPending" class="row r-user">
        <span class="gut">now</span>
        <span class="spine"><span class="avatar user">你</span></span>
        <div class="cont">
          <div class="row-head"><b class="user">你</b><span class="tag">user</span><time>发送中</time></div>
          <div class="bubble user">
            <div class="text markdown" v-html="renderMarkdown(pendingMessage ?? '')"></div>
          </div>
        </div>
      </div>

      <!-- PM 思考中 -->
        <div v-if="sending" class="row r-pm">
        <span class="gut">now</span>
        <span class="spine"><span class="avatar pm typing"><span></span><span></span><span></span></span></span>
        <div class="cont">
          <div class="tool-line muted">PM 正在思考…</div>
        </div>
      </div>

        <div v-if="canRetry" class="retry-row">
          <span>PM 没有回复这条消息，可能已被中断。</span>
          <button type="button" class="btn ghost small" @click="emit('retry')">
            重试 PM 回复
          </button>
        </div>
      </template>
    </div>

    <div class="composer">
      <p v-if="queueHint" class="composer-lock">
        <svg viewBox="0 0 24 24" class="i"><circle cx="12" cy="12" r="9" /><path d="M12 11v5M12 8v.5" /></svg>
        {{ queueHint }}
      </p>
      <div class="composer-box">
        <textarea
          v-model="draft"
          rows="1"
          :disabled="!task"
          :placeholder="
            !task
              ? '先选择或新建会话'
              : busy
                ? '执行中：消息会排队，PM 以只读方式回答'
                : '描述你的需求，Enter 发送，Shift+Enter 换行'
          "
          @keydown="onKeydown"
        ></textarea>
        <div class="composer-tools">
          <!-- 一个按钮三种状态：执行中=暂停，暂停中=继续，空闲=发送；发送始终可按 Enter -->
          <button
            v-if="canPause"
            type="button"
            class="send is-pause"
            title="暂停当前任务（Enter 仍可发送消息）"
            @click="emit('pause')"
          >
            <svg viewBox="0 0 24 24" class="i" fill="currentColor" stroke="none">
              <rect x="7" y="5.5" width="3.4" height="13" rx="1" />
              <rect x="13.6" y="5.5" width="3.4" height="13" rx="1" />
            </svg>
          </button>
          <button
            v-else-if="canResume"
            type="button"
            class="send is-resume"
            title="从暂停前的阶段继续"
            @click="emit('resume')"
          >
            <svg viewBox="0 0 24 24" class="i" fill="currentColor" stroke="none">
              <path d="M8 5.5l11 6.5-11 6.5z" />
            </svg>
          </button>
          <button
            v-else
            type="button"
            class="send"
            :disabled="!draft.trim() || !task"
            @click="send"
          >
            <svg viewBox="0 0 24 24" class="i"><path d="M4.5 12l15-7.5-4 15-4-5.5-7-2z" /></svg>
          </button>
        </div>
      </div>
      <p class="composer-hint"><kbd>Enter</kbd> 发送 · <kbd>Shift+Enter</kbd> 换行</p>
    </div>
  </section>
</template>
