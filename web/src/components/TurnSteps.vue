<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'

/**
 * 一轮执行的步骤列表。
 *
 * - 只有轨迹被展开时父组件才会挂载本组件，因此折叠状态下没有任何步骤 DOM。
 * - 步骤超过 50 条时只渲染一个 50 条的滑动窗口：
 *   滚动条控制虚拟高度，滚出窗口的步骤节点会被替换掉。
 * - 点击有详情的步骤把它交给上层用弹窗查看完整命令/输出，列表行保持固定高度，
 *   这样虚拟窗口的高度计算不会被展开的长文本打乱。
 */
interface TurnStep {
  key: string
  time: string
  stamp: string
  text: string
  detail: string | null
  agent: 'pm' | 'dev' | 'test' | 'frame'
  kind: string
  detailLabel?: string
  /** 没带内联详情但后端有完整内容（工具 rawInput/rawOutput、思考正文）：点开按需取。 */
  hasDetail?: boolean
}

const props = defineProps<{
  steps: TurnStep[]
  /** 父级增量解析时递增的版本号：当前轮步骤原地更新也能触发重绘。 */
  version?: number
  running?: boolean
}>()

const emit = defineEmits<{
  open: [step: TurnStep]
}>()

const WINDOW = 50
/** 必须与 CSS `.turn-step-row` 的高度保持一致。 */
const ROW_H = 32

const viewport = ref<HTMLElement | null>(null)
const start = ref(0)

const isVirtual = computed(() => props.steps.length > WINDOW)
const maxStart = computed(() => Math.max(0, props.steps.length - WINDOW))
const windowStart = computed(() => Math.max(0, Math.min(start.value, maxStart.value)))
const visibleSteps = computed(() => {
  // 依赖 version：运行中 tool_call_update 原地改 step.text/detail 时也要刷新当前窗口。
  void props.version
  if (!isVirtual.value) return props.steps
  return props.steps.slice(windowStart.value, windowStart.value + WINDOW)
})
const windowLabel = computed(() => {
  if (!isVirtual.value) return ''
  const from = windowStart.value + 1
  const to = Math.min(windowStart.value + WINDOW, props.steps.length)
  return `${from}–${to} / 共 ${props.steps.length} 步（仅渲染 ${WINDOW} 条）`
})

function syncFromScroll() {
  if (!isVirtual.value) return
  const el = viewport.value
  if (!el) return
  const next = Math.max(0, Math.min(Math.floor(el.scrollTop / ROW_H), maxStart.value))
  if (next !== start.value) start.value = next
}

function onScroll() {
  syncFromScroll()
}

function scrollToBottom() {
  const el = viewport.value
  if (!el) return
  el.scrollTop = Math.max(0, props.steps.length * ROW_H - el.clientHeight)
  syncFromScroll()
}

function atBottom(prevLen = props.steps.length) {
  const el = viewport.value
  if (!el) return true
  return el.scrollTop + el.clientHeight >= prevLen * ROW_H - ROW_H * 2
}

onMounted(() => {
  // 大轨迹展开时默认落在最新一段：长时间执行的轮次用户最常看的是收尾附近的步骤，
  // 往上滚再按 50 条窗口加载更早的内容。
  if (isVirtual.value) {
    void nextTick(() => requestAnimationFrame(scrollToBottom))
  }
})

watch(
  () => [props.steps.length, props.version ?? 0] as const,
  (next, previous) => {
    const nextLen = next[0]
    const prevLen = previous ? previous[0] : nextLen
    if (!props.running || nextLen <= WINDOW || nextLen === prevLen) return
    const follow = prevLen > WINDOW ? atBottom(prevLen) : true
    void nextTick(() => {
      if (follow) scrollToBottom()
      else syncFromScroll()
    })
  },
)

watch(isVirtual, (virtualNow) => {
  if (!virtualNow) {
    start.value = 0
    return
  }
  void nextTick(() => scrollToBottom())
})

/** 有内联详情（事件）或后端有完整内容（工具/思考）：行可点，详情弹层按需取。 */
function stepClickable(step: TurnStep): boolean {
  return Boolean(step.detail) || Boolean(step.hasDetail)
}

function stepIcon(step: TurnStep): string {
  if (step.kind === 'thought') return '思'
  if (step.kind === 'brief') return '则'
  if (step.kind === 'plan') return '计'
  if (step.kind === 'command') return '令'
  if (step.kind === 'notice') return '事'
  if (step.kind === 'tool') {
    if (step.text.startsWith('读取')) return 'R'
    if (step.text.startsWith('写入') || step.text.startsWith('编辑')) return 'W'
    if (step.text.startsWith('执行')) return '⌘'
    return 'T'
  }
  if (step.agent === 'frame') return '事'
  return '·'
}

function stepTone(step: TurnStep): string {
  if (step.kind === 'thought') return 'thought'
  if (step.kind === 'brief' || step.kind === 'command' || step.kind === 'notice') return 'frame'
  if (step.kind === 'plan') return 'plan'
  if (step.kind === 'tool') {
    if (step.text.startsWith('读取')) return 'read'
    if (step.text.startsWith('写入') || step.text.startsWith('编辑')) return 'write'
    if (step.text.startsWith('执行')) return 'exec'
  }
  if (step.agent === 'frame') return 'frame'
  return 'tool'
}
</script>

<template>
  <div v-if="!isVirtual" class="turn-steps-list">
    <button
      v-for="step in visibleSteps"
      :key="step.key"
      type="button"
      class="turn-step-row"
      :class="[stepTone(step), { clickable: stepClickable(step) }]"
      :title="step.stamp ? `开始时间：${step.stamp}${stepClickable(step) ? ' · 点击查看详情' : ''}` : step.text"
      :disabled="!stepClickable(step)"
      @click="stepClickable(step) && emit('open', step)"
    >
      <span class="turn-step-icon" aria-hidden="true">{{ stepIcon(step) }}</span>
      <span class="turn-step-text">{{ step.text }}</span>
      <span class="turn-step-time">{{ step.time }}</span>
    </button>
  </div>

  <div v-else class="turn-steps-virtual-wrap">
    <div
      ref="viewport"
      class="turn-steps-viewport"
      @scroll.passive="onScroll"
    >
      <div
        class="turn-steps-spacer"
        :style="{ height: `${steps.length * ROW_H}px` }"
      >
        <div
          class="turn-steps-window"
          :style="{ transform: `translateY(${windowStart * ROW_H}px)` }"
        >
          <button
            v-for="step in visibleSteps"
            :key="step.key"
            v-memo="[step.text, step.detail, step.detailLabel, step.time, step.kind, step.hasDetail]"
            type="button"
            class="turn-step-row"
            :class="[stepTone(step), { clickable: stepClickable(step) }]"
            :title="step.stamp ? `开始时间：${step.stamp}${stepClickable(step) ? ' · 点击查看详情' : ''}` : step.text"
            :disabled="!stepClickable(step)"
            @click="stepClickable(step) && emit('open', step)"
          >
            <span class="turn-step-icon" aria-hidden="true">{{ stepIcon(step) }}</span>
            <span class="turn-step-text">{{ step.text }}</span>
            <span class="turn-step-time">{{ step.time }}</span>
          </button>
        </div>
      </div>
    </div>
    <div class="turn-steps-window-note">{{ windowLabel }}</div>
  </div>
</template>
