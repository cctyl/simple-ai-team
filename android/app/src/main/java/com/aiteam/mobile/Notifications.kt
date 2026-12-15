package com.aiteam.mobile

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import com.aiteam.mobile.data.NotificationEventDto

/**
 * 任务终态通知：后端把交付 / 出错 / 停止 / 需接管记成事件，手机端轮询后发本地系统通知。
 *
 * 用系统 NotificationManager，不接第三方推送，所以 App 没开时不会实时到达；
 * 事件按服务器记 seq 水位，下次打开时把漏掉的那几条补发出来。
 */
object Notifications {
    const val CHANNEL_ID = "task_events"
    private const val CHANNEL_NAME = "任务通知"
    private const val CHANNEL_DESC = "任务交付、出错、被停止或需要人工接管时提醒"
    private const val ID_BASE = 1000

    /** 渠道只需建一次；重复创建同名渠道是空操作，所以每次 post 前调也安全。 */
    fun ensureChannel(context: Context) {
        val channel = NotificationChannel(CHANNEL_ID, CHANNEL_NAME, NotificationManager.IMPORTANCE_HIGH).apply {
            description = CHANNEL_DESC
            enableVibration(true)
        }
        NotificationManagerCompat.from(context).createNotificationChannel(channel)
    }

    fun post(context: Context, event: NotificationEventDto) {
        // 13+ 用户拒绝通知权限时 notify 会被系统丢弃；这里提前挡掉，避免 SecurityException。
        if (!allowed(context)) return
        ensureChannel(context)
        val at = TimeFmt.epochMillis(event.at)
        val builder = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(event.title.ifBlank { "AI 团队" })
            .setContentText(event.text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(event.text))
            .setSubText(event.statusLabel.takeIf { it.isNotBlank() })
            .setTicker("${tickerOf(event.kind)}：${event.title}")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            // 补发的事件沿用事件时间，锁屏上看得出这条是多久以前的。
            .setWhen(if (at > 0) at else System.currentTimeMillis())
            .setShowWhen(true)
            .setAutoCancel(true)
            .setContentIntent(openApp(context, event.seq))
            .build()
        runCatching { NotificationManagerCompat.from(context).notify(idOf(event.seq), builder) }
    }

    /** 状态栏滚动的短提示：不同 kind 用不同前缀，一眼能看出是交付还是要人处理。 */
    private fun tickerOf(kind: String): String = when (kind) {
        "done" -> "任务已交付"
        "error" -> "任务出错"
        "stopped" -> "任务已停止"
        "takeover" -> "需要人工接管"
        else -> "任务通知"
    }

    private fun allowed(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return false
        }
        return NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    private fun openApp(context: Context, seq: Long): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).apply {
            // 入口是 singleTask：已有实例时直接提到前台，不在通知栏点一次叠一层。
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        // requestCode 用 seq：每条事件各自一个 PendingIntent，不会互相覆盖。
        return PendingIntent.getActivity(
            context,
            idOf(seq),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    /** seq 是 Long 而通知/请求码要 Int：取模足够区分，也避免溢出。 */
    private fun idOf(seq: Long): Int = ID_BASE + (seq % 100_000L).toInt()
}
