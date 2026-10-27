<script setup lang="ts">
import { computed } from 'vue'

/**
 * 16px 文件图标，仿 IntelliJ IDEA 的风格：
 * 灰白纸张轮廓 + 类型色的字母/符号标记，目录用蓝灰色文件夹。
 * 全部内联 SVG，不引第三方图标包（IDEA 官方图标有版权，不能直接打包）。
 */
const props = defineProps<{
  path: string
  folder?: boolean
}>()

interface Kind {
  /** 图标上的短标记。 */
  mark: string
  /** 标记颜色。 */
  color: string
  /** 图片类用图形而不是字母。 */
  glyph?: 'image' | 'lock'
}

const kind = computed<Kind>(() => {
  if (props.folder) return { mark: '', color: '#7d95b3' }
  const name = props.path.split('/').pop() ?? props.path
  const lower = name.toLowerCase()
  const ext = lower.includes('.') ? lower.split('.').pop() ?? '' : ''

  switch (ext) {
    case 'md':
    case 'markdown':
      return { mark: 'M', color: '#7c5cff' }
    case 'html':
    case 'htm':
      return { mark: '<>', color: '#e07b39' }
    case 'css':
    case 'scss':
    case 'less':
      return { mark: '#', color: '#3d7fd1' }
    case 'js':
    case 'mjs':
    case 'cjs':
      return { mark: 'JS', color: '#c9a227' }
    case 'ts':
    case 'tsx':
      return { mark: 'TS', color: '#2f74c0' }
    case 'jsx':
      return { mark: 'JX', color: '#3fa6c9' }
    case 'json':
    case 'jsonc':
      return { mark: '{}', color: '#c9a227' }
    case 'yml':
    case 'yaml':
    case 'toml':
    case 'ini':
    case 'conf':
    case 'env':
      return { mark: '{}', color: '#8a8f98' }
    case 'py':
      return { mark: 'Py', color: '#3d7fd1' }
    case 'rs':
      return { mark: 'R', color: '#d0743c' }
    case 'go':
      return { mark: 'GO', color: '#3fa6c9' }
    case 'java':
      return { mark: 'J', color: '#d9534f' }
    case 'kt':
      return { mark: 'K', color: '#8f5bd6' }
    case 'c':
    case 'h':
    case 'cpp':
    case 'hpp':
      return { mark: 'C', color: '#5c7cfa' }
    case 'sh':
    case 'bash':
    case 'zsh':
    case 'bat':
    case 'ps1':
      return { mark: '>_', color: '#4a9d6b' }
    case 'lock':
      return { mark: '', color: '#8a8f98', glyph: 'lock' }
    case 'png':
    case 'jpg':
    case 'jpeg':
    case 'gif':
    case 'webp':
    case 'bmp':
    case 'ico':
    case 'avif':
    case 'svg':
      return { mark: '', color: '#4a9d6b', glyph: 'image' }
    case 'pdf':
      return { mark: 'P', color: '#d9534f' }
    case 'txt':
    case 'log':
      return { mark: '≡', color: '#8a8f98' }
    default:
      return { mark: '', color: '#9aa4b2' }
  }
})
</script>

<template>
  <svg class="file-icon" viewBox="0 0 16 16" aria-hidden="true">
    <template v-if="folder">
      <path
        d="M1.5 4.2c0-.4.3-.7.7-.7h3.4l1.3 1.4h7.6c.4 0 .7.3.7.7v6.7c0 .4-.3.7-.7.7H2.2a.7.7 0 0 1-.7-.7z"
        fill="#9db7d4"
        stroke="#7d95b3"
        stroke-width="0.8"
      />
    </template>
    <template v-else>
      <path
        d="M4 1.5h4.6l3.4 3.4v9.1c0 .3-.2.5-.5.5H4.5a.5.5 0 0 1-.5-.5V2a.5.5 0 0 1 .5-.5z"
        fill="#ffffff"
        stroke="#aab4c2"
        stroke-width="0.9"
      />
      <path d="M8.6 1.5l3.4 3.4H8.6z" fill="#dfe5ed" stroke="#aab4c2" stroke-width="0.8" />
      <g v-if="kind.glyph === 'image'">
        <rect
          x="5.2"
          y="7.2"
          width="5.6"
          height="4.6"
          rx="0.7"
          fill="none"
          :stroke="kind.color"
          stroke-width="1"
        />
        <path d="M5.6 11.2l1.7-1.9 1.2 1.2 1-0.9 1.1 1.6z" :fill="kind.color" />
        <circle cx="6.6" cy="8.4" r="0.55" :fill="kind.color" />
      </g>
      <g v-else-if="kind.glyph === 'lock'">
        <rect x="5.4" y="7.8" width="5.2" height="4" rx="0.8" :fill="kind.color" />
        <path
          d="M6.6 7.8V6.9a1.4 1.4 0 0 1 2.8 0v0.9"
          fill="none"
          :stroke="kind.color"
          stroke-width="1"
        />
      </g>
      <text
        v-else-if="kind.mark"
        x="8"
        y="11.6"
        text-anchor="middle"
        :fill="kind.color"
        font-family="var(--mono)"
        font-size="4.6"
        font-weight="700"
      >
        {{ kind.mark }}
      </text>
    </template>
  </svg>
</template>

<style scoped>
.file-icon {
  flex: none;
  width: 14px;
  height: 14px;
}
</style>
