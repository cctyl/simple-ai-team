package com.aiteam.mobile.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Business
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.aiteam.mobile.AppViewModel
import com.aiteam.mobile.TimeFmt
import com.aiteam.mobile.data.ChatMessageDto
import com.aiteam.mobile.data.TaskDto
import com.aiteam.mobile.ui.theme.AiTeamTheme

private val CliOptions = listOf(
    "pi" to "pi",
    "codebuddy" to "CodeBuddy",
    "opencode" to "OpenCode",
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceSheet(vm: AppViewModel, onDismiss: () -> Unit) {
    val colors = AiTeamTheme.colors
    var path by remember { mutableStateOf("") }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        contentColor = colors.text,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 20.dp),
        ) {
            Text("切换工作区", fontSize = 18.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
            Spacer(Modifier.height(4.dp))
            Text(
                "工作区是电脑上的项目目录，会话与文档都保存在该目录的 .ai-team 下",
                fontSize = 12.sp,
                color = colors.textTertiary,
            )
            Spacer(Modifier.height(12.dp))
            LazyColumn(modifier = Modifier.heightIn(max = 300.dp)) {
                item {
                    WorkspaceRow(
                        name = "全部工作区",
                        path = "查看所有项目的会话",
                        count = vm.tasks.size,
                        selected = vm.selectedWorkspaceId == null,
                        onClick = {
                            vm.selectWorkspace(null)
                            onDismiss()
                        },
                    )
                }
                items(vm.workspaces, key = { it.id }) { workspace ->
                    WorkspaceRow(
                        name = workspace.name,
                        path = workspace.path,
                        count = workspace.sessionCount,
                        selected = vm.selectedWorkspaceId == workspace.id,
                        onClick = {
                            vm.selectWorkspace(workspace.id)
                            onDismiss()
                        },
                    )
                }
            }
            Spacer(Modifier.height(12.dp))
            HorizontalDivider(color = colors.divider)
            Spacer(Modifier.height(14.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    imageVector = Icons.Rounded.FolderOpen,
                    contentDescription = null,
                    tint = colors.textSecondary,
                    modifier = Modifier.size(17.dp),
                )
                Spacer(Modifier.width(6.dp))
                Text("打开新目录", fontSize = 13.5.sp, fontWeight = FontWeight.Medium, color = colors.text)
            }
            Spacer(Modifier.height(8.dp))
            OutlinedTextField(
                value = path,
                onValueChange = { path = it },
                modifier = Modifier.fillMaxWidth(),
                placeholder = {
                    Text(
                        "电脑上的绝对路径，如 D:\\project\\my-app",
                        fontSize = 12.5.sp,
                        color = colors.textTertiary,
                    )
                },
                singleLine = true,
                textStyle = androidx.compose.ui.text.TextStyle(fontSize = 13.5.sp),
                shape = RoundedCornerShape(12.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.primary,
                    unfocusedBorderColor = colors.border,
                    focusedContainerColor = colors.surfaceAlt,
                    unfocusedContainerColor = colors.surfaceAlt,
                ),
            )
            Spacer(Modifier.height(10.dp))
            Button(
                onClick = { vm.openWorkspacePath(path) { ok -> if (ok) onDismiss() } },
                modifier = Modifier.fillMaxWidth().height(44.dp),
                enabled = path.isNotBlank() && vm.actionBusy == null,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
            ) {
                if (vm.actionBusy == "workspace") {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = colors.onPrimary,
                    )
                } else {
                    Text("打开目录", fontSize = 14.sp, fontWeight = FontWeight.Medium)
                }
            }
        }
    }
}

