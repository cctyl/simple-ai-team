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
import com.aiteam.mobile.data.RoleFeedCache
import com.aiteam.mobile.data.RoleFeedDto
import com.aiteam.mobile.data.RoleStepDetailDto
import com.aiteam.mobile.data.RoleStepDto
import com.aiteam.mobile.data.RoleTurnDto
import com.aiteam.mobile.data.TaskDto
import com.aiteam.mobile.data.WorkspaceDto
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 一轮步骤的一页（默认 20 条）：只在展开/翻页时按 offset 向 /steps 取这一页。 */
data class RoleStepWindow(
    val turnId: String = "",
    val offset: Int = 0,
    val total: Int = 0,
    val steps: List<RoleStepDto> = emptyList(),
    val loading: Boolean = false,
    val error: String? = null,
)

/** 角色窗口状态：服务端 /turns 的分层数据 + 每轮步骤的按 offset 分页窗口。 */
data class RoleFeedUi(
    val feed: RoleFeedDto? = null,
    val loaded: Boolean = false,
    val loading: Boolean = false,
    val loadingOlder: Boolean = false,
    val stepWindows: Map<String, RoleStepWindow> = emptyMap(),
    val error: String? = null,
)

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
    /** 首次聊天记录是否已取回：PM 窗口要等气泡和轮次一起就绪后再做首次滚底。 */
    var chatLoaded by mutableStateOf(false)
        private set
    var events by mutableStateOf<List<ActivityEventDto>>(emptyList())
        private set
    var traceTotal by mutableStateOf(0)
        private set
    var traceStart by mutableStateOf(0)
        private set
    var traceLoading by mutableStateOf(false)
        private set
    /** 0 = 角色会话（PM/开发/测试），1 = 事件时间线。 */
    var activeTab by mutableStateOf(0)
        private set
    /** 当前角色页签：pm / dev / test。 */
    var activeRole by mutableStateOf("pm")
        private set
    /** 各角色的轮次窗口（按 pm/dev/test）；数据来自 /turns 分层接口 + 本地磁盘缓存。 */
    var roleFeeds by mutableStateOf<Map<String, RoleFeedUi>>(emptyMap())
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
    /** 草稿代次：任何编辑/发送/切会话都递增，旧的防抖任务和异步恢复据此自我作废。 */
    private var draftEpoch = 0L
    private var notifyJob: Job? = null
    private var pendingBaseline = 0
    private var lastTaskRestored = false
    /** 当前角色窗口页大小：首屏/翻页只取 3 轮，更早的滚到顶部按需拉。 */
    private val rolePageSize = 3
    private val stepPageSize = 20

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
        chatLoaded = false
        events = emptyList()
        traceTotal = 0
        traceStart = 0
        cancelDraftSave()
        draft = ""
        pendingText = null
        activeTab = 0
        activeRole = "pm"
        roleFeeds = emptyMap()
        pollJob?.cancel()
        // 先同步置为 loading（或命中本地缓存先展示），界面首帧是骨架屏/缓存，不会闪空内容。
        ensureRoleLoaded(id, "pm")
        pollJob = viewModelScope.launch { pollTask(id) }
    }

    fun closeTask() {
        pollJob?.cancel()
        pollJob = null
        selectedTaskId = null
        current = null
        messages = emptyList()
        chatLoaded = false
        cancelDraftSave()
        events = emptyList()
        activeTab = 0
        activeRole = "pm"
        roleFeeds = emptyMap()
        draft = ""
        pendingText = null
    }

    private suspend fun pollTask(id: String) {
        runCatching { loadChat(id) }
        runCatching { loadTraceLatest(id) }
        runCatching { loadDraft(id) }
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
            if (index % 2 == 0 || selectedTask?.job != null) {
                try {
                    refreshTraceTail(id)
                } catch (_: Exception) {
                }
            }
            if (index % 2 == 0) {
                val role = activeRole
                if (roleFeeds[role]?.loaded == true) {
                    try {
                        refreshRoleDelta(id, role)
                    } catch (_: Exception) {
                    }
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
        chatLoaded = true
        val pending = pendingText
        if (pending != null && list.drop(pendingBaseline).any { it.role == "user" && it.text == pending }) {
            pendingText = null
        }
    }

    private fun cancelDraftSave() {
        draftSaveJob?.cancel()
        draftSaveJob = null
        draftEpoch++
    }

    private suspend fun loadDraft(id: String) {
        try {
            val epochAtStart = draftEpoch
            val remote = api.draft(id)
            // 只在打开后用户还没动过输入框时恢复，避免异步 GET 覆盖正在输入的内容。
            if (selectedTaskId == id && draft.isEmpty() && draftEpoch == epochAtStart &&
                remote.text.isNotEmpty()
            ) {
                draft = remote.text
            }
        } catch (_: Exception) {
        }
    }

    fun updateDraft(text: String) {
        draft = text
        val id = selectedTaskId ?: return
        val epoch = ++draftEpoch
        draftSaveJob?.cancel()
        draftSaveJob = viewModelScope.launch {
            delay(700)
            // 触发时再校验一次：期间发送/切换任务/继续编辑都让这个旧快照作废。
            if (epoch != draftEpoch || selectedTaskId != id || draft != text) return@launch
            runCatching { api.saveDraft(id, text) }
        }
    }

    fun send() {
        val id = selectedTaskId ?: return
        val text = draft.trim()
        if (text.isEmpty() || sending) return
        // 先取消挂起的草稿防抖并推进代次：旧快照不会再写回服务端。
        cancelDraftSave()
        val sendEpoch = draftEpoch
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
                // 失败才恢复草稿；若期间用户又输入了新内容则不动。
                if (selectedTaskId == id && draftEpoch == sendEpoch && draft.isEmpty()) {
                    draft = text
                }
                pendingText = null
                notice = messageOf(e)
            } finally {
                sending = false
            }
        }
    }

    fun stopPlan() {
        val id = selectedTaskId ?: return
        if (actionBusy != null) return
        actionBusy = "plan-stop"
        viewModelScope.launch {
            try {
                api.stopPlan(id)
                notice = "执行清单已结束"
                refreshTaskSnapshot(id)
            } catch (e: Exception) {
                notice = messageOf(e)
            } finally {
                actionBusy = null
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

    /* ================= 轨迹 / 角色会话 ================= */

    fun setTab(index: Int) {
        if (activeTab == index) return
        activeTab = index
        if (index == 1) {
            viewModelScope.launch {
                if (events.isEmpty()) loadTraceLatest(selectedTaskId ?: return@launch)
                else runCatching { refreshTraceTail(selectedTaskId ?: return@launch) }
            }
        } else {
            val id = selectedTaskId ?: return
            ensureRoleLoaded(id, activeRole)
        }
    }

    fun reloadRole(role: String = activeRole) {
        val id = selectedTaskId ?: return
        roleFeeds = roleFeeds - role
        ensureRoleLoaded(id, role, force = true)
    }

    /** 切换角色会话页签（PM / 开发 / 测试）；首次切换显示骨架屏（或本地缓存）并按需拉取。 */
    fun selectRole(role: String) {
        if (role != "pm" && role != "dev" && role != "test") return
        activeTab = 0
        if (activeRole == role && roleFeeds[role]?.loaded == true) return
        activeRole = role
        val id = selectedTaskId ?: return
        ensureRoleLoaded(id, role)
    }

    private fun updateRoleFeed(role: String, transform: (RoleFeedUi) -> RoleFeedUi) {
        roleFeeds = roleFeeds + (role to transform(roleFeeds[role] ?: RoleFeedUi()))
    }

    private fun persistRoleFeed(id: String, role: String, feed: RoleFeedDto) {
        val app = getApplication<Application>()
        viewModelScope.launch(Dispatchers.IO) {
            RoleFeedCache.write(app, id, role, feed)
        }
    }

    /** 首次加载：先读本地磁盘缓存秒开（再后台增量刷新），没有缓存才拉首屏。 */
    private fun ensureRoleLoaded(id: String, role: String, force: Boolean = false) {
        val existing = roleFeeds[role]
        if (!force && (existing?.loading == true || existing?.loaded == true)) return
        val app = getApplication<Application>()
        if (!force) {
            val cached = runCatching { RoleFeedCache.read(app, id, role) }.getOrNull()
            if (cached != null) {
                updateRoleFeed(role) {
                    RoleFeedUi(
                        feed = cached,
                        loaded = true,
                        loading = false,
                    )
                }
                viewModelScope.launch {
                    runCatching { refreshRoleDelta(id, role) }
                }
                return
            }
        }
        updateRoleFeed(role) { it.copy(loading = true, error = null) }
        viewModelScope.launch {
            try {
                val feed = api.roleTurns(id, role, limit = rolePageSize)
                if (selectedTaskId != id) return@launch
                updateRoleFeed(role) {
                    RoleFeedUi(
                        feed = feed,
                        loaded = true,
                        loading = false,
                    )
                }
                persistRoleFeed(id, role, feed)
            } catch (e: Exception) {
                if (selectedTaskId != id) return@launch
                updateRoleFeed(role) {
                    it.copy(
                        loaded = true,
                        loading = false,
                        error = messageOf(e),
                    )
                }
            }
        }
    }

    /** 步骤按 id 合并：工具步骤的更新替换原位，新步骤追加，偏移取并集。 */
    private fun mergeStepsById(base: List<RoleStepDto>, incoming: List<RoleStepDto>): List<RoleStepDto> {
        val merged = base.associateBy { it.id }.toMutableMap()
        val order = base.map { it.id }.toMutableList()
        incoming.forEach { step ->
            val old = merged[step.id]
            if (old == null) {
                merged[step.id] = step
                order.add(step.id)
            } else {
                merged[step.id] = step.copy(offsets = (old.offsets + step.offsets).distinct())
            }
        }
        return order.mapNotNull { merged[it] }
    }

    /**
     * 增量轮次合并（afterOffset 响应只含新增条目折出的轮次）：
     * - 同 id 轮次更新步骤等字段；
     * - 增量窗口从运行轮中间开始时（id 不同），并入既有 running 轮，保留其身份与累计步数；
     * - 其余轮次按 startOffset 顺序追加。
     */
    private fun lightSteps(steps: List<RoleStepDto>): List<RoleStepDto> =
        steps.filter { it.kind != "tool" && it.kind != "thought" }

    private fun summaryFor(state: String, startAt: String, endAt: String?, count: Int): String {
        if (state == "running") return "已 $count 步"
        val start = TimeFmt.parse(startAt)
        val end = TimeFmt.parse(endAt)
        val elapsed = if (start != null && end != null && !end.isBefore(start)) {
            val sec = java.time.Duration.between(start, end).seconds.coerceAtLeast(0)
            val h = sec / 3600
            val m = (sec % 3600) / 60
            val r = sec % 60
            when {
                h > 0 -> "$h 小时 $m 分 $r 秒"
                m > 0 -> "$m 分 $r 秒"
                else -> "$r 秒"
            }
        } else ""
        val parts = mutableListOf<String>()
        if (count > 0) parts.add("$count 步")
        if (elapsed.isNotEmpty()) parts.add("用时 $elapsed")
        return parts.joinToString(" · ").ifEmpty { "本轮无步骤" }
    }

    /**
     * 增量轮次合并（afterOffset 响应只含游标之后的新条目折出的轮次）：
     * - `partial=false`：服务端给了完整轮次（同 id 或新轮），整体以服务端为准；
     * - `partial=true`：游标落在轮内，这是既有轮次的续写片段，按步骤 id 并入并累计步数。
     */
    private fun mergeFeedDelta(current: RoleFeedDto, delta: RoleFeedDto): RoleFeedDto {
        val turns = current.turns.toMutableList()
        delta.turns.forEachIndexed { position, incoming ->
            val incomingIds = incoming.steps.map { it.id }.distinct()
            val same = turns.indexOfFirst { it.id == incoming.id }
            if (same >= 0) {
                val old = turns[same]
                if (incoming.partial) {
                    val known = (old.knownStepIds + old.steps.map { it.id }).toSet()
                    val newUnique = incomingIds.count { it !in known }
                    val count = old.stepCount + newUnique
                    val endAt = incoming.endAt ?: old.endAt
                    turns[same] = incoming.copy(
                        id = old.id,
                        startAt = old.startAt,
                        startOffset = old.startOffset,
                        endAt = endAt,
                        stepCount = count,
                        summary = summaryFor(incoming.state, old.startAt, endAt, count),
                        steps = mergeStepsById(old.steps, lightSteps(incoming.steps)),
                        partial = false,
                        knownStepIds = (known + incomingIds).toList(),
                    )
                } else {
                    // 完整轮次（服务端权威值）：整轮替换，不再 maxOf 冻结旧计数。
                    turns[same] = incoming.copy(
                        steps = lightSteps(incoming.steps),
                        partial = false,
                        knownStepIds = incomingIds,
                    )
                }
                return@forEachIndexed
            }
            if (incoming.partial && position == 0) {
                val running = turns.indexOfFirst { it.state == "running" }
                if (running >= 0) {
                    val old = turns[running]
                    val known = (old.knownStepIds + old.steps.map { it.id }).toSet()
                    val newUnique = incomingIds.count { it !in known }
                    val count = old.stepCount + newUnique
                    val endAt = incoming.endAt ?: old.endAt
                    turns[running] = incoming.copy(
                        id = old.id,
                        startAt = old.startAt,
                        startOffset = old.startOffset,
                        endAt = endAt,
                        stepCount = count,
                        summary = summaryFor(incoming.state, old.startAt, endAt, count),
                        steps = mergeStepsById(old.steps, lightSteps(incoming.steps)),
                        partial = false,
                        knownStepIds = (known + incomingIds).toList(),
                    )
                    return@forEachIndexed
                }
            }
            turns.add(
                incoming.copy(
                    steps = lightSteps(incoming.steps),
                    partial = false,
                    knownStepIds = incomingIds,
                )
            )
        }
        val bubbles = current.bubbles.toMutableList()
        delta.bubbles.forEach { bubble ->
            if (bubbles.none { it.id == bubble.id }) bubbles.add(bubble)
        }
        val notices = current.notices.toMutableList()
        delta.notices.forEach { notice ->
            if (notices.none { it.id == notice.id }) notices.add(notice)
        }
        return current.copy(
            turns = turns.sortedBy { it.startOffset },
            bubbles = bubbles.sortedBy { it.at },
            notices = notices.sortedBy { it.at },
            endOffset = maxOf(current.endOffset, delta.endOffset),
        )
    }

    /** 增量刷新：afterOffset 只回新增条目折出的轮次/气泡（无变化时响应约百字节）。 */
    private suspend fun refreshRoleDelta(id: String, role: String) {
        val existing = roleFeeds[role] ?: return
        if (!existing.loaded || existing.loading) return
        val currentFeed = existing.feed ?: return
        val delta = api.roleTurns(
            id,
            role,
            limit = 15,
            afterOffset = currentFeed.endOffset,
        )
        if (selectedTaskId != id) return
        val latest = roleFeeds[role] ?: return
        val latestFeed = latest.feed ?: return
        if (delta.endOffset < latestFeed.endOffset) {
            // 会话文件被轮换（新会话）：游标回退，整页重拉。
            reloadRole(role)
            return
        }
        val merged = mergeFeedDelta(latestFeed, delta)
        if (merged == latestFeed) return
        updateRoleFeed(role) { it.copy(feed = merged, loaded = true, error = null) }
        persistRoleFeed(id, role, merged)
    }

    /** 向上翻更早的轮次：beforeOffset 取更早一页（3 轮），头部插入。 */
    fun loadOlderTurns(role: String = activeRole) {
        val id = selectedTaskId ?: return
        val existing = roleFeeds[role] ?: return
        val currentFeed = existing.feed ?: return
        if (existing.loadingOlder || !currentFeed.hasMore) return
        updateRoleFeed(role) { it.copy(loadingOlder = true) }
        viewModelScope.launch {
            try {
                val older = api.roleTurns(
                    id,
                    role,
                    limit = rolePageSize,
                    beforeOffset = currentFeed.windowStart,
                )
                if (selectedTaskId != id) return@launch
                val latest = roleFeeds[role]?.feed ?: return@launch
                val turns = (older.turns + latest.turns).distinctBy { it.id }.sortedBy { it.startOffset }
                val bubbles = (latest.bubbles + older.bubbles).distinctBy { it.id }.sortedBy { it.at }
                val notices = (latest.notices + older.notices).distinctBy { it.id }.sortedBy { it.at }
                val merged = latest.copy(
                    turns = turns,
                    bubbles = bubbles,
                    notices = notices,
                    windowStart = older.windowStart,
                    reachedStart = older.reachedStart,
                    hasMore = older.hasMore,
                )
                updateRoleFeed(role) {
                    it.copy(feed = merged, loadingOlder = false)
                }
                persistRoleFeed(id, role, merged)
            } catch (e: Exception) {
                if (selectedTaskId != id) return@launch
                updateRoleFeed(role) { it.copy(loadingOlder = false) }
                notice = messageOf(e)
            }
        }
    }

    /**
     * 展开某轮 / 翻步骤页：只向 /steps 要一页（默认 20 条），不再一次下载整轮上千步。
     * 页面数据存在 stepWindows 里，不写进 feed 缓存（缓存保持轻量）。
     *
     * `offset == null` 表示「取轮次末尾最新一页」：请求不带 offset，让后端按实际总步数
     * 计算最后一页。不能用缓存里的旧 stepCount 算 offset——杀进程半小时后缓存可能停在
     * 72 步，实际已经 832 步，按旧计数算出的 22 会把用户锁在旧页并被迫反复点更新。
     */
    fun loadTurnSteps(role: String, turnId: String, offset: Int?) {
        val id = selectedTaskId ?: return
        val existing = roleFeeds[role] ?: return
        val currentFeed = existing.feed ?: return
        val turn = currentFeed.turns.firstOrNull { it.id == turnId } ?: return
        val previous = existing.stepWindows[turnId]
        if (previous?.loading == true) return
        if (previous != null && !previous.loading && previous.error == null &&
            previous.total == turn.stepCount && previous.steps.isNotEmpty() &&
            (if (offset == null) {
                previous.offset + previous.steps.size >= previous.total
            } else {
                previous.offset == offset.coerceAtLeast(0)
            })
        ) return
        val safeOffset = offset?.coerceAtLeast(0)
        updateRoleFeed(role) {
            it.copy(
                stepWindows = it.stepWindows + (turnId to RoleStepWindow(
                    turnId = turnId,
                    offset = previous?.offset ?: safeOffset ?: 0,
                    total = maxOf(turn.stepCount, it.stepWindows[turnId]?.total ?: turn.stepCount),
                    steps = previous?.steps ?: emptyList(),
                    loading = true,
                    error = null,
                ))
            )
        }
        viewModelScope.launch {
            try {
                val page = api.roleTurnSteps(id, role, turnId, safeOffset, limit = stepPageSize)
                if (selectedTaskId != id) return@launch
                val latest = roleFeeds[role] ?: return@launch
                val latestFeed = latest.feed ?: return@launch
                // 服务端是步数/分页的权威：不再拿旧 turn.stepCount 做 maxOf 冻结错误计数。
                val total = page.stepCount
                val oldTurn = latestFeed.turns.firstOrNull { it.id == turnId }
                if (safeOffset != null && page.steps.isEmpty() && total > 0 && safeOffset >= total) {
                    // 旧缓存计数偏大导致 offset 越界：按权威 total 重取最后一页。
                    val reconciled = latestFeed.copy(
                        turns = latestFeed.turns.map { item ->
                            if (item.id == turnId) {
                                item.copy(
                                    stepCount = total,
                                    summary = summaryFor(item.state, item.startAt, item.endAt, total),
                                    partial = false,
                                )
                            } else item
                        },
                    )
                    updateRoleFeed(role) {
                        it.copy(
                            feed = reconciled,
                            stepWindows = it.stepWindows + (turnId to RoleStepWindow(
                                turnId = turnId,
                                offset = previous?.offset ?: safeOffset,
                                total = total,
                                steps = emptyList(),
                                loading = false,
                            )),
                        )
                    }
                    loadTurnSteps(role, turnId, null)
                    return@launch
                }
                // 不带 offset 时后端返回最后一页；响应不带 page offset，用 total - 本页条数反推。
                val resolvedOffset = safeOffset ?: (total - page.steps.size).coerceAtLeast(0)
                val replacedSteps = oldTurn != null && oldTurn.steps.size > total
                val reconciled = latestFeed.copy(
                    turns = latestFeed.turns.map { item ->
                        if (item.id != turnId) item
                        else if (item.stepCount != total || replacedSteps) {
                            item.copy(
                                stepCount = total,
                                summary = summaryFor(item.state, item.startAt, item.endAt, total),
                                steps = if (replacedSteps) page.steps else item.steps,
                                knownStepIds = if (replacedSteps) page.steps.map { it.id } else item.knownStepIds,
                                partial = false,
                            )
                        } else item
                    },
                )
                updateRoleFeed(role) {
                    it.copy(
                        feed = reconciled,
                        stepWindows = it.stepWindows + (turnId to RoleStepWindow(
                            turnId = turnId,
                            offset = resolvedOffset,
                            total = total,
                            steps = page.steps,
                            loading = false,
                        )),
                    )
                }
            } catch (e: Exception) {
                if (selectedTaskId != id) return@launch
                updateRoleFeed(role) {
                    val old = it.stepWindows[turnId]
                    it.copy(
                        stepWindows = it.stepWindows + (turnId to RoleStepWindow(
                            turnId = turnId,
                            offset = old?.offset ?: safeOffset ?: 0,
                            total = old?.total ?: turn.stepCount,
                            steps = old?.steps ?: emptyList(),
                            loading = false,
                            error = messageOf(e),
                        ))
                    )
                }
            }
        }
    }

    /** 点开工具/思考步骤时按需取详情（64KB 上限，后端按偏移回读原文件）。 */
    suspend fun fetchStepDetail(id: String, role: String, offsets: List<Long>): RoleStepDetailDto =
        api.roleStepDetail(id, role, offsets)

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
        if (ordered != events) events = ordered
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
        activeTab = 0
        activeRole = "pm"
        roleFeeds = emptyMap()
        RoleFeedCache.clear(getApplication())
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
