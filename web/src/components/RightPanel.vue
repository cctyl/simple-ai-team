<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { api, type CodeFileEntry, type FileEntry, type GitChange, type Task } from '../api'
import FileIcon from './FileIcon.vue'

type PanelTab = 'tele' | 'files' | 'code' | 'diff'

const props = defineProps<{
  tab: PanelTab
  task: Task | null
  files: FileEntry[]
  selectedPath: string | null
  /** 当前弹窗里正在看的改动文件，用于列表高亮。 */
  diffPath?: string | null
  /** 当前弹窗里正在看的项目目录文件，用于列表高亮。 */
  codePath?: string | null
  /** 会话数据目录与代码目录，帮助用户分清“文档在哪、代码在哪”。 */
  workDir?: string
}>()

const emit = defineEmits<{
  tab: [value: PanelTab]
  openFile: [path: string]
  openCode: [path: string]
  openDiff: [path: string]
}>()

/* ---- 目录 tab：项目目录里的文件（二进制不给预览） ---- */

const codeFiles = ref<CodeFileEntry[]>([])
const codeWorkDir = ref('')
const codeExists = ref(true)
const codeLoading = ref(false)
const codeLoaded = ref(false)
const codeError = ref('')

async function loadCode() {
  if (!props.task?.id || codeLoading.value) return
  codeLoading.value = true
  codeError.value = ''
  try {
    const res = await api.codeFiles(props.task.id)
    codeWorkDir.value = res.workDir
    codeExists.value = res.exists
    codeFiles.value = res.files
    codeLoaded.value = true
  } catch (err) {
    codeError.value = err instanceof Error ? err.message : '读取项目目录失败'
  } finally {
    codeLoading.value = false
  }
}

const codeGroups = computed(() => {
  const map = new Map<string, CodeFileEntry[]>()
  for (const file of codeFiles.value) {
    const head = file.path.includes('/') ? file.path.split('/')[0] : '根目录'
    const bucket = map.get(head) ?? []
    bucket.push(file)
    map.set(head, bucket)
  }
  return Array.from(map.entries())
})

/* ---- 改动 tab：项目目录的 git 状态（只读）；diff 在弹窗里看 ---- */

const gitFiles = ref<GitChange[]>([])
const gitRepo = ref(true)
const gitRepoRoot = ref<string | null>(null)
const gitLoading = ref(false)
const gitError = ref('')

async function loadGit() {
  if (!props.task?.id || gitLoading.value) return
  gitLoading.value = true
  gitError.value = ''
  try {
    const res = await api.gitChanges(props.task.id)
    gitRepo.value = res.isRepo
    gitRepoRoot.value = res.repoRoot
    gitFiles.value = res.files
  } catch (err) {
    gitError.value = err instanceof Error ? err.message : '读取改动失败'
  } finally {
    gitLoading.value = false
  }
}

watch(
  () => props.tab,
  (value) => {
    if (value === 'diff') loadGit()
    // 每次切到「项目」都重扫一遍：目录里的文件随时会被 agent 或编辑器改动。
    if (value === 'code') loadCode()
  },
)

watch(
  () => props.task?.id,
  () => {
    gitFiles.value = []
    gitError.value = ''
    codeFiles.value = []
    codeLoaded.value = false
    codeError.value = ''
    if (props.tab === 'code') loadCode()
    loadGit()
  },
)

