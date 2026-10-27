<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'

interface DiffLine {
  op: 'add' | 'del' | 'ctx'
  text: string
}

const props = defineProps<{
  path: string
  lines: DiffLine[]
  truncated: boolean
  loading: boolean
}>()

const emit = defineEmits<{ close: [] }>()

const changesOnly = ref(false)

const stats = computed(() => {
  let add = 0
  let del = 0
  for (const line of props.lines) {
    if (line.op === 'add') add += 1
    else if (line.op === 'del') del += 1
  }
  return { add, del }
})

interface DisplayLine extends DiffLine {
  /** 折叠上下文时插入的省略提示行。 */
  gap?: boolean
}

/** 折叠上下文时，保留改动行并把相邻上下文合并成一条省略提示。 */
const visibleLines = computed<DisplayLine[]>(() => {
  if (!changesOnly.value) return props.lines
  const kept: DisplayLine[] = []
  let skipped = 0
  for (const line of props.lines) {
    if (line.op === 'ctx') {
      skipped += 1
      continue
    }
    if (skipped > 0) {
      kept.push({ op: 'ctx', text: `… ${skipped} 行未改动的上下文已折叠 …`, gap: true })
      skipped = 0
    }
    kept.push(line)
  }
  if (skipped > 0) {
    kept.push({ op: 'ctx', text: `… ${skipped} 行未改动的上下文已折叠 …`, gap: true })
  }
  return kept
})

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') emit('close')
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onUnmounted(() => window.removeEventListener('keydown', onKeydown))
</script>

<template>
  <div class="file-modal-mask" @click.self="emit('close')">
    <section class="file-modal" role="dialog" aria-modal="true" aria-label="文件改动">
      <header class="file-modal-head">
        <div class="file-modal-title">
          <span class="file-modal-kicker">文件改动 · git diff</span>
          <h3>{{ path }}</h3>
        </div>
        <div class="file-modal-actions">
          <span v-if="!loading" class="diff-stat">
            <em class="add">+{{ stats.add }}</em>
            <em class="del">-{{ stats.del }}</em>
          </span>
          <button
            v-if="!loading && lines.length"
            type="button"
            class="btn ghost small"
            @click="changesOnly = !changesOnly"
          >
            {{ changesOnly ? '显示全部' : '只看改动' }}
          </button>
          <button type="button" class="btn ghost small" @click="emit('close')">关闭</button>
        </div>
      </header>

      <p v-if="truncated" class="file-modal-hint">改动较大，当前只显示前面一部分。</p>

      <div class="file-modal-body diff-modal-body">
        <p v-if="loading" class="empty">加载中…</p>
        <pre v-else class="diff-canvas"><span
          v-for="(line, index) in visibleLines"
          :key="index"
          class="diff-line"
          :class="[line.op, { gap: line.gap }]"
        >{{ line.text }}</span></pre>
      </div>
    </section>
  </div>
</template>
