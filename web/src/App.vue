<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import {
  api,
  isOfflineError,
  type ChatMessage,
  type FileEntry,
  type PromptRecord,
  type RoleFeed,
  type RoleFeedState,
  type RoleKey,
  type RoleRuntime,
  type RoleSessionSnapshot,
  type RoleStep,
  type SessionEvent,
  type Task,
  type Workspace,
} from './api'
import SessionSidebar from './components/SessionSidebar.vue'
import StatusBar from './components/StatusBar.vue'
import ChatPanel from './components/ChatPanel.vue'
import RightPanel from './components/RightPanel.vue'
import FilePreviewModal from './components/FilePreviewModal.vue'
import DiffModal from './components/DiffModal.vue'
import SettingsPanel from './components/SettingsPanel.vue'
import WorkspacePicker from './components/WorkspacePicker.vue'

const tasks = ref<Task[]>([])
const workspaces = ref<Workspace[]>([])
const currentId = ref<string | null>(null)
const current = ref<Task | null>(null)
const messages = ref<ChatMessage[]>([])
/**
 * 提示词注入记录：整表加载（一个会话几十条、单条几 KB），
 * 切到「提示词」页签时才拉取，不在首屏占用带宽。
 */
const promptRecords = ref<PromptRecord[]>([])
const promptLoading = ref(false)
const files = ref<FileEntry[]>([])
const tab = ref<'tele' | 'files' | 'code' | 'diff' | 'skills'>('tele')

/* ---------- 三角色 ACP 会话窗口（PM / 开发 / 测试） ---------- */
const activeRole = ref<RoleKey>('pm')
/** 每个会话各自记住上次停留的角色标签；没记录过的会话（含新建会话）一律默认 PM。 */
const roleByTask = new Map<string, RoleKey>()
const ROLE_ORDER: RoleKey[] = ['pm', 'dev', 'test']
const ROLE_LABELS: Record<RoleKey, string> = { pm: 'PM', dev: '开发', test: '测试' }
/**
 * 角色快照用浅层 ref 存放：transcript 可能有几十 MB、几万条 entry，
 * 深层响应式代理会把它整棵对象树包一遍，切到开发页签时直接卡住主线程几十秒。
 * 所有更新本来就通过替换顶层对象进行，浅层 ref 足够触发视图刷新。
 */
const roleSessions = shallowRef<Record<RoleKey, RoleSessionSnapshot | null>>({
  pm: null,
  dev: null,
  test: null,
})
const roleLoading = ref<Record<RoleKey, boolean>>({ pm: false, dev: false, test: false })
/** 每个角色快照加载的代号：切会话 / 强制重拉后，旧响应一律丢弃。 */
const roleLoadSeq: Record<RoleKey, number> = { pm: 0, dev: 0, test: 0 }
/**
 * 快照加载期间到达的非增量事件：等快照落地后按顺序补放到快照上。
 * 这样拉取大 transcript 期间不用再发第二轮请求。
 */
const rolePending: Record<RoleKey, SessionEvent[]> = { pm: [], dev: [], test: [] }
/**
 * 角色窗口数据（按轮折叠的轨迹 + 气泡）：来自 `/turns` 分层接口，首屏只有轻步骤，
 * 单轮的完整步骤与工具详情按需取。与快照一样用浅层 ref，整体替换触发刷新。
 */
const roleFeeds = shallowRef<Record<RoleKey, RoleFeedState | null>>({
  pm: null,
  dev: null,
  test: null,
})
/** feed 加载/重拉代号：切会话后旧响应一律丢弃。 */
const roleFeedSeq: Record<RoleKey, number> = { pm: 0, dev: 0, test: 0 }
/** 每轮步骤请求的独立序号：切换页/重新展开时忽略迟到的旧响应。 */
const stepWindowReq = new Map<string, number>()
let stepWindowReqSeq = 0
/** 增量待刷新的角色（SSE entry 到达时标记，节流后统一拉增量）。 */
const feedDirty = new Set<RoleKey>()
let feedRefreshTimer: number | undefined
/** 增量拉取连续失败次数：有限次重试，避免一次网络抖动后页面永久停在旧步数。 */
const feedDeltaFailures = new Map<RoleKey, number>()
const roleLive = ref<Record<RoleKey, { text: string; thought: string }>>({
  pm: { text: '', thought: '' },
  dev: { text: '', thought: '' },
  test: { text: '', thought: '' },
})
/** 流式增量先攒一小段再合并，避免每个 token 都触发一次会话面板重渲染。 */
const roleLivePending: Record<RoleKey, { text: string; thought: string }> = {
  pm: { text: '', thought: '' },
  dev: { text: '', thought: '' },
  test: { text: '', thought: '' },
}
let roleLiveTimer: number | undefined
let sessionSource: EventSource | null = null
let sessionRetryTimer: number | undefined
const activeSnapshot = computed(() => roleSessions.value[activeRole.value])
const activeCommands = computed(() => activeSnapshot.value?.commands ?? [])

/**
 * 角色标签上的紧凑上下文用量（如 `20k/256k`）。
 * 优先用已加载快照里 SSE 实时维护的值；快照还没拉的角色回退到任务详情
 * 常驻下发的 `roleUsage`（来自 sessions/<role>.usage.json），开局就有数字。
 */
function roleUsageText(role: RoleKey): string {
  const usage =
    roleSessions.value[role]?.usage ?? (current.value?.roleUsage?.[role] ?? undefined)
  if (!usage || typeof usage.used !== 'number') return ''
  const used = Math.round(usage.used / 1000)
  const size =
    typeof usage.size === 'number' && usage.size > 0
      ? `/${Math.round(usage.size / 1000)}k`
      : ''
  return `${used}k${size}`
}

const IDLE_RUNTIME: RoleRuntime = { status: 'idle', queued: 0 }
const EMPTY_ROLE_STATUS: Record<RoleKey, RoleRuntime> = {
  pm: IDLE_RUNTIME,
  dev: IDLE_RUNTIME,
  test: IDLE_RUNTIME,
}

/**
 * 角色标签的运行态（转圈 / 排队数）：唯一来源是任务详情常驻下发的 `roleStatus`
 * （SSE `status` 事件同步维护它，轮询兜底）。快照只负责当前打开的角色面板内容，
 * 不再参与标签指示，测试在跑而用户停在 PM 页签时标签同样会转圈。
 */
function roleTabRuntime(role: RoleKey): RoleRuntime {
  return current.value?.roleStatus?.[role] ?? IDLE_RUNTIME
}

function roleTabRunning(role: RoleKey): boolean {
  const status = roleTabRuntime(role).status
  return status === 'running' || status === 'connecting'
}

function roleTabQueued(role: RoleKey): number {
  return roleTabRuntime(role).queued ?? 0
}

function clearRoleLive(role: RoleKey, channel: 'text' | 'thought') {
  roleLivePending[role][channel] = ''
  const live = roleLive.value[role]
  if (!live[channel]) return
  roleLive.value = {
    ...roleLive.value,
    [role]: { ...live, [channel]: '' },
  }
}

function queueRoleLive(role: RoleKey, channel: 'text' | 'thought', text: string) {
  roleLivePending[role][channel] += text
  if (roleLiveTimer !== undefined) return
  roleLiveTimer = window.setTimeout(flushRoleLive, 60)
}

function flushRoleLive() {
  roleLiveTimer = undefined
  const pending = roleLivePending
  if (
    !pending.pm.text &&
    !pending.pm.thought &&
    !pending.dev.text &&
    !pending.dev.thought &&
    !pending.test.text &&
    !pending.test.thought
  ) {
    return
  }
  const next = { ...roleLive.value }
  for (const role of ROLE_ORDER) {
    if (!pending[role].text && !pending[role].thought) continue
    const live = next[role]
    next[role] = {
      text: live.text + pending[role].text,
      thought: live.thought + pending[role].thought,
    }
    pending[role].text = ''
    pending[role].thought = ''
  }
  roleLive.value = next
}

function clearRoleLiveAll(role: RoleKey) {
  roleLivePending[role].text = ''
  roleLivePending[role].thought = ''
  roleLive.value = { ...roleLive.value, [role]: { text: '', thought: '' } }
}

function clearRoleLiveTimer() {
  if (roleLiveTimer !== undefined) {
    window.clearTimeout(roleLiveTimer)
    roleLiveTimer = undefined
  }
}

function setRoleSnapshot(role: RoleKey, snapshot: RoleSessionSnapshot | null) {
  roleSessions.value = { ...roleSessions.value, [role]: snapshot }
}

/**
 * 把一条 SSE 事件合并进当前快照。
 *
 * 以前收到 usage / commands / config 就重拉整份 `/sessions/{role}`：对开发角色
 * 等于每次都重新下载 100MB+ 的 transcript，几秒钟一次，页面和浏览器都会被拖死。
 * 这些事件负载本身就带完整的新值，直接改快照对应字段即可，不需要任何网络请求。
 */
function patchRoleSnapshot(
  role: RoleKey,
  snapshot: RoleSessionSnapshot,
  event: SessionEvent,
): RoleSessionSnapshot {
  const payload = event.payload ?? {}
  switch (event.kind) {
    case 'entry': {
      const type = typeof payload.type === 'string' ? payload.type : ''
      if (type === 'agent') clearRoleLive(role, 'text')
      else if (type === 'thought') clearRoleLive(role, 'thought')
      // 角色窗口不再在前端重放原始条目：轮次数据由 /turns 增量接口按需刷新。
      markFeedDirty(role)
      return { ...snapshot }
    }
    case 'status': {
      const status = typeof payload.status === 'string' ? payload.status : 'idle'
      if (status === 'idle' || status === 'error') {
        clearRoleLive(role, 'text')
        clearRoleLive(role, 'thought')
      }
      const nextQueued =
        status === 'running'
          ? Math.max(0, (snapshot.queued ?? 0) - 1)
          : snapshot.queued
      return {
        ...snapshot,
        status,
        connected: Boolean(payload.connected),
        sessionId:
          typeof payload.sessionId === 'string' ? payload.sessionId : snapshot.sessionId,
        error: typeof payload.error === 'string' ? payload.error : null,
        queued: nextQueued,
      }
    }
    case 'usage': {
      return { ...snapshot, usage: payload as RoleSessionSnapshot['usage'] }
    }
    case 'commands': {
      const commands = Array.isArray(payload.availableCommands)
        ? (payload.availableCommands as RoleSessionSnapshot['commands'])
        : []
      return { ...snapshot, commands, availableCommands: commands }
    }
    case 'config': {
      let next = snapshot
      if (Array.isArray(payload.configOptions)) {
        next = {
          ...next,
          configOptions: payload.configOptions as RoleSessionSnapshot['configOptions'],
        }
      }
      if (Array.isArray(payload.modes)) {
        next = { ...next, modes: payload.modes as RoleSessionSnapshot['modes'] }
      }
      if (typeof payload.currentModeId === 'string' || payload.currentModeId === null) {
        next = { ...next, currentMode: payload.currentModeId }
      }
      if (typeof payload.configId === 'string' && 'value' in payload) {
        next = {
          ...next,
          configOptions: next.configOptions.map((option) =>
            option.id === payload.configId
              ? { ...option, currentValue: payload.value as string | boolean }
              : option,
          ),
        }
      }
      return next
    }
    default:
      return snapshot
  }
}

/**
 * 收到当前会话的角色 SSE 事件：增量只更新实时输出；其余事件直接合并进快照。
 * 加载快照期间的事件先排队，等快照落地后补放（避免边拉大文件边反复重拉）。
 */
