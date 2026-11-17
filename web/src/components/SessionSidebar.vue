<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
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
  removeWorkspace: [id: string]
  openDir: []
  openSettings: []
}>()

interface Group {
  id: string
  name: string
  path: string
  exists: boolean
  /** 是否在注册表里（兜底分组来自尚未登记的任务，不能移除）。 */
  registered: boolean
  tasks: Task[]
  /** 今天是否有过动静，决定是否排在前面。 */
  activeToday: boolean
  /** 是否有会话正在跑（PM 或开发在干活）。 */
  running: boolean
  /** 最后一回来消息的时间（毫秒），没有会话时用打开目录的时间兜底。 */
  lastMessageAt: number
  /** 没有会话时用打开目录的时间兜底判断。 */
  openedAt: string | null
  /** 工作区创建序号（`ws-3` → 3），正在跑的那一档按它排，先建的在前。 */
  seq: number
}

/** 解析后端时间串，兼容 `2026-11-17 10:00:00` 与 ISO 两种写法。 */
function parseTime(value?: string | null): number {
  if (!value) return 0
  const time = Date.parse(value.includes('T') ? value : value.replace(' ', 'T'))
  return Number.isFinite(time) ? time : 0
}

/** 时间是否落在今天。 */
function isToday(value?: string | null): boolean {
  const time = parseTime(value)
  if (!time) return false
  const date = new Date(time)
  const now = new Date()
  return (
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  )
}

