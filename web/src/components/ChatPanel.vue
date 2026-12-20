<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import {
  api,
  type ActivityEvent,
  type ChatDraftImage,
  type ChatMessage,
  type PromptRecord,
  type RoleKey,
  type RoleSessionSnapshot,
  type SlashCommand,
  type Task,
} from '../api'
import { projectFileUrl } from '../fileUrl'
import { renderMarkdown } from '../markdown'
import FileIcon from './FileIcon.vue'
import SessionAgents from './SessionAgents.vue'

const props = defineProps<{
  task: Task | null
  /** 当前窗口对应的角色：PM / 开发 / 测试共用这一套界面，只是数据源不同。 */
  role?: RoleKey
  /** 当前角色的 ACP 会话快照（状态、命令、配置、模式、用量、transcript）。 */
  snapshot?: RoleSessionSnapshot | null
  /** 角色会话快照拉取中。 */
  roleLoading?: boolean
  /** 角色会话的流式回复 / 思考增量（来自 /session-events）。 */
  liveText?: string
  liveThought?: string
  messages: ChatMessage[]
  /** 动作流水的当前窗口（后端按绝对序号分段取回，不是整条时间线）。 */
  events: ActivityEvent[]
  /** 整条时间线的事件总数：面板上的「轨迹 N 条」只增不减。 */
  traceTotal: number
  /** `events[0]` 在整条时间线里的绝对序号。 */
  traceStart: number
  /** 轨迹正在翻页（挡住滚动期间的重复请求）。 */
  traceLoading: boolean
  /**
   * 提示词注入记录整表：框架每次给 PM / 开发注入提示词的完整档案。
   * 切到「提示词」页签时由上层重拉，这里只做展示与本地筛选。
   */
  promptRecords: PromptRecord[]
  /** 提示词记录拉取中。 */
  promptLoading: boolean
  pendingMessage?: string | null
  sending: boolean
  /** 排队等待发送的消息条数（执行中发消息不再被拦，直接排队）。 */
  queued?: number
  /** 当前项目目录；相对路径的附件用它拼成带项目路径的地址。 */
  projectRoot?: string | null
  /** 正在压缩哪个角色的会话（PM / 开发各自独立，压缩期间禁用入口）。 */
  compactingPm?: boolean
  compactingDev?: boolean
  compactingTest?: boolean
  /** PM 会话的原生 slash 命令（来自 ACP available_commands_update）。 */
  slashCommands?: SlashCommand[]
  /** PM 会话当前上下文用量（来自 ACP usage_update）。 */
  contextUsage?: { used?: number; size?: number } | null
}>()

const emit = defineEmits<{
  send: [text: string, images: string[]]
  /** 本地校验没通过、或图片上传失败：交给上层统一提示。 */
  notice: [text: string]
  /** 点消息里的附件：交给上层弹预览窗。 */
  openFile: [path: string]
  /** 点消息里的图片：交给上层用大图预览。 */
  openImage: [path: string]
  retry: []
  /** 停止 PM 名下正在跑的事（聊天回复或 PM 侧长任务）；开发在遥测面板停。 */
  stop: []
  /** 会话里的模型 / agent 改完了，把最新任务快照交给上层刷新。 */
  agentsSaved: [task: Task]
  /** 面板打开时取到的最新快照（静默刷新，不提示）。 */
  taskRefreshed: [task: Task]
  /** 手动压缩某个角色的会话上下文；三个角色共用同一个入口。 */
  compact: [target: 'pm' | 'dev' | 'test']
  /** 角色会话级配置/模式变更（与 /sessions/{role}/config 对应）。 */
  config: [patch: { configId?: string; value?: unknown; modeId?: string }]
  /** 重新拉取当前角色的会话快照。 */
  refresh: []
  /** 放弃当前角色会话记忆，下一次新建全新 ACP 会话。 */
  newSession: []
  /** 目标模式已开启：交给上层刷新会话快照。 */
  goalStarted: []
  /** 轨迹向上 / 向下滚动换页：交给上层按绝对序号补一页。 */
  traceOlder: []
  traceNewer: []
  /** 「回到最新」时窗口不在尾部：让上层直接取最后一页。 */
  traceLatest: []
  /** 切到「提示词」页签：交给上层重拉注入记录整表（记录只增不减）。 */
  loadPrompts: []
}>()
const ROLE_LABEL: Record<RoleKey, string> = { pm: 'PM', dev: '开发', test: '测试' }
const roleKey = computed<RoleKey>(() => props.role ?? 'pm')
const isPm = computed(() => roleKey.value === 'pm')
const roleLabel = computed(() => ROLE_LABEL[roleKey.value])
const snapshot = computed(() => props.snapshot ?? null)

const draft = ref('')
const textareaRef = ref<HTMLTextAreaElement | null>(null)

/**
 * 待发送的图片：`url` 用于缩略图，`path` 随消息发给后端。
 *
 * 粘贴的那一刻就上传落盘，发送只是把路径带上——这样「上传失败」在
 * 你点发送之前就能看到，不会出现「消息发出去了图却丢了」。
 */
interface DraftImage {
  key: string
  path: string
  name: string
  url: string
}
const draftImages = ref<DraftImage[]>([])

/** 一条消息最多带几张图，与后端 `MAX_CHAT_IMAGES` 保持一致。 */
const MAX_IMAGES = 6
/** 与后端一致：单张上限 12MB，超了直接提示，不白传一趟。 */
const MAX_IMAGE_BYTES = 12 * 1024 * 1024

/** 正在上传的张数：上传期间发送按钮禁用，避免消息先跑、图后到。 */
const uploading = ref(0)

function removeDraftImage(key: string) {
  draftImages.value = draftImages.value.filter((item) => item.key !== key)
}

/**
 * 草稿：每个会话各存各的未发送内容（文字 + 待发图片）。
 *
 * 输入框只有一个实例，切会话时 `draft` 不会自己换内容，所以这层是必须的：
 * 切走前把当前内容冲给对方，切进来再按会话读回来。
 */
let draftTaskId: string | null = null
let draftRole: RoleKey = 'pm'
let draftTimer: number | null = null
/** 本地编辑次数：读草稿返回时用它判断「这期间用户是不是又打了字」。 */
let draftEdits = 0
/** 已落库的内容基线：内容没变就不重复写库（切会话、发送后清空都会走到）。 */
let savedKey: string | null = null
let savedText = ''
let savedImages = ''

/** 切回某个会话先填这份缓存，等后端内容回来再覆盖，输入框不会闪一下空。 */
const draftCache = new Map<string, { text: string; images: DraftImage[] }>()

function draftKeyOf(role: RoleKey, taskId: string): string {
  return `${role}:${taskId}`
}

function imagesKeyOf(images: DraftImage[]): string {
  return images.map((item) => item.path).join('\n')
}

/** 后端只存相对路径，预览地址在这里现拼，规则与上传接口的返回保持一致。 */
function draftImageUrl(taskId: string, path: string): string {
  const encoded = path
    .split('/')
    .map((segment) => encodeURIComponent(segment))
    .join('/')
  return `/api/tasks/${taskId}/file/raw?path=${encoded}`
}

function setDraftContent(text: string, images: DraftImage[]) {
  draft.value = text
  draftImages.value = images
}

/**
 * 把当前输入框内容落库；`taskId` / `role` 是这份内容的主人（切走时必须先给旧会话）。
 *
 * 只有 PM 的草稿落后端；开发 / 测试窗口的草稿留在本地缓存里。
 * 失败不影响使用：`saveChatDraft` 自己静默，下次输入还会再存。
 */
function flushDraft(taskId: string | null, role: RoleKey, keepalive = false) {
  if (!taskId) return
  if (draftTimer) {
    window.clearTimeout(draftTimer)
    draftTimer = null
  }
  const text = draft.value
  const images = draftImages.value.map((item) => ({ ...item }))
  const key = draftKeyOf(role, taskId)
  draftCache.set(key, { text, images })
  const imagesKey = imagesKeyOf(images)
  if (savedKey === key && savedText === text && savedImages === imagesKey) return
  savedKey = key
  savedText = text
  savedImages = imagesKey
  if (role !== 'pm') return
  void api.saveChatDraft(
    taskId,
    text,
    images.map((item) => item.path),
    keepalive,
  )
}

/** 输入变化后 500ms 落库：每敲一个字都发一次请求没必要。 */
function scheduleDraftSave() {
  draftEdits += 1
  const id = draftTaskId
  if (!id) return
  const role = draftRole
  const key = draftKeyOf(role, id)
  if (draftTimer) window.clearTimeout(draftTimer)
  draftTimer = window.setTimeout(() => {
    draftTimer = null
    // 防抖期间切了会话/角色：这份内容已经不归当前输入框了，交给切走时那次冲保存。
    if (!draftTaskId || draftKeyOf(draftRole, draftTaskId) !== key) return
    flushDraft(id, role)
  }, 500)
}

watch([draft, draftImages], scheduleDraftSave, { flush: 'sync' })

/**
 * 读某个会话的草稿并回填。
 *
 * 缓存先顶上，后端返回时再比一次：期间切了会话、或者用户已经接着打字，
 * 都不能拿旧数据把输入框冲掉。
 */
async function loadDraft(role: RoleKey, taskId: string | null) {
  if (!taskId) {
    setDraftContent('', [])
    savedKey = null
    savedText = ''
    savedImages = ''
    return
  }
  const key = draftKeyOf(role, taskId)
  const cached = draftCache.get(key)
  setDraftContent(cached?.text ?? '', cached?.images ?? [])
  savedKey = key
  savedText = cached?.text ?? ''
  savedImages = imagesKeyOf(cached?.images ?? [])
  if (role !== 'pm') return

  const editsAtStart = draftEdits
  const remote = await api.getChatDraft(taskId).catch(() => null)
  if (!remote) return
  if (
    !draftTaskId ||
    draftRole !== role ||
    draftTaskId !== taskId ||
    props.task?.id !== taskId ||
    roleKey.value !== role
  ) {
    return
  }
  if (draftEdits !== editsAtStart) return
  const images: DraftImage[] = remote.images.map((image: ChatDraftImage) => ({
    key: image.path,
    path: image.path,
    name: image.name,
    url: image.url || draftImageUrl(taskId, image.path),
  }))
  savedKey = key
  savedText = remote.text
  savedImages = imagesKeyOf(images)
  draftCache.set(key, { text: remote.text, images })
  // 内容没变就别赋值，免得把光标顶到末尾。
  if (remote.text !== draft.value || imagesKeyOf(images) !== imagesKeyOf(draftImages.value)) {
    setDraftContent(remote.text, images)
  }
}

/** 刷新/关页：防抖窗口里的输入还在内存里，必须趁卸载前发出去。 */
function onPageHide() {
  flushDraft(draftTaskId, draftRole, true)
}

/**
 * 把选中的图片逐个传给后端落盘，成功后挂到待发送区。
 *
 * 失败只提示一条，不打断其余图片：用户还能继续按文字发，不必因为一张图重来。
 */
async function uploadImages(files: File[]) {
  const id = props.task?.id
  if (!id) return
  for (const file of files) {
    uploading.value += 1
    try {
      const saved = await api.uploadChatImage(id, file)
      // 上传期间切了会话：结果属于旧会话，直接丢弃，别串到新会话里。
      if (props.task?.id !== id) return
      draftImages.value = [
        ...draftImages.value,
        {
          key: `${saved.path}-${Date.now()}-${draftImages.value.length}`,
          path: saved.path,
          name: saved.name,
          url: saved.url,
        },
      ]
    } catch (error) {
      emit('notice', (error as Error).message)
    } finally {
      uploading.value = Math.max(0, uploading.value - 1)
    }
  }
}

/** 正在拖拽：输入框高亮，提示可以松手。 */
const dragging = ref(false)

/** 从剪贴板/拖拽事件里挑出图片文件；文本粘贴保持浏览器默认行为。 */
function imageFilesFrom(event: { clipboardData?: DataTransfer | null; dataTransfer?: DataTransfer | null }): File[] {
  const bag = event.clipboardData ?? event.dataTransfer
  if (!bag) return []
  const files: File[] = []
  for (const item of Array.from(bag.items ?? [])) {
    if (item.kind !== 'file') continue
    if (!item.type.startsWith('image/')) continue
    const file = item.getAsFile()
    if (file) files.push(file)
  }
  // 某些浏览器/截图工具只给 files 不给 items，兜底再扫一遍。
  if (!files.length) {
    for (const file of Array.from(bag.files ?? [])) {
      if (file.type.startsWith('image/')) files.push(file)
    }
  }
  return files
}

function onPaste(event: ClipboardEvent) {
  const files = imageFilesFrom(event)
  if (!files.length) return
  // 有图就拦住默认的文本粘贴：否则截图会掉成一段没用的文本。
  event.preventDefault()
  handoffImages(files)
}

function onDrop(event: DragEvent) {
  // 无论是不是图片都要拦：不拦住的话浏览器会直接打开拖进来的文件，
  // 把整个页面替换掉。
  event.preventDefault()
  dragging.value = false
  const files = imageFilesFrom(event)
  if (!files.length) {
    emit('notice', '只支持拖入图片文件（PNG / JPEG / GIF / WebP）')
    return
  }
  handoffImages(files)
}