function handleSessionEvent(id: string, event: SessionEvent) {
  if (!event || event.taskId !== id) return
  // 广播总线积压丢事件（Lagged）时后端发 resync：补拉全量增量并刷新快照，避免界面停在旧步数。
  if (event.kind === 'resync') {
    for (const role of ROLE_ORDER) {
      feedDeltaFailures.delete(role)
      markFeedDirty(role)
    }
    if (currentId.value === id) void loadRoleSession(activeRole.value, id, true)
    return
  }
  if (!ROLE_ORDER.includes(event.role)) return
  const role = event.role
  if (event.kind === 'delta') {
    const payload = event.payload ?? {}
    const text = typeof payload.text === 'string' ? payload.text : ''
    if (!text) return
    queueRoleLive(role, payload.channel === 'thought' ? 'thought' : 'text', text)
    return
  }
  // 落盘的文本/思考条目一到，对应实时缓冲就交棒给正式气泡/步骤，
  // 不论该角色快照是否已加载都要清，避免同一条话同时挂在底部和轨迹上方。
  if (event.kind === 'entry') {
    const type = typeof (event.payload ?? {}).type === 'string' ? (event.payload ?? {}).type : ''
    if (type === 'agent') clearRoleLive(role, 'text')
    else if (type === 'thought') clearRoleLive(role, 'thought')
  }
  // 统计量不依赖角色快照：任何角色的用量 / 提示词注入都直接更新任务对象，
  // 三个角色标签与徽标在没加载该角色快照时也能跟着跑。
  if (current.value && currentId.value === id) {
    if (event.kind === 'usage') {
      const payload = event.payload ?? {}
      if (typeof payload.used === 'number') {
        const base = current.value.roleUsage ?? { pm: null, dev: null, test: null }
        current.value = {
          ...current.value,
          roleUsage: {
            ...base,
            [role]: {
              used: payload.used,
              size: typeof payload.size === 'number' ? payload.size : undefined,
            },
          },
        }
      }
    } else if (
      event.kind === 'entry' &&
      (event.payload ?? {}).type === 'user' &&
      typeof (event.payload ?? {}).source === 'string'
    ) {
      // 每次提示词注入写一条 user entry（同时写 prompts.jsonl），agent/thought 不算。
      current.value = { ...current.value, promptCount: (current.value.promptCount ?? 0) + 1 }
    } else if (event.kind === 'status') {
      // 运行态同样不依赖角色快照：没加载过快照的角色也要立刻显示转圈 / 排队数。
      const payload = event.payload ?? {}
      const status = typeof payload.status === 'string' ? payload.status : 'idle'
      const base = current.value.roleStatus ?? EMPTY_ROLE_STATUS
      const prev = base[role] ?? IDLE_RUNTIME
      const nextQueued =
        status === 'running' ? Math.max(0, (prev.queued ?? 0) - 1) : (prev.queued ?? 0)
      current.value = {
        ...current.value,
        roleStatus: {
          ...base,
          [role]: { status, queued: nextQueued },
        },
      }
    }
  }
  if (roleLoading.value[role]) {
    rolePending[role].push(event)
    return
  }
  const snapshot = roleSessions.value[role]
  if (snapshot) {
    setRoleSnapshot(role, patchRoleSnapshot(role, snapshot, event))
    return
  }
  // 当前页签还没有快照（例如刷新页面后或首次切到该角色）：主动拉一次。
  // 非当前页签不主动拉，等用户真正切过去时再按需加载。
  if (
    role === activeRole.value &&
    currentId.value === id &&
    (event.kind === 'status' || event.kind === 'entry')
  ) {
    void loadRoleSession(role, id)
  }
}

async function loadRoleSession(
  role: RoleKey,
  id = currentId.value ?? '',
  force = false,
) {
  if (!id || currentId.value !== id) return
  // 同一角色只允许一个快照请求在飞；已经加载过就不重复下载（除非显式刷新）。
  if (roleLoading.value[role]) return
  if (!force && roleSessions.value[role]) return
  const seq = ++roleLoadSeq[role]
  rolePending[role] = []
  roleLoading.value = { ...roleLoading.value, [role]: true }
  try {
    // 只拉轻量 meta（连接状态/会话 ID/配置/用量）；角色窗口数据走 /turns 分层接口。
    const snapshot = await api.getRoleSessionMeta(id, role)
    if (currentId.value !== id || roleLoadSeq[role] !== seq) return
    // 把加载期间到达的 SSE 事件按顺序补放到快照上，而不是丢弃这份快照再重拉。
    let next: RoleSessionSnapshot = snapshot
    for (const event of rolePending[role]) next = patchRoleSnapshot(role, next, event)
    rolePending[role] = []
    setRoleSnapshot(role, next)
  } catch {
    /* 会话尚未建立时保持空态，等 SSE 事件或手动刷新再拉 */
  } finally {
    if (roleLoadSeq[role] === seq) {
      roleLoading.value = { ...roleLoading.value, [role]: false }
    }
  }
}

/* ---------- 角色窗口：/turns 分层加载 + 增量合并 ---------- */

function setRoleFeed(role: RoleKey, state: RoleFeedState | null) {
  roleFeeds.value = { ...roleFeeds.value, [role]: state }
}

/** 角色窗口每页轮次：首屏/翻页都只取 3 轮，更早的向上滚动按需拉。 */
const ROLE_FEED_PAGE = 3

/** 首屏（或强制刷新）：拉最近几轮的摘要 + 轻步骤（事件已由服务端并入轮次）。 */
async function loadRoleFeed(role: RoleKey, id = currentId.value ?? '', force = false) {
  if (!id || currentId.value !== id) return
  if (!force && roleFeeds.value[role]) return
  const seq = ++roleFeedSeq[role]
  try {
    const feed = await api.getRoleTurns(id, role, { limit: ROLE_FEED_PAGE })
    if (currentId.value !== id || roleFeedSeq[role] !== seq) return
    stepWindowReq.clear()
    feedDeltaFailures.delete(role)
    setRoleFeed(role, {
      feed,
      loadingOlder: false,
      stepWindows: {},
    })
  } catch {
    /* 会话尚未建立时保持空态，等 SSE 事件或手动刷新再拉 */
  }
}

/** 步骤按 id 合并（工具步骤的更新替换原位，新步骤追加），偏移取并集。 */
function mergeStepsById(base: RoleStep[], incoming: RoleStep[]): RoleStep[] {
  const merged = base.map((step) => ({ ...step }))
  const index = new Map(merged.map((step, i) => [step.id, i]))
  for (const step of incoming) {
    const at = index.get(step.id)
    if (at === undefined) {
      index.set(step.id, merged.length)
      merged.push(step)
    } else {
      const old = merged[at]
      merged[at] = {
        ...step,
        offsets: [...new Set([...(old.offsets ?? []), ...(step.offsets ?? [])])],
      }
    }
  }
  return merged
}

/**
 * 增量轮次合并：增量窗口可能从运行轮中间开始（id 不同），此时并入既有 running 轮；
 * 其余轮按 id 替换或按顺序追加。
 */
/** 列表里的步骤只保留轻步骤（事件/框架指令）；tool/thought 走 /steps 按 20 条分页。 */
function lightSteps(steps: RoleStep[]): RoleStep[] {
  return steps.filter((step) => step.kind !== 'tool' && step.kind !== 'thought')
}

function summaryForTurn(state: string, startAt: string, endAt: string | null | undefined, count: number): string {
  if (state === 'running') return `已 ${count} 步`
  const start = Date.parse(startAt.replace(' ', 'T'))
  const end = endAt ? Date.parse(endAt.replace(' ', 'T')) : NaN
  let elapsed = ''
  if (Number.isFinite(start) && Number.isFinite(end) && end >= start) {
    let sec = Math.round((end - start) / 1000)
    const h = Math.floor(sec / 3600)
    sec -= h * 3600
    const m = Math.floor(sec / 60)
    sec -= m * 60
    elapsed = h > 0 ? `${h} 小时 ${m} 分 ${sec} 秒` : m > 0 ? `${m} 分 ${sec} 秒` : `${sec} 秒`
  }
  const parts: string[] = []
  if (count > 0) parts.push(`${count} 步`)
  if (elapsed) parts.push(`用时 ${elapsed}`)
  return parts.join(' · ') || '本轮无步骤'
}

function mergeFeedDelta(state: RoleFeedState, delta: RoleFeed): RoleFeedState {
  const turns = state.feed.turns.map((turn) => ({ ...turn }))
  delta.turns.forEach((incoming, position) => {
    const incomingIds = [...new Set(incoming.steps.map((step) => step.id))]
    const at = turns.findIndex((turn) => turn.id === incoming.id)
    if (at >= 0) {
      const old = turns[at]
      if (incoming.partial) {
        const known = new Set([...(old.knownStepIds ?? []), ...old.steps.map((step) => step.id)])
        const newUnique = incomingIds.filter((id) => !known.has(id)).length
        const count = old.stepCount + newUnique
        const endAt = incoming.endAt ?? old.endAt
        turns[at] = {
          ...incoming,
          id: old.id,
          startAt: old.startAt,
          startOffset: old.startOffset,
          endAt,
          stepCount: count,
          summary: summaryForTurn(incoming.state, old.startAt, endAt, count),
          steps: mergeStepsById(old.steps, lightSteps(incoming.steps)),
          partial: false,
          knownStepIds: [...new Set([...known, ...incomingIds])],
        }
      } else {
        // 完整轮次以服务端为准，不再 maxOf 冻结旧计数。
        turns[at] = {
          ...incoming,
          steps: lightSteps(incoming.steps),
          partial: false,
          knownStepIds: incomingIds,
        }
      }
      return
    }
    if (incoming.partial && position === 0) {
      const running = turns.findIndex((turn) => turn.state === 'running')
      if (running >= 0) {
        const old = turns[running]
        const known = new Set([...(old.knownStepIds ?? []), ...old.steps.map((step) => step.id)])
        const newUnique = incomingIds.filter((id) => !known.has(id)).length
        const count = old.stepCount + newUnique
        const endAt = incoming.endAt ?? old.endAt
        turns[running] = {
          ...incoming,
          id: old.id,
          startAt: old.startAt,
          startOffset: old.startOffset,
          endAt,
          stepCount: count,
          summary: summaryForTurn(incoming.state, old.startAt, endAt, count),
          steps: mergeStepsById(old.steps, lightSteps(incoming.steps)),
          partial: false,
          knownStepIds: [...new Set([...known, ...incomingIds])],
        }
        return
      }
    }
    turns.push({
      ...incoming,
      steps: lightSteps(incoming.steps),
      partial: false,
      knownStepIds: incomingIds,
    })
  })
  const bubbles = [...state.feed.bubbles]
  for (const bubble of delta.bubbles) {
    if (!bubbles.some((item) => item.id === bubble.id)) bubbles.push(bubble)
  }
  const notices = [...(state.feed.notices ?? [])]
  for (const notice of delta.notices ?? []) {
    if (!notices.some((item) => item.id === notice.id)) notices.push(notice)
  }
  return {
    ...state,
    feed: {
      ...state.feed,
      turns: turns.sort((a, b) => a.startOffset - b.startOffset),
      bubbles,
      notices: notices.sort((a, b) => a.at.localeCompare(b.at)),
      endOffset: Math.max(state.feed.endOffset, delta.endOffset),
    },
  }
}

/** SSE entry 事件只标记脏：节流后统一拉增量，避免每个工具更新都打一次请求。 */
function markFeedDirty(role: RoleKey) {
  if (!roleFeeds.value[role]) return
  feedDirty.add(role)
  if (feedRefreshTimer !== undefined) return
  feedRefreshTimer = window.setTimeout(() => {
    feedRefreshTimer = undefined
    const roles = [...feedDirty]
    feedDirty.clear()
    for (const role of roles) void refreshRoleFeedDelta(role)
  }, 1200)
}

/** 增量刷新：afterOffset 只回新增条目折出的轮次/气泡，按协议并入本地。 */
async function refreshRoleFeedDelta(role: RoleKey) {
  const id = currentId.value
  const state = roleFeeds.value[role]
  if (!id || !state) return
  try {
    const delta = await api.getRoleTurns(id, role, {
      limit: 15,
      afterOffset: state.feed.endOffset,
    })
    if (currentId.value !== id) return
    const current = roleFeeds.value[role]
    if (!current) return
    if (delta.endOffset < current.feed.endOffset) {
      // 会话文件被轮换（重开新会话）：游标回退，整页重拉。
      void loadRoleFeed(role, id, true)
      return
    }
    feedDeltaFailures.delete(role)
    setRoleFeed(role, mergeFeedDelta(current, delta))
  } catch {
    // 网络抖动时自动重试有限次；仍失败则等下一次 SSE 脏标记或重连恢复。
    const tries = (feedDeltaFailures.get(role) ?? 0) + 1
    feedDeltaFailures.set(role, tries)
    if (tries <= 3) {
      window.setTimeout(() => {
        if (currentId.value === id && roleFeeds.value[role]) {
          void refreshRoleFeedDelta(role)
        } else {
          feedDeltaFailures.delete(role)
        }
      }, 1500 * tries)
    }
  }
}

