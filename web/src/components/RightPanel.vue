<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ActivityEvent, FileEntry } from '../api'

const props = defineProps<{
  tab: 'activity' | 'files'
  events: ActivityEvent[]
  files: FileEntry[]
  selectedPath: string | null
  content: string
  truncated: boolean
  loadingFile: boolean
}>()

const emit = defineEmits<{
  tab: [value: 'activity' | 'files']
  openFile: [path: string]
}>()

const listRef = ref<HTMLElement | null>(null)

watch(
  () => props.events.length,
  () => {
    nextTick(() => {
      const el = listRef.value
      if (el) el.scrollTop = el.scrollHeight
    })
  },
)

const groups = computed(() => {
  const map = new Map<string, FileEntry[]>()
  for (const file of props.files) {
    const head = file.path.includes('/') ? file.path.split('/')[0] : '根目录'
    const bucket = map.get(head) ?? []
    bucket.push(file)
    map.set(head, bucket)
  }
  return Array.from(map.entries())
})

function size(value: number): string {
  if (value < 1024) return `${value} B`
  return `${(value / 1024).toFixed(1)} KB`
}
</script>

<template>
  <aside class="right-panel">
    <header class="panel-tabs">
      <button
        type="button"
        :class="{ active: tab === 'activity' }"
        @click="emit('tab', 'activity')"
      >
        动态 <span class="count">{{ events.length }}</span>
      </button>
      <button type="button" :class="{ active: tab === 'files' }" @click="emit('tab', 'files')">
        文件 <span class="count">{{ files.length }}</span>
      </button>
    </header>

    <section v-show="tab === 'activity'" class="panel-body">
      <div ref="listRef" class="activity">
        <p v-if="!events.length" class="empty">
          选择任务后，PM 和开发的每一步动作都会实时出现在这里。
        </p>
        <article v-for="(event, index) in events" :key="index" class="event" :class="event.kind">
          <span class="event-time">{{ event.at }}</span>
          <span class="event-kind">
            {{ event.kind === 'action' ? event.agent || '动作' : event.kind }}
          </span>
          <p class="event-text">{{ event.text }}</p>
        </article>
      </div>
    </section>

    <section v-show="tab === 'files'" class="panel-body files">
      <div class="file-list">
        <div v-for="[group, items] in groups" :key="group" class="file-group">
          <p class="group-name">{{ group }}</p>
          <button
            v-for="file in items"
            :key="file.path"
            type="button"
            class="file-item"
            :class="{ active: file.path === selectedPath }"
            :title="file.path"
            @click="emit('openFile', file.path)"
          >
            <span class="file-path">{{ file.path }}</span>
            <span class="file-size">{{ size(file.size) }}</span>
          </button>
        </div>
        <p v-if="!files.length" class="empty">这个任务还没有文件。</p>
      </div>

      <div class="preview">
        <header>
          <span>{{ selectedPath || '选择一个文件预览' }}</span>
          <span v-if="truncated" class="truncated">已截断</span>
        </header>
        <pre v-if="loadingFile">加载中…</pre>
        <pre v-else-if="selectedPath">{{ content }}</pre>
        <p v-else class="empty">点上面的文件名预览内容。</p>
      </div>
    </section>
  </aside>
</template>