// 打开会话就先数一次改动，页签上的角标不用切换过去才准。
onMounted(loadGit)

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
      <button
        type="button"
        :class="{ active: tab === 'files' }"
        title="会话产物：需求、验收、报告、变更记录、日志（.ai-team/task-*）"
        @click="emit('tab', 'files')"
      >
        产物 <span class="count">{{ files.length }}</span>
      </button>
      <button
        type="button"
        :class="{ active: tab === 'code' }"
        title="项目目录里的源码文件（可预览文本，二进制置灰）"
        @click="emit('tab', 'code')"
      >
        项目 <span v-if="codeLoaded" class="count">{{ codeFiles.length }}</span>
      </button>
      <button type="button" :class="{ active: tab === 'diff' }" @click="emit('tab', 'diff')">
        改动 <span class="count">{{ gitFiles.length }}</span>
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
        本会话的产物：<code>.ai-team/task-*</code>（需求、验收、报告、变更、日志）
      </p>
      <div class="file-list">
        <div v-for="[group, items] in groups" :key="group" class="file-group">
          <p class="group-name"><FileIcon path="." folder />{{ group }}</p>
          <button
            v-for="file in items"
            :key="file.path"
            type="button"
            class="file-item"
            :class="{ active: file.path === selectedPath }"
            :title="file.path"
            @click="emit('openFile', file.path)"
          >
            <FileIcon :path="file.path" />
            <span class="file-path">{{ file.path }}</span>
            <span class="file-size">{{ size(file.size) }}</span>
          </button>
        </div>
        <p v-if="!files.length" class="empty">本会话还没有产物。</p>
      </div>
    </section>

    <section v-show="tab === 'code'" class="panel-body files">
      <p v-if="codeWorkDir" class="files-hint" :title="codeWorkDir">
        项目目录：<span class="mono">{{ codeWorkDir }}</span>
      </p>
      <div class="git-head">
        <span class="git-count">
          {{ codeLoading ? '读取中…' : `${codeFiles.length} 个文件` }}
        </span>
        <button type="button" class="link-btn" :disabled="codeLoading" @click="loadCode">
          {{ codeLoading ? '刷新中…' : '刷新' }}
        </button>
      </div>
      <div class="file-list">
        <p v-if="codeError" class="empty">{{ codeError }}</p>
        <p v-else-if="!codeExists" class="empty">项目目录不存在，无法浏览。</p>
        <p v-else-if="codeLoading && !codeFiles.length" class="empty">读取中…</p>
        <template v-else>
          <div v-for="[group, items] in codeGroups" :key="group" class="file-group">
            <p class="group-name"><FileIcon path="." folder />{{ group }}</p>
            <button
              v-for="file in items"
              :key="file.path"
              type="button"
              class="file-item"
              :class="{ active: file.path === codePath, disabled: file.binary }"
              :disabled="file.binary"
              :title="
                file.image
                  ? `${file.path}（图片预览）`
                  : file.binary
                    ? `${file.path}（二进制文件，不支持预览）`
                    : file.path
              "
              @click="emit('openCode', file.path)"
            >
              <FileIcon :path="file.path" />
              <span class="file-path">{{ file.path }}</span>
              <span class="file-size">{{ file.binary ? '二进制' : size(file.size) }}</span>
            </button>
          </div>
          <p v-if="!codeFiles.length" class="empty">项目目录里没有可浏览的文件。</p>
        </template>
      </div>
    </section>

    <section v-show="tab === 'diff'" class="panel-body git">
      <p v-if="workDir" class="files-hint" :title="workDir">
        项目目录：<span class="mono">{{ workDir }}</span>（只读对比，不会提交）
      </p>

      <p v-if="gitRepo && gitRepoRoot && gitRepoRoot !== workDir" class="git-sub">
        项目目录是仓库 <span class="mono">{{ gitRepoRoot }}</span> 的子目录，这里只列出它下面的改动。
      </p>

      <div class="git-head">
        <span class="git-count">
          {{ gitLoading && !gitFiles.length ? '读取中…' : `${gitFiles.length} 个改动` }}
        </span>
        <button type="button" class="link-btn" :disabled="gitLoading" @click="loadGit">
          {{ gitLoading ? '刷新中…' : '刷新' }}
        </button>
      </div>

      <p v-if="gitError" class="empty">{{ gitError }}</p>
      <p v-else-if="!gitRepo" class="empty">这个目录不是 git 仓库，改动对比不可用。</p>
      <template v-else>
        <div class="git-list">
          <button
            v-for="file in gitFiles"
            :key="file.path"
            type="button"
            class="git-item"
            :class="{ active: file.path === diffPath }"
            :title="`查看 ${file.path} 的改动`"
            @click="emit('openDiff', file.path)"
          >
            <span class="git-badge" :class="{ add: file.untracked || file.status.includes('A') }">
              {{ file.label }}
            </span>
            <span class="git-path">{{ file.path }}</span>
          </button>
          <p v-if="!gitFiles.length && !gitLoading" class="empty">
            工作区很干净，没有未提交的改动。
          </p>
        </div>
        <p class="git-tip">点任意文件，在弹出的窗口里看逐行对比。</p>
      </template>
    </section>
  </aside>
</template>
