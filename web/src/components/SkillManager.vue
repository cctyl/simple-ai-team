<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue'
import { api, type DirEntry, type SkillInfo, type SkillSyncStatus } from '../api'

/**
 * 技能管理面板：设置页（全局技能）与右侧面板「技能」页签（本项目技能）共用同一套界面。
 * 只有数据源与作用域不同，视觉完全一致——避免两处各画一套、长得不像。
 */
const props = defineProps<{
  /** global：框架库，所有项目共用；project：当前项目的 .ai-team/skills。 */
  scope: 'global' | 'project'
  workspaceId?: string | null
  workspaceName?: string | null
  /** 右栏窄容器：条目改成纵向排版，避免挤成一坨。 */
  compact?: boolean
}>()

const emit = defineEmits<{
  /** 列表数量：外层页签的徽章用。 */
  count: [value: number]
  /** 项目模式下的「去设置管理」：全局技能只能到设置页改。 */
  openSettings: []
}>()

/** 可管理的技能：全局模式下是全部全局库，项目模式下是项目级与未登记目录。 */
const skills = ref<SkillInfo[]>([])
/** 项目模式下额外展示的「本项目继承的全局技能」，只读。 */
const inheritedGlobals = ref<SkillInfo[]>([])
const sync = ref<SkillSyncStatus | null>(null)
const error = ref('')
const busy = ref(false)
let timer: number | undefined

async function load() {
  if (busy.value) return
  if (props.scope === 'project' && !props.workspaceId) {
    skills.value = []
    inheritedGlobals.value = []
    sync.value = null
    return
  }
  busy.value = true
  try {
    if (props.scope === 'global') {
      const res = await api.listSkills()
      skills.value = res.skills
      inheritedGlobals.value = []
      sync.value = null
    } else {
      const res = await api.workspaceSkills(props.workspaceId as string)
      // 项目级与「目录里有但没登记」的可以在这里管；
      // 全局技能全部列出（含还没分配、没同步进本项目的），但只读——增删分配统一在设置页。
      skills.value = res.skills.filter(
        (skill) => skill.source === 'project' || !skill.registered,
      )
      inheritedGlobals.value = res.skills.filter((skill) => skill.source === 'global')
      sync.value = res.sync ?? null
    }
    error.value = ''
  } catch (err) {
    error.value = err instanceof Error ? err.message : '读取技能失败'
  } finally {
    busy.value = false
  }
}

/** 勾选即生效：全局技能对所有项目生效，项目级只作用于本工作区（勾选顺带登记）。 */
async function toggleAssign(skill: SkillInfo, role: 'pm' | 'dev' | 'test') {
  const next = {
    pm: role === 'pm' ? !skill.pmEnabled : skill.pmEnabled,
    dev: role === 'dev' ? !skill.devEnabled : skill.devEnabled,
    test: role === 'test' ? !skill.testEnabled : skill.testEnabled,
  }
  error.value = ''
  try {
    if (props.scope === 'global') {
      await api.assignSkill(skill.name, next.pm, next.dev, next.test)
    } else {
      await api.assignWorkspaceSkill(
        props.workspaceId as string,
        skill.name,
        next.pm,
        next.dev,
        next.test,
      )
    }
  } catch (err) {
    error.value = err instanceof Error ? err.message : '保存分配失败'
  }
  await load()
}

const deleting = ref('')

async function remove(skill: SkillInfo) {
  const where = props.scope === 'global' ? '全局技能（各项目副本会被清理）' : '项目技能'
  if (!window.confirm(`删除${where}「${skill.name}」？目录会一并删除。`)) return
  deleting.value = skill.name
  error.value = ''
  try {
    if (props.scope === 'global') {
      await api.deleteSkill(skill.name)
    } else {
      await api.deleteWorkspaceSkill(props.workspaceId as string, skill.name)
    }
    await load()
  } catch (err) {
    error.value = err instanceof Error ? err.message : '删除技能失败'
  } finally {
    deleting.value = ''
  }
}

/* ---------- 导入用的迷你目录浏览器 ---------- */

const showBrowser = ref(false)
const browsePath = ref('')
const browseParent = ref<string | null>(null)
const browseEntries = ref<DirEntry[]>([])
const browseDrives = ref<string[]>([])
const importing = ref(false)

/** 目录记忆：上次在哪个目录导入，下次打开还从那里继续（全局与项目分开记）。 */
const BROWSE_DIR_KEY = 'ai-team.skills.browse-dir'

function browseDirKey() {
  return `${BROWSE_DIR_KEY}.${props.scope}`
}

