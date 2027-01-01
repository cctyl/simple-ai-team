package com.aiteam.mobile.ui

import com.aiteam.mobile.TimeFmt
import com.aiteam.mobile.data.ChatMessageDto
import com.aiteam.mobile.data.RoleFeedDto
import com.aiteam.mobile.data.RoleStepDto
import com.aiteam.mobile.data.RoleTurnDto

/** 角色窗口里的步骤：思考、工具调用、框架指令、系统事件等，展开轨迹后一行一条。 */
data class TraceStepUi(
    val key: String,
    val time: String,
    val stamp: String,
    val text: String,
    val detail: String? = null,
    val detailLabel: String = "详情",
    val agent: String = "frame",
    val kind: String = "notice",
    /** 后端有完整内容（工具 rawInput/rawOutput、思考正文），点开时按 offsets 回读。 */
    val hasDetail: Boolean = false,
    val offsets: List<Long> = emptyList(),
    val detailTruncated: Boolean = false,
)

/** 一次连续的 agent 执行轮次（从 user/框架指令到 turn_end）；折叠时只显示摘要。 */
data class RoleTurnUi(
    val key: String,
    val startAt: String,
    val endAt: String? = null,
    val time: String,
    val stamp: String,
    /** running / done / failed / cancelled */
    val state: String,
    val summary: String,
    /** 步骤总数（含尚未按需加载的 tool/thought）：折叠摘要与加载判断都看它。 */
    val stepCount: Int = 0,
    val steps: List<TraceStepUi> = emptyList(),
    /** 增量合并时保留的轮次身份字段：排序与翻页游标用。 */
    val startOffset: Long = 0,
    val endOffset: Long = 0,
)

data class RoleBubbleUi(
    val key: String,
    val role: String,
    val time: String,
    val stamp: String,
    val text: String,
    val message: ChatMessageDto? = null,
)

sealed interface RoleFeedItem {
    val key: String
    val stamp: String
}

data class RoleFeedDay(override val key: String, val label: String, override val stamp: String) : RoleFeedItem
data class RoleFeedBubble(override val key: String, val bubble: RoleBubbleUi) : RoleFeedItem {
    override val stamp: String get() = bubble.stamp
}
data class RoleFeedTurn(override val key: String, val turn: RoleTurnUi) : RoleFeedItem {
    override val stamp: String get() = turn.stamp
}
/** 不属于任何轮次的框架通知（轮次之间的编排事件、会话建立等）：独立一行。 */
data class RoleFeedNotice(override val key: String, val step: TraceStepUi) : RoleFeedItem {
    override val stamp: String get() = step.stamp
}

data class RoleWindowFeed(
    val items: List<RoleFeedItem>,
    val turns: List<RoleTurnUi>,
)

private fun fullStampOf(raw: String?): String {
    val at = raw.orEmpty()
    val match = Regex("""(\d{4}-\d{2}-\d{2})[ T](\d{2}:\d{2}:\d{2})""").find(at) ?: return at
    return "${match.groupValues[1]} ${match.groupValues[2]}"
}

private fun sortStampOf(raw: String?): String {
    val full = fullStampOf(raw)
    return full.ifBlank { raw.orEmpty() }
}

private fun detailLabelOf(kind: String): String = when (kind) {
    "thought" -> "思考内容"
    "tool" -> "工具详情"
    "command" -> "完整指令"
    "brief" -> "角色规则正文"
    "plan" -> "计划条目"
    else -> "系统事件"
}

fun mapStepDtoToUi(role: String, step: RoleStepDto): TraceStepUi {
    val agent = when (step.agent) {
        "pm", "dev", "test", "frame" -> step.agent
        else -> role
    }
    return TraceStepUi(
        key = step.id,
        time = TimeFmt.clock(step.at),
        stamp = sortStampOf(step.at),
        text = step.text,
        detail = step.detail,
        detailLabel = detailLabelOf(step.kind),
        agent = agent,
        kind = step.kind,
        hasDetail = step.hasDetail,
        offsets = step.offsets,
    )
}