/** 请求作废时把 loading 占位放平（仅当窗口仍是这份占位），下次展开/轮询可重新拉取。 */
function releaseStepWindowLoading(role: RoleKey, turnId: string) {
  const current = roleFeeds.value[role]
  const win = current?.stepWindows[turnId]
  if (!current || !win?.loading) return
  setRoleFeed(role, {
    ...current,
    stepWindows: { ...current.stepWindows, [turnId]: { ...win, loading: false } },
  })
}

/**
 * 展开某轮 / 翻步骤页：只取一页 20 条（offset 省略时默认最后一页），
 * 不再一次下载整轮 1209 条；窗口存在 stepWindows 里，feed 保持轻量。
 */
async function loadRoleTurnSteps(role: RoleKey, turnId: string, offset?: number) {
  const id = currentId.value
  const state = roleFeeds.value[role]
  if (!id || !state) return
  const turn = state.feed.turns.find((item) => item.id === turnId)
  if (!turn) return
  const targetOffset = offset ?? Math.max(0, turn.stepCount - 20)
  const existing = state.stepWindows[turnId]
  if (existing?.loading && existing.offset === targetOffset) return
  if (
    existing &&
    !existing.error &&
    existing.offset === targetOffset &&
    existing.total === turn.stepCount &&
    // 空窗口不算已加载：步数 > 0 却没有步骤时允许重试，否则会永远停在 0 条。
    !(existing.steps.length === 0 && existing.total > 0)
  ) {
    return
  }
  const seq = roleFeedSeq[role]
  const reqKey = `${role}:${turnId}`
  const req = ++stepWindowReqSeq
  stepWindowReq.set(reqKey, req)
  setRoleFeed(role, {
    ...state,
    stepWindows: {
      ...state.stepWindows,
      [turnId]: {
        // 加载中保留上一页的 offset 和 20 条，页头与内容一致且行数不变，避免滚动跳动。
        offset: existing?.offset ?? targetOffset,
        total: Math.max(turn.stepCount, existing?.total ?? 0),
        steps: existing?.steps ?? [],
        loading: true,
        error: null,
      },
    },
  })
  try {
    const page = await api.getRoleTurnSteps(id, role, turnId, targetOffset, 20)
    if (currentId.value !== id || roleFeedSeq[role] !== seq) {
      // 结果作废（整份 feed 重拉或切了会话）：释放遗留的 loading 占位，
      // 否则展开中的轮次会停在空窗口，自动展开也不再重试。
      if (stepWindowReq.get(reqKey) === req) releaseStepWindowLoading(role, turnId)
      return
    }
    if (stepWindowReq.get(reqKey) !== req) return
    const current = roleFeeds.value[role]
    if (!current) return
    // 服务端是步数/分页的权威，不再拿旧 turn.stepCount 做 Math.max 冻结错误计数。
    const total = page.stepCount
    const latest = current.feed.turns.find((item) => item.id === turnId)
    if (page.steps.length === 0 && total > 0 && targetOffset >= total) {
      // 旧计数偏大导致 offset 越界：回写权威总数并重取最后一页。
      const turns = current.feed.turns.map((item) =>
        item.id === turnId
          ? {
              ...item,
              stepCount: total,
              summary: summaryForTurn(item.state, item.startAt, item.endAt, total),
              partial: false,
            }
          : item,
      )
      setRoleFeed(role, {
        ...current,
        feed: { ...current.feed, turns },
        stepWindows: {
          ...current.stepWindows,
          [turnId]: {
            offset: existing?.offset ?? targetOffset,
            total,
            steps: [],
            loading: false,
            error: null,
          },
        },
      })
      void loadRoleTurnSteps(role, turnId, Math.max(0, total - 20))
      return
    }
    if (page.steps.length === 0 && total > 0) {
      // 总步数 > 0 却拿到空页（多半是文件正在写入的读取竞态）：不当作已加载，
      // 标记为可重试错误，避免展开区空白且自动刷新条件失效。
      setRoleFeed(role, {
        ...current,
        stepWindows: {
          ...current.stepWindows,
          [turnId]: {
            offset: existing?.offset ?? targetOffset,
            total,
            steps: existing?.steps ?? [],
            loading: false,
            error: '该轮次步骤暂时为空',
          },
        },
      })
      return
    }
    const replaced = Boolean(latest && latest.steps.length > total)
    const turns = current.feed.turns.map((item) => {
      if (item.id !== turnId) return item
      if (item.stepCount === total && !replaced) return item
      return {
        ...item,
        stepCount: total,
        summary: summaryForTurn(item.state, item.startAt, item.endAt, total),
        steps: replaced ? page.steps : item.steps,
        knownStepIds: replaced ? page.steps.map((step) => step.id) : item.knownStepIds,
        partial: false,
      }
    })
    setRoleFeed(role, {
      ...current,
      feed: { ...current.feed, turns },
      stepWindows: {
        ...current.stepWindows,
        [turnId]: {
          offset: targetOffset,
          total,
          steps: page.steps,
          loading: false,
          error: null,
        },
      },
    })
  } catch (error) {
    if (stepWindowReq.get(reqKey) !== req) return
    const current = roleFeeds.value[role]
    if (current) {
      const old = current.stepWindows[turnId]
      setRoleFeed(role, {
        ...current,
        stepWindows: {
          ...current.stepWindows,
          [turnId]: {
            offset: old?.offset ?? targetOffset,
            total: old?.total ?? turn.stepCount,
            steps: old?.steps ?? [],
            loading: false,
            error: error instanceof Error ? error.message : String(error),
          },
        },
      })
    }
    notifyError(error)
  }
}

/** 展开轮次时默认拉最后一页 20 条。 */
function ensureTurnSteps(role: RoleKey, turnId: string) {
  void loadRoleTurnSteps(role, turnId)
}

/** 翻步骤页：按目标 offset 取那一页 20 条。 */
function loadTurnSteps(role: RoleKey, turnId: string, offset: number) {
  void loadRoleTurnSteps(role, turnId, offset)
}

/** 向上翻更早的轮次：beforeOffset 取更早的一页，头部插入。 */
async function loadOlderTurns(role: RoleKey) {
  const id = currentId.value
  const state = roleFeeds.value[role]
  if (!id || !state || state.loadingOlder || !state.feed.hasMore) return
  const seq = roleFeedSeq[role]
  setRoleFeed(role, { ...state, loadingOlder: true })
  try {
    const older = await api.getRoleTurns(id, role, {
      limit: ROLE_FEED_PAGE,
      beforeOffset: state.feed.windowStart,
    })
    if (currentId.value !== id || roleFeedSeq[role] !== seq) return
    const current = roleFeeds.value[role]
    if (!current) return
    // 头部插入；注意不要覆盖 endOffset（它是增量轮询的游标）。
    const turns = [...older.turns, ...current.feed.turns].filter(
      (turn, index, all) => all.findIndex((item) => item.id === turn.id) === index,
    )
    const bubbles = [...current.feed.bubbles]
    for (const bubble of older.bubbles) {
      if (!bubbles.some((item) => item.id === bubble.id)) bubbles.push(bubble)
    }
    const notices = [...(current.feed.notices ?? [])]
    for (const notice of older.notices ?? []) {
      if (!notices.some((item) => item.id === notice.id)) notices.push(notice)
    }
    setRoleFeed(role, {
      ...current,
      feed: {
        ...current.feed,
        turns,
        bubbles: bubbles.sort((a, b) => a.at.localeCompare(b.at)),
        notices: notices.sort((a, b) => a.at.localeCompare(b.at)),
        windowStart: older.windowStart,
        reachedStart: older.reachedStart,
        hasMore: older.hasMore,
      },
      loadingOlder: false,
    })
  } catch (error) {
    const current = roleFeeds.value[role]
    if (current) setRoleFeed(role, { ...current, loadingOlder: false })
    notifyError(error)
  }
}

/** 手动「刷新」：强制重拉当前角色快照与轮次数据（明确由用户触发）。 */
function refreshRoleSession(role: RoleKey) {
  if (!currentId.value) return
  void loadRoleSession(role, currentId.value, true)
  void loadRoleFeed(role, currentId.value, true)
}

function resetRoleSessions() {
  roleSessions.value = { pm: null, dev: null, test: null }
  roleFeeds.value = { pm: null, dev: null, test: null }
  for (const role of ROLE_ORDER) roleFeedSeq[role] += 1
  feedDirty.clear()
  feedDeltaFailures.clear()
  if (feedRefreshTimer !== undefined) {
    window.clearTimeout(feedRefreshTimer)
    feedRefreshTimer = undefined
  }
  roleLoading.value = { pm: false, dev: false, test: false }
  for (const role of ROLE_ORDER) {
    // 让还在飞的上一次快照请求作废，避免切会话后旧数据写回来。
    roleLoadSeq[role] += 1
    rolePending[role] = []
    roleLivePending[role] = { text: '', thought: '' }
  }
  clearRoleLiveTimer()
  roleLive.value = {
    pm: { text: '', thought: '' },
    dev: { text: '', thought: '' },
    test: { text: '', thought: '' },
  }
}

function closeSessionStream() {
  sessionSource?.close()
  sessionSource = null
  window.clearTimeout(sessionRetryTimer)
  sessionRetryTimer = undefined
}

function openSessionStream(id: string) {
  closeSessionStream()
  const stream = new EventSource(`/api/tasks/${id}/session-events`)
  sessionSource = stream
  stream.onmessage = (message) => {
    if (sessionSource !== stream) return
    if (currentId.value !== id) return
    let event: SessionEvent
    try {
      event = JSON.parse(message.data) as SessionEvent
    } catch {
      return
    }
    handleSessionEvent(id, event)
  }
  stream.onerror = () => {
    if (sessionSource !== stream) return
    stream.close()
    sessionSource = null
    window.clearTimeout(sessionRetryTimer)
    sessionRetryTimer = window.setTimeout(() => {
      if (currentId.value === id) openSessionStream(id)
    }, 2000)
  }
}

function openRole(role: RoleKey) {
  activeRole.value = role
  if (currentId.value) roleByTask.set(currentId.value, role)
  // 只有还没加载过该角色的快照/轮次数据时才拉；已经拿到的靠 SSE 增量维护。
  if (currentId.value) {
    void loadRoleSession(role)
    void loadRoleFeed(role)
  }
}

async function sendRoleMessage(role: RoleKey, text: string) {
  if (!currentId.value) return
  const id = currentId.value
  try {
    await api.sendRolePrompt(id, role, text)
    // 不在这里立刻拉快照：这一轮的入口/状态由 /session-events 实时推进。
    // 之前这里拉的那个 GET 可能在 turn 结束（status=idle）之后才返回「running」的旧快照，
    // 把界面卡在「执行中」直到手动刷新（极短回合如 /compact 报错时必现）。
  } catch (error) {
    notifyError(error)
  }
}

async function cancelRole(role: RoleKey) {
  if (!currentId.value) return
  const id = currentId.value
  try {
    await api.cancelRole(id, role)
    notify(`${ROLE_LABELS[role]}停止请求已受理，当前这一轮会安全终止`)
    await loadTask(id)
    // 状态由 /session-events 的 status 事件推回来；不在这里重拉整份 transcript。
    await loadRoleSession(role, id)
  } catch (error) {
    notifyError(error)
  }
}

async function newRoleSession(role: RoleKey) {
  if (!currentId.value) return
  const ok = window.confirm(
    `为「${ROLE_LABELS[role]}」开启全新会话？\n\n旧会话的历史记录仍保留在界面里，但角色记忆会清空，下一次新会话会重新下发角色规则。`,
  )
  if (!ok) return
  const id = currentId.value
  try {
    await api.newRoleSession(id, role)
    clearRoleLiveAll(role)
    await loadRoleSession(role, id, true)
    notify(`${ROLE_LABELS[role]}会话已重置`)
  } catch (error) {
    notifyError(error)
  }
}