@Composable
private fun WorkspaceRow(
    name: String,
    path: String,
    count: Int,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(if (selected) colors.softBlue else Color.Transparent)
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(36.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(if (selected) colors.primary.copy(alpha = 0.14f) else colors.surfaceAlt),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Rounded.Business,
                contentDescription = null,
                tint = if (selected) colors.primary else colors.textSecondary,
                modifier = Modifier.size(18.dp),
            )
        }
        Spacer(Modifier.width(10.dp))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                name,
                fontSize = 14.sp,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                color = if (selected) colors.primary else colors.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                path,
                fontSize = 11.sp,
                color = colors.textTertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Spacer(Modifier.width(8.dp))
        Text("$count 会话", fontSize = 11.sp, color = colors.textTertiary)
        if (selected) {
            Spacer(Modifier.width(6.dp))
            Icon(
                imageVector = Icons.Rounded.Check,
                contentDescription = null,
                tint = colors.primary,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
private fun SheetHandle() {
    val colors = AiTeamTheme.colors
    Box(
        modifier = Modifier
            .padding(top = 10.dp, bottom = 8.dp)
            .size(width = 36.dp, height = 4.dp)
            .clip(CircleShape)
            .background(colors.border),
    )
}

/* ======================= Agent / 模型 ======================= */

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentSheet(vm: AppViewModel, task: TaskDto, onDismiss: () -> Unit) {
    val colors = AiTeamTheme.colors
    var expanded by remember { mutableStateOf("pm") }
    LaunchedEffect(expanded, task.pmCli, task.devCli, task.testCli) {
        when (expanded) {
            "pm" -> vm.loadModels(task.pmCli)
            "dev" -> vm.loadModels(task.devCli)
            "test" -> vm.loadModels(task.testCli)
        }
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        contentColor = colors.text,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 620.dp)
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 16.dp),
        ) {
            Text("模型与 Agent", fontSize = 18.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
            Spacer(Modifier.height(3.dp))
            Text(
                "模型随时可改，下一轮执行生效；Agent 只在会话未执行时才能切换",
                fontSize = 11.5.sp,
                color = colors.textTertiary,
            )
            Spacer(Modifier.height(10.dp))
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                RoleCard(
                    key = "pm",
                    name = "PM · 项目经理",
                    subtitle = "写文档、派单、检查与汇报",
                    cli = task.pmCli,
                    model = task.pmModel,
                    locked = task.agentsLocked,
                    expanded = expanded == "pm",
                    busy = vm.actionBusy == "agent",
                    loading = vm.modelLoading.contains(task.pmCli),
                    models = vm.modelsByCli[task.pmCli].orEmpty(),
                    onExpand = { expanded = if (expanded == "pm") "" else "pm" },
                    onCli = { cli -> vm.updateAgent("pm", cli = cli) },
                    onModel = { model -> vm.updateAgent("pm", model = model) },
                    onLoadModels = { vm.loadModels(task.pmCli, force = true) },
                    colors = colors,
                )
                RoleCard(
                    key = "dev",
                    name = "开发 · 实现者",
                    subtitle = "在项目目录里改代码",
                    cli = task.devCli,
                    model = task.devModel,
                    locked = task.agentsLocked,
                    expanded = expanded == "dev",
                    busy = vm.actionBusy == "agent",
                    loading = vm.modelLoading.contains(task.devCli),
                    models = vm.modelsByCli[task.devCli].orEmpty(),
                    onExpand = { expanded = if (expanded == "dev") "" else "dev" },
                    onCli = { cli -> vm.updateAgent("dev", cli = cli) },
                    onModel = { model -> vm.updateAgent("dev", model = model) },
                    onLoadModels = { vm.loadModels(task.devCli, force = true) },
                    colors = colors,
                )
                RoleCard(
                    key = "test",
                    name = "测试 · 独立验收",
                    subtitle = "默认跟随开发，可单独配置",
                    cli = task.testCli,
                    model = task.testModel,
                    locked = task.agentsLocked,
                    expanded = expanded == "test",
                    busy = vm.actionBusy == "agent",
                    loading = vm.modelLoading.contains(task.testCli),
                    models = vm.modelsByCli[task.testCli].orEmpty(),
                    onExpand = { expanded = if (expanded == "test") "" else "test" },
                    onCli = { cli -> vm.updateAgent("test", cli = cli) },
                    onModel = { model -> vm.updateAgent("test", model = model) },
                    onLoadModels = { vm.loadModels(task.testCli, force = true) },
                    colors = colors,
                )
            }
        }
    }
}

