<script setup lang="ts">
import { computed } from 'vue'
import type { Status, Task } from '../api'

const props = defineProps<{ task: Task }>()

const steps = [
  { key: 'chat', label: '讨论' },
  { key: 'docs', label: '文档' },
  { key: 'dev', label: '开发' },
  { key: 'review', label: '复审' },
  { key: 'accept', label: '验收' },
]

const currentStep = computed(() => {
  const status = props.task.status as Status
  if (status === 'awaitingAcceptance' || status === 'accepted' || status === 'delivered') return 4
  if (status === 'reviewing') return 3
  if (status === 'devRunning' || status === 'devFixing' || status === 'docsReady') return 2
  if (status === 'docsGenerating' || status === 'awaitingDocConfirm') return 1
  return 0
})

const tone = computed(() => {
  if (props.task.status === 'paused') return 'paused'
  if (props.task.status === 'accepted' || props.task.status === 'delivered') return 'done'
  if (props.task.busy) return 'busy'
  if (props.task.status === 'awaitingAcceptance' || props.task.status === 'awaitingDocConfirm')
    return 'waiting'
  return 'idle'
})
</script>

<template>
  <section class="status-bar" :class="tone">
    <div class="status-line">
      <span class="status-pill">{{ task.statusLabel }}</span>
      <span class="actor">
        当前：<strong>{{ task.actor }}</strong>
        <template v-if="task.busy"> 正在干活…</template>
      </span>
      <span class="spacer"></span>
      <span v-if="task.iterationId" class="meta">需求 {{ task.iterationId }}</span>
      <span class="meta">打回 {{ task.rejectCount }}/{{ task.maxRejectCount }}</span>
      <span class="meta">更新 {{ task.updatedAt.slice(5, 16) }}</span>
    </div>

    <ol class="steps">
      <li
        v-for="(step, index) in steps"
        :key="step.key"
        :class="{ done: index < currentStep, active: index === currentStep }"
      >
        <span class="step-dot"></span>
        <span>{{ step.label }}</span>
      </li>
    </ol>

    <p v-if="task.lastError" class="status-error">{{ task.lastError }}</p>
  </section>
</template>