async function setRoleConfig(role: RoleKey, patch: { configId?: string; value?: unknown; modeId?: string }) {
  if (!currentId.value) return
  const id = currentId.value
  try {
    const response = await api.setRoleConfig(id, role, patch)
    // 后端返回同步后的 configOptions/modes/currentMode：思考等级在多个视图中
    // 永远保持一致，直接以服务端结果覆盖本地快照。
    const snapshot = roleSessions.value[role]
    if (snapshot) {
      let next = snapshot
      const result = response.result
      if (Array.isArray(result?.configOptions)) {
        next = { ...next, configOptions: result.configOptions }
      }
      if (Array.isArray(result?.modes)) {
        next = { ...next, modes: result.modes }
      }
      if (typeof result?.currentModeId === 'string' || result?.currentModeId === null) {
        next = { ...next, currentMode: result.currentModeId }
      }
      if (!result) {
        if (patch.modeId) next = { ...next, currentMode: patch.modeId }
        if (patch.configId) {
          next = {
            ...next,
            configOptions: next.configOptions.map((option) =>
              option.id === patch.configId
                ? { ...option, currentValue: patch.value as string | boolean }
                : option,
            ),
          }
        }
      }
      setRoleSnapshot(role, next)
    }
    if (response.result?.pending) {
      notify(`${ROLE_LABELS[role]}正在执行，选择已保存，下一轮生效`)
    }
  } catch (error) {
    notifyError(error)
  }
}

/** 统一会话窗口的发送出口：PM 仍走 /chat（落 chat.jsonl），开发/测试走角色会话原样消息。 */
function onPanelSend(text: string, images: string[]) {
  if (activeRole.value === 'pm') void sendMessage(text, images)
  else void sendRoleMessage(activeRole.value, text)
}

/** 统一会话窗口的停止出口：PM 停 PM 名下的一切，开发/测试取消各自当前轮。 */
function onPanelStop() {
  if (activeRole.value === 'pm') void stopTask('pm')
  else void cancelRole(activeRole.value)
}
const selectedPath = ref<string | null>(null)
/** 正在预览的项目目录文件，与会话数据文件分开记，避免高亮串台。 */
const codePath = ref<string | null>(null)
const previewScope = ref<'task' | 'code'>('task')
/** 图片预览地址；非空时弹窗显示图片而不是文本。 */
const previewImage = ref<string | null>(null)

const IMAGE_EXTS = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'avif', 'svg']
function isImagePath(path: string): boolean {
  const ext = path.split('.').pop()?.toLowerCase() ?? ''
  return IMAGE_EXTS.includes(ext)
}
const fileContent = ref('')
const truncated = ref(false)
const loadingFile = ref(false)
const showFilePreview = ref(false)
const loadingTasks = ref(true)
const creating = ref(false)
/** 正在哪个工作区下建会话（按钮文案用）。 */
const creatingIn = ref<string | null>(null)
const showPicker = ref(false)
/**
 * 正在等 PM 回复的会话：`taskId → 乐观气泡正文`。
 *
 * 必须按会话分账，不能用一个全局布尔：每个会话的 PM 是各自独立的子进程，
 * A 会话在等回复完全不该拦住 B 会话发消息。之前用「全局 sending + 属于谁」，
 * 结果是别的会话在等回复时本会话按回车只会被塞进排队，界面上看起来像是
 * 模型被占用，实际跟模型毫无关系。
 */
const inFlight = ref<Record<string, string>>({})

/** 这个会话是不是正在等 PM 回复。 */
function isSending(id: string): boolean {
  return Object.prototype.hasOwnProperty.call(inFlight.value, id)
}

/** 标记「该会话已发出、正在等回复」，顺带记下乐观气泡的正文。 */
function markSending(id: string, text: string) {
  inFlight.value = { ...inFlight.value, [id]: text }
}

/** 只清掉这个会话的等待态，别的会话不受影响。 */
function clearSending(id: string) {
  if (!isSending(id)) return
  const next = { ...inFlight.value }
  delete next[id]
  inFlight.value = next
}

/** 当前会话是否正在等 PM 回复（乐观气泡只属于发起它的那个会话）。 */
const sendingHere = computed(() => (currentId.value ? isSending(currentId.value) : false))
const pendingForCurrent = computed(() =>
  currentId.value ? (inFlight.value[currentId.value] ?? '') : '',
)
const toast = ref('')
const showPanel = ref(true)
const showSettings = ref(false)
/** 打开设置时停在哪个页签：右栏「去设置管理」直接落到技能管理。 */
const settingsTab = ref<'general' | 'skills'>('general')

function openSettings(tab: 'general' | 'skills' = 'general') {
  settingsTab.value = tab
  showSettings.value = true
}

/* ---- 右侧面板宽度：拖动分隔条调整，记住上次的值 ---- */

const PANEL_MIN = 300
const PANEL_MAX = 760
const PANEL_DEFAULT = 380
const PANEL_STORE_KEY = 'ai-team.panel-width'

/** 面板最多占掉窗口的一半，剩下的留给聊天区。 */
function clampPanelWidth(value: number): number {
  const ceiling = Math.max(PANEL_MIN, Math.min(PANEL_MAX, window.innerWidth - 560))
  return Math.round(Math.min(Math.max(value, PANEL_MIN), ceiling))
}

function readPanelWidth(): number {
  try {
    const saved = Number(window.localStorage.getItem(PANEL_STORE_KEY))
    if (Number.isFinite(saved) && saved > 0) return clampPanelWidth(saved)
  } catch {
    /* 隐私模式下读不到存储，用默认值 */
  }
  return clampPanelWidth(PANEL_DEFAULT)
}

const panelWidth = ref(readPanelWidth())
const resizingPanel = ref(false)
let resizeStartX = 0
let resizeStartWidth = 0

function persistPanelWidth() {
  try {
    window.localStorage.setItem(PANEL_STORE_KEY, String(panelWidth.value))
  } catch {
    /* 存不上就算了，不影响本次使用 */
  }
}

/* ---- 上次打开的会话：刷新后优先回到它，而不是按「最近更新」重挑 ---- */

const LAST_TASK_KEY = 'ai-team.last-task'

function readLastTaskId(): string {
  try {
    return window.localStorage.getItem(LAST_TASK_KEY) ?? ''
  } catch {
    return ''
  }
}

function persistLastTaskId(id: string) {
  try {
    window.localStorage.setItem(LAST_TASK_KEY, id)
  } catch {
    /* 隐私模式下写不了 localStorage，退化为按规则挑一个 */
  }
}

function startPanelResize(event: PointerEvent) {
  if (event.button !== 0) return
  resizingPanel.value = true
  resizeStartX = event.clientX
  resizeStartWidth = panelWidth.value
  document.body.classList.add('panel-resizing')
  window.addEventListener('pointermove', onPanelResize)
  window.addEventListener('pointerup', stopPanelResize)
  window.addEventListener('pointercancel', stopPanelResize)
}

function onPanelResize(event: PointerEvent) {
  if (!resizingPanel.value) return
  panelWidth.value = clampPanelWidth(resizeStartWidth - (event.clientX - resizeStartX))
}

function stopPanelResize() {
  if (!resizingPanel.value) return
  resizingPanel.value = false
  document.body.classList.remove('panel-resizing')
  window.removeEventListener('pointermove', onPanelResize)
  window.removeEventListener('pointerup', stopPanelResize)
  window.removeEventListener('pointercancel', stopPanelResize)
  persistPanelWidth()
}

/** 双击分隔条复位默认宽度。 */
function resetPanelWidth() {
  panelWidth.value = clampPanelWidth(PANEL_DEFAULT)
  persistPanelWidth()
}

/** 分隔条聚焦时用左右方向键微调。 */
function nudgePanelWidth(delta: number) {
  panelWidth.value = clampPanelWidth(panelWidth.value + delta)
  persistPanelWidth()
}

function onWindowResize() {
  panelWidth.value = clampPanelWidth(panelWidth.value)
}

let source: EventSource | null = null
/** SSE 重连定时器与退避计数：断线后由自己退避重试，不指望 EventSource 的默认行为。 */
let streamTimer: number | undefined
let streamRetries = 0
/** 心跳探活定时器：后台重启时它是唯一能先于 SSE 发现「后端回来了」的手段。 */
let heartbeatTimer: number | undefined

/* ---------- 后端连接状态 ---------- */
//
// 这层状态存在的唯一理由：后端重启时前端必须自己知道、自己恢复。
//
// 坑在 EventSource：浏览器只在「连接中途掉线」时按 SSE 规范自动重试；而 Vite 代理在
// 后端没起来时回的是 502 text/plain（见 vite 的 proxy error 分支），按规范这属于
// 「fail the connection」，EventSource 会直接 CLOSED 且永不重试。生产环境同源托管时，
// 后端一停就是 fetch 直接 ECONNREFUSED，同样没人重连。所以重连必须由这里自己做。

/** connecting=首次连接中，open=正常，reconnecting=断了在重试，offline=连续失败（仍在重试）。 */
type LinkState = 'connecting' | 'open' | 'reconnecting' | 'offline'
const linkState = ref<LinkState>('connecting')
/** 断线重试次数，界面上告诉用户「正在重连（第 n 次）」。 */
const linkRetries = ref(0)
/** 连续探活失败次数：少数几次是重启中途，连续失败才值得常驻红色提示。 */
let probeFails = 0
/** 上一次探活拿到的后端实例标识；变了就说明后端重启过。 */
let lastInstance: number | undefined
/** 重连成功后补数据的重入保护。 */
let recovering = false

const linkTone = computed(() => {
  if (linkState.value === 'open') return 'online'
  if (linkState.value === 'connecting') return 'connecting'
  return 'offline'
})

const linkText = computed(() => {
  switch (linkState.value) {
    case 'open':
      return ''
    case 'connecting':
      return '正在连接后端…'
    case 'reconnecting':
      return `与后端的连接已断开，正在重连（第 ${linkRetries.value} 次）…`
    default:
      return '后端未连接：确认已运行 restart-backend.bat，恢复后会自动重连'
  }
})

let pollTimer: number | undefined
let refreshTimer: number | undefined
let toastTimer: number | undefined

const panelVisible = computed(() => showPanel.value && Boolean(current.value))

/** 当前会话所属工作区，用于顶栏徽标。 */
const currentWorkspace = computed<Workspace | null>(() => {
  const id = current.value?.workspaceId
  if (!id) return null
  return workspaces.value.find((workspace) => workspace.id === id) ?? null
})

const currentWorkspacePath = computed(
  () => currentWorkspace.value?.path ?? current.value?.workDir ?? '',
)

/** 外部打开：文件管理器 / VS Code / 终端。 */
const openMenu = ref(false)
const openingApp = ref('')
const OPEN_TARGETS = [
  { key: 'explorer', label: '文件管理器', hint: '默认' },
  { key: 'vscode', label: 'VS Code', hint: '' },
  { key: 'terminal', label: '终端', hint: '' },
] as const

const OPEN_LABELS: Record<string, string> = {
  explorer: '文件管理器',
  vscode: 'VS Code',
  terminal: '终端',
}

function toggleOpenMenu() {
  openMenu.value = !openMenu.value
}

async function openIn(target: 'explorer' | 'vscode' | 'terminal') {
  openMenu.value = false
  const workspace = currentWorkspace.value
  if (!workspace) {
    notify('当前会话没有关联工作区')
    return
  }
  if (openingApp.value) return
  openingApp.value = target
  try {
    await api.openInApp(workspace.id, target)
    notify(`已用${OPEN_LABELS[target] ?? target}打开：${workspace.path}`)
  } catch (err) {
    notify(err instanceof Error ? err.message : '打开失败')
  } finally {
    openingApp.value = ''
  }
}

/** 产物面板：用默认文件管理器打开本会话的 `.ai-team/task-*` 目录。 */
async function openArtifactDir() {
  const id = currentId.value
  if (!id || openingApp.value) return
  openingApp.value = 'dir'
  try {
    await api.openArtifactDir(id)
    notify('已用文件管理器打开产物目录')
  } catch (err) {
    notify(err instanceof Error ? err.message : '打开失败')
  } finally {
    openingApp.value = ''
  }
}

