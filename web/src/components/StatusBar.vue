<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { Task } from '../api'

const props = defineProps<{ task: Task }>()

// 「在跑」包括 PM 在后台回复聊天：那时没有 job、status 也还是讨论态，但它确实在干活。
const running = computed(
  () => Boolean(props.task.job) || props.task.busy || Boolean(props.task.chatRunning),
)

const tone = computed(() => {
  // 交付过的会话也能再聊一轮 / 再派一次开发，那时它并不「完成」，先看在不在跑。
  if (running.value) return 'busy'
  if (props.task.status === 'delivered') return 'done'
  return 'idle'
})

/** 把秒数写成「x 分 y 秒」/「y 秒」。 */
function humanDuration(seconds: number): string {
  const total = Math.max(0, Math.round(seconds))
  if (total < 60) return `${total} 秒`
  const minutes = Math.floor(total / 60)
  const rest = total % 60
  return rest === 0 ? `${minutes} 分钟` : `${minutes} 分 ${rest} 秒`
}

const text = computed(() => {
  const task = props.task
  // 先看在不在干活：交付过的会话照样能再聊一轮、再派一次开发。
  const job = task.job
  if (job) {
    if (job.agent === 'test') return `测试执行中 · 已 ${humanDuration(job.elapsedSec)}`
    return `${job.label} · 已 ${humanDuration(job.elapsedSec)}`
  }
  // 聊天回复不登记 job、也不改状态，只看 status 会得出「空闲」，PM 明明在干活。
  if (task.chatRunning) return 'PM 正在回复你的消息…'
  if (task.busy) {
    return `${task.statusLabel} · ${task.actor}`
  }
  if (task.status === 'delivered') {
    return `已交付 · 打回 ${task.rejectCount} 次`
  }
  // 文档已生成但还没开发：明确告诉用户现在该做什么。
  if (task.artifacts.requirementDoc) {
    return '空闲 · 文档已就绪，确认后说「开始开发」'
  }
  return '空闲：直接说你想做什么，PM 判断需要改代码时会交给开发'
})

// 提示只在真能中断时才出现：PM 回复聊天时聊天框旁边的停止键是可用的，长任务同理。
const hint = computed(() => {
  if (props.task.job || props.task.chatRunning)
    return '在聊天里说「停一下」或点停止按钮可以中断'
  return ''
})

// 状态条一行放不下长错误（429 响应原文动辄上千字）：点开弹窗看全文，也能复制。
const detailOpen = ref(false)
const copied = ref(false)
let copyTimer: number | undefined

function openDetail() {
  copied.value = false
  detailOpen.value = true
}

async function copyError() {
  const text = props.task.lastError ?? ''
  if (!text) return
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text)
    } else {
      throw new Error('clipboard unavailable')
    }
  } catch {
    // 局域网 http 下不是安全上下文拿不到 clipboard API：退回临时 textarea 复制。
    const area = document.createElement('textarea')
    area.value = text
    area.style.position = 'fixed'
    area.style.opacity = '0'
    document.body.appendChild(area)
    area.select()
    try {
      document.execCommand('copy')
    } catch {
      /* 复制失败不影响查看详情 */
    }
    document.body.removeChild(area)
  }
  copied.value = true
  window.clearTimeout(copyTimer)
  copyTimer = window.setTimeout(() => {
    copied.value = false
  }, 1600)
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && detailOpen.value) detailOpen.value = false
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.clearTimeout(copyTimer)
})

// 换了会话（或错误已清除）就收起弹窗，避免详情停留在上一份错误上。
watch(
  () => [props.task.id, props.task.lastError] as const,
  () => {
    detailOpen.value = false
  },
)
</script>

<template>
  <div class="status-line" :class="tone">
    <span class="status-dot"></span>
    <span class="status-text">{{ text }}</span>
    <span v-if="hint" class="status-hint">{{ hint }}</span>
    <button
      v-if="task.lastError"
      type="button"
      class="status-error"
      :title="`${task.lastError}\n（点击查看完整详情）`"
      @click="openDetail"
    >
      <span class="status-error-text">{{ task.lastError }}</span>
      <span class="status-error-more">详情</span>
    </button>
  </div>
  <Teleport to="body">
    <div v-if="detailOpen && task.lastError" class="modal-mask" @click.self="detailOpen = false">
      <div class="modal error-modal" role="dialog" aria-modal="true" aria-label="错误详情">
        <h3>执行出错</h3>
        <p class="modal-hint">任务已停下，处理完下面的问题后在聊天里重新派发即可。</p>
        <pre class="error-detail">{{ task.lastError }}</pre>
        <div class="modal-actions">
          <button type="button" class="btn ghost" @click="copyError">
            {{ copied ? '已复制' : '复制' }}
          </button>
          <button type="button" class="btn primary" @click="detailOpen = false">关闭</button>
        </div>
      </div>
    </div>
  </Teleport>
</template>
