<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  api,
  type CodeFileEntry,
  type FileEntry,
  type GitBranchInfo,
  type GitBranches,
  type GitChange,
  type GitCommits,
  type ProcessInfo,
  type Task,
} from '../api'
import FileTree from './FileTree.vue'
import SkillManager from './SkillManager.vue'

type PanelTab = 'tele' | 'files' | 'code' | 'diff' | 'skills'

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
  /** 当前项目名：项目技能属于具体项目，管理入口要带上名字。 */
  workspaceName?: string | null
}>()

const emit = defineEmits<{
  tab: [value: PanelTab]
  openFile: [path: string]
  openCode: [path: string]
  openDiff: [path: string]
  /** 用系统默认文件管理器打开产物目录。 */
  openDir: []
  /** 停止某个角色：pm 停这一轮回复，dev 停开发长任务。 */
  stopAgent: [target: 'pm' | 'dev' | 'test']
  /** 用户手动结束执行清单（清单作废，已完成的记录保留）。 */
  stopPlan: []
  /** 全局技能只能去设置页改：技能页里的「去设置管理」走这里。 */
  openSettings: []
  /** 打开对应角色的会话窗口（中栏角色标签页）。 */
  openRole: [role: 'pm' | 'dev' | 'test']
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

/* ---- 改动 tab：项目目录的 git 状态；diff 在弹窗里看 ---- */

const gitFiles = ref<GitChange[]>([])
const gitRepo = ref(true)
const gitRepoRoot = ref<string | null>(null)
const gitLoading = ref(false)
const gitError = ref('')

/* ---- 分支卡：分支列表 + 提交预览（只读，不切换）+ 受限推送 ---- */

const branchInfo = ref<GitBranches | null>(null)
/** 正在预览的分支短名；空串表示 HEAD 当前位置。 */
const viewingBranch = ref('')
const branchPop = ref(false)
/** 「最近提交」默认折叠：改动列表才是这个页签的主角。 */
const commitsOpen = ref(false)
const branchCommits = ref<GitCommits | null>(null)
const commitsLoading = ref(false)
const commitsError = ref('')
const pushOpen = ref(false)
const pushing = ref(false)
const pushError = ref('')
const pushDone = ref('')

const currentBranch = computed(() => branchInfo.value?.current ?? '')
/** 预览的分支不是 HEAD 所在分支时，进入「预览模式」。 */
const isPreview = computed(
  () => Boolean(viewingBranch.value) && viewingBranch.value !== currentBranch.value,
)
const canPush = computed(
  () =>
    !isPreview.value &&
    Boolean(branchCommits.value?.isCurrent) &&
    (branchCommits.value?.ahead ?? 0) > 0,
)
const localBranches = computed<GitBranchInfo[]>(
  () => branchInfo.value?.branches.filter((b) => !b.isRemote) ?? [],
)
const remoteBranches = computed<GitBranchInfo[]>(
  () => branchInfo.value?.branches.filter((b) => b.isRemote) ?? [],
)

/** 差异条文案：当前分支比上游，其他分支比当前 HEAD。 */
const diffChips = computed(() => {
  const data = branchCommits.value
  if (!data) return []
  const chips: Array<{ cls: string; text: string }> = []
  if (!data.isCurrent) {
    if (data.ahead) chips.push({ cls: 'ab-ahead', text: `↑ ${data.ahead} 比当前分支多` })
    if (data.behind) chips.push({ cls: 'ab-behind', text: `↓ ${data.behind} 当前分支多` })
    if (!data.ahead && !data.behind) chips.push({ cls: 'ab-even', text: '与当前分支一致' })
  } else if (data.hasUpstream) {
    if (data.ahead) chips.push({ cls: 'ab-ahead', text: `↑ ${data.ahead} 本地领先` })
    if (data.behind) chips.push({ cls: 'ab-behind', text: `↓ ${data.behind} 远程领先` })
    if (!data.ahead && !data.behind) chips.push({ cls: 'ab-even', text: '与远程同步' })
  }
  return chips
})

const diffNote = computed(() => {
  const data = branchCommits.value
  if (isPreview.value) return '预览模式：只看该分支的提交记录，工作区文件没有变。'
  if (!data) return ''
  if (!data.isCurrent) return ''
  if (!data.hasUpstream) return '⚠ 该分支没有设置推送目标，需先在终端里 git push -u 一次'
  if (data.ahead && data.behind) return '⚠ 本地和远程都有新提交，建议先 pull --rebase 再推送'
  if (data.ahead) return '↑ 有未推送的提交，点「推送」同步到远程'
  if (data.behind) return '↓ 远程有新提交，建议先 pull 再继续开发'
  return '✓ 本地与远程同步，无需处理'
})

function pushLabel(): string {
  const ahead = branchCommits.value?.ahead ?? 0
  return ahead > 0 ? `推送 ↑${ahead}` : '已推送'
}

async function loadBranches() {
  if (!props.task?.id) return
  try {
    const res = await api.gitBranches(props.task.id)
    branchInfo.value = res.isRepo ? res : null
    if (res.isRepo && !viewingBranch.value) viewingBranch.value = res.current ?? ''
  } catch {
    branchInfo.value = null
  }
}

async function loadViewingCommits() {
  if (!props.task?.id || !branchInfo.value) return
  commitsLoading.value = true
  commitsError.value = ''
  try {
    branchCommits.value = await api.gitBranchCommits(props.task.id, viewingBranch.value)
  } catch (err) {
    commitsError.value = err instanceof Error ? err.message : '读取提交失败'
    branchCommits.value = null
  } finally {
    commitsLoading.value = false
  }
}

/** 预览某个分支的提交；回到空串就是回到当前分支。 */
function pickBranch(name: string) {
  viewingBranch.value = name
  branchPop.value = false
  void loadViewingCommits()
}

/** 重新检查分支与远程的差距（只读刷新，不影响工作区）。 */
async function syncBranch() {
  await Promise.allSettled([loadBranches(), loadViewingCommits()])
}

async function confirmPush() {
  if (!props.task?.id || pushing.value) return
  pushing.value = true
  pushError.value = ''
  try {
    const res = await api.gitPush(props.task.id)
    pushOpen.value = false
    pushDone.value = `已推送 ${res.pushed} 个提交到 ${res.remote}/${res.upstreamBranch}`
    setTimeout(() => {
      pushDone.value = ''
    }, 6000)
    await syncBranch()
  } catch (err) {
    pushError.value = err instanceof Error ? err.message : '推送失败'
  } finally {
    pushing.value = false
  }
}

/** UNIX 秒 → 「3小时前」这类相对时间。 */
function timeLabel(seconds: number): string {
  if (!seconds) return ''
  const diff = Date.now() / 1000 - seconds
  if (diff < 60) return '刚刚'
  if (diff < 3600) return `${Math.floor(diff / 60)}分钟前`
  if (diff < 86400) return `${Math.floor(diff / 3600)}小时前`
  if (diff < 30 * 86400) return `${Math.floor(diff / 86400)}天前`
  return new Date(seconds * 1000).toLocaleDateString()
}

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
  // 分支信息独立加载：失败不影响改动列表。
  void loadBranches().then(loadViewingCommits)
}