function notify(text: string) {
  toast.value = text
  window.clearTimeout(toastTimer)
  toastTimer = window.setTimeout(() => (toast.value = ''), 4000)
}

/** 断线提示的节流时间：轮询每 2.5 秒就会失败一次，不能每条都弹。 */
let offlineToastAt = 0

/**
 * 操作失败统一出口。
 *
 * 关键区别：后端没连上不是「功能坏了」，而是整条链路暂时断了。这时把顶栏状态
 * 打回「未连接」并推动重连，提示语也说清楚「恢复后自动刷新」，否则用户只会看到
 * 一条 4000 毫秒就消失的 502，然后把后面所有按钮都当成 bug。
 */
function notifyError(error: unknown) {
  if (isOfflineError(error)) {
    setLinkState('offline')
    if (shouldReconnect() && !streamTimer) scheduleReconnect()
    // 轮询会反复撞墙，同一句提示 10 秒内只说一次。
    const now = Date.now()
    if (now - offlineToastAt > 10_000) {
      offlineToastAt = now
      notify('后端未连接，正在重连；恢复后会自动刷新')
    }
    return
  }
  notify(error instanceof Error ? error.message : '操作失败')
}

/* ---------- 手动压缩会话上下文 ---------- */

/**
 * 压缩状态按会话记：`taskId → { pm, dev, test }`。
 *
 * 之前用两个全局布尔，切走会话就清空，回来时后台还在压却显示空闲（点了会撞 409），
 * 完成提示也收不到。现在本地只做「乐观登记」的兜底，真正的状态由后端快照
 * （`task.compactingPm / compactingDev / compactingTest`）决定，刷新页面也能恢复。
 */
type CompactTarget = 'pm' | 'dev' | 'test'

const pendingCompact = ref<Record<string, Partial<Record<CompactTarget, boolean>>>>({})
/** 每个 task+角色一个兜底定时器：SSE 与快照都失效时别让按钮永远转圈。 */
const compactTimers = new Map<string, number>()

/** 后端回执文案的前缀：`PM 上下文已压缩：…` / `开发上下文压缩失败：…`。 */
const COMPACT_PREFIX: Record<CompactTarget, string> = {
  pm: 'PM 上下文',
  dev: '开发上下文',
  test: '测试上下文',
}

function timerKey(id: string, target: CompactTarget): string {
  return `${id}|${target}`
}

function setPendingCompact(id: string, target: CompactTarget, on: boolean) {
  const entry = { ...(pendingCompact.value[id] ?? {}) }
  if (on) entry[target] = true
  else delete entry[target]
  pendingCompact.value = { ...pendingCompact.value, [id]: entry }

  const key = timerKey(id, target)
  window.clearTimeout(compactTimers.get(key))
  compactTimers.delete(key)
  if (on) {
    compactTimers.set(
      key,
      window.setTimeout(() => setPendingCompact(id, target, false), 15 * 60 * 1000),
    )
  }
}

/** 当前会话的压缩态：本地乐观值 ∪ 后端快照。 */
const compactFlags = computed(() => {
  const id = currentId.value ?? ''
  const local = id ? pendingCompact.value[id] : undefined
  return {
    pm: Boolean(local?.pm) || Boolean(current.value?.compactingPm),
    dev: Boolean(local?.dev) || Boolean(current.value?.compactingDev),
    test: Boolean(local?.test) || Boolean(current.value?.compactingTest),
  }
})
const compactingPm = computed(() => compactFlags.value.pm)
const compactingDev = computed(() => compactFlags.value.dev)
const compactingTest = computed(() => compactFlags.value.test)

/**
 * 侧栏用的会话列表：把本地乐观态叠到后端快照上。
 *
 * PM 在后台回复聊天时前端不会重新拉列表（只在首屏 / 重连 / 建删会话时刷新），
 * `tasks[].chatRunning` 会一直是旧值，左侧圆点就不会亮。这里只做浅拷贝叠加，
 * 不改 `tasks` 本身：数据源仍然是后端，本地只补「刚刚发生、快照还没跟上」的部分。
 */
const sidebarTasks = computed<Task[]>(() => {
  const inflight = inFlight.value
  const pending = pendingCompact.value
  const hasInflight = Object.keys(inflight).length > 0
  const hasPending = Object.keys(pending).length > 0
  if (!hasInflight && !hasPending) return tasks.value
  return tasks.value.map((task) => {
    const chatting = hasInflight && Object.prototype.hasOwnProperty.call(inflight, task.id)
    const compact = hasPending ? pending[task.id] : undefined
    const pmCompacting = Boolean(compact?.pm)
    const devCompacting = Boolean(compact?.dev)
    const testCompacting = Boolean(compact?.test)
    if (!chatting && !pmCompacting && !devCompacting && !testCompacting) return task
    return {
      ...task,
      chatRunning: Boolean(task.chatRunning) || chatting,
      compactingPm: Boolean(task.compactingPm) || pmCompacting,
      compactingDev: Boolean(task.compactingDev) || devCompacting,
      compactingTest: Boolean(task.compactingTest) || testCompacting,
    }
  })
})

async function compactSession(target: CompactTarget) {
  const id = currentId.value
  if (!id) return
  if (compactFlags.value[target]) return
  setPendingCompact(id, target, true)
  try {
    await api.compactTask(id, target)
    notify(
      target === 'pm'
        ? '已开始压缩 PM 上下文，完成后提示结果'
        : target === 'dev'
          ? '已开始压缩开发上下文，完成后提示结果'
          : '已开始压缩测试上下文，完成后提示结果',
    )
  } catch (error) {
    setPendingCompact(id, target, false)
    notifyError(error)
  }
}

/** 快照说已经压完了就把本地的乐观值撤掉（哪怕当时不在这个会话上）。 */
function syncCompactState(task: Task) {
  if (task.compactingPm === false) setPendingCompact(task.id, 'pm', false)
  if (task.compactingDev === false) setPendingCompact(task.id, 'dev', false)
  if (task.compactingTest === false) setPendingCompact(task.id, 'test', false)
}

/** 压缩结束的 info 事件收尾：只清对应会话的转圈，并原样提示结果。 */
function finishCompactIfDone(text: string, taskId: string): boolean {
  for (const target of ['pm', 'dev', 'test'] as const) {
    if (!text.startsWith(COMPACT_PREFIX[target])) continue
    setPendingCompact(taskId, target, false)
    notify(text)
    return true
  }
  return false
}

/** 点击顶栏的会话 ID 复制，方便用命令行 `show <id>` 查这条会话。 */
async function copySessionId() {
  const id = current.value?.id
  if (!id) return
  try {
    await navigator.clipboard.writeText(id)
    notify(`会话 ID 已复制：${id}`)
  } catch {
    const box = document.createElement('textarea')
    box.value = id
    box.style.position = 'fixed'
    box.style.opacity = '0'
    document.body.appendChild(box)
    box.select()
    const copied = document.execCommand('copy')
    box.remove()
    notify(copied ? `会话 ID 已复制：${id}` : `会话 ID：${id}`)
  }
}

function clearStreamTimers() {
  window.clearTimeout(streamTimer)
  streamTimer = undefined
  window.clearInterval(heartbeatTimer)
  heartbeatTimer = undefined
}

function closeStream() {
  clearStreamTimers()
  source?.close()
  source = null
  closeSessionStream()
  // 主动关闭（切会话、删会话）不保留重连意图；后续需要时再 openStream。
  streamRetries = 0
  linkRetries.value = 0
}

/* ---------- 轨迹窗口：按绝对序号定位，不按内容去重 ---------- */

/** 换会话 / 删会话：提示词记录先清空，等用户点到「提示词」页签再重新拉取。 */
function resetTrace() {
  promptRecords.value = []
  promptLoading.value = false
}

/**
 * 连接状态的唯一出口：状态变了才写 ref，避免每次心跳都触发一次重渲染。
 */
function setLinkState(next: LinkState) {
  if (linkState.value !== next) linkState.value = next
}

/** 断线后是否要自动重连：用户主动断开（没有当前会话）就停手。 */
function shouldReconnect(): boolean {
  return Boolean(currentId.value)
}

/**
 * 重连成功后补齐「断线期间漏掉的一切」。
 *
 * 只靠 SSE 的回放不够：那 300 条是进程内总线，后端重启后总线是空的，
 * 而断线期间发生的状态迁移（例如重启把执行中转回讨论态）只会写进 state.json。
 * 所以恢复时必须整体重拉列表 + 当前会话 + 对话 + 轨迹。
 */
async function recoverAfterReconnect() {
  if (recovering) return
  recovering = true
  const id = currentId.value
  try {
    await loadTasks()
    await loadWorkspaces()
    if (id) {
      // 后端重启过，总线回放不可信：当前页签强制重拉，其余角色的快照与轮次作废，
      // 切过去时再按需加载（transcript / 轮次仍是大数据，不随恢复齐拉）。
      // 角色用量与提示词条数随 loadTask 一起回来，不依赖角色快照。
      for (const role of ROLE_ORDER) {
        if (role !== activeRole.value) {
          setRoleSnapshot(role, null)
          setRoleFeed(role, null)
        }
        rolePending[role] = []
      }
      await Promise.all([
        loadTask(id),
        loadChat(id),
        loadFiles(id),
        loadRoleSession(activeRole.value, id, true),
        loadRoleFeed(activeRole.value, id, true),
      ])
    }
    notify('已重新连接后端，数据已刷新')
  } catch (error) {
    // 刚抬起后端时列表接口可能仍在初始化，交给下一轮心跳重试。
    if (!isOfflineError(error)) notify(error instanceof Error ? error.message : '刷新失败')
  } finally {
    recovering = false
  }
}

/**
 * 建一条 SSE 连接，并为它配好保活、断线检测与退避重连。
 *
 * `openStream` 会被「切会话」和「重连」两条路径复用，所以这里不碰 events 数据，
 * 只负责连接本身与连接状态的维护。
 */
function openStream(id: string) {
  source?.close()
  window.clearTimeout(streamTimer)
  streamTimer = undefined
  setLinkState(streamRetries === 0 ? 'connecting' : 'reconnecting')

  const stream = new EventSource(`/api/tasks/${id}/events`)
  source = stream

  stream.onopen = () => {
    if (source !== stream) return
    const recovered = streamRetries > 0
    streamRetries = 0
    linkRetries.value = 0
    setLinkState('open')
    // 断线过就不是「打开即可」，得把断线期间错过的东西补回来。
    if (recovered) void recoverAfterReconnect()
  }

  stream.onmessage = (message) => {
    if (source !== stream) return
    if (linkState.value !== 'open') setLinkState('open')
    try {
      const event = JSON.parse(message.data) as { kind?: string; seq?: number; text?: string; taskId?: string }
      // 对话同步信号：后台阶段（交付汇报、检查报告、压缩回执）追加了聊天记录。
      // 这类写入往往不伴随状态迁移，前端也不会自己去轮询 chat.jsonl，所以必须
      // 由这条信号驱动重读——否则消息会一直躺在磁盘上，等用户下次发消息才出现。
      // 它不写 timeline.md，也不该占用轨迹面板的一行。
      if (event.kind === 'sync') {
        if (currentId.value === id) void loadChat(id)
        return
      }
      // 只有真正落进 timeline.md 的事件才带 seq。时间线事件已由服务端并入轮次
      // 步骤，这里不再单独铺行，只把当前会话的角色窗口标脏，等节流后的增量刷新。
      if (typeof event.seq === 'number' && currentId.value === id) {
        for (const role of ROLE_ORDER) markFeedDirty(role)
      }
      // 手动压缩的收尾回执：结束转圈、弹结果，并刷新一次快照。
      // 必须刷新：`task.compactingPm` 是上一份快照里的 true，不取新的会一直转圈。
      if (event.kind === 'info' && typeof event.text === 'string' && finishCompactIfDone(event.text, id)) {
        scheduleRefresh()
        // 结果同时是一条对话事件，重拉对话才能立刻看到那一行。
        void loadChat(id)
        return
      }
      // 后台聊天收尾：结束「PM 正在思考」，刷新对话。
      if (event.kind === 'chat') void finishChatIfDone(id)
      else if (event.kind !== 'action') scheduleRefresh()
    } catch {
      /* ignore malformed event */
    }
  }

  // 关键：不依赖 EventSource 的自动重试。
  // 后端重启时 Vite 代理回 502 text/plain，按 SSE 规范这是「fail the connection」，
  // 浏览器会直接 CLOSED 且不再重试；生产同源时更是直接 ECONNREFUSED。
  //
  // 额外注意：后端重启后代理会把这条 GET 变成 502 响应并结束流，浏览器在
  // readyState 已是 CLOSED 时也照样会派发一次 error。所以这里统一处理两者。
  stream.onerror = () => {
    if (source !== stream) return
    stream.close()
    source = null
    if (!shouldReconnect()) return
    scheduleReconnect()
  }
}

