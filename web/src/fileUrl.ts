/** 保留 Windows 盘符里的冒号，地址看起来就是 F:/Project/... */
function encodeSegment(segment: string): string {
  return encodeURIComponent(segment).replace(/%3A/gi, ':')
}

/**
 * 项目内文件走 `/api/file/<项目绝对路径>`（不带会话 ID）。
 *
 * 用绝对路径而不是 `/api/tasks/{id}/code/raw`：浏览器会把 HTML 里的相对
 * `css` / `js` 引到 URL 同目录下，后端再按已登记项目校验，原型页面才带样式。
 */
export function projectFileUrl(root: string | null | undefined, path: string): string {
  const clean = path.replace(/\\/g, '/')
  const absolute = clean.startsWith('/') || /^[A-Za-z]:\//.test(clean)
  const base = (root ?? '').replace(/\\/g, '/').replace(/\/+$/, '')
  const full = absolute ? clean : `${base}/${clean}`
  return `/api/file/${full
    .split('/')
    .filter(Boolean)
    .map(encodeSegment)
    .join('/')}`
}

/** 小写扩展名；`.gitignore` 这类没有扩展名的返回空串。 */
export function fileExt(path: string): string {
  const name = path.split(/[\\/]/).pop() ?? path
  const dot = name.lastIndexOf('.')
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : ''
}

export function isHtmlPath(path: string): boolean {
  const ext = fileExt(path)
  return ext === 'html' || ext === 'htm'
}

export function isMarkdownPath(path: string): boolean {
  const ext = fileExt(path)
  return ext === 'md' || ext === 'markdown'
}
