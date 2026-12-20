package com.aiteam.mobile.ui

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
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Flag
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Send
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
        )
        StageStepper(task = task)
        ChatTabs(
            active = vm.activeTab,
            traceCount = vm.traceTotal,
            onChange = { vm.setTab(it) },
        )
        Box(modifier = Modifier.weight(1f)) {
            when (vm.activeTab) {
                1 -> TraceTab(
                    vm = vm,
                    onDetail = { detailEvent = it },
                )
                else -> ChatTab(
                    vm = vm,
                    task = task,
                    onShowHistory = { showHistory = true },
                )
            }
        }
        if (vm.activeTab == 0) {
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
private fun ChatTabs(active: Int, traceCount: Int, onChange: (Int) -> Unit) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.surface)
            .padding(top = 2.dp),
    ) {
        TabItem("聊天", active == 0, Modifier.weight(1f)) { onChange(0) }
        TabItem(
            text = if (traceCount > 0) "轨迹 · $traceCount" else "轨迹",
            selected = active == 1,
            modifier = Modifier.weight(1f),
        ) { onChange(1) }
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
                    end = if (userAnchors.isNotEmpty()) 46.dp else 12.dp,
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
                                MessageBubble(message = row.message, firstOfGroup = row.firstOfGroup)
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
                        .padding(end = 48.dp),
                )
            }
            AnimatedVisibility(
                visible = !nearBottom && itemCount > 2,
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(end = if (userAnchors.isNotEmpty()) 50.dp else 14.dp, bottom = 12.dp),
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
 * 右侧「我发过的话」坐标条：一根横杠 = 一条用户消息，从底部往上堆叠。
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
            .width(40.dp)
            .fillMaxHeight(),
    ) {
        val density = LocalDensity.current
        val heightPx = with(density) { maxHeight.toPx() }
        val bottomPad = with(density) { 6.dp.toPx() }
        val topPad = with(density) { 6.dp.toPx() }
        val usable = (heightPx - topPad - bottomPad).coerceAtLeast(1f)
        val step = if (anchors.size > 1) {
            min(usable / (anchors.size - 1), with(density) { 10.dp.toPx() })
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
            val tickWidth = 16.dp.toPx()
            val x = size.width - tickWidth - 4.dp.toPx()
            anchors.forEachIndexed { index, _ ->
                val active = index == currentIndex
                val tickHeight = if (active) 4.dp.toPx() else 3.dp.toPx()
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
private fun MessageBubble(message: ChatMessageDto, firstOfGroup: Boolean) {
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
        }
    }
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
