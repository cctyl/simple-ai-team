package com.aiteam.mobile.ui

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Checklist
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.PersonOutline
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.aiteam.mobile.BuildConfig
import com.aiteam.mobile.TimeFmt
import com.aiteam.mobile.data.TaskDto
import com.aiteam.mobile.ui.theme.AiTeamTheme
import com.aiteam.mobile.ui.theme.AppColors

/* ======================= 语义映射 ======================= */

val StageLabels = listOf("讨论", "文档", "开发", "检查", "交付")

fun stageIndexOf(status: String): Int = when (status) {
    "chatting" -> 0
    "docsGenerating", "prototyping", "contextGenerating" -> 1
    "devRunning", "devFixing" -> 2
    "reviewing", "testing" -> 3
    "delivered" -> 4
    else -> 0
}

fun actorColor(actor: String, colors: AppColors): Color = when {
    actor.contains("开发") || actor.equals("dev", true) -> colors.avatarGreen
    actor.contains("测试") || actor.equals("test", true) -> colors.avatarOrange
    actor.contains("PM") || actor.equals("pm", true) -> colors.avatarBlue
    else -> colors.avatarGrey
}

/**
 * 列表头像颜色：演员明确时按角色上色，交付后 actor 为「无」时按会话哈希取一个稳定品牌色，
 * 避免整个列表都是同一颗灰头像。
 */
fun sessionAvatarColor(task: TaskDto, colors: AppColors): Color {
    val actor = task.actor
    if (actor.contains("开发")) return colors.avatarGreen
    if (actor.contains("测试")) return colors.avatarOrange
    if (actor.contains("PM")) return colors.avatarBlue
    val palette = listOf(
        colors.avatarBlue,
        colors.avatarGreen,
        colors.avatarOrange,
        Color(0xFF8E6BFF),
    )
    return palette[Math.floorMod((task.workspaceId + task.id).hashCode(), palette.size)]
}

fun agentColor(agent: String?, colors: AppColors): Color = when (agent) {
    "pm", "PM" -> colors.avatarBlue
    "dev", "开发" -> colors.avatarGreen
    "test", "测试" -> colors.avatarOrange
    else -> colors.avatarGrey
}

fun agentLabel(agent: String?): String = when (agent) {
    "pm", "PM" -> "PM"
    "dev", "开发" -> "开发"
    "test", "测试" -> "测试"
    null, "" -> "调度器"
    else -> agent
}

/** 是否在干活：PM 聊天回复也算，虽然那时没有 job。 */
fun taskRunning(task: TaskDto): Boolean = task.job != null || task.busy || task.chatRunning

/** 顶栏下方一行状态：只保留必要信息，不再放长提示，给聊天区让出高度。 */
fun statusLine(task: TaskDto): String {
    val job = task.job
    if (job != null) {
        val elapsed = TimeFmt.humanDuration(TimeFmt.elapsedSeconds(job.startedAt, job.elapsedSec))
        return if (job.agent == "test") "测试执行中 · 已 $elapsed" else "${job.label} · 已 $elapsed"
    }
    if (task.chatRunning) return "PM 正在回复…"
    if (task.busy) return "${task.statusLabel} · ${task.actor}"
    if (task.status == "delivered") return "已交付 · 打回 ${task.rejectCount} 次"
    if (task.lastError != null) return "上次执行出错"
    if (task.artifacts.requirementDoc != null) return "文档已就绪"
    return "空闲"
}

fun taskTone(task: TaskDto, colors: AppColors): Color = when {
    taskRunning(task) -> colors.primary
    task.status == "delivered" -> colors.green
    task.lastError != null -> colors.red
    else -> colors.textTertiary
}

fun shortPath(path: String, max: Int = 34): String {
    if (path.length <= max) return path
    val tail = path.takeLast(max - 1)
    return "…$tail"
}

fun workspaceShortName(path: String): String {
    val normalized = path.replace('\\', '/').trimEnd('/')
    return normalized.substringAfterLast('/').ifEmpty { path }
}

fun humanFileSize(bytes: Long): String = when {
    bytes >= 1024 * 1024 -> String.format("%.1f MB", bytes / 1024.0 / 1024.0)
    bytes >= 1024 -> "${bytes / 1024} KB"
    else -> "$bytes B"
}