watch(
  () => props.tab,
  (value) => {
    if (value === 'diff') loadGit()
    // 遥测页签每次切回来都重拉：期间进程可能起来/退出了。
    if (value === 'tele') loadProcesses()
    // 「项目」页签不随切换重扫：首次进入才加载，之后交给后台定时任务与手动「刷新」。
    if (value === 'code' && !codeLoaded.value) loadCode()
  },
)

watch(
  () => props.task?.id,
  () => {
    gitFiles.value = []
    gitError.value = ''
    branchInfo.value = null
    viewingBranch.value = ''
    branchCommits.value = null
    branchPop.value = false
    commitsOpen.value = false
    pushOpen.value = false
    codeFiles.value = []
    codeLoaded.value = false
    codeError.value = ''
    processes.value = []
    procsError.value = ''
    stoppingProc.value = ''
    if (props.tab === 'code') loadCode()
    if (props.tab === 'tele') loadProcesses()
    loadGit()
  },
)

/** 项目目录的后台扫描间隔：切页签不扫盘，只有这里到点才更新一次。 */
const CODE_REFRESH_MS = 10 * 60 * 1000
let codeRefreshTimer: number | undefined

/** 托管进程的状态会自己变（起来、退出、被别的会话停掉），停在遥测页签时轮询。 */
const PROC_REFRESH_MS = 4000
let procTimer: number | undefined

