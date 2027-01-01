package com.aiteam.mobile.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Checklist
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Flag
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Send
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.aiteam.mobile.AppViewModel
import com.aiteam.mobile.TimeFmt
import com.aiteam.mobile.data.ActivityEventDto
import com.aiteam.mobile.data.ChatMessageDto
import com.aiteam.mobile.data.TaskDto
import com.aiteam.mobile.ui.theme.AiTeamTheme
import com.aiteam.mobile.ui.theme.AppColors
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.min
import kotlin.math.roundToInt

private sealed interface ChatRow {
    data class Day(val key: String, val label: String) : ChatRow
    data class Msg(val index: Int, val message: ChatMessageDto, val firstOfGroup: Boolean) : ChatRow
    data class Pending(val text: String) : ChatRow
    data object Typing : ChatRow
}

/** 右侧「我发过的话」坐标条上的一根横杠。 */
private data class UserAnchor(
    val rowIndex: Int,
    val text: String,
    val time: String,
)

@Composable
fun ChatScreen(
    vm: AppViewModel,
    onBack: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val task = vm.selectedTask
    var showAgents by remember { mutableStateOf(false) }
    var showHistory by remember { mutableStateOf(false) }
    var showStop by remember { mutableStateOf(false) }
    var showConnection by remember { mutableStateOf(false) }
    var showMenu by remember { mutableStateOf(false) }
    var detailEvent by remember { mutableStateOf<ActivityEventDto?>(null) }
    var showPlan by remember(vm.selectedTaskId) { mutableStateOf(false) }

    if (task == null) {
        Box(modifier = Modifier.fillMaxSize().background(colors.bg), contentAlignment = Alignment.Center) {
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                CircularProgressIndicator(color = colors.primary, strokeWidth = 2.5.dp)
                Spacer(Modifier.height(12.dp))
                Text("正在打开会话…", fontSize = 12.5.sp, color = colors.textTertiary)
            }
        }
        return
    }

    if (showPlan) {
        PlanScreen(
            task = task,
            stopping = vm.actionBusy == "plan-stop",
            onBack = { showPlan = false },
            onStopPlan = { vm.stopPlan() },
        )
        return
    }

    Column(modifier = Modifier.fillMaxSize().background(colors.bg)) {
        ChatTopBar(
            task = task,
            running = taskRunning(task),
            onBack = onBack,
            onStop = { showStop = true },
            onMenu = { showMenu = true },
            menuExpanded = showMenu,
            onDismissMenu = { showMenu = false },
            onShowHistory = {
                showMenu = false
                showHistory = true
            },
            onRefresh = {
                showMenu = false
                vm.refreshAll()
            },
            onOpenConnection = {
                showMenu = false
                showConnection = true
            },
            onOpenPlan = {
                showMenu = false
                showPlan = true
            },
        )
        StageStepper(task = task, onOpenPlan = { showPlan = true })
        ChatTabs(
            activeTab = vm.activeTab,
            activeRole = vm.activeRole,
            traceCount = vm.traceTotal,
            onSelectRole = { vm.selectRole(it) },
            onSelectEvents = { vm.setTab(1) },
        )
        Box(modifier = Modifier.weight(1f)) {
            when {
                vm.activeTab == 1 -> TraceTab(
                    vm = vm,
                    onDetail = { detailEvent = it },
                )
                else -> RoleChatTab(
                    vm = vm,
                    task = task,
                    role = vm.activeRole,
                    onShowHistory = { showHistory = true },
                )
            }
        }
        if (vm.activeTab == 0 && vm.activeRole == "pm") {
            Composer(
                vm = vm,
                task = task,
                onAgents = { showAgents = true },
                onStop = { showStop = true },
            )
        }
    }

    if (showAgents) {
        AgentSheet(vm = vm, task = task) { showAgents = false }
    }
    if (showHistory) {
        FullHistorySheet(messages = vm.messages) { showHistory = false }
    }
    if (showConnection) {
        ConnectionSheet(vm = vm) { showConnection = false }
    }
    if (showStop) {
        StopDialog(
            task = task,
            onDismiss = { showStop = false },
            onStop = { target -> vm.stop(target) },
        )
    }
    detailEvent?.let { event ->
        EventDetailSheet(event = event) { detailEvent = null }
    }
}

/* ======================= 顶栏 / 标签 ======================= */

@Composable
private fun ChatTopBar(
    task: TaskDto,
    running: Boolean,
    onBack: () -> Unit,
    onStop: () -> Unit,
    onMenu: () -> Unit,
    menuExpanded: Boolean,
    onDismissMenu: () -> Unit,
    onShowHistory: () -> Unit,
    onRefresh: () -> Unit,
    onOpenConnection: () -> Unit,
    onOpenPlan: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val clipboard = LocalClipboardManager.current
    Column(modifier = Modifier.background(colors.surface)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(58.dp)
                .padding(start = 4.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .clickable(onClick = onBack),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Rounded.ArrowBack,
                    contentDescription = "返回",
                    tint = colors.text,
                    modifier = Modifier.size(21.dp),
                )
            }
            Avatar(
                text = if (task.actor.contains("开发")) "开发" else if (task.actor.contains("测试")) "测试" else "PM",
                color = actorColor(task.actor, colors),
                size = 32.dp,
            )
            Spacer(Modifier.width(9.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = task.title.ifBlank { "新会话" },
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = task.statusLabel,
                        fontSize = 10.5.sp,
                        color = if (running) colors.primary else colors.textTertiary,
                    )
                    if (task.actor.isNotBlank() && task.actor != "无") {
                        Text(" · ${task.actor}", fontSize = 10.5.sp, color = colors.textTertiary)
                    }
                }
            }
            AnimatedVisibility(visible = running) {
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(CircleShape)
                        .background(colors.red.copy(alpha = 0.1f))
                        .clickable(onClick = onStop),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Rounded.Stop,
                        contentDescription = "停止",
                        tint = colors.red,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
            Box {
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(CircleShape)
                        .clickable(onClick = onMenu),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Rounded.MoreHoriz,
                        contentDescription = "更多",
                        tint = colors.textSecondary,
                        modifier = Modifier.size(21.dp),
                    )
                }
                DropdownMenu(
                    expanded = menuExpanded,
                    onDismissRequest = onDismissMenu,
                    containerColor = colors.surface,
                ) {
                    if (task.plan != null && task.plan.steps.isNotEmpty()) {
                        MenuRow("执行清单", Icons.Rounded.Checklist, onOpenPlan, colors)
                    }
                    MenuRow("完整聊天记录", Icons.Rounded.History, onShowHistory, colors)
                    MenuRow(
                        "复制会话 ID",
                        Icons.Rounded.ContentCopy,
                        {
                            clipboard.setText(AnnotatedString(task.id))
                            onDismissMenu()
                        },
                        colors,
                    )
                    MenuRow("刷新", Icons.Rounded.Refresh, onRefresh, colors)
                    MenuRow("连接设置", Icons.Rounded.Settings, onOpenConnection, colors)
                }
            }
        }
        HorizontalDivider(color = colors.divider, thickness = 0.6.dp)
    }
}

@Composable
private fun MenuRow(
    text: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    onClick: () -> Unit,
    colors: AppColors,
) {
    DropdownMenuItem(
        text = { Text(text, fontSize = 13.5.sp, color = colors.text) },
        leadingIcon = {
            Icon(icon, contentDescription = null, tint = colors.textSecondary, modifier = Modifier.size(18.dp))
        },
        onClick = onClick,
    )
}

@Composable
private fun ChatTabs(
    activeTab: Int,
    activeRole: String,
    traceCount: Int,
    onSelectRole: (String) -> Unit,
    onSelectEvents: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.surface)
            .padding(top = 2.dp),
    ) {
        TabItem("PM", activeTab == 0 && activeRole == "pm", Modifier.weight(1f)) { onSelectRole("pm") }
        TabItem("开发", activeTab == 0 && activeRole == "dev", Modifier.weight(1f)) { onSelectRole("dev") }
        TabItem("测试", activeTab == 0 && activeRole == "test", Modifier.weight(1f)) { onSelectRole("test") }
        TabItem(
            text = if (traceCount > 0) "轨迹 · $traceCount" else "轨迹",
            selected = activeTab == 1,
            modifier = Modifier.weight(1f),
        ) { onSelectEvents() }
    }
    HorizontalDivider(color = colors.divider, thickness = 0.6.dp)
}

@Composable
private fun TabItem(
    text: String,
    selected: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    Column(
        modifier = modifier
            .clickable(onClick = onClick)
            .padding(top = 5.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = text,
            fontSize = 13.5.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            color = if (selected) colors.text else colors.textSecondary,
        )
        Spacer(Modifier.height(5.dp))
        Box(
            modifier = Modifier
                .size(width = 22.dp, height = 3.dp)
                .clip(RoundedCornerShape(50))
                .background(if (selected) colors.primary else Color.Transparent),
        )
        Spacer(Modifier.height(4.dp))
    }
}

/* ======================= 聊天 ======================= */