/** 指数退避：1s、2s、4s 封顶 5s。后端重启通常几秒内就能接回来。 */
function scheduleReconnect() {
  window.clearTimeout(streamTimer)
  streamRetries += 1
  linkRetries.value = streamRetries
  // 探活已经判红了就别退回黄色，避免状态在两个标签之间来回跳。
  if (linkState.value !== 'offline') setLinkState('reconnecting')
  const delay = Math.min(5_000, 1000 * 2 ** Math.min(streamRetries - 1, 3))
  streamTimer = window.setTimeout(() => {
    streamTimer = undefined
    const id = currentId.value
    if (!id || !shouldReconnect()) {
      // 没有选中会话时没有可连的流，状态交给心跳维持。
      return
    }
    openStream(id)
  }, delay)
}

/**
 * 心跳：每 5 秒探一次 `/api/health`。
 *
 * 作用是发现「静默断线」（半开 TCP、代理挂住时 EventSource 不会报错），
 * 以及在后端回来后主动把 SSE 重建起来——代理已经吐过 502，那条 EventSource
 * 永远不会自己活了。间隔取 5 秒：本地探活只有几毫秒，代价可忽略，
 * 而重启后能被 SSE 退避或心跳任一路径尽快接回来。
 */
function startHeartbeat() {
  window.clearInterval(heartbeatTimer)
  heartbeatTimer = window.setInterval(() => {
    // 页面在后台时不探：浏览器会节流定时器，切回来时 onVisibilityChange 会补一次。
    if (document.hidden) return
    void probeBackend()
  }, 5_000)
}

async function probeBackend() {
  let instance: number | undefined
  try {
    const health = await api.health()
    instance = health.instance
  } catch (error) {
    if (!isOfflineError(error)) return
    // 前两次失败只当「重启中」：restart-backend.bat 要先 taskkill 再 build，
    // 这段时间界面标红反而吓人。连续 3 次（约 30 秒）才认定后端真的没起来。
    probeFails += 1
    setLinkState(probeFails >= 3 ? 'offline' : 'reconnecting')
    linkRetries.value = Math.max(linkRetries.value, probeFails)
    if (shouldReconnect() && !streamTimer) scheduleReconnect()
    return
  }
  probeFails = 0

  // 后端重启过：总线是新的，旧流（即使 readyState 还是 OPEN 的半开连接）也收不到
  // 之后的事件，必须丢掉重连。判定不能只看 readyState。
  const restarted = lastInstance !== undefined && instance !== undefined && instance !== lastInstance
  lastInstance = instance

  const wasDisconnected = linkState.value !== 'open' || restarted
  if (restarted || !source) {
    if (currentId.value) {
      // 心跳证明后端已恢复，立刻重建流，不再等退避计时器到点。
      window.clearTimeout(streamTimer)
      streamTimer = undefined
      // 让这次重连被认定为「恢复」，onopen 里才会整体重拉。
      streamRetries = Math.max(streamRetries, 1)
      openStream(currentId.value)
      // 角色会话流也要显式重建：半开连接不会触发 error，不重建就再也收不到 entry 事件。
      openSessionStream(currentId.value)
    }
  } else if (wasDisconnected) {
    setLinkState('open')
    if (currentId.value) void recoverAfterReconnect()
    else await recoverSessionList()
  }
  for (const id of Object.keys(inFlight.value)) void finishChatIfDone(id)
}

/**
 * 后端恢复时一条会话都没有：把列表拉回来。
 *
 * 打开页面时后端正好没起来的话，左侧会是空的，用户会以为「会话全没了」。
 * 这里补一次，拉到了就自动选中一条，和正常打开时的行为对齐。
 */
async function recoverSessionList(): Promise<void> {
  if (tasks.value.length) return
  try {
    await Promise.all([loadTasks(), loadWorkspaces()])
  } catch {
    return
  }
  const savedId = readLastTaskId()
  const saved = savedId ? tasks.value.find((task) => task.id === savedId) : undefined
  const next = saved ?? tasks.value.find((task) => task.status !== 'delivered') ?? tasks.value[0]
  if (next) {
    notify('已重新连接后端，会话列表已恢复')
    await selectTask(next.id)
  }
}

/** 切回前台：立刻探一次，别等下一个心跳周期。 */
function onVisibilityChange() {
  if (document.hidden) return
  void probeBackend()
}

function scheduleRefresh() {
  window.clearTimeout(refreshTimer)
  refreshTimer = window.setTimeout(() => {
    const id = currentId.value
    if (!id) return
    void loadTask(id)
    // 轨迹不在这里重拉：实时事件带 seq，SSE 到达时就已经把条数和窗口接上了；
    // 整段重拉反而会把用户滚出来的窗口缩回一屏，数字看起来像掉了一块。
    // 对话同样要兜一次：不少系统事件是「写 chat.jsonl + 推 info」的组合，
    // 状态没变时 loadTask 不会顺带刷新对话，少了这一下就会漏掉新消息。
    void loadChat(id)
  }, 400)
}

function startPolling() {
  window.clearInterval(pollTimer)
  let ticks = 0
  pollTimer = window.setInterval(() => {
    // 后台聊天轮询兜底（SSE 断开/丢事件时也能收尾）：同时等回复的会话可能不止一个。
    for (const id of Object.keys(inFlight.value)) void finishChatIfDone(id)
    if (!currentId.value) return
    ticks += 1
    // 任务状态与聊天收尾本来就有 SSE 推送；SSE 正常时把兜底轮询降到每 15 秒一次。
    // 每 2.5 秒 loadTask 会替换 current，触发整个会话窗口（含展开的步骤列表）重渲染。
    if (linkState.value === 'open' && ticks % 6 !== 0) return
    if (current.value?.busy) void loadTask(currentId.value)
  }, 2500)
}

async function loadTasks() {
  try {
    // 旧布局（workspace/task-*）里的历史会话不再展示。
    const list = (await api.listTasks()).filter((task) => task.workspaceId !== 'legacy')
    tasks.value = list
    // 顺手用列表里的新快照刷新当前会话：后端升级（DTO 多了字段）或状态变化后，
    // 不需要用户重新点一次会话，也不会继续拿旧对象显示「还没开始聊天」。
    if (currentId.value) {
      const fresh = list.find((item) => item.id === currentId.value)
      if (fresh) {
        current.value = fresh
        syncCompactState(fresh)
      }
    }
  } catch (error) {
    notifyError(error)
  } finally {
    loadingTasks.value = false
  }
}

async function loadWorkspaces() {
  try {
    workspaces.value = await api.listWorkspaces()
  } catch (error) {
    notifyError(error)
  }
}

async function loadTask(id: string) {
  try {
    const task = await api.getTask(id)
    if (currentId.value !== id) return
    const previousStatus = current.value?.status
    current.value = task
    syncCompactState(task)
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value[index] = task
    if (previousStatus !== task.status) {
      // 状态变化时刷新文件列表与聊天（文档重写、打回记录都靠这一步）。
      void loadFiles(id)
      void loadChat(id)
    }
    if (!task.busy) {
      window.clearInterval(pollTimer)
      pollTimer = undefined
    }
  } catch (error) {
    notifyError(error)
  }
}

/**
 * 首屏 / 断线恢复：取最后一段轨迹。
 *
 * 用户已经向上翻过（窗口不在尾部）时只把总数对齐，不覆盖他的阅读位置——
 * 这是之前「数字莫名其妙掉下来」的根因：整段重拉把窗口换成了最后一次屏。
 */
/**
 * 拉取提示词注入记录整表。用户每次切到「提示词」页签都会触发：
 * 记录只增不减，重拉一次最省心，也顺便把执行中新产生的记录带进来。
 */
async function loadPrompts(id: string) {
  promptLoading.value = true
  try {
    const page = await api.prompts(id)
    if (currentId.value !== id) return
    promptRecords.value = page.items
  } catch (error) {
    // 读不到不清空已有记录：离线时用户手里的内容别弄丢。
    if (!isOfflineError(error)) notifyError(error)
  } finally {
    if (currentId.value === id) promptLoading.value = false
  }
}

function loadCurrentPrompts() {
  if (currentId.value) void loadPrompts(currentId.value)
}

async function loadChat(id: string) {
  try {
    const list = await api.chat(id)
    if (currentId.value !== id) return
    messages.value = list
  } catch (error) {
    // 同上：断线期间保留最后一次拿到的对话，重连后由 recoverAfterReconnect 覆盖。
    if (isOfflineError(error)) return
    if (currentId.value === id) messages.value = []
  }
}

async function loadFiles(id: string) {
  try {
    const list = await api.files(id)
    if (currentId.value !== id) return
    files.value = list
  } catch (error) {
    if (isOfflineError(error)) return
    if (currentId.value === id) files.value = []
  }
}

async function openFile(path: string, popup = true) {
  if (!currentId.value) return
  showDiffPreview.value = false
  previewScope.value = 'task'
  codePath.value = null
  previewImage.value = null
  selectedPath.value = path
  tab.value = 'files'
  if (popup) showFilePreview.value = true
  loadingFile.value = true
  try {
    const result = await api.file(currentId.value, path)
    fileContent.value = result.content
    truncated.value = result.truncated
  } catch (error) {
    fileContent.value = `读取失败：${(error as Error).message}`
    truncated.value = false
  } finally {
    loadingFile.value = false
  }
}

/** 点消息里的粘贴图片：会话内资源走 `/file/raw`，直接交给图片预览弹窗。 */
function openChatImage(path: string) {
  if (!currentId.value) return
  showDiffPreview.value = false
  previewScope.value = 'task'
  codePath.value = null
  selectedPath.value = path
  fileContent.value = ''
  truncated.value = false
  loadingFile.value = false
  previewImage.value = api.taskAssetUrl(currentId.value, path)
  showFilePreview.value = true
}

/** 预览项目目录里的文本文件（二进制由后端拒绝，前端也不会发起）。 */
async function openCodeFile(path: string) {
  if (!currentId.value) return
  showDiffPreview.value = false
  previewScope.value = 'code'
  codePath.value = path
  selectedPath.value = null
  showFilePreview.value = true
  truncated.value = false

  // 图片直接交给 <img> 加载，不读成文本。
  if (isImagePath(path)) {
    previewImage.value = api.codeRawUrl(currentId.value, path)
    fileContent.value = ''
    loadingFile.value = false
    return
  }
  previewImage.value = null
  loadingFile.value = true
  try {
    const result = await api.codeFile(currentId.value, path)
    fileContent.value = result.content
    truncated.value = result.truncated
  } catch (error) {
    fileContent.value = `读取失败：${(error as Error).message}`
  } finally {
    loadingFile.value = false
  }
}

/** 改动弹窗：文件 diff 一律以弹窗展示，不再塞在右下角。 */
const diffPath = ref<string | null>(null)
const diffLines = ref<Array<{ op: 'add' | 'del' | 'ctx'; text: string }>>([])
const diffTruncated = ref(false)
const diffLoading = ref(false)
const showDiffPreview = ref(false)

async function openDiff(path: string) {
  if (!currentId.value) return
  showFilePreview.value = false
  diffPath.value = path
  showDiffPreview.value = true
  diffLoading.value = true
  diffLines.value = []
  diffTruncated.value = false
  try {
    const result = await api.gitDiff(currentId.value, path)
    diffLines.value = result.lines
    diffTruncated.value = result.truncated
  } catch (error) {
    diffLines.value = [{ op: 'ctx', text: `读取失败：${(error as Error).message}` }]
  } finally {
    diffLoading.value = false
  }
}

