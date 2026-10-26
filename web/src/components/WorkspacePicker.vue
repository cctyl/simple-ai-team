<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import { api, type BrowseResult, type Workspace } from '../api'

const emit = defineEmits<{
  close: []
  opened: [workspace: Workspace]
}>()

const input = ref('')
const result = ref<BrowseResult | null>(null)
const loading = ref(false)
const submitting = ref(false)
const error = ref('')

async function go(path?: string) {
  loading.value = true
  error.value = ''
  try {
    const next = await api.browse(path)
    result.value = next
    input.value = next.path
  } catch (err) {
    error.value = (err as Error).message
  } finally {
    loading.value = false
  }
}

function enter(entryPath: string) {
  void go(entryPath)
}

async function confirm() {
  if (submitting.value) return
  const path = (input.value || result.value?.path || '').trim()
  if (!path) {
    error.value = '请填写目录路径'
    return
  }
  submitting.value = true
  error.value = ''
  try {
    const workspace = await api.openWorkspace(path)
    emit('opened', workspace)
  } catch (err) {
    error.value = (err as Error).message
  } finally {
    submitting.value = false
  }
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') emit('close')
}

onMounted(() => {
  window.addEventListener('keydown', onKeydown)
  void go('')
})

onUnmounted(() => {
  window.removeEventListener('keydown', onKeydown)
})
</script>

<template>
  <div class="modal-mask" @click.self="emit('close')">
    <div class="modal ws-picker" role="dialog" aria-label="打开一个目录">
      <header class="picker-head">
        <div>
          <h3>打开一个目录</h3>
          <p class="modal-hint">
            该目录下的所有会话都在这里读写代码；调度器数据收在其中的 <code>.ai-team/</code>。
          </p>
        </div>
        <button type="button" class="icon-btn" title="关闭" @click="emit('close')">✕</button>
      </header>

      <div class="picker-path">
        <input
          v-model="input"
          type="text"
          class="modal-input"
          placeholder="D:\projects\my-app"
          spellcheck="false"
          @keydown.enter.prevent="go(input)"
        />
        <button
          type="button"
          class="btn ghost small"
          :disabled="loading || !result?.parent"
          @click="result?.parent && go(result.parent)"
        >
          上级
        </button>
      </div>

      <div v-if="result" class="picker-crumbs">
        <button
          v-for="(crumb, index) in result.breadcrumb"
          :key="crumb.path"
          type="button"
          class="crumb"
          @click="go(crumb.path)"
        >
          {{ crumb.name }}<span v-if="index < result.breadcrumb.length - 1" class="sep">/</span>
        </button>
      </div>

      <div v-if="result?.drives.length" class="picker-drives">
        <button
          v-for="drive in result.drives"
          :key="drive"
          type="button"
          class="drive"
          :class="{ active: result.path.toLowerCase().startsWith(drive.toLowerCase()) }"
          @click="go(drive)"
        >
          {{ drive }}
        </button>
      </div>

      <div class="picker-list">
        <p v-if="loading" class="modal-hint">读取目录中…</p>
        <template v-else>
          <button
            v-for="entry in result?.entries ?? []"
            :key="entry.path"
            type="button"
            class="picker-entry"
            :title="entry.path"
            @click="enter(entry.path)"
          >
            <span class="folder-mark"></span>
            <span class="entry-name">{{ entry.name }}</span>
            <span class="entry-enter">进入</span>
          </button>
          <p v-if="result && !result.entries.length" class="modal-hint">
            这个目录下没有子目录，可以直接打开它。
          </p>
        </template>
      </div>

      <p v-if="result?.hasMeta" class="picker-note">
        该目录下已有 <code>.ai-team/</code>：打开后会接着显示其中的历史会话。
      </p>
      <p v-if="error" class="picker-error">{{ error }}</p>

      <div class="modal-actions">
        <button type="button" class="btn ghost" @click="emit('close')">取消</button>
        <button type="button" class="btn primary" :disabled="submitting" @click="confirm">
          {{ submitting ? '打开中…' : '打开此目录' }}
        </button>
      </div>
    </div>
  </div>
</template>