@Composable
private fun ChatTab(
    vm: AppViewModel,
    task: TaskDto,
    onShowHistory: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val rows = remember(vm.messages, vm.pendingText) {
        buildChatRows(vm.messages, vm.pendingText)
    }
    val userAnchors = remember(rows) {
        rows.mapIndexedNotNull { index, row ->
            if (row is ChatRow.Msg && row.message.role == "user") {
                UserAnchor(
                    rowIndex = index,
                    text = row.message.text,
                    time = TimeFmt.clock(row.message.at),
                )
            } else {
                null
            }
        }
    }
    val showTyping = task.chatRunning || vm.sending
    val itemCount = rows.size + if (showTyping) 1 else 0

    val nearBottom by remember {
        derivedStateOf { !listState.canScrollForward }
    }
    var firstScrollDone by remember { mutableStateOf(false) }
    val firstVisibleIndex by remember {
        derivedStateOf { listState.firstVisibleItemIndex }
    }
    var railPreview by remember { mutableStateOf<UserAnchor?>(null) }
    LaunchedEffect(railPreview) {
        if (railPreview != null) {
            delay(1800)
            railPreview = null
        }
    }
    LaunchedEffect(itemCount) {
        if (itemCount == 0) return@LaunchedEffect
        val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
        val closeToEnd = lastVisible >= itemCount - 4 || !listState.canScrollForward
        if (!firstScrollDone) {
            // 先定位到最后一条，再滚过它：最后一条比屏幕还高时（长需求），也要停在底部而不是开头。
            listState.scrollToItem(itemCount - 1)
            listState.scrollBy(100_000f)
            firstScrollDone = true
        } else if (closeToEnd || vm.pendingText != null) {
            listState.animateScrollToItem(itemCount - 1)
            listState.animateScrollBy(100_000f)
        }
    }

    Box(modifier = Modifier.fillMaxSize()) {
        if (itemCount == 0) {
            EmptyChat(task = task, onSuggestion = { vm.updateDraft(it) })
        } else {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize(),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(
                    start = 12.dp,
                    end = if (userAnchors.isNotEmpty()) 54.dp else 12.dp,
                    top = 10.dp,
                    bottom = 14.dp,
                ),
            ) {
                items(rows.size) { index ->
                    when (val row = rows[index]) {
                        is ChatRow.Day -> DayDivider(row.label)
                        is ChatRow.Msg -> {
                            if (row.message.role == "report") {
                                ReportCard(message = row.message)
                            } else {
                                MessageBubble(
                                    message = row.message,
                                    firstOfGroup = row.firstOfGroup,
                                    baseUrl = vm.baseUrl,
                                    taskId = task.id,
                                )
                            }
                        }
                        is ChatRow.Pending -> PendingBubble(text = row.text)
                        ChatRow.Typing -> TypingBubble()
                    }
                }
                if (showTyping) {
                    item { TypingBubble() }
                }
            }
            if (userAnchors.isNotEmpty()) {
                ChatRail(
                    anchors = userAnchors,
                    firstVisibleItemIndex = firstVisibleIndex,
                    modifier = Modifier
                        .align(Alignment.CenterEnd)
                        .fillMaxHeight(),
                    onJump = { anchor ->
                        scope.launch {
                            listState.animateScrollToItem(anchor.rowIndex)
                        }
                    },
                    onPreview = { railPreview = it },
                )
            }
            railPreview?.let { anchor ->
                RailPreviewCard(
                    anchor = anchor,
                    ordinal = userAnchors.indexOf(anchor),
                    total = userAnchors.size,
                    modifier = Modifier
                        .align(Alignment.CenterEnd)
                        .padding(end = 58.dp),
                )
            }
            AnimatedVisibility(
                visible = !nearBottom && itemCount > 2,
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = if (userAnchors.isNotEmpty()) 58.dp else 14.dp, bottom = 12.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(CircleShape)
                        .background(colors.surface)
                        .clickable {
                            scope.launch {
                                listState.animateScrollToItem((itemCount - 1).coerceAtLeast(0))
                                listState.animateScrollBy(100_000f)
                            }
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Rounded.ArrowDownward,
                        contentDescription = "回到最新",
                        tint = colors.textSecondary,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
        if (vm.connected == false) {
            Box(modifier = Modifier.align(Alignment.TopCenter).padding(8.dp)) {
                OfflineBanner(
                    message = vm.refreshError ?: "连接中断",
                    baseUrl = vm.baseUrl,
                    onRetry = { vm.refreshAll() },
                )
            }
        }
    }
}

/**
 * 右侧「我发过的话」坐标条：一根横杠 = 一条用户消息，在整条高度上均匀分布。
 * 点击跳到对应消息，并短暂显示预览；当前视口所在的那条高亮。
 */
@Composable
private fun ChatRail(
    anchors: List<UserAnchor>,
    firstVisibleItemIndex: Int,
    onJump: (UserAnchor) -> Unit,
    onPreview: (UserAnchor) -> Unit,
    modifier: Modifier = Modifier,
) {
    if (anchors.isEmpty()) return
    val colors = AiTeamTheme.colors
    val currentIndex = anchors.indexOfLast { it.rowIndex <= firstVisibleItemIndex }.coerceAtLeast(0)

    BoxWithConstraints(
        modifier = modifier
            .width(48.dp)
            .fillMaxHeight(),
    ) {
        val density = LocalDensity.current
        val heightPx = with(density) { maxHeight.toPx() }
        val bottomPad = with(density) { 18.dp.toPx() }
        val topPad = with(density) { 18.dp.toPx() }
        val usable = (heightPx - topPad - bottomPad).coerceAtLeast(1f)
        val step = if (anchors.size > 1) {
            usable / (anchors.size - 1)
        } else {
            0f
        }

        fun yFor(index: Int): Float =
            heightPx - bottomPad - (anchors.lastIndex - index) * step

        Canvas(
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(anchors, step, heightPx, bottomPad) {
                    detectTapGestures { tap ->
                        val index = if (step <= 0f) {
                            anchors.lastIndex
                        } else {
                            val fromBottom = ((heightPx - bottomPad - tap.y) / step)
                                .roundToInt()
                                .coerceIn(0, anchors.lastIndex)
                            (anchors.lastIndex - fromBottom).coerceIn(0, anchors.lastIndex)
                        }
                        onPreview(anchors[index])
                        onJump(anchors[index])
                    }
                },
        ) {
            val tickWidth = 24.dp.toPx()
            val x = size.width - tickWidth - 6.dp.toPx()
            val minGap = step * 0.6f
            anchors.forEachIndexed { index, _ ->
                val active = index == currentIndex
                val targetHeight = if (active) 5.dp.toPx() else 4.dp.toPx()
                val tickHeight = if (step > 0f) {
                    targetHeight.coerceAtMost(minGap.coerceAtLeast(2.dp.toPx()))
                } else {
                    targetHeight
                }
                drawRoundRect(
                    color = if (active) colors.primary else colors.textTertiary.copy(alpha = 0.4f),
                    topLeft = Offset(x, yFor(index) - tickHeight / 2f),
                    size = Size(tickWidth, tickHeight),
                    cornerRadius = CornerRadius(1.5.dp.toPx(), 1.5.dp.toPx()),
                )
            }
        }
    }
}

@Composable
private fun RailPreviewCard(
    anchor: UserAnchor,
    ordinal: Int,
    total: Int,
    modifier: Modifier = Modifier,
) {
    val colors = AiTeamTheme.colors
    Surface(
        modifier = modifier.widthIn(max = 230.dp),
        color = colors.surface,
        shape = RoundedCornerShape(10.dp),
        border = BorderStroke(1.dp, colors.border),
        shadowElevation = 4.dp,
    ) {
        Column(modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
            Text(
                "第 ${ordinal + 1} / $total 条 · ${anchor.time}",
                fontSize = 9.5.sp,
                color = colors.textTertiary,
            )
            Spacer(Modifier.height(3.dp))
            Text(
                anchor.text.ifBlank { "(图片消息)" },
                fontSize = 11.5.sp,
                lineHeight = 16.sp,
                color = colors.text,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

private fun buildChatRows(messages: List<ChatMessageDto>, pending: String?): List<ChatRow> {    val rows = mutableListOf<ChatRow>()
    var lastDay = ""
    var previousRole = ""
    messages.forEachIndexed { index, message ->
        val dayKey = TimeFmt.dayKey(message.at)
        if (dayKey.isNotEmpty() && dayKey != lastDay) {
            rows += ChatRow.Day(dayKey, TimeFmt.dayLabel(message.at))
            lastDay = dayKey
            previousRole = ""
        }
        rows += ChatRow.Msg(
            index = index,
            message = message,
            firstOfGroup = message.role != "pm" || previousRole != "pm",
        )
        previousRole = message.role
    }
    if (pending != null) rows += ChatRow.Pending(pending)
    return rows
}

@Composable
private fun DayDivider(label: String) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 10.dp),
        horizontalArrangement = Arrangement.Center,
    ) {
        Surface(
            color = colors.surfaceAlt,
            shape = RoundedCornerShape(50),
        ) {
            Text(
                text = label,
                fontSize = 10.5.sp,
                color = colors.textTertiary,
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 3.dp),
            )
        }
    }
}

@Composable
private fun MessageBubble(
    message: ChatMessageDto,
    firstOfGroup: Boolean,
    baseUrl: String = "",
    taskId: String = "",
) {
    val colors = AiTeamTheme.colors
    val isUser = message.role == "user"
    val isEvent = message.role == "event"

    if (isEvent) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 5.dp),
            horizontalArrangement = Arrangement.Center,
        ) {
            Surface(
                color = colors.surfaceAlt,
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.fillMaxWidth(0.9f),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        Icons.Rounded.Info,
                        contentDescription = null,
                        tint = colors.textTertiary,
                        modifier = Modifier.size(13.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(
                        text = message.text,
                        fontSize = 11.5.sp,
                        lineHeight = 17.sp,
                        color = colors.textSecondary,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(TimeFmt.clock(message.at), fontSize = 9.5.sp, color = colors.textTertiary)
                }
            }
        }
        return
    }

    if (isUser) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 4.dp),
            horizontalArrangement = Arrangement.End,
        ) {
            Column(horizontalAlignment = Alignment.End, modifier = Modifier.widthIn(max = 300.dp)) {
                Surface(
                    color = colors.bubbleUser,
                    shape = RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp),
                ) {
                    Text(
                        text = message.text,
                        fontSize = 15.sp,
                        lineHeight = 22.sp,
                        color = Color.White,
                        modifier = Modifier.padding(horizontal = 13.dp, vertical = 10.dp),
                    )
                }
                Spacer(Modifier.height(3.dp))
                Text(
                    text = TimeFmt.clock(message.at),
                    fontSize = 9.5.sp,
                    color = colors.textTertiary,
                    modifier = Modifier.padding(end = 3.dp),
                )
            }
        }
        return
    }

    // PM 回复
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.Top,
    ) {
        if (firstOfGroup) {
            Avatar(text = "PM", color = colors.avatarBlue, size = 30.dp)
        } else {
            Spacer(Modifier.width(30.dp))
        }
        Spacer(Modifier.width(8.dp))
        Column(modifier = Modifier.weight(1f, fill = false)) {
            if (firstOfGroup) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = "PM · 项目经理",
                        fontSize = 10.5.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.textSecondary,
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(TimeFmt.clock(message.at), fontSize = 9.5.sp, color = colors.textTertiary)
                }
                Spacer(Modifier.height(4.dp))
            }
            Surface(
                color = colors.bubblePm,
                shape = RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp),
                border = BorderStroke(1.dp, colors.border),
            ) {
                Text(
                    text = markdownText(message.text, colors, baseSize = 15.sp),
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    color = colors.text,
                    modifier = Modifier.padding(horizontal = 13.dp, vertical = 10.dp),
                )
            }
            // 消息附件（三份文档、原型页面）：文件名芯片，点开用浏览器打开
            if (message.files.isNotEmpty()) {
                Spacer(Modifier.height(6.dp))
                BubbleFiles(files = message.files, baseUrl = baseUrl, taskId = taskId)
            }
        }
    }
}