/** 统一入口：数量与体积先在本地拦一道，剩下的交给上传。 */
function handoffImages(files: File[]) {
  if (!isPm.value) {
    emit('notice', '开发 / 测试会话窗口暂不支持粘贴图片，图片请发给 PM')
    return
  }
  const room = MAX_IMAGES - draftImages.value.length
  if (room <= 0) {
    emit('notice', `一条消息最多带 ${MAX_IMAGES} 张图片`)
    return
  }
  const accepted = files.slice(0, room)
  const tooBig = accepted.filter((file) => file.size > MAX_IMAGE_BYTES)
  const ok = accepted.filter((file) => file.size <= MAX_IMAGE_BYTES)
  if (tooBig.length) emit('notice', '图片太大（单张上限 12MB），已跳过')
  if (files.length > accepted.length) emit('notice', `一条消息最多带 ${MAX_IMAGES} 张图片`)
  if (ok.length) void uploadImages(ok)
}
const scroller = ref<HTMLElement | null>(null)
// 输入框永远可用：执行中发的消息进队列，发出去的那条由 PM 只读回答。
const busy = computed(() => Boolean(props.task?.busy))
/**
 * 后台长任务是谁在跑。
 *
 * `job` 缺失但状态是 busy 时返回 null，下面两边都按「在跑」处理（保守）：
 * 宁可多禁一个按钮，也别让两个进程同时写同一个会话。
 */
const jobAgent = computed<'pm' | 'dev' | 'test' | null>(() => {
  const agent = props.task?.job?.agent
  return agent === 'pm' || agent === 'dev' || agent === 'test' ? agent : null
})
/** 测试侧在跑：独立验收阶段。 */
const testRunning = computed(() => busy.value && jobAgent.value === 'test')
/** 开发侧在跑：开发长任务（含整链里的修复阶段）。 */
const devRunning = computed(
  () => busy.value && jobAgent.value !== 'pm' && jobAgent.value !== 'test',
)
/** PM 侧在跑：回复聊天，或 PM 自己的长任务。开发/测试在跑时 PM 是空闲的。 */
const pmRunning = computed(
  () =>
    Boolean(props.sending) ||
    Boolean(props.task?.chatRunning) ||
    (busy.value && jobAgent.value !== 'dev' && jobAgent.value !== 'test'),
)
/** 角色 ACP 会话自己上报的状态（手动在角色窗口发消息也靠它判断忙闲）。 */
const sessionRunning = computed(
  () => snapshot.value?.status === 'running' || snapshot.value?.status === 'connecting',
)
/** 当前标签页对应角色是否在跑：PM 看聊天/PM 长任务，开发/测试看任务阶段或会话状态。 */
const roleRunning = computed(() => {
  if (roleKey.value === 'pm') {
    return pmRunning.value || Boolean(props.sending) || sessionRunning.value
  }
  if (roleKey.value === 'dev') return devRunning.value || sessionRunning.value
  return testRunning.value || sessionRunning.value
})
const pmLongTaskRunning = computed(
  () => Boolean(props.task?.busy) && props.task?.job?.agent === 'pm',
)
// 当前窗口的停止键：PM 停 PM 名下的一切；开发/测试停各自正在跑的这一轮。
const canStop = computed(() => {
  if (!isPm.value) return roleRunning.value
  return Boolean(props.task?.chatRunning) || props.sending || pmLongTaskRunning.value
})
const pendingStopped = computed(() => {
  let last = -1
  props.messages.forEach((message, index) => {
    if (message.role === 'user' || message.role === 'pm') last = index
  })
  if (last < 0) return false
  return props.messages
    .slice(last + 1)
    .some((message) => message.role === 'event' && /停止|中断/.test(message.text))
})

const canRetry = computed(() => {
  if (!isPm.value) return false
  const lastConversation = [...props.messages]
    .reverse()
    .find((message) => message.role === 'user' || message.role === 'pm')
  return (
    lastConversation?.role === 'user' &&
    !props.sending &&
    !props.task?.chatRunning &&
    !props.task?.busy &&
    // 讨论和交付两档都能补一次回复（后端 `resume_by_chat()` 的同一口径）。
    ['chatting', 'delivered'].includes(props.task?.status ?? '')
  )
})
/* ---------- 手动压缩（工具行只压 PM） ---------- */

/**
 * 真的聊过才有可压缩的上下文。
 *
 * 不能用 `task.hasChat`：那是「chat.jsonl 存在」，而新建会话就会写一条系统事件，
 * 文件立刻就有了。这里改看消息里有没有 user / pm。
 */
const pmReady = computed(
  () =>
    !props.task?.pmFullReplay &&
    props.messages.some((message) => message.role === 'user' || message.role === 'pm'),
)

/** 压缩目标就是当前标签页的角色：PM / 开发 / 测试各压自己的会话。 */
const compactTarget = computed<RoleKey>(() => roleKey.value)
const compactBusy = computed(() => {
  if (roleKey.value === 'pm') return Boolean(props.compactingPm)
  if (roleKey.value === 'dev') return Boolean(props.compactingDev)
  return Boolean(props.compactingTest)
})
const compactDisabled = computed(() => {
  if (!props.task || compactBusy.value || roleRunning.value) return true
  if (roleKey.value === 'pm') return !pmReady.value
  if (roleKey.value === 'dev') {
    return !(
      props.task.devSessionId ||
      snapshot.value?.connected ||
      (snapshot.value?.transcript?.length ?? 0) > 0
    )
  }
  return !(
    props.task.testSessionId ||
    snapshot.value?.connected ||
    (snapshot.value?.transcript?.length ?? 0) > 0
  )
})
const compactTitle = computed(() => {
  if (!props.task) return '先选择或新建会话'
  if (compactBusy.value) return `正在压缩${roleLabel.value}会话，等它完成`
  if (roleRunning.value) return `${roleLabel.value}正在执行，等这一轮结束再压缩`
  if (compactDisabled.value) return `${roleLabel.value}会话还没有上下文可压缩`
  if (roleKey.value === 'pm') {
    return '压缩与 PM 的对话上下文（开发/测试在跑时也能压，不影响其它角色）'
  }
  return `压缩${roleLabel.value}会话的上下文`
})

/* ---------- 目标模式 ---------- */

/**
 * 目标模式：用户在弹窗里填好目标再开启，之后每个长任务正常结束框架都会追问
 * PM「达成了一个吗」。这里只负责开关与目标输入，进度展示以服务端事件为准。
 */
const goalActive = computed(() => props.task?.goal?.status === 'active')
const goalEnded = computed(() => props.task?.goal?.status === 'ended')

const goalDisabled = computed(() => !props.task || goalActive.value)

const goalLabel = computed(() => {
  if (!props.task) return '目标'
  if (goalActive.value) return '目标 · 进行中'
  return '目标'
})

const goalTitle = computed(() => {
  if (!props.task) return '先选择或新建会话'
  if (goalActive.value) {
    return `目标推进中：${props.task.goal?.text ?? ''}`
  }
  if (goalEnded.value) {
    const reason = props.task.goal?.endedReason
    return reason ? `上一个目标已结束：${reason}；点击设定新目标` : '点击设定新目标'
  }
  return '设定一个目标：PM 自己设计并安排，直到达成为止'
})

const goalOpen = ref(false)
const goalDraft = ref('')
const goalSubmitting = ref(false)

function openGoalDialog() {
  if (goalDisabled.value) return
  goalDraft.value = ''
  goalOpen.value = true
}

async function submitGoal() {
  const task = props.task
  const text = goalDraft.value.trim()
  if (!task || !text || goalSubmitting.value) return
  goalSubmitting.value = true
  try {
    await api.setGoal(task.id, text)
    goalOpen.value = false
    goalDraft.value = ''
    emit('goalStarted')
  } catch (error) {
    emit('notice', error instanceof Error ? error.message : String(error))
  } finally {
    goalSubmitting.value = false
  }
}

const queuedCount = computed(() => props.queued ?? snapshot.value?.queued ?? 0)
const stopTitle = computed(() => {
  if (!isPm.value) return `停止${roleLabel.value}当前正在执行的一轮`
  return pmLongTaskRunning.value
    ? '停止 PM 正在执行的长任务（开发的停止键在遥测面板）'
    : '停止 PM 正在回复的这一轮（开发的停止键在遥测面板）'
})
const composerPlaceholder = computed(() => {
  if (!props.task) return '先选择或新建会话'
  if (isPm.value) {
    if (props.sending || props.task.chatRunning) {
      return 'PM 正在回复，再发会排队，等这条说完自动发'
    }
    if (testRunning.value) return '测试正在按用例验收；可以直接问 PM，但 PM 只回答、不改任务'
    if (busy.value) return '开发进行中：可以直接问 PM，但 PM 只回答、不改任务'
    return '描述你的需求，可直接粘贴截图，Enter 发送，Shift+Enter 换行'
  }
  if (roleRunning.value) {
    return `${roleLabel.value} 正在执行，消息会排队等当前这轮结束；输入 / 使用原生命令`
  }
  return `给${roleLabel.value}发消息，输入 / 使用原生命令，Enter 发送，Shift+Enter 换行`
})
const queueHint = computed(() => {
  const queued = queuedCount.value
  if (queued > 0) return `已排队 ${queued} 条，当前回复结束后自动发送`
  if (isPm.value) {
    if (busy.value) return 'PM 只回答，不改文件、不派单；说「停下」可以停止开发'
    return ''
  }
  if (roleRunning.value) {
    return `${roleLabel.value}正在执行，消息会排队等当前这轮结束；输入 / 使用原生命令`
  }
  return ''
})

/* ---------- 对话 / 轨迹 两条信息流 ---------- */

function fmtTime(at: string): string {
  const part = at.includes(' ') ? at.split(' ').pop() ?? at : at.split('T').pop() ?? at
  return part.slice(0, 5) || at
}

/** 对话：chat.jsonl 的消息与事件，或角色 ACP transcript 里的消息，按发生顺序展示。 */
type ChatRowRole = 'user' | 'pm' | 'dev' | 'test' | 'report' | 'sys'

interface ChatRow {
  key: string
  role: ChatRowRole
  time: string
  /** 原始时间戳（`2026-12-17 08:48:21`），合并轨迹时按它排序。 */
  stamp: string
  text: string
  /** 消息附带的可点击文件（相对会话目录）。 */
  files: string[]
  /** 随消息粘贴的图片（相对会话目录，落在 input/images/ 下）。 */
  images: string[]
  /** 角色会话里的阶段标签（如 dev_implement / test_exec）。 */
  stage?: string
}

function isAgentRole(role: string): boolean {
  return role === 'pm' || role === 'dev' || role === 'test'
}

function chatRowLabel(role: ChatRowRole): string {
  if (role === 'user') return '你'
  if (role === 'pm') return 'PM'
  if (role === 'dev') return '开发'
  if (role === 'test') return '测试'
  if (role === 'report') return 'PM · 审查报告'
  return '系统'
}

function clockOf(at: string): string {
  return at.match(/\d{2}:\d{2}:\d{2}/)?.[0] ?? '00:00:00'
}

/** 取带日期的本地时间 `YYYY-MM-DD HH:MM:SS`；只有时刻或 `—` 时返回空串。 */
function fullStampOf(at: string): string {
  const match = at.match(/(\d{4}-\d{2}-\d{2})[ T](\d{2}:\d{2}:\d{2})/)
  return match ? `${match[1]} ${match[2]}` : ''
}

/**
 * 合并流排序键：优先完整日期时间，缺日期（旧数据或占位）时退回时刻。
 * 跨午夜的会话必须按完整时间排，不能只比 `HH:MM:SS`，否则次日凌晨会被排到
 * 前一天晚上之前（底部停在旧消息，PM 的交付汇报被埋进中间）。
 */
function sortStampOf(at: string): string {
  return fullStampOf(at) || clockOf(at)
}

/** 会话内图片地址：缩略图与大图预览都走这个接口。 */
function imageUrl(path: string): string {
  const id = props.task?.id ?? ''
  return `/api/tasks/${id}/file/raw?path=${encodeURIComponent(path)}`
}

/** 附件路径：`code:` 前缀表示相对项目目录，其余相对会话目录。 */
function attachmentPath(file: string): string {
  return file.startsWith('code:') ? file.slice(5) : file
}

/** 附件按钮只显示文件名，完整路径放在 title 里。 */
function baseName(path: string): string {
  const clean = attachmentPath(path)
  return clean.split('/').pop() ?? clean
}

/** 项目内文件走 `/api/file/<项目绝对路径>`，不带会话 ID。 */
function isProjectFile(file: string): boolean {
  return file.startsWith('code:')
}

function previewUrl(file: string): string {
  return projectFileUrl(props.projectRoot, attachmentPath(file))
}

/** 轨迹：agent 的动作流水，按事件流到达顺序展示。 */
interface TraceRow {
  key: string
  time: string
  /** 用于和聊天消息一起排序的完整时间戳（`YYYY-MM-DD HH:MM:SS`）。 */
  stamp: string
  /** 行内那一句话：工具调用有描述时就是描述。 */
  text: string
  /** 弹窗里才看的完整命令，没有就是 null。 */
  detail: string | null
  agent: 'pm' | 'dev' | 'test' | 'frame'
  kind: string
  /** 详情弹窗里第二段的标题：命令 / 思考内容 / 完整指令…… */
  detailLabel?: string
}

type TurnState = 'running' | 'done' | 'failed' | 'cancelled'

