import type { SessionConfigOption, SessionModeOption } from './api'

const THINKING_IDS = new Set([
  'thought_level',
  'thinking',
  'thinking_level',
  'reasoning_effort',
  'reasoning',
])
const THINKING_CATEGORIES = new Set(['thought_level', 'thinking', 'reasoning'])
const THINKING_LEVEL_IDS = new Set(['off', 'minimal', 'low', 'medium', 'high', 'max'])

export const THINKING_LABELS: Record<string, string> = {
  off: '关闭',
  minimal: '极简',
  low: '低',
  medium: '中',
  high: '高',
  max: '最高',
}

/** 判断某个 ACP config option 是不是思考等级（pi-acp 用 thought_level）。 */
export function isThinkingConfigOption(
  option: Pick<SessionConfigOption, 'id' | 'category' | 'name'>,
): boolean {
  const id = (option.id ?? '').toLowerCase()
  const category = (option.category ?? '').toLowerCase()
  const name = (option.name ?? '').toLowerCase()
  return (
    THINKING_IDS.has(id) ||
    THINKING_CATEGORIES.has(category) ||
    name.includes('thinking') ||
    name.includes('reasoning') ||
    name.includes('思考')
  )
}

/** 有些 agent 只通过 modes 暴露思考等级；此时不再叠加一个配置下拉。 */
export function isThinkingModeList(modes: SessionModeOption[]): boolean {
  if (!modes.length) return false
  return modes.every((mode) => {
    const id = (mode.id ?? '').toLowerCase()
    const name = (mode.name ?? '').toLowerCase()
    return (
      THINKING_LEVEL_IDS.has(id) ||
      name.includes('thinking') ||
      name.includes('reasoning') ||
      name.includes('思考')
    )
  })
}

export function thinkingChoiceLabel(value: string, name?: string): string {
  const key = value.toLowerCase()
  if (THINKING_LABELS[key]) return THINKING_LABELS[key]
  if (name) return name.replace(/^Thinking\s*[:：]\s*/i, '').replace(/^思考\s*[:：]\s*/, '')
  return value
}

export function findThinkingOption(
  configOptions: SessionConfigOption[] | undefined,
): SessionConfigOption | null {
  return (
    (configOptions ?? []).find(
      (option) => isThinkingConfigOption(option) && (option.options?.length ?? 0) > 0,
    ) ?? null
  )
}