function readSavedDir(): string {
  try {
    return localStorage.getItem(browseDirKey()) ?? ''
  } catch {
    return ''
  }
}

function saveDir(path: string) {
  try {
    localStorage.setItem(browseDirKey(), path)
  } catch {
    /* 隐私模式下写不了 localStorage，忽略 */
  }
}

async function openBrowser() {
  showBrowser.value = true
  // 先回到上次的目录；目录已被删掉或改名就退回默认位置重新开始。
  const saved = readSavedDir()
  if (saved && (await gotoDir(saved))) return
  await gotoDir('')
}

async function gotoDir(path: string): Promise<boolean> {
  try {
    const res = await api.browse(path || undefined)
    browsePath.value = res.path
    browseParent.value = res.parent ?? null
    browseEntries.value = res.entries
    browseDrives.value = res.drives
    saveDir(res.path)
    error.value = ''
    return true
  } catch (err) {
    error.value = err instanceof Error ? err.message : '读取目录失败'
    return false
  }
}

async function confirmImport() {
  importing.value = true
  error.value = ''
  try {
    if (props.scope === 'global') {
      await api.importSkill(browsePath.value)
    } else {
      await api.importWorkspaceSkill(props.workspaceId as string, {
        path: browsePath.value,
      })
    }
    showBrowser.value = false
    await load()
  } catch (err) {
    error.value = err instanceof Error ? err.message : '导入技能失败'
  } finally {
    importing.value = false
  }
}

/** 弹窗开着时让外层先关弹窗（Esc），返回 true 表示已消化这次按键。 */
function closeOverlay() {
  if (!showBrowser.value) return false
  showBrowser.value = false
  return true
}

defineExpose({ closeOverlay, reload: load })

watch(
  () => props.workspaceId,
  () => {
    void load()
  },
)

watch(
  skills,
  (value) => {
    emit('count', value.length)
  },
  { immediate: true },
)

onMounted(() => {
  void load()
  // 同步是后台任务：跟着轮询，状态行才会在同步完成后自己更新。
  timer = window.setInterval(() => {
    if (!document.hidden) void load()
  }, 3000)
})

onUnmounted(() => {
  if (timer) window.clearInterval(timer)
})
</script>

