<script setup lang="ts">
import { computed } from 'vue'
import type { Task } from '../api'

const props = defineProps<{
  task: Task | null
  running?: boolean
  docsReady?: boolean
  pendingAction?: boolean
}>()
const emit = defineEmits<{
  docs: []
  confirm: []
  resume: []
  accept: []
  rejectAccept: []
  newRequirement: []
}>()

const status = computed(() => props.task?.status ?? null)
const busy = computed(() => Boolean(props.task?.busy))
const pausedFrom = computed(() => props.task?.pausedFrom ?? null)
const pausedFromLabel = computed(() => {
  const labels: Record<string, string> = {
    chatting: '需求讨论',
    docsGenerating: '文档生成',
    awaitingDocConfirm: '文档调整',
    docsReady: '文档确认',
    devRunning: '开发',
    reviewing: 'PM 复审',
    devFixing: '开发修复',
    patchRunning: '补丁',
    opsRunning: '运维任务',
    awaitingAcceptance: '验收',
  }
  return labels[pausedFrom.value ?? ''] ?? '上一阶段'
})
const hasPendingChange = computed(() => Boolean(props.task?.pendingChange))

/** 需求真正开工过的状态；没有这些记录说明还在讨论、没定类型。 */
const REQ_STARTED = [
  'docsGenerating',
  'awaitingDocConfirm',
  'devRunning',
  'devFixing',
  'reviewing',
  'awaitingAcceptance',
]

/** 空闲：PM 还没判断出这是需求/补丁/小任务，此时不给任何操作按钮。 */
const idle = computed(
  () =>
    status.value === 'chatting' &&
    !hasPendingChange.value &&
    !(props.task?.history ?? []).some((item) => REQ_STARTED.includes(item.to)),
)

/**
 * 「生成文档」是兜底入口：只在已经进入 REQ 讨论、且 PM 没有给出变更建议时显示。
 * 空闲时由 PM 判断类型；判断成小任务/补丁后，用聊天里的变更卡片操作。
 */
const showDocsButton = computed(() => status.value === 'chatting' && !idle.value && !hasPendingChange.value)

const visible = computed(
  () => Boolean(props.task) && !props.pendingAction && (status.value !== 'chatting' || showDocsButton.value),
)
</script>

<template>
  <section v-if="visible" class="action-bar">
    <template v-if="showDocsButton">
      <button
        type="button"
        class="btn primary"
        :disabled="running || busy || !docsReady"
        @click="emit('docs')"
      >
        生成文档
      </button>
      <span class="hint">
        {{
          running
            ? 'PM 正在回复，等回复完成后再生成文档。'
            : !docsReady
              ? '先和 PM 聊聊需求，等 PM 回复后再生成文档。'
              : 'PM 会把讨论结论落成需求、验收标准、交接说明三份文档。'
        }}
      </span>
    </template>

    <template v-else-if="status === 'awaitingDocConfirm'">
      <button
        type="button"
        class="btn primary"
        :disabled="running || busy"
        @click="emit('confirm')"
      >
        确认并开始开发
      </button>
      <span class="hint">
        {{
          running
            ? 'PM 正在处理消息，完成后可以确认文档。'
            : '要改文档直接在左侧聊天里告诉 PM，PM 会改完并说明；确认前会自动校验文档。'
        }}
      </span>
    </template>

    <template v-else-if="status === 'docsReady'">
      <button type="button" class="btn primary" @click="emit('confirm')">开始开发</button>
    </template>

    <template v-else-if="status === 'awaitingAcceptance'">
      <button type="button" class="btn primary" @click="emit('accept')">验收通过</button>
      <button type="button" class="btn ghost danger" @click="emit('rejectAccept')">打回修改</button>
      <span v-if="hasPendingChange" class="hint">
        已暂存后续需求建议；验收通过后可在下方创建新 REQ。
      </span>
      <span v-else class="hint">
        打回时可以勾选不通过的验收项，并选择交给开发修复或退回 PM 调整文档。
      </span>
    </template>

    <template v-else-if="status === 'accepted' || status === 'delivered'">
      <span class="done-badge">已交付</span>
      <button
        v-if="!hasPendingChange"
        type="button"
        class="btn primary"
        @click="emit('newRequirement')"
      >
        开始下一个需求
      </button>
      <span v-if="!hasPendingChange" class="hint">
        旧需求文档会保留，新需求会创建新的 REQ 和开发会话。
      </span>
      <span v-else class="hint">
        验收已通过，请在下方变更卡片里创建新 REQ，或忽略这次建议。
      </span>
    </template>

    <template v-else-if="status === 'paused'">
      <button v-if="pausedFrom" type="button" class="btn primary" @click="emit('resume')">
        继续 {{ pausedFromLabel }}
      </button>
      <span class="hint">任务已暂停；继续会从暂停前的阶段接着执行。</span>
    </template>

    <template v-else>
      <span class="hint">{{ busy ? '执行中，界面会自动刷新…' : '请按状态提示操作' }}</span>
    </template>
  </section>
</template>
