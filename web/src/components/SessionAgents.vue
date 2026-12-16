<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { api, type AgentPatch, type CliKind, type ModelInfo, type Task } from '../api'
import ModelCombobox from './ModelCombobox.vue'

// 会话级的「模型 / agent」切换入口，挂在聊天输入框旁边。
// 模型随时可改；agent（CLI 类型）只在会话还没开始聊天时可改——CLI 的会话记录
// 存在各自程序里，换 CLI 就续不上原来的对话。
const props = defineProps<{
  task: Task | null
  /** PM 侧在跑（回复聊天或 PM 自己的长任务）：PM 的会话正被占着。 */
  pmBusy?: boolean
  /** 开发侧在跑：开发的会话正被占着。 */
  devBusy?: boolean
  /** PM 会话是否真的聊过（没聊过就没有可压缩的上下文）。 */
  pmReady?: boolean
  /** 正在压缩哪个角色的会话（PM 与开发各自独立）。 */
  compactingPm?: boolean
  compactingDev?: boolean
}>()

const emit = defineEmits<{
  saved: [task: Task]
  /** 打开面板时取到的最新快照，交给上层静默刷新。 */
  refreshed: [task: Task]
  /** 手动压缩某个角色的会话上下文。 */
  compact: [target: 'pm' | 'dev']
}>()

const CLIS: Array<{ value: CliKind; label: string }> = [
  { value: 'pi', label: 'Pi' },
  { value: 'codebuddy', label: 'CodeBuddy' },
  { value: 'opencode', label: 'OpenCode' },
]
const CLI_VALUES: CliKind[] = CLIS.map((item) => item.value)

/** 与设置面板共用同一份模型列表缓存，避免重复执行 CLI 命令。 */
const STORAGE_KEY = 'ai-team-model-lists'

const rootEl = ref<HTMLDivElement | null>(null)
const popEl = ref<HTMLDivElement | null>(null)
const open = ref(false)
const popStyle = ref<Record<string, string>>({})
const error = ref('')
const saving = ref(false)

const pmCli = ref<CliKind>('pi')
const devCli = ref<CliKind>('codebuddy')
const testCli = ref<CliKind>('codebuddy')
const pmModel = ref('')
const devModel = ref('')
const testModel = ref('')

const modelLists = reactive<Record<CliKind, ModelInfo[]>>({ pi: [], codebuddy: [], opencode: [] })
const refreshing = reactive<Record<CliKind, boolean>>({
  pi: false,
  codebuddy: false,
  opencode: false,
})

/** 页面上可能还留着旧版本的 task 快照（字段缺失），缺字段时退回忙闲判断，别误报「正在执行」。 */
const locked = computed(() => {
  const task = props.task
  if (!task) return false
  if (typeof task.agentsLocked === 'boolean') return task.agentsLocked
  return Boolean(task.busy)
})
/**
 * 弹层只看「有没有会话」：模型在进程启动时就被取走，改它不影响已经在跑的那一轮，
 * 所以执行中也允许打开（只对下一次运行生效）。真正要独占会话的是压缩，见下面按角色判定。
 */
const disabled = computed(() => !props.task)
/** PM / 开发各自的忙闲：谁的进程在跑，就只锁谁的压缩入口。 */
const pmRunning = computed(() => Boolean(props.pmBusy))
const devRunning = computed(() => Boolean(props.devBusy))

function roleCli(value: CliKind | undefined, role: 'pm' | 'dev'): CliKind {
  if (value && CLI_VALUES.includes(value)) return value
  return role === 'pm' ? 'pi' : 'codebuddy'
}

function roleModel(value: string | undefined): string {
  return value ?? ''
}

function shortModel(model?: string | null): string {
  const text = (model ?? '').trim()
  if (!text) return '默认模型'
  return text
}

const pmLabel = computed(() => shortModel(props.task?.pmModel))
const devLabel = computed(() => shortModel(props.task?.devModel))
const testLabel = computed(() => shortModel(props.task?.testModel))

/* ---------- 手动压缩：两个角色各一个入口 ---------- */