/** 附件文件名芯片流：项目内 `code:` 文件走 `/api/file/...`，会话文档走任务资源接口。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BubbleFiles(files: List<String>, baseUrl: String, taskId: String) {
    val colors = AiTeamTheme.colors
    val context = LocalContext.current
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        files.forEach { file ->
            val name = file.trimEnd('/').substringAfterLast('/').substringAfterLast('\\')
            Surface(
                color = colors.surfaceAlt,
                shape = RoundedCornerShape(8.dp),
                border = BorderStroke(1.dp, colors.border),
                modifier = Modifier.clickable {
                    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(chatFileUrl(baseUrl, taskId, file)))
                    runCatching { context.startActivity(intent) }
                },
            ) {
                Text(
                    text = name,
                    fontSize = 11.sp,
                    color = colors.textSecondary,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                )
            }
        }
    }
}

/** 附件地址：`code:` 前缀是项目内文件（绝对路径），其余是会话目录相对路径。 */
private fun chatFileUrl(baseUrl: String, taskId: String, file: String): String {
    val root = baseUrl.trimEnd('/')
    if (file.startsWith("code:")) {
        val path = file.removePrefix("code:").replace('\\', '/')
        val encoded = path.split('/').filter { it.isNotEmpty() }.joinToString("/") { segment ->
            java.net.URLEncoder.encode(segment, "UTF-8").replace("%3A", ":").replace("+", "%20")
        }
        return "$root/api/file/$encoded"
    }
    val query = java.net.URLEncoder.encode(file, "UTF-8").replace("+", "%20")
    return "$root/api/tasks/$taskId/file/raw?path=$query"
}

@Composable
private fun PendingBubble(text: String) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.End,
    ) {
        Column(horizontalAlignment = Alignment.End, modifier = Modifier.widthIn(max = 300.dp)) {
            Surface(
                color = colors.bubbleUser.copy(alpha = 0.72f),
                shape = RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp),
            ) {
                Text(
                    text = text,
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    color = Color.White,
                    modifier = Modifier.padding(horizontal = 13.dp, vertical = 10.dp),
                )
            }
            Spacer(Modifier.height(3.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(
                    modifier = Modifier.size(9.dp),
                    strokeWidth = 1.2.dp,
                    color = colors.textTertiary,
                )
                Spacer(Modifier.width(4.dp))
                Text("发送中", fontSize = 9.5.sp, color = colors.textTertiary)
            }
        }
    }
}

@Composable
private fun TypingBubble() {
    val colors = AiTeamTheme.colors
    val transition = rememberInfiniteTransition(label = "typing")
    val phase by transition.animateFloat(
        initialValue = 0f,
        targetValue = 3f,
        animationSpec = infiniteRepeatable(
            animation = tween(900, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "phase",
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 5.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Avatar(text = "PM", color = colors.avatarBlue, size = 30.dp)
        Spacer(Modifier.width(8.dp))
        Surface(
            color = colors.bubblePm,
            shape = RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp),
            border = BorderStroke(1.dp, colors.border),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                repeat(3) { index ->
                    val alpha = if (phase.toInt() % 3 == index) 1f else 0.25f
                    Box(
                        modifier = Modifier
                            .padding(horizontal = 2.dp)
                            .size(6.dp)
                            .alpha(alpha)
                            .clip(CircleShape)
                            .background(colors.textSecondary),
                    )
                }
                Spacer(Modifier.width(8.dp))
                Text("PM 正在思考", fontSize = 10.5.sp, color = colors.textTertiary)
            }
        }
    }
}

@Composable
private fun ReportCard(message: ChatMessageDto) {
    val colors = AiTeamTheme.colors
    var expanded by remember(message.at, message.text.length) { mutableStateOf(false) }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 6.dp),
    ) {
        Surface(
            modifier = Modifier.fillMaxWidth(),
            color = colors.surface,
            shape = RoundedCornerShape(14.dp),
            border = BorderStroke(1.dp, colors.border),
        ) {
            Column {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.orange.copy(alpha = 0.06f))
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        Icons.Rounded.Description,
                        contentDescription = null,
                        tint = colors.orange,
                        modifier = Modifier.size(15.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(
                        "报告快照",
                        fontSize = 11.5.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.orange,
                    )
                    Spacer(Modifier.weight(1f))
                    Text(TimeFmt.clock(message.at), fontSize = 9.5.sp, color = colors.textTertiary)
                }
                Text(
                    text = markdownText(message.text, colors, baseSize = 13.sp),
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                    color = colors.text,
                    maxLines = if (expanded) Int.MAX_VALUE else 6,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                )
                Text(
                    text = if (expanded) "收起" else "展开全文",
                    fontSize = 11.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.primary,
                    modifier = Modifier
                        .padding(start = 12.dp, bottom = 10.dp)
                        .clickable { expanded = !expanded },
                )
            }
        }
    }
}

@Composable
private fun EmptyChat(task: TaskDto, onSuggestion: (String) -> Unit) {
    val colors = AiTeamTheme.colors
    val suggestions = listOf(
        "先帮我理一下这个需求",
        "给我一个实现方案",
        "现在进展到哪了？",
    )
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Spacer(Modifier.height(36.dp))
        Box(
            modifier = Modifier
                .size(64.dp)
                .clip(CircleShape)
                .background(colors.softBlue),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Rounded.SmartToy,
                contentDescription = null,
                tint = colors.primary,
                modifier = Modifier.size(30.dp),
            )
        }
        Spacer(Modifier.height(16.dp))
        Text(
            "和 PM 聊聊你的想法",
            fontSize = 17.sp,
            fontWeight = FontWeight.SemiBold,
            color = colors.text,
        )
        Spacer(Modifier.height(5.dp))
        Text(
            "PM 会判断自己做还是派给开发；需要改代码时会先把任务写成任务书。",
            fontSize = 12.5.sp,
            lineHeight = 18.sp,
            color = colors.textTertiary,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(22.dp))
        suggestions.forEach { suggestion ->
            Surface(
                color = colors.surface,
                shape = RoundedCornerShape(50),
                border = BorderStroke(1.dp, colors.border),
                modifier = Modifier
                    .padding(vertical = 4.dp)
                    .clickable { onSuggestion(suggestion) },
            ) {
                Text(
                    text = suggestion,
                    fontSize = 12.5.sp,
                    color = colors.textSecondary,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                )
            }
        }
        Spacer(Modifier.height(30.dp))
    }
}

/* ======================= 输入区 ======================= */