/** 工作区的注册序号就是创建顺序；未登记的分组排到最后。 */
function workspaceSeq(id: string): number {
  const matched = /^ws-(\d+)$/.exec(id)
  return matched ? Number(matched[1]) : Number.MAX_SAFE_INTEGER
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

/* ---------- 搜索 ---------- */

const searching = ref(false)
const query = ref('')
const searchInput = ref<HTMLInputElement | null>(null)

function toggleSearch() {
  searching.value = !searching.value
  if (!searching.value) query.value = ''
  else void nextTick(() => searchInput.value?.focus())
}

function closeSearch() {
  searching.value = false
  query.value = ''
}

/* ---------- 分组与过滤 ---------- */

const groups = computed<Group[]>(() => {
  const byId = new Map<string, Group>()
  for (const workspace of props.workspaces) {
    // 旧布局的虚拟工作区不再展示。
    if (workspace.legacy) continue
    byId.set(workspace.id, {
      id: workspace.id,
      name: workspace.name,
      path: workspace.path,
      exists: workspace.exists,
      registered: true,
      tasks: [],
      activeToday: false,
      running: false,
      lastMessageAt: 0,
      openedAt: workspace.lastOpenedAt ?? null,
      seq: workspaceSeq(workspace.id),
    })
  }
  for (const task of props.tasks) {
    if (task.workspaceId === 'legacy') continue
    let group = byId.get(task.workspaceId)
    if (!group) {
      // 工作区列表还没刷新时，用任务自带的目录先兜住，避免会话凭空消失。
      group = {
        id: task.workspaceId,
        name: '未登记的工作区',
        path: task.workDir,
        exists: true,
        registered: false,
        tasks: [],
        activeToday: false,
        running: false,
        lastMessageAt: 0,
        openedAt: null,
        seq: workspaceSeq(task.workspaceId),
      }
      byId.set(task.workspaceId, group)
    }
    group.tasks.push(task)
  }
  for (const group of byId.values()) {
    // 「今天活跃过」只认会话今天有过动静；空工作区才用打开目录的时间兜底。
    group.activeToday = group.tasks.length
      ? group.tasks.some((task) => isToday(task.updatedAt))
      : isToday(group.openedAt)
    // 里面还有 PM / 开发在跑的会话，说明正在干活，优先级更高。
    group.running = group.tasks.some((task) => {
      const tone = statusTone(task)
      return tone === 'pm' || tone === 'dev' || tone === 'busy'
    })
    // 停下来之后才比「谁最后收到消息」；空工作区用打开目录的时间兜底。
    group.lastMessageAt = group.tasks.length
      ? Math.max(...group.tasks.map((task) => parseTime(task.updatedAt)))
      : parseTime(group.openedAt)
  }
  // 正在干活的一档按创建顺序钉住；其余两档都是最后收到消息的排前面。
  return [...byId.values()].sort((a, b) => {
    if (a.running !== b.running) return a.running ? -1 : 1
    if (a.running) return a.seq - b.seq
    if (a.activeToday !== b.activeToday) return a.activeToday ? -1 : 1
    return b.lastMessageAt - a.lastMessageAt
  })
})

const filteredGroups = computed<Group[]>(() => {
  const keyword = query.value.trim().toLowerCase()
  if (!keyword) return groups.value
  return groups.value
    .map((group) => {
      const wsMatch = group.name.toLowerCase().includes(keyword) || group.path.toLowerCase().includes(keyword)
      const tasks = wsMatch
        ? group.tasks
        : group.tasks.filter((task) => task.title.toLowerCase().includes(keyword))
      if (!wsMatch && !tasks.length) return null
      return { ...group, tasks }
    })
    .filter((group): group is Group => Boolean(group))
})

function expanded(group: Group): boolean {
  // 搜索时自动展开有匹配的分组；平时尊重用户折叠记录。
  if (searching.value && query.value.trim()) return true
  return !collapsed.value.includes(group.id)
}

function isCurrentGroup(group: Group): boolean {
  return group.tasks.some((task) => task.id === props.currentId)
}

/* ---------- 相对时间 ---------- */

function relTime(value: string): string {
  const time = Date.parse(value.includes('T') ? value : value.replace(' ', 'T'))
  if (!Number.isFinite(time)) return value.slice(5, 10)
  const diff = Date.now() - time
  const minute = 60_000
  const hour = 60 * minute
  const day = 24 * hour
  if (diff < minute) return '刚刚'
  if (diff < hour) return `${Math.floor(diff / minute)} 分钟`
  if (diff < day) return `${Math.floor(diff / hour)} 小时`
  if (diff < 30 * day) return `${Math.floor(diff / day)} 天`
  return `${Math.floor(diff / (30 * day))} 个月`
}

/**
 * 圆点色调：谁在干活就亮谁的颜色（PM 紫、开发绿）。
 *
 * 「忙」不只等于长任务：PM 在后台回复聊天（`chatRunning`）和手动压缩会话
 * 期间也没有 job，但确实有进程在为这个会话跑，圆点必须亮起来。
 * `busy` 但没有 job 是阶段切换的一瞬间，保守用绿色表示「有进程在跑」。
 */
function statusTone(task: Task): string {
  const agent = task.job?.agent
  if (task.chatRunning || task.compactingPm || (task.busy && agent === 'pm')) return 'pm'
  if (task.compactingDev || (task.busy && agent === 'dev')) return 'dev'
  if (task.busy) return 'busy'
  if (task.status === 'delivered') return 'done'
  return 'idle'
}

/* ---------- 深色悬浮提示 ---------- */

const tip = ref<{ show: boolean; x: number; y: number; title: string; lines: string[] }>({
  show: false,
  x: 0,
  y: 0,
  title: '',
  lines: [],
})

function placeTip(event: MouseEvent, title: string, lines: string[]) {
  // 提示框显示在行的正下方，避免盖住行右侧的悬停按钮。
  const el = event.currentTarget as HTMLElement | null
  const rect = el?.getBoundingClientRect()
  if (!rect) {
    tip.value = { show: false, x: 0, y: 0, title: '', lines: [] }
    return
  }
  const width = Math.max(rect.width, 220)
  const x = Math.max(8, Math.min(rect.left, window.innerWidth - width - 12))
  const estimatedHeight = 36 + lines.length * 17
  let y = rect.bottom + 6
  if (y + estimatedHeight > window.innerHeight - 8) y = rect.top - estimatedHeight - 6
  tip.value = { show: true, x, y, title, lines }
}

function showWorkspaceTip(event: MouseEvent, group: Group) {
  placeTip(event, group.name, [group.path, `会话 ${group.tasks.length}`])
}

function showSessionTip(event: MouseEvent, task: Task) {
  placeTip(event, task.title, [task.statusLabel, `更新于 ${task.updatedAt.slice(0, 16).replace('T', ' ')}`])
}

function hideTip() {
  tip.value.show = false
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
      <span class="brand-mark">
        <svg viewBox="0 0 24 24" class="i"><path d="M4 7l8-4 8 4v10l-8 4-8-4z" /><path d="M12 3v18M4 7l8 4 8-4" /></svg>
      </span>
      <h1>AI Team</h1>
      <span class="brand-badge">调度台</span>
    </div>

    <button class="primary-action" type="button" :disabled="creating" @click="emit('openDir')">
      <svg viewBox="0 0 24 24" class="i"><circle cx="12" cy="12" r="9" /><path d="M12 8.5v7M8.5 12h7" /></svg>
      打开目录
    </button>

    <div class="section-head">
      <span>工作区</span>
      <span class="sp"></span>
      <button
        type="button"
        class="tool-btn"
        :class="{ on: searching }"
        title="搜索工作区或会话"
        @click="toggleSearch"
      >
        <svg viewBox="0 0 24 24" class="i"><circle cx="11" cy="11" r="6.5" /><path d="M16 16l4.5 4.5" /></svg>
      </button>
      <button type="button" class="tool-btn" title="打开一个项目目录" @click="emit('openDir')">
        <svg viewBox="0 0 24 24" class="i"><path d="M12 5v14M5 12h14" /></svg>
      </button>
    </div>

    <div v-if="searching" class="search-row">
      <input
        ref="searchInput"
        v-model="query"
        type="text"
        class="search-input"
        placeholder="搜索工作区或会话…"
        @keydown.esc="closeSearch"
      />
    </div>

    <div class="nav-list" @scroll="hideTip">
      <section v-for="group in filteredGroups" :key="group.id" class="ws-node">
        <button
          type="button"
          class="ws-row"
          :class="{ active: isCurrentGroup(group) && !expanded(group) }"
          :title="group.path"
          @click="toggle(group.id)"
          @mouseenter="showWorkspaceTip($event, group)"
          @mouseleave="hideTip"
        >
          <svg viewBox="0 0 24 24" class="i ws-caret" :class="{ open: expanded(group) }"><path d="M9 6l6 6-6 6" /></svg>
          <svg viewBox="0 0 24 24" class="i ws-folder"><path d="M3 8a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>
          <span class="ws-name">{{ group.name }}</span>
          <span v-if="!group.exists" class="ws-missing">目录不存在</span>
          <span v-else class="ws-count-badge">{{ group.tasks.length }}</span>
          <span class="ws-actions" :class="{ pending: creating && creatingIn === group.id }">
            <span
              v-if="group.exists && group.registered"
              class="icon-btn"
              :title="creating && creatingIn === group.id ? '创建中…' : '在此目录新建会话'"
              @click.stop="emit('create', group.id)"
            >
              <svg viewBox="0 0 24 24" class="i"><circle cx="12" cy="12" r="9" /><path d="M12 8.5v7M8.5 12h7" /></svg>
            </span>
            <span
              v-if="group.registered"
              class="icon-btn danger"
              title="移除工作区（只删记录，文件与历史会话都保留）"
              @click.stop="emit('removeWorkspace', group.id)"
            >
              <svg viewBox="0 0 24 24" class="i"><path d="M6 6l12 12M18 6L6 18" /></svg>
            </span>
          </span>
        </button>

        <div v-show="expanded(group)" class="ws-children">
          <button
            v-for="task in group.tasks"
            :key="task.id"
            type="button"
            class="sess-row"
            :class="{ active: task.id === currentId }"
            @click="emit('select', task.id)"
            @mouseenter="showSessionTip($event, task)"
            @mouseleave="hideTip"
          >
            <span class="dot" :class="statusTone(task)"></span>
            <span class="sess-title" :title="task.title">{{ task.title }}</span>
            <span class="sess-time">{{ relTime(task.updatedAt) }}</span>
            <span class="sess-actions">
              <span class="icon-btn" title="重命名" @click.stop="rename(task)">
                <svg viewBox="0 0 24 24" class="i"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" /><path d="M14 3v5h5M9 13h6M9 17h4" /></svg>
              </span>
              <span
                class="icon-btn danger"
                title="删除会话（只从列表移除，文件保留）"
                @click.stop="emit('delete', task.id)"
              >
                <svg viewBox="0 0 24 24" class="i"><path d="M6 6l12 12M18 6L6 18" /></svg>
              </span>
            </span>
          </button>

          <p v-if="!group.tasks.length" class="ws-empty">
            还没有会话，悬停工作区行点 ⊕ 新建
          </p>
        </div>
      </section>

      <p v-if="!loading && !filteredGroups.length" class="empty">
        {{ query ? '没有匹配的工作区或会话' : '还没有工作区。点上面「打开目录」，选一个项目目录开始。' }}
      </p>
      <p v-if="loading && !groups.length" class="empty">加载中…</p>
    </div>

    <div class="sidebar-foot">
      <button type="button" class="foot-btn" @click="emit('openSettings')">
        <svg viewBox="0 0 24 24" class="i"><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.6 1.7 1.7 0 0 0-1.9.4l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1A1.7 1.7 0 0 0 4.7 8a1.7 1.7 0 0 0-.4-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" /></svg>
        设置
      </button>
    </div>

    <div
      v-if="tip.show"
      class="tip"
      :style="{ left: `${tip.x}px`, top: `${tip.y}px` }"
    >
      <b>{{ tip.title }}</b>
      <span v-for="(line, index) in tip.lines" :key="index">{{ line }}</span>
    </div>
  </aside>
</template>
