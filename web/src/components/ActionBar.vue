<script setup lang="ts">
import { computed } from 'vue'
import type { Task } from '../api'

const props = defineProps<{ task: Task | null }>()
const emit = defineEmits<{
  docs: []
  confirm: []
  rejectDocs: []
  accept: []
  rejectAccept: []
}>()

const status = computed(() => props.task?.status ?? null)
const busy = computed(() => Boolean(props.task?.busy))
const canDocs = computed(() =>
  ['chatting', 'paused', 'awaitingDocConfirm'].includes(status.value ?? ''),
)
</script>

<template>
  <section v-if="task" class="action-bar">
    <template v-if="status === 'chatting'">
      <button type="button" class="btn primary" @click="emit('docs')">生成文档</button>
      <span class="hint">PM 会把讨论结论落成需求、验收标准、交接说明三份文档。</span>
    </template>

    <template v-else-if="status === 'awaitingDocConfirm'">
      <button type="button" class="btn primary" @click="emit('confirm')">确认并开始开发</button>
      <button type="button" class="btn ghost" @click="emit('rejectDocs')">退回修改</button>
      <span class="hint">建议先看右侧「文件」里的三份文档。</span>
    </template>

    <template v-else-if="status === 'docsReady'">
      <button type="button" class="btn primary" @click="emit('confirm')">开始开发</button>
    </template>

    <template v-else-if="status === 'awaitingAcceptance'">
      <button type="button" class="btn primary" @click="emit('accept')">验收通过</button>
      <button type="button" class="btn ghost danger" @click="emit('rejectAccept')">打回修改</button>
      <span class="hint">打回时可以勾选不通过的验收项，并选择交给开发修复或退回 PM 调整文档。</span>
    </template>

    <template v-else-if="status === 'accepted' || status === 'delivered'">
      <span class="done-badge">已交付</span>
      <span class="hint">产物在右侧文件面板，或直接查看 code/ 目录。</span>
    </template>

    <template v-else-if="status === 'paused'">
      <button v-if="canDocs" type="button" class="btn primary" @click="emit('docs')">
        重新生成文档
      </button>
      <span class="hint">任务已暂停，查看上方原因；可以先和 PM 沟通后重试。</span>
    </template>

    <template v-else>
      <span class="hint">{{ busy ? '执行中，界面会自动刷新…' : '请按状态提示操作' }}</span>
    </template>
  </section>
</template>