@Composable
private fun Composer(
    vm: AppViewModel,
    task: TaskDto,
    onAgents: () -> Unit,
    onStop: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    Surface(color = colors.surface) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 12.dp)
                .padding(top = 8.dp, bottom = 8.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(bottom = 7.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AgentChip(
                    role = "PM",
                    cli = task.pmCli,
                    model = task.pmModel,
                    color = colors.avatarBlue,
                    onClick = onAgents,
                )
                AgentChip(
                    role = "开发",
                    cli = task.devCli,
                    model = task.devModel,
                    color = colors.avatarGreen,
                    onClick = onAgents,
                )
                if (taskRunning(task)) {
                    Surface(
                        shape = RoundedCornerShape(50),
                        color = colors.red.copy(alpha = 0.08f),
                        modifier = Modifier.clickable(onClick = onStop),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                Icons.Rounded.Stop,
                                contentDescription = null,
                                tint = colors.red,
                                modifier = Modifier.size(12.dp),
                            )
                            Spacer(Modifier.width(3.dp))
                            Text("停止", fontSize = 10.5.sp, color = colors.red)
                        }
                    }
                }
            }
            Row(verticalAlignment = Alignment.Bottom) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(22.dp))
                        .background(colors.surfaceAlt)
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                ) {
                    if (vm.draft.isEmpty()) {
                        Text(
                            "发消息给 PM…",
                            fontSize = 14.5.sp,
                            color = colors.textTertiary,
                        )
                    }
                    BasicTextField(
                        value = vm.draft,
                        onValueChange = { vm.updateDraft(it) },
                        textStyle = TextStyle(
                            fontSize = 14.5.sp,
                            lineHeight = 21.sp,
                            color = colors.text,
                        ),
                        cursorBrush = androidx.compose.ui.graphics.SolidColor(
                            if (vm.draft.isEmpty()) Color.Transparent else colors.primary,
                        ),
                        maxLines = 5,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Default),
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 22.dp)
                            .padding(0.dp),
                    )
                }
                Spacer(Modifier.width(8.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (taskRunning(task)) {
                        Box(
                            modifier = Modifier
                                .size(40.dp)
                                .clip(CircleShape)
                                .background(colors.red.copy(alpha = 0.1f))
                                .clickable(onClick = onStop),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                Icons.Rounded.Stop,
                                contentDescription = "停止",
                                tint = colors.red,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                        Spacer(Modifier.width(8.dp))
                    }
                    Box(
                        modifier = Modifier
                            .size(42.dp)
                            .clip(CircleShape)
                            .background(if (vm.draft.isNotBlank()) colors.primary else colors.softBlue)
                            .clickable(enabled = vm.draft.isNotBlank() && !vm.sending) { vm.send() },
                        contentAlignment = Alignment.Center,
                    ) {
                        if (vm.sending) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(17.dp),
                                strokeWidth = 2.dp,
                                color = colors.onPrimary,
                            )
                        } else {
                            Icon(
                                Icons.Rounded.Send,
                                contentDescription = "发送",
                                tint = if (vm.draft.isNotBlank()) colors.onPrimary else colors.primary.copy(alpha = 0.5f),
                                modifier = Modifier.size(19.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AgentChip(
    role: String,
    cli: String,
    model: String,
    color: Color,
    onClick: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val shortModel = model.substringAfterLast('/').ifBlank { "默认" }.let {
        if (it.length > 14) it.take(13) + "…" else it
    }
    Surface(
        shape = RoundedCornerShape(50),
        color = colors.surfaceAlt,
        border = BorderStroke(1.dp, colors.border),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(5.dp)
                    .clip(CircleShape)
                    .background(color),
            )
            Spacer(Modifier.width(5.dp))
            Text(
                text = "$role · $cli · $shortModel",
                fontSize = 10.sp,
                color = colors.textSecondary,
                maxLines = 1,
            )
        }
    }
}

/* ======================= 角色会话窗口（PM / 开发 / 测试） ======================= */

private sealed interface RoleDisplayRow {
    val key: String

    data class Base(val item: RoleFeedItem) : RoleDisplayRow {
        override val key: String get() = "base:${item.key}"
    }

    data class StepsHeader(
        val turnKey: String,
        val start: Int,
        val end: Int,
        val total: Int,
        val offset: Int,
        val remote: Boolean,
        val loading: Boolean = false,
    ) : RoleDisplayRow {
        override val key: String get() = "steps-head:$turnKey"
    }

    data class StepRow(
        val turnKey: String,
        val step: TraceStepUi,
        val index: Int,
    ) : RoleDisplayRow {
        override val key: String get() = "step:$turnKey:$index:${step.key}"
    }

    /** 展开的轮次正在按需加载这一页步骤（默认 20 条），或加载失败可重试。 */
    data class StepsLoading(
        val turnKey: String,
        val message: String = "正在加载这一轮的完整步骤…",
        val retryOffset: Int? = null,
    ) : RoleDisplayRow {
        override val key: String get() = "steps-loading:$turnKey"
    }
}

private fun roleDisplayLabel(role: String): String = when (role) {
    "dev" -> "开发"
    "test" -> "测试"
    else -> "PM"
}

@Composable
private fun RoleChatTab(
    vm: AppViewModel,
    task: TaskDto,
    role: String,
    onShowHistory: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val roleLabel = roleDisplayLabel(role)
    val ui = vm.roleFeeds[role]
    val loaded = ui?.loaded == true
    val loading = ui?.loading == true || !loaded
    // PM 的聊天气泡来自 /chat：等首次聊天记录也回来再渲染，避免先拿「只有轮次」的
    // 短列表滚底、随后气泡插入上部把视口顶到旧消息。
    val waitingChat = role == "pm" && !vm.chatLoaded

    if ((loading && !loaded) || waitingChat) {
        // 快照没回来之前只显示骨架屏；命中本地缓存时直接有 feed，不走这里。
        RoleChatSkeleton(roleLabel)
        return
    }
    if (ui?.feed == null) {
        if (ui?.error != null) {
            RoleChatError(
                message = ui.error,
                onRetry = { vm.reloadRole(role) },
            )
        } else {
            RoleChatSkeleton(roleLabel)
        }
        return
    }
    val feedDto = ui.feed

    val pmMessages = if (role == "pm") vm.messages else emptyList()
    val scopeKey = "${task.id}:$role"
    val readyFeed = remember(scopeKey, feedDto, role, pmMessages) {
        buildRoleWindowFeed(role, feedDto, pmMessages)
    }
    var openTurns by remember(scopeKey) { mutableStateOf<Set<String>>(emptySet()) }
    val seenStates = remember(scopeKey) { mutableMapOf<String, String>() }
    val stateSignature = feedDto.turns.joinToString("|") { "${it.id}:${it.state}" }
    LaunchedEffect(scopeKey, stateSignature) {
        val next = openTurns.toMutableSet()
        readyFeed.turns.forEach { turn ->
            val prev = seenStates[turn.key]
            if (turn.state == "running" && prev != "running") {
                next.add(turn.key)
            } else if (turn.state != "running" && prev == "running") {
                next.remove(turn.key)
            }
            seenStates[turn.key] = turn.state
        }
        if (next != openTurns) openTurns = next
    }
    // 展开的轮次若还没拿到步骤页：只拉最后一页 20 条（不是整轮 1209 条）。
    LaunchedEffect(role, openTurns, feedDto, ui.stepWindows) {
        openTurns.forEach { turnId ->
            val turn = feedDto.turns.firstOrNull { it.id == turnId } ?: return@forEach
            if (turn.steps.size >= turn.stepCount) return@forEach
            val win = ui.stepWindows[turnId]
            when {
                // 自动展开/首次进入始终取服务端末尾最新一页（offset=null）：
                // 本地缓存里的 stepCount 可能是半小时前的旧值，不能拿它算页码。
                win == null -> vm.loadTurnSteps(role, turnId, null)
                win.loading || win.error != null -> Unit
                win.total != turn.stepCount && win.offset + win.steps.size >= win.total ->
                    vm.loadTurnSteps(role, turnId, null)
            }
        }
    }

    var localStepOffsets by remember(scopeKey) { mutableStateOf<Map<String, Int>>(emptyMap()) }
    var detailStep by remember { mutableStateOf<TraceStepUi?>(null) }
    var detailLoading by remember { mutableStateOf(false) }
    var detailError by remember { mutableStateOf<String?>(null) }
    val showTyping = role == "pm" && (task.chatRunning || vm.sending)
    val pendingText = if (role == "pm") vm.pendingText else null

    val displayRows = remember(readyFeed, openTurns, localStepOffsets, ui.stepWindows, role) {
        val rows = mutableListOf<RoleDisplayRow>()
        readyFeed.items.forEach { item ->
            rows.add(RoleDisplayRow.Base(item))
            if (item is RoleFeedTurn && openTurns.contains(item.turn.key)) {
                val turn = item.turn
                if (turn.steps.size < turn.stepCount) {
                    // 服务端按 20 条一页返回：只渲染当前页窗口，不把整轮 1209 条拉下来。
                    val win = ui.stepWindows[turn.key]
                    when {
                        win == null || (win.loading && win.steps.isEmpty()) -> rows.add(
                            RoleDisplayRow.StepsLoading(turn.key)
                        )
                        win.error != null && win.steps.isEmpty() -> rows.add(
                            RoleDisplayRow.StepsLoading(
                                turnKey = turn.key,
                                message = "加载步骤失败：${win.error}（点此重试）",
                                retryOffset = win.offset,
                            )
                        )
                        else -> {
                            // 翻页时保留上一页 20 条直到新页返回：列表行数不变，LazyColumn 不跳动。
                            val total = maxOf(win.total, turn.stepCount)
                            val stepUi = win.steps.map { mapStepDtoToUi(role, it) }
                            val start = win.offset
                            val end = start + stepUi.size
                            rows.add(
                                RoleDisplayRow.StepsHeader(
                                    turnKey = turn.key,
                                    start = start,
                                    end = end,
                                    total = total,
                                    offset = win.offset,
                                    remote = true,
                                    loading = win.loading,
                                )
                            )
                            stepUi.forEachIndexed { i, step ->
                                rows.add(RoleDisplayRow.StepRow(turn.key, step, start + i))
                            }
                            if (win.error != null) {
                                rows.add(
                                    RoleDisplayRow.StepsLoading(
                                        turnKey = turn.key,
                                        message = "加载步骤失败：${win.error}（点此重试）",
                                        retryOffset = win.offset,
                                    )
                                )
                            }
                        }
                    }
                    return@forEach
                }
                // 只有轻步骤、没有 tool/thought 的轮次（通常很短）：本地直接分页渲染。
                val steps = turn.steps
                val maxOffset = (steps.size - STEP_WINDOW).coerceAtLeast(0)
                val offset = (localStepOffsets[turn.key] ?: maxOffset).coerceIn(0, maxOffset)
                val end = minOf(steps.size, offset + STEP_WINDOW)
                rows.add(
                    RoleDisplayRow.StepsHeader(
                        turnKey = turn.key,
                        start = offset,
                        end = end,
                        total = steps.size,
                        offset = offset,
                        remote = false,
                    )
                )
                for (index in offset until end) {
                    rows.add(RoleDisplayRow.StepRow(turn.key, steps[index], index))
                }
            }
        }
        rows
    }

    val extraTail = (if (pendingText != null) 1 else 0) + (if (showTyping) 1 else 0)
    val olderOffset = if (feedDto.hasMore) 1 else 0
    val itemCount = displayRows.size + extraTail + olderOffset
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val nearBottom by remember { derivedStateOf { !listState.canScrollForward } }
    var firstScrollDone by remember(scopeKey) { mutableStateOf(false) }
    val firstVisibleIndex by remember { derivedStateOf { listState.firstVisibleItemIndex } }

    LaunchedEffect(scopeKey, itemCount) {
        if (itemCount == 0) return@LaunchedEffect
        if (!firstScrollDone) {
            // 必须等 LazyColumn 真正完成首次布局（totalItemsCount > 0）再跳到底：
            // 在首帧布局前调用 scrollToItem 会被布局初始位置 0 覆盖，页面就停在最顶部。
            var waited = 0
            while (listState.layoutInfo.totalItemsCount == 0 && waited < 90) {
                delay(16)
                waited++
            }
            val lastIndex = (itemCount - 1).coerceAtLeast(0)
            listState.scrollToItem(lastIndex)
            // 同一 item 内可能还有未完整露出的内容，再贴一次底保证最后一行在屏幕内。
            listState.scrollBy(100_000f)
            firstScrollDone = true
        } else {
            val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
            val closeToEnd = lastVisible >= itemCount - 4 || !listState.canScrollForward
            if (closeToEnd || pendingText != null) {
                listState.animateScrollToItem((itemCount - 1).coerceAtLeast(0))
                listState.animateScrollBy(100_000f)
            }
        }
    }

    // 滚到顶部自动拉更早的轮次（也保留顶部按钮可点）；停在底部时不误触发。
    LaunchedEffect(firstVisibleIndex, firstScrollDone, nearBottom, feedDto.hasMore, ui.loadingOlder) {
        if (!firstScrollDone) return@LaunchedEffect
        if (feedDto.hasMore && !ui.loadingOlder && !nearBottom && firstVisibleIndex <= 1) {
            vm.loadOlderTurns(role)
        }
    }

    // 点开工具/思考步骤时才按偏移回读完整内容。
    LaunchedEffect(detailStep?.key) {
        val step = detailStep ?: return@LaunchedEffect
        detailLoading = false
        detailError = null
        if (step.detail == null && step.hasDetail && step.offsets.isNotEmpty()) {
            detailLoading = true
            runCatching { vm.fetchStepDetail(task.id, role, step.offsets) }
                .onSuccess { res ->
                    if (detailStep?.key == step.key) {
                        detailStep = step.copy(
                            detail = res.text.ifBlank { "（无详情内容）" },
                            detailTruncated = res.truncated,
                        )
                    }
                }
                .onFailure { e ->
                    if (detailStep?.key == step.key) detailError = e.message ?: "详情加载失败"
                }
            detailLoading = false
        }
    }

    val userAnchors = remember(displayRows) {
        displayRows.mapIndexedNotNull { index, row ->
            val item = (row as? RoleDisplayRow.Base)?.item
            if (item is RoleFeedBubble && item.bubble.role == "user") {
                UserAnchor(
                    rowIndex = index + olderOffset,
                    text = item.bubble.text,
                    time = item.bubble.time,
                )
            } else {
                null
            }
        }
    }
    var railPreview by remember { mutableStateOf<UserAnchor?>(null) }
    LaunchedEffect(railPreview) {
        if (railPreview != null) {
            delay(1800)
            railPreview = null
        }
    }

    Column(modifier = Modifier.fillMaxSize()) {
        if (feedDto.hasMore) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.surfaceAlt)
                    .padding(horizontal = 12.dp, vertical = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    "记录较大，已只加载最近一段轮次；滑到顶部加载更早的历史",
                    fontSize = 10.5.sp,
                    color = colors.textTertiary,
                )
            }
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (displayRows.isEmpty() && extraTail == 0) {
                if (role == "pm") {
                    EmptyChat(task = task, onSuggestion = { vm.updateDraft(it) })
                } else {
                    RoleEmptyState(roleLabel)
                }
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = androidx.compose.foundation.layout.PaddingValues(
                        start = 12.dp,
                        end = if (userAnchors.isNotEmpty()) 54.dp else 12.dp,
                        top = 8.dp,
                        bottom = 14.dp,
                    ),
                ) {
                    if (feedDto.hasMore) {
                        item(key = "older-turns") {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(vertical = 6.dp)
                                    .clip(RoundedCornerShape(8.dp))
                                    .clickable(enabled = !ui.loadingOlder) { vm.loadOlderTurns(role) }
                                    .padding(vertical = 6.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    if (ui.loadingOlder) "正在加载更早的轮次…" else "加载更早的轮次",
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.Medium,
                                    color = colors.primary,
                                )
                            }
                        }
                    }
                    items(displayRows, key = { it.key }) { row ->
                        when (row) {
                            is RoleDisplayRow.Base -> {
                                when (val item = row.item) {
                                    is RoleFeedDay -> DayDivider(item.label)
                                    is RoleFeedBubble -> RoleBubbleRow(item.bubble, role, vm.baseUrl, task.id)
                                    is RoleFeedNotice -> RoleNoticeRow(item.step)
                                    is RoleFeedTurn -> RoleTurnCard(
                                        turn = item.turn,
                                        open = openTurns.contains(item.turn.key),
                                        onToggle = {
                                            openTurns = if (openTurns.contains(item.turn.key)) {
                                                openTurns - item.turn.key
                                            } else {
                                                openTurns + item.turn.key
                                            }
                                        },
                                    )
                                }
                            }
                            is RoleDisplayRow.StepsHeader -> RoleStepsHeaderRow(
                                header = row,
                                onPage = { newOffset ->
                                    if (row.remote) {
                                        vm.loadTurnSteps(role, row.turnKey, newOffset)
                                    } else {
                                        localStepOffsets = localStepOffsets + (row.turnKey to newOffset)
                                    }
                                },
                            )
                            is RoleDisplayRow.StepRow -> RoleStepRow(
                                step = row.step,
                                onClick = { detailStep = row.step },
                            )
                            is RoleDisplayRow.StepsLoading -> {
                                val retryOffset = row.retryOffset
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .then(
                                            if (retryOffset != null) {
                                                Modifier.clickable {
                                                    vm.loadTurnSteps(role, row.turnKey, retryOffset)
                                                }
                                            } else {
                                                Modifier
                                            }
                                        )
                                        .padding(start = 10.dp, end = 2.dp, top = 4.dp, bottom = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        row.message,
                                        fontSize = 11.sp,
                                        color = if (retryOffset != null) colors.primary else colors.textTertiary,
                                    )
                                }
                            }
                        }
                    }
                    if (pendingText != null) {
                        item(key = "pending") { PendingBubble(text = pendingText) }
                    }
                    if (showTyping) {
                        item(key = "typing") { TypingBubble() }
                    }
                }
                if (userAnchors.isNotEmpty()) {
                    ChatRail(
                        anchors = userAnchors,
                        firstVisibleItemIndex = firstVisibleIndex,
                        modifier = Modifier
                            .align(Alignment.CenterEnd)
                            .fillMaxHeight(),
                        onJump = { anchor ->
                            scope.launch { listState.animateScrollToItem(anchor.rowIndex) }
                        },
                        onPreview = { railPreview = it },
                    )
                }
                railPreview?.let { anchor ->
                    RailPreviewCard(
                        anchor = anchor,
                        ordinal = userAnchors.indexOf(anchor),
                        total = userAnchors.size,
                        modifier = Modifier
                            .align(Alignment.CenterEnd)
                            .padding(end = 58.dp),
                    )
                }
                if (!nearBottom && itemCount > 2) {
                    Box(
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(end = if (userAnchors.isNotEmpty()) 58.dp else 14.dp, bottom = 12.dp)
                            .size(36.dp)
                            .clip(CircleShape)
                            .background(colors.surface)
                            .clickable {
                                scope.launch {
                                    listState.animateScrollToItem((itemCount - 1).coerceAtLeast(0))
                                    listState.animateScrollBy(100_000f)
                                }
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            Icons.Rounded.ArrowDownward,
                            contentDescription = "回到最新",
                            tint = colors.textSecondary,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }

    detailStep?.let { step ->
        TraceStepDetailSheet(
            step = step,
            loading = detailLoading,
            error = detailError,
            onDismiss = { detailStep = null },
        )
    }
}

private const val STEP_WINDOW = 20

@Composable
private fun RoleBubbleRow(bubble: RoleBubbleUi, role: String, baseUrl: String, taskId: String) {
    val colors = AiTeamTheme.colors
    if (bubble.role == "report" && bubble.message != null) {
        ReportCard(bubble.message)
        return
    }
    if (bubble.role == "user") {
        MessageBubble(
            message = ChatMessageDto(role = "user", text = bubble.text, at = bubble.stamp),
            firstOfGroup = true,
            baseUrl = baseUrl,
            taskId = taskId,
        )
        return
    }
    if (role == "pm" && bubble.message != null) {
        MessageBubble(
            message = bubble.message,
            firstOfGroup = true,
            baseUrl = baseUrl,
            taskId = taskId,
        )
        return
    }
    val label = roleDisplayLabel(role)
    val accent = when (role) {
        "dev" -> colors.avatarGreen
        "test" -> colors.avatarOrange
        else -> colors.avatarBlue
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Avatar(text = label, color = accent, size = 30.dp)
        Spacer(Modifier.width(8.dp))
        Column(modifier = Modifier.weight(1f, fill = false)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = when (role) {
                        "dev" -> "开发 · 执行者"
                        "test" -> "测试 · 独立验收"
                        else -> "PM · 项目经理"
                    },
                    fontSize = 10.5.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.textSecondary,
                )
                Spacer(Modifier.width(8.dp))
                Text(bubble.time, fontSize = 9.5.sp, color = colors.textTertiary)
            }
            Spacer(Modifier.height(4.dp))
            Surface(
                color = colors.bubblePm,
                shape = RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp),
                border = BorderStroke(1.dp, colors.border),
            ) {
                Text(
                    text = markdownText(bubble.text, colors, baseSize = 14.5.sp),
                    fontSize = 14.5.sp,
                    lineHeight = 21.sp,
                    color = colors.text,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
                )
            }
        }
    }
}