/**
 * 一轮角色执行：把这一轮里的思考、工具调用、框架指令等收进一个默认折叠的块。
 * 块头显示「已完成，用时 X」；展开后每一条步骤还可以再展开看详情。
 */
interface TurnRow {
  key: string
  agent: RoleKey
  time: string
  /** 排序用完整时间戳（`YYYY-MM-DD HH:MM:SS`），取这一轮开始的时间。 */
  stamp: string
  state: TurnState
  summary: string
  steps: TraceRow[]
}

/** 折叠状态的 key 都带轮次/条目定位，切会话或切角色时清空，默认全部收起。 */
const openTurns = reactive<Record<string, boolean>>({})
const openSteps = reactive<Record<string, boolean>>({})

function isTurnOpen(key: string): boolean {
  return Boolean(openTurns[key])
}

function toggleTurn(key: string): void {
  openTurns[key] = !openTurns[key]
}

function stepOpenKey(turnKey: string, step: TraceRow): string {
  return `${turnKey}::${step.key}`
}

function isStepOpen(turnKey: string, step: TraceRow): boolean {
  return Boolean(openSteps[stepOpenKey(turnKey, step)])
}

function toggleStep(turnKey: string, step: TraceRow): void {
  const key = stepOpenKey(turnKey, step)
  openSteps[key] = !openSteps[key]
}

function clearOpenState(): void {
  for (const key of Object.keys(openTurns)) delete openTurns[key]
  for (const key of Object.keys(openSteps)) delete openSteps[key]
}

/** 轨迹行只占一行，完整内容在弹窗里看（命令、文件路径常常很长）。 */
const traceDetail = ref<TraceRow | null>(null)
const copied = ref(false)
let copyTimer: number | undefined

const KIND_LABEL: Record<string, string> = {
  action: '动作',
  stage: '阶段',
  info: '信息',
  warn: '警告',
  error: '错误',
  chat: '对话',
  command: '框架指令',
  brief: '角色规则',
  thought: '思考',
  tool: '工具',
  plan: '计划',
}

function kindLabel(kind: string): string {
  return KIND_LABEL[kind] ?? kind
}

function openTrace(row: TraceRow) {
  traceDetail.value = row
  copied.value = false
}

function closeTrace() {
  traceDetail.value = null
}

async function copyTrace() {
  // 有命令就复制命令：点开弹窗的人通常是要把这条命令拿去重跑或核对。
  const text = traceDetail.value?.detail ?? traceDetail.value?.text
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    copied.value = true
    if (copyTimer) window.clearTimeout(copyTimer)
    copyTimer = window.setTimeout(() => {
      copied.value = false
    }, 1500)
  } catch {
    // 剪贴板不可用（非 https / 无权限）时保持弹窗内容，允许手动选中复制。
  }
}

/**
 * 执行者只看后端 agent 字段：动作事件写英文 id（`pm` / `dev`）；
 * 其余事件为空（框架发起，如派工单写入、拉起子进程），显示成中性的「框架」，
 * 不再兜底归给 PM。旧 `timeline.md` 回放里可能还是中文「开发」，一并兼容。
 */
function eventRole(event: { agent?: string | null }): 'pm' | 'dev' | 'test' | 'frame' {
  const raw = (event.agent ?? '').trim().toLowerCase()
  if (raw === 'dev' || raw === '开发') return 'dev'
  if (raw === 'test' || raw === '测试') return 'test'
  if (raw === 'pm') return 'pm'
  return 'frame'
}

function agentLabel(agent: TraceRow['agent']): string {
  return agent === 'dev' ? 'DEV' : agent === 'test' ? 'TEST' : agent === 'pm' ? 'PM' : 'SYS'
}

const traceRows = computed<TraceRow[]>(() => {
  // 阶段大标题在 timeline.md 里没有时刻（at 为「—」）；沿用上一条事件的完整时刻，
  // 让它跨天也能在合并流里停在正确的位置。
  let lastStamp = sortStampOf(props.task?.createdAt ?? '')
  return props.events.map((event, index) => {
    const full = fullStampOf(event.at)
    if (full) lastStamp = full
    return {
      // 绝对序号做 key：向上翻页后旧行的下标会整体后移，按 index 建 key 会让
      // 整段重新渲染，滚动位置也就跟着丢了。
      key: `s${props.traceStart + index}`,
      time: fmtTime(event.at),
      stamp: full || lastStamp,
      text: event.text,
      detail: event.detail ?? null,
      agent: eventRole(event),
      kind: event.kind,
    }
  })
})

type FeedItem =
  | { key: string; kind: 'chat'; row: ChatRow }
  | { key: string; kind: 'turn'; row: TurnRow }
  | { key: string; kind: 'trace'; row: TraceRow }

function entryTextOf(entry: Record<string, unknown>): string {
  return typeof entry.text === 'string' ? entry.text : ''
}

function planEntriesOf(entry: Record<string, unknown>): Array<Record<string, unknown>> {
  const raw = entry.entries
  return Array.isArray(raw) ? (raw as Array<Record<string, unknown>>) : []
}

function toolContentTextOf(entry: Record<string, unknown>): string {
  const content = entry.content
  if (!content) return ''
  const collect = (value: unknown): string => {
    if (typeof value === 'string') return value
    if (Array.isArray(value)) return value.map(collect).join('\n')
    if (value && typeof value === 'object') {
      const obj = value as Record<string, unknown>
      if (typeof obj.text === 'string') return obj.text
      if (obj.content !== undefined) return collect(obj.content)
      return JSON.stringify(obj)
    }
    return ''
  }
  return collect(content).trim()
}

function briefLine(text: string, max = 90): string {
  const line =
    text
      .split('\n')
      .map((item) => item.trim())
      .find(Boolean) ?? ''
  return line.length > max ? `${line.slice(0, max)}…` : line
}

/** 解析 `YYYY-MM-DD HH:MM:SS`（本地时间）；拿不到返回 0。 */
function stampMs(at: string): number {
  const m = at.match(/^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2}):(\d{2})/)
  if (!m) return 0
  return new Date(
    Number(m[1]),
    Number(m[2]) - 1,
    Number(m[3]),
    Number(m[4]),
    Number(m[5]),
    Number(m[6]),
  ).getTime()
}

/** 12 分 49 秒 / 1 小时 23 分 9 秒。 */
function formatElapsed(startAt: string, endAt: string): string {
  const start = stampMs(startAt)
  const end = stampMs(endAt)
  if (!start || !end || end < start) return ''
  let sec = Math.round((end - start) / 1000)
  const h = Math.floor(sec / 3600)
  sec -= h * 3600
  const m = Math.floor(sec / 60)
  sec -= m * 60
  if (h > 0) return `${h} 小时 ${m} 分 ${sec} 秒`
  if (m > 0) return `${m} 分 ${sec} 秒`
  return `${sec} 秒`
}

function turnSummary(state: TurnState, startAt: string, endAt?: string): string {
  const elapsed = endAt ? formatElapsed(startAt, endAt) : ''
  const suffix = elapsed ? `，用时 ${elapsed}` : ''
  if (state === 'done') return `已完成${suffix}`
  if (state === 'failed') return `失败${suffix}`
  if (state === 'cancelled') return `已取消${suffix}`
  return '执行中…'
}

/** 工具步骤的动词：bash/execute 类说「执行命令」，读写类说对应动作。 */
function toolActionName(kind: string): string {
  switch (kind) {
    case 'execute':
      return '执行命令'
    case 'read':
      return '读取文件'
    case 'write':
      return '写入文件'
    case 'edit':
      return '编辑文件'
    default:
      return '调用工具'
  }
}

function toolStepText(title: string, kind: string, status: string): string {
  const head = toolActionName(kind)
  const summary = title ? ` · ${briefLine(title, 60)}` : ''
  const tail =
    status === 'failed'
      ? '（失败）'
      : status === 'in_progress'
        ? '（执行中）'
        : status === 'pending'
          ? '（等待中）'
          : ''
  return `${head}${summary}${tail}`
}

/**
 * 工具步骤的一行摘要：ACP 的 `title` 常常只是工具名（read/write/bash），
 * 这时优先用 rawInput 里的路径/命令，避免出现「读取文件 · read」这种没信息量的行。
 */
function toolSummaryOf(meta: {
  title: string
  kind: string
  path: string
  command: string
}): string {
  const title = meta.title.trim()
  const generic =
    !title ||
    title === meta.kind ||
    title === 'bash' ||
    title === 'read' ||
    title === 'write' ||
    title === 'edit'
  if (!generic) return title
  if (meta.kind === 'execute' && meta.command.trim()) return meta.command.trim()
  if (meta.path.trim()) return meta.path.trim().split(/[\\/]/).pop() || meta.path.trim()
  return ''
}

interface RoleFeedData {
  feed: FeedItem[]
  chat: ChatRow[]
  turns: TurnRow[]
}

/**
 * 角色窗口的数据源（三角色统一）：
 *
 * - 对话：用户 / 角色回复 → 气泡。开发、测试来自 ACP transcript；PM 的气泡来自
 *   chat.jsonl（这里只负责 PM 的折叠过程，不重复产出 PM 的用户/回复气泡）。
 * - 角色过程：思考、工具调用、框架指令、角色规则、执行计划 → 按「轮」收进一个
 *   TurnRow，默认折叠；工具调用按 toolCallId 合并，一次调用只占一行。
 * - 会话事件（会话建立/恢复、通知、压缩、失败/取消）→ 直接的系统行，不折叠。
 */