const compactPmBusy = computed(() => Boolean(props.compactingPm))
const compactDevBusy = computed(() => Boolean(props.compactingDev))
const compactPmDisabled = computed(
  () => disabled.value || pmRunning.value || compactPmBusy.value || props.pmReady === false,
)
const compactDevDisabled = computed(
  () => disabled.value || devRunning.value || compactDevBusy.value || !props.task?.devSessionId,
)
const compactPmTitle = computed(() => {
  if (compactPmBusy.value) return '正在压缩 PM 会话，等它完成'
  if (pmRunning.value) return 'PM 正在回复或执行，等这一轮结束再压缩'
  if (props.pmReady === false) return '还没和 PM 聊过，没有可压缩的上下文'
  return '压缩与 PM 的对话上下文（开发在跑时也能压，不影响开发）'
})
const compactDevTitle = computed(() => {
  if (compactDevBusy.value) return '正在压缩开发会话，等它完成'
  if (devRunning.value) return '开发正在执行，压它的上下文会打断这一轮'
  if (!props.task?.devSessionId) return '开发会话还没建立（PM 还没派过活）'
  return '压缩开发会话的上下文'
})

function readStored(): Partial<Record<CliKind, { list: ModelInfo[]; fetchedAt?: string }>> {
  try {
    return JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}')
  } catch {
    return {}
  }
}

function loadStored() {
  const stored = readStored()
  for (const cli of CLI_VALUES) {
    const entry = stored[cli]
    if (entry?.list?.length) modelLists[cli] = entry.list
  }
}

function persist(cli: CliKind) {
  const stored = readStored()
  stored[cli] = {
    list: modelLists[cli],
    fetchedAt: new Date().toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' }),
  }
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(stored))
  } catch {
    /* 隐私模式下存不了，本次会话内仍可用 */
  }
}

async function refreshModels(cli: CliKind) {
  if (refreshing[cli]) return
  refreshing[cli] = true
  error.value = ''
  try {
    // refresh=true：跳过服务端 10 分钟缓存，真正重新执行 CLI 命令
    modelLists[cli] = await api.listModels(cli, true)
    persist(cli)
  } catch (err) {
    error.value = `模型列表获取失败：${(err as Error).message}（仍可手动输入）`
  } finally {
    refreshing[cli] = false
  }
}

function positionPop() {
  const trigger = rootEl.value?.querySelector('.agents-trigger')
  if (!trigger) return
  const rect = trigger.getBoundingClientRect()
  const width = Math.min(348, window.innerWidth - 16)
  const estimate = 430
  const spaceBelow = window.innerHeight - rect.bottom
  const openUp = spaceBelow < estimate + 8 && rect.top > spaceBelow
  const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8))
  popStyle.value = {
    width: `${width}px`,
    left: `${left}px`,
    ...(openUp
      ? { bottom: `${Math.round(window.innerHeight - rect.top + 6)}px` }
      : { top: `${Math.round(rect.bottom + 6)}px` }),
  }
}

function applyTask(task: Task) {
  pmCli.value = roleCli(task.pmCli, 'pm')
  devCli.value = roleCli(task.devCli, 'dev')
  testCli.value = roleCli(task.testCli, 'dev')
  pmModel.value = roleModel(task.pmModel)
  devModel.value = roleModel(task.devModel)
  testModel.value = roleModel(task.testModel)
}

function syncFromTask() {
  const task = props.task
  if (task) applyTask(task)
}

async function toggle() {
  if (open.value) {
    open.value = false
    return
  }
  const task = props.task
  if (disabled.value || !task) return
  syncFromTask()
  error.value = ''
  positionPop()
  open.value = true

  // 页面上的快照可能落后（后端刚升级、别处改过设置），打开时对一次最新值。
  const fresh = await api.getTask(task.id).catch(() => null)
  if (!fresh || !open.value || props.task?.id !== fresh.id) return
  emit('refreshed', fresh)
  // props 要等父组件重渲染才更新，这里直接用返回值填，避免闪一下旧值。
  applyTask(fresh)
}

function close() {
  open.value = false
  error.value = ''
}

