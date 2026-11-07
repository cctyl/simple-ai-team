<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { api } from '../api'
import { isHtmlPath, isMarkdownPath, projectFileUrl } from '../fileUrl'
import { renderMarkdown } from '../markdown'

interface DiffLine {
  op: 'add' | 'del' | 'ctx'
  text: string
}

const props = defineProps<{
  path: string
  lines: DiffLine[]
  truncated: boolean
  loading: boolean
  /** 当前会话 ID：预览 Markdown 时按会话读项目目录里的全文。 */
  taskId: string
  /** 项目目录：HTML 预览用它拼出 `/api/file/...` 地址。 */
  projectRoot?: string | null
}>()

const emit = defineEmits<{ close: [] }>()

const changesOnly = ref(false)
/** 当前是否显示「渲染后的全文」而不是 diff。 */
const showRendered = ref(false)
const renderedContent = ref<string | null>(null)
const renderedTruncated = ref(false)
const rendering = ref(false)

const isMarkdown = computed(() => isMarkdownPath(props.path))
const isHtml = computed(() => isHtmlPath(props.path))
const canPreview = computed(() => !props.loading && (isMarkdown.value || isHtml.value))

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

/** 预览：HTML 交给浏览器新窗口渲染，Markdown 在弹窗里显示渲染后的文档。 */
async function preview() {
  if (isHtml.value) {
    const url = projectFileUrl(props.projectRoot, props.path)
    window.open(url, '_blank', 'noopener')
    return
  }
  if (showRendered.value) {
    showRendered.value = false
    return
  }
  showRendered.value = true
  if (renderedContent.value !== null) return
  rendering.value = true
  try {
    const result = await api.codeFile(props.taskId, props.path)
    renderedContent.value = result.content
    renderedTruncated.value = result.truncated
  } catch (error) {
    renderedContent.value = `读取失败：${(error as Error).message}`
    renderedTruncated.value = false
  } finally {
    rendering.value = false
  }
}

const previewLabel = computed(() => {
  if (isHtml.value) return '预览'
  return showRendered.value ? '查看改动' : '预览'
})

const previewTitle = computed(() =>
  isHtml.value ? '在新窗口打开渲染后的 HTML' : '显示渲染后的文档',
)

// 弹窗常驻、只换文件：切到别的文件时回到 diff 视图，全文缓存按文件读。
watch(
  () => props.path,
  () => {
    showRendered.value = false
    renderedContent.value = null
    renderedTruncated.value = false
    rendering.value = false
  },
)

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
            v-if="canPreview"
            type="button"
            class="btn ghost small"
            :title="previewTitle"
            @click="preview"
          >
            {{ previewLabel }}
          </button>
          <button
            v-if="!loading && lines.length && !showRendered"
            type="button"
            class="btn ghost small"
            @click="changesOnly = !changesOnly"
          >
            {{ changesOnly ? '显示全部' : '只看改动' }}
          </button>
          <button type="button" class="btn ghost small" @click="emit('close')">关闭</button>
        </div>
      </header>

      <p v-if="showRendered ? renderedTruncated : truncated" class="file-modal-hint">
        {{ showRendered ? '文件较大，预览只显示前面一部分。' : '改动较大，当前只显示前面一部分。' }}
      </p>

      <div class="file-modal-body diff-modal-body">
        <p v-if="loading" class="empty">加载中…</p>
        <template v-else-if="showRendered">
          <p v-if="rendering" class="empty">加载中…</p>
          <div
            v-else
            class="markdown file-markdown"
            v-html="renderMarkdown(renderedContent ?? '')"
          ></div>
        </template>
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