/** 独立框架通知行：不属于任何轮次的编排事件（交付、启动其他角色等），弱化展示。 */
@Composable
private fun RoleNoticeRow(step: TraceStepUi) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 3.dp, horizontal = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = "框架",
            fontSize = 9.5.sp,
            fontWeight = FontWeight.Medium,
            color = colors.textTertiary,
            modifier = Modifier
                .clip(RoundedCornerShape(4.dp))
                .background(colors.surfaceAlt)
                .padding(horizontal = 5.dp, vertical = 2.dp),
        )
        Spacer(Modifier.width(6.dp))
        Text(
            text = step.text,
            fontSize = 12.sp,
            color = colors.textSecondary,
            modifier = Modifier.weight(1f),
        )
        Spacer(Modifier.width(6.dp))
        Text(step.time, fontSize = 9.5.sp, color = colors.textTertiary)
    }
}

@Composable
private fun RoleTurnCard(
    turn: RoleTurnUi,
    open: Boolean,
    onToggle: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val statusText = when (turn.state) {
        "running" -> "执行中"
        "failed" -> "失败"
        "cancelled" -> "已取消"
        else -> "已完成"
    }
    val statusColor = when (turn.state) {
        "running" -> colors.primary
        "failed" -> colors.red
        "cancelled" -> colors.orange
        else -> colors.green
    }
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        color = colors.surface,
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, colors.border),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(onClick = onToggle)
                .padding(horizontal = 10.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = if (open) "▾" else "▸",
                fontSize = 15.sp,
                color = colors.textTertiary,
                modifier = Modifier.width(14.dp),
            )
            Surface(
                color = statusColor.copy(alpha = 0.12f),
                shape = RoundedCornerShape(50),
            ) {
                Text(
                    text = statusText,
                    fontSize = 9.5.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = statusColor,
                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                )
            }
            Spacer(Modifier.width(7.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = turn.summary,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                    lineHeight = 16.sp,
                    color = colors.text,
                )
                Spacer(Modifier.height(1.dp))
                Text(
                    text = "${turn.time} · ${if (turn.state == "running") "实时追加中" else "点击展开 / 收起"}",
                    fontSize = 9.5.sp,
                    color = colors.textTertiary,
                )
            }
            Spacer(Modifier.width(6.dp))
            Text(
                text = if (open) "收起" else "点击展开",
                fontSize = 10.sp,
                fontWeight = FontWeight.Medium,
                color = colors.primary,
            )
        }
    }
}

@Composable
private fun RoleStepsHeaderRow(
    header: RoleDisplayRow.StepsHeader,
    onPage: (Int) -> Unit,
) {
    val colors = AiTeamTheme.colors
    val maxOffset = (header.total - STEP_WINDOW).coerceAtLeast(0)
    val canOlder = header.offset > 0 && !header.loading
    val canNewer = header.offset < maxOffset && header.end < header.total && !header.loading
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 8.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            val count = header.end - header.start
            Text(
                if (header.total == 0) "本轮无步骤" else "第 ${header.start + 1}–${header.end} / 共 ${header.total} 步",
                fontSize = 10.sp,
                color = colors.textTertiary,
            )
            Spacer(Modifier.weight(1f))
            if (header.total > 0) {
                Text("仅渲染 $count 条", fontSize = 9.5.sp, color = colors.textTertiary)
            }
        }
        if (header.loading || canOlder || canNewer) {
            Spacer(Modifier.height(3.dp))
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (header.loading) {
                    Text(
                        "正在加载这一页步骤…",
                        fontSize = 10.5.sp,
                        color = colors.textTertiary,
                    )
                } else {
                    if (canOlder) {
                        Text(
                            "‹ 更早 $STEP_WINDOW 步",
                            fontSize = 10.5.sp,
                            fontWeight = FontWeight.Medium,
                            color = colors.primary,
                            modifier = Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .clickable { onPage((header.offset - STEP_WINDOW).coerceAtLeast(0)) }
                                .padding(horizontal = 4.dp, vertical = 2.dp),
                        )
                    }
                    Spacer(Modifier.weight(1f))
                    if (canNewer) {
                        if (header.end < maxOffset) {
                            Text(
                                "跳到最新",
                                fontSize = 10.5.sp,
                                fontWeight = FontWeight.Medium,
                                color = colors.primary,
                                modifier = Modifier
                                    .clip(RoundedCornerShape(6.dp))
                                    .clickable { onPage(maxOffset) }
                                    .padding(horizontal = 4.dp, vertical = 2.dp),
                            )
                            Spacer(Modifier.width(8.dp))
                        }
                        Text(
                            "更新 $STEP_WINDOW 条 ›",
                            fontSize = 10.5.sp,
                            fontWeight = FontWeight.Medium,
                            color = colors.primary,
                            modifier = Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .clickable {
                                    onPage(minOf(maxOffset, header.offset + STEP_WINDOW))
                                }
                                .padding(horizontal = 4.dp, vertical = 2.dp),
                        )
                    }
                }
            }
        }
    }
}

