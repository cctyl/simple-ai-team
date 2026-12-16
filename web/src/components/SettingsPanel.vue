<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import {
  api,
  type AgentSettings,
  type AppConfig,
  type CliKind,
  type ModelInfo,
} from '../api'
import ModelCombobox from './ModelCombobox.vue'
import SkillManager from './SkillManager.vue'

const props = defineProps<{
  /** 打开时停在哪个页签：右栏「去设置管理」要直接落到技能管理。 */
  initialTab?: 'general' | 'skills'
}>()

const emit = defineEmits<{
  close: []
  saved: [config: AppConfig]
}>()

interface RoleForm {
  cli: CliKind
  model: string
}

const loading = ref(true)
const saving = ref(false)
const error = ref('')
const configPath = ref('')
const settingsDb = ref('')

const pm = reactive<RoleForm>({ cli: 'pi', model: '' })
const dev = reactive<RoleForm>({ cli: 'codebuddy', model: '' })
const test = reactive<RoleForm>({ cli: 'codebuddy', model: '' })

// 各 CLI 的可选模型列表：打开弹窗不自动拉取，由用户点「刷新」按钮按需获取；
// 获取结果存 localStorage（按 CLI 类型），下次打开直接可用。拉取失败不影响手输。
const CLIS: CliKind[] = ['pi', 'codebuddy', 'opencode']
const STORAGE_KEY = 'ai-team-model-lists'

const modelLists = reactive<Record<CliKind, ModelInfo[]>>({ pi: [], codebuddy: [], opencode: [] })
const fetchedAt = reactive<Record<CliKind, string>>({ pi: '', codebuddy: '', opencode: '' })
const refreshing = reactive<Record<CliKind, boolean>>({
  pi: false,
  codebuddy: false,
  opencode: false,
})
const modelsHint = ref('')

const CLI_LABELS: Record<CliKind, string> = {
  pi: 'Pi',
  codebuddy: 'CodeBuddy',
  opencode: 'OpenCode',
}

function readStored(): Partial<Record<CliKind, { list: ModelInfo[]; fetchedAt: string }>> {
  try {
    return JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}')
  } catch {
    return {}
  }
}

function applyStored() {
  const stored = readStored()
  for (const cli of CLIS) {
    const entry = stored[cli]
    if (entry?.list?.length) {
      modelLists[cli] = entry.list
      fetchedAt[cli] = entry.fetchedAt
    }
  }
  updateHint()
}

function persistStored(cli: CliKind) {
  const stored = readStored()
  stored[cli] = { list: modelLists[cli], fetchedAt: fetchedAt[cli] }
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(stored))
  } catch {
    // localStorage 不可用（隐私模式等）就不持久化，本次会话内仍可用。
  }
}

async function refreshModels(role: 'pm' | 'dev' | 'test') {
  const cli = role === 'pm' ? pm.cli : role === 'dev' ? dev.cli : test.cli
  if (refreshing[cli]) return
  refreshing[cli] = true
  modelsHint.value = `正在获取 ${CLI_LABELS[cli]} 的可用模型列表…`
  try {
    // refresh=true：跳过服务端缓存，真正重新执行 CLI 命令
    const list = await api.listModels(cli, true)
    modelLists[cli] = list
    fetchedAt[cli] = new Date().toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })
    persistStored(cli)
    modelsHint.value = `已刷新${role === 'pm' ? ' PM' : role === 'dev' ? ' 开发' : ' 测试'}（${cli}）的模型列表：共 ${list.length} 个。`
  } catch (err) {
    modelsHint.value = `模型列表获取失败：${(err as Error).message}（仍可手动输入模型标识）`
  } finally {
    refreshing[cli] = false
  }
}

function updateHint() {
  const missing = CLIS.filter((cli) => modelLists[cli].length === 0)
  if (missing.length === CLIS.length) {
    modelsHint.value = '模型列表尚未获取：点击模型框右侧的 ↻ 按钮获取可用列表，也可直接手动输入。'
    return
  }
  const parts = CLIS.filter((cli) => fetchedAt[cli]).map((cli) => `${cli} ${fetchedAt[cli]}`)
  modelsHint.value = parts.length
    ? `模型列表上次获取：${parts.join('，')}；点击 ↻ 可重新获取。`
    : ''
}

const CLI_OPTIONS: Array<{ value: CliKind; label: string }> = CLIS.map((value) => ({
  value,
  label: CLI_LABELS[value],
}))

const PM_HINTS: Record<CliKind, string> = {
  pi: 'PM 使用 Pi：固定会话 ID，全程记得讨论与文档上下文。',
  codebuddy: 'PM 使用 CodeBuddy：首次对话建立会话，之后自动续聊保持记忆。',
  opencode: 'PM 使用 OpenCode：首次对话建立会话，之后按会话 ID 续聊保持记忆。',
}

