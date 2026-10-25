<script setup lang="ts">
import { computed } from 'vue'
import type { Task } from '../api'

const props = defineProps<{ task: Task | null }>()
const emit = defineEmits<{
  docs: []
  confirm: []
  retry: []
  accept: []
  rejectAccept: []
  newRequirement: []
}>()

const status = computed(() => props.task?.status ?? null)
const busy = computed(() => Boolean(props.task?.busy))
const pausedFrom = computed(() => props.task?.pausedFrom ?? null)
const canRetry = computed(() =>
  ['docsGenerating', 'awaitingDocConfirm', 'devRunning', 'reviewing', 'devFixing'].includes(
    pausedFrom.value ?? '',
  ),
)
const pausedFromLabel = computed(() => {
  const labels: Record<string, string> = {
    docsGenerating: '文档生成',
    awaitingDocConfirm: '文档调整',
    devRunning: '开发',
    reviewing: 'PM 复审',
    devFixing: '开发修复',
  }
  return labels[pausedFrom.value ?? ''] ?? '上一阶段'
})
const canDocs = computed(() =>
  ['chatting', 'paused', 'awaitingDocConfirm'].includes(status.value ?? ''),
)
const hasPendingChange = computed(() => Boolean(props.task?.pendingChange))
</script>

<template>
  <section v-if="task" class="action-bar">
    <template v-if="status === 'chatting'">
      <button type="button" class="btn primary" @click="emit('docs')">生成文档</button>
      <span class="hint">PM 会把讨论结论落成需求、验收标准、交接说明三份文档。</span>
    </template>

    <template v-else-if="status === 'awaitingDocConfirm'">
      <button type="button" class="btn primary" @click="emit('confirm')">确认并开始开发</button>
      <span class="hint">要改文档直接在左侧聊天里告诉 PM，PM 会改完并说明；确认前会自动校验文档。</span>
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
      <button v-if="canRetry" type="button" class="btn primary" @click="emit('retry')">
        重试 {{ pausedFromLabel }}
      </button>
      <button v-else-if="canDocs" type="button" class="btn primary" @click="emit('docs')">
        重新生成文档
      </button>
      <span class="hint">任务已暂停，查看上方原因；可以先和 PM 沟通后重试。</span>
    </template>

    <template v-else>
      <span class="hint">{{ busy ? '执行中，界面会自动刷新…' : '请按状态提示操作' }}</span>
    </template>
  </section>
</template>