private fun stepIconText(step: TraceStepUi): String = when (step.kind) {
    "thought" -> "思"
    "plan" -> "计"
    "brief" -> "规"
    "command" -> "令"
    "notice" -> "事"
    "tool" -> when {
        step.text.startsWith("读取") -> "R"
        step.text.startsWith("写入") || step.text.startsWith("编辑") -> "W"
        step.text.startsWith("执行") -> "⌘"
        else -> "T"
    }
    else -> if (step.agent == "frame") "事" else "·"
}

@Composable
private fun RoleStepRow(step: TraceStepUi, onClick: () -> Unit) {
    val colors = AiTeamTheme.colors
    val tone = when (step.kind) {
        "thought" -> colors.avatarOrange
        "tool" -> when {
            step.text.startsWith("读取") -> colors.avatarBlue
            step.text.startsWith("写入") || step.text.startsWith("编辑") -> colors.avatarGreen
            step.text.startsWith("执行") -> colors.avatarGreen
            else -> colors.textSecondary
        }
        "notice", "brief", "command" -> colors.textTertiary
        "plan" -> colors.primary
        else -> colors.textTertiary
    }
    val clickable = step.detail != null || step.hasDetail
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 10.dp, end = 2.dp, top = 1.dp, bottom = 1.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(colors.surfaceAlt.copy(alpha = 0.55f))
            .clickable(enabled = clickable, onClick = onClick)
            .padding(horizontal = 7.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(20.dp)
                .clip(RoundedCornerShape(6.dp))
                .background(tone.copy(alpha = 0.13f)),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = stepIconText(step),
                fontSize = 9.5.sp,
                fontWeight = FontWeight.SemiBold,
                color = tone,
            )
        }
        Spacer(Modifier.width(7.dp))
        Text(
            text = step.text,
            fontSize = 12.sp,
            lineHeight = 17.sp,
            color = colors.text,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Spacer(Modifier.width(6.dp))
        Text(step.time, fontSize = 9.sp, color = colors.textTertiary)
        if (!step.detail.isNullOrBlank() || step.hasDetail) {
            Spacer(Modifier.width(5.dp))
            Text("详情", fontSize = 9.5.sp, fontWeight = FontWeight.Medium, color = colors.primary)
        }
    }
}

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun TraceStepDetailSheet(
    step: TraceStepUi,
    loading: Boolean,
    error: String?,
    onDismiss: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val clipboard = LocalClipboardManager.current
    val detail = step.detail?.takeIf { it.isNotBlank() } ?: step.text
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        contentColor = colors.text,
        sheetState = state,
        dragHandle = {
            Box(
                modifier = Modifier
                    .padding(top = 10.dp, bottom = 8.dp)
                    .size(width = 36.dp, height = 4.dp)
                    .clip(CircleShape)
                    .background(colors.border),
            )
        },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 18.dp)
                .padding(bottom = 18.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        step.text,
                        fontSize = 16.sp,
                        fontWeight = FontWeight.SemiBold,
                        lineHeight = 22.sp,
                        color = colors.text,
                    )
                    Text(
                        "${if (step.agent == "frame") "调度器" else agentLabel(step.agent)} · ${step.time}",
                        fontSize = 10.5.sp,
                        color = colors.textTertiary,
                    )
                }
                Icon(
                    Icons.Rounded.ContentCopy,
                    contentDescription = "复制",
                    tint = colors.textSecondary,
                    modifier = Modifier
                        .size(34.dp)
                        .clip(CircleShape)
                        .clickable(enabled = !loading && error == null) {
                            clipboard.setText(AnnotatedString(detail))
                        }
                        .padding(8.dp),
                )
            }
            Spacer(Modifier.height(8.dp))
            HorizontalDivider(color = colors.divider)
            Spacer(Modifier.height(8.dp))
            Text(step.detailLabel, fontSize = 10.5.sp, color = colors.textTertiary)
            Spacer(Modifier.height(5.dp))
            when {
                loading -> Text(
                    "正在加载完整内容…",
                    fontSize = 12.sp,
                    color = colors.textTertiary,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
                error != null -> Text(
                    "详情加载失败：$error",
                    fontSize = 12.sp,
                    color = colors.red,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
                else -> Text(
                    text = detail,
                    fontSize = 12.sp,
                    lineHeight = 18.sp,
                    fontFamily = FontFamily.Monospace,
                    color = colors.text,
                    modifier = Modifier
                        .heightIn(max = 420.dp)
                        .verticalScroll(rememberScrollState()),
                )
            }
            if (!loading && error == null && step.detailTruncated) {
                Spacer(Modifier.height(6.dp))
                Text("内容过长，已截断至 64KB", fontSize = 10.sp, color = colors.textTertiary)
            }
        }
    }
}

@Composable
private fun RoleChatSkeleton(roleLabel: String) {
    val colors = AiTeamTheme.colors
    val transition = rememberInfiniteTransition(label = "role-skeleton")
    val alpha by transition.animateFloat(
        initialValue = 0.35f,
        targetValue = 0.8f,
        animationSpec = infiniteRepeatable(
            animation = tween(850, easing = LinearEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "role-skeleton-alpha",
    )
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 14.dp, vertical = 12.dp)
            .alpha(alpha),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        // 右侧用户气泡骨架
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            Box(
                modifier = Modifier
                    .width(220.dp)
                    .height(42.dp)
                    .clip(RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp))
                    .background(colors.border.copy(alpha = 0.75f)),
            )
        }
        // 折叠轨迹卡片骨架
        Surface(
            modifier = Modifier.fillMaxWidth(),
            color = colors.surface,
            shape = RoundedCornerShape(12.dp),
            border = BorderStroke(1.dp, colors.border),
        ) {
            Column(modifier = Modifier.padding(horizontal = 11.dp, vertical = 10.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(18.dp).clip(RoundedCornerShape(6.dp)).background(colors.border))
                    Spacer(Modifier.width(8.dp))
                    Box(Modifier.width(96.dp).height(11.dp).clip(RoundedCornerShape(50)).background(colors.border))
                    Spacer(Modifier.weight(1f))
                    Box(Modifier.width(48.dp).height(10.dp).clip(RoundedCornerShape(50)).background(colors.border))
                }
                Spacer(Modifier.height(10.dp))
                repeat(3) { index ->
                    Row(
                        modifier = Modifier.padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.size(18.dp).clip(RoundedCornerShape(6.dp)).background(colors.border))
                        Spacer(Modifier.width(8.dp))
                        Box(
                            Modifier
                                .fillMaxWidth(if (index == 1) 0.55f else 0.72f)
                                .height(11.dp)
                                .clip(RoundedCornerShape(50))
                                .background(colors.border),
                        )
                    }
                }
            }
        }
        // 左侧 AI 回复骨架
        Row(verticalAlignment = Alignment.Top) {
            Box(Modifier.size(30.dp).clip(RoundedCornerShape(9.dp)).background(colors.border))
            Spacer(Modifier.width(9.dp))
            Column(modifier = Modifier.weight(1f)) {
                Box(Modifier.width(82.dp).height(10.dp).clip(RoundedCornerShape(50)).background(colors.border))
                Spacer(Modifier.height(7.dp))
                Surface(
                    color = colors.surface,
                    shape = RoundedCornerShape(4.dp, 16.dp, 16.dp, 16.dp),
                    border = BorderStroke(1.dp, colors.border),
                ) {
                    Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
                        Box(Modifier.fillMaxWidth(0.9f).height(11.dp).clip(RoundedCornerShape(50)).background(colors.border))
                        Spacer(Modifier.height(7.dp))
                        Box(Modifier.fillMaxWidth(0.68f).height(11.dp).clip(RoundedCornerShape(50)).background(colors.border))
                    }
                }
            }
        }
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            Box(
                modifier = Modifier
                    .width(168.dp)
                    .height(38.dp)
                    .clip(RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp))
                    .background(colors.border.copy(alpha = 0.75f)),
            )
        }
        Text(
            "正在加载${roleLabel}会话轨迹…",
            fontSize = 11.sp,
            color = colors.textTertiary,
            modifier = Modifier.align(Alignment.CenterHorizontally),
        )
    }
}

