<script setup lang="ts">
import { computed } from 'vue'
import type { Status, Task } from '../api'

const props = defineProps<{ task: Task }>()

interface Step {
  key: string
  label: string
  actor: string
}

const normalSteps: Step[] = [
  { key: 'chat', label: '需求讨论', actor: '你 + PM' },
  { key: 'docs', label: '产出文档', actor: 'PM' },
  { key: 'dev', label: '开发实现', actor: '开发' },
  { key: 'review', label: 'PM 复审', actor: 'PM' },
  { key: 'accept', label: '验收交付', actor: '你' },
]
const patchSteps: Step[] = [
  { key: 'patchDocs', label: '补丁文档', actor: 'PM' },
  { key: 'patchDev', label: '开发修改', actor: '开发' },
  { key: 'patchDone', label: '回到交付态', actor: '调度器' },
]
const opsSteps: Step[] = [
  { key: 'ops', label: 'PM 处理文档', actor: 'PM' },
  { key: 'opsCommit', label: '受控提交', actor: '调度器' },
  { key: 'opsDone', label: '完成', actor: '—' },
]

/** 正在执行补丁 / 运维（含暂停挂起在其中的情况）。 */
const patchRunning = computed(
  () =>
    props.task.status === 'patchRunning' ||
    (props.task.status === 'paused' && props.task.pausedFrom === 'patchRunning'),
)
const opsRunning = computed(
  () =>
    props.task.status === 'opsRunning' ||
    (props.task.status === 'paused' && props.task.pausedFrom === 'opsRunning'),
)

/** 需求流程里的状态：出现它就说明已经进入下一轮 REQ，轨道该回到需求。 */
const REQ_STATUSES: Status[] = [
  'inputReady',
  'chatting',
  'docsGenerating',
  'docsReady',
  'awaitingDocConfirm',
  'devRunning',
  'devFixing',
  'reviewing',
  'awaitingAcceptance',
]

/**
 * 最近一次执行的变更轨道。从最新一条状态变化往回找：
 * 先遇到补丁/运维就停在那个轨道；先遇到需求流程状态就说明已经开了新需求。
 */
const lastChange = computed<{ track: 'patch' | 'ops'; at: string } | null>(() => {
  const history = props.task.history ?? []
  for (let index = history.length - 1; index >= 0; index -= 1) {
    const { from, to, at } = history[index]
    if (to === 'opsRunning') return { track: 'ops', at }
    if (to === 'patchRunning') return { track: 'patch', at }
    // 变更跑完回到 chatting 不算开了新需求，继续往前找。
    if (to === 'chatting' && (from === 'opsRunning' || from === 'patchRunning')) continue
    if (REQ_STATUSES.includes(to)) return null
  }
  return null
})

/** 需求真正开工过的状态：有这些记录，才认为这个会话属于 REQ 轨道。 */
const REQ_STARTED: Status[] = ['docsGenerating', 'awaitingDocConfirm', 'devRunning', 'devFixing', 'reviewing', 'awaitingAcceptance']
const hasStartedReq = computed(() =>
  (props.task.history ?? []).some((item) => REQ_STARTED.includes(item.to)),
)

/** 待确认的变更 / 动作代表 PM 已经判断出类型，可以提前显示对应轨道。 */
const pendingTrack = computed<'req' | 'patch' | 'ops' | null>(() => {
  const change = props.task.pendingChange
  if (change) {
    if (change.kind === 'ops') return 'ops'
    if (change.kind === 'patch') return 'patch'
    return 'req'
  }
  // 生成文档、开始开发、验收、打回都属于 REQ 流程。
  if (props.task.pendingAction) return 'req'
  return null
})

/** 空闲：还没判断出这是新需求、补丁还是小任务，此时不显示任何进度。 */
const idle = computed(() => {
  if (patchRunning.value || opsRunning.value) return false
  if (pendingTrack.value || lastChange.value || hasStartedReq.value) return false
  return props.task.status === 'chatting' || props.task.status === 'inputReady'
})

/** 当前轨道：正在跑的优先，其次待确认的类型，最后停在上一次执行过的那条。 */
const mode = computed<'req' | 'patch' | 'ops'>(() => {
  if (patchRunning.value) return 'patch'
  if (opsRunning.value) return 'ops'
  if (pendingTrack.value) return pendingTrack.value
  return lastChange.value?.track ?? 'req'
})

const isPatch = computed(() => mode.value === 'patch')
const isOps = computed(() => mode.value === 'ops')
const steps = computed(() => (isPatch.value ? patchSteps : isOps.value ? opsSteps : normalSteps))

