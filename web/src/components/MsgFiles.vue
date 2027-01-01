<script setup lang="ts">
import FileIcon from './FileIcon.vue'
import { projectFileUrl } from '../fileUrl'

/**
 * 消息/通知附带的文件芯片：项目内文件（`code:` 前缀）点开走
 * `/api/file/<项目绝对路径>` 直接预览，其余（会话文档）交给上层弹预览。
 * 原型页面、三份文档等完成通知都用它展示可点击入口。
 */
const props = defineProps<{
  files: string[]
  projectRoot?: string | null
}>()

const emit = defineEmits<{
  openFile: [file: string]
}>()

/** 附件路径：`code:` 前缀表示相对项目目录，其余相对会话目录。 */
function attachmentPath(file: string): string {
  return file.startsWith('code:') ? file.slice(5) : file
}

/** 芯片只显示文件名，完整路径放在 title 里。 */
function baseName(path: string): string {
  const clean = attachmentPath(path)
  return clean.split('/').pop() ?? clean
}

/** 项目内文件走 `/api/file/<项目绝对路径>`，不带会话 ID。 */
function isProjectFile(file: string): boolean {
  return file.startsWith('code:')
}

function previewUrl(file: string): string {
  return projectFileUrl(props.projectRoot, attachmentPath(file))
}
</script>

<template>
  <div v-if="files.length" class="msg-files">
    <template v-for="file in files" :key="file">
      <a
        v-if="isProjectFile(file)"
        class="msg-file"
        :href="previewUrl(file)"
        target="_blank"
        rel="noreferrer"
        :title="previewUrl(file)"
      >
        <FileIcon :path="attachmentPath(file)" />
        <span>{{ baseName(file) }}</span>
      </a>
      <button
        v-else
        type="button"
        class="msg-file"
        :title="`预览 ${file}`"
        @click="emit('openFile', file)"
      >
        <FileIcon :path="file" />
        <span>{{ baseName(file) }}</span>
      </button>
    </template>
  </div>
</template>
