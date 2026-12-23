package com.aiteam.mobile.data

import android.content.Context
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File

/**
 * 角色窗口的本地持久缓存：按「任务 + 角色」存最近一次 /turns 响应（含已展开的步骤）。
 *
 * 杀进程后再进会话先读它秒开，再由增量接口补新增；只存折叠轨迹与轻步骤 + 用户点开过
 * 的轮次步骤，单个文件几十到几百 KB，不做清理也不会失控（按任务数线性增长）。
 */
object RoleFeedCache {
    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private fun dir(context: Context): File =
        File(context.filesDir, "role-feed-cache").apply { mkdirs() }

    private fun file(context: Context, taskId: String, role: String): File {
        val safeTask = taskId.replace(Regex("[^A-Za-z0-9._-]"), "_")
        return File(dir(context), "v2-${safeTask}__$role.json")
    }

    fun read(context: Context, taskId: String, role: String): RoleFeedDto? = runCatching {
        val file = file(context, taskId, role)
        if (!file.exists()) return null
        json.decodeFromString<RoleFeedDto>(file.readText())
    }.getOrNull()

    fun write(context: Context, taskId: String, role: String, feed: RoleFeedDto) {
        runCatching {
            val file = file(context, taskId, role)
            val tmp = File(file.parentFile, "${file.name}.tmp")
            tmp.writeText(json.encodeToString(feed))
            if (!tmp.renameTo(file)) {
                file.delete()
                tmp.renameTo(file)
            }
        }
    }

    /** 切换后端地址时清空：不同机器的 taskId 可能撞车。 */
    fun clear(context: Context) {
        runCatching { dir(context).listFiles()?.forEach { it.delete() } }
    }
}