const DEV_HINTS: Record<CliKind, string> = {
  pi: '开发使用 Pi：每个需求一个固定会话，打回返修自动续聊。',
  codebuddy: '开发使用 CodeBuddy：打回后在原会话续修，报告与检查联动不变。',
  opencode: '开发使用 OpenCode：自动放行工具权限，打回后在原会话续修。',
}

const TEST_HINTS: Record<CliKind, string> = {
  pi: '测试使用 Pi：检查通过后按用例逐条执行，独立会话，不复用开发上下文。',
  codebuddy: '测试使用 CodeBuddy：检查通过后按用例逐条执行，独立会话，不复用开发上下文。',
  opencode: '测试使用 OpenCode：检查通过后按用例逐条执行，独立会话，不复用开发上下文。',
}

function hint(role: 'pm' | 'dev' | 'test'): string {
  if (role === 'pm') return PM_HINTS[pm.cli]
  if (role === 'dev') return DEV_HINTS[dev.cli]
  return TEST_HINTS[test.cli]
}

function fill(target: RoleForm, source: AgentSettings) {
  target.cli = CLIS.includes(source.cli) ? source.cli : 'pi'
  target.model = source.model?.trim() ?? ''
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    const config = await api.getConfig()
    fill(pm, config.pm)
    fill(dev, config.dev)
    fill(test, config.test)
    configPath.value = config.path
    settingsDb.value = config.settingsDb
    applyStored()
  } catch (err) {
    error.value = (err as Error).message
  } finally {
    loading.value = false
  }
}

const modelInvalid = computed(
  () => pm.model.trim().length > 200 || dev.model.trim().length > 200 || test.model.trim().length > 200,
)

async function save() {
  if (modelInvalid.value) {
    error.value = '模型标识过长（上限 200 字符）'
    return
  }
  saving.value = true
  error.value = ''
  try {
    const config = await api.saveConfig({
      pm: {
        cli: pm.cli,
        model: pm.model.trim() || null,
      },
      dev: {
        cli: dev.cli,
        model: dev.model.trim() || null,
      },
      test: {
        cli: test.cli,
        model: test.model.trim() || null,
      },
    })
    emit('saved', config)
    emit('close')
  } catch (err) {
    error.value = (err as Error).message
  } finally {
    saving.value = false
  }
}

function onKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape') return
  // 导入弹窗开着时，Esc 先关弹窗，不直接退掉整个设置页。
  if (skillManager.value?.closeOverlay()) return
  emit('close')
}

/* ---------- 技能管理 ---------- */

const tab = ref<'general' | 'skills'>(props.initialTab === 'skills' ? 'skills' : 'general')
const globalSkillCount = ref(0)
const skillManager = ref<InstanceType<typeof SkillManager> | null>(null)

watch(tab, (value) => {
  // 切回技能页时重读一次；组件内部自己按 3 秒轮询同步状态。
  if (value === 'skills') void skillManager.value?.reload()
})

onMounted(() => {
  window.addEventListener('keydown', onKeydown)
  void load()
})

onUnmounted(() => {
  window.removeEventListener('keydown', onKeydown)
})
</script>