/** 只提交真正改动过的字段：没动过的模型不能被写成会话覆盖值，否则会脱离设置默认。 */
function buildPatch(
  cli: CliKind,
  model: string,
  currentCli: CliKind,
  currentModel: string,
): AgentPatch | null {
  const patch: AgentPatch = {}
  if (cli !== currentCli) patch.cli = cli
  if (model.trim() !== currentModel) patch.model = model.trim()
  return Object.keys(patch).length ? patch : null
}

async function save() {
  const task = props.task
  if (!task || saving.value) return
  const pm = buildPatch(
    pmCli.value,
    pmModel.value,
    roleCli(task.pmCli, 'pm'),
    roleModel(task.pmModel),
  )
  const dev = buildPatch(
    devCli.value,
    devModel.value,
    roleCli(task.devCli, 'dev'),
    roleModel(task.devModel),
  )
  const test = buildPatch(
    testCli.value,
    testModel.value,
    roleCli(task.testCli, 'dev'),
    roleModel(task.testModel),
  )
  if (!pm && !dev && !test) {
    open.value = false
    return
  }
  saving.value = true
  error.value = ''
  try {
    const updated = await api.updateTaskAgents(task.id, {
      ...(pm ? { pm } : {}),
      ...(dev ? { dev } : {}),
      ...(test ? { test } : {}),
    })
    emit('saved', updated)
    open.value = false
  } catch (err) {
    error.value = (err as Error).message
  } finally {
    saving.value = false
  }
}

function onDocClick(event: MouseEvent) {
  const target = event.target as Node
  if (rootEl.value?.contains(target) || popEl.value?.contains(target)) return
  // 模型下拉列表 Teleport 在 body 上，不在 popEl 内；点它是在选模型，不能当成点外部。
  if (target instanceof Element && target.closest('.combo-list')) return
  open.value = false
}

function onReposition() {
  if (open.value) positionPop()
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && open.value) {
    event.stopPropagation()
    close()
  }
}

// 切到别的会话时把弹层收起来，避免显示上一个会话的配置。
watch(
  () => props.task?.id,
  () => {
    open.value = false
    error.value = ''
  },
)

onMounted(() => {
  loadStored()
  document.addEventListener('mousedown', onDocClick)
  window.addEventListener('resize', onReposition)
  window.addEventListener('scroll', onReposition, true)
  window.addEventListener('keydown', onKeydown)
})

onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onDocClick)
  window.removeEventListener('resize', onReposition)
  window.removeEventListener('scroll', onReposition, true)
  window.removeEventListener('keydown', onKeydown)
})
</script>

