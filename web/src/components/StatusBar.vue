<script setup lang="ts">
import { computed } from 'vue'
import type { Task } from '../api'

const props = defineProps<{ task: Task }>()

const running = computed(() => Boolean(props.task.job) || props.task.busy)

/**
 * 暂停态里 PM 仍可能在回这一轮聊天：聊天不置 busy，只看 status 会显示「已暂停」
 * 而实际正在跑，用户会以为界面卡住了。
 */
const chatLive = computed(
  () => props.task.status === 'paused' && Boolean(props.task.chatRunning),
)

const tone = computed(() => {
  if (props.task.status === 'paused') return chatLive.value ? 'busy' : 'paused'
  if (props.task.status === 'delivered') return 'done'
  if (running.value) return 'busy'
  return 'idle'
})

/** 把秒数写成「x 分 y 秒」/「y 秒」。 */
function humanDuration(seconds: number): string {
  const total = Math.max(0, Math.round(seconds))
  if (total < 60) return `${total} 秒`
  const minutes = Math.floor(total / 60)
  const rest = total % 60
  return rest === 0 ? `${minutes} 分钟` : `${minutes} 分 ${rest} 秒`
}

const text = computed(() => {
  const task = props.task
  if (task.status === 'paused') {
    // 聊天先于状态：PM 正在回这一轮时，「已暂停」会让人以为它已经停了。
    if (chatLive.value) return '已暂停 · PM 正在回复这一轮'
    return task.lastError ? `已暂停：${task.lastError}` : '已暂停'
  }
  if (task.status === 'delivered') {
    return `已交付 · 打回 ${task.rejectCount} 次`
  }
  const job = task.job
  if (job) {
    return `${job.label} · 已 ${humanDuration(job.elapsedSec)}`
  }
  if (task.busy) {
    return `${task.statusLabel} · ${task.actor}`
  }
  // 文档已生成但还没开发：明确告诉用户现在该做什么。
  if (task.artifacts.requirementDoc) {
    return '空闲 · 文档已就绪，确认后说「开始开发」'
  }
  return '空闲：直接说你想做什么，PM 判断需要改代码时会交给开发'
})

const hint = computed(() => {
  if (props.task.status === 'paused') {
    return chatLive.value
      ? '这一轮回复结束后会回到暂停态'
      : '在聊天里说「继续」，或点输入框右边的继续按钮'
  }
  if (props.task.job) return '在聊天里说「停一下」可以中断'
  return ''
})
</script>

<template>
  <div class="status-line" :class="tone">
    <span class="status-dot"></span>
    <span class="status-text">{{ text }}</span>
    <span v-if="hint" class="status-hint">{{ hint }}</span>
    <span v-if="task.status !== 'paused' && task.lastError" class="status-error">
      {{ task.lastError }}
    </span>
  </div>
</template>