<template>
  <div class="skill-manager" :class="{ compact }">
    <p class="skill-intro">
      <template v-if="scope === 'global'">
        全局技能所有项目共用：发消息时框架把<b>简介 + 路径</b>注入给被分配的角色，agent
        需要时自己去读全文。只对单个项目生效的技能，去那个项目的右栏「技能」页配置。
      </template>
      <template v-else>
        这里是 <b>{{ workspaceName || '本项目' }}</b> 实际生效的技能。全局技能只显示、不能在这里改；
        项目技能可以导入、分配和删除，副本落在项目 <code>.ai-team/skills/</code>，不随 git 提交。
      </template>
    </p>

    <!-- 项目模式：先列出继承的全局技能，只读 -->
    <template v-if="scope === 'project'">
      <div class="group-head">
        <span class="group-name">全局技能</span>
        <span class="group-pill">{{ inheritedGlobals.length }}</span>
        <button type="button" class="btn-import" @click="emit('openSettings')">去设置管理</button>
      </div>
      <p class="group-sub">
        全局库里的技能都在这里（只读）：已分配的会同步成本项目副本并注入提示词，
        没分配的不会生效。增删与分配去「设置 → 技能管理」。
      </p>
      <div v-if="!inheritedGlobals.length" class="skill-empty">
        全局库还是空的。去「设置 → 技能管理」导入。
      </div>
      <div v-for="skill in inheritedGlobals" :key="'g-' + skill.name" class="skill-item readonly">
        <div class="skill-body">
          <div class="skill-name-row">
            <span class="skill-name">{{ skill.name }}</span>
            <span class="pill global">全局</span>
            <span
              v-if="!skill.onDisk"
              class="pill warn"
              title="还没分配给任何角色，不会复制成本项目副本，PM / 开发读不到它"
            >
              未生效
            </span>
            <span v-if="!skill.registered" class="pill warn">未登记</span>
          </div>
          <p v-if="skill.description" class="skill-desc">{{ skill.description }}</p>
          <p class="skill-meta">
            {{
              skill.files +
              ' 个文件 · ' +
              (skill.onDisk ? skill.skillMd : '项目里还没有副本，去设置页分配后自动同步')
            }}
          </p>
        </div>
        <div class="role-assign">
          <span class="assign-label">{{ skill.pmEnabled || skill.devEnabled || skill.testEnabled ? '已分配' : '未分配' }}</span>
          <div class="role-chips">
            <span class="role-chip static" :class="{ on: skill.pmEnabled, pm: skill.pmEnabled }">PM</span>
            <span class="role-chip static" :class="{ on: skill.devEnabled, dev: skill.devEnabled }">DEV</span>
            <span class="role-chip static" :class="{ on: skill.testEnabled, test: skill.testEnabled }">TEST</span>
          </div>
        </div>
      </div>
    </template>

    <div class="group-head" :class="{ 'group-head-sub': scope === 'project' }">
      <span class="group-name">{{ scope === 'global' ? '全局技能' : '本项目技能' }}</span>
      <span class="group-pill">{{ skills.length }}</span>
      <button type="button" class="btn-import" :disabled="importing" @click="openBrowser">
        导入技能
      </button>
    </div>
    <p class="group-sub">
      {{
        scope === 'global'
          ? '存放在框架数据目录 data/skills/，勾选后对所有项目生效。'
          : '存放在本项目 .ai-team/skills/ 下，仅本机本项目生效。'
      }}
    </p>

    <div v-if="!skills.length" class="skill-empty">
      {{ scope === 'global' ? '还没有导入任何全局技能。' : '本项目还没有技能。' }}
    </div>

    <div v-for="skill in skills" :key="skill.name" class="skill-item">
      <div class="skill-body">
        <div class="skill-name-row">
          <span class="skill-name">{{ skill.name }}</span>
          <span class="pill" :class="skill.source === 'project' ? 'project' : 'global'">
            {{ skill.source === 'project' ? '项目' : '全局' }}
          </span>
          <span v-if="!skill.onDisk" class="pill warn">目录缺失</span>
          <span v-else-if="!skill.registered" class="pill warn">未登记</span>
        </div>
        <p v-if="skill.description" class="skill-desc">{{ skill.description }}</p>
        <p class="skill-meta">{{ skill.files }} 个文件 · {{ skill.skillMd || '未同步' }}</p>
      </div>
      <div class="role-assign">
        <span class="assign-label">{{ skill.registered ? '分配给' : '勾选即登记' }}</span>
        <div class="role-chips">
          <button
            type="button"
            class="role-chip"
            :class="{ on: skill.pmEnabled, pm: skill.pmEnabled }"
            @click="toggleAssign(skill, 'pm')"
          >
            PM
          </button>
          <button
            type="button"
            class="role-chip"
            :class="{ on: skill.devEnabled, dev: skill.devEnabled }"
            @click="toggleAssign(skill, 'dev')"
          >
            DEV
          </button>
          <button
            type="button"
            class="role-chip"
            :class="{ on: skill.testEnabled, test: skill.testEnabled }"
            @click="toggleAssign(skill, 'test')"
          >
            TEST
          </button>
        </div>
      </div>
      <button
        type="button"
        class="btn-del"
        aria-label="删除技能"
        :disabled="deleting === skill.name"
        @click="remove(skill)"
      >
        ×
      </button>
    </div>

    <p v-if="scope === 'project' && sync" class="sync-line">
      <span class="sync-dot" :class="{ bad: !sync.ok }"></span>
      <span>
        {{ sync.ok ? '副本已同步' : `同步失败：${sync.message}` }} · {{ sync.at }}
      </span>
      <button type="button" class="rp-refresh" title="刷新" @click="load">↻</button>
    </p>
    <p v-if="error" class="skill-error">{{ error }}</p>

    <!-- 导入技能：目录浏览弹窗 -->
    <div v-if="showBrowser" class="browser-mask" @click.self="showBrowser = false">
      <div class="browser-modal">
        <div class="browser-head">
          <span class="browser-title">
            选择要导入的技能文件夹（{{ scope === 'global' ? '全局库' : workspaceName || '本项目' }}）
          </span>
          <button
            type="button"
            class="browser-close"
            aria-label="关闭"
            @click="showBrowser = false"
          >
            ×
          </button>
        </div>
        <div class="browser-crumb">
          <button v-if="browseParent" type="button" class="crumb" @click="gotoDir(browseParent)">
            ← 上一级
          </button>
          <span class="crumb-path" :title="browsePath">{{ browsePath }}</span>
        </div>
        <div class="browser-drives">
          <button
            v-for="drive in browseDrives"
            :key="drive"
            type="button"
            class="crumb"
            @click="gotoDir(drive)"
          >
            {{ drive }}
          </button>
        </div>
        <div class="browser-list">
          <button
            v-for="entry in browseEntries"
            :key="entry.path"
            type="button"
            class="browser-entry"
            @click="gotoDir(entry.path)"
          >
            {{ entry.name }}
          </button>
          <div v-if="!browseEntries.length" class="skill-empty">这个目录下没有子目录了。</div>
        </div>
        <footer class="browser-actions">
          <button type="button" class="btn-import" @click="showBrowser = false">取消</button>
          <button type="button" class="btn-import primary" :disabled="importing" @click="confirmImport">
            {{ importing ? '导入中…' : '导入此目录' }}
          </button>
        </footer>
      </div>
    </div>
  </div>