@Composable
private fun RoleCard(
    key: String,
    name: String,
    subtitle: String,
    cli: String,
    model: String,
    locked: Boolean,
    expanded: Boolean,
    busy: Boolean,
    loading: Boolean,
    models: List<com.aiteam.mobile.data.ModelDto>,
    onExpand: () -> Unit,
    onCli: (String) -> Unit,
    onModel: (String) -> Unit,
    onLoadModels: () -> Unit,
    colors: com.aiteam.mobile.ui.theme.AppColors,
) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.surfaceAlt,
        border = androidx.compose.foundation.BorderStroke(1.dp, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(onClick = onExpand),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(name, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
                    Text(
                        subtitle,
                        fontSize = 11.sp,
                        color = colors.textTertiary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Spacer(Modifier.width(8.dp))
                Pill(
                    text = "${cli.ifEmpty { "?" }} · ${
                        model.substringAfterLast('/').ifBlank { "默认模型" }
                    }",
                    modifier = Modifier.widthIn(max = 150.dp),
                    background = colors.surface,
                    foreground = colors.textSecondary,
                    fontSize = 10.5.sp,
                )
            }
            if (!expanded) return@Column
            Spacer(Modifier.height(10.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Agent", fontSize = 11.5.sp, color = colors.textSecondary)
                Spacer(Modifier.width(8.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    CliOptions.forEach { (id, label) ->
                        val selected = cli == id
                        val enabled = !busy && (!locked || selected)
                        Surface(
                            shape = RoundedCornerShape(50),
                            color = if (selected) colors.primary else colors.surface,
                            border = androidx.compose.foundation.BorderStroke(
                                1.dp,
                                if (selected) colors.primary else colors.border,
                            ),
                            modifier = Modifier.clickable(enabled = enabled) { onCli(id) },
                        ) {
                            Text(
                                text = label,
                                fontSize = 11.5.sp,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                color = when {
                                    selected -> colors.onPrimary
                                    enabled -> colors.textSecondary
                                    else -> colors.textTertiary.copy(alpha = 0.6f)
                                },
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                            )
                        }
                    }
                }
            }
            if (locked) {
                Spacer(Modifier.height(5.dp))
                Text("执行中不能换 Agent，模型可以随时改", fontSize = 10.5.sp, color = colors.orange)
            }
            Spacer(Modifier.height(10.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("模型", fontSize = 11.5.sp, color = colors.textSecondary)
                Spacer(Modifier.width(8.dp))
                if (loading) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(12.dp),
                        strokeWidth = 1.5.dp,
                        color = colors.primary,
                    )
                    Spacer(Modifier.width(6.dp))
                    Text("加载中…", fontSize = 11.sp, color = colors.textTertiary)
                } else {
                    Text(
                        text = "${models.size} 个可选",
                        fontSize = 11.sp,
                        color = colors.textTertiary,
                        modifier = Modifier.weight(1f),
                    )
                    Icon(
                        imageVector = Icons.Rounded.Refresh,
                        contentDescription = "刷新模型列表",
                        tint = colors.textTertiary,
                        modifier = Modifier
                            .size(16.dp)
                            .clickable(enabled = !loading) { onLoadModels() },
                    )
                }
            }
            Spacer(Modifier.height(6.dp))
            ModelOption(
                name = "默认模型",
                note = "交给 CLI 自选",
                selected = model.isEmpty(),
                enabled = !busy,
                onClick = { onModel("") },
                colors = colors,
            )
            models.forEach { item ->
                ModelOption(
                    name = item.id,
                    note = listOfNotNull(
                        item.provider?.takeIf { it.isNotBlank() },
                        item.context?.takeIf { it.isNotBlank() },
                        if (item.thinking == true) "思考" else null,
                        if (item.images == true) "图片" else null,
                    ).joinToString(" · "),
                    selected = model == item.id,
                    enabled = !busy,
                    onClick = { onModel(item.id) },
                    colors = colors,
                )
            }
        }
    }
}

@Composable
private fun ModelOption(
    name: String,
    note: String,
    selected: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    colors: com.aiteam.mobile.ui.theme.AppColors,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(9.dp))
            .clickable(enabled = enabled, onClick = onClick)
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(
            selected = selected,
            onClick = onClick,
            enabled = enabled,
            colors = RadioButtonDefaults.colors(selectedColor = colors.primary),
            modifier = Modifier.size(32.dp),
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                name,
                fontSize = 12.5.sp,
                fontFamily = FontFamily.Monospace,
                color = if (selected) colors.primary else colors.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (note.isNotBlank()) {
                Text(note, fontSize = 10.sp, color = colors.textTertiary, maxLines = 1)
            }
        }
    }
}

