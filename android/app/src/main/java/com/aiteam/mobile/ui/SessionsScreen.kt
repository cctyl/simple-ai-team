package com.aiteam.mobile.ui

import androidx.compose.animation.Crossfade
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Business
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.aiteam.mobile.AppViewModel
import com.aiteam.mobile.TimeFmt
import com.aiteam.mobile.data.TaskDto
import com.aiteam.mobile.ui.theme.AiTeamTheme

private enum class SessionFilter(val label: String) {
    All("全部"),
    Running("进行中"),
    Delivered("已交付"),
}

@Composable
fun SessionsScreen(vm: AppViewModel, onOpenConnection: () -> Unit) {
    val colors = AiTeamTheme.colors
    var showWorkspaceSheet by remember { mutableStateOf(false) }
    var filter by remember { mutableStateOf(SessionFilter.All) }
    var showNewSession by remember { mutableStateOf(false) }

    val filtered = when (filter) {
        SessionFilter.All -> vm.visibleTasks
        SessionFilter.Running -> vm.visibleTasks.filter {
            taskRunning(it) || stageIndexOf(it.status) in 1..3
        }
        SessionFilter.Delivered -> vm.visibleTasks.filter { it.status == "delivered" }
    }

    Box(modifier = Modifier.fillMaxSize().background(colors.bg)) {
        Column(modifier = Modifier.fillMaxSize()) {
            SessionsTopBar(vm = vm, onOpenConnection = onOpenConnection)
            if (vm.refreshError != null && vm.connected == false) {
                Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                    OfflineBanner(
                        message = vm.refreshError ?: "",
                        baseUrl = vm.baseUrl,
                        onRetry = { vm.refreshAll() },
                    )
                }
            }
            WorkspaceBar(
                vm = vm,
                onOpenSheet = { showWorkspaceSheet = true },
            )
            FilterRow(filter = filter, onChange = { filter = it })
            Box(modifier = Modifier.weight(1f)) {
                when {
                    vm.initialLoading -> Box(
                        modifier = Modifier.fillMaxSize(),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(color = colors.primary, strokeWidth = 2.5.dp)
                    }
                    filtered.isEmpty() -> {
                        Column(
                            modifier = Modifier.fillMaxSize(),
                            verticalArrangement = Arrangement.Center,
                        ) {
                            EmptyState(
                                title = when {
                                    vm.workspaces.isEmpty() -> "还没有工作区"
                                    filter != SessionFilter.All -> "没有符合条件的会话"
                                    else -> "还没有会话"
                                },
                                subtitle = when {
                                    vm.workspaces.isEmpty() -> "打开电脑上的一个项目目录，就能开始和 PM 聊需求。"
                                    filter != SessionFilter.All -> "换个筛选条件看看，或者直接新建一个会话。"
                                    vm.selectedWorkspaceId != null -> "这个工作区还没有会话，点右下角的「新建」把需求告诉 PM。"
                                    else -> "先选一个工作区，再点右下角的「新建」，把需求告诉 PM。"
                                },
                                action = {
                                    Button(
                                        onClick = {
                                            if (vm.workspaces.isEmpty()) showWorkspaceSheet = true
                                            else showNewSession = true
                                        },
                                        shape = RoundedCornerShape(12.dp),
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = colors.primary,
                                            contentColor = colors.onPrimary,
                                        ),
                                    ) {
                                        Text(
                                            if (vm.workspaces.isEmpty()) "打开目录" else "新建会话",
                                            fontSize = 13.5.sp,
                                            fontWeight = FontWeight.Medium,
                                        )
                                    }
                                },
                            )
                        }
                    }
                    else -> {
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(bottom = 110.dp),
                        ) {
                            items(filtered, key = { it.id }) { task ->
                                SessionRow(
                                    task = task,
                                    workspaceName = vm.workspaces.firstOrNull { it.id == task.workspaceId }?.name
                                        ?: workspaceShortName(task.workDir),
                                    onClick = { vm.openTask(task.id) },
                                )
                                HorizontalDivider(
                                    modifier = Modifier.padding(start = 78.dp, end = 16.dp),
                                    color = colors.divider,
                                    thickness = 0.6.dp,
                                )
                            }
                        }
                    }
                }
            }
        }

        ExtendedFloatingActionButton(
            onClick = {
                if (vm.workspaces.isEmpty()) showWorkspaceSheet = true else showNewSession = true
            },
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .padding(end = 20.dp, bottom = 24.dp),
            containerColor = colors.primary,
            contentColor = colors.onPrimary,
            shape = RoundedCornerShape(18.dp),
            icon = {
                if (vm.creating) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = colors.onPrimary,
                    )
                } else {
                    Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(20.dp))
                }
            },
            text = {
                Text("新建", fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
            },
        )
    }

    if (showWorkspaceSheet) {
        WorkspaceSheet(vm = vm) { showWorkspaceSheet = false }
    }
    if (showNewSession) {
        NewSessionDialog(
            vm = vm,
            onDismiss = { showNewSession = false },
            onCreate = { workspaceId, title ->
                vm.createTask(workspaceId, title)
                showNewSession = false
            },
        )
    }
}