// 打开会话就先数一次改动，页签上的角标不用切换过去才准。
// 面板隐藏后再显示会重新挂载，此时如果停在「项目」页签要自己补一次加载。
onMounted(() => {
  loadGit()
  if (props.tab === 'code') loadCode()
  if (props.tab === 'tele') loadProcesses()
  codeRefreshTimer = window.setInterval(() => {
    // 页面在后台时不扫：浏览器本来就会节流定时器，省掉一次目录遍历。
    // 还没加载过（从没打开过「项目」页签）也不用扫，等用户第一次切过去再说。
    if (codeLoaded.value && !document.hidden) loadCode()
  }, CODE_REFRESH_MS)
  procTimer = window.setInterval(() => {
    // 只在遥测页签可见时轮询：读一份小台账 + 逐个探活，代价很低但没必要后台跑。
    if (props.tab === 'tele' && props.task?.id && !document.hidden) loadProcesses()
  }, PROC_REFRESH_MS)
})

onUnmounted(() => {
  if (codeRefreshTimer) window.clearInterval(codeRefreshTimer)
  if (procTimer) window.clearInterval(procTimer)
})

/* ---- 遥测卡片：托管进程（本工作区交给框架跑的长跑进程，同工作区共享） ---- */

const processes = ref<ProcessInfo[]>([])
const procsLoading = ref(false)
const procsError = ref('')
/** 正在停止的进程名：按钮期间禁用，避免连点。 */
const stoppingProc = ref('')