const roleFeed = computed<RoleFeedData>(() => {
  const feed: FeedItem[] = []
  const chat: ChatRow[] = []
  const turns: TurnRow[] = []
  const entries = (snapshot.value?.transcript ?? []) as Array<Record<string, unknown>>
  const agent = roleKey.value

  // pi-acp 把 rawInput/rawOutput 分散在 tool_call_update 里（tool_call 本身常常没有），
  // 先按 toolCallId 汇总，合并后的工具步骤都能拿到完整命令/输出。
  const toolRaw = new Map<string, string[]>()
  for (const e of entries) {
    if (e.type !== 'tool_call' && e.type !== 'tool_call_update') continue
    const tid = typeof e.toolCallId === 'string' ? e.toolCallId : ''
    if (!tid) continue
    const acc = toolRaw.get(tid) ?? []
    for (const field of ['rawInput', 'rawOutput'] as const) {
      const value = e[field]
      if (value === undefined || value === null || value === '') continue
      const text = typeof value === 'string' ? value : JSON.stringify(value, null, 2)
      if (text && !acc.includes(text)) acc.push(text)
    }
    toolRaw.set(tid, acc)
  }
  const toolDetailOf = (entry: Record<string, unknown>): string => {
    const contentDetail = toolContentTextOf(entry)
    const tid = typeof entry.toolCallId === 'string' ? entry.toolCallId : ''
    const rawDetail = (tid ? toolRaw.get(tid) : undefined)?.join('\n') ?? ''
    // terminal 占位不是有效详情；有 rawInput/rawOutput 时优先给真实命令/路径/输出。
    if (contentDetail && !/"terminalId"/.test(contentDetail)) return contentDetail
    return rawDetail || contentDetail
  }

  interface TurnBuild {
    startAt: string
    time: string
    steps: TraceRow[]
    toolIndex: Map<string, TraceRow>
  }
  let current: TurnBuild | null = null
  // brief 通常先于本轮 user 提示出现：先挂起，等这一轮开始时放进折叠块。
  let pendingSteps: TraceRow[] = []
  // 工具步骤的标题/类型/状态/路径/命令会分散在 tool_call 与后续 update 里，单独记一份。
  const stepMeta = new WeakMap<
    TraceRow,
    { title: string; kind: string; status: string; path: string; command: string }
  >()

  const pushChat = (row: ChatRow) => {
    chat.push(row)
    feed.push({ key: `c:${row.key}`, kind: 'chat', row })
  }
  const pushSys = (value: string, key: string, at: string) => {
    const trimmed = value.trim()
    if (!trimmed) return
    pushChat({
      key,
      role: 'sys',
      time: fmtTime(at),
      stamp: sortStampOf(at),
      text: trimmed,
      files: [],
      images: [],
    })
  }
  const ensureTurn = (at: string): TurnBuild => {
    if (!current) {
      current = { startAt: at, time: fmtTime(at), steps: [], toolIndex: new Map() }
      if (pendingSteps.length) {
        current.steps.push(...pendingSteps)
        pendingSteps = []
      }
    }
    return current
  }
  const addStep = (step: TraceRow, at: string) => {
    ensureTurn(at).steps.push(step)
  }
  const finishTurn = (endAt: string | undefined, state: TurnState) => {
    if (!current) return
    const turn = current
    current = null
    if (!turn.steps.length) return
    const row: TurnRow = {
      key: `turn:${turns.length}:${turn.startAt}`,
      agent,
      time: turn.time,
      stamp: sortStampOf(turn.startAt),
      state,
      summary: turnSummary(state, turn.startAt, endAt),
      steps: turn.steps,
    }
    turns.push(row)
    feed.push({ key: `t:${row.key}`, kind: 'turn', row })
  }
  const startTurnAt = (at: string, prompt?: TraceRow) => {
    if (current) finishTurn(at, 'done')
    current = { startAt: at, time: fmtTime(at), steps: [], toolIndex: new Map() }
    if (pendingSteps.length) {
      current.steps.push(...pendingSteps)
      pendingSteps = []
    }
    if (prompt) current.steps.push(prompt)
  }

  entries.forEach((entry, index) => {
    const at = typeof entry.at === 'string' ? entry.at : ''
    const time = fmtTime(at)
    const stamp = sortStampOf(at)
    const key = `r${index}-${at}`
    const type = typeof entry.type === 'string' ? entry.type : ''
    const text = entryTextOf(entry)

    switch (type) {
      case 'session_start':
      case 'session_resumed': {
        // PM 页签的「启动/恢复」由 timeline 里的框架事件展示，这里只给开发/测试补一行。
        if (!isPm.value) {
          pushSys(
            type === 'session_start'
              ? `会话已建立${
                  typeof entry.cli === 'string' && entry.cli ? `（${entry.cli}）` : ''
                }`
              : '会话已恢复',
            key,
            at,
          )
        }
        return
      }
      case 'brief': {
        const step: TraceRow = {
          key: `brief:${index}-${at}`,
          time,
          stamp,
          text: `角色规则（会话开始时下发一次）${briefLine(text) ? ` · ${briefLine(text)}` : ''}`,
          detail: text,
          detailLabel: '角色规则正文',
          agent: 'frame',
          kind: 'brief',
        }
        if (current) current.steps.push(step)
        else pendingSteps.push(step)
        return
      }
      case 'user': {
        const source = typeof entry.source === 'string' ? entry.source : ''
        const stage = typeof entry.stage === 'string' ? entry.stage : ''
        if (source === 'framework' || source === 'system') {
          const prompt: TraceRow = {
            key: `prompt:${index}-${at}`,
            time,
            stamp,
            text: `框架指令${stage ? ` · ${stage}` : ''}`,
            detail: text,
            detailLabel: '完整指令',
            agent: 'frame',
            kind: 'command',
          }
          startTurnAt(at, prompt)
          return
        }
        // 用户消息：开发/测试窗口直接显示气泡；PM 的气泡来自 chat.jsonl，这里只开一轮。
        if (!isPm.value) {
          pushChat({
            key,
            role: 'user',
            time,
            stamp,
            text,
            files: [],
            images: [],
            stage: stage && stage !== 'manual' ? stage : undefined,
          })
        }
        startTurnAt(at)
        return
      }
      case 'agent': {
        // PM 的最终回复由 chat.jsonl 提供，避免和 transcript 重复；开发/测试直接显示气泡。
        if (!isPm.value) {
          pushChat({
            key,
            role: agent,
            time,
            stamp,
            text,
            files: [],
            images: [],
            stage: typeof entry.stage === 'string' ? entry.stage : undefined,
          })
        }
        return
      }
      case 'thought': {
        const trimmed = text.trim()
        if (!trimmed) return
        addStep(
          {
            key: `thought:${index}-${at}`,
            time,
            stamp,
            text: `思考 · ${briefLine(trimmed, 60)}`,
            detail: trimmed,
            detailLabel: '思考内容',
            agent,
            kind: 'thought',
          },
          at,
        )
        return
      }
      case 'tool_call':
      case 'tool_call_update': {
        const tid = typeof entry.toolCallId === 'string' ? entry.toolCallId : ''
        const mapKey = tid || `idx-${index}`
        const title = typeof entry.title === 'string' ? entry.title.trim() : ''
        const kindName = typeof entry.kind === 'string' ? entry.kind : ''
        const status = typeof entry.status === 'string' ? entry.status : ''
        const detail = toolDetailOf(entry)
        const build = ensureTurn(at)
        let step = build.toolIndex.get(mapKey)
        if (!step) {
          step = {
            key: `tool:${mapKey}`,
            time,
            stamp,
            text: '',
            detail: null,
            detailLabel: '工具详情',
            agent,
            kind: 'tool',
          }
          build.toolIndex.set(mapKey, step)
          build.steps.push(step)
        }
        const meta = stepMeta.get(step) ?? {
          title: '',
          kind: '',
          status: '',
          path: '',
          command: '',
        }
        if (title) meta.title = title
        if (kindName) meta.kind = kindName
        if (status) meta.status = status
        const raw = entry.rawInput
        if (raw && typeof raw === 'object' && !Array.isArray(raw)) {
          const input = raw as Record<string, unknown>
          if (typeof input.path === 'string' && input.path.trim()) meta.path = input.path
          if (typeof input.command === 'string' && input.command.trim()) {
            meta.command = input.command
          }
        }
        if (!meta.kind) {
          if (title === 'bash') meta.kind = 'execute'
          else if (title === 'read') meta.kind = 'read'
          else if (title === 'write') meta.kind = 'write'
          else if (title === 'edit') meta.kind = 'edit'
          else if (meta.command) meta.kind = 'execute'
        }
        stepMeta.set(step, meta)
        step.text = toolStepText(toolSummaryOf(meta), meta.kind, meta.status)
        if (detail) step.detail = detail
        return
      }
      case 'plan':
      case 'plan_update':
      case 'plan_removed': {
        const items = planEntriesOf(entry)
        const done = items.filter((item) => item.status === 'completed').length
        const detail = items
          .map(
            (item) =>
              `[${String(item.status ?? 'pending')}] ${String(item.content ?? item.title ?? '')}`,
          )
          .join('\n')
        addStep(
          {
            key: `plan:${index}-${at}`,
            time,
            stamp,
            text:
              type === 'plan_removed'
                ? '执行计划已移除'
                : `执行计划 · ${done}/${items.length} 完成`,
            detail: detail || null,
            detailLabel: '计划条目',
            agent,
            kind: 'plan',
          },
          at,
        )
        return
      }
      case 'turn_end': {
        const error = typeof entry.error === 'string' ? entry.error : ''
        const cancelled = Boolean(entry.cancelled)
        const stopReason = typeof entry.stopReason === 'string' ? entry.stopReason : ''
        const state: TurnState = error ? 'failed' : cancelled ? 'cancelled' : 'done'
        if (!isPm.value) {
          if (error) pushSys(`本轮失败：${error}`, key, at)
          else if (cancelled) pushSys('本轮已取消', key, at)
          else if (stopReason && stopReason !== 'end_turn') {
            pushSys(`本轮结束（${stopReason}）`, key, at)
          }
        }
        finishTurn(at, state)
        return
      }
      case 'notice':
        pushSys(text, key, at)
        return
      default: {
        if (type.startsWith('compaction')) {
          pushSys(text.trim() ? `上下文已压缩：${briefLine(text, 120)}` : '上下文已压缩', key, at)
        }
      }
    }
  })

  // 还没等到 turn_end 的轮次（正在执行 / 异常中断的 transcript）：作为「执行中…」展示。
  if (current) finishTurn(undefined, 'running')

  return { feed, chat, turns }
})

const chatRows = computed<ChatRow[]>(() => {
  if (!isPm.value) return roleFeed.value.chat
  return props.messages
    .filter((message) => message.text.trim() || (message.images?.length ?? 0) > 0)
    .map((message, index) => ({
      key: `m${index}-${message.at}`,
      role: (message.role === 'event' ? 'sys' : message.role) as ChatRowRole,
      time: fmtTime(message.at),
      stamp: sortStampOf(message.at),
      text: message.text,
      files: message.files ?? [],
      images: message.images ?? [],
    }))
})

/**
 * 对话、折叠轮次与框架事件合并成一条流：
 * - 用户消息 / 角色回复：PM 来自 chat.jsonl，开发/测试来自 ACP transcript；
 * - 角色过程（思考、工具调用、框架指令）：按轮折叠的 TurnRow，来自 ACP transcript；
 * - 框架事件（timeline 的 info/warn/error/stage 等）：不可折叠，按时间顺序直接穿插；
 * - 与对话事件（chat.jsonl 的 event 行）完全同文的系统事件只留对话里那条，避免重复。
 */
const feedRows = computed<FeedItem[]>(() => {
  const items: { feed: FeedItem; sortKey: string; order: number }[] = []
  let order = 0
  // 与 chat.jsonl 同文的框架事件只显示一次（保留 chat 里那条）；
  // 开发/测试窗口没有 chat.jsonl 事件行时，只有 timeline 那份，不会误去重。
  const sysSource = isPm.value ? chatRows.value : roleFeed.value.chat
  const sysTexts = new Set(
    sysSource
      .filter((row) => row.role === 'sys')
      .map((row) => row.text.trim())
      .filter(Boolean),
  )

  if (isPm.value) {
    // PM：对话气泡来自 chat.jsonl，过程折叠来自 PM transcript，框架事件来自 timeline。
    chatRows.value.forEach((row) => {
      items.push({
        feed: { key: `c:${row.key}`, kind: 'chat', row },
        sortKey: sortStampOf(row.stamp),
        order: order++,
      })
    })
    roleFeed.value.turns.forEach((turn) => {
      items.push({
        feed: { key: `t:${turn.key}`, kind: 'turn', row: turn },
        sortKey: sortStampOf(turn.stamp),
        order: order++,
      })
    })
  } else {
    // 开发/测试：气泡 + 折叠轮次来自 transcript；框架事件同样从 timeline 直接穿插。
    roleFeed.value.feed.forEach((feed) => {
      items.push({ feed, sortKey: sortStampOf(feed.row.stamp), order: order++ })
    })
  }

  traceRows.value.forEach((row) => {
    if (row.kind === 'sync' || row.kind === 'chat') return
    const text = row.text.trim()
    if (
      sysTexts.has(text) &&
      (row.kind === 'info' || row.kind === 'warn' || row.kind === 'error')
    ) {
      return
    }
    items.push({
      feed: { key: `t:${row.key}`, kind: 'trace', row },
      sortKey: sortStampOf(row.stamp),
      order: order++,
    })
  })
  items.sort((a, b) => a.sortKey.localeCompare(b.sortKey) || a.order - b.order)
  return items.map((item) => item.feed)
})

const tab = ref<'chat' | 'prompt'>('chat')
const counts = computed(() => ({
  chat: chatRows.value.length,
  prompt: props.promptRecords.length,
}))

const usageText = computed(() => {
  const usage = props.contextUsage ?? snapshot.value?.usage
  if (!usage || typeof usage.used !== 'number') return ''
  const size =
    typeof usage.size === 'number' && usage.size > 0
      ? ` / ${Math.round(usage.size / 1000)}k`
      : ''
  return `${Math.round(usage.used / 1000)}k${size}`
})

/**
 * 角色调用流程：把 PM / 开发 / 检查 / 测试 / 交付串成一条流水线，
 * 当前所在节点高亮，注入次数来自提示词记录（pm / dev / test）。
 */
const flowStage = computed(() => {
  const s = props.task?.status
  if (s === 'devRunning' || s === 'devFixing') return 'dev'
  if (s === 'reviewing') return 'review'
  if (s === 'testing') return 'test'
  if (s === 'delivered') return 'deliver'
  return 'pm'
})

const flowCounts = computed(() => {
  const c = { pm: 0, review: 0, dev: 0, test: 0 }
  for (const record of props.promptRecords) {
    if (record.role === 'pm') {
      // PM 的检查注入单独算：request/plan 阶段算「派单」，review 阶段算「检查」。
      if (record.stage.startsWith('review')) c.review += 1
      else c.pm += 1
    } else if (record.role === 'dev') {
      c.dev += 1
    } else if (record.role === 'test') {
      c.test += 1
    }
  }
  return c
})

const flowNodes = computed(() => [
  { key: 'user', label: '用户', sub: '提需求', count: 0 },
  { key: 'pm', label: 'PM', sub: '需求/拆步/派单', count: flowCounts.value.pm },
  { key: 'dev', label: 'DEV', sub: '实现 + REPORT', count: flowCounts.value.dev },
  { key: 'review', label: 'PM 检查', sub: 'REVIEW + CHECK', count: flowCounts.value.review },
  { key: 'test', label: 'TEST', sub: 'TEST + CHECK', count: flowCounts.value.test },
  { key: 'deliver', label: '交付', sub: 'DELIVERY', count: 0 },
])

const flowCurrent = computed(() => {
  if (!props.task) return '未选择会话'
  const job = props.task.job?.label ? ` · ${props.task.job.label}` : ''
  return `${props.task.statusLabel}${job}`
})
/** 上方还有更早的框架事件可翻（三角色共用同一份 timeline 分页）。 */
const traceHasOlder = computed(() => props.traceStart > 0)
/** 下方还有更新的框架事件可翻。 */
const traceHasNewer = computed(
  () => props.traceStart + props.events.length < props.traceTotal,
)

/* ---------- 提示词页签：注入记录的本地筛选、展开与复制 ---------- */

const promptRole = ref<'all' | 'pm' | 'dev' | 'test'>('all')
const promptCli = ref('all')
const promptQuery = ref('')
/** 当前展开哪条记录（按 seq 定位，同一时刻只展开一条）。 */
const promptOpen = ref<number | null>(null)
/** 展开行里的视图：渲染全文 / 注入变量。 */
const promptView = ref<'prompt' | 'vars'>('prompt')
/** 复制成功标记：按钮短暂显示「已复制」。 */
const promptCopied = ref<number | null>(null)
let promptCopyTimer: number | undefined

/**
 * CLI 筛选选项：来自本会话实际出现过的 agent，不写死——
 * 以后接入新 CLI（或某个会话换用别的 agent）时列表自动跟上。
 */
const promptCliOptions = computed(() =>
  [...new Set(props.promptRecords.map((record) => record.cli))].sort(),
)

