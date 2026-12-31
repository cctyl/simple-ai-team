import { reactive } from 'vue'
import { api, type CliKind, type ModelInfo, type ModelListSnapshot } from './api'

/**
 * 各 CLI 的可用模型列表：会话弹层（SessionAgents）与设置面板共用同一份响应式状态。
 *
 * 真正的缓存与刷新都在后端：后端把模型列表持久化在设置库，启动后异步刷新一次
 * 当前配置用到的 CLI，持续运行时每天本地 07:00 再刷新一次；完成后经
 * `/api/models/events` SSE 推送，这里收到就更新界面。前端不再写 localStorage。
 */

export const MODEL_LIST_CLIS: CliKind[] = ['pi', 'codebuddy', 'opencode']
export const MODEL_LIST_LABELS: Record<CliKind, string> = {
  pi: 'Pi',
  codebuddy: 'CodeBuddy',
  opencode: 'OpenCode',
}

export const modelLists = reactive<Record<CliKind, ModelInfo[]>>({
  pi: [],
  codebuddy: [],
  opencode: [],
})
export const modelListFetchedAt = reactive<Record<CliKind, string>>({
  pi: '',
  codebuddy: '',
  opencode: '',
})
export const modelListRefreshing = reactive<Record<CliKind, boolean>>({
  pi: false,
  codebuddy: false,
  opencode: false,
})

const ensured = new Set<CliKind>()
const refreshInFlight = new Map<CliKind, Promise<ModelInfo[]>>()
/** 后端每 15 秒发一次 ping；超过这个时间没收到任何消息就认为旧连接已失效。 */
const WATCHDOG_MS = 40_000
let source: EventSource | null = null
let retryTimer: number | undefined
let watchdogTimer: number | undefined
let started = false

function applySnapshot(snapshot: ModelListSnapshot) {
  if (!MODEL_LIST_CLIS.includes(snapshot.cli) || !Array.isArray(snapshot.models)) return
  modelLists[snapshot.cli] = snapshot.models
  modelListFetchedAt[snapshot.cli] = snapshot.fetchedAt
}

function armWatchdog(stream: EventSource) {
  window.clearTimeout(watchdogTimer)
  watchdogTimer = window.setTimeout(() => {
    if (source !== stream) return
    // 后端重启后 Vite 代理可能不关闭旧流，EventSource 也收不到 error；靠心跳超时主动重连。
    stream.close()
    source = null
    openModelEvents()
  }, WATCHDOG_MS)
}

function openModelEvents() {
  if (!started) return
  const stream = new EventSource('/api/models/events')
  source = stream
  armWatchdog(stream)
  stream.addEventListener('ping', () => {
    if (source === stream) armWatchdog(stream)
  })
  stream.onmessage = (message) => {
    if (source !== stream) return
    armWatchdog(stream)
    try {
      applySnapshot(JSON.parse(message.data) as ModelListSnapshot)
    } catch {
      /* ignore malformed event */
    }
  }
  stream.onerror = () => {
    if (source !== stream) return
    window.clearTimeout(watchdogTimer)
    stream.close()
    source = null
    window.clearTimeout(retryTimer)
    // 后端重启或代理断开时 EventSource 不会自行恢复，固定 2 秒重连。
    retryTimer = window.setTimeout(openModelEvents, 2000)
  }
}

/** 页面启动后调用一次：订阅后端模型列表更新流。 */
export function startModelCatalog(): void {
  if (started) return
  started = true
  openModelEvents()
}

/** 某个 CLI 还没有列表时向后端要一次缓存；后端没有缓存也会顺手在后台补拉。 */
export function ensureModelList(cli: CliKind): void {
  if (modelListRefreshing[cli] || ensured.has(cli) || modelLists[cli].length > 0) return
  ensured.add(cli)
  void api
    .listModels(cli, false)
    .then((list) => {
      if (list.length > 0 && modelLists[cli].length === 0) modelLists[cli] = list
    })
    .catch(() => {
      ensured.delete(cli)
    })
}

/** 手动刷新（输入框右侧 ↻）：强制后端重新探测，返回错误交给调用方提示。 */
export function refreshModelList(cli: CliKind): Promise<ModelInfo[]> {
  const running = refreshInFlight.get(cli)
  if (running) return running
  modelListRefreshing[cli] = true
  ensured.add(cli)
  const task = api
    .listModels(cli, true)
    .then((list) => {
      modelLists[cli] = list
      if (!modelListFetchedAt[cli]) {
        modelListFetchedAt[cli] = new Date().toLocaleTimeString('zh-CN', {
          hour: '2-digit',
          minute: '2-digit',
        })
      }
      return list
    })
    .finally(() => {
      modelListRefreshing[cli] = false
      refreshInFlight.delete(cli)
    })
  refreshInFlight.set(cli, task)
  return task
}
