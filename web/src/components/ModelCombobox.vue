<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import type { ModelInfo } from '../api'

// 可下拉、可手输的模型选择框。
// 不用原生 <datalist>：它会把候选项过滤成与输入框文字匹配的一条，
// 已填模型的场景下等于没有下拉。这里点开始终显示完整列表，仅在键入时过滤。
const props = defineProps<{
  modelValue: string
  options: ModelInfo[]
  placeholder?: string
  /** 正在从 CLI 获取模型列表（刷新按钮转圈、禁用）。 */
  loading?: boolean
}>()

const emit = defineEmits<{
  'update:modelValue': [value: string]
  /** 用户点击刷新按钮，由父组件决定拉取哪个 Agent 的列表。 */
  refresh: []
}>()

const rootEl = ref<HTMLDivElement | null>(null)
const open = ref(false)
// 展开时为空 = 显示全部；键入后跟随输入内容做包含匹配。
const filter = ref('')
// 下拉通过 Teleport 挂到 body、用 fixed 定位跟随输入框，
// 避免被弹窗的 overflow 裁剪（弹窗底部下拉被截断的问题）。
const listStyle = ref<Record<string, string>>({})

const filtered = computed(() => {
  const q = filter.value.trim().toLowerCase()
  if (!q) return props.options
  return props.options.filter((o) => o.id.toLowerCase().includes(q))
})

function positionList() {
  const input = rootEl.value?.querySelector('input')
  if (!input) return
  const rect = input.getBoundingClientRect()
  // 估算列表高度（每项约 30px，上限 240px），下方放不下就向上翻。
  const estHeight = Math.min(filtered.value.length * 30 + 10, 240)
  const spaceBelow = window.innerHeight - rect.bottom
  const openUp = spaceBelow < estHeight + 8 && rect.top > spaceBelow
  // 靠右时往左收，避免超出视口。
  const left = Math.max(8, Math.min(rect.left, window.innerWidth - 396))
  const maxHeight = Math.min(240, (openUp ? rect.top : spaceBelow) - 8)
  listStyle.value = {
    left: `${left}px`,
    minWidth: `${Math.round(rect.width)}px`,
    maxHeight: `${Math.max(maxHeight, 120)}px`,
    ...(openUp
      ? { bottom: `${Math.round(window.innerHeight - rect.top + 4)}px` }
      : { top: `${Math.round(rect.bottom + 4)}px` }),
  }
}

function openList() {
  filter.value = ''
  positionList()
  open.value = true
}

function toggle() {
  if (open.value) {
    open.value = false
  } else {
    openList()
  }
}

function onInput(event: Event) {
  const value = (event.target as HTMLInputElement).value
  emit('update:modelValue', value)
  filter.value = value
  positionList()
  open.value = true
}

function select(option: ModelInfo) {
  emit('update:modelValue', option.id)
  open.value = false
}

function onDocClick(event: MouseEvent) {
  if (rootEl.value && !rootEl.value.contains(event.target as Node)) {
    open.value = false
  }
}

function onReposition() {
  if (open.value) positionList()
}

onMounted(() => {
  document.addEventListener('mousedown', onDocClick)
  window.addEventListener('resize', onReposition)
  // capture 捕获弹窗内部滚动，让下拉始终贴住输入框。
  window.addEventListener('scroll', onReposition, true)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onDocClick)
  window.removeEventListener('resize', onReposition)
  window.removeEventListener('scroll', onReposition, true)
})
</script>

<template>
  <div ref="rootEl" class="model-combo">
    <input
      type="text"
      :value="modelValue"
      :placeholder="placeholder"
      spellcheck="false"
      autocomplete="off"
      @focus="openList"
      @click="openList"
      @input="onInput"
      @keydown.escape="open = false"
    />
    <button
      type="button"
      class="combo-refresh"
      tabindex="-1"
      :disabled="loading"
      :title="loading ? '正在获取模型列表…' : '刷新该 Agent 的可用模型列表'"
      :aria-label="'刷新模型列表'"
      @mousedown.prevent
      @click.stop="emit('refresh')"
    >
      <span :class="{ spinning: loading }">↻</span>
    </button>
    <button
      type="button"
      class="combo-arrow"
      tabindex="-1"
      aria-label="展开模型列表"
      @mousedown.prevent
      @click="toggle"
    >
      ▾
    </button>
    <Teleport to="body">
      <ul v-if="open" class="combo-list" role="listbox" :style="listStyle">
        <li v-if="filtered.length === 0" class="combo-empty">无匹配模型，可直接使用输入的标识</li>
        <li
          v-for="option in filtered"
          :key="option.id"
          class="combo-item"
          role="option"
          :title="option.id"
          @mousedown.prevent="select(option)"
        >
          <span class="combo-id">{{ option.id }}</span>
          <span v-if="option.context" class="combo-meta">{{ option.context }}</span>
        </li>
      </ul>
    </Teleport>
  </div>
</template>

<style scoped>
.model-combo {
  position: relative;
  display: flex;
  align-items: center;
  width: 100%;
}

.model-combo input {
  width: 100%;
  padding: 7px 52px 7px 10px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--card);
  font-size: 13px;
  transition: border-color 0.15s ease, box-shadow 0.15s ease;
}

.model-combo input:focus {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px rgba(3, 105, 161, 0.12);
  outline: none;
}

.combo-arrow {
  position: absolute;
  right: 4px;
  width: 22px;
  height: 22px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--muted-fg);
  font-size: 11px;
  line-height: 1;
  cursor: pointer;
}

.combo-arrow:hover {
  background: #f1f5f9;
  color: var(--fg);
}

.combo-refresh {
  position: absolute;
  right: 26px;
  width: 22px;
  height: 22px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--muted-fg);
  font-size: 13px;
  line-height: 1;
  cursor: pointer;
}

.combo-refresh:hover:not(:disabled) {
  background: #f1f5f9;
  color: var(--fg);
}

.combo-refresh:disabled {
  cursor: default;
  opacity: 0.6;
}

.combo-refresh .spinning {
  display: inline-block;
  animation: combo-spin 0.9s linear infinite;
}

@keyframes combo-spin {
  to {
    transform: rotate(360deg);
  }
}

.combo-list {
  /* fixed + Teleport 到 body：不受弹窗 overflow 裁剪，坐标由脚本按输入框位置计算 */
  position: fixed;
  z-index: 1000;
  overflow-y: auto;
  width: max-content;
  max-width: 380px;
  margin: 0;
  padding: 4px;
  list-style: none;
  background: var(--card);
  border: 1px solid var(--border);
  border-radius: 8px;
  box-shadow: 0 10px 28px rgba(15, 23, 42, 0.18);
  animation: combo-in 0.12s ease;
}

@keyframes combo-in {
  from {
    opacity: 0;
    transform: translateY(-4px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

.combo-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 6px;
  font-size: 12.5px;
  cursor: pointer;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.combo-item:hover {
  background: var(--accent-soft);
}

.combo-id {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}

.combo-meta {
  flex: none;
  margin-left: auto;
  padding: 1px 6px;
  border-radius: 999px;
  background: #f1f5f9;
  color: var(--muted-fg);
  font-size: 10.5px;
}

.combo-empty {
  padding: 8px;
  color: var(--muted-fg);
  font-size: 12px;
  text-align: center;
}
</style>
