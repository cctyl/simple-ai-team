<script setup lang="ts">
import { computed, ref } from 'vue'
import type { Task, Workspace } from '../api'

const props = defineProps<{
  workspaces: Workspace[]
  tasks: Task[]
  currentId: string | null
  loading: boolean
  creating: boolean
  creatingIn: string | null
}>()

const emit = defineEmits<{
  select: [id: string]
  create: [workspaceId: string]
  rename: [id: string, title: string]
  delete: [id: string]
  openDir: []
}>()

interface Group {
  id: string
  name: string
  path: string
  exists: boolean
  legacy: boolean
  tasks: Task[]
}

const COLLAPSE_KEY = 'ai-team.collapsed-workspaces'

function readCollapsed(): string[] {
  try {
    const raw = localStorage.getItem(COLLAPSE_KEY)
    const parsed = raw ? (JSON.parse(raw) as unknown) : []
    return Array.isArray(parsed) ? parsed.filter((item) => typeof item === 'string') : []
  } catch {
    return []
  }
}

const collapsed = ref<string[]>(readCollapsed())

function toggle(id: string) {
  const index = collapsed.value.indexOf(id)
  if (index >= 0) collapsed.value.splice(index, 1)
  else collapsed.value.push(id)
  try {
    localStorage.setItem(COLLAPSE_KEY, JSON.stringify(collapsed.value))
  } catch {
    /* 隐私模式下写不了 localStorage，退化为不记忆 */
  }
}

function isCollapsed(group: Group): boolean {
  // 当前会话所在分组永远展开，避免选中后“看不见自己”。
  if (group.tasks.some((task) => task.id === props.currentId)) return false
  return collapsed.value.includes(group.id)
}

const groups = computed<Group[]>(() => {
  const byId = new Map<string, Group>()
  for (const workspace of props.workspaces) {
    byId.set(workspace.id, {
      id: workspace.id,
      name: workspace.name,
      path: workspace.path,
      exists: workspace.exists,
      legacy: workspace.legacy,
      tasks: [],
    })
  }
  for (const task of props.tasks) {
    let group = byId.get(task.workspaceId)
    if (!group) {
      // 工作区列表还没刷新时，用任务自带的目录先兜住，避免会话凭空消失。
      group = {
        id: task.workspaceId,
        name: task.workspaceId === 'legacy' ? '旧会话' : '未登记的工作区',
        path: task.workDir,
        exists: true,
        legacy: task.workspaceId === 'legacy',
        tasks: [],
      }
      byId.set(task.workspaceId, group)
    }
    group.tasks.push(task)
  }
  return [...byId.values()].filter(
    (group) => group.tasks.length > 0 || !group.legacy,
  )
})

const totalSessions = computed(() => props.tasks.length)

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

    <button class="new-session" type="button" :disabled="creating" @click="emit('openDir')">
      <span class="plus">+</span> 打开目录
    </button>

    <div class="session-head">
      <span>工作区</span>
      <span class="count">{{ totalSessions }}</span>
    </div>

    <div class="session-list" role="list">
      <section v-for="group in groups" :key="group.id" class="ws-group">
        <button
          type="button"
          class="ws-head"
          :title="group.path"
          @click="toggle(group.id)"
        >
          <span class="ws-caret" :class="{ open: !isCollapsed(group) }">▸</span>
          <span class="ws-main">
            <span class="ws-name">
              {{ group.name }}
              <span v-if="!group.exists" class="ws-missing">目录不存在</span>
            </span>
            <span class="ws-path">{{ group.path }}</span>
          </span>
          <span class="ws-count">{{ group.tasks.length }}</span>
        </button>

        <div v-show="!isCollapsed(group)" class="ws-body">
          <button
            v-for="task in group.tasks"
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
            <span class="session-actions">
              <span class="icon-btn" title="重命名" @click.stop="rename(task)">✎</span>
              <span
                class="icon-btn danger"
                title="删除会话（只从列表移除，文件保留）"
                @click.stop="emit('delete', task.id)"
                >✕</span
              >
            </span>
          </button>

          <p v-if="!group.tasks.length" class="ws-empty">
            {{ group.legacy ? '没有历史会话' : '还没有会话' }}
          </p>
          <button
            v-if="!group.legacy && group.exists"
            type="button"
            class="ws-new"
            :disabled="creating"
            @click="emit('create', group.id)"
          >
            {{ creating && creatingIn === group.id ? '创建中…' : '+ 在此目录新建会话' }}
          </button>
        </div>
      </section>

      <p v-if="!loading && !groups.length" class="empty">
        还没有工作区。点上面「打开目录」，选一个项目目录开始。
      </p>
      <p v-if="loading && !groups.length" class="empty">加载中…</p>
    </div>
  </aside>
</template>
