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
}>()

const emit = defineEmits<{
  send: [text: string]
  /** 点消息里的附件：交给上层弹预览窗。 */
  openFile: [path: string]
  retry: []
  pause: []
  confirmAction: []
  dismissAction: []
  confirmChange: []
  dismissChange: []
}>()
const draft = ref('')
const scroller = ref<HTMLElement | null>(null)
const readonlyBusy = computed(
  () => Boolean(props.task?.busy) && ['devRunning', 'devFixing'].includes(props.task?.status ?? ''),
)
const canChat = computed(() => Boolean(props.task) && (!props.task?.busy || readonlyBusy.value))
const canPause = computed(
  () =>
    props.sending ||
    [
      'docsGenerating',
      'devRunning',
      'reviewing',
      'devFixing',
      'patchRunning',
      'opsRunning',
    ].includes(props.task?.status ?? ''),
)
const canRetry = computed(() => {
  const lastConversation = [...props.messages]
    .reverse()
    .find((message) => message.role === 'user' || message.role === 'pm')
  return (
    lastConversation?.role === 'user' &&
    !props.sending &&
    !props.task?.busy &&
    ['chatting', 'awaitingDocConfirm'].includes(props.task?.status ?? '')
  )
})
const lockHint = computed(() => {
  if (!props.task || canChat.value) return ''
  if (readonlyBusy.value) return ''
  if (['docsGenerating', 'reviewing', 'patchRunning', 'opsRunning'].includes(props.task.status)) {
    return 'PM 正在执行，聊天暂不可用；结束后可继续对话。'
  }
  return 'Agent 正在执行，结束后可继续对话。'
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

/** 附件按钮只显示文件名，完整路径放在 title 里。 */
function baseName(path: string): string {
  return path.split('/').pop() ?? path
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

/* ---------- 动作与变更卡片 ---------- */

const pendingAction = computed(() => props.task?.pendingAction ?? null)
const actionLabel = computed(() => {
  const labels = {
    generateDocs: '生成文档',
    startDev: '开始开发',
    accept: '验收通过',
    rejectAcceptance: '打回修改',
  }
  return pendingAction.value ? labels[pendingAction.value.kind] : ''
})
const actionHint = computed(() => {
  if (!pendingAction.value) return ''
  if (pendingAction.value.kind === 'generateDocs') {
    return '确认后 PM 会根据当前讨论生成三份需求文档。'
  }
  if (pendingAction.value.kind === 'startDev') {
    return '确认后调度器会校验文档并启动开发。'
  }
  if (pendingAction.value.kind === 'accept') {
    return '确认后会写入交付摘要，并进入已完成状态。'
  }
  const target =
    pendingAction.value.target === 'docs' ? 'PM 调整文档' : '开发修复'
  const acs = pendingAction.value.acs?.length
    ? `不通过项：${pendingAction.value.acs.join('、')}。`
    : ''
  return `确认后打回${target}。${acs}`
})

const change = computed(() => props.task?.pendingChange ?? null)
const suspendedChange = computed(() => props.task?.suspendedChange ?? null)
const changeKindLabel = computed(() => {
  const labels = {
    patch: '补丁',
    feature: '新需求',
    module: '模块扩展',
    project: '新需求',
    ops: '运维小任务',
  }
  return change.value ? labels[change.value.kind] : ''
})
const createableChange = computed(
  () =>
    change.value?.kind === 'feature' ||
    change.value?.kind === 'module' ||
    change.value?.kind === 'project',
)
const actionableChange = computed(
  () => Boolean(change.value) && ['patch', 'ops'].includes(change.value?.kind ?? ''),
)
/** 只有「待处理」才给按钮；小任务会自动开工，卡片只做进度展示。 */
const changePending = computed(() => (change.value?.status ?? 'proposed') === 'proposed')
/** 小任务（ops）永远不需要点确认：要确认就直接在聊天里问。 */
const showChangeActions = computed(
  () => changePending.value && (change.value?.kind ?? '') !== 'ops',
)
const changeStatusLabel = computed(() => {
  if (change.value?.needsAnswer && (change.value?.status ?? 'proposed') === 'proposed') {
    return '等你回答'
  }
  const map: Record<string, string> = {
    proposed: '待处理',
    running: '执行中',
    done: '已完成',
    rejected: '已忽略',
    superseded: '已替换',
  }
  return map[change.value?.status ?? 'proposed'] ?? '待处理'
})
const changeQuestions = computed(() => change.value?.questions ?? [])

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
const changeActionLabel = computed(() => {
  if (change.value?.kind === 'patch') return '按补丁执行'
  if (change.value?.kind === 'ops') return '交给 PM 处理'
  return awaitingAcceptance.value ? '先验收当前需求' : `创建 ${nextIterationId.value}`
})
const changeHint = computed(() => {
  if (!change.value) return ''
  if (awaitingAcceptance.value) return '当前需求还未验收，验收通过后才能处理这次变更。'
  if (change.value.kind === 'patch') {
    return 'PM 会先补充当前 REQ 文档，再让开发在原来的会话里修改。'
  }
  if (change.value.needsAnswer) {
    return change.value.kind === 'ops'
      ? 'PM 说还有细节要确认：直接在聊天里回它就行，不需要点按钮。'
      : 'PM 还有问题没得到回答：先回它上面的问题；补丁类变更仍需点按钮确认。'
  }
  if (change.value.kind === 'ops') {
    if (!changePending.value) {
      return change.value.status === 'done'
        ? '小任务已完成，改动已回到对话。'
        : '小任务已自动开始，PM 正在改文档；完成后会在这里汇报，不需要你确认。'
    }
    const base = change.value.commit
      ? 'PM 直接处理文档，完成后由调度器提交到项目仓库（只包含本次改动的文件）。'
      : 'PM 直接写 README、文档或 CHANGELOG，不启动开发、不开 REQ。'
    return `${base}提出后会自动开始，不需要点确认。`
  }
  return `会创建 ${nextIterationId.value}，旧需求文档保持不变。`
})

/** 小任务在需求讨论阶段也能直接确认；其余变更仍要等需求交付。 */
const canConfirmChange = computed(() => {
  if (!change.value || props.task?.busy) return false
  if (awaitingAcceptance.value) return false
  const status = props.task?.status ?? ''
  if (['accepted', 'delivered'].includes(status)) return true
  return change.value.kind === 'ops' && status === 'chatting'
})
const awaitingAcceptance = computed(() => props.task?.status === 'awaitingAcceptance')
const nextIterationId = computed(() => {
  const max = (props.task?.iterations ?? []).reduce((value, item) => {
    const number = Number(item.id.replace('REQ-', ''))
    return Number.isFinite(number) ? Math.max(value, number) : value
  }, 0)
  return `REQ-${String(max + 1).padStart(3, '0')}`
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
  if (!text || props.sending || !canChat.value) return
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
        <div v-if="!chatRows.length && !pendingAction && !change" class="placeholder">
          <h2>和项目经理聊聊你的需求</h2>
          <p>例如：做一个单文件网页版待办清单，双击就能用，数据存本地。</p>
          <p class="hint">聊清楚后，点上方「生成文档」。</p>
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
              <!-- 消息附件：文档生成后列出三份文档，点开就是预览弹窗 -->
              <div v-if="row.files.length" class="msg-files">
                <button
                  v-for="file in row.files"
                  :key="file"
                  type="button"
                  class="msg-file"
                  :title="`预览 ${file}`"
                  @click="emit('openFile', file)"
                >
                  <FileIcon :path="file" />
                  <span>{{ baseName(file) }}</span>
                </button>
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

      <!-- 动作提案 -->
        <div v-if="pendingAction" class="row r-act">
        <span class="gut">now</span>
        <span class="spine"><span class="avatar act">
          <svg viewBox="0 0 24 24" class="i"><path d="M8 5l11 7-11 7z" /></svg>
        </span></span>
        <div class="cont">
          <div class="row-head">
            <b class="act">PM 动作提案</b>
            <span class="tag accent">{{ actionLabel }}</span>
            <time>待确认</time>
          </div>
          <div class="act-card">
            <p class="change-reason">{{ pendingAction.reason }}</p>
            <p v-if="pendingAction.kind === 'rejectAcceptance'" class="change-hint">
              {{ actionHint }}
            </p>
            <p
              v-if="pendingAction.kind === 'rejectAcceptance' && pendingAction.note"
              class="change-reason"
            >
              {{ pendingAction.note }}
            </p>
            <p class="change-hint">确认后才会执行；取消不会改变当前状态。</p>
            <div class="change-actions">
              <button
                type="button"
                class="btn primary small"
                :disabled="Boolean(task?.busy)"
                @click="emit('confirmAction')"
              >
                确认执行
              </button>
              <button type="button" class="btn ghost small" @click="emit('dismissAction')">
                取消
              </button>
            </div>
          </div>
        </div>
      </div>

      <!-- 变更建议 -->
        <div v-if="change" class="row r-act">
        <span class="gut">now</span>
        <span class="spine"><span class="avatar pm">PM</span></span>
        <div class="cont">
          <div class="row-head">
            <b class="pm">PM 变更建议</b>
            <span class="tag">{{ changeKindLabel }}</span>
            <time>{{ changeStatusLabel }}</time>
          </div>
          <div class="change-card">
            <strong class="change-title">{{ change.title }}</strong>
            <p class="change-reason">{{ change.reason }}</p>
            <ul v-if="changeQuestions.length" class="change-questions">
              <li v-for="(question, index) in changeQuestions" :key="index">{{ question }}</li>
            </ul>
            <p class="change-hint">{{ changeHint }}</p>
            <div v-if="showChangeActions" class="change-actions">
              <button
                v-if="createableChange || actionableChange"
                type="button"
                class="btn primary small"
                :disabled="!canConfirmChange"
                @click="emit('confirmChange')"
              >
                {{ changeActionLabel }}
              </button>
              <button type="button" class="btn ghost small" @click="emit('dismissChange')">
                暂不处理
              </button>
            </div>
          </div>
        </div>
      </div>

        <div v-else-if="suspendedChange" class="change-card paused suspended-card">
        <div class="change-head">
          REQ 草稿已暂停
          <span class="change-kind">{{ changeKindLabel }}</span>
        </div>
        <strong class="change-title">{{ suspendedChange.title }}</strong>
        <p class="change-reason">{{ suspendedChange.reason }}</p>
        <p class="change-hint">
          当前 REQ 已打回。修复并通过检查后，这份草稿会恢复为待确认建议；你也可以现在明确说取消。
        </p>
      </div>

        <div v-if="canRetry" class="retry-row">
          <span>PM 没有回复这条消息，可能已被中断。</span>
          <button type="button" class="btn ghost small" @click="emit('retry')">
            重试 PM 回复
          </button>
        </div>
      </template>
    </div>

    <div v-if="task && $slots.actions" class="chat-actions">
      <slot name="actions" />
    </div>

    <div class="composer">
      <p v-if="lockHint" class="composer-lock">
        <svg viewBox="0 0 24 24" class="i"><circle cx="12" cy="12" r="9" /><path d="M12 11v5M12 8v.5" /></svg>
        {{ lockHint }}
      </p>
      <div class="composer-box" :class="{ locked: !canChat }">
        <textarea
          v-model="draft"
          rows="1"
          :disabled="!canChat || sending"
          :placeholder="
            !task
              ? '先选择或新建会话'
              : readonlyBusy
                ? '开发执行中，可以问 PM 进度；PM 只读回答，不会改文件'
                : task.busy
                  ? 'PM 正在执行，结束后可继续聊'
                  : task.status === 'awaitingDocConfirm'
                    ? '告诉 PM 要改哪里，例如：AC-3 写得不清楚，标题改成 V2'
                    : '描述你的需求，Enter 发送，Shift+Enter 换行'
          "
          @keydown="onKeydown"
        ></textarea>
        <div class="composer-tools">
          <button
            v-if="canPause"
            type="button"
            class="composer-pause"
            title="暂停当前 Agent"
            @click="emit('pause')"
          >
            <svg viewBox="0 0 24 24" class="i"><rect x="7" y="5" width="3.4" height="14" rx="1" /><rect x="13.6" y="5" width="3.4" height="14" rx="1" /></svg>
          </button>
          <button
            type="button"
            class="send"
            :disabled="!draft.trim() || !canChat || sending"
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
