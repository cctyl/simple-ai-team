package com.aiteam.mobile

import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeParseException

/** 后端时间都是本地时间字符串（`yyyy-MM-dd HH:mm:ss`）；时间线事件只有 `HH:mm:ss`。 */
object TimeFmt {
    private val full = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss")
    private val dateOnly = DateTimeFormatter.ofPattern("yyyy-MM-dd")
    private val clock = DateTimeFormatter.ofPattern("HH:mm")

    fun parse(raw: String?): LocalDateTime? {
        if (raw.isNullOrBlank() || raw == "—") return null
        return try {
            LocalDateTime.parse(raw, full)
        } catch (e: DateTimeParseException) {
            try {
                LocalDateTime.parse(raw, DateTimeFormatter.ofPattern("yyyy-MM-dd'T'HH:mm:ss"))
            } catch (e2: DateTimeParseException) {
                null
            }
        }
    }

    /** 列表里的时间：今天显示 14:32，昨天显示「昨天」，更早显示 12-11。 */
    fun listTime(raw: String?): String {
        val time = parse(raw) ?: return ""
        val today = LocalDate.now()
        val date = time.toLocalDate()
        return when {
            date == today -> time.format(clock)
            date == today.minusDays(1) -> "昨天"
            date.year == today.year -> time.format(DateTimeFormatter.ofPattern("MM-dd"))
            else -> time.format(DateTimeFormatter.ofPattern("yyyy-MM-dd"))
        }
    }

    /** 聊天消息上的时间：HH:mm。 */
    fun clock(raw: String?): String {
        val time = parse(raw) ?: return raw.orEmpty()
        return time.format(clock)
    }

    /** 聊天日期分隔条：今天 / 昨天 / 12月11日。 */
    fun dayLabel(raw: String?): String {
        val time = parse(raw) ?: return ""
        val today = LocalDate.now()
        val date = time.toLocalDate()
        return when {
            date == today -> "今天"
            date == today.minusDays(1) -> "昨天"
            date.year == today.year -> "${date.monthValue} 月 ${date.dayOfMonth} 日"
            else -> "${date.year} 年 ${date.monthValue} 月 ${date.dayOfMonth} 日"
        }
    }

    fun dayKey(raw: String?): String {
        val time = parse(raw) ?: return ""
        return time.format(dateOnly)
    }

    /** 任务已运行多少秒：优先本地时钟推算，避免轮询间隔里数字停住。 */
    fun elapsedSeconds(startedAt: String?, fallback: Long = 0): Long {
        val start = parse(startedAt) ?: return fallback.coerceAtLeast(0)
        val seconds = java.time.Duration.between(start, LocalDateTime.now()).seconds
        return seconds.coerceAtLeast(0)
    }

    fun humanDuration(seconds: Long): String {
        val total = seconds.coerceAtLeast(0)
        if (total < 60) return "$total 秒"
        val minutes = total / 60
        val rest = total % 60
        return if (rest == 0L) "$minutes 分钟" else "$minutes 分 $rest 秒"
    }

    /** 完整记录里的时间戳：今天 23:24 / 昨天 09:10 / 12-11 08:00。 */
    fun stamp(raw: String?): String {
        val time = parse(raw) ?: return raw.orEmpty()
        val today = LocalDate.now()
        val date = time.toLocalDate()
        val clockText = time.format(clock)
        return when {
            date == today -> "今天 $clockText"
            date == today.minusDays(1) -> "昨天 $clockText"
            date.year == today.year -> time.format(DateTimeFormatter.ofPattern("MM-dd HH:mm"))
            else -> time.format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm"))
        }
    }

    fun relativeClock(raw: String?): String {
        val time = parse(raw) ?: return ""
        val seconds = java.time.Duration.between(time, LocalDateTime.now()).seconds
        return when {
            seconds < 60 -> "刚刚"
            seconds < 3600 -> "${seconds / 60} 分钟前"
            seconds < 86400 -> "${seconds / 3600} 小时前"
            else -> listTime(raw)
        }
    }

    fun epochMillis(raw: String?): Long {
        val time = parse(raw) ?: return 0
        return time.atZone(ZoneId.systemDefault()).toInstant().toEpochMilli()
    }

    fun nowMillis(): Long = Instant.now().toEpochMilli()
}
