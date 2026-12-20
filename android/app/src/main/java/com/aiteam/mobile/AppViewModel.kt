package com.aiteam.mobile

import android.app.Application
import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.aiteam.mobile.data.AgentPatchDto
import com.aiteam.mobile.data.AgentsPatchDto
import com.aiteam.mobile.data.ActivityEventDto
import com.aiteam.mobile.data.ApiClient
import com.aiteam.mobile.data.ApiException
import com.aiteam.mobile.data.ChatMessageDto
import com.aiteam.mobile.data.ModelDto
import com.aiteam.mobile.data.TaskDto
import com.aiteam.mobile.data.WorkspaceDto
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * 全应用唯一的状态持有者（对应网页端的 App.vue）。
 *
 * 数据源永远是后端：这里只做轮询、乐观气泡和少量 UI 偏好。
 * 会话页每 2 秒刷新任务快照与聊天记录，轨迹页按需拉取分页事件。
 */
class AppViewModel(app: Application) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences("ai_team_mobile", Context.MODE_PRIVATE)
    private var api = ApiClient(prefs.getString(KEY_BASE_URL, null) ?: BuildConfig.DEFAULT_BASE_URL)

    /* ---------------- 连接 ---------------- */

    var baseUrl by mutableStateOf(api.baseUrl)
        private set
    var connected by mutableStateOf<Boolean?>(null)
        private set
    var refreshing by mutableStateOf(false)
        private set
    var initialLoading by mutableStateOf(true)
        private set
    var refreshError by mutableStateOf<String?>(null)
        private set
    var testingConnection by mutableStateOf(false)
        private set

    /* ---------------- 工作区 / 会话列表 ---------------- */

    var workspaces by mutableStateOf<List<WorkspaceDto>>(emptyList())
        private set
    var tasks by mutableStateOf<List<TaskDto>>(emptyList())
        private set
    var selectedWorkspaceId by mutableStateOf<String?>(prefs.getString(KEY_WORKSPACE, null))
        private set
    var creating by mutableStateOf(false)
        private set

    /* ---------------- 当前会话 ---------------- */

    var selectedTaskId by mutableStateOf<String?>(null)
        private set
    var current by mutableStateOf<TaskDto?>(null)
        private set
    var messages by mutableStateOf<List<ChatMessageDto>>(emptyList())
        private set
    var events by mutableStateOf<List<ActivityEventDto>>(emptyList())
        private set
    var traceTotal by mutableStateOf(0)
        private set
    var traceStart by mutableStateOf(0)
        private set
    var traceLoading by mutableStateOf(false)
        private set
    var activeTab by mutableStateOf(0)
        private set
    var tick by mutableStateOf(0L)
        private set

    /* ---------------- 输入 / 动作 ---------------- */

    var draft by mutableStateOf("")
        private set
    var pendingText by mutableStateOf<String?>(null)
        private set
    var sending by mutableStateOf(false)
        private set
    var actionBusy by mutableStateOf<String?>(null)
        private set
    var notice by mutableStateOf<String?>(null)
        private set

    /* ---------------- 模型 ---------------- */

    var modelsByCli by mutableStateOf<Map<String, List<ModelDto>>>(emptyMap())
        private set
    var modelLoading by mutableStateOf<Set<String>>(emptySet())
        private set

    private var pollJob: Job? = null
    private var refreshJob: Job? = null
    private var draftSaveJob: Job? = null
    private var notifyJob: Job? = null
    private var pendingBaseline = 0
    private var lastTaskRestored = false

    val visibleTasks: List<TaskDto>
        get() = tasks.filter { task ->
            selectedWorkspaceId == null || task.workspaceId == selectedWorkspaceId
        }

    val selectedTask: TaskDto?
        get() = current ?: tasks.firstOrNull { it.id == selectedTaskId }

    val selectedWorkspace: WorkspaceDto?
        get() = workspaces.firstOrNull { it.id == selectedWorkspaceId }

    init {
        refreshAll(initial = true)
        // 运行中任务的计时每秒走一格：轮询两秒一次，不补这个 tick 数字会停住。
        viewModelScope.launch {
            while (isActive) {
                delay(1000)
                tick++
            }
        }
        startNotificationPolling()
    }

    /* ================= 连接与列表 ================= */

    fun refreshAll(initial: Boolean = false) {
        if (refreshing && !initial) return
        refreshJob?.cancel()
        refreshJob = viewModelScope.launch {
            refreshing = true
            refreshError = null
            try {
                val freshWorkspaces = api.workspaces()
                val freshTasks = api.tasks().filter { it.workspaceId != "legacy" }
                workspaces = freshWorkspaces
                tasks = freshTasks
                connected = true
                // 选中的工作区/会话可能已经被删掉：回退到「全部」与列表。
                if (selectedWorkspaceId != null && freshWorkspaces.none { it.id == selectedWorkspaceId }) {
                    selectedWorkspaceId = null
                    prefs.edit().remove(KEY_WORKSPACE).apply()
                }
                selectedTaskId?.let { id ->
                    current = freshTasks.firstOrNull { it.id == id } ?: current
                }
                if (!lastTaskRestored) {
                    lastTaskRestored = true
                    val saved = prefs.getString(KEY_LAST_TASK, null)
                    if (saved != null && freshTasks.any { it.id == saved }) openTask(saved)
                }
            } catch (e: Exception) {
                connected = false
                refreshError = messageOf(e)
            } finally {
                refreshing = false
                initialLoading = false
            }
        }
    }

    fun selectWorkspace(id: String?) {
        selectedWorkspaceId = id
        prefs.edit().apply {
            if (id == null) remove(KEY_WORKSPACE) else putString(KEY_WORKSPACE, id)
        }.apply()
    }

    fun openWorkspacePath(path: String, onDone: (Boolean) -> Unit = {}) {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) {
            notice = "请输入电脑上的项目目录"
            return
        }
        viewModelScope.launch {
            actionBusy = "workspace"
            try {
                val workspace = api.openWorkspace(trimmed)
                workspaces = api.workspaces()
                tasks = api.tasks().filter { it.workspaceId != "legacy" }
                selectWorkspace(workspace.id)
                connected = true
                notice = if (workspace.sessionCount > 0) {
                    "已打开 ${workspace.name}，共 ${workspace.sessionCount} 个会话"
                } else {
                    "已打开 ${workspace.name}"
                }
                onDone(true)
            } catch (e: Exception) {
                notice = messageOf(e)
                onDone(false)
            } finally {
                actionBusy = null
            }
        }
    }

    fun createTask(workspaceId: String, title: String? = null) {
        if (workspaceId.isBlank()) {
            notice = "请先选择要创建会话的工作区"
            return
        }
        if (creating) return
        creating = true
        viewModelScope.launch {
            try {
                val task = api.createTask(workspaceId, title?.takeIf { it.isNotBlank() })
                tasks = listOf(task) + tasks
                workspaces = api.workspaces()
                // 新会话属于这个工作区：同步切过去，返回列表时不会「刚建的会话不见了」。
                selectWorkspace(workspaceId)
                connected = true
                openTask(task.id)
                notice = "会话已创建，先和 PM 聊聊需求"
            } catch (e: Exception) {
                notice = messageOf(e)
            } finally {
                creating = false
            }
        }
    }

    /* ================= 当前会话 ================= */

    fun openTask(id: String) {
        if (selectedTaskId == id) return
        selectedTaskId = id
        prefs.edit().putString(KEY_LAST_TASK, id).apply()
        current = tasks.firstOrNull { it.id == id }
        messages = emptyList()
        events = emptyList()
        traceTotal = 0
        traceStart = 0
        draft = ""
        pendingText = null
        activeTab = 0
        pollJob?.cancel()
        pollJob = viewModelScope.launch { pollTask(id) }
    }

    fun closeTask() {
        pollJob?.cancel()
        pollJob = null
        selectedTaskId = null
        current = null
        messages = emptyList()
        events = emptyList()
        draft = ""
        pendingText = null
    }

    private suspend fun pollTask(id: String) {
        loadChat(id)
        loadTraceLatest(id)
        loadDraft(id)
        runCatching { refreshTaskSnapshot(id) }
        var index = 0
        while (viewModelScope.isActive && selectedTaskId == id) {
            delay(2000)
            index++
            try {
                val task = api.task(id)
                if (selectedTaskId != id) return
                applyTask(task)
                connected = true
            } catch (e: Exception) {
                if (selectedTaskId != id) return
                if (e is ApiException && e.status == 404) {
                    notice = "会话不存在或已被删除"
                    closeTask()
                    refreshAll()
                    return
                }
                connected = false
            }
            try {
                loadChat(id)
            } catch (_: Exception) {
                // 单次聊天轮询失败不影响任务状态展示，下一轮再试。
            }
            if (activeTab == 1 && (index % 2 == 0 || selectedTask?.job != null)) {
                try {
                    refreshTraceTail(id)
                } catch (_: Exception) {
                }
            }
        }
    }

    private suspend fun refreshTaskSnapshot(id: String) {
        try {
            val task = api.task(id)
            if (selectedTaskId == id) applyTask(task)
        } catch (e: Exception) {
            if (selectedTaskId == id) connected = false
        }
    }

    private fun applyTask(task: TaskDto) {
        current = task
        tasks = tasks.map { if (it.id == task.id) task else it }
    }

    private suspend fun loadChat(id: String) {
        val list = api.chat(id)
        if (selectedTaskId != id) return
        if (list.size != messages.size || list.lastOrNull()?.text != messages.lastOrNull()?.text) {
            messages = list
        }
        val pending = pendingText
        if (pending != null && list.drop(pendingBaseline).any { it.role == "user" && it.text == pending }) {
            pendingText = null
        }
    }

    private suspend fun loadDraft(id: String) {
        try {
            val remote = api.draft(id)
            if (selectedTaskId == id && draft.isEmpty() && remote.text.isNotEmpty()) draft = remote.text
        } catch (_: Exception) {
        }
    }

    fun updateDraft(text: String) {
        draft = text
        val id = selectedTaskId ?: return
        draftSaveJob?.cancel()
        draftSaveJob = viewModelScope.launch {
            delay(700)
            runCatching { api.saveDraft(id, text) }
        }
    }

    fun send() {
        val id = selectedTaskId ?: return
        val text = draft.trim()
        if (text.isEmpty() || sending) return
        sending = true
        pendingBaseline = messages.size
        pendingText = text
        draft = ""
        viewModelScope.launch {
            try {
                api.sendChat(id, text)
                runCatching { api.saveDraft(id, "") }
                // 发送成功后立即拉一次聊天记录，用户气泡不用等两秒。
                delay(350)
                runCatching { loadChat(id) }
            } catch (e: Exception) {
                draft = text
                pendingText = null
                notice = messageOf(e)
            } finally {
                sending = false
            }
        }
    }

    fun stop(target: String) {
        val id = selectedTaskId ?: return
        viewModelScope.launch {
            actionBusy = "stop"
            try {
                api.stop(id, target)
                notice = when (target) {
                    "dev" -> "已请求停止开发，当前这一轮会安全终止"
                    "test" -> "已请求停止测试，当前这一轮会安全终止"
                    else -> "已请求停止 PM"
                }
                refreshTaskSnapshot(id)
            } catch (e: Exception) {
                notice = messageOf(e)
            } finally {
                actionBusy = null
            }
        }
    }

    /** 停止按钮要停谁：先看正在跑的长任务属于谁，其次看 PM 是否在回复。 */
    fun suggestedStopTarget(): String = when (selectedTask?.job?.agent) {
        "dev" -> "dev"
        "test" -> "test"
        else -> "pm"
    }

    /* ================= 轨迹 ================= */

    fun setTab(index: Int) {
        if (activeTab == index) return
        activeTab = index
        if (index == 1) {
            viewModelScope.launch {
                if (events.isEmpty()) loadTraceLatest(selectedTaskId ?: return@launch)
                else runCatching { refreshTraceTail(selectedTaskId ?: return@launch) }
            }
        }
    }

    private suspend fun loadTraceLatest(id: String) {
        val page = api.activity(id, null, 200)
        if (selectedTaskId != id) return
        events = page.events
        traceTotal = page.total
        traceStart = page.offset
    }

    private suspend fun refreshTraceTail(id: String) {
        val page = api.activity(id, null, 120)
        if (selectedTaskId != id) return
        val merged = LinkedHashMap<Long, ActivityEventDto>()
        events.forEach { event -> event.seq?.let { merged[it] = event } ?: run { merged[-1] = event } }
        page.events.forEach { event -> event.seq?.let { merged[it] = event } }
        val ordered = merged.values.sortedBy { it.seq ?: -1L }.takeLast(600)
        events = ordered
        traceTotal = maxOf(page.total, traceTotal)
        ordered.firstOrNull()?.seq?.let { traceStart = it.toInt() }
    }

    fun loadOlderTrace() {
        val id = selectedTaskId ?: return
        if (traceLoading || traceStart <= 0) return
        viewModelScope.launch {
            traceLoading = true
            try {
                val limit = minOf(120, traceStart)
                val offset = (traceStart - limit).coerceAtLeast(0)
                val page = api.activity(id, offset, limit)
                if (selectedTaskId != id) return@launch
                val merged = LinkedHashMap<Long, ActivityEventDto>()
                page.events.forEach { event -> event.seq?.let { merged[it] = event } }
                events.forEach { event -> event.seq?.let { merged[it] = event } }
                val ordered = merged.values.sortedBy { it.seq ?: -1L }
                events = ordered
                traceTotal = maxOf(page.total, traceTotal)
                ordered.firstOrNull()?.seq?.let { traceStart = it.toInt() }
            } catch (e: Exception) {
                notice = messageOf(e)
            } finally {
                traceLoading = false
            }
        }
    }

    /* ================= agent / 模型 ================= */

    fun loadModels(cli: String, force: Boolean = false) {
        if (cli.isBlank()) return
        if (!force && modelsByCli.containsKey(cli)) return
        if (modelLoading.contains(cli)) return
        modelLoading = modelLoading + cli
        viewModelScope.launch {
            try {
                val list = api.models(cli, force)
                modelsByCli = modelsByCli + (cli to list)
            } catch (e: Exception) {
                notice = "拉取 $cli 模型失败：${messageOf(e)}"
            } finally {
                modelLoading = modelLoading - cli
            }
        }
    }

    fun updateAgent(role: String, cli: String? = null, model: String? = null) {
        val id = selectedTaskId ?: return
        if (actionBusy != null) return
        actionBusy = "agent"
        viewModelScope.launch {
            try {
                val patch = when (role) {
                    "pm" -> AgentsPatchDto(pm = AgentPatchDto(cli = cli, model = model))
                    "dev" -> AgentsPatchDto(dev = AgentPatchDto(cli = cli, model = model))
                    else -> AgentsPatchDto(test = AgentPatchDto(cli = cli, model = model))
                }
                val task = api.updateAgents(id, patch)
                if (selectedTaskId == id) {
                    applyTask(task)
                    val label = when (role) {
                        "pm" -> "PM"
                        "dev" -> "开发"
                        else -> "测试"
                    }
                    notice = if (cli != null) "$label 已切换为 $cli" else "$label 模型已更新"
                }
            } catch (e: Exception) {
                notice = messageOf(e)
            } finally {
                actionBusy = null
            }
        }
    }

    /* ================= 任务终态通知 ================= */

    /**
     * 全局轮询：和当前打开的会话无关，App 启动先跑一次，之后每 15 秒看一次新事件。
     * 用独立 Job，失败只静默跳过，不碰 connected / notice，不影响会话轮询的界面状态。
     */
    private fun startNotificationPolling() {
        notifyJob?.cancel()
        notifyJob = viewModelScope.launch {
            Notifications.ensureChannel(getApplication())
            while (isActive) {
                pollNotifications()
                delay(NOTIFY_INTERVAL)
            }
        }
    }

    private suspend fun pollNotifications() {
        // lastSeq 按服务端地址分开存：换服务器后各算各的水位，不会把别人的 seq 当成已读。
        val key = KEY_NOTIF_SEQ + baseUrl
        val client = api
        try {
            val saved = prefs.getLong(key, -1L)
            if (saved < 0L) {
                // 首次连这台服务器：只记当前水位，历史事件不补弹通知。
                val init = client.notifications()
                prefs.edit().putLong(key, init.lastSeq).apply()
                return
            }
            val page = client.notifications(saved)
            page.events.forEach { event ->
                if (event.seq > saved) Notifications.post(getApplication(), event)
            }
            // 水位以服务端 lastSeq 为准，即使事件被截断也只会少弹、不会重复补发。
            prefs.edit().putLong(key, maxOf(saved, page.lastSeq)).apply()
        } catch (_: Exception) {
            // 后端没起、断网或旧版本没有这个接口：静默忽略，下次轮询再试。
        }
    }

    /* ================= 连接设置 ================= */

    fun applyBaseUrl(raw: String) {
        val normalized = ApiClient.normalizeBaseUrl(raw)
        if (normalized.isEmpty()) {
            notice = "服务地址不能为空"
            return
        }
        baseUrl = normalized
        prefs.edit().putString(KEY_BASE_URL, normalized).apply()
        api = ApiClient(normalized)
        connected = null
        selectedTaskId = null
        current = null
        tasks = emptyList()
        workspaces = emptyList()
        initialLoading = true
        lastTaskRestored = true
        refreshAll(initial = true)
        // 换服务器后立刻重新初始化水位，不用等下一轮 15 秒。
        startNotificationPolling()
        notice = "已切换到 $normalized"
    }

    fun testConnection(url: String, onResult: (Boolean, String) -> Unit) {
        val normalized = ApiClient.normalizeBaseUrl(url)
        if (normalized.isEmpty()) {
            onResult(false, "服务地址不能为空")
            return
        }
        if (testingConnection) return
        testingConnection = true
        viewModelScope.launch {
            val probe = ApiClient(normalized)
            val ok = probe.health()
            testingConnection = false
            onResult(ok, if (ok) "连接成功，可以开始使用" else "连不上 $normalized，请检查服务是否启动、防火墙是否放行")
        }
    }

    fun clearNotice() {
        notice = null
    }

    private fun messageOf(e: Exception): String =
        (e as? ApiException)?.message ?: e.message ?: "操作失败，请重试"

    companion object {
        private const val KEY_BASE_URL = "base_url"
        private const val KEY_WORKSPACE = "workspace_id"
        private const val KEY_LAST_TASK = "last_task_id"

        /** SharedPreferences 里每个服务器地址一份通知水位，key 后缀是 baseUrl。 */
        private const val KEY_NOTIF_SEQ = "notif_last_seq_"
        private const val NOTIFY_INTERVAL = 15_000L
    }
}
