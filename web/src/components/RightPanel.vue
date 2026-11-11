<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { api, type CodeFileEntry, type FileEntry, type GitChange, type Task } from '../api'
import FileTree from './FileTree.vue'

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
  /** 用系统默认文件管理器打开产物目录。 */
  openDir: []
  /** 停止某个角色：pm 停这一轮回复，dev 停开发长任务。 */
  stopAgent: [target: 'pm' | 'dev']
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
    // 「项目」页签不随切换重扫：首次进入才加载，之后交给后台定时任务与手动「刷新」。
    if (value === 'code' && !codeLoaded.value) loadCode()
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

/** 项目目录的后台扫描间隔：切页签不扫盘，只有这里到点才更新一次。 */
const CODE_REFRESH_MS = 10 * 60 * 1000
let codeRefreshTimer: number | undefined

// 打开会话就先数一次改动，页签上的角标不用切换过去才准。
// 面板隐藏后再显示会重新挂载，此时如果停在「项目」页签要自己补一次加载。
onMounted(() => {
  loadGit()
  if (props.tab === 'code') loadCode()
  codeRefreshTimer = window.setInterval(() => {
    // 页面在后台时不扫：浏览器本来就会节流定时器，省掉一次目录遍历。
    // 还没加载过（从没打开过「项目」页签）也不用扫，等用户第一次切过去再说。
    if (codeLoaded.value && !document.hidden) loadCode()
  }, CODE_REFRESH_MS)
})

onUnmounted(() => {
  if (codeRefreshTimer) window.clearInterval(codeRefreshTimer)
})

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

/**
 * 台账里存的是绝对路径，但「项目」作用域的预览接口只认项目内的相对路径，
 * 这里统一换算一次。旧会话的台账可能是正反斜杠混用，先归一化再比前缀。
 */
function workRelative(path: string): string {
  const normalized = path.replace(/\\/g, '/')
  const base = (props.workDir ?? '').replace(/\\/g, '/').replace(/\/+$/, '')
  if (base && normalized.toLowerCase().startsWith(base.toLowerCase() + '/')) {
    return normalized.slice(base.length + 1)
  }
  return normalized
}

/**
 * 原型交接包：只有走过原型阶段才有值，所以整组按「存在才显示」渲染，
 * 不像上面五份文档那样常驻并置灰（没有原型的任务不该看到「未产出」）。
 */
const prototypeArtifacts = computed(() => {
  const a = props.task?.artifacts
  const list = [
    { label: '原型入口', full: a?.prototypeEntry ?? null, note: '页面入口' },
    { label: '设计说明', full: a?.designSpec ?? null, note: '规格说明' },
    { label: '设计令牌', full: a?.designTokens ?? null, note: '令牌定义' },
  ]
  return list
    .filter((item): item is { label: string; full: string; note: string } => Boolean(item.full))
    .map((item) => ({ label: item.label, note: item.note, full: item.full, path: workRelative(item.full) }))
})

/** 本轮原型目录（相对项目目录），给「硬证据」里的分组当副标题。 */
const prototypeDir = computed(() => {
  // 新台账直接记了本轮功能目录（`docs/prototype/20261111-首页轮播图`）。
  const stored = props.task?.artifacts.prototypeDir
  if (stored) return stored.replace(/\\/g, '/')
  // 旧台账只有入口文件，从它推目录。
  const entry = props.task?.artifacts.prototypeEntry
  if (!entry) return ''
  const rel = workRelative(entry)
  const cut = rel.lastIndexOf('/')
  return cut > 0 ? rel.slice(0, cut) : rel
})

interface AgentRow {
  key: 'pm' | 'dev'
  name: string
  active: boolean
  note: string
  /** 停止键的提示文案；为空表示当前不可停（按钮不显示）。 */
  stopTitle: string
}

const agents = computed<AgentRow[]>(() => {
  const task = props.task
  const actor = task?.actor ?? ''
  const busy = Boolean(task?.busy)
  // 聊天回复不登记 job、不置 busy，只靠 chatRunning 暴露；不算进去就会出现
  // "聊天里 PM 正在思考、面板却显示空闲"。
  const chatRunning = Boolean(task?.chatRunning)
  // 以 job.agent 为准：只靠 actor 文案会出现"PM 正在写文档、面板却显示空闲"。
  const jobAgent = task?.job?.agent
  const pmActive = (busy && (jobAgent ? jobAgent === 'pm' : /pm/i.test(actor))) || (!busy && chatRunning)
  const devActive = busy && (jobAgent ? jobAgent === 'dev' : /dev|开发/i.test(actor))
  return [
    {
      key: 'pm',
      name: 'PM · 需求与复审',
      active: pmActive,
      note: pmActive ? (chatRunning && !busy ? '正在回复聊天' : '正在执行') : '空闲 / 可续聊',
      // PM 名下的一切都可停：聊天回复、以及写文档/画原型/检查/说明书这类
      // PM 侧长任务（以前是真空，用户只能干等）。两个入口发同一个动作，
      // 后端按当前实际在跑的角色路由停止信号。
      stopTitle: pmActive
        ? (busy ? '停止 PM 正在执行的长任务' : '停止 PM 正在回复的这一轮')
        : '',
    },
    {
      key: 'dev',
      name: '开发 · 实现与返工',
      active: devActive,
      note: devActive ? '正在执行' : task?.devSessionId ? '空闲 / 可续聊' : '未启动',
      stopTitle: devActive ? '停止开发（任务回到空闲，可重新派单）' : '',
    },
  ]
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
            <span class="live" :class="{ on: task.busy || task.chatRunning }">
              <i></i>{{ task.busy || task.chatRunning ? 'LIVE' : 'IDLE' }}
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
            <!-- 停止键挂在谁的名下就停谁：开发跑着时这里出现红色停止方块 -->
            <button
              v-if="agent.stopTitle"
              type="button"
              class="agent-stop"
              :title="agent.stopTitle"
              @click="emit('stopAgent', agent.key)"
            >
              <svg viewBox="0 0 24 24" fill="currentColor" stroke="none">
                <rect x="7" y="7" width="10" height="10" rx="1.5" />
              </svg>
            </button>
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
          <!-- 原型交接包：入口 / 设计说明 / 令牌，点开在弹窗里预览 -->
          <div v-if="prototypeArtifacts.length" class="gate-group">
            <p class="gate-group-title">
              原型交接包
              <span v-if="prototypeDir" class="mono">{{ prototypeDir }}</span>
            </p>
            <button
              v-for="item in prototypeArtifacts"
              :key="item.label"
              type="button"
              class="gate ok clickable"
              :title="item.full"
              @click="emit('openCode', item.path)"
            >
              <span class="gate-mark">✓</span>
              {{ item.label }}
              <span>{{ item.note }}</span>
            </button>
          </div>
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
      <div class="files-head">
        <p v-if="workDir" class="files-hint" :title="workDir">
          本会话的产物：<code>.ai-team/task-*</code>（需求、验收、报告、变更、日志）
        </p>
        <button
          type="button"
          class="link-btn files-dir-btn"
          title="用系统文件管理器打开本会话的产物目录（.ai-team/task-*）"
          @click="emit('openDir')"
        >
          打开目录
        </button>
      </div>
      <div class="file-list">
        <FileTree
          :entries="files"
          :active-path="selectedPath"
          @open="emit('openFile', $event)"
        />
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
          <FileTree
            :entries="codeFiles"
            :active-path="codePath"
            @open="emit('openCode', $event)"
          />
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