<template>
  <div ref="rootEl" class="agents">
    <button
      type="button"
      class="agents-trigger"
      :class="{ open }"
      :disabled="disabled"
      :title="
        disabled
          ? '先选择或新建会话'
          : '切换本会话 PM / 开发使用的模型与 agent（正在跑的那一轮不受影响）'
      "
      @click="toggle"
    >
      <span class="agents-rows">
        <span class="agents-row">
          <span class="role-dot pm">PM</span>
          <span class="model-name">{{ pmLabel }}</span>
        </span>
        <span class="agents-row">
          <span class="role-dot dev">DEV</span>
          <span class="model-name">{{ devLabel }}</span>
        </span>
        <span class="agents-row">
          <span class="role-dot test">TEST</span>
          <span class="model-name">{{ testLabel }}</span>
        </span>
      </span>
      <svg viewBox="0 0 24 24" class="chev"><path d="M6 9l6 6 6-6" /></svg>
    </button>

    <Teleport to="body">
      <div v-if="open" ref="popEl" class="agents-pop" :style="popStyle">
        <header class="agents-head">
          <b>本会话的模型</b>
          <span class="agents-sub">只影响这个会话，设置里的值是新建会话的默认值</span>
          <span class="agents-sub">改模型不影响正在运行的那一轮，从下一次运行开始生效</span>
        </header>

        <p v-if="locked" class="agents-lock">
          有角色正在执行：等这一轮结束再换 agent，模型仍可随时更换。
        </p>
        <p v-else class="agents-unlock">
          agent 可以随时换：换 PM 会重开会话，下一轮把完整聊天记录交给新 agent；
          换开发则从全新上下文开始，PM 的任务书和文档就是它的全部输入。
        </p>

        <section class="agent-block">
          <div class="agent-head">
            <span class="role-dot pm">PM</span>
            <span class="agent-role">项目经理（与你对话、写文档、做检查）</span>
            <button
              type="button"
              class="mini-compact"
              :class="{ busy: compactPmBusy }"
              :disabled="compactPmDisabled"
              :title="compactPmTitle"
              @click.stop="emit('compact', 'pm')"
            >
              <span v-if="compactPmBusy" class="spin"></span>
              {{ compactPmBusy ? '压缩中…' : '压缩' }}
            </button>
          </div>
          <div class="cli-switch" :class="{ locked }">
            <button
              v-for="option in CLIS"
              :key="option.value"
              type="button"
              class="cli-opt"
              :class="{ on: pmCli === option.value }"
              :disabled="locked || saving"
              @click="pmCli = option.value"
            >
              {{ option.label }}
            </button>
          </div>
          <ModelCombobox
            v-model="pmModel"
            :options="modelLists[pmCli]"
            :loading="refreshing[pmCli]"
            placeholder="留空使用 CLI 默认模型"
            @refresh="refreshModels(pmCli)"
          />
        </section>

        <section class="agent-block">
          <div class="agent-head">
            <span class="role-dot dev">DEV</span>
            <span class="agent-role">开发（在项目目录里写代码）</span>
            <button
              type="button"
              class="mini-compact"
              :class="{ busy: compactDevBusy }"
              :disabled="compactDevDisabled"
              :title="compactDevTitle"
              @click.stop="emit('compact', 'dev')"
            >
              <span v-if="compactDevBusy" class="spin"></span>
              {{ compactDevBusy ? '压缩中…' : '压缩' }}
            </button>
          </div>
          <div class="cli-switch" :class="{ locked }">
            <button
              v-for="option in CLIS"
              :key="option.value"
              type="button"
              class="cli-opt"
              :class="{ on: devCli === option.value }"
              :disabled="locked || saving"
              @click="devCli = option.value"
            >
              {{ option.label }}
            </button>
          </div>
          <ModelCombobox
            v-model="devModel"
            :options="modelLists[devCli]"
            :loading="refreshing[devCli]"
            placeholder="留空使用 CLI 默认模型"
            @refresh="refreshModels(devCli)"
          />
        </section>

        <section class="agent-block">
          <div class="agent-head">
            <span class="role-dot test">TEST</span>
            <span class="agent-role">测试（按用例独立验收，与开发会话分开）</span>
          </div>
          <div class="cli-switch" :class="{ locked }">
            <button
              v-for="option in CLIS"
              :key="option.value"
              type="button"
              class="cli-opt"
              :class="{ on: testCli === option.value }"
              :disabled="locked || saving"
              @click="testCli = option.value"
            >
              {{ option.label }}
            </button>
          </div>
          <ModelCombobox
            v-model="testModel"
            :options="modelLists[testCli]"
            :loading="refreshing[testCli]"
            placeholder="留空使用 CLI 默认模型"
            @refresh="refreshModels(testCli)"
          />
          <p class="agent-hint">换测试 agent/模型从下一次测试生效；测试会话上下文坏了会换新会话重跑。</p>
        </section>

        <p v-if="error" class="agents-error">{{ error }}</p>

        <footer class="agents-foot">
          <button type="button" class="agents-btn ghost" :disabled="saving" @click="close">
            取消
          </button>
          <button type="button" class="agents-btn primary" :disabled="saving" @click="save">
            {{ saving ? '保存中…' : '应用' }}
          </button>
        </footer>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.agents {
  display: flex;
  align-items: center;
}

.agents-trigger {
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: min(320px, 52vw);
  padding: 4px 8px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--card);
  color: var(--muted-fg);
  font-size: 11px;
  line-height: 1.2;
  cursor: pointer;
  transition: border-color 0.15s ease, background 0.15s ease;
}

