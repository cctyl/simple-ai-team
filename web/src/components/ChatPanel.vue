<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ChatMessage, Task } from '../api'
import { renderMarkdown } from '../markdown'

const props = defineProps<{
  task: Task | null
  messages: ChatMessage[]
  pendingMessage?: string | null
  sending: boolean
}>()

const emit = defineEmits<{
  send: [text: string]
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
  if (change.value.kind === 'ops') {
    return change.value.commit
      ? 'PM 直接处理文档，完成后由调度器提交 git。'
      : 'PM 直接处理 README、文档或 CHANGELOG，不启动开发。'
  }
  return `会创建 ${nextIterationId.value}，旧需求文档保持不变。`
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
  () => props.pendingMessage,
  () => scrollToBottom(),
)
watch(
  () => props.task?.id,
  () => scrollToBottom(),
)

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
    <div ref="scroller" class="messages">
      <div v-if="!task" class="placeholder">
        <h2>选择一个会话，或新建一个</h2>
        <p>左边是会话，中间和 PM 聊需求，右边看进度和文件。</p>
      </div>

      <div v-else-if="!messages.length" class="placeholder">
        <h2>和项目经理聊聊你的需求</h2>
        <p>例如：做一个单文件网页版待办清单，双击就能用，数据存本地。</p>
        <p class="hint">聊清楚后，点上方「生成文档」。</p>
      </div>

      <template v-for="(message, index) in messages" :key="`${message.at}-${index}`">
        <div v-if="message.role === 'event'" class="event-row">
          <span class="event-badge">系统</span>
          <span class="event-text">{{ message.text }}</span>
          <span class="event-time">{{ message.at.slice(11) }}</span>
        </div>
        <div v-else-if="message.role === 'report'" class="msg report">
          <div class="bubble">
            <div class="text markdown" v-html="renderMarkdown(message.text)"></div>
            <span class="time">PM · 审查报告 · {{ message.at.slice(11) }}</span>
          </div>
        </div>
        <div v-else class="msg" :class="message.role">
          <div class="bubble">
            <div class="text markdown" v-html="renderMarkdown(message.text)"></div>
            <span class="time">{{ message.role === 'user' ? '你' : 'PM' }} · {{ message.at.slice(11) }}</span>
          </div>
        </div>
      </template>

      <div v-if="pendingAction" class="change-card action-card">
        <div class="change-head">
          PM 动作提案
          <span class="change-kind">{{ actionLabel }}</span>
        </div>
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
        <p class="change-hint">
          确认后才会执行；取消不会改变当前状态。
        </p>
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

      <div v-if="change" class="change-card">
        <div class="change-head">
          PM 变更建议
          <span class="change-kind">{{ changeKindLabel }}</span>
        </div>
        <strong class="change-title">{{ change.title }}</strong>
        <p class="change-reason">{{ change.reason }}</p>
        <p class="change-hint">{{ changeHint }}</p>
        <div class="change-actions">
          <button
            v-if="createableChange || actionableChange"
            type="button"
            class="btn primary small"
            :disabled="
              awaitingAcceptance ||
              Boolean(task?.busy) ||
              !['accepted', 'delivered'].includes(task?.status ?? '')
            "
            @click="emit('confirmChange')"
          >
            {{ changeActionLabel }}
          </button>
          <button type="button" class="btn ghost small" @click="emit('dismissChange')">
            暂不处理
          </button>
        </div>
      </div>

      <div v-else-if="suspendedChange" class="change-card paused">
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

      <div v-if="sending && pendingMessage" class="msg user">
        <div class="bubble">
          <div class="text markdown" v-html="renderMarkdown(pendingMessage)"></div>
          <span class="time">你 · 发送中</span>
        </div>
      </div>

      <div v-if="sending" class="msg pm">
        <div class="bubble typing"><span></span><span></span><span></span> PM 正在思考…</div>
      </div>

      <div v-if="canRetry" class="retry-row">
        <span>PM 没有回复这条消息，可能已被中断。</span>
        <button type="button" class="btn ghost small" @click="emit('retry')">
          重试 PM 回复
        </button>
      </div>
    </div>

    <div v-if="task && $slots.actions" class="chat-actions">
      <slot name="actions" />
    </div>

    <div class="composer">
      <textarea
        v-model="draft"
        rows="2"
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
          @click="emit('pause')"
        >
          暂停
        </button>
        <button
          type="button"
          class="send"
          :disabled="!draft.trim() || !canChat || sending"
          @click="send"
        >
          发送
        </button>
      </div>
    </div>
  </section>
</template>