<template>
  <div class="settings-page">
    <header class="settings-topbar">
      <button type="button" class="settings-back" @click="emit('close')">
        <span class="back-arrow">←</span>
        返回
      </button>
      <div class="settings-title">
        <h2>设置</h2>
        <p>
          这里是默认值：新建会话会自动继承。会话内也能换 agent：换 PM 会把完整聊天记录交给新 agent，
          换开发则从全新上下文开始；模型同样可在聊天输入框旁更换。
        </p>
      </div>
    </header>

    <div class="settings-body">
      <!-- 左侧一级导航 -->
      <nav class="settings-nav">
        <button
          type="button"
          class="nav-item"
          :class="{ active: tab === 'general' }"
          @click="tab = 'general'"
        >
          <svg
            width="15"
            height="15"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
          >
            <path d="M4 6h10" />
            <circle cx="16" cy="6" r="2" />
            <path d="M4 12h4" />
            <circle cx="10" cy="12" r="2" />
            <path d="M14 12h6" />
            <path d="M4 18h10" />
            <circle cx="16" cy="18" r="2" />
          </svg>
          调度设置
        </button>
        <button
          type="button"
          class="nav-item"
          :class="{ active: tab === 'skills' }"
          @click="tab = 'skills'"
        >
          <svg
            width="15"
            height="15"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
          >
            <path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" />
            <path d="m3.3 7 8.7 5 8.7-5" />
            <path d="M12 22V12" />
          </svg>
          技能管理
          <span class="nav-count">{{ globalSkillCount }}</span>
        </button>
      </nav>

      <div class="settings-main">
        <div class="settings-scroll">
          <div class="settings-content">
            <div v-if="loading" class="settings-loading">正在读取配置…</div>

      <template v-else>
        <!-- 调度设置（原有内容） -->
        <template v-if="tab === 'general'">
          <section class="settings-group">
          <div class="settings-group-head">
            <span class="settings-badge pm">PM</span>
            <span class="settings-role">项目经理</span>
          </div>
          <div class="settings-row">
            <label>
              <span class="settings-label">CLI 类型</span>
              <select v-model="pm.cli">
                <option v-for="option in CLI_OPTIONS" :key="option.value" :value="option.value">
                  {{ option.label }}
                </option>
              </select>
            </label>
            <label class="settings-model-col">
              <span class="settings-label">模型</span>
              <ModelCombobox
                v-model="pm.model"
                :options="modelLists[pm.cli]"
                :loading="refreshing[pm.cli]"
                placeholder="留空使用 CLI 默认模型"
                @refresh="refreshModels('pm')"
              />
            </label>
          </div>
          <p class="settings-hint">{{ hint('pm') }}</p>
        </section>

        <section class="settings-group">
          <div class="settings-group-head">
            <span class="settings-badge dev">DEV</span>
            <span class="settings-role">开发</span>
          </div>
          <div class="settings-row">
            <label>
              <span class="settings-label">CLI 类型</span>
              <select v-model="dev.cli">
                <option v-for="option in CLI_OPTIONS" :key="option.value" :value="option.value">
                  {{ option.label }}
                </option>
              </select>
            </label>
            <label class="settings-model-col">
              <span class="settings-label">模型</span>
              <ModelCombobox
                v-model="dev.model"
                :options="modelLists[dev.cli]"
                :loading="refreshing[dev.cli]"
                placeholder="留空使用 CLI 默认模型"
                @refresh="refreshModels('dev')"
              />
            </label>
          </div>
          <p class="settings-hint">{{ hint('dev') }}</p>
        </section>

        <section class="settings-group">
          <div class="settings-group-head">
            <span class="settings-badge test">TEST</span>
            <span class="settings-role">测试</span>
          </div>
          <div class="settings-row">
            <label>
              <span class="settings-label">CLI 类型</span>
              <select v-model="test.cli">
                <option v-for="option in CLI_OPTIONS" :key="option.value" :value="option.value">
                  {{ option.label }}
                </option>
              </select>
            </label>
            <label class="settings-model-col">
              <span class="settings-label">模型</span>
              <ModelCombobox
                v-model="test.model"
                :options="modelLists[test.cli]"
                :loading="refreshing[test.cli]"
                placeholder="留空使用 CLI 默认模型"
                @refresh="refreshModels('test')"
              />
            </label>
          </div>
          <p class="settings-hint">{{ hint('test') }}</p>
        </section>

        <p class="settings-path" :title="settingsDb">设置存储：{{ settingsDb }}（SQLite）</p>
        <p class="settings-path" :title="configPath">静态配置：{{ configPath }}</p>
        <p v-if="modelsHint" class="settings-models-hint">{{ modelsHint }}</p>
        </template>

        <!-- 技能管理：与右栏「技能」页共用同一个面板组件 -->
        <template v-else>
          <SkillManager ref="skillManager" scope="global" @count="globalSkillCount = $event" />
        </template>
      </template>

            <p v-if="tab === 'general' && error" class="settings-error">{{ error }}</p>
          </div>
        </div>

        <footer class="settings-footer">
          <button type="button" class="btn ghost" :disabled="saving" @click="emit('close')">
            {{ tab === 'general' ? '取消' : '关闭' }}
          </button>
          <button
            v-if="tab === 'general'"
            type="button"
            class="btn primary"
            :disabled="saving || loading"
            @click="save"
          >
            {{ saving ? '保存中…' : '保存' }}
          </button>
        </footer>
      </div>
    </div>

  </div>
</template>

<style scoped>
/* 整页设置：不再是模态弹窗，占满窗口、自己滚动 */
.settings-page {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  background: var(--bg);
  animation: fade-in 0.15s ease;
}

.settings-topbar {
  display: flex;
  align-items: flex-start;
  gap: 14px;
  flex: none;
  padding: 16px 24px 12px;
  border-bottom: 1px solid var(--border);
  background: var(--card);
}