/** 存活时长：几秒 / 几分钟 / 几小时，面板上一眼能判断新鲜度。 */
function aliveLabel(seconds: number): string {
  if (seconds < 60) return `${seconds} 秒`
  if (seconds < 3600) return `${Math.floor(seconds / 60)} 分钟`
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} 小时`
  return `${Math.floor(seconds / 86400)} 天`
}

interface ProcessRow {
  name: string
  running: boolean
  cmd: string
  cwd: string
  pid: number
  port: number | null
  statusLabel: string
}

/** 列表视图模型：把「运行中/存活时长/退出码」拼成一句话，模板只负责渲染。 */
const processRows = computed<ProcessRow[]>(() =>
  processes.value.map((proc) => ({
    name: proc.name,
    running: proc.running,
    cmd: proc.command,
    cwd: proc.cwd,
    pid: proc.pid,
    port: proc.port ?? null,
    statusLabel: proc.running
      ? `运行 ${aliveLabel(proc.aliveSeconds)}`
      : proc.exitCode === null || proc.exitCode === undefined
        ? '已退出'
        : `已退出（码 ${proc.exitCode}）`,
  })),
)

async function loadProcesses() {
  const id = props.task?.id
  if (!id || procsLoading.value) return
  procsLoading.value = true
  procsError.value = ''
  try {
    const res = await api.processes(id)
    // 切会话时旧请求可能后到：只认当前会话的结果，防串台。
    if (props.task?.id !== id) return
    processes.value = res.processes
  } catch (err) {
    if (props.task?.id !== id) return
    procsError.value = err instanceof Error ? err.message : '读取托管进程失败'
  } finally {
    procsLoading.value = false
  }
}

async function stopProcess(name: string) {
  const id = props.task?.id
  if (!id || stoppingProc.value) return
  stoppingProc.value = name
  procsError.value = ''
  try {
    await api.stopProcess(id, name)
    if (props.task?.id === id) await loadProcesses()
  } catch (err) {
    procsError.value = err instanceof Error ? err.message : '停止进程失败'
  } finally {
    stoppingProc.value = ''
  }
}

/** 点工作目录：交给后端用资源管理器打开（只允许项目目录内的路径）。 */
async function openProcessDir(path: string) {
  const id = props.task?.id
  if (!id) return
  try {
    await api.openProcessDir(id, path)
  } catch (err) {
    procsError.value = err instanceof Error ? err.message : '打开目录失败'
  }
}

const artifacts = computed(() => {
  const a = props.task?.artifacts
  return [
    { label: 'REQUIREMENT.md', path: a?.requirementDoc ?? null, note: '需求说明' },
    { label: 'ACCEPTANCE.md', path: a?.acceptanceDoc ?? null, note: '验收标准' },
    { label: 'HANDOFF.md', path: a?.handoffDoc ?? null, note: '交接说明' },
    { label: 'TESTS.md', path: a?.testsDoc ?? null, note: '测试用例' },
    { label: 'DELIVERY.md', path: a?.delivery ?? null, note: '交付摘要' },
  ]
})

/** 开发报告、复审报告与测试报告混排的一项：同一轮里开发报告 → 复审 → 测试。 */
type ReportItem = {
  key: string
  label: string
  path: string
  round: number
  kind: 'report' | 'review' | 'test'
}

function fileNameOf(path: string): string {
  return path.replace(/\\/g, '/').split('/').pop() ?? path
}

const reportItems = computed<ReportItem[]>(() => {
  const items: ReportItem[] = []
  // 每轮一份 REPORT-<n>.md，产物列表里能筛出全部历史轮次。
  for (const entry of props.files) {
    const matched = /^report\/REPORT-(\d+)\.md$/.exec(entry.path)
    if (!matched) continue
    items.push({
      key: entry.path,
      label: fileNameOf(entry.path),
      path: entry.path,
      round: Number(matched[1]),
      kind: 'report',
    })
  }
  // 测试报告也是每轮一份 TEST-<n>.md；和开发/复审报告一起按轮次排。
  for (const entry of props.files) {
    const matched = /^report\/TEST-(\d+)\.md$/.exec(entry.path)
    if (!matched) continue
    items.push({
      key: entry.path,
      label: fileNameOf(entry.path),
      path: entry.path,
      round: Number(matched[1]),
      kind: 'test',
    })
  }
  // 旧会话只有单份 REPORT.md，不上产物列表，用台账里的路径兜底。
  const legacy = props.task?.artifacts.devReport ?? null
  if (legacy && !items.some((item) => fileNameOf(item.path) === fileNameOf(legacy))) {
    items.push({
      key: legacy,
      label: fileNameOf(legacy),
      path: legacy,
      round: Number.POSITIVE_INFINITY,
      kind: 'report',
    })
  }
  const reviews = props.task?.artifacts.reviews ?? []
  const seenReviews = new Set<string>()
  reviews.forEach((path, index) => {
    // 同一份检查报告可能被覆盖后重复登记（编号重置时会出现），只留一条。
    if (seenReviews.has(path)) return
    seenReviews.add(path)
    const name = fileNameOf(path)
    const matched = /^REVIEW-(\d+)\.md$/.exec(name)
    items.push({
      key: path,
      label: name,
      path,
      // 没有编号的旧报告按数组顺序兜底，越靠后越新。
      round: matched ? Number(matched[1]) : index + 1,
      kind: 'review',
    })
  })
  // 编号大的在前；同一轮里开发报告 → 复审 → 测试。
  const rank: Record<ReportItem['kind'], number> = { report: 0, review: 1, test: 2 }
  return items.sort((a, b) => b.round - a.round || rank[a.kind] - rank[b.kind])
})

/** 默认只露最新的一份开发报告和一份复审报告，其余折叠。 */
const showAllReports = ref(false)
const latestReportKey = computed(
  () => reportItems.value.find((item) => item.kind === 'report')?.key,
)
const latestReviewKey = computed(
  () => reportItems.value.find((item) => item.kind === 'review')?.key,
)
const latestTestKey = computed(
  () => reportItems.value.find((item) => item.kind === 'test')?.key,
)
const visibleReports = computed(() => {
  if (showAllReports.value) return reportItems.value
  return reportItems.value.filter(
    (item) =>
      item.key === latestReportKey.value ||
      item.key === latestReviewKey.value ||
      item.key === latestTestKey.value,
  )
})
const foldedReportCount = computed(() => reportItems.value.length - visibleReports.value.length)

// 换会话时收起：新会话的历史轮次不该沿用上一个会话的展开状态。
watch(
  () => props.task?.id,
  () => {
    showAllReports.value = false
  },
)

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
  key: 'pm' | 'dev' | 'test'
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
  const testActive = busy && (jobAgent ? jobAgent === 'test' : /test|测试/i.test(actor))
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
    {
      key: 'test',
      name: '测试 · 按用例验收',
      active: testActive,
      note: testActive
        ? '正在执行'
        : task?.testSessionId
          ? '空闲 / 可续聊'
          : '未启动',
      stopTitle: testActive ? '停止测试（任务回到空闲，可重新派单）' : '',
    },
  ]
})

/* ---- 遥测里的执行清单：执行者下方、托管进程上方 ---- */

const plan = computed(() => props.task?.plan ?? null)

const planSteps = computed(() => plan.value?.steps ?? [])

const planStatus = computed(() => plan.value?.status ?? 'active')

const planIsActive = computed(() => plan.value?.status === 'active')

const planProgress = computed(() => {
  const done = planSteps.value.filter((step) => step.status === 'done').length
  return { done, total: planSteps.value.length, remaining: planSteps.value.length - done }
})

/** 当前步：正在进行的优先，否则第一个没完成的；全部完成时为 null。 */
const planCurrent = computed(
  () =>
    planSteps.value.find((step) => step.status === 'doing') ??
    planSteps.value.find((step) => step.status !== 'done') ??
    null,
)

const PLAN_STATUS_TEXT: Record<'active' | 'completed' | 'abandoned', string> = {
  active: '进行中',
  completed: '已完成',
  abandoned: '已结束（手动）',
}

const STEP_STATUS_TEXT: Record<'pending' | 'doing' | 'done' | 'blocked', string> = {
  pending: '待做',
  doing: '进行中',
  done: '已完成',
  blocked: '卡住',
}

function stepMark(status: 'pending' | 'doing' | 'done' | 'blocked', id: number): string {
  if (status === 'done') return '✓'
  if (status === 'blocked') return '!'
  if (status === 'doing') return '▶'
  return String(id)
}

const planPercent = computed(() =>
  planProgress.value.total ? (planProgress.value.done / planProgress.value.total) * 100 : 0,
)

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
      <button
        type="button"
        :class="{ active: tab === 'skills' }"
        title="本项目的技能：导入、分配给 PM / 开发 / 测试、删除"
        @click="emit('tab', 'skills')"
      >
        技能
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
          <div
            v-for="agent in agents"
            :key="agent.key"
            class="agent-row clickable"
            :title="`打开 ${agent.name} 的会话窗口`"
            @click="emit('openRole', agent.key)"
          >
            <span class="agent-badge" :class="agent.key">{{ agent.key.toUpperCase() }}</span>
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
              @click.stop="emit('stopAgent', agent.key)"
            >
              <svg viewBox="0 0 24 24" fill="currentColor" stroke="none">
                <rect x="7" y="7" width="10" height="10" rx="1.5" />
              </svg>
            </button>
          </div>
        </div>

        <!-- 执行清单：位置固定在执行者下方、托管进程上方；没有清单时整块不显示 -->
        <div v-if="plan" class="tele-card plan-card">
          <div class="plan-head">
            <div>
              <p class="tele-title">执行清单</p>
              <p class="plan-sub">
                已完成 {{ planProgress.done }} / {{ planProgress.total }}
                <template v-if="planProgress.remaining">
                  · 还剩 {{ planProgress.remaining }} 步
                </template>
                <template v-if="planCurrent">
                  · 当前第 {{ planCurrent.id }} 步：{{ planCurrent.title }}
                </template>
              </p>
            </div>
            <button
              v-if="planIsActive"
              type="button"
              class="btn ghost small"
              title="结束这份清单（已完成的步骤记录保留，不再按它推进）"
              @click="emit('stopPlan')"
            >
              结束清单
            </button>
          </div>

          <div class="plan-bar">
            <i :style="{ width: `${planPercent}%` }"></i>
          </div>
          <p class="plan-state" :class="planStatus">{{ PLAN_STATUS_TEXT[planStatus] }}</p>

          <ol class="plan-list">
            <li
              v-for="step in planSteps"
              :key="step.id"
              class="plan-step"
              :class="step.status"
            >
              <span class="plan-mark">{{ stepMark(step.status, step.id) }}</span>
              <div class="plan-step-main">
                <p class="plan-step-title">{{ step.title }}</p>
                <p class="plan-step-meta">
                  <span v-if="step.acceptance" class="plan-ac">{{ step.acceptance }}</span>
                  <span>{{ STEP_STATUS_TEXT[step.status] }}</span>
                  <span v-if="step.reviewNo">· 检查 REVIEW-{{ step.reviewNo }}</span>
                  <span v-if="step.note">· {{ step.note }}</span>
                </p>
                <p v-if="step.evidence.length" class="plan-evidence">
                  证据：{{ step.evidence.join('、') }}
                </p>
              </div>
            </li>
          </ol>
        </div>

        <!-- 托管进程：本工作区交给框架跑的长跑进程（dev server / 预览 / 数据库） -->
        <div class="tele-card">
          <p class="tele-title">
            托管进程
            <span class="tele-sub">
              {{ procsLoading && !processRows.length ? '读取中…' : '本工作区共享' }}
            </span>
            <button
              type="button"
              class="proc-refresh"
              :disabled="procsLoading"
              title="重新读取本工作区的托管进程"
              @click="loadProcesses"
            >
              刷新
            </button>
          </p>
          <p v-if="procsError" class="proc-error">{{ procsError }}</p>
          <p v-if="!processRows.length" class="empty proc-empty">
            本工作区没有正在运行的托管进程。需要常驻的服务由 AI 通过托管接口启动，起来后同一工作区的每个会话都能看到。
          </p>
          <div
            v-for="proc in processRows"
            :key="proc.name"
            class="proc-row"
            :class="{ off: !proc.running }"
          >
            <div class="proc-main">
              <p class="proc-name">
                <span class="proc-dot" :class="{ on: proc.running }"></span>
                <span class="proc-label">{{ proc.name }}</span>
                <span class="proc-st" :class="{ on: proc.running }">{{ proc.statusLabel }}</span>
              </p>
              <p class="proc-cmd" :title="proc.cmd">{{ proc.cmd }}</p>
              <button
                type="button"
                class="proc-cwd mono"
                :title="`用资源管理器打开：${proc.cwd}`"
                @click="openProcessDir(proc.cwd)"
              >
                {{ proc.cwd }}
              </button>
            </div>
            <div class="proc-side">
              <a
                v-if="proc.port"
                class="proc-port"
                :href="`http://127.0.0.1:${proc.port}`"
                target="_blank"
                rel="noopener"
                :title="`在浏览器打开 127.0.0.1:${proc.port}`"
              >
                :{{ proc.port }}
              </a>
              <span v-else class="proc-noport">无端口</span>
              <span class="proc-pid">PID {{ proc.pid }}</span>
              <button
                v-if="proc.running"
                type="button"
                class="agent-stop"
                :disabled="stoppingProc === proc.name"
                :title="stoppingProc === proc.name ? '正在停止…' : `停止 ${proc.name}`"
                @click="stopProcess(proc.name)"
              >
                <svg viewBox="0 0 24 24" fill="currentColor" stroke="none">
                  <rect x="7" y="7" width="10" height="10" rx="1.5" />
                </svg>
              </button>
            </div>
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
          <!-- 开发报告与复审报告：按轮次从新到旧混排，默认只露最新两条 -->
          <div v-if="reportItems.length" class="gate-group">
            <p class="gate-group-title">
              开发与复审报告
              <span class="mono">最新在上</span>
            </p>
            <button
              v-for="item in visibleReports"
              :key="item.key"
              type="button"
              class="gate ok clickable"
              :title="item.path"
              @click="emit('openFile', item.path)"
            >
              <span class="gate-mark">✓</span>
              {{ item.label }}
              <span>{{ item.kind === 'report' ? '开发报告' : '复审报告' }}</span>
            </button>
            <button
              v-if="reportItems.length > 2"
              type="button"
              class="link-btn gate-more"
              @click="showAllReports = !showAllReports"
            >
              {{ showAllReports ? '收起历史报告' : `展开历史报告（${foldedReportCount}）` }}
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
        <!-- 分支卡：当前分支 / 与远程差距 / 其他分支预览 / 受限推送 -->
        <div v-if="branchInfo" class="branch-card">
          <div class="branch-line">
            <span class="branch-icon">⎇</span>
            <span class="branch-name mono" :title="isPreview ? viewingBranch : currentBranch">
              {{ isPreview ? viewingBranch : currentBranch || '（HEAD 已分离）' }}
            </span>
            <button
              type="button"
              class="branch-caret"
              :title="'查看仓库里的其他分支（只预览提交，不切换）'"
              @click="branchPop = !branchPop"
            >
              其他分支 ▾
            </button>
            <button
              type="button"
              class="sync-btn"
              :disabled="commitsLoading"
              title="重新检查分支与远程的差距"
              @click="syncBranch"
            >
              {{ commitsLoading ? '检查中…' : '同步状态 ↻' }}
            </button>
            <button
              v-if="!isPreview"
              type="button"
              class="push-btn"
              :disabled="!canPush"
              :title="canPush ? `推送 ${branchCommits?.ahead} 个未推送提交` : '没有待推送的提交'"
              @click="canPush && (pushOpen = true)"
            >
              {{ pushLabel() }}
            </button>
          </div>

          <div v-if="diffChips.length" class="ahead-behind">
            <span v-for="chip in diffChips" :key="chip.text" class="ab-chip" :class="chip.cls">
              {{ chip.text }}
            </span>
          </div>
          <p v-if="pushDone" class="branch-note safe">{{ pushDone }}</p>
          <p v-else-if="diffNote" class="branch-note" :class="{ safe: !diffNote.startsWith('⚠') }">
            {{ diffNote }}
          </p>

          <!-- 分支下拉：本地在前远程在后，各带最新提交；点了只是预览 -->
          <div v-if="branchPop" class="branch-pop">
            <template v-if="localBranches.length">
              <p class="pop-title">本地分支（{{ localBranches.length }}）</p>
              <button
                v-for="b in localBranches"
                :key="b.name"
                type="button"
                class="branch-opt"
                :class="{ current: b.isCurrent }"
                @click="pickBranch(b.isCurrent ? '' : b.name)"
              >
                <span class="bo-name mono">{{ b.name }}</span>
                <span v-if="b.isCurrent" class="bo-cur">当前</span>
                <span class="bo-msg" :title="b.subject">{{ b.subject }}</span>
                <span class="bo-info">{{ timeLabel(b.time) }}</span>
              </button>
            </template>
            <template v-if="remoteBranches.length">
              <p class="pop-title">远程分支（{{ remoteBranches.length }}）</p>
              <button
                v-for="b in remoteBranches"
                :key="b.name"
                type="button"
                class="branch-opt"
                @click="pickBranch(b.name)"
              >
                <span class="bo-name mono">{{ b.name }}</span>
                <span class="bo-msg" :title="b.subject">{{ b.subject }}</span>
                <span class="bo-info">{{ timeLabel(b.time) }}</span>
              </button>
            </template>
            <p class="pop-hint">选择分支只是预览它的提交记录，不会真的切换，你的工作区文件不动。</p>
          </div>
        </div>

        <!-- 提交预览：默认折叠，点标题展开；看当前分支或任何其他分支 -->
        <div class="commit-section">
          <button
            type="button"
            class="section-title"
            :title="commitsOpen ? '收起提交列表' : '展开提交列表'"
            @click="commitsOpen = !commitsOpen"
          >
            <span class="section-caret">{{ commitsOpen ? '▾' : '▸' }}</span>
            最近提交（<span class="mono">
              {{ isPreview ? viewingBranch : currentBranch || 'HEAD' }}
            </span>）
            <span v-if="isPreview" class="preview-tag">预览 · 未切换</span>
            <span class="section-count">{{ branchCommits?.commits.length ?? 0 }}</span>
          </button>
          <template v-if="commitsOpen">
            <p v-if="commitsError" class="empty">{{ commitsError }}</p>
            <p v-else-if="commitsLoading && !branchCommits" class="empty">读取中…</p>
            <template v-else-if="branchCommits">
              <button
                v-for="c in branchCommits.commits"
                :key="c.hash"
                type="button"
                class="commit"
                :title="`${c.hash} ${c.author}：${c.subject}`"
              >
                <span class="commit-dot" :class="{ dim: isPreview }"></span>
                <span class="commit-hash mono">{{ c.hash }}</span>
                <span class="commit-msg">{{ c.subject }}</span>
                <span class="commit-time">{{ timeLabel(c.time) }}</span>
              </button>
              <p v-if="!branchCommits.commits.length" class="empty">这个分支还没有提交。</p>
            </template>
          </template>
        </div>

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

    <!-- 推送确认弹窗：写操作必须先确认，且只推当前分支 -->
    <div v-if="pushOpen" class="push-mask" @click.self="pushOpen = false">
      <div class="push-modal">
        <h3>推送到远程</h3>
        <p>
          将把 <span class="mono">{{ currentBranch }}</span> 的
          <strong>{{ branchCommits?.ahead }}</strong> 个提交推送到
          <span class="mono">{{ branchInfo?.pushRemote }}/{{ branchInfo?.upstreamBranch }}</span>。
        </p>
        <p class="push-sub">推送只上传已提交的内容，未提交的改动不受影响。</p>
        <p v-if="pushError" class="push-error">{{ pushError }}</p>
        <div class="push-btns">
          <button type="button" :disabled="pushing" @click="pushOpen = false">取消</button>
          <button type="button" class="ok" :disabled="pushing" @click="confirmPush">
            {{ pushing ? '推送中…' : '确认推送' }}
          </button>
        </div>
      </div>
    </div>

    <!-- 技能：本项目的技能管理，与设置页的技能面板是同一个组件。
         按需挂载：只有切到「技能」页签时才拉取，离开即卸载，不做常驻轮询。 -->
    <section v-if="tab === 'skills'" class="panel-body skills">
      <SkillManager
        v-if="task?.workspaceId"
        scope="project"
        :workspace-id="task.workspaceId"
        :workspace-name="workspaceName"
        compact
        @open-settings="emit('openSettings')"
      />
      <p v-else class="empty">选择会话后，这里管理该项目的技能。</p>
    </section>
  </aside>
</template>