.agents-trigger:hover:not(:disabled),
.agents-trigger.open {
  border-color: var(--accent);
  background: var(--accent-soft);
  color: var(--fg);
}

.agents-trigger:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.role-dot {
  flex: none;
  display: inline-grid;
  place-items: center;
  height: 15px;
  min-width: 20px;
  padding: 0 4px;
  border-radius: 4px;
  font-size: 9.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.role-dot.pm {
  background: #dbeafe;
  color: #1d4ed8;
}

.role-dot.dev {
  background: #dcfce7;
  color: #15803d;
}

.role-dot.test {
  background: #fef3c7;
  color: #b45309;
}

.agent-hint {
  margin: 6px 0 0;
  font-size: 11px;
  color: #94a3b8;
  line-height: 1.5;
}

.agents-rows {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}

.agents-row {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}

.model-name {
  min-width: 0;
  max-width: 260px;
  word-break: break-all;
  font-variant-numeric: tabular-nums;
}

.chev {
  flex: none;
  width: 12px;
  height: 12px;
  border: 0;
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
  opacity: 0.7;
}

.agents-pop {
  position: fixed;
  z-index: 1000;
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--card);
  box-shadow: 0 14px 36px rgba(15, 23, 42, 0.18);
  animation: agents-in 0.12s ease;
}

@keyframes agents-in {
  from {
    opacity: 0;
    transform: translateY(4px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

.agents-head {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.agents-head b {
  font-size: 12.5px;
  color: var(--fg);
}

.agents-sub {
  font-size: 10.5px;
  color: var(--faint);
}

.agents-lock,
.agents-unlock {
  margin: 0;
  padding: 6px 8px;
  border-radius: 6px;
  font-size: 10.5px;
  line-height: 1.5;
}

.agents-lock {
  background: #fff7ed;
  color: #b45309;
}

.agents-unlock {
  background: #ecfdf5;
  color: #15803d;
}

.agent-block {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.agent-head {
  display: flex;
  align-items: center;
  gap: 6px;
}

.agent-role {
  font-size: 10.5px;
  color: var(--muted-fg);
}

/* 手动压缩：每个角色一个入口，PM 与工具行那个按钮共享同一份状态 */
.mini-compact {
  flex: none;
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 8px;
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--card);
  color: var(--muted-fg);
  font-size: 10.5px;
  line-height: 1.5;
  cursor: pointer;
  transition: border-color 0.15s ease, background 0.15s ease, color 0.15s ease;
}

.mini-compact:hover:not(:disabled) {
  border-color: var(--accent);
  background: var(--accent-soft);
  color: var(--fg);
}

.mini-compact:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.mini-compact.busy {
  opacity: 1;
  border-color: var(--accent-line);
  background: var(--accent-soft);
  color: var(--accent);
  cursor: progress;
}

.spin {
  width: 9px;
  height: 9px;
  flex: none;
  border: 1.6px solid currentColor;
  border-right-color: transparent;
  border-radius: 50%;
  animation: spin 0.7s linear infinite;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

.cli-switch {
  display: flex;
  gap: 4px;
  padding: 2px;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-soft);
}

.cli-opt {
  flex: 1;
  padding: 4px 0;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--muted-fg);
  font-size: 11px;
  cursor: pointer;
}

.cli-opt.on {
  background: var(--card);
  box-shadow: 0 1px 3px rgba(15, 23, 42, 0.12);
  color: var(--fg);
}

.cli-switch.locked {
  opacity: 0.55;
  cursor: not-allowed;
}

.cli-opt:disabled {
  cursor: not-allowed;
  opacity: 0.75;
}

.agents-error {
  margin: 0;
  color: var(--danger);
  font-size: 10.5px;
  line-height: 1.5;
}

.agents-foot {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
}

.agents-btn {
  padding: 5px 12px;
  border-radius: 6px;
  font-size: 11.5px;
  cursor: pointer;
}

.agents-btn.ghost {
  border: 1px solid var(--border);
  background: var(--card);
  color: var(--muted-fg);
}

.agents-btn.primary {
  border: 1px solid var(--accent);
  background: var(--accent);
  color: #fff;
}

.agents-btn:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}
</style>
