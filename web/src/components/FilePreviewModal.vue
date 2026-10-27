<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { renderMarkdown } from '../markdown'

const props = defineProps<{
  path: string
  content: string
  /** 非空时按图片预览渲染。 */
  imageUrl?: string | null
  truncated: boolean
  loading: boolean
}>()

const emit = defineEmits<{ close: [] }>()
const raw = ref(false)

const isMarkdown = computed(() => /\.(md|markdown)$/i.test(props.path))
const rendered = computed(() => renderMarkdown(props.content))

watch(
  () => props.path,
  () => {
    raw.value = false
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
    <section class="file-modal" role="dialog" aria-modal="true" aria-label="文件预览">
      <header class="file-modal-head">
        <div class="file-modal-title">
          <span class="file-modal-kicker">{{ imageUrl ? '图片预览' : '文件预览' }}</span>
          <h3>{{ path }}</h3>
        </div>
        <div class="file-modal-actions">
          <a v-if="imageUrl" class="btn ghost small" :href="imageUrl" target="_blank" rel="noreferrer">
            新窗口打开
          </a>
          <button
            v-if="isMarkdown && !loading && content && !imageUrl"
            type="button"
            class="btn ghost small"
            @click="raw = !raw"
          >
            {{ raw ? '渲染 Markdown' : '查看源码' }}
          </button>
          <button type="button" class="btn ghost small" @click="emit('close')">关闭</button>
        </div>
      </header>

      <p v-if="truncated" class="file-modal-hint">文件较大，当前只显示前面一部分。</p>

      <div class="file-modal-body" :class="{ 'image-body': imageUrl }">
        <p v-if="loading" class="empty">加载中…</p>
        <img v-else-if="imageUrl" class="image-preview" :src="imageUrl" :alt="path" />
        <div
          v-else-if="isMarkdown && !raw"
          class="markdown file-markdown"
          v-html="rendered"
        ></div>
        <pre v-else>{{ content }}</pre>
      </div>
    </section>
  </div>
</template>
