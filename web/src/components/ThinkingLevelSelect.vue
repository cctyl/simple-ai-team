<script setup lang="ts">
import { computed } from 'vue'
import type { RoleSessionSnapshot, SessionModeOption } from '../api'
import {
  findThinkingOption,
  isThinkingModeList,
  thinkingChoiceLabel,
} from '../roleThinking'

const props = defineProps<{
  snapshot?: RoleSessionSnapshot | null
  disabled?: boolean
}>()

const emit = defineEmits<{
  change: [patch: { configId?: string; value?: unknown; modeId?: string }]
}>()

const option = computed(() => findThinkingOption(props.snapshot?.configOptions))

const modes = computed<SessionModeOption[]>(() => {
  if (option.value) return []
  const list = props.snapshot?.modes ?? []
  return isThinkingModeList(list) ? list : []
})

const hasControl = computed(() => Boolean(option.value || modes.value.length))

const choices = computed(() => {
  if (option.value?.options?.length) {
    return option.value.options.map((choice) => ({
      value: choice.value,
      label: thinkingChoiceLabel(choice.value, choice.name),
    }))
  }
  return modes.value.map((mode) => ({
    value: mode.id,
    label: thinkingChoiceLabel(mode.id, mode.name),
  }))
})

const current = computed(() => {
  if (option.value) return String(option.value.currentValue ?? '')
  return props.snapshot?.currentMode ?? ''
})

const currentLabel = computed(() => {
  const matched = choices.value.find((choice) => choice.value === current.value)
  return matched?.label ?? current.value ?? ''
})

function onChange(event: Event) {
  const value = (event.target as HTMLSelectElement).value
  if (option.value) {
    emit('change', { configId: option.value.id, value })
  } else {
    emit('change', { modeId: value })
  }
}
</script>

<template>
  <label
    v-if="hasControl"
    class="thinking-select"
    :title="`思考等级：${currentLabel || '默认'}（切换后当前会话与后续新会话都会沿用）`"
  >
    <span class="thinking-glyph" aria-hidden="true">✦</span>
    <span class="thinking-label">思考</span>
    <select
      class="thinking-select-input"
      :value="current"
      :disabled="disabled"
      aria-label="思考等级"
      @change="onChange"
    >
      <option v-for="choice in choices" :key="choice.value" :value="choice.value">
        {{ choice.label }}
      </option>
    </select>
  </label>
</template>
