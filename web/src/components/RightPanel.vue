<script setup lang="ts">
import { computed } from 'vue'
import type { FileEntry, Task } from '../api'

const props = defineProps<{
  tab: 'tele' | 'files'
  task: Task | null
  files: FileEntry[]
  selectedPath: string | null
  /** 会话数据目录与代码目录，帮助用户分清“文档在哪、代码在哪”。 */
  workDir?: string
}>()

const emit = defineEmits<{
  tab: [value: 'tele' | 'files']
  openFile: [path: string]
}>()

const groups = computed(() => {
  const map = new Map<string, FileEntry[]>()
  for (const file of props.files) {
    const head = file.path.includes('/') ? file.path.split('/')[0] : '根目录'
    const bucket = map.get(head) ?? []
    bucket.push(file)
    map.set(head, bucket)
  }
  return Array.from(map.entries())
})

function size(value: number): string {
  if (value < 1024) return `${value} B`
  return `${(value / 1024).toFixed(1)} KB`
}

const artifacts = computed(() => {
  const a = props.task?.artifacts
  return [
    { label: 'REQUIREMENT.md', path: a?.requirementDoc ?? null, note: '需求说明' },
    { label: 'ACCEPTANCE.md', path: a?.acceptanceDoc ?? null, note: '验收标准' },
    { label: 'HANDOFF.md', path: a?.handoffDoc ?? null, note: '交接说明' },
    { label: 'REPORT.md', path: a?.devReport ?? null, note: '开发报告' },
    { label: 'DELIVERY.md', path: a?.delivery ?? null, note: '交付摘要' },
  ]
})

const reviews = computed(() => props.task?.artifacts.reviews ?? [])

interface AgentRow {
  key: 'pm' | 'dev'
  name: string
  active: boolean
  note: string
}

const agents = computed<AgentRow[]>(() => {
  const task = props.task
  const actor = task?.actor ?? ''
  const busy = Boolean(task?.busy)
  const pmActive = busy && /pm/i.test(actor)
  const devActive = busy && /dev|开发/i.test(actor)
  return [
    {
      key: 'pm',
      name: 'PM · 需求与复审',
      active: pmActive,
      note: pmActive ? '正在执行' : '空闲 / 可续聊',
    },
    {
      key: 'dev',
      name: '开发 · 实现与返工',
      active: devActive,
      note: devActive ? '正在执行' : task?.devSessionId ? '空闲 / 可续聊' : '未启动',
    },
  ]
})

const phaseRows = computed(() => {
  const task = props.task
  if (!task) return []
  const rows: Array<{ label: string; value: string; tone?: string }> = [
    { label: '当前状态', value: task.statusLabel },
    { label: '当前迭代', value: task.iterationId ?? '—' },
    {
      label: '打回次数',
      value: `${task.rejectCount} / ${task.maxRejectCount}`,
      tone: task.rejectCount > 0 ? 'warn' : undefined,
    },
  ]
  if (task.changePhase) rows.push({ label: '子阶段', value: task.changePhase })
  if (task.pausedFrom) rows.push({ label: '暂停前阶段', value: task.pausedFrom, tone: 'warn' })
  if (task.devSessionId) rows.push({ label: '开发会话', value: task.devSessionId.slice(0, 12) })
  return rows
})
</script>

<template>
  <aside class="right-panel">
    <header class="panel-tabs">
      <button
        type="button"
        :class="{ active: tab === 'tele' }"
        @click="emit('tab', 'tele')"
      >
        遥测
      </button>
      <button type="button" :class="{ active: tab === 'files' }" @click="emit('tab', 'files')">
        文件 <span class="count">{{ files.length }}</span>
      </button>
    </header>

    <section v-show="tab === 'tele'" class="panel-body tele">
      <p v-if="!task" class="empty">选择任务后，这里显示执行者、阶段与硬证据。</p>

      <template v-else>
        <!-- 执行者 -->
        <div class="tele-card">
          <p class="tele-title">
            执行者
            <span class="live" :class="{ on: task.busy }">
              <i></i>{{ task.busy ? 'LIVE' : 'IDLE' }}
            </span>
          </p>
          <div v-for="agent in agents" :key="agent.key" class="agent-row">
            <span class="agent-badge" :class="agent.key">{{ agent.key === 'pm' ? 'PM' : 'DEV' }}</span>
            <div class="agent-main">
              <p class="agent-name">
                {{ agent.name }}
                <span class="agent-st" :class="{ on: agent.active }">{{ agent.note }}</span>
              </p>
            </div>
          </div>
        </div>

        <!-- 阶段进度 -->
        <div class="tele-card">
          <p class="tele-title">阶段进度</p>
          <p v-for="row in phaseRows" :key="row.label" class="kv">
            {{ row.label }}
            <span :class="row.tone">{{ row.value }}</span>
          </p>
          <div class="tele-bar">
            <i
              :style="{
                width: `${Math.min(100, (task.rejectCount / Math.max(1, task.maxRejectCount)) * 100 + 8)}%`,
              }"
            ></i>
          </div>
        </div>

        <!-- 硬证据 -->
        <div class="tele-card">
          <p class="tele-title">硬证据<span class="tele-sub">文件即事实</span></p>
          <button
            v-for="item in artifacts"
            :key="item.label"
            type="button"
            class="gate"
            :class="{ ok: Boolean(item.path), clickable: Boolean(item.path) }"
            :disabled="!item.path"
            :title="item.path ?? '尚未产出'"
            @click="item.path && emit('openFile', item.path)"
          >
            <span class="gate-mark">{{ item.path ? '✓' : '…' }}</span>
            {{ item.label }}
            <span>{{ item.path ? item.note : '未产出' }}</span>
          </button>
          <div v-if="reviews.length" class="gate-group">
            <button
              v-for="(review, index) in reviews"
              :key="review"
              type="button"
              class="gate ok clickable"
              :title="review"
              @click="emit('openFile', review)"
            >
              <span class="gate-mark">✓</span>
              REVIEW-{{ index + 1 }}
              <span>复审报告</span>
            </button>
          </div>
        </div>
      </template>
    </section>

    <section v-show="tab === 'files'" class="panel-body files">
      <p v-if="workDir" class="files-hint" :title="workDir">
        会话数据：<code>.ai-team/task-*</code>；代码在 <span class="mono">{{ workDir }}</span>
      </p>
      <div class="file-list">
        <div v-for="[group, items] in groups" :key="group" class="file-group">
          <p class="group-name">{{ group }}</p>
          <button
            v-for="file in items"
            :key="file.path"
            type="button"
            class="file-item"
            :class="{ active: file.path === selectedPath }"
            :title="file.path"
            @click="emit('openFile', file.path)"
          >
            <span class="file-path">{{ file.path }}</span>
            <span class="file-size">{{ size(file.size) }}</span>
          </button>
        </div>
        <p v-if="!files.length" class="empty">这个任务还没有文件。</p>
      </div>
    </section>
  </aside>
</template>