</template>

<style>
/* 技能管理面板：设置页与右栏共用，类名只在这里定义一次。 */

.skill-manager {
  min-width: 0;
}

.skill-intro {
  margin: 0 0 14px;
  padding: 9px 12px;
  border: 1px solid var(--accent-line);
  border-radius: 9px;
  background: var(--accent-soft);
  color: #075985;
  font-size: 11.5px;
  line-height: 1.55;
}

.group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 2px;
}

.group-name {
  font-size: 13px;
  font-weight: 700;
}

.group-pill {
  padding: 0 8px;
  border-radius: 999px;
  background: var(--pill);
  color: var(--muted-fg);
  font-size: 10.5px;
  line-height: 17px;
}

.group-head .btn-import {
  margin-left: auto;
}

/* 项目模式里第二组（本项目技能）与上面的只读全局组拉开距离 */
.group-head-sub {
  margin-top: 18px;
}

.group-sub {
  margin: 0 0 10px;
  color: var(--dim);
  font-size: 11px;
  line-height: 1.5;
}

.skill-item {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 10px 12px;
  margin-bottom: 8px;
  border: 1px solid var(--border);
  border-radius: 9px;
  background: var(--card);
  transition: border-color 0.15s ease, box-shadow 0.15s ease;
}

.skill-item:last-child {
  margin-bottom: 0;
}

.skill-item:hover {
  border-color: var(--border-2);
  box-shadow: 0 1px 4px rgba(17, 24, 39, 0.06);
}

/* 全局技能在这里只读：弱化背景，不做悬停强调 */
.skill-item.readonly {
  background: var(--bg-soft);
}

.skill-item.readonly:hover {
  border-color: var(--border);
  box-shadow: none;
}

.skill-body {
  flex: 1;
  min-width: 0;
}

.skill-name-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.skill-name {
  font-size: 13px;
  font-weight: 700;
  font-family: var(--mono);
}

.pill {
  padding: 1px 8px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
}

.pill.global {
  background: var(--accent-soft);
  color: var(--accent);
}

.pill.project {
  background: var(--warn-soft);
  color: var(--warn);
}

.pill.warn {
  background: var(--danger-soft);
  color: var(--danger);
}

.skill-desc {
  margin: 2px 0 3px;
  color: var(--muted-fg);
  font-size: 11.5px;
  line-height: 1.5;
}

.skill-meta {
  margin: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--faint);
  font-size: 10.5px;
  font-family: var(--mono);
}

.skill-empty {
  padding: 10px 12px;
  border: 1px dashed var(--border-2);
  border-radius: 9px;
  color: var(--dim);
  font-size: 11.5px;
  text-align: center;
}

.role-assign {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 5px;
}

.assign-label {
  color: var(--faint);
  font-size: 10.5px;
}

.role-chips {
  display: flex;
  gap: 6px;
}

.role-chip {
  padding: 2px 10px;
  border: 1px solid var(--border-2);
  border-radius: 999px;
  background: var(--card);
  color: var(--dim);
  font-size: 11px;
  font-weight: 700;
  cursor: pointer;
  transition: all 0.15s ease;
}

.role-chip:hover {
  border-color: var(--accent-line);
  color: var(--muted-fg);
}

.role-chip.on.pm {
  background: var(--pm-soft);
  border-color: var(--pm);
  color: var(--pm);
}

.role-chip.on.dev {
  background: var(--dev-soft);
  border-color: var(--dev);
  color: var(--dev);
}

.role-chip.on.test {
  background: var(--test-soft);
  border-color: var(--test);
  color: var(--test);
}

/* 只读展示的角色胶囊：能看出分给了谁，但点不动 */
.role-chip.static {
  cursor: default;
}

.role-chip.static:hover {
  border-color: var(--border-2);
  color: var(--dim);
}

.role-chip.static.on.pm:hover {
  border-color: var(--pm);
  color: var(--pm);
}

.role-chip.static.on.dev:hover {
  border-color: var(--dev);
  color: var(--dev);
}

.role-chip.static.on.test:hover {
  border-color: var(--test);
  color: var(--test);
}