function closeDiff() {
  showDiffPreview.value = false
}

async function selectTask(id: string) {
  if (currentId.value === id) return
  currentId.value = id
  // 每个会话独立记住自己停留的角色标签：切会话回到它上次的标签，新会话从 PM 开始。
  activeRole.value = roleByTask.get(id) ?? 'pm'
  persistLastTaskId(id)
  current.value = null
  messages.value = []
  resetTrace()
  resetRoleSessions()
  closeSessionStream()
  files.value = []
  selectedPath.value = null
  fileContent.value = ''
  showFilePreview.value = false
  showDiffPreview.value = false
  diffPath.value = null
  diffLines.value = []
  codePath.value = null
  previewScope.value = 'task'
  previewImage.value = null
  // 只拉当前页签角色的快照：开发 transcript 可能上百 MB，不能每次开任务都拉三份。
  // 先挂上会话事件流，大快照传输期间到达的新事件会先缓冲，快照落地后按顺序补放。
  openStream(id)
  openSessionStream(id)
  startPolling()
  await Promise.all([
    loadTask(id),
    loadChat(id),
    loadFiles(id),
    loadRoleSession(activeRole.value, id),
    loadRoleFeed(activeRole.value, id),
  ])
  // 刷新页面后恢复：PM 还在后台回复这条聊天，继续显示「PM 正在思考」。
  // 只恢复这一个会话——别的会话有没有在等回复，等切过去时按各自的 chatRunning 判断。
  if ((current.value as Task | null)?.chatRunning) markSending(id, '')
  if ((current.value as Task | null)?.status === 'chatting') tab.value = 'tele'
}