@Composable
private fun RoleChatError(message: String, onRetry: () -> Unit) {
    val colors = AiTeamTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 24.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text("会话轨迹加载失败", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
        Spacer(Modifier.height(6.dp))
        Text(message, fontSize = 12.sp, lineHeight = 18.sp, color = colors.textTertiary, textAlign = TextAlign.Center)
        Spacer(Modifier.height(12.dp))
        Text(
            "重试",
            fontSize = 12.5.sp,
            fontWeight = FontWeight.Medium,
            color = colors.primary,
            modifier = Modifier
                .clip(RoundedCornerShape(8.dp))
                .clickable(onClick = onRetry)
                .padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}

@Composable
private fun RoleEmptyState(roleLabel: String) {
    val colors = AiTeamTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(top = 48.dp, start = 24.dp, end = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            modifier = Modifier
                .size(64.dp)
                .clip(CircleShape)
                .background(colors.surfaceAlt),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Rounded.Flag,
                contentDescription = null,
                tint = colors.textTertiary,
                modifier = Modifier.size(28.dp),
            )
        }
        Spacer(Modifier.height(14.dp))
        Text("还没有${roleLabel}会话轨迹", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
        Spacer(Modifier.height(5.dp))
        Text(
            "开始执行后，思考与工具调用会按轮折叠显示在这里。",
            fontSize = 12.5.sp,
            lineHeight = 18.sp,
            color = colors.textTertiary,
            textAlign = TextAlign.Center,
        )
    }
}

/* ======================= 执行清单页面 ======================= */

private fun planStatusText(status: String): String = when (status) {
    "completed" -> "已完成"
    "abandoned" -> "已结束（手动）"
    else -> "进行中"
}

private fun stepStatusText(status: String): String = when (status) {
    "done" -> "已完成"
    "doing" -> "进行中"
    "blocked" -> "卡住"
    else -> "待做"
}

private fun stepTone(status: String, colors: com.aiteam.mobile.ui.theme.AppColors): Color = when (status) {
    "done" -> colors.green
    "doing" -> colors.primary
    "blocked" -> colors.orange
    else -> colors.textTertiary
}

@Composable
private fun PlanScreen(
    task: TaskDto,
    stopping: Boolean,
    onBack: () -> Unit,
    onStopPlan: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val plan = task.plan
    var confirmStop by remember { mutableStateOf(false) }

    Column(modifier = Modifier.fillMaxSize().background(colors.bg)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.surface)
                .padding(start = 4.dp, end = 12.dp, top = 4.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .clickable(onClick = onBack),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Rounded.ArrowBack,
                    contentDescription = "返回",
                    tint = colors.text,
                    modifier = Modifier.size(21.dp),
                )
            }
            Spacer(Modifier.width(3.dp))
            Column(modifier = Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        "执行清单",
                        fontSize = 17.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.text,
                    )
                    if (plan != null && plan.steps.isNotEmpty()) {
                        Spacer(Modifier.width(7.dp))
                        val done = plan.steps.count { it.status == "done" }
                        Surface(
                            shape = RoundedCornerShape(50),
                            color = colors.softBlue,
                        ) {
                            Text(
                                "$done/${plan.steps.size}",
                                fontSize = 10.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = colors.primary,
                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                            )
                        }
                    }
                }
                Text(
                    task.title.ifBlank { "新会话" },
                    fontSize = 10.5.sp,
                    color = colors.textTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (plan?.status == "active") {
                Surface(
                    shape = RoundedCornerShape(50),
                    color = colors.red.copy(alpha = 0.08f),
                    border = BorderStroke(1.dp, colors.red.copy(alpha = 0.22f)),
                    modifier = Modifier
                        .clip(RoundedCornerShape(50))
                        .clickable(enabled = !stopping) { confirmStop = true },
                ) {
                    Text(
                        if (stopping) "结束中…" else "结束清单",
                        fontSize = 11.5.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.red,
                        modifier = Modifier.padding(horizontal = 11.dp, vertical = 6.dp),
                    )
                }
            }
        }
        HorizontalDivider(color = colors.divider, thickness = 0.6.dp)

        if (plan == null || plan.steps.isEmpty()) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 28.dp, vertical = 64.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Box(
                    modifier = Modifier
                        .size(66.dp)
                        .clip(CircleShape)
                        .background(colors.softBlue),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Rounded.Checklist,
                        contentDescription = null,
                        tint = colors.primary,
                        modifier = Modifier.size(30.dp),
                    )
                }
                Spacer(Modifier.height(16.dp))
                Text(
                    "当前会话还没有执行清单",
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.text,
                )
                Spacer(Modifier.height(6.dp))
                Text(
                    "遇到复杂任务时，PM 会在派单前把它拆成 3–10 步，写清每一步做完是什么样以及如何验收。",
                    fontSize = 12.5.sp,
                    lineHeight = 19.sp,
                    color = colors.textTertiary,
                    textAlign = TextAlign.Center,
                )
            }
        } else {
            val steps = plan.steps
            val done = steps.count { it.status == "done" }
            val remaining = steps.size - done
            val current = if (plan.status == "active") {
                steps.firstOrNull { it.status == "doing" }
                    ?: steps.firstOrNull { it.status != "done" }
            } else {
                null
            }
            val fraction = if (steps.isEmpty()) 0f else done.toFloat() / steps.size

            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(
                    start = 14.dp,
                    end = 14.dp,
                    top = 14.dp,
                    bottom = 26.dp,
                ),
            ) {
                item(key = "plan-hero") {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        color = colors.softBlue,
                        shape = RoundedCornerShape(18.dp),
                        border = BorderStroke(1.dp, colors.primary.copy(alpha = 0.14f)),
                    ) {
                        Column(modifier = Modifier.padding(16.dp)) {
                            Row(verticalAlignment = Alignment.Top) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        "任务进度",
                                        fontSize = 10.5.sp,
                                        fontWeight = FontWeight.Medium,
                                        color = colors.textSecondary,
                                    )
                                    Spacer(Modifier.height(4.dp))
                                    Row(verticalAlignment = Alignment.Bottom) {
                                        Text(
                                            "$done",
                                            fontSize = 30.sp,
                                            fontWeight = FontWeight.Bold,
                                            color = colors.primary,
                                        )
                                        Text(
                                            " / ${steps.size} 步已完成",
                                            fontSize = 13.sp,
                                            fontWeight = FontWeight.Medium,
                                            color = colors.textSecondary,
                                            modifier = Modifier.padding(bottom = 4.dp),
                                        )
                                    }
                                }
                                val planTone = when (plan.status) {
                                    "completed" -> colors.green
                                    "abandoned" -> colors.orange
                                    else -> colors.primary
                                }
                                Surface(
                                    shape = RoundedCornerShape(50),
                                    color = colors.surface.copy(alpha = 0.82f),
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Box(
                                            modifier = Modifier
                                                .size(6.dp)
                                                .clip(CircleShape)
                                                .background(planTone),
                                        )
                                        Spacer(Modifier.width(5.dp))
                                        Text(
                                            planStatusText(plan.status),
                                            fontSize = 10.5.sp,
                                            fontWeight = FontWeight.SemiBold,
                                            color = planTone,
                                        )
                                    }
                                }
                            }
                            Spacer(Modifier.height(12.dp))
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(8.dp)
                                    .clip(RoundedCornerShape(50))
                                    .background(colors.surface.copy(alpha = 0.9f)),
                            ) {
                                if (done > 0) {
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth(fraction)
                                            .height(8.dp)
                                            .clip(RoundedCornerShape(50))
                                            .background(colors.primary),
                                    )
                                }
                            }
                            Spacer(Modifier.height(8.dp))
                            Text(
                                when {
                                    remaining > 0 -> "还剩 $remaining 步"
                                    plan.status == "completed" -> "全部步骤已完成"
                                    plan.status == "abandoned" -> "清单已手动结束，已完成记录保留"
                                    else -> "等待下一步"
                                },
                                fontSize = 11.sp,
                                color = colors.textSecondary,
                            )
                            if (current != null) {
                                Spacer(Modifier.height(12.dp))
                                Surface(
                                    modifier = Modifier.fillMaxWidth(),
                                    color = colors.surface.copy(alpha = 0.86f),
                                    shape = RoundedCornerShape(12.dp),
                                    border = BorderStroke(1.dp, colors.primary.copy(alpha = 0.15f)),
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 11.dp, vertical = 9.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Box(
                                            modifier = Modifier
                                                .size(24.dp)
                                                .clip(CircleShape)
                                                .background(colors.primary.copy(alpha = 0.13f)),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            Icon(
                                                Icons.Rounded.PlayArrow,
                                                contentDescription = null,
                                                tint = colors.primary,
                                                modifier = Modifier.size(15.dp),
                                            )
                                        }
                                        Spacer(Modifier.width(9.dp))
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                "当前第 ${current.id} 步",
                                                fontSize = 10.sp,
                                                color = colors.textTertiary,
                                            )
                                            Spacer(Modifier.height(1.dp))
                                            Text(
                                                current.title,
                                                fontSize = 13.sp,
                                                fontWeight = FontWeight.SemiBold,
                                                lineHeight = 18.sp,
                                                color = colors.text,
                                                maxLines = 2,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                item(key = "plan-steps-title") {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(top = 18.dp, bottom = 9.dp, start = 2.dp, end = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            "步骤清单",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = colors.text,
                        )
                        Spacer(Modifier.width(7.dp))
                        Text(
                            "共 ${steps.size} 步",
                            fontSize = 10.5.sp,
                            color = colors.textTertiary,
                        )
                        Spacer(Modifier.weight(1f))
                        if (plan.updatedAt.isNotBlank()) {
                            Text(
                                "更新 ${TimeFmt.stamp(plan.updatedAt)}",
                                fontSize = 10.sp,
                                color = colors.textTertiary,
                            )
                        }
                    }
                }
                items(steps.size, key = { index -> "plan-step-${steps[index].id}" }) { index ->
                    PlanStepCard(step = steps[index])
                }
            }
        }
    }

    if (confirmStop) {
        AlertDialog(
            onDismissRequest = { if (!stopping) confirmStop = false },
            containerColor = colors.surface,
            titleContentColor = colors.text,
            textContentColor = colors.textSecondary,
            title = {
                Text("结束这份清单？", fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
            },
            text = {
                Text(
                    "已完成的步骤记录会保留，剩余步骤不再按清单自动推进；之后 PM 仍可重新提交一份新清单。",
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                )
            },
            confirmButton = {
                TextButton(
                    enabled = !stopping,
                    onClick = {
                        confirmStop = false
                        onStopPlan()
                    },
                ) {
                    Text("结束清单", color = colors.red, fontWeight = FontWeight.SemiBold)
                }
            },
            dismissButton = {
                TextButton(enabled = !stopping, onClick = { confirmStop = false }) {
                    Text("取消", color = colors.textSecondary)
                }
            },
        )
    }
}