private fun mapTurn(role: String, turn: RoleTurnDto): RoleTurnUi {
    val endAt = turn.endAt?.takeIf { it.isNotBlank() } ?: turn.startAt
    return RoleTurnUi(
        key = turn.id,
        startAt = turn.startAt,
        endAt = turn.endAt,
        time = TimeFmt.clock(endAt),
        stamp = sortStampOf(endAt),
        state = turn.state,
        summary = turn.summary,
        stepCount = turn.stepCount,
        steps = turn.steps.map { mapStepDtoToUi(role, it) },
        startOffset = turn.startOffset,
        endOffset = turn.endOffset,
    )
}

/**
 * 把服务端 `/turns` 的轮次模型转成界面流：气泡 + 按轮折叠的轨迹 + 独立框架通知，
 * 跨天插分隔条，运行中的轮次永远贴底。
 * 轮次区间外的编排事件由服务端放进 `notices`，这里按各自时间插进流里渲染。
 *
 * PM 的气泡来自 chat.jsonl（transcript 里的 user/agent 已由服务端忽略）；
 * 开发/测试的气泡来自服务端随 `/turns` 下发的 bubbles。
 */
fun buildRoleWindowFeed(
    role: String,
    feed: RoleFeedDto,
    messages: List<ChatMessageDto>,
): RoleWindowFeed {
    val turns = feed.turns.map { mapTurn(role, it) }
    val bubbles: List<RoleBubbleUi> = if (role == "pm") {
        messages.mapIndexedNotNull { index, message ->
            if (message.role == "event") return@mapIndexedNotNull null
            if (message.text.isBlank() && message.images.isEmpty()) return@mapIndexedNotNull null
            RoleBubbleUi(
                key = "m:$index:${message.at}",
                role = message.role,
                time = TimeFmt.clock(message.at),
                stamp = sortStampOf(message.at),
                text = message.text,
                message = message,
            )
        }
    } else {
        feed.bubbles.map { bubble ->
            RoleBubbleUi(
                key = "b:${bubble.id}",
                role = bubble.role,
                time = TimeFmt.clock(bubble.at),
                stamp = sortStampOf(bubble.at),
                text = bubble.text,
            )
        }
    }

    val rawItems = mutableListOf<RoleFeedItem>()
    // 轮次先入列：回复气泡与 turn_end 常在同一秒，平局时轮次排前，回复落在轨迹下方。
    turns.forEach { turn -> rawItems.add(RoleFeedTurn("t:${turn.key}", turn)) }
    bubbles.forEach { bubble -> rawItems.add(RoleFeedBubble("b:${bubble.key}", bubble)) }
    feed.notices.forEach { step ->
        rawItems.add(RoleFeedNotice("n:${step.id}", mapStepDtoToUi(role, step)))
    }
    val indexed = rawItems.mapIndexed { index, item -> index to item }
    val sorted = indexed.sortedWith(compareBy({ it.second.stamp }, { it.first })).map { it.second }
    // 运行中的这一轮永远贴在最下面：新步骤不断追加，不被中途压缩/框架事件顶到上面。
    val live = sorted.filterIsInstance<RoleFeedTurn>().filter { it.turn.state == "running" }
    val ordered = if (live.isEmpty()) {
        sorted
    } else {
        sorted.filterNot { it is RoleFeedTurn && it.turn.state == "running" } + live
    }

    val items = mutableListOf<RoleFeedItem>()
    var lastDay = ""
    ordered.forEach { item ->
        val day = TimeFmt.dayKey(item.stamp)
        if (day.isNotBlank() && day != lastDay) {
            lastDay = day
            items.add(RoleFeedDay("day:$day", TimeFmt.dayLabel(item.stamp), item.stamp))
        }
        items.add(item)
    }
    return RoleWindowFeed(items = items, turns = turns)
}