function newRequestId(): string {
  const uuid = globalThis.crypto?.randomUUID?.()
  return uuid ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`
}

async function createTask(workspaceId: string) {
  // 建会话期间锁住入口：点击无响应时再点一次不会变成两个会话。
  if (creating.value) return
  creating.value = true
  creatingIn.value = workspaceId
  try {
    const task = await api.createTask(workspaceId, undefined, newRequestId())
    if (!tasks.value.some((item) => item.id === task.id)) tasks.value.unshift(task)
    notify('会话已创建，先和 PM 聊需求')
    await loadWorkspaces()
    await selectTask(task.id)
  } catch (error) {
    notifyError(error)
  } finally {
    creating.value = false
    creatingIn.value = null
  }
}

async function deleteTask(id: string) {
  const task = tasks.value.find((item) => item.id === id)
  if (!task) return
  if (task.busy) {
    notify('会话正在执行，先停止再删除')
    return
  }
  const ok = window.confirm(
    `从列表删除「${task.title}」？\n\n只移除会话记录：.ai-team 下的文档、报告和项目里的代码都不会被删除。`,
  )
  if (!ok) return
  try {
    await api.deleteTask(id)
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value.splice(index, 1)
    if (currentId.value === id) {
      closeStream()
      current.value = null
      currentId.value = null
      messages.value = []
      resetTrace()
      files.value = []
      selectedPath.value = null
      fileContent.value = ''
      const next = tasks.value[index] ?? tasks.value[index - 1] ?? tasks.value[0]
      if (next) await selectTask(next.id)
    }
    await loadWorkspaces()
    notify('会话已从列表删除，文件仍保留在 .ai-team 下')
  } catch (error) {
    notifyError(error)
  }
}

/** 移除整个工作区：只删软件里的记录，目录、会话文件与项目代码都保留，重开目录会重新加载。 */
async function removeWorkspace(id: string) {
  const workspace = workspaces.value.find((item) => item.id === id)
  if (!workspace) return
  const groupTasks = tasks.value.filter((task) => task.workspaceId === id)
  const running = groupTasks.find((task) => task.busy)
  if (running) {
    notify(`会话「${running.title}」正在执行，先停止再移除工作区`)
    return
  }
  const ok = window.confirm(
    `从列表移除工作区「${workspace.name}」？\n\n只删除 AI Team 里的工作区记录：${workspace.path} 下的会话文档、报告和项目代码都不会被删除。\n\n下次「打开目录」选中这个目录，以前的会话会重新加载出来。`,
  )
  if (!ok) return
  try {
    await api.removeWorkspace(id)
    workspaces.value = workspaces.value.filter((item) => item.id !== id)
    tasks.value = tasks.value.filter((task) => task.workspaceId !== id)
    if (current.value?.workspaceId === id) {
      closeStream()
      current.value = null
      currentId.value = null
      messages.value = []
      resetTrace()
      files.value = []
      selectedPath.value = null
      fileContent.value = ''
      const next = tasks.value[0]
      if (next) await selectTask(next.id)
    }
    await loadWorkspaces()
    await loadTasks()
    notify('工作区已移除，重新打开该目录即可找回历史会话')
  } catch (error) {
    notifyError(error)
  }
}

/** 打开目录后：已有会话就选最近的，否则直接开一个新会话。 */
async function onWorkspaceOpened(workspace: Workspace) {
  showPicker.value = false
  if (!workspaces.value.some((item) => item.id === workspace.id)) {
    workspaces.value.unshift(workspace)
  }
  await loadWorkspaces()
  await loadTasks()
  const existing = tasks.value.find((task) => task.workspaceId === workspace.id)
  if (existing) {
    notify(`已打开 ${workspace.path}`)
    await selectTask(existing.id)
    return
  }
  notify(`已打开 ${workspace.path}`)
  await createTask(workspace.id)
}

async function renameTask(id: string, title: string) {
  try {
    const task = await api.renameTask(id, title)
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value[index] = task
    if (currentId.value === id) current.value = task
  } catch (error) {
    notifyError(error)
  }
}

/** 面板打开时取到的最新快照：静默替换，避免页面一直用落后字段。 */
function onTaskRefreshed(task: Task) {
  const index = tasks.value.findIndex((item) => item.id === task.id)
  if (index >= 0) tasks.value[index] = task
  if (currentId.value === task.id) current.value = task
  syncCompactState(task)
}

/**
 * 目标模式已开启：后端已落盘目标并开始首次追问，这里只拉一次最新快照与对话，
 * 之后的进度全部由 SSE 事件驱动（与普通聊天同一条链路）。
 */
async function onGoalStarted() {
  const id = currentId.value
  if (!id) return
  try {
    await Promise.all([loadTask(id), loadChat(id)])
  } catch (error) {
    if (!isOfflineError(error)) notifyError(error)
  }
  void loadTasks()
}

/** 会话里换了模型 / agent：后端是唯一事实源，把最新快照写回列表与当前会话。 */
function onAgentsSaved(task: Task) {
  const index = tasks.value.findIndex((item) => item.id === task.id)
  if (index >= 0) tasks.value[index] = task
  if (currentId.value === task.id) current.value = task
  syncCompactState(task)
  notify(
    `已更新本会话：PM ${task.pmModel || '默认模型'} / 开发 ${task.devModel || '默认模型'}`,
  )
}

/**
 * 本会话自己还在等上一条回复时发的消息：排进队列，等这条回复结束后按顺序发出。
 * 排队只针对同一个会话——别处正在等回复不该挡住这里。
 */
const chatQueue = ref<{ taskId: string; text: string; images: string[] }[]>([])
const queuedForCurrent = computed(
  () => chatQueue.value.filter((item) => item.taskId === currentId.value).length,
)

async function sendMessage(text: string, images: string[] = []) {
  if (!currentId.value) return
  const id = currentId.value
  // 只有「这个会话自己」还在等上一条回复时才排队：别的会话在跑与这里无关。
  if (isSending(id)) {
    chatQueue.value.push({ taskId: id, text, images })
    return
  }
  await dispatchChat(id, text, images)
}

/**
 * 正在收尾的会话：SSE 事件、轮询、心跳探活三条路径都会调 `finishChatIfDone`，
 * 同一个会话可能同时在途多份。收尾逻辑有两次 `await`，不加这道闸两组请求会
 * 双双通过检查、各自清一次、各自发一条队首消息，把队列发重。
 */
const finishingChats = new Set<string>()

/**
 * 后台聊天收尾：PM 的回复由后端落盘，这里轮询/SSE 任一到达后结束「PM 正在思考」。
 * 回复已出现、或后端已不在回复聊天（失败/被停止）都算结束。
 */
async function finishChatIfDone(id: string) {
  if (finishingChats.has(id)) return
  finishingChats.add(id)
  try {
    // 没有待回复的消息时也要读一次对话：这条 `chat` 事件可能来自「你没发消息、
    // 后台自己写了一轮」（例如交付汇报、测试结果分析、信号通知），此时没有
    // in-flight 记录，直接返回就会把新消息整条丢掉。
    const list = await api.chat(id)
    if (currentId.value === id) messages.value = list
    const wasSending = isSending(id)
    // 任务快照同样要刷新：后台轮开始时 chatRunning 被置为 true，收尾时后端已置回
    // false；不刷新的话会一直停在「PM 正在回复」/停止按钮亮着，直到用户手动刷新
    // （busy 为 false 时兜底轮询也不会跑）。
    const task = await api.getTask(id)
    if (wasSending && !isSending(id)) return
    if (currentId.value === id) {
      current.value = task
      syncCompactState(task)
      // 若这里正是 PM 会话收尾，顺手把仍停在 running 的角色快照拉回真实状态
      // （防止 SSE 丢掉 status=idle 时角色窗口卡在「执行中」）。
      if (roleSessions.value.pm?.status === 'running') {
        void loadRoleSession('pm', id, true)
      }
    }
    const index = tasks.value.findIndex((item) => item.id === id)
    if (index >= 0) tasks.value[index] = task
    if (!wasSending) return
    const last = [...list].reverse().find((message) => message.role === 'user' || message.role === 'pm')
    if (last?.role === 'pm' || !task.chatRunning) {
      clearSending(id)
      dispatchNextQueued(id)
    }
  } catch {
    /* 网络抖动留给下一轮轮询 */
  } finally {
    finishingChats.delete(id)
  }
}

/**
 * 一条回复收尾了，挑下一条能发的排队消息。
 *
 * 优先发刚空闲下来的这个会话自己的消息（用户是在这里连发了几条，自然该按序回来），
 * 再退而取任意「当前没有回复在途」的会话——别的会话是否在等回复，与本会话无关。
 */
function dispatchNextQueued(preferredId?: string) {
  const usable = (item: { taskId: string }) => !isSending(item.taskId)
  let index = preferredId
    ? chatQueue.value.findIndex((item) => item.taskId === preferredId && usable(item))
    : -1
  if (index < 0) index = chatQueue.value.findIndex(usable)
  if (index < 0) return
  const [next] = chatQueue.value.splice(index, 1)
  if (next) void dispatchChat(next.taskId, next.text, next.images)
}

async function dispatchChat(id: string, text: string, images: string[] = []) {
  // 乐观气泡只画正文；图片是真实落盘的文件，等聊天记录回来再一起渲染，
  // 省得为「发送中的缩略图」再复制一份状态。
  markSending(id, text)
  try {
    await api.sendChat(id, text, images)
    // 请求立即返回，PM 在后台回复；先把用户消息刷出来，结果由 finishChatIfDone 收尾。
    if (currentId.value === id) {
      await loadTask(id)
      await loadChat(id)
    }
  } catch (error) {
    notifyError(error)
    clearSending(id)
    // 发失败了：后面排着的消息不能跟着一起卡死，接着往下走（队列有限，不会无限重试）。
    dispatchNextQueued()
    if (currentId.value === id) await loadChat(id)
  }
}

async function retryLastChat() {
  if (!currentId.value) return
  const id = currentId.value
  if (isSending(id)) return
  // 重试的是已经在列表里的那条消息，不能再叠一个乐观气泡。
  markSending(id, '')
  try {
    await api.retryChat(id)
    await loadTask(id)
  } catch (error) {
    notifyError(error)
    clearSending(id)
    if (currentId.value) await loadChat(currentId.value)
  }
}

/** 项目说明书：让 PM 通读项目目录并在项目根写 AGENTS.md。 */
const generatingContext = ref(false)
const contextDisabled = computed(() => Boolean(current.value?.busy))

async function generateContext() {
  if (!currentId.value || generatingContext.value) return
  generatingContext.value = true
  try {
    await api.generateContext(currentId.value)
    notify('PM 已开始通读项目，完成后在「项目」页签查看 AGENTS.md')
    await loadTask(currentId.value)
  } catch (error) {
    notifyError(error)
  } finally {
    generatingContext.value = false
  }
}

/**
 * 按角色停止。新语义没有「暂停」：停止即回空闲，想继续就重新派单或在聊天里说。
 * - `stopPm`：聊天框旁 / 遥测面板 PM 行的停止键 → 停 PM 正在回复的这一轮，
 *   或 PM 侧长任务（写文档/画原型/检查/说明书）；后端按实际在跑的路由；
 * - `stopDev`：遥测面板开发者卡片上的停止键 → 停开发长任务。
 */
async function stopTask(target: 'pm' | 'dev' | 'test') {
  if (!currentId.value) return
  try {
    await api.stopTask(currentId.value, target)
    notify(
      target === 'dev'
        ? '已请求停止开发，进程会安全终止'
        : target === 'test'
          ? '已请求停止测试，进程会安全终止'
          : '已请求停止 PM，当前这一轮会安全终止',
    )
    await loadTask(currentId.value)
    const role = target === 'pm' ? 'pm' : target === 'dev' ? 'dev' : 'test'
    // 停止后的状态由会话 SSE 推回；不在这里重拉整份 transcript（开发角色可能上百 MB）。
    await loadRoleSession(role, currentId.value)
  } catch (error) {
    notifyError(error)
  }
}

/** 用户手动结束执行清单：清单作废，已完成的步骤记录保留。 */
async function stopPlan() {
  if (!currentId.value) return
  try {
    await api.stopPlan(currentId.value)
    notify('执行清单已结束')
    await loadTask(currentId.value)
  } catch (error) {
    notifyError(error)
  }
}

function onSettingsSaved() {
  notify('配置已保存，对新任务、新阶段生效')
}

watch(
  () => current.value?.busy,
  (busy) => {
    if (busy) startPolling()
    else window.clearInterval(pollTimer)
  },
)

onMounted(async () => {
  window.addEventListener('resize', onWindowResize)
  document.addEventListener('visibilitychange', onVisibilityChange)
  await Promise.all([loadTasks(), loadWorkspaces()])
  // 优先恢复上次打开的会话；它被删掉/隐藏了，才按「最近的未交付会话」重挑。
  const savedId = readLastTaskId()
  const saved = savedId ? tasks.value.find((task) => task.id === savedId) : undefined
  const first =
    saved ?? tasks.value.find((task) => task.status !== 'delivered') ?? tasks.value[0]
  if (first) await selectTask(first.id)
  else setLinkState('open')
  // 没有任何会话时 SSE 无从建起，但心跳照样要跑：后端起来后要能自己连回去。
  startHeartbeat()
})

onUnmounted(() => {
  closeStream()
  clearRoleLiveTimer()
  window.clearInterval(pollTimer)
  window.clearTimeout(refreshTimer)
  window.removeEventListener('resize', onWindowResize)
  document.removeEventListener('visibilitychange', onVisibilityChange)
  window.removeEventListener('pointermove', onPanelResize)
  window.removeEventListener('pointerup', stopPanelResize)
  window.removeEventListener('pointercancel', stopPanelResize)
  document.body.classList.remove('panel-resizing')
})
</script>

<template>
  <!-- 设置是完整页面，不是弹窗：打开时替换整个主界面，返回后主界面重新挂载。 -->
  <SettingsPanel
    v-if="showSettings"
    :initial-tab="settingsTab"
    @close="showSettings = false"
    @saved="onSettingsSaved"
  />
  <div
    v-else
    class="layout"
    :class="{ 'panel-hidden': !panelVisible }"
    :style="{ '--panel-width': `${panelWidth}px` }"
  >
    <SessionSidebar
      :workspaces="workspaces"
      :tasks="sidebarTasks"
      :current-id="currentId"
      :loading="loadingTasks"
      :creating="creating"
      :creating-in="creatingIn"
      @select="selectTask"
      @create="createTask"
      @rename="renameTask"
      @delete="deleteTask"
      @remove-workspace="removeWorkspace"
      @open-dir="showPicker = true"
      @open-settings="openSettings('general')"
    />

    <main class="main">
      <header class="topbar">
        <div class="title-block">
          <h2>{{ current?.title || '调度台' }}</h2>
          <p class="sub">
            <template v-if="current">
              <button
                type="button"
                class="ws-badge"
                :title="`切换工作区（当前 ${currentWorkspacePath}）`"
                @click="showPicker = true"
              >
                <em class="meta-label">工作区</em>{{ currentWorkspace?.name || '未命名' }}
              </button>
              <button
                v-if="current?.id"
                type="button"
                class="session-id"
                :title="`会话 ID：${current?.id}（点击复制，可用于命令行 show）`"
                @click="copySessionId"
              >
                <em class="meta-label">会话 ID</em><span class="session-id-text">{{ current?.id }}</span>
              </button>
              <span class="ws-path-inline" :title="`项目目录：${currentWorkspacePath}`">
                <em class="meta-label">目录</em>{{ currentWorkspacePath }}
              </span>
            </template>
            <template v-else>点左侧「打开目录」，选一个项目目录开始</template>
          </p>
        </div>
        <div class="top-actions">
          <!-- 连接状态必须常驻可见：后端重启时界面不能装作一切正常。 -->
          <span
            v-if="linkState !== 'open'"
            class="link-chip"
            :class="linkTone"
            :title="linkText"
          >
            <i></i>{{ linkText }}
          </span>
          <span v-if="current?.busy && linkState === 'open'" class="live-chip"><i></i>执行中</span>
          <span v-if="toast" class="toast">{{ toast }}</span>
          <button
            v-if="current"
            type="button"
            class="btn ghost small"
            :disabled="contextDisabled || generatingContext"
            :title="`让 PM 通读项目目录，在项目根生成 AGENTS.md（给 AI 的项目说明书）：${currentWorkspacePath}`"
            @click="generateContext"
          >
            {{ generatingContext ? '提交中…' : '项目说明书' }}
          </button>
          <div v-if="current && currentWorkspace" class="open-wrap">
            <button
              type="button"
              class="btn ghost small open-trigger"
              :disabled="Boolean(openingApp)"
              :title="`用外部程序打开：${currentWorkspace.path}`"
              @click.stop="toggleOpenMenu"
            >
              <svg viewBox="0 0 24 24" class="i">
                <path d="M3 7h6l2 2h10v9H3z" />
                <path d="M12 16.5V11M9.5 13.5L12 11l2.5 2.5" />
              </svg>
              打开
              <svg viewBox="0 0 24 24" class="caret"><path d="M7 10l5 5 5-5" /></svg>
            </button>
            <div v-if="openMenu" class="menu-scrim" @click="openMenu = false"></div>
            <div v-if="openMenu" class="open-menu">
              <button
                v-for="item in OPEN_TARGETS"
                :key="item.key"
                type="button"
                class="open-item"
                :disabled="Boolean(openingApp)"
                @click="openIn(item.key)"
              >
                <span>{{ item.label }}</span>
                <em v-if="item.hint">{{ item.hint }}</em>
              </button>
            </div>
          </div>
          <button
            v-if="current"
            type="button"
            class="btn ghost small panel-toggle"
            @click="showPanel = !showPanel"
          >
            {{ showPanel ? '隐藏面板' : '显示面板' }}
          </button>
        </div>
      </header>

      <StatusBar v-if="current" :task="current" />

      <div v-if="current" class="role-tabs" role="tablist" aria-label="角色会话">
        <button
          v-for="role in ROLE_ORDER"
          :key="role"
          type="button"
          class="role-tab"
          :class="[role, { active: activeRole === role }]"
          role="tab"
          :aria-selected="activeRole === role"
          @click="openRole(role)"
        >
          <span class="role-dot" :class="role"></span>
          <span>{{ ROLE_LABELS[role] }}</span>
          <span
            v-if="roleTabRunning(role)"
            class="role-tab-busy"
            title="正在执行"
          ></span>
          <em v-if="roleTabQueued(role)" class="role-tab-queue">
            {{ roleTabQueued(role) }}
          </em>
          <span
            v-if="roleUsageText(role)"
            class="role-tab-usage"
            title="当前上下文用量"
          >{{ roleUsageText(role) }}</span>
        </button>
      </div>

      <ChatPanel
        :role="activeRole"
        :task="current"
        :snapshot="activeSnapshot"
        :role-loading="roleLoading[activeRole]"
        :live-text="roleLive[activeRole].text"
        :live-thought="roleLive[activeRole].thought"
        :messages="messages"
        :feed="roleFeeds[activeRole]"
        :prompt-records="promptRecords"
        :prompt-loading="promptLoading"
        :pending-message="activeRole === 'pm' ? pendingForCurrent : null"
        :sending="activeRole === 'pm' ? sendingHere : false"
        :queued="activeRole === 'pm' ? queuedForCurrent : undefined"
        :project-root="currentWorkspacePath"
        :compacting-pm="compactingPm"
        :compacting-dev="compactingDev"
        :compacting-test="compactingTest"
        :slash-commands="activeCommands"
        :context-usage="activeSnapshot?.usage"
        @send="onPanelSend"
        @notice="notify"
        @open-file="openFile"
        @open-image="openChatImage"
        @retry="retryLastChat"
        @stop="onPanelStop"
        @compact="compactSession"
        @new-session="newRoleSession(activeRole)"
        @refresh="refreshRoleSession(activeRole)"
        @config="setRoleConfig(activeRole, $event)"
        @ensure-turn-steps="ensureTurnSteps(activeRole, $event)"
        @load-turn-steps="loadTurnSteps(activeRole, $event.turnId, $event.offset)"
        @load-older-turns="loadOlderTurns(activeRole)"
        @load-prompts="loadCurrentPrompts"
        @agents-saved="onAgentsSaved"
        @task-refreshed="onTaskRefreshed"
        @goal-started="onGoalStarted"
      >
      </ChatPanel>
    </main>

    <div
      v-if="panelVisible"
      class="panel-resizer"
      :class="{ dragging: resizingPanel }"
      role="separator"
      aria-orientation="vertical"
      aria-label="拖动调整右侧面板宽度"
      tabindex="0"
      title="拖动调整右侧面板宽度，双击复位"
      @pointerdown="startPanelResize"
      @dblclick="resetPanelWidth"
      @keydown.left.prevent="nudgePanelWidth(24)"
      @keydown.right.prevent="nudgePanelWidth(-24)"
    ></div>

    <RightPanel
      v-if="panelVisible && current"
      :tab="tab"
      :task="current"
      :files="files"
      :selected-path="selectedPath"
      :diff-path="diffPath"
      :code-path="codePath"
      :work-dir="currentWorkspacePath"
      :workspace-name="currentWorkspace?.name"
      @tab="tab = $event"
      @open-file="openFile"
      @open-code="openCodeFile"
      @open-diff="openDiff"
      @open-dir="openArtifactDir"
      @stop-agent="stopTask($event)"
      @stop-plan="stopPlan"
      @open-settings="openSettings('skills')"
      @open-role="openRole($event)"
    />

    <FilePreviewModal
      v-if="showFilePreview && (selectedPath || codePath)"
      :path="selectedPath ?? codePath ?? ''"
      :content="fileContent"
      :image-url="previewImage"
      :truncated="truncated"
      :loading="loadingFile"
      :project-root="previewScope === 'code' ? currentWorkspacePath : ''"
      @close="showFilePreview = false"
    />
    <DiffModal
      v-if="showDiffPreview && diffPath"
      :path="diffPath"
      :lines="diffLines"
      :truncated="diffTruncated"
      :loading="diffLoading"
      :task-id="currentId ?? ''"
      :project-root="currentWorkspacePath"
      @close="closeDiff"
    />

    <WorkspacePicker
      v-if="showPicker"
      :initial-path="currentWorkspacePath"
      @close="showPicker = false"
      @opened="onWorkspaceOpened"
    />

  </div>
</template>