.btn-import {
  padding: 4px 12px;
  border: 1px solid var(--accent-line);
  border-radius: 8px;
  background: var(--card);
  color: var(--accent);
  font-size: 12px;
  font-weight: 600;
  cursor: pointer;
  transition: background 0.15s ease, border-color 0.15s ease;
}

.btn-import:hover:not(:disabled) {
  background: var(--accent-soft);
  border-color: var(--accent);
}

.btn-import:disabled {
  opacity: 0.5;
  cursor: default;
}

.btn-import.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}

.btn-del {
  flex: none;
  width: 24px;
  height: 24px;
  margin-top: 2px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--faint);
  font-size: 16px;
  line-height: 1;
  cursor: pointer;
  transition: background 0.15s ease, color 0.15s ease;
}

.btn-del:hover:not(:disabled) {
  background: var(--danger-soft);
  color: var(--danger);
}

.skill-error {
  margin: 10px 0 0;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--danger-soft);
  color: var(--danger);
  font-size: 11.5px;
}

.sync-line {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 10px 0 0;
  color: var(--dim);
  font-size: 11px;
}

.sync-dot {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--dev);
  box-shadow: 0 0 0 3px var(--dev-soft);
}

.sync-dot.bad {
  background: var(--danger);
  box-shadow: 0 0 0 3px var(--danger-soft);
}

.sync-line .rp-refresh {
  margin-left: auto;
  width: 22px;
  height: 22px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--dim);
  font-size: 13px;
  cursor: pointer;
  transition: background 0.15s ease, color 0.15s ease;
}

.sync-line .rp-refresh:hover {
  background: var(--pill);
  color: var(--fg);
}

/* 右栏窄容器：条目纵向排，角色按钮贴右下，路径允许换行。 */
.skill-manager.compact .skill-intro {
  margin-bottom: 10px;
  padding: 8px 10px;
  font-size: 11px;
}

.skill-manager.compact .group-sub {
  margin-bottom: 8px;
}

.skill-manager.compact .skill-item {
  flex-wrap: wrap;
  gap: 6px;
  padding: 9px 10px;
}

.skill-manager.compact .skill-body {
  flex: 1 1 100%;
}

.skill-manager.compact .skill-desc {
  -webkit-line-clamp: 2;
  display: -webkit-box;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.skill-manager.compact .skill-meta {
  white-space: normal;
  word-break: break-all;
}

.skill-manager.compact .role-assign {
  flex: 1;
  flex-direction: row;
  align-items: center;
  gap: 6px;
}

/* ---------- 目录浏览弹窗 ---------- */
.browser-mask {
  position: fixed;
  inset: 0;
  z-index: 60;
  display: grid;
  place-items: center;
  padding: 24px;
  background: rgba(15, 23, 42, 0.38);
  animation: fade-in 0.15s ease;
}

.browser-modal {
  display: flex;
  flex-direction: column;
  width: min(560px, 100%);
  max-height: min(82vh, 660px);
  padding: 14px;
  border-radius: 12px;
  background: var(--card);
  box-shadow: 0 20px 50px rgba(15, 23, 42, 0.28);
  animation: rise-in 0.15s ease;
}

.browser-head {
  display: flex;
  align-items: center;
  margin-bottom: 8px;
}

.browser-title {
  font-size: 12.5px;
  font-weight: 700;
}

.browser-close {
  margin-left: auto;
  border: 0;
  background: transparent;
  color: var(--dim);
  font-size: 16px;
  cursor: pointer;
}

.browser-crumb {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}

.crumb {
  padding: 3px 10px;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--card);
  color: var(--muted-fg);
  font-size: 11.5px;
  cursor: pointer;
  transition: border-color 0.15s ease, color 0.15s ease;
}

.crumb:hover {
  border-color: var(--accent-line);
  color: var(--fg);
}

.crumb-path {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--dim);
  font-size: 11px;
  font-family: var(--mono);
}

.browser-drives {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-bottom: 8px;
}

.browser-list {
  max-height: 220px;
  overflow-y: auto;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--card);
}

.browser-entry {
  display: block;
  width: 100%;
  padding: 6px 12px;
  border: 0;
  border-bottom: 1px solid var(--border);
  background: transparent;
  color: var(--fg);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
  transition: background 0.15s ease;
}

.browser-entry:last-child {
  border-bottom: 0;
}

.browser-entry:hover {
  background: var(--accent-soft);
}

.browser-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 10px;
}

@keyframes rise-in {
  from {
    opacity: 0;
    transform: translateY(8px);
  }
  to {
    opacity: 1;
    transform: translateY(0);
  }
}
</style>
