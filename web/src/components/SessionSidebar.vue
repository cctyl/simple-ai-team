<script setup lang="ts">
import type { Task } from '../api'

defineProps<{
  tasks: Task[]
  currentId: string | null
  loading: boolean
  creating: boolean
}>()

const emit = defineEmits<{
  select: [id: string]
  create: []
  rename: [id: string, title: string]
}>()

function statusTone(task: Task): string {
  if (task.status === 'paused') return 'paused'
  if (task.status === 'accepted' || task.status === 'delivered') return 'done'
  if (task.busy) return 'busy'
  if (task.status === 'awaitingAcceptance' || task.status === 'awaitingDocConfirm') return 'waiting'
  return 'idle'
}

function shortTime(value: string): string {
  return value.slice(5, 16)
}

function rename(task: Task) {
  const next = window.prompt('重命名会话', task.title)
  if (next && next.trim() && next.trim() !== task.title) {
    emit('rename', task.id, next.trim())
  }
}
</script>

<template>
  <aside class="sidebar">
    <div class="brand">
      <div class="brand-mark">AI</div>
      <div>
        <h1>AI Team</h1>
        <p>PM × 开发调度台</p>
      </div>
    </div>

    <button class="new-session" type="button" :disabled="creating" @click="emit('create')">
      <span class="plus">+</span> {{ creating ? '创建中…' : '新建会话' }}
    </button>

    <div class="session-head">
      <span>会话</span>
      <span class="count">{{ tasks.length }}</span>
    </div>

    <div class="session-list" role="list">
      <button
        v-for="task in tasks"
        :key="task.id"
        type="button"
        class="session-item"
        :class="{ active: task.id === currentId }"
        role="listitem"
        @click="emit('select', task.id)"
      >
        <span class="dot" :class="statusTone(task)"></span>
        <span class="session-main">
          <span class="session-title" :title="task.title">{{ task.title }}</span>
          <span class="session-meta">
            {{ task.statusLabel }}
            <span v-if="task.rejectCount"> · 打回 {{ task.rejectCount }}</span>
            · {{ shortTime(task.updatedAt) }}
          </span>
        </span>
        <span class="rename" title="重命名" @click.stop="rename(task)">✎</span>
      </button>

      <p v-if="!loading && !tasks.length" class="empty">还没有会话，点上面新建一个。</p>
      <p v-if="loading && !tasks.length" class="empty">加载中…</p>
    </div>
  </aside>
</template>