const promptRows = computed(() => {
  const query = promptQuery.value.trim().toLowerCase()
  return props.promptRecords.filter((record) => {
    if (promptRole.value !== 'all' && record.role !== promptRole.value) return false
    if (promptCli.value !== 'all' && record.cli !== promptCli.value) return false
    if (!query) return true
    return (
      record.template.toLowerCase().includes(query) ||
      record.stage.toLowerCase().includes(query) ||
      record.prompt.toLowerCase().includes(query)
    )
  })
})

/** 列表行的一句话摘要：跳过空行与 markdown 标题，取第一行正文截断。 */
function promptSummary(record: PromptRecord): string {
  const line = record.prompt
    .split('\n')
    .map((text) => text.trim())
    .find((text) => text && !text.startsWith('#'))
  return (line ?? '').slice(0, 140)
}

/** 注入时刻是「2026-11-24 19:52:03」，列表里只显示时刻，日期放 title。 */
function promptTime(at: string): string {
  return at.length >= 19 ? at.slice(11) : at
}

/** 切到提示词页签的同时让上层重拉记录：执行中新产生的注入也能带进来。 */
function openPromptTab() {
  tab.value = 'prompt'
  emit('loadPrompts')
}

function togglePrompt(record: PromptRecord) {
  if (promptOpen.value === record.seq) {
    promptOpen.value = null
    return
  }
  promptOpen.value = record.seq
  promptView.value = 'prompt'
}

function copyPrompt(record: PromptRecord) {
  void navigator.clipboard?.writeText(record.prompt).catch(() => {})
  promptCopied.value = record.seq
  if (promptCopyTimer) window.clearTimeout(promptCopyTimer)
  promptCopyTimer = window.setTimeout(() => {
    promptCopied.value = null
  }, 1400)
}

/* ---------- 实时状态 ---------- */

function onKeydownEsc(event: KeyboardEvent) {
  if (event.key !== 'Escape') return
  if (goalOpen.value) {
    goalOpen.value = false
    return
  }
  if (traceDetail.value) closeTrace()
}

onMounted(() => {
  window.addEventListener('keydown', onKeydownEsc)
  // 刷新/关页/切到后台：先把草稿冲一次，别让防抖窗口里的字白打了。
  window.addEventListener('pagehide', onPageHide)
  // 打开页面时如果已经有选中的会话，直接读它的草稿（watch 只在变化时才触发）。
  draftTaskId = props.task?.id ?? null
  draftRole = roleKey.value
  void loadDraft(draftRole, draftTaskId)
  // 坐标条的高亮要先对一次，刷新后不会一直空着；首次进入/切回 PM 标签时
  // 面板是重新挂载的，不补这次滚动会停在最上面。
  syncActiveMark()
  void nextTick(() => {
    scrollToLatest('chat')
    window.requestAnimationFrame(() => scrollToLatest('chat'))
  })
})

onUnmounted(() => {
  if (copyTimer) window.clearTimeout(copyTimer)
  if (promptCopyTimer) window.clearTimeout(promptCopyTimer)
  window.removeEventListener('keydown', onKeydownEsc)
  window.removeEventListener('pagehide', onPageHide)
  if (flashTimer !== null) window.clearTimeout(flashTimer)
  flushDraft(draftTaskId, draftRole, true)
})

/**
 * 发送中的乐观气泡：如果服务端已经把同一条用户消息写进记录（切走再切回会重新拉取），
 * 就不要再画一遍，否则界面上会出现两条一模一样的消息。
 */
const showPending = computed(() => {
  if (!isPm.value) return false
  const pending = (props.pendingMessage ?? '').trim()
  if (!props.sending || !pending) return false
  const lastUser = [...props.messages].reverse().find((message) => message.role === 'user')
  return (lastUser?.text ?? '').trim() !== pending
})

/* ---------- 右侧坐标条：我发过的每一句话 ---------- */

/**
 * 坐标条只收「我」发出去的消息，从轨道底部往上堆叠——一列横杠就是一张
 * 「我发过的话」的目录，点哪根就跳到哪句；PM 的回复只作为悬浮卡里的一行摘要。
 */
interface RailItem {
  key: string
  /** 第几条提问，从 1 开始。 */
  order: number
  time: string
  /** 这条消息的首行，悬浮卡的标题。 */
  title: string
  /** 紧跟在后面的角色回复开头；没回复就空着。 */
  excerpt: string
  /** 回复者的显示名（PM / 开发 / 测试），悬浮卡里做标签。 */
  replyLabel: string
  /** 离轨道底边的距离（像素），越新的越靠下。 */
  bottom: number
}

/** 标题 / 摘要的字数上限：卡片里只做预览，太长反而看不出重点。 */
const RAIL_TITLE_CHARS = 96
const RAIL_EXCERPT_CHARS = 220