const currentStep = computed(() => {
  // 变更轨道：待确认停在起点，跑完停在末尾，不再回退到需求轨道。
  const pending = Boolean(props.task.pendingChange)
  if (isPatch.value) {
    if (!patchRunning.value) return pending ? 0 : patchSteps.length
    return props.task.changePhase === 'patchDev' ? 1 : 0
  }
  if (isOps.value) {
    if (!opsRunning.value) return pending ? 0 : opsSteps.length
    return 0
  }
  const status = props.task.status as Status
  if (status === 'accepted' || status === 'delivered') return steps.value.length
  if (status === 'awaitingAcceptance') return 4
  if (status === 'reviewing') return 3
  if (status === 'devRunning' || status === 'devFixing' || status === 'docsReady') return 2
  if (status === 'docsGenerating' || status === 'awaitingDocConfirm') return 1
  return 0
})

const iterationLabel = computed(() => props.task.iterationId ?? '')

/** 从 `2026-10-27 08:48:29` / ISO 里取出 HH:MM。 */
function clockOf(at: string): string {
  const part = at.includes('T') ? at.split('T')[1] : at.split(' ')[1]
  return (part ?? '').slice(0, 5)
}

const actorLabel = computed(() => {
  if (patchRunning.value) {
    if (props.task.changePhase === 'patchDev') return '开发'
    if (props.task.changePhase === 'patchDocs') return 'PM'
  }
  if (opsRunning.value) return 'PM'
  return props.task.actor
})

const tone = computed(() => {
  if (props.task.status === 'paused') return 'paused'
  if (props.task.status === 'accepted' || props.task.status === 'delivered') return 'done'
  if (props.task.busy) return 'busy'
  if (props.task.status === 'awaitingAcceptance' || props.task.status === 'awaitingDocConfirm')
    return 'waiting'
  return 'idle'
})

const toneLabel = computed(() => {
  const map: Record<string, string> = {
    busy: '执行中',
    paused: '已暂停',
    done: '已完成',
    waiting: '等你操作',
    idle: '空闲',
  }
  return map[tone.value] ?? ''
})
</script>

<template>
  <section class="status-bar" :class="tone">
    <div class="status-line">
      <div v-if="!idle" class="mode-track" role="group" aria-label="任务类型">
        <span class="mode-seg" :class="{ on: mode === 'req' }" title="需求迭代：讨论、文档、开发、复审、验收">需求 REQ</span>
        <span class="mode-seg" :class="{ on: mode === 'patch' }" title="交付后的补丁：补文档 → 开发修改 → 回到交付态">补丁 Patch</span>
        <span class="mode-seg" :class="{ on: mode === 'ops' }" title="运维小任务：PM 直接改文档，调度器提交">小任务 Ops</span>
      </div>
      <span v-if="iterationLabel" class="meta">需求 {{ iterationLabel }}</span>
      <span class="meta">打回 {{ task.rejectCount }}/{{ task.maxRejectCount }}</span>
      <span v-if="task.changePhase" class="meta">子阶段 {{ task.changePhase }}</span>
      <span class="spacer"></span>
      <span v-if="tone !== 'done'" class="actor-chip">
        <span class="actor-dot" :class="tone"></span>
        {{ tone === 'busy' ? '接力棒：' : '等待：' }}<strong>{{ actorLabel }}</strong>
      </span>
      <span v-if="lastChange && !patchRunning && !opsRunning" class="meta">
        {{ lastChange.track === 'ops' ? '小任务' : '补丁' }} {{ clockOf(lastChange.at) }} 完成
      </span>
      <span class="status-pill" :class="tone">{{ task.statusLabel }}<template v-if="toneLabel && toneLabel !== task.statusLabel"> · {{ toneLabel }}</template></span>
    </div>

    <p v-if="idle" class="ribbon-idle">
      <span class="ribbon-idle-dot"></span>
      空闲：说说你想做什么，PM 判断是需求 / 补丁 / 小任务后再进入对应轨道。
    </p>
    <ol v-else class="steps">
      <template v-for="(step, index) in steps" :key="step.key">
        <li :class="{ done: index < currentStep, active: index === currentStep }">
          <span class="step-dot">
            <svg v-if="index < currentStep" viewBox="0 0 24 24" class="step-check">
              <path d="M4 12.5l5 5L20 6.5" />
            </svg>
            <template v-else>{{ index + 1 }}</template>
          </span>
          <span class="step-lbl">
            {{ step.label }}
            <em>{{ index === currentStep && task.busy ? '进行中' : step.actor }}</em>
          </span>
        </li>
        <span v-if="index < steps.length - 1" class="step-line" aria-hidden="true"></span>
      </template>
    </ol>

    <p v-if="task.lastError" class="status-error">{{ task.lastError }}</p>
  </section>
</template>