fun planProgressLabel(task: TaskDto): String? {
    val plan = task.plan ?: return null
    if (plan.steps.isEmpty()) return null
    val doing = plan.steps.firstOrNull { it.status == "doing" }
        ?: plan.steps.firstOrNull { it.status == "pending" }
    val order = doing?.id ?: plan.steps.count { it.status == "done" }
    return "第 ${order.coerceAtLeast(1)}/${plan.steps.size} 步"
}

/* ======================= 通用小组件 ======================= */

@Composable
fun AppLogo(size: Dp = 32.dp) {
    val colors = AiTeamTheme.colors
    Box(
        modifier = Modifier
            .size(size)
            .clip(RoundedCornerShape(size * 0.3f))
            .background(
                Brush.linearGradient(
                    listOf(colors.primary, colors.primaryPressed),
                ),
            ),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = "AI",
            color = colors.onPrimary,
            fontSize = (size.value * 0.38f).sp,
            fontWeight = FontWeight.Bold,
            letterSpacing = (-0.5).sp,
        )
    }
}

@Composable
fun Avatar(
    text: String,
    color: Color,
    size: Dp = 40.dp,
    modifier: Modifier = Modifier,
    icon: Boolean = false,
) {
    val colors = AiTeamTheme.colors
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(
                Brush.linearGradient(
                    listOf(color, color.copy(alpha = 0.72f)),
                ),
            ),
        contentAlignment = Alignment.Center,
    ) {
        if (icon) {
            Icon(
                imageVector = Icons.Rounded.SmartToy,
                contentDescription = null,
                tint = Color.White,
                modifier = Modifier.size(size * 0.52f),
            )
        } else {
            Text(
                text = text.take(2),
                color = Color.White,
                fontSize = (size.value * 0.34f).sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
    }
}

@Composable
fun PulseDot(color: Color, size: Dp = 8.dp, animate: Boolean = true) {
    if (!animate) {
        Box(
            modifier = Modifier
                .size(size)
                .clip(CircleShape)
                .background(color),
        )
        return
    }
    val transition = rememberInfiniteTransition(label = "pulse")
    val alpha by transition.animateFloat(
        initialValue = 1f,
        targetValue = 0.3f,
        animationSpec = infiniteRepeatable(
            animation = tween(1100, easing = LinearEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "pulseAlpha",
    )
    Box(
        modifier = Modifier
            .size(size)
            .alpha(alpha)
            .clip(CircleShape)
            .background(color),
    )
}

@Composable
fun Pill(
    text: String,
    modifier: Modifier = Modifier,
    background: Color = AiTeamTheme.colors.surfaceAlt,
    foreground: Color = AiTeamTheme.colors.textSecondary,
    icon: (@Composable () -> Unit)? = null,
    fontSize: TextUnit = 11.sp,
) {
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(50))
            .background(background)
            .padding(horizontal = 9.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        icon?.invoke()
        Text(
            text = text,
            color = foreground,
            fontSize = fontSize,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
fun StageStepper(
    task: TaskDto,
    modifier: Modifier = Modifier,
    onOpenPlan: (() -> Unit)? = null,
) {
    val colors = AiTeamTheme.colors
    val current = stageIndexOf(task.status)
    val running = taskRunning(task)
    val tone = taskTone(task, colors)
    val plan = task.plan
    val planSteps = plan?.steps.orEmpty()
    val failed = task.lastError != null && !running
    val detail = statusLine(task)
    val showDetail = running || failed || task.status == "delivered"

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.surface)
            .padding(horizontal = 12.dp, vertical = 5.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (running) {
                PulseDot(color = tone, size = 6.dp)
            } else {
                Box(
                    modifier = Modifier
                        .size(6.dp)
                        .clip(CircleShape)
                        .background(tone),
                )
            }
            Spacer(Modifier.width(6.dp))
            // 运行时状态文案本身已带角色（如「开发正在实现」），不再重复阶段名；
            // 空闲时只显示当前阶段，不放任何提示语。
            Text(
                text = if (showDetail) detail else StageLabels[current],
                fontSize = 11.5.sp,
                fontWeight = if (showDetail) FontWeight.Medium else FontWeight.SemiBold,
                color = when {
                    failed -> colors.red
                    running -> colors.text
                    showDetail -> colors.textSecondary
                    else -> colors.primary
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (plan != null && planSteps.isNotEmpty()) {
                Spacer(Modifier.width(6.dp))
                val doneCount = planSteps.count { it.status == "done" }
                Surface(
                    shape = RoundedCornerShape(50),
                    color = colors.softBlue,
                    modifier = Modifier
                        .clip(RoundedCornerShape(50))
                        .clickable(enabled = onOpenPlan != null) { onOpenPlan?.invoke() },
                ) {
                    Row(
                        modifier = Modifier.padding(start = 7.dp, end = 5.dp, top = 4.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            Icons.Rounded.Checklist,
                            contentDescription = null,
                            tint = colors.primary,
                            modifier = Modifier.size(12.dp),
                        )
                        Spacer(Modifier.width(3.dp))
                        Text(
                            "清单 $doneCount/${planSteps.size}",
                            fontSize = 10.5.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = colors.primary,
                        )
                        Spacer(Modifier.width(1.dp))
                        Text(
                            "›",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.SemiBold,
                            color = colors.primary,
                        )
                    }
                }
            } else if (task.goal?.status == "active") {
                Spacer(Modifier.width(6.dp))
                Text("目标", fontSize = 10.5.sp, color = colors.primary)
            }
        }
        Spacer(Modifier.height(5.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            StageLabels.forEachIndexed { index, _ ->
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(4.dp)
                        .background(
                            if (index <= current) colors.primary
                            else colors.surfaceSunken,
                        ),
                )
            }
        }
    }
}

@Composable
fun EmptyState(
    title: String,
    subtitle: String,
    modifier: Modifier = Modifier,
    action: (@Composable () -> Unit)? = null,
) {
    val colors = AiTeamTheme.colors
    Column(
        modifier = modifier.fillMaxWidth().padding(horizontal = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            modifier = Modifier
                .size(72.dp)
                .clip(CircleShape)
                .background(colors.softBlue),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Rounded.SmartToy,
                contentDescription = null,
                tint = colors.primary,
                modifier = Modifier.size(34.dp),
            )
        }
        Spacer(Modifier.height(16.dp))
        Text(
            text = title,
            fontSize = 16.sp,
            fontWeight = FontWeight.SemiBold,
            color = colors.text,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(6.dp))
        Text(
            text = subtitle,
            fontSize = 13.sp,
            lineHeight = 19.sp,
            color = colors.textTertiary,
            textAlign = TextAlign.Center,
        )
        if (action != null) {
            Spacer(Modifier.height(18.dp))
            action()
        }
    }
}

@Composable
fun OfflineBanner(message: String, baseUrl: String, onRetry: () -> Unit) {
    val colors = AiTeamTheme.colors
    Surface(
        color = colors.red.copy(alpha = 0.08f),
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Rounded.CloudOff,
                contentDescription = null,
                tint = colors.red,
                modifier = Modifier.size(18.dp),
            )
            Spacer(Modifier.width(8.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "连不上电脑上的 ai-team",
                    fontSize = 12.5.sp,
                    fontWeight = FontWeight.Medium,
                    color = colors.text,
                )
                Text(
                    text = "$baseUrl · $message",
                    fontSize = 11.sp,
                    color = colors.textSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = "重试",
                fontSize = 12.5.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.primary,
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .padding(horizontal = 8.dp, vertical = 5.dp)
                    .clickableNoRipple(onRetry),
            )
        }
    }
}

@Composable
fun Modifier.clickableNoRipple(onClick: () -> Unit): Modifier {
    val interaction = androidx.compose.runtime.remember {
        androidx.compose.foundation.interaction.MutableInteractionSource()
    }
    return this.clickable(
        interactionSource = interaction,
        indication = null,
        onClick = onClick,
    )
}

/** 简易 Markdown：支持标题、加粗、行内代码、代码块、链接与列表，够读 PM 的回复。 */
fun markdownText(
    raw: String,
    colors: AppColors,
    baseSize: TextUnit = 15.sp,
    baseWeight: FontWeight = FontWeight.Normal,
): AnnotatedString {
    val state = InlineState()
    val builder = buildAnnotatedString {
        val lines = raw.replace("\r\n", "\n").split('\n')
        var inCode = false
        lines.forEachIndexed { index, original ->
            if (index > 0) append("\n")
            var line = original
            val trimmed = line.trimStart()
            if (trimmed.startsWith("```")) {
                inCode = !inCode
                if (inCode) state.bold = false
                return@forEachIndexed
            }
            if (inCode) {
                withStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        fontSize = (baseSize.value * 0.9f).sp,
                        background = colors.codeBg,
                    ),
                ) {
                    append(line)
                }
                return@forEachIndexed
            }
            if (trimmed.startsWith("#")) {
                line = trimmed.trimStart('#').trimStart()
                withStyle(
                    SpanStyle(
                        fontWeight = FontWeight.SemiBold,
                        fontSize = (baseSize.value * 1.12f).sp,
                    ),
                ) {
                    appendInline(line, colors, state)
                }
                return@forEachIndexed
            }
            if (trimmed.startsWith("- ") || trimmed.startsWith("* ")) {
                append("•  ")
                appendInline(trimmed.drop(2), colors, state)
                return@forEachIndexed
            }
            val numbered = Regex("^(\\d+)\\. ").find(trimmed)
            if (numbered != null) {
                append(numbered.value)
                appendInline(trimmed.drop(numbered.value.length), colors, state)
                return@forEachIndexed
            }
            appendInline(line, colors, state)
        }
    }
    return builder
}

/** 跨行的 `**` 也要能闭合：粗体状态在线之间延续，避免把星号原样显示出来。 */
private class InlineState(var bold: Boolean = false)

private fun AnnotatedString.Builder.appendInline(
    line: String,
    colors: AppColors,
    state: InlineState,
) {
    var index = 0
    while (index < line.length) {
        val rest = line.substring(index)
        when {
            rest.startsWith("**") -> {
                state.bold = !state.bold
                index += 2
            }
            rest.startsWith("`") -> {
                val end = line.indexOf('`', index + 1)
                if (end > index) {
                    withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            fontSize = 13.5.sp,
                            background = colors.codeBg,
                            color = colors.text,
                        ),
                    ) {
                        append(line.substring(index + 1, end))
                    }
                    index = end + 1
                } else {
                    append("`")
                    index++
                }
            }
            rest.startsWith("[") -> {
                val close = line.indexOf(']', index)
                val openParen = if (close > 0) line.indexOf('(', close) else -1
                val closeParen = if (openParen > 0) line.indexOf(')', openParen) else -1
                if (close > 0 && openParen == close + 1 && closeParen > openParen) {
                    val label = line.substring(index + 1, close)
                    withStyle(
                        SpanStyle(
                            color = colors.primary,
                            textDecoration = androidx.compose.ui.text.style.TextDecoration.Underline,
                        ),
                    ) {
                        append(label)
                    }
                    index = closeParen + 1
                } else {
                    append(line[index])
                    index++
                }
            }
            else -> {
                var next = line.length
                listOf(
                    line.indexOf("**", index),
                    line.indexOf('`', index),
                    line.indexOf('[', index),
                ).filter { it > index }.forEach { candidate ->
                    if (candidate < next) next = candidate
                }
                val segment = line.substring(index, next)
                if (state.bold) {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                        append(segment)
                    }
                } else {
                    append(segment)
                }
                index = next
            }
        }
    }
}

@Composable
fun PersonChip(name: String) {
    val colors = AiTeamTheme.colors
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(
            imageVector = Icons.Rounded.PersonOutline,
            contentDescription = null,
            tint = colors.textTertiary,
            modifier = Modifier.size(13.dp),
        )
        Spacer(Modifier.width(3.dp))
        Text(name, fontSize = 11.sp, color = colors.textSecondary)
    }
}

fun backendHint(): String = "手机与电脑需在同一局域网；电脑后端需监听 0.0.0.0（默认 ${BuildConfig.DEFAULT_BASE_URL}）。"