@Composable
private fun PlanStepCard(step: com.aiteam.mobile.data.PlanStepDto) {
    val colors = AiTeamTheme.colors
    val tone = stepTone(step.status, colors)
    val isDoing = step.status == "doing"
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(bottom = 10.dp),
        color = colors.surface,
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(
            if (isDoing) 1.4.dp else 1.dp,
            if (isDoing) colors.primary.copy(alpha = 0.45f) else colors.border,
        ),
        shadowElevation = if (isDoing) 2.dp else 0.dp,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Box(
                modifier = Modifier
                    .size(28.dp)
                    .clip(CircleShape)
                    .background(tone.copy(alpha = 0.13f)),
                contentAlignment = Alignment.Center,
            ) {
                when (step.status) {
                    "done" -> Icon(
                        Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.green,
                        modifier = Modifier.size(16.dp),
                    )
                    "doing" -> Icon(
                        Icons.Rounded.PlayArrow,
                        contentDescription = null,
                        tint = colors.primary,
                        modifier = Modifier.size(17.dp),
                    )
                    "blocked" -> Text(
                        "!",
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Bold,
                        color = colors.orange,
                    )
                    else -> Text(
                        step.id.toString(),
                        fontSize = 11.5.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.textTertiary,
                    )
                }
            }
            Spacer(Modifier.width(10.dp))
            Column(modifier = Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        "第 ${step.id} 步",
                        fontSize = 10.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.textTertiary,
                    )
                    Spacer(Modifier.weight(1f))
                    Surface(
                        shape = RoundedCornerShape(50),
                        color = tone.copy(alpha = 0.11f),
                    ) {
                        Text(
                            stepStatusText(step.status),
                            fontSize = 9.5.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = tone,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        )
                    }
                }
                Spacer(Modifier.height(4.dp))
                Text(
                    text = step.title,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                    lineHeight = 20.sp,
                    color = colors.text,
                )
                val acceptance = step.acceptance?.trim().orEmpty()
                if (acceptance.isNotEmpty()) {
                    Spacer(Modifier.height(8.dp))
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        color = colors.surfaceAlt,
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(1.dp, colors.divider),
                    ) {
                        Column(modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
                            Text(
                                "验收标准",
                                fontSize = 9.5.sp,
                                fontWeight = FontWeight.Medium,
                                color = colors.textTertiary,
                            )
                            Spacer(Modifier.height(3.dp))
                            Text(
                                acceptance,
                                fontSize = 12.sp,
                                lineHeight = 18.sp,
                                color = colors.textSecondary,
                            )
                        }
                    }
                }
                val metaParts = mutableListOf<String>()
                if (step.reviewNo != null) metaParts.add("依据 REVIEW-${step.reviewNo}.md")
                if (step.devRound != null) metaParts.add("开发第 ${step.devRound} 轮")
                if (step.doneAt != null) metaParts.add("完成于 ${TimeFmt.stamp(step.doneAt)}")
                if (step.note.isNotBlank()) metaParts.add(step.note.trim())
                if (metaParts.isNotEmpty()) {
                    Spacer(Modifier.height(7.dp))
                    Text(
                        metaParts.joinToString(" · "),
                        fontSize = 10.5.sp,
                        lineHeight = 15.sp,
                        color = colors.textTertiary,
                    )
                }
                if (step.evidence.isNotEmpty()) {
                    Spacer(Modifier.height(7.dp))
                    Text(
                        "证据",
                        fontSize = 9.5.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.textTertiary,
                    )
                    Spacer(Modifier.height(3.dp))
                    step.evidence.forEach { item ->
                        Row(
                            modifier = Modifier.padding(vertical = 1.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                Icons.Rounded.Description,
                                contentDescription = null,
                                tint = colors.textTertiary,
                                modifier = Modifier.size(12.dp),
                            )
                            Spacer(Modifier.width(4.dp))
                            Text(
                                item,
                                fontSize = 10.5.sp,
                                lineHeight = 15.sp,
                                color = colors.textSecondary,
                            )
                        }
                    }
                }
            }
        }
    }
}

/* ======================= 轨迹 ======================= */

@Composable
private fun TraceTab(vm: AppViewModel, onDetail: (ActivityEventDto) -> Unit) {
    val colors = AiTeamTheme.colors
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    val events = vm.events
    val itemCount = events.size + 1

    val nearBottom by remember {
        derivedStateOf { !listState.canScrollForward }
    }
    var firstScrollDone by remember { mutableStateOf(false) }
    LaunchedEffect(vm.activeTab, events.size) {
        if (vm.activeTab != 1 || events.isEmpty()) return@LaunchedEffect
        val lastVisible = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
        val closeToEnd = lastVisible >= itemCount - 6 || !listState.canScrollForward
        if (!firstScrollDone) {
            listState.scrollToItem(itemCount - 1)
            firstScrollDone = true
        } else if (closeToEnd) {
            listState.animateScrollToItem(itemCount - 1)
        }
    }
    LaunchedEffect(listState.firstVisibleItemIndex, vm.traceStart, firstScrollDone) {
        if (firstScrollDone && vm.activeTab == 1 && listState.firstVisibleItemIndex <= 1 && vm.traceStart > 0) {
            vm.loadOlderTrace()
        }
    }

    if (events.isEmpty()) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(top = 48.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                modifier = Modifier
                    .size(64.dp)
                    .clip(CircleShape)
                    .background(colors.surfaceAlt),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Rounded.Flag,
                    contentDescription = null,
                    tint = colors.textTertiary,
                    modifier = Modifier.size(28.dp),
                )
            }
            Spacer(Modifier.height(14.dp))
            Text("还没有轨迹", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
            Spacer(Modifier.height(5.dp))
            Text(
                "PM 和开发每做一步都会记录在这里。",
                fontSize = 12.5.sp,
                color = colors.textTertiary,
            )
        }
        return
    }

    Box(modifier = Modifier.fillMaxSize()) {
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize(),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(
                start = 12.dp,
                end = 12.dp,
                top = 8.dp,
                bottom = 20.dp,
            ),
        ) {
            item(key = "trace-header") {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        "共 ${vm.traceTotal} 条事件",
                        fontSize = 10.5.sp,
                        color = colors.textTertiary,
                    )
                    Spacer(Modifier.weight(1f))
                    if (vm.traceLoading) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(12.dp),
                            strokeWidth = 1.5.dp,
                            color = colors.textTertiary,
                        )
                        Spacer(Modifier.width(5.dp))
                        Text("加载更早…", fontSize = 10.5.sp, color = colors.textTertiary)
                    } else if (vm.traceStart > 0) {
                        Text(
                            "加载更早",
                            fontSize = 10.5.sp,
                            color = colors.primary,
                            modifier = Modifier
                                .clip(RoundedCornerShape(8.dp))
                                .clickable { vm.loadOlderTrace() }
                                .padding(horizontal = 6.dp, vertical = 3.dp),
                        )
                    } else {
                        Text("已到最早", fontSize = 10.5.sp, color = colors.textTertiary)
                    }
                }
            }
            items(events.size, key = { index -> events[index].seq ?: index.toLong() }) { index ->
                val event = events[index]
                TraceRow(event = event, onDetail = onDetail)
            }
        }
        if (!nearBottom) {
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = 14.dp, bottom = 12.dp)
                    .size(36.dp)
                    .clip(CircleShape)
                    .background(colors.surface)
                    .clickable {
                        scope.launch { listState.animateScrollToItem(itemCount - 1) }
                    },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Rounded.ArrowDownward,
                    contentDescription = "回到最新",
                    tint = colors.textSecondary,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun TraceRow(event: ActivityEventDto, onDetail: (ActivityEventDto) -> Unit) {
    val colors = AiTeamTheme.colors
    if (event.kind == "stage") {
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 5.dp),
            color = colors.surfaceAlt,
            shape = RoundedCornerShape(10.dp),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    Icons.Rounded.Flag,
                    contentDescription = null,
                    tint = colors.primary,
                    modifier = Modifier.size(13.dp),
                )
                Spacer(Modifier.width(6.dp))
                Text(
                    text = event.text,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.text,
                )
                Spacer(Modifier.weight(1f))
                Pill(
                    text = "阶段",
                    background = colors.softBlue,
                    foreground = colors.primary,
                    fontSize = 9.5.sp,
                )
            }
        }
        return
    }

    val dotColor = when (event.kind) {
        "warn" -> colors.orange
        "error" -> colors.red
        "action" -> agentColor(event.agent, colors)
        "event" -> colors.primary
        else -> colors.textTertiary
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .padding(vertical = 2.dp),
    ) {
        Box(
            modifier = Modifier
                .width(20.dp)
                .fillMaxHeight(),
        ) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = 10.dp)
                    .width(1.dp)
                    .fillMaxHeight()
                    .background(colors.divider),
            )
            Box(
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = 7.dp)
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
        }
        Spacer(Modifier.width(6.dp))
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(vertical = 6.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (!event.agent.isNullOrBlank()) {
                    Pill(
                        text = agentLabel(event.agent),
                        background = agentColor(event.agent, colors).copy(alpha = 0.12f),
                        foreground = agentColor(event.agent, colors),
                        fontSize = 9.5.sp,
                    )
                    Spacer(Modifier.width(6.dp))
                }
                Text(
                    text = TimeFmt.clock(event.at),
                    fontSize = 9.5.sp,
                    color = colors.textTertiary,
                )
                Spacer(Modifier.weight(1f))
                if (event.detail != null) {
                    Text(
                        "详情",
                        fontSize = 10.sp,
                        color = colors.primary,
                        modifier = Modifier
                            .clip(RoundedCornerShape(6.dp))
                            .clickable { onDetail(event) }
                            .padding(horizontal = 5.dp, vertical = 2.dp),
                    )
                }
            }
            Spacer(Modifier.height(2.dp))
            Text(
                text = event.text,
                fontSize = 12.5.sp,
                lineHeight = 18.sp,
                color = when (event.kind) {
                    "error" -> colors.red
                    "warn" -> colors.orange
                    else -> colors.text
                },
            )
        }
    }
}

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
private fun EventDetailSheet(event: ActivityEventDto, onDismiss: () -> Unit) {
    val colors = AiTeamTheme.colors
    val clipboard = LocalClipboardManager.current
    val detail = event.detail ?: event.text
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        contentColor = colors.text,
        sheetState = state,
        dragHandle = {
            Box(
                modifier = Modifier
                    .padding(top = 10.dp, bottom = 8.dp)
                    .size(width = 36.dp, height = 4.dp)
                    .clip(CircleShape)
                    .background(colors.border),
            )
        },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 18.dp)
                .padding(bottom = 18.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("事件详情", fontSize = 17.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
                    Text(
                        listOfNotNull(agentLabel(event.agent), TimeFmt.clock(event.at)).joinToString(" · "),
                        fontSize = 10.5.sp,
                        color = colors.textTertiary,
                    )
                }
                Icon(
                    Icons.Rounded.ContentCopy,
                    contentDescription = "复制",
                    tint = colors.textSecondary,
                    modifier = Modifier
                        .size(34.dp)
                        .clip(CircleShape)
                        .clickable { clipboard.setText(AnnotatedString(detail)) }
                        .padding(8.dp),
                )
            }
            Spacer(Modifier.height(8.dp))
            HorizontalDivider(color = colors.divider)
            Spacer(Modifier.height(10.dp))
            Text(
                text = detail,
                fontSize = 12.sp,
                lineHeight = 18.sp,
                fontFamily = FontFamily.Monospace,
                color = colors.text,
                modifier = Modifier
                    .heightIn(max = 420.dp)
                    .verticalScroll(rememberScrollState()),
            )
        }
    }
}