/** 把 Markdown 压成一行纯文本：卡片不渲染 HTML，只显示文字。 */
function compactText(text: string, max: number): string {
  const oneLine = text
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/[#>*`_~|]/g, '')
    .replace(/\s+/g, ' ')
    .trim()
  return oneLine.length > max ? `${oneLine.slice(0, max)}…` : oneLine
}

/** 取消息首行：扫一眼就知道「这句问的是什么」。 */
function firstLineOf(text: string): string {
  return (
    text
      .split('\n')
      .map((line) => line.replace(/^[\s#>\-*]+/, '').trim())
      .find(Boolean) ?? ''
  )
}

/** 当前视口里（或刚经过）的那条提问。 */
const activeKey = ref<string | null>(null)
/** 鼠标停在哪根横杠上，决定预览卡显示什么。 */
const hoverKey = ref<string | null>(null)
/** 刚跳过去的那条消息，短暂高亮落点，免得滚过去还找不到。 */
const flashKey = ref<string | null>(null)
let flashTimer: number | null = null

const railItems = computed<RailItem[]>(() => {
  const rows = chatRows.value
  const items: RailItem[] = []
  let order = 0
  rows.forEach((row, index) => {
    if (row.role !== 'user') return
    order += 1
    let reply = ''
    let replyLabel = ROLE_LABEL[roleKey.value]
    for (let i = index + 1; i < rows.length; i += 1) {
      const next = rows[i]
      if (next.role === 'user') break
      if (isAgentRole(next.role) && next.text.trim()) {
        reply = next.text
        replyLabel = chatRowLabel(next.role)
        break
      }
    }
    items.push({
      key: row.key,
      order,
      time: row.time,
      title: compactText(firstLineOf(row.text), RAIL_TITLE_CHARS) || '（图片消息）',
      excerpt: compactText(reply, RAIL_EXCERPT_CHARS),
      replyLabel,
      bottom: 0,
    })
  })
  const count = items.length
  // 从底边往上堆叠：最新一条固定在底部，提问多了就往上涨，不再拉满整条轨道；
  // 条数多到放不下时把行距收紧，保证一屏能装下全部横杠。
  const pitch = count > 60 ? 6 : count > 30 ? 8 : 10
  return items.map((item, index) => ({
    ...item,
    bottom: 10 + (count - 1 - index) * pitch,
  }))
})

const hoverItem = computed(() => railItems.value.find((item) => item.key === hoverKey.value) ?? null)

/** 预览卡的实际高度：贴着横杠摆时要靠它算上下夹紧，不然底部的卡片会跑出滚动区。 */
const hoverCardEl = ref<HTMLElement | null>(null)
const cardHeight = ref(0)

// post 时机：卡片已经挂到 DOM 上再量，第一次悬停也能量到真实高度。
watch(
  hoverKey,
  () => {
    cardHeight.value = hoverCardEl.value?.offsetHeight ?? 0
  },
  { flush: 'post' },
)

/** 预览卡中心贴着对应横杠，但上下用卡片自身的高度夹住，不跑出滚动区。 */
const hoverStyle = computed(() => {
  const bottom = Math.round(hoverItem.value?.bottom ?? 10)
  const half = Math.round(cardHeight.value / 2) + 8
  return {
    bottom: `clamp(${half}px, ${bottom}px, calc(100% - ${half}px))`,
  }
})

/**
 * 当前看到哪一条：取已经越过视口顶部的那一条；贴底就是最后一条。
 *
 * 直接在 DOM 上量，不做缓存——消息会被流式回复撑高、图片加载后撑高，
 * 缓存反而要在各种时机重算，得不偿失；这里只扫「我」的那几行。
 */
function syncActiveMark() {
  const el = scroller.value
  if (!el || tab.value !== 'chat') return
  const rows = Array.from(el.querySelectorAll<HTMLElement>('.row.r-user[data-key]'))
  if (!rows.length) {
    activeKey.value = null
    return
  }
  const top = el.getBoundingClientRect().top
  let current = rows[0].dataset.key ?? null
  for (const row of rows) {
    if (row.getBoundingClientRect().top - top <= 24) current = row.dataset.key ?? current
  }
  if (nearBottom(el)) current = rows[rows.length - 1].dataset.key ?? current
  activeKey.value = current
}

/** 滚轮落在轨道上时把滚动交给会话：24px 的窄条不该变成滚不动的死角。 */
function onRailWheel(event: WheelEvent) {
  if (event.ctrlKey) return
  const el = scroller.value
  if (!el) return
  el.scrollTop += event.deltaY
}

/** 点横杠：滚到那条消息，并短暂高亮它。 */
function jumpToMark(item: RailItem) {
  const el = scroller.value
  if (!el) return
  const rows = Array.from(el.querySelectorAll<HTMLElement>('.row.r-user[data-key]'))
  const row = rows.find((node) => node.dataset.key === item.key)
  if (!row) return
  const top = row.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop - 10
  el.scrollTo({ top: Math.max(0, top), behavior: 'smooth' })
  activeKey.value = item.key
  flashKey.value = item.key
  if (flashTimer !== null) window.clearTimeout(flashTimer)
  flashTimer = window.setTimeout(() => {
    flashKey.value = null
  }, 1800)
}

// 新消息（含切会话后整表替换）、切回对话页签：重新对一次「当前看到哪一条」。
watch(
  () => props.messages.length,
  () => {
    if (tab.value === 'chat') void nextTick(syncActiveMark)
  },
)
watch(tab, () => {
  if (tab.value === 'chat') void nextTick(syncActiveMark)
})
watch(
  () => props.task?.id,
  () => {
    hoverKey.value = null
    activeKey.value = null
  },
)

/* ---------- 滚动跟随：只有你停在底部时才跟着新数据走 ---------- */

type StreamTab = 'chat' | 'prompt'

/** 距底部多少像素内算「停在底部」，留点余量吸收亚像素误差。 */
const BOTTOM_GAP = 24

/**
 * 两个页签共用一个滚动容器，但各记各的状态：
 * 在轨迹里上翻、切去对话再切回来，两边的阅读位置都还在原处。
 */
const pinned = reactive<Record<StreamTab, boolean>>({ chat: true, prompt: true })
/** 上翻期间新到达的条数，显示在「回到最新」按钮上。 */
const unseen = reactive<Record<StreamTab, number>>({ chat: 0, prompt: 0 })
/** 离开页签时记下的位置，切回来仍在原处。 */
const savedTop = reactive<Record<StreamTab, number>>({ chat: 0, prompt: 0 })

const currentPinned = computed(() => pinned[tab.value])
const currentUnseen = computed(() => unseen[tab.value])

/** 切页签时恢复位置会触发一次 scroll，别让它把自己的记录覆盖掉。 */
let restoreGuardUntil = 0

function nearBottom(el: HTMLElement): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight <= BOTTOM_GAP
}

/**
 * 跳到最后一条。
 *
 * 新数据刚到的时候 DOM 还没更新，必须等下一拍再量 scrollHeight。
 * 用 instant 而不是 CSS 的 smooth：数据是连续到达的，动画追不上，
 * 而且滚动途中算出的「不在底部」会让跟随状态来回抖。
 * 只在 `kind` 正是当前页签时才动 DOM —— 容器只有一个，动错了会串台。
 */
function scrollToLatest(kind: StreamTab = tab.value) {
  nextTick(() => {
    const el = scroller.value
    if (!el) return
    pinned[kind] = true
    unseen[kind] = 0
    if (tab.value === kind) el.scrollTo({ top: el.scrollHeight, behavior: 'instant' })
  })
}

/**
 * 来新数据了：停在底部就跟到最后，正在往上翻就只记未读、不动你的位置。
 *
 * 另一个页签在接数据时不碰 DOM，只在它已经上翻时累计未读。
 */
function follow(kind: StreamTab, added: number) {
  if (tab.value !== kind) {
    if (!pinned[kind]) unseen[kind] += added
    return
  }
  if (pinned[kind]) scrollToLatest(kind)
  else unseen[kind] += added
}

/* ---------- 轨迹分页：内存里只有一段窗口，靠滚动方向换页 ---------- */

/** 距顶部多少像素内就预取更早的一页。 */
const TOP_GAP = 96

/** 正在请求哪一头。两个方向都可能改动窗口头部，都要把阅读位置对回去。 */
let pendingPage: 'older' | 'newer' | 'latest' | null = null
/** 翻页前记下的第一行可见轨迹，换完窗口后按它把位置对回来。 */
let anchorKey: string | null = null
let anchorOffset = 0

function captureTraceAnchor() {
  const el = scroller.value
  if (!el) return
  const top = el.getBoundingClientRect().top
  anchorKey = null
  for (const row of Array.from(el.querySelectorAll<HTMLElement>('[data-key]'))) {
    const box = row.getBoundingClientRect()
    if (box.bottom > top + 1) {
      anchorKey = row.dataset.key ?? null
      anchorOffset = box.top - top
      return
    }
  }
}

function restoreTraceAnchor() {
  const key = anchorKey
  anchorKey = null
  if (!key) return
  void nextTick(() => {
    const el = scroller.value
    if (!el) return
    const row = el.querySelector<HTMLElement>(`[data-key="${key}"]`)
    if (!row) return
    const delta = row.getBoundingClientRect().top - el.getBoundingClientRect().top - anchorOffset
    if (delta) el.scrollTo({ top: el.scrollTop + delta, behavior: 'instant' })
  })
}

/** 请求一页；超时兜底清掉标记，别让一次失败的请求把后续实时事件当成翻页。 */
function requestPage(dir: 'older' | 'newer') {
  if (props.traceLoading) return
  pendingPage = dir
  window.setTimeout(() => {
    if (pendingPage === dir) pendingPage = null
  }, 5000)
  // 向上插、向下追加同时从另一头丢数据，两种情况都可能让视口内容整体位移。
  captureTraceAnchor()
  if (dir === 'older') emit('traceOlder')
  else emit('traceNewer')
}

function maybePageTrace(el: HTMLElement, atBottom: boolean) {
  if (props.traceLoading) return
  if (el.scrollTop <= TOP_GAP) {
    if (traceHasOlder.value) requestPage('older')
    return
  }
  if (atBottom && traceHasNewer.value) requestPage('newer')
}

/**
 * 「回到最新」：窗口本身就不在尾部时，先让上层取最后一页再滚到底。
 *
 * 只在本窗口里滚到底是不够的——最新的那些行根本还没加载进内存。
 */
function jumpToLatest() {
  if (tab.value === 'chat' && traceHasNewer.value) {
    if (props.traceLoading) return
    pendingPage = 'latest'
    window.setTimeout(() => {
      if (pendingPage === 'latest') pendingPage = null
    }, 5000)
    emit('traceLatest')
    return
  }
  scrollToLatest()
}

function onStreamScroll() {
  const el = scroller.value
  if (!el || performance.now() < restoreGuardUntil) return
  const kind = tab.value
  const atBottom = nearBottom(el)
  pinned[kind] = atBottom
  if (atBottom) unseen[kind] = 0
  else savedTop[kind] = el.scrollTop
  if (kind === 'chat') {
    syncActiveMark()
    maybePageTrace(el, atBottom)
  }
}

// 对话：新消息只在停在底部时跟随，上翻看历史时不打断（PM 的 chat.jsonl）。
watch(
  () => props.messages.length,
  (length, previous) => {
    if (!isPm.value) return
    follow('chat', Math.max(0, length - (previous ?? 0)))
  },
)
// 角色 transcript 新增条目（折叠轮次/气泡）或流式增量到达时同样跟随末尾。
watch(
  () => [
    snapshot.value?.transcript?.length ?? 0,
    props.liveText ?? '',
    props.liveThought ?? '',
  ],
  (next, previous) => {
    const before = previous ?? []
    const entriesAdded = Number(next[0] ?? 0) - Number(before[0] ?? 0)
    // PM 页签不直接渲染流式增量（由 chat.jsonl / 轮次折叠承接），别把增量算成新行。
    const liveAdded =
      !isPm.value &&
      (String(next[1] ?? '').length > String(before[1] ?? '').length ||
        String(next[2] ?? '').length > String(before[2] ?? '').length)
    const added = entriesAdded + (liveAdded ? 1 : 0)
    if (added > 0) follow('chat', added)
  },
)
/**
 * 轨迹窗口换了内容：实时追加要跟随；分页则不动阅读位置。
 *
 * 向后翻（向上滚）还要把锚点行对回原来的屏幕位置——新数据插在上面，
 * 不补偿的话视口会直接跳到几百行以前。
 */
watch(
  () => props.events,
  (next, previous) => {
    const prevList = previous ?? []
    const added = next.length - prevList.length
    if (pendingPage) {
      const dir = pendingPage
      pendingPage = null
      if (dir === 'latest') scrollToLatest('chat')
      else restoreTraceAnchor()
      return
    }
    if (added > 0) {
      follow('chat', added)
      return
    }
    // 满窗口时的实时追加：尾部多一条、头部少一条，长度不变但仍算新事件。
    if (added === 0 && next.length && prevList.length) {
      const prevLast = prevList[prevList.length - 1]?.seq
      const last = next[next.length - 1]?.seq
      if (typeof prevLast === 'number' && typeof last === 'number' && last > prevLast) {
        follow('chat', last - prevLast)
      }
    }
  },
)
// 自己刚发出的消息：属于你主动触发的，直接跟到最后（发出去却看不见才怪）。
watch(
  () => props.pendingMessage,
  (value) => {
    if (!isPm.value || !value || tab.value !== 'chat') return
    scrollToLatest('chat')
  },
)
const viewKey = computed(() => (props.task?.id ? `${roleKey.value}:${props.task.id}` : ''))
watch(
  viewKey,
  () => {
    // 切走先把旧会话/角色没落库的内容冲掉（防抖窗口里可能还有字），再换成新草稿。
    flushDraft(draftTaskId, draftRole)
    draftTaskId = props.task?.id ?? null
    draftRole = roleKey.value
    void loadDraft(draftRole, draftTaskId)
    tab.value = 'chat'
    traceDetail.value = null
    clearOpenState()
    pendingPage = null
    anchorKey = null
    hoverKey.value = null
    activeKey.value = null
    // 换会话/角色等于换了信息流：重新从「停在底部」开始。
    pinned.chat = true
    pinned.prompt = true
    unseen.chat = 0
    unseen.prompt = 0
    savedTop.chat = 0
    savedTop.prompt = 0
    // 待发送的图片跟着各自会话的草稿走，由 `loadDraft` 还原，这里不再统一清空。
    scrollToLatest('chat')
  },
)
watch(tab, (next) => {
  // 停在底部就跳到最新；上翻过则恢复离开时的位置。
  if (pinned[next]) {
    scrollToLatest(next)
    return
  }
  nextTick(() => {
    const el = scroller.value
    if (!el) return
    el.scrollTo({ top: savedTop[next], behavior: 'instant' })
    restoreGuardUntil = performance.now() + 200
  })
})

function send() {
  // 上传还没回来就发，消息会先跑、图后到，PM 收到的就是一条「没有图」的消息。
  if (uploading.value > 0) return
  const text = draft.value.trim()
  const images = isPm.value ? draftImages.value.map((item) => item.path) : []
  // 纯图片消息是合法的：有图就允许发送；开发/测试窗口只发文字。
  if ((!text && !images.length) || !props.task) return
  // PM 窗口里选 /compact 原生命令：路由到框架的压缩接口（走门禁/事件/压缩后规则补发），
  // 不能当普通聊天发进 /chat——那会把 /compact 记成一条用户需求消息。
  if (isPm.value && /^\/compact(?:\s|$)/.test(text)) {
    emit('compact', compactTarget.value)
  } else {
    emit('send', text, images)
  }
  // 发出去了：输入框与库里那份草稿同步清空，重开页面不该再冒出来。
  const id = draftTaskId
  const role = draftRole
  draft.value = ''
  draftImages.value = []
  if (id) {
    const key = draftKeyOf(role, id)
    draftCache.delete(key)
    if (draftTimer) {
      window.clearTimeout(draftTimer)
      draftTimer = null
    }
    savedKey = key
    savedText = ''
    savedImages = ''
    if (role === 'pm') void api.saveChatDraft(id, '', [])
  }
}

const slashCommands = computed<SlashCommand[]>(() => {
  const snap = snapshot.value
  if (snap?.commands?.length) return snap.commands
  if (snap?.availableCommands?.length) return snap.availableCommands
  return props.slashCommands ?? []
})
const slashIndex = ref(0)
const slashOpen = computed(() => {
  const value = draft.value
  return value.startsWith('/') && !value.includes(' ') && !value.includes('\n')
})
const slashMatches = computed(() => {
  const query = draft.value.slice(1).toLowerCase()
  return slashCommands.value
    .filter((cmd) => cmd.name.toLowerCase().includes(query))
    .slice(0, 8)
})

/* ---------- 角色会话级配置 / 模式 ---------- */

function asConfigString(value: unknown): string {
  return typeof value === 'string' ? value : String(value ?? '')
}

function onConfigChange(configId: string, event: Event) {
  const value = (event.target as HTMLSelectElement).value
  emit('config', { configId, value })
}

function onModeChange(event: Event) {
  const modeId = (event.target as HTMLSelectElement).value
  if (modeId) emit('config', { modeId })
}

function pickSlashCommand(cmd: SlashCommand) {
  const hint = cmd.input?.hint
  draft.value = hint ? `/${cmd.name} ` : `/${cmd.name}`
  slashIndex.value = 0
  const el = textareaRef.value
  if (el) {
    el.focus()
    void nextTick(() => el.setSelectionRange(draft.value.length, draft.value.length))
  }
  if (!hint) send()
}

function onKeydown(event: KeyboardEvent) {
  if (slashOpen.value && slashMatches.value.length) {
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      slashIndex.value = (slashIndex.value + 1) % slashMatches.value.length
      return
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault()
      slashIndex.value =
        (slashIndex.value - 1 + slashMatches.value.length) % slashMatches.value.length
      return
    }
    if (event.key === 'Tab' || (event.key === 'Enter' && draft.value.length > 1)) {
      event.preventDefault()
      const picked = slashMatches.value[slashIndex.value] ?? slashMatches.value[0]
      if (picked) pickSlashCommand(picked)
      return
    }
  }
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault()
    send()
  }
}
</script>

<template>
  <section class="chat">
    <!-- 角色调用流程：一行显示「现在轮到谁、在做什么」，任何页签都可见 -->
    <div v-if="task" class="flow-strip" :title="`当前：${flowCurrent}`">
      <span class="flow-now">当前：{{ flowCurrent }}</span>
      <span class="flow-sep"></span>
      <template v-for="(node, index) in flowNodes" :key="node.key">
        <span
          class="flow-node"
          :class="{ current: node.key === flowStage, seen: node.count > 0 }"
          :title="node.count ? `${node.sub}：${node.count} 次提示词注入` : node.sub"
        >{{ node.label }}</span>
        <span v-if="index < flowNodes.length - 1" class="flow-arrow">→</span>
      </template>
    </div>

    <div class="chat-tabs">
      <button type="button" class="ctab" :class="{ on: tab === 'chat' }" @click="tab = 'chat'">
        对话 <span class="n">{{ counts.chat }}</span>
      </button>
      <button
        type="button"
        class="ctab"
        :class="{ on: tab === 'prompt' }"
        title="框架注入给 agent 的提示词记录"
        @click="openPromptTab"
      >
        提示词 <span class="n">{{ counts.prompt }}</span>
      </button>
      <span class="spacer"></span>
      <template v-if="snapshot?.modes?.length">
        <select
          class="role-select"
          :value="snapshot.currentMode ?? ''"
          title="会话模式"
          @change="onModeChange"
        >
          <option v-for="mode in snapshot.modes" :key="mode.id" :value="mode.id">
            {{ mode.name }}
          </option>
        </select>
      </template>
      <template v-for="opt in snapshot?.configOptions ?? []" :key="opt.id">
        <select
          v-if="opt.options?.length"
          class="role-select"
          :value="asConfigString(opt.currentValue)"
          :title="opt.name"
          @change="onConfigChange(opt.id, $event)"
        >
          <option v-for="choice in opt.options" :key="choice.value" :value="choice.value">
            {{ choice.name || choice.value }}
          </option>
        </select>
      </template>
      <span v-if="queuedCount" class="chat-queued" title="排队等待执行的消息条数">
        排队 {{ queuedCount }}
      </span>
      <span v-if="usageText" class="chat-usage" :title="`${roleLabel} 当前上下文用量`">
        上下文 {{ usageText }}
      </span>
      <span v-if="roleRunning" class="live-chip"><i></i>执行中</span>
      <button
        type="button"
        class="btn ghost small chat-head-btn"
        :disabled="Boolean(roleLoading)"
        title="重新拉取当前角色的会话状态与记录"
        @click="emit('refresh')"
      >
        刷新
      </button>
      <button
        type="button"
        class="btn ghost small chat-head-btn"
        :disabled="!task"
        title="放弃当前会话记忆，下一次新建全新 ACP 会话并重新下发角色规则"
        @click="emit('newSession')"
      >
        新会话
      </button>
    </div>

    <div v-if="snapshot?.error && snapshot?.status === 'error'" class="role-session-error">
      {{ snapshot.error }}
    </div>

    <div class="stream-wrap" :class="{ 'has-rail': tab === 'chat' && railItems.length }">
      <div ref="scroller" class="stream" @scroll.passive="onStreamScroll">
        <div v-if="!task" class="placeholder">
          <h2>选择一个会话，或新建一个</h2>
          <p>左边是会话，中间是对话与轨迹，右边看遥测和文件。</p>
        </div>

        <!-- 提示词：框架注入给 agent 的完整提示词，一行一次注入，点开看全文与变量 -->
        <template v-else-if="tab === 'prompt'">

          <div class="prompt-toolbar">
            <div class="pseg" role="group" aria-label="按角色筛选">
              <button type="button" :class="{ on: promptRole === 'all' }" @click="promptRole = 'all'">全部</button>
              <button type="button" :class="{ on: promptRole === 'pm' }" @click="promptRole = 'pm'">PM</button>
              <button type="button" :class="{ on: promptRole === 'dev' }" @click="promptRole = 'dev'">DEV</button>
              <button type="button" :class="{ on: promptRole === 'test' }" @click="promptRole = 'test'">TEST</button>
            </div>
            <div v-if="promptCliOptions.length" class="pseg" role="group" aria-label="按 CLI 筛选">
              <button type="button" :class="{ on: promptCli === 'all' }" @click="promptCli = 'all'">全部 CLI</button>
              <button
                v-for="cli in promptCliOptions"
                :key="cli"
                type="button"
                :class="{ on: promptCli === cli }"
                @click="promptCli = cli"
              >
                {{ cli }}
              </button>
            </div>
            <button
              type="button"
              class="prompt-refresh"
              :disabled="promptLoading"
              title="重新拉取注入记录（执行中的新注入也会带进来）"
              @click="emit('loadPrompts')"
            >
              {{ promptLoading ? '加载中…' : '刷新' }}
            </button>
            <label class="prompt-search">
              <svg viewBox="0 0 24 24" class="i"><circle cx="11" cy="11" r="7" /><path d="m21 21-4.3-4.3" /></svg>
              <input v-model="promptQuery" type="text" placeholder="搜索模板名 / 提示词内容…">
            </label>
          </div>

          <div v-if="!promptRows.length && !promptLoading" class="placeholder">
            <h2>{{ promptRecords.length ? '没有匹配的提示词记录' : '还没有提示词记录' }}</h2>
            <p>
              {{
                promptRecords.length
                  ? '换个筛选条件试试。'
                  : '框架每次给 PM / 开发 / 测试注入提示词都会在这里留档，跑一轮后回来看。'
              }}
            </p>
          </div>
          <div v-else class="prompt-list">
            <div
              v-for="record in promptRows"
              :key="record.seq"
              class="prompt-rec"
              :class="{ open: promptOpen === record.seq }"
            >
              <div
                class="prompt-head"
                role="button"
                tabindex="0"
                :title="`${record.at} · 阶段 ${record.stage} · 点击${promptOpen === record.seq ? '收起' : '展开'}`"
                @click="togglePrompt(record)"
                @keydown.enter.prevent="togglePrompt(record)"
                @keydown.space.prevent="togglePrompt(record)"
              >
                <span class="prompt-time">{{ promptTime(record.at) }}</span>
                <span class="trace-agent" :class="record.role">{{ record.role === 'pm' ? 'PM' : record.role === 'dev' ? 'DEV' : 'TEST' }}</span>
                <span class="prompt-cli">{{ record.cli }}</span>
                <span class="prompt-tpl">{{ record.template }}</span>
                <span class="prompt-summary">{{ promptSummary(record) }}</span>
                <span class="prompt-meta">{{ record.chars }} 字 · #{{ record.seq }}</span>
                <svg viewBox="0 0 24 24" class="i prompt-chev"><path d="m6 9 6 6 6-6" /></svg>
              </div>
              <div v-if="promptOpen === record.seq" class="prompt-body">
                <div v-if="record.vars.length && promptView === 'prompt'" class="prompt-vars">
                  <span
                    v-for="[key, value] in record.vars"
                    :key="key"
                    class="prompt-var"
                    :title="value"
                  >
                    <b>{{ key }}</b>
                    <span>{{ value }}</span>
                  </span>
                </div>
                <div class="prompt-box">
                  <div class="prompt-box-bar">
                    <span class="label">{{ promptView === 'prompt' ? '渲染后的完整提示词' : '注入变量' }}</span>
                    <span class="count">{{ record.chars }} 字符</span>
                    <span class="spacer"></span>
                    <div class="pseg" role="group" aria-label="切换视图">
                      <button type="button" :class="{ on: promptView === 'prompt' }" @click="promptView = 'prompt'">全文</button>
                      <button type="button" :class="{ on: promptView === 'vars' }" @click="promptView = 'vars'">注入变量</button>
                    </div>
                    <button
                      type="button"
                      class="prompt-copy"
                      :class="{ copied: promptCopied === record.seq }"
                      @click.stop="copyPrompt(record)"
                    >
                      {{ promptCopied === record.seq ? '已复制' : '复制' }}
                    </button>
                  </div>
                  <pre v-if="promptView === 'prompt'" class="prompt-pre">{{ record.prompt }}</pre>
                  <div v-else class="prompt-vars-view">
                    <div v-for="[key, value] in record.vars" :key="key" class="prompt-kv">
                      <div class="k">{{ key }}</div>
                      <div class="v">{{ value }}</div>
                    </div>
                    <p v-if="!record.vars.length" class="prompt-kv-empty">这条记录没有留档变量（如压缩指令）。</p>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </template>

        <!-- 对话与轨迹合并成一条流：用户消息、角色回复、工具动作与系统事件按时间交错 -->
        <template v-else>
          <div v-if="!feedRows.length" class="placeholder">
            <template v-if="isPm">
              <h2>和项目经理聊聊你的需求</h2>
              <p>例如：做一个单文件网页版待办清单，双击就能用，数据存本地。</p>
              <p class="hint">聊清楚后直接说「开始做吧」，需要改代码时 PM 会交给开发。</p>
            </template>
            <template v-else>
              <h2>{{ roleLoading ? `正在加载${roleLabel}会话…` : `还没有和${roleLabel}聊过` }}</h2>
              <p>可以直接在这里发消息，或输入 <kbd>/</kbd> 使用该角色的原生命令。</p>
              <p class="hint">思考和工具调用按轮折叠，框架事件与回复按时间顺序直接显示。</p>
            </template>
          </div>

          <button
            v-if="traceHasOlder"
            type="button"
            class="trace-more"
            :disabled="traceLoading"
            @click="requestPage('older')"
          >
            {{ traceLoading ? '正在加载更早的轨迹…' : '向上滚动加载更早的轨迹' }}
          </button>

          <template v-for="item in feedRows" :key="item.key">
            <template v-if="item.kind === 'chat'">
              <!-- 对话：用户 / 当前角色 agent -->
              <div
                v-if="item.row.role === 'user' || isAgentRole(item.row.role)"
                class="row"
                :class="[`r-${item.row.role}`, { flash: flashKey === item.row.key }]"
                :data-key="item.row.key"
              >
                <span class="gut">{{ item.row.time }}</span>
                <span class="spine"><span class="avatar" :class="item.row.role">{{ chatRowLabel(item.row.role) }}</span></span>
                <div class="cont">
                  <div class="row-head">
                    <b :class="item.row.role">{{ chatRowLabel(item.row.role) }}</b>
                    <span class="tag">{{ item.row.role === 'user' ? 'user' : 'assistant' }}</span>
                    <span v-if="item.row.stage" class="tag">{{ item.row.stage }}</span>
                    <time>{{ item.row.time }}</time>
                  </div>
                  <div class="bubble" :class="item.row.role">
                    <div v-if="item.row.text.trim()" class="text markdown" v-html="renderMarkdown(item.row.text)"></div>
                    <!-- 粘贴的图片：缩略图点开看大图，PM 那边是 read 同一份文件 -->
                    <div v-if="item.row.images.length" class="msg-images">
                      <button
                        v-for="image in item.row.images"
                        :key="image"
                        type="button"
                        class="msg-image"
                        :title="`查看原图：${baseName(image)}`"
                        @click="emit('openImage', image)"
                      >
                        <img :src="imageUrl(image)" :alt="baseName(image)" loading="lazy" />
                      </button>
                    </div>
                  </div>
                  <!-- 消息附件：项目内文件点开走 /api/file/...，会话文档弹预览 -->
                  <div v-if="item.row.files.length" class="msg-files">
                    <template v-for="file in item.row.files" :key="file">
                      <a
                        v-if="isProjectFile(file)"
                        class="msg-file"
                        :href="previewUrl(file)"
                        target="_blank"
                        rel="noreferrer"
                        :title="previewUrl(file)"
                      >
                        <FileIcon :path="attachmentPath(file)" />
                        <span>{{ baseName(file) }}</span>
                      </a>
                      <button
                        v-else
                        type="button"
                        class="msg-file"
                        :title="`预览 ${file}`"
                        @click="emit('openFile', file)"
                      >
                        <FileIcon :path="file" />
                        <span>{{ baseName(file) }}</span>
                      </button>
                    </template>
                  </div>
                </div>
              </div>

              <!-- 复审报告 -->
              <div v-else-if="item.row.role === 'report'" class="row r-report">
                <span class="gut">{{ item.row.time }}</span>
                <span class="spine"><span class="avatar report">
                  <svg viewBox="0 0 24 24" class="i"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z" /><path d="M14 3v5h5" /></svg>
                </span></span>
                <div class="cont">
                  <div class="row-head">
                    <b class="report">PM · 审查报告</b>
                    <span class="tag">review</span>
                    <time>{{ item.row.time }}</time>
                  </div>
                  <div class="report-card">
                    <div class="text markdown" v-html="renderMarkdown(item.row.text)"></div>
                  </div>
                </div>
              </div>

              <!-- 事件 -->
              <div v-else class="row r-evt">
                <span class="gut">{{ item.row.time }}</span>
                <span class="spine"><span class="avatar evt-dot"><i></i></span></span>
                <div class="cont">
                  <div class="evt-line">
                    <span class="evt-kind">事件</span>
                    <span class="evt-text">{{ item.row.text }}</span>
                    <time>{{ item.row.time }}</time>
                  </div>
                  <!-- 事件附件：原型页面按钮，href 是 /api/file/<相对项目根的路径> -->
                  <div v-if="item.row.files.length" class="msg-files">
                    <template v-for="file in item.row.files" :key="file">
                      <a
                        v-if="isProjectFile(file)"
                        class="msg-file"
                        :href="previewUrl(file)"
                        target="_blank"
                        rel="noreferrer"
                        :title="previewUrl(file)"
                      >
                        <FileIcon :path="attachmentPath(file)" />
                        <span>{{ baseName(file) }}</span>
                      </a>
                      <button
                        v-else
                        type="button"
                        class="msg-file"
                        :title="`预览 ${file}`"
                        @click="emit('openFile', file)"
                      >
                        <FileIcon :path="file" />
                        <span>{{ baseName(file) }}</span>
                      </button>
                    </template>
                  </div>
                </div>
              </div>
            </template>

            <!-- 角色过程：一轮一折叠，默认收起；展开后每条思考/调用还可再展开详情 -->
            <div
              v-else-if="item.kind === 'turn'"
              class="row r-turn"
              :class="[item.row.agent, item.row.state, { open: isTurnOpen(item.row.key) }]"
              :data-key="item.row.key"
            >
              <span class="gut">{{ item.row.time }}</span>
              <span class="spine">
                <span class="avatar evt-dot" :class="item.row.agent"><i></i></span>
              </span>
              <div class="cont">
                <button
                  type="button"
                  class="turn-toggle"
                  :aria-expanded="isTurnOpen(item.row.key)"
                  :title="isTurnOpen(item.row.key) ? '收起这一轮的思考和调用' : '展开这一轮的思考和调用'"
                  @click="toggleTurn(item.row.key)"
                >
                  <span class="turn-chev" :class="{ open: isTurnOpen(item.row.key) }" aria-hidden="true">›</span>
                  <span class="turn-summary">{{ item.row.summary }}</span>
                </button>
                <div v-if="isTurnOpen(item.row.key)" class="turn-steps">
                  <div
                    v-for="step in item.row.steps"
                    :key="step.key"
                    class="turn-step"
                    :class="[step.kind, step.agent]"
                  >
                    <button
                      v-if="step.detail"
                      type="button"
                      class="turn-step-head"
                      :aria-expanded="isStepOpen(item.row.key, step)"
                      @click="toggleStep(item.row.key, step)"
                    >
                      <span
                        class="turn-chev small"
                        :class="{ open: isStepOpen(item.row.key, step) }"
                        aria-hidden="true"
                      >›</span>
                      <span class="turn-step-text">{{ step.text }}</span>
                    </button>
                    <div v-else class="turn-step-head plain">
                      <span class="turn-step-dot" aria-hidden="true"></span>
                      <span class="turn-step-text">{{ step.text }}</span>
                    </div>
                    <div
                      v-if="step.detail && isStepOpen(item.row.key, step)"
                      class="turn-step-detail-wrap"
                    >
                      <div class="turn-step-detail-label">{{ step.detailLabel || '详情' }}</div>
                      <pre class="turn-step-detail">{{ step.detail }}</pre>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <!-- 框架事件（阶段 / 系统通知 / 警告）：不可折叠，和聊天交错直接展示，点开看详情 -->
            <div
              v-else
              class="row r-trace"
              :class="[item.row.kind, { fail: item.row.text.includes('失败') }]"
              :data-key="item.row.key"
              role="button"
              tabindex="0"
              :title="`${item.row.time} · 点击查看这条轨迹的完整内容`"
              @click="openTrace(item.row)"
              @keydown.enter.prevent="openTrace(item.row)"
              @keydown.space.prevent="openTrace(item.row)"
            >
              <span class="gut">{{ item.row.time }}</span>
              <span class="spine">
                <span class="avatar evt-dot" :class="item.row.agent === 'frame' ? item.row.kind : item.row.agent"><i></i></span>
              </span>
              <div class="cont">
                <div class="row-head">
                  <span class="trace-agent" :class="item.row.agent">{{ agentLabel(item.row.agent) }}</span>
                  <span class="tag">{{ kindLabel(item.row.kind) }}</span>
                  <time>{{ item.row.time }}</time>
                </div>
                <div class="trace-inline-text">{{ item.row.text }}</div>
              </div>
            </div>
          </template>

          <button
            v-if="traceHasNewer"
            type="button"
            class="trace-more"
            :disabled="traceLoading"
            @click="requestPage('newer')"
          >
            {{ traceLoading ? '正在加载更新的轨迹…' : '向下滚动加载更新的轨迹' }}
          </button>

          <!-- 角色会话实时输出（开发 / 测试）：与 PM 回复使用同一套时间轴和气泡 -->
          <template v-if="!isPm">
            <div v-if="(liveThought ?? '').trim()" class="row r-trace live">
              <span class="gut">now</span>
              <span class="spine">
                <span class="avatar evt-dot" :class="roleKey"><i></i></span>
              </span>
              <div class="cont">
                <div class="row-head">
                  <span class="trace-agent" :class="roleKey">{{ agentLabel(roleKey) }}</span>
                  <span class="tag">{{ kindLabel('thought') }}</span>
                  <time>思考中…</time>
                </div>
                <div class="trace-inline-text live-thought">{{ liveThought }}</div>
              </div>
            </div>
            <div v-if="(liveText ?? '').trim()" class="row" :class="`r-${roleKey}`">
              <span class="gut">now</span>
              <span class="spine">
                <span class="avatar" :class="roleKey">{{ roleLabel }}</span>
              </span>
              <div class="cont">
                <div class="row-head">
                  <b :class="roleKey">{{ roleLabel }}</b>
                  <span class="tag">assistant</span>
                  <time>回复中…</time>
                </div>
                <div class="bubble" :class="roleKey">
                  <div class="text markdown" v-html="renderMarkdown(liveText ?? '')"></div>
                </div>
              </div>
            </div>
            <div
              v-if="roleRunning && !(liveText ?? '').trim() && !(liveThought ?? '').trim()"
              class="row"
              :class="`r-${roleKey}`"
            >
              <span class="gut">now</span>
              <span class="spine">
                <span class="avatar typing" :class="roleKey">
                  <span></span><span></span><span></span>
                </span>
              </span>
              <div class="cont">
                <div class="tool-line muted">{{ roleLabel }} 正在处理…</div>
              </div>
            </div>
          </template>

        <!-- 发送中的消息 -->
          <div v-if="showPending" class="row r-user">
          <span class="gut">now</span>
          <span class="spine"><span class="avatar user">你</span></span>
          <div class="cont">
            <div class="row-head"><b class="user">你</b><span class="tag">user</span><time>发送中</time></div>
            <div class="bubble user">
              <div class="text markdown" v-html="renderMarkdown(pendingMessage ?? '')"></div>
            </div>
          </div>
        </div>

        <!-- PM 思考中 -->
          <div v-if="isPm && (sending || task?.chatRunning)" class="row r-pm">
          <span class="gut">now</span>
          <span class="spine"><span class="avatar pm typing"><span></span><span></span><span></span></span></span>
          <div class="cont">
            <div class="tool-line muted">PM 正在思考…</div>
          </div>
        </div>

          <div v-if="canRetry" class="retry-row">
            <span>{{ pendingStopped ? '这一轮回复已被停止（用户中断）。' : 'PM 没有回复这条消息，可能已被中断。' }}</span>
            <button type="button" class="btn ghost small" @click="emit('retry')">
              重试 PM 回复
            </button>
          </div>
        </template>
      </div>

      <!-- 右侧坐标条：我发过的每一句话从底部往上堆成一列横杠；悬停看预览，点一下跳过去 -->
      <div
        v-if="tab === 'chat' && railItems.length"
        class="chat-rail"
        :class="{ dense: railItems.length > 40 }"
        role="navigation"
        aria-label="我的提问坐标"
        @wheel.passive="onRailWheel"
      >
        <button
          v-for="item in railItems"
          :key="item.key"
          type="button"
          class="rail-mark"
          :class="{ on: activeKey === item.key, hover: hoverKey === item.key, flash: flashKey === item.key }"
          :style="{ bottom: `${item.bottom}px` }"
          :aria-label="`第 ${item.order} 条提问：${item.title}`"
          @mouseenter="hoverKey = item.key"
          @focus="hoverKey = item.key"
          @mouseleave="hoverKey = null"
          @blur="hoverKey = null"
          @click="jumpToMark(item)"
        ></button>
        <div v-if="hoverItem" ref="hoverCardEl" class="rail-card" :style="hoverStyle" aria-hidden="true">
          <div class="rail-card-head">
            <span class="rail-card-order">第 {{ hoverItem.order }} 条提问</span>
            <time>{{ hoverItem.time }}</time>
          </div>
          <p class="rail-card-title">{{ hoverItem.title }}</p>
          <p v-if="hoverItem.excerpt" class="rail-card-excerpt">
            <span class="rail-card-tag">{{ hoverItem.replyLabel }}</span>{{ hoverItem.excerpt }}
          </p>
          <span class="rail-card-hint">点击跳到这条消息</span>
        </div>
      </div>

      <!-- 回到最新：往上翻离开底部时出现，对话与轨迹共用 -->
      <button
        v-if="task && !currentPinned"
        type="button"
        class="to-bottom"
        @click="jumpToLatest()"
      >
        <svg viewBox="0 0 24 24" class="i"><path d="M12 5v13M6 12l6 6 6-6" /></svg>
        <span>回到最新</span>
        <span v-if="currentUnseen" class="n">
          {{ currentUnseen > 99 ? '99+' : currentUnseen }}
        </span>
      </button>
    </div>

    <!-- 轨迹详情：行内只有一行，完整命令 / 路径在这里看，可复制 -->
    <div v-if="traceDetail" class="trace-modal-mask" @click.self="closeTrace">
      <section class="trace-modal" role="dialog" aria-modal="true" aria-label="轨迹详情">
        <header class="trace-modal-head">
          <div class="trace-modal-title">
            <span class="trace-modal-kicker">轨迹详情</span>
            <h3>
              <span class="trace-agent" :class="traceDetail.agent">
                {{ agentLabel(traceDetail.agent) }}
              </span>
              <span class="tag">{{ kindLabel(traceDetail.kind) }}</span>
              <span class="trace-modal-time">{{ traceDetail.time }}</span>
            </h3>
          </div>
          <div class="trace-modal-actions">
            <button type="button" class="btn ghost small" @click="copyTrace">
              {{ copied ? '已复制' : '复制' }}
            </button>
            <button type="button" class="btn ghost small" @click="closeTrace">关闭</button>
          </div>
        </header>
        <div class="trace-modal-body">
          <template v-if="traceDetail.detail">
            <p class="trace-modal-label">描述</p>
            <pre class="trace-modal-human">{{ traceDetail.text }}</pre>
            <p class="trace-modal-label">{{ traceDetail.detailLabel ?? '命令' }}</p>
            <pre>{{ traceDetail.detail }}</pre>
          </template>
          <pre v-else>{{ traceDetail.text }}</pre>
        </div>
      </section>
    </div>

    <div class="composer">
      <div v-if="slashOpen && slashMatches.length" class="slash-menu">
        <button
          v-for="(cmd, i) in slashMatches"
          :key="cmd.name"
          type="button"
          class="slash-item"
          :class="{ active: i === slashIndex }"
          @mousedown.prevent="pickSlashCommand(cmd)"
        >
          <span class="slash-name">/{{ cmd.name }}</span>
          <span class="slash-desc">{{ cmd.description }}</span>
          <em v-if="cmd.input?.hint">{{ cmd.input.hint }}</em>
        </button>
      </div>
      <p v-if="queueHint" class="composer-lock">
        <svg viewBox="0 0 24 24" class="i"><circle cx="12" cy="12" r="9" /><path d="M12 11v5M12 8v.5" /></svg>
        {{ queueHint }}
      </p>
      <div
        class="composer-box"
        :class="{ dragging }"
        @dragover.prevent="dragging = true"
        @dragleave.prevent="dragging = false"
        @drop="onDrop"
      >
        <!-- 待发送的图片：粘贴/拖拽后立刻上传落盘，这里只是缩略图与删除入口 -->
        <div v-if="draftImages.length || uploading" class="draft-images">
          <div v-for="image in draftImages" :key="image.key" class="draft-image">
            <img :src="image.url" :alt="image.name" />
            <button
              type="button"
              class="draft-image-x"
              :title="`移除 ${image.name}`"
              @click="removeDraftImage(image.key)"
            >
              ×
            </button>
          </div>
          <div v-if="uploading" class="draft-image uploading">上传中…</div>
        </div>
        <textarea
          ref="textareaRef"
          v-model="draft"
          rows="1"
          :disabled="!task"
          :placeholder="composerPlaceholder"
          @keydown="onKeydown"
          @paste="onPaste"
        ></textarea>
        <div class="composer-tools">
          <!-- 会话级模型切换：PM / 开发 / 测试共用同一份任务级配置入口 -->
          <SessionAgents
            :task="task"
            :pm-busy="pmRunning"
            :dev-busy="devRunning"
            :pm-ready="pmReady"
            :compacting-pm="compactingPm"
            :compacting-dev="compactingDev"
            @saved="emit('agentsSaved', $event)"
            @refreshed="emit('taskRefreshed', $event)"
            @compact="emit('compact', $event)"
          />
          <!-- 三个角色共用：压缩当前标签页对应角色的会话上下文 -->
          <button
            type="button"
            class="composer-compact"
            :class="{ busy: compactBusy }"
            :disabled="compactDisabled"
            :title="compactTitle"
            @click="emit('compact', compactTarget)"
          >
            <span v-if="compactBusy" class="compact-spin"></span>
            <svg v-else viewBox="0 0 24 24" class="i">
              <path d="M4 12h6M14 12h6M10 8l-3 4 3 4M14 8l3 4-3 4" />
            </svg>
            <span class="compact-label">{{ compactBusy ? '压缩中…' : '压缩' }}</span>
          </button>
          <!-- 目标模式：点开后填目标，PM 自己设计并一直推进到达成为止 -->
          <button
            type="button"
            class="composer-goal"
            :class="{ active: goalActive }"
            :disabled="goalDisabled"
            :title="goalTitle"
            @click="openGoalDialog"
          >
            <svg viewBox="0 0 24 24" class="i">
              <circle cx="12" cy="12" r="8.5" />
              <circle cx="12" cy="12" r="4" />
              <circle cx="12" cy="12" r="0.6" fill="currentColor" />
            </svg>
            <span class="goal-label">{{ goalLabel }}</span>
          </button>
          <!-- 一个按钮两种状态：当前角色在跑 = 停止，空闲 = 发送；发送始终可按 Enter -->
          <button
            v-if="canStop"
            type="button"
            class="send is-stop"
            :title="stopTitle"
            @click="emit('stop')"
          >
            <svg viewBox="0 0 24 24" class="i" fill="currentColor" stroke="none">
              <rect x="7" y="7" width="10" height="10" rx="1.5" />
            </svg>
          </button>
          <button
            v-else
            type="button"
            class="send"
            :disabled="(!draft.trim() && !(isPm && draftImages.length)) || !task || uploading > 0"
            @click="send"
          >
            <svg viewBox="0 0 24 24" class="i"><path d="M4.5 12l15-7.5-4 15-4-5.5-7-2z" /></svg>
          </button>
        </div>
      </div>
      <p class="composer-hint">
        <template v-if="isPm">
          <kbd>Enter</kbd> 发送 · <kbd>Shift+Enter</kbd> 换行 · 截图直接粘贴或拖进输入框
        </template>
        <template v-else>
          <kbd>Enter</kbd> 发送 · <kbd>Shift+Enter</kbd> 换行 · 输入 <kbd>/</kbd> 使用原生命令
        </template>
      </p>
    </div>

    <!-- 目标模式：目标在这里填，填完才开启 -->
    <div v-if="goalOpen" class="modal-mask" @click.self="goalOpen = false">
      <div class="modal goal-modal" role="dialog" aria-modal="true" aria-label="设定目标">
        <h3>设定目标</h3>
        <p class="modal-hint">
          PM 自己拆解和安排，每一步做完由它判断「达成没有」，一直做到达成为止。
          把「做成什么样、怎么算做成」写清楚，中途它会自己派活，不用你一句句催。
        </p>
        <textarea
          v-model="goalDraft"
          rows="6"
          class="goal-input"
          placeholder="例如：做一个能记录每日饮水量的网页，可以添加、删除记录，刷新后数据还在，手机上也能正常使用"
          @keydown.ctrl.enter="submitGoal"
        ></textarea>
        <div class="modal-actions">
          <button
            type="button"
            class="btn ghost"
            :disabled="goalSubmitting"
            @click="goalOpen = false"
          >
            取消
          </button>
          <button
            type="button"
            class="btn primary"
            :disabled="goalSubmitting || !goalDraft.trim()"
            @click="submitGoal"
          >
            {{ goalSubmitting ? '开启中…' : '开启目标模式' }}
          </button>
        </div>
      </div>
    </div>
  </section>
</template>