/* ======================= 连接设置 ======================= */

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionSheet(vm: AppViewModel, onDismiss: () -> Unit) {
    val colors = AiTeamTheme.colors
    var url by remember { mutableStateOf(vm.baseUrl) }
    var result by remember { mutableStateOf<Pair<Boolean, String>?>(null) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        contentColor = colors.text,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 22.dp),
        ) {
            Text("连接设置", fontSize = 18.sp, fontWeight = FontWeight.SemiBold, color = colors.text)
            Spacer(Modifier.height(4.dp))
            Text(
                "填写电脑上 ai-team 后端的地址。手机与电脑连同一个 Wi-Fi 时用电脑的局域网 IP；用 USB 调试也可以先执行 adb reverse tcp:8787 tcp:8787，再填 127.0.0.1。",
                fontSize = 11.5.sp,
                lineHeight = 17.sp,
                color = colors.textTertiary,
            )
            Spacer(Modifier.height(12.dp))
            OutlinedTextField(
                value = url,
                onValueChange = {
                    url = it
                    result = null
                },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("服务地址", fontSize = 12.sp) },
                placeholder = { Text("http://192.168.1.8:8787", fontSize = 13.sp) },
                singleLine = true,
                textStyle = androidx.compose.ui.text.TextStyle(fontSize = 13.5.sp),
                shape = RoundedCornerShape(12.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.primary,
                    unfocusedBorderColor = colors.border,
                    focusedContainerColor = colors.surfaceAlt,
                    unfocusedContainerColor = colors.surfaceAlt,
                ),
            )
            Spacer(Modifier.height(10.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    imageVector = Icons.Rounded.Wifi,
                    contentDescription = null,
                    tint = when (vm.connected) {
                        true -> colors.green
                        false -> colors.red
                        null -> colors.textTertiary
                    },
                    modifier = Modifier.size(15.dp),
                )
                Spacer(Modifier.width(5.dp))
                Text(
                    text = when (vm.connected) {
                        true -> "当前已连接"
                        false -> "当前连接失败"
                        null -> "正在检测连接"
                    },
                    fontSize = 11.5.sp,
                    color = colors.textSecondary,
                )
                Spacer(Modifier.weight(1f))
                Text(
                    text = "当前：${vm.baseUrl}",
                    fontSize = 10.5.sp,
                    color = colors.textTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            result?.let { (ok, message) ->
                Spacer(Modifier.height(8.dp))
                Text(
                    text = message,
                    fontSize = 11.5.sp,
                    color = if (ok) colors.green else colors.red,
                )
            }
            Spacer(Modifier.height(14.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Button(
                    onClick = {
                        vm.testConnection(url) { ok, message -> result = ok to message }
                    },
                    modifier = Modifier.weight(1f).height(44.dp),
                    enabled = !vm.testingConnection && url.isNotBlank(),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.softBlue,
                        contentColor = colors.primary,
                    ),
                ) {
                    if (vm.testingConnection) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(15.dp),
                            strokeWidth = 2.dp,
                            color = colors.primary,
                        )
                    } else {
                        Text("测试连接", fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
                    }
                }
                Button(
                    onClick = {
                        vm.applyBaseUrl(url)
                        onDismiss()
                    },
                    modifier = Modifier.weight(1f).height(44.dp),
                    enabled = url.isNotBlank(),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                ) {
                    Text("保存并重连", fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
                }
            }
        }
    }
}