.settings-back {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: none;
  margin-top: 2px;
  padding: 6px 12px;
  border: 1px solid var(--border-2);
  border-radius: 8px;
  background: var(--card);
  color: var(--muted-fg);
  font-size: 12.5px;
  cursor: pointer;
  transition: color 0.15s ease, border-color 0.15s ease, background 0.15s ease;
}

.settings-back:hover {
  color: var(--fg);
  border-color: var(--faint);
  background: var(--bg-soft);
}

.back-arrow {
  font-size: 14px;
  line-height: 1;
}

.settings-title {
  min-width: 0;
}

.settings-title h2 {
  margin: 0;
  font-size: 17px;
}

.settings-title p {
  margin: 4px 0 0;
  font-size: 12px;
  color: var(--muted-fg);
  line-height: 1.5;
}

/* 内容区自己滚，底部操作栏常驻 */
.settings-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 20px 28px;
}

.settings-content {
  max-width: 860px;
}

.settings-footer {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
  flex: none;
  padding: 12px 28px;
  border-top: 1px solid var(--border);
  background: var(--card);
}

.settings-close {
  flex: none;
  margin-left: auto;
  width: 28px;
  height: 28px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--muted-fg);
  font-size: 18px;
  line-height: 1;
  transition: background 0.15s ease, color 0.15s ease;
}

.settings-close:hover {
  background: #f1f5f9;
  color: var(--fg);
}

.settings-loading {
  padding: 24px 0;
  text-align: center;
  color: var(--muted-fg);
  font-size: 13px;
}

.settings-group {
  margin-bottom: 14px;
  padding: 14px;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: #fbfdff;
}

.settings-group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 10px;
}

.settings-badge {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 700;
  letter-spacing: 0.04em;
}

.settings-badge.pm {
  background: var(--accent-soft);
  color: #075985;
}

.settings-badge.dev {
  background: var(--ok-soft);
  color: var(--ok);
}

.settings-badge.test {
  background: #fff7ed;
  color: #b45309;
}

.settings-role {
  font-size: 13px;
  font-weight: 600;
}

.settings-row {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
}

.settings-row label {
  display: flex;
  flex: 1 1 160px;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}



/* 模型列加宽：完整展示较长的模型 ID（下拉也以此列定位） */
.settings-row label.settings-model-col {
  flex: 2 1 220px;
}

.settings-label {
  font-size: 11.5px;
  color: var(--muted-fg);
}

.settings-row select,
.settings-row input {
  width: 100%;
  padding: 7px 10px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--card);
  font-size: 13px;
  transition: border-color 0.15s ease, box-shadow 0.15s ease;
}

.settings-row select:focus,
.settings-row input:focus {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px rgba(3, 105, 161, 0.12);
  outline: none;
}

.settings-row input[type='number'] {
  font-variant-numeric: tabular-nums;
}

.settings-hint {
  margin: 10px 0 0;
  padding: 7px 10px;
  border-radius: 7px;
  background: var(--accent-soft);
  color: #075985;
  font-size: 11.5px;
  line-height: 1.5;
  animation: fade-in 0.2s ease;
}

.settings-path {
  margin: 0 0 4px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: #94a3b8;
  font-size: 11px;
  font-family: var(--mono);
}

.settings-models-hint {
  margin: 0 0 4px;
  color: #94a3b8;
  font-size: 11px;
}

.settings-error {
  margin: 10px 0 0;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--danger-soft);
  color: #991b1b;
  font-size: 12px;
  animation: fade-in 0.2s ease;
}

.settings-actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
  margin-top: 14px;
}

/* ---------- 左侧一级导航 ---------- */
.settings-body {
  display: flex;
  flex: 1;
  min-height: 0;
}

.settings-nav {
  display: flex;
  flex-direction: column;
  gap: 4px;
  flex: none;
  width: 190px;
  padding: 14px 10px;
  border-right: 1px solid var(--border);
  background: var(--card);
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  padding: 9px 12px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: var(--muted-fg);
  font-size: 13px;
  text-align: left;
  cursor: pointer;
  transition: background 0.15s ease, color 0.15s ease;
}

.nav-item:hover {
  background: var(--bg-soft);
  color: var(--fg);
}

.nav-item.active {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 700;
}

.nav-item svg {
  flex: none;
  opacity: 0.75;
}

.nav-item.active svg {
  opacity: 1;
}

.nav-count {
  margin-left: auto;
  padding: 0 7px;
  border-radius: 999px;
  background: var(--pill);
  color: var(--muted-fg);
  font-size: 10.5px;
  font-weight: 600;
  line-height: 17px;
}

.nav-item.active .nav-count {
  background: var(--card);
  color: var(--accent);
}

.settings-main {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  min-height: 0;
}


</style>