@Composable
private fun SessionsTopBar(vm: AppViewModel, onOpenConnection: () -> Unit) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 8.dp, top = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AppLogo(size = 34.dp)
        Spacer(Modifier.width(10.dp))
        Column(modifier = Modifier.weight(1f)) {
            Text("AI 团队", fontSize = 19.sp, fontWeight = FontWeight.Bold, color = colors.text)
            Text(
                "${vm.workspaces.size} 个工作区 · ${vm.tasks.size} 个会话",
                fontSize = 10.5.sp,
                color = colors.textTertiary,
            )
        }
        Box(
            modifier = Modifier
                .size(34.dp)
                .clip(CircleShape)
                .clickable(onClick = onOpenConnection),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .size(9.dp)
                    .clip(CircleShape)
                    .background(
                        when (vm.connected) {
                            true -> colors.green
                            false -> colors.red
                            null -> colors.textTertiary
                        },
                    ),
            )
        }
        Box(
            modifier = Modifier
                .size(34.dp)
                .clip(CircleShape)
                .clickable(onClick = onOpenConnection),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Rounded.Settings,
                contentDescription = "连接设置",
                tint = colors.textSecondary,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun WorkspaceBar(vm: AppViewModel, onOpenSheet: () -> Unit) {
    val colors = AiTeamTheme.colors
    val name = vm.selectedWorkspace?.name ?: "全部工作区"
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Surface(
            shape = RoundedCornerShape(50),
            color = colors.surface,
            border = androidx.compose.foundation.BorderStroke(1.dp, colors.border),
            modifier = Modifier.clickable(onClick = onOpenSheet),
        ) {
            Row(
                modifier = Modifier.padding(start = 9.dp, end = 7.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    Icons.Rounded.Business,
                    contentDescription = null,
                    tint = colors.primary,
                    modifier = Modifier.size(14.dp),
                )
                Spacer(Modifier.width(5.dp))
                Text(
                    name,
                    fontSize = 12.5.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Spacer(Modifier.width(2.dp))
                Icon(
                    Icons.Rounded.KeyboardArrowDown,
                    contentDescription = "切换工作区",
                    tint = colors.textTertiary,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        Spacer(Modifier.weight(1f))
        Text(
            "${vm.visibleTasks.size} 个会话",
            fontSize = 10.5.sp,
            color = colors.textTertiary,
        )
        Spacer(Modifier.width(4.dp))
        Box(
            modifier = Modifier
                .size(30.dp)
                .clip(CircleShape)
                .clickable { vm.refreshAll() },
            contentAlignment = Alignment.Center,
        ) {
            if (vm.refreshing) {
                CircularProgressIndicator(
                    modifier = Modifier.size(14.dp),
                    strokeWidth = 2.dp,
                    color = colors.primary,
                )
            } else {
                Icon(
                    Icons.Rounded.Refresh,
                    contentDescription = "刷新",
                    tint = colors.textTertiary,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

@Composable
private fun FilterRow(filter: SessionFilter, onChange: (SessionFilter) -> Unit) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp)
            .padding(bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        SessionFilter.entries.forEach { item ->
            val selected = filter == item
            Surface(
                shape = RoundedCornerShape(9.dp),
                color = if (selected) colors.softBlue else Color.Transparent,
                modifier = Modifier.clickable { onChange(item) },
            ) {
                Text(
                    text = item.label,
                    fontSize = 11.5.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                    color = if (selected) colors.primary else colors.textSecondary,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                )
            }
        }
    }
}

@Composable
private fun SessionRow(task: TaskDto, workspaceName: String, onClick: () -> Unit) {
    val colors = AiTeamTheme.colors
    val running = taskRunning(task)
    val badge = when {
        running -> Triple("进行中", colors.softBlue, colors.primary)
        task.status == "delivered" -> Triple("已交付", colors.green.copy(alpha = 0.1f), colors.green)
        task.lastError != null -> Triple("出错", colors.red.copy(alpha = 0.1f), colors.red)
        else -> Triple(task.statusLabel, colors.surfaceAlt, colors.textSecondary)
    }
    val avatarLabel = when {
        task.actor.contains("开发") -> "开发"
        task.actor.contains("测试") -> "测试"
        task.actor.contains("PM") -> "PM"
        else -> workspaceName.take(2).ifBlank { "AI" }
    }
    val subtitle = when {
        task.job != null -> "${task.job.label} · 已 ${TimeFmt.humanDuration(TimeFmt.elapsedSeconds(task.job.startedAt, task.job.elapsedSec))}"
        task.chatRunning -> "PM 正在回复…"
        task.status == "delivered" -> "已交付 · $workspaceName"
        task.actor.isNotBlank() && task.actor != "无" -> "${task.statusLabel} · ${task.actor}"
        else -> "${task.statusLabel} · $workspaceName"
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(start = 16.dp, end = 16.dp, top = 11.dp, bottom = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Avatar(
                text = avatarLabel,
                color = sessionAvatarColor(task, colors),
                size = 46.dp,
            )
            if (running) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .size(13.dp)
                        .clip(CircleShape)
                        .background(colors.surface)
                        .padding(2.dp)
                        .clip(CircleShape)
                        .background(colors.primary),
                )
            }
        }
        Spacer(Modifier.width(14.dp))
        Column(modifier = Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = task.title.ifBlank { "新会话" },
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    text = TimeFmt.listTime(task.updatedAt),
                    fontSize = 10.5.sp,
                    color = colors.textTertiary,
                )
            }
            Spacer(Modifier.height(4.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (running) {
                    PulseDot(color = colors.primary, size = 6.dp)
                    Spacer(Modifier.width(5.dp))
                }
                Text(
                    text = subtitle,
                    fontSize = 12.sp,
                    color = if (running) colors.primary else colors.textSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                Pill(
                    text = badge.first,
                    background = badge.second,
                    foreground = badge.third,
                    fontSize = 10.5.sp,
                )
            }
        }
    }
}

@Composable
private fun NewSessionDialog(
    vm: AppViewModel,
    onDismiss: () -> Unit,
    onCreate: (workspaceId: String, title: String?) -> Unit,
) {
    val colors = AiTeamTheme.colors
    val initialWorkspaceId = remember {
        vm.selectedWorkspaceId?.takeIf { id -> vm.workspaces.any { it.id == id } }
            ?: vm.workspaces.firstOrNull()?.id
    }
    var workspaceId by remember { mutableStateOf(initialWorkspaceId) }
    var title by remember { mutableStateOf("") }
    var workspaceMenu by remember { mutableStateOf(false) }
    val selectedWorkspace = vm.workspaces.firstOrNull { it.id == workspaceId }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        shape = RoundedCornerShape(18.dp),
        title = {
            Text("新建会话", fontSize = 17.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
        },
        text = {
            Column {
                Text("会话工作区", fontSize = 11.5.sp, color = colors.textSecondary)
                Spacer(Modifier.height(6.dp))
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(colors.surfaceAlt)
                        .border(1.dp, colors.border, RoundedCornerShape(12.dp))
                        .clickable { workspaceMenu = !workspaceMenu }
                        .padding(horizontal = 12.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        Icons.Rounded.Business,
                        contentDescription = null,
                        tint = colors.primary,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(8.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = selectedWorkspace?.name ?: "请选择工作区",
                            fontSize = 13.5.sp,
                            fontWeight = FontWeight.Medium,
                            color = if (selectedWorkspace == null) colors.red else colors.text,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = selectedWorkspace?.let {
                                "${it.sessionCount} 个会话 · ${shortPath(it.path, 44)}"
                            } ?: "没有可用工作区",
                            fontSize = 10.sp,
                            color = colors.textTertiary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Icon(
                        Icons.Rounded.KeyboardArrowDown,
                        contentDescription = if (workspaceMenu) "收起工作区" else "选择工作区",
                        tint = colors.textTertiary,
                        modifier = Modifier.size(18.dp),
                    )
                }
                if (workspaceMenu) {
                    Spacer(Modifier.height(8.dp))
                    Surface(
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(1.dp, colors.border, RoundedCornerShape(12.dp)),
                        color = colors.surfaceAlt,
                        shape = RoundedCornerShape(12.dp),
                    ) {
                        LazyColumn(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 190.dp),
                        ) {
                            items(vm.workspaces, key = { it.id }) { workspace ->
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable {
                                            workspaceId = workspace.id
                                            workspaceMenu = false
                                        }
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (workspace.id == workspaceId) {
                                        Icon(
                                            Icons.Rounded.Check,
                                            contentDescription = null,
                                            tint = colors.primary,
                                            modifier = Modifier.size(16.dp),
                                        )
                                    } else {
                                        Spacer(Modifier.size(16.dp))
                                    }
                                    Spacer(Modifier.width(8.dp))
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            workspace.name,
                                            fontSize = 12.5.sp,
                                            fontWeight = FontWeight.Medium,
                                            color = colors.text,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        Text(
                                            shortPath(workspace.path, 52),
                                            fontSize = 9.5.sp,
                                            color = colors.textTertiary,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    Spacer(Modifier.width(6.dp))
                                    Text(
                                        "${workspace.sessionCount} 会话",
                                        fontSize = 9.5.sp,
                                        color = colors.textTertiary,
                                    )
                                }
                                HorizontalDivider(
                                    modifier = Modifier.padding(start = 36.dp),
                                    color = colors.divider,
                                    thickness = 0.6.dp,
                                )
                            }
                        }
                    }
                }
                Spacer(Modifier.height(14.dp))
                Text("会话标题（可留空）", fontSize = 11.5.sp, color = colors.textSecondary)
                Spacer(Modifier.height(6.dp))
                OutlinedTextField(
                    value = title,
                    onValueChange = { title = it },
                    modifier = Modifier.fillMaxWidth(),
                    placeholder = { Text("例如：给官网加一个预约表单", fontSize = 13.sp) },
                    singleLine = true,
                    textStyle = TextStyle(fontSize = 13.5.sp),
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.primary,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.surfaceAlt,
                        unfocusedContainerColor = colors.surfaceAlt,
                    ),
                )
                Spacer(Modifier.height(8.dp))
                Text(
                    "留空时 PM 会用你的第一条消息生成标题。",
                    fontSize = 10.5.sp,
                    color = colors.textTertiary,
                )
            }
        },
        confirmButton = {
            TextButton(
                enabled = workspaceId != null,
                onClick = {
                    workspaceId?.let { id ->
                        onCreate(id, title.trim().ifEmpty { null })
                    }
                },
            ) {
                Text(
                    "创建",
                    color = if (workspaceId != null) colors.primary else colors.textTertiary,
                    fontWeight = FontWeight.SemiBold,
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = colors.textSecondary)
            }
        },
    )
}