/* ======================= 完整聊天记录 ======================= */

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FullHistorySheet(
    messages: List<ChatMessageDto>,
    onDismiss: () -> Unit,
) {
    val colors = AiTeamTheme.colors
    val clipboard = LocalClipboardManager.current
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.surface,
        contentColor = colors.text,
        dragHandle = { SheetHandle() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight(0.92f)
                .navigationBarsPadding()
                .padding(horizontal = 18.dp)
                .padding(bottom = 12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        "完整聊天记录",
                        fontSize = 18.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.text,
                    )
                    Text(
                        "共 ${messages.size} 条 · 含系统事件与报告快照",
                        fontSize = 11.sp,
                        color = colors.textTertiary,
                    )
                }
                Icon(
                    imageVector = Icons.Rounded.ContentCopy,
                    contentDescription = "复制全部",
                    tint = colors.textSecondary,
                    modifier = Modifier
                        .size(34.dp)
                        .clip(CircleShape)
                        .clickable {
                            val all = messages.joinToString("\n\n") {
                                "[${it.role} ${it.at}]\n${it.text}"
                            }
                            clipboard.setText(AnnotatedString(all))
                        }
                        .padding(8.dp),
                )
            }
            Spacer(Modifier.height(10.dp))
            HorizontalDivider(color = colors.divider)
            SelectionContainer(modifier = Modifier.weight(1f)) {
                LazyColumn(modifier = Modifier.fillMaxWidth()) {
                    items(messages.size) { index ->
                        val message = messages[index]
                        val roleLabel = when (message.role) {
                            "user" -> "我"
                            "pm" -> "PM"
                            "report" -> "报告"
                            else -> "系统"
                        }
                        val roleColor = when (message.role) {
                            "user" -> colors.primary
                            "pm" -> colors.avatarBlue
                            "report" -> colors.orange
                            else -> colors.textTertiary
                        }
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 8.dp),
                        ) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(
                                    roleLabel,
                                    fontSize = 11.5.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    color = roleColor,
                                )
                                Spacer(Modifier.width(8.dp))
                                Text(
                                    TimeFmt.stamp(message.at),
                                    fontSize = 10.5.sp,
                                    color = colors.textTertiary,
                                )
                            }
                            Spacer(Modifier.height(3.dp))
                            Text(
                                text = markdownText(message.text, colors, baseSize = 13.5.sp),
                                fontSize = 13.5.sp,
                                lineHeight = 20.sp,
                                color = colors.text,
                            )
                        }
                    }
                }
            }
        }
    }
}

/* ======================= 停止确认 ======================= */

@Composable
fun StopDialog(
    task: TaskDto,
    onDismiss: () -> Unit,
    onStop: (String) -> Unit,
) {
    val colors = AiTeamTheme.colors
    val options = buildList {
        if (task.chatRunning) add("pm" to "停止 PM 回复")
        val job = task.job
        if (job != null) {
            // 停止目标按任务句柄的登记名分派：PM 阶段 → pm；开发整链（含链内测试阶段，
            // 登记名仍是 dev）→ dev；独立测试/重测（登记名 test）→ test。都归到 dev
            // 会让独立测试任务收到 409（后端 stop_labels 里 test 才是独立测试句柄）。
            val target = when (job.agent) {
                "dev" -> "dev"
                "test" -> "test"
                else -> "pm"
            }
            add(target to "停止「${job.label}」")
        }
        if (isEmpty()) add("pm" to "停止 PM")
    }.distinctBy { it.first }
    androidx.compose.ui.window.Dialog(onDismissRequest = onDismiss) {
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = colors.surface,
            shadowElevation = 12.dp,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 22.dp, vertical = 20.dp),
            ) {
                Text(
                    "停止当前任务？",
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.text,
                )
                Spacer(Modifier.height(6.dp))
                Text(
                    "停止即回到空闲，不会删除已有的文档、报告与代码。",
                    fontSize = 12.5.sp,
                    lineHeight = 18.sp,
                    color = colors.textSecondary,
                )
                Spacer(Modifier.height(16.dp))
                options.forEach { (target, label) ->
                    Surface(
                        color = colors.red.copy(alpha = 0.08f),
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable {
                                onStop(target)
                                onDismiss()
                            },
                    ) {
                        Row(
                            modifier = Modifier.padding(vertical = 12.dp),
                            horizontalArrangement = Arrangement.Center,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                Icons.Rounded.Stop,
                                contentDescription = null,
                                tint = colors.red,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(Modifier.width(6.dp))
                            Text(
                                label,
                                color = colors.red,
                                fontSize = 14.sp,
                                fontWeight = FontWeight.Medium,
                            )
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                }
                TextButton(onClick = onDismiss, modifier = Modifier.fillMaxWidth()) {
                    Text("取消", color = colors.textSecondary, fontSize = 14.sp)
                }
            }
        }
    }
}
