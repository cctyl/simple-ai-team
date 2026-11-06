<script setup lang="ts">
import { computed, ref } from 'vue'
import FileIcon from './FileIcon.vue'

/**
 * 文件列表 → 目录树。
 * 后端给的是「相对路径的扁平数组」，这里按 `/` 拆成层级：
 * 目录默认全部折叠、点开才加载下一层，文件名只显示最后一段，完整路径放 title。
 */
interface TreeEntry {
  path: string
  size: number
  binary?: boolean
  image?: boolean
}

interface TreeNode {
  /** 路径最后一段，列表里显示的就是它。 */
  name: string
  /** 相对路径（目录也带完整相对路径）。 */
  path: string
  dir: boolean
  size: number
  binary: boolean
  image: boolean
  /** 目录的子节点；文件为空数组。 */
  children: TreeNode[]
}

const props = defineProps<{
  entries: TreeEntry[]
  /** 当前正在预览的文件，用于高亮。 */
  activePath?: string | null
}>()

const emit = defineEmits<{
  open: [path: string]
}>()

function makeDir(name: string, path: string): TreeNode {
  return { name, path, dir: true, size: 0, binary: false, image: false, children: [] }
}

function sortChildren(node: TreeNode) {
  node.children.sort((a, b) => {
    if (a.dir !== b.dir) return a.dir ? -1 : 1
    return a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })
  })
  for (const child of node.children) {
    if (child.dir) sortChildren(child)
  }
}

const tree = computed<TreeNode>(() => {
  const root = makeDir('', '')
  for (const entry of props.entries) {
    const parts = entry.path.split('/').filter(Boolean)
    if (!parts.length) continue
    let cursor = root
    parts.forEach((part, index) => {
      const path = parts.slice(0, index + 1).join('/')
      if (index === parts.length - 1) {
        cursor.children.push({
          name: part,
          path,
          dir: false,
          size: entry.size,
          binary: Boolean(entry.binary),
          image: Boolean(entry.image),
          children: [],
        })
        return
      }
      let next = cursor.children.find((node) => node.dir && node.name === part)
      if (!next) {
        next = makeDir(part, path)
        cursor.children.push(next)
      }
      cursor = next
    })
  }
  sortChildren(root)
  return root
})

/** 默认全部折叠，这里只记录用户手动展开过的目录，刷新列表不会丢。 */
const opened = ref(new Set<string>())

function isOpen(node: TreeNode): boolean {
  return opened.value.has(node.path)
}

function toggle(node: TreeNode) {
  const next = new Set(opened.value)
  if (next.has(node.path)) next.delete(node.path)
  else next.add(node.path)
  opened.value = next
}

interface Row {
  node: TreeNode
  depth: number
  open: boolean
}

/** 只把当前可见的行拍平，折叠起来的子树不渲染。 */
const rows = computed<Row[]>(() => {
  const out: Row[] = []
  const walk = (node: TreeNode, depth: number) => {
    for (const child of node.children) {
      if (child.dir) {
        const open = isOpen(child)
        out.push({ node: child, depth, open })
        if (open) walk(child, depth + 1)
      } else {
        out.push({ node: child, depth, open: false })
      }
    }
  }
  walk(tree.value, 0)
  return out
})

function sizeLabel(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`
}

function onRowClick(row: Row) {
  if (row.node.dir) toggle(row.node)
  else emit('open', row.node.path)
}

function rowTitle(node: TreeNode): string {
  if (node.dir) return `目录：${node.path}`
  if (node.image) return `${node.path}（图片预览）`
  if (node.binary) return `${node.path}（二进制文件，不支持预览）`
  return node.path
}
</script>

<template>
  <div class="file-tree">
    <button
      v-for="row in rows"
      :key="row.node.path"
      type="button"
      class="tree-row"
      :class="{
        dir: row.node.dir,
        active: !row.node.dir && row.node.path === activePath,
        disabled: !row.node.dir && row.node.binary,
      }"
      :style="{ paddingLeft: `${6 + row.depth * 13}px` }"
      :disabled="!row.node.dir && row.node.binary"
      :title="rowTitle(row.node)"
      :aria-expanded="row.node.dir ? row.open : undefined"
      @click="onRowClick(row)"
    >
      <span class="tree-caret" :class="{ open: row.open }">
        <svg v-if="row.node.dir" viewBox="0 0 24 24"><path d="M9 5l7 7-7 7" /></svg>
      </span>
      <FileIcon :path="row.node.path" :folder="row.node.dir" />
      <span class="tree-name">{{ row.node.name }}</span>
      <span v-if="!row.node.dir" class="tree-size">
        {{ row.node.binary ? '二进制' : sizeLabel(row.node.size) }}
      </span>
    </button>
  </div>
</template>
