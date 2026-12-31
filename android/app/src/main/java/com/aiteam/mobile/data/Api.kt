package com.aiteam.mobile.data

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.net.URLEncoder
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * 手机端连的 ai-team 后端。
 *
 * 接口与网页端完全一致（/api 前缀），这里只做只读浏览 + 聊天 + 停止 + 改 agent。
 * 所有 DTO 字段都用后端返回的 camelCase 名字，缺字段全给默认值：
 * 后端升级加字段时手机端不会因为解析失败而白屏。
 */

@Serializable
data class WorkspaceDto(
    val id: String = "",
    val name: String = "",
    val path: String = "",
    val exists: Boolean = true,
    val legacy: Boolean = false,
    val sessionCount: Int = 0,
    val lastOpenedAt: String? = null,
)

@Serializable
data class ArtifactsDto(
    val inputRequirement: String? = null,
    val requirementDoc: String? = null,
    val acceptanceDoc: String? = null,
    val handoffDoc: String? = null,
    val codeDir: String? = null,
    val prototypeEntry: String? = null,
    val designSpec: String? = null,
    val designTokens: String? = null,
    val devReport: String? = null,
    val testsDoc: String? = null,
    val testReports: List<String> = emptyList(),
    val reviews: List<String> = emptyList(),
    val delivery: String? = null,
)

@Serializable
data class HistoryItemDto(
    val at: String = "",
    val from: String = "",
    val to: String = "",
    val reason: String = "",
)

@Serializable
data class JobDto(
    val kind: String = "",
    val agent: String = "",
    val label: String = "",
    val startedAt: String = "",
    val elapsedSec: Long = 0,
)

@Serializable
data class PlanStepDto(
    val id: Int = 0,
    val title: String = "",
    val acceptance: String? = null,
    val status: String = "pending",
    val evidence: List<String> = emptyList(),
    val note: String = "",
    val doneAt: String? = null,
    val devRound: Int? = null,
    val reviewNo: Int? = null,
)

@Serializable
data class PlanDto(
    val status: String = "active",
    val steps: List<PlanStepDto> = emptyList(),
    val createdAt: String = "",
    val updatedAt: String = "",
    val completedAt: String? = null,
)

@Serializable
data class GoalDto(
    val text: String = "",
    val status: String = "active",
    val startedAt: String = "",
    val endedAt: String? = null,
    val endedReason: String? = null,
)

@Serializable
data class TaskDto(
    val id: String = "",
    val title: String = "",
    val status: String = "",
    val statusLabel: String = "",
    val actor: String = "",
    val busy: Boolean = false,
    val rejectCount: Int = 0,
    val maxRejectCount: Int = 5,
    val pmSessionId: String = "",
    val devSessionId: String? = null,
    val testSessionId: String? = null,
    val pmCli: String = "pi",
    val devCli: String = "pi",
    val testCli: String = "pi",
    val pmModel: String = "",
    val devModel: String = "",
    /** 测试角色的会话级模型（ACP 后与 PM/开发一样可单独设置；缺省为空 = 跟随开发/默认）。 */
    val testModel: String = "",
    val agentsLocked: Boolean = false,
    val pmFullReplay: Boolean = false,
    val workspaceId: String = "",
    val workDir: String = "",
    val hidden: Boolean = false,
    val job: JobDto? = null,
    val createdAt: String = "",
    val updatedAt: String = "",
    val lastError: String? = null,
    val artifacts: ArtifactsDto = ArtifactsDto(),
    val history: List<HistoryItemDto> = emptyList(),
    val hasChat: Boolean = false,
    val chatRunning: Boolean = false,
    val compactingPm: Boolean = false,
    val compactingDev: Boolean = false,
    val goal: GoalDto? = null,
    val plan: PlanDto? = null,
)

@Serializable
data class ChatMessageDto(
    val role: String = "event",
    val text: String = "",
    val at: String = "",
    val files: List<String> = emptyList(),
    val images: List<String> = emptyList(),
)

@Serializable
data class ActivityEventDto(
    val taskId: String = "",
    val at: String = "",
    val kind: String = "info",
    val agent: String? = null,
    val text: String = "",
    val detail: String? = null,
    val seq: Long? = null,
)

@Serializable
data class ActivityPageDto(
    val total: Int = 0,
    val offset: Int = 0,
    val events: List<ActivityEventDto> = emptyList(),
)

/** 任务终态事件：seq 全局递增，客户端靠它做增量水位（断网后补发漏掉的）。 */
@Serializable
data class NotificationEventDto(
    val seq: Long = 0,
    val at: String = "",
    val taskId: String = "",
    val title: String = "",
    val kind: String = "done",
    val text: String = "",
    val statusLabel: String = "",
)

@Serializable
data class NotificationsDto(
    val lastSeq: Long = 0,
    val events: List<NotificationEventDto> = emptyList(),
)

@Serializable
data class ModelDto(
    val id: String = "",
    val provider: String? = null,
    val context: String? = null,
    val thinking: Boolean? = null,
    val images: Boolean? = null,
)

@Serializable
data class DraftImageDto(
    val path: String = "",
    val name: String = "",
    val url: String = "",
)

@Serializable
data class DraftDto(
    val text: String = "",
    val images: List<DraftImageDto> = emptyList(),
)

@Serializable
data class AgentPatchDto(
    val cli: String? = null,
    val model: String? = null,
)

@Serializable
data class AgentsPatchDto(
    val pm: AgentPatchDto? = null,
    val dev: AgentPatchDto? = null,
    val test: AgentPatchDto? = null,
)

/** 角色 ACP 会话快照 + transcript（/sessions/{role}/transcript?tail=N）。 */
@Serializable
data class RoleSessionDto(
    val role: String = "",
    val status: String = "",
    val sessionId: String? = null,
    val transcript: List<JsonObject> = emptyList(),
    val transcriptMode: String = "full",
    val transcriptTruncated: Boolean = false,
)

@Serializable
data class RoleStepDto(
    val id: String = "",
    val at: String = "",
    val kind: String = "",
    val agent: String = "",
    val text: String = "",
    val detail: String? = null,
    val offsets: List<Long> = emptyList(),
    val hasDetail: Boolean = false,
)

@Serializable
data class RoleTurnDto(
    val id: String = "",
    val state: String = "",
    val startAt: String = "",
    val endAt: String? = null,
    val startOffset: Long = 0,
    val endOffset: Long = 0,
    val summary: String = "",
    val stepCount: Int = 0,
    val steps: List<RoleStepDto> = emptyList(),
    val truncated: Boolean = false,
    /** 增量游标落在轮内：这是续写片段，需要并入既有轮次而不是替换。 */
    val partial: Boolean = false,
    /** 仅客户端维护：本轮出现过的全部步骤 id（含已折叠的 tool/thought），用于增量去重计数。 */
    val knownStepIds: List<String> = emptyList(),
)

@Serializable
data class RoleBubbleDto(
    val id: String = "",
    val role: String = "",
    val at: String = "",
    val stage: String? = null,
    val text: String = "",
    val truncated: Boolean = false,
)

@Serializable
data class RoleFeedDto(
    val turns: List<RoleTurnDto> = emptyList(),
    val bubbles: List<RoleBubbleDto> = emptyList(),
    /** 不属于任何轮次的框架通知（轮次之间的编排事件、会话建立等）：按时间独立渲染。 */
    val notices: List<RoleStepDto> = emptyList(),
    val endOffset: Long = 0,
    val windowStart: Long = 0,
    val reachedStart: Boolean = true,
    val hasMore: Boolean = false,
)

@Serializable
data class RoleStepDetailDto(
    val text: String = "",
    val truncated: Boolean = false,
)

@Serializable
private data class ChatSendDto(
    val message: String,
    val images: List<String> = emptyList(),
)

@Serializable
private data class DraftSaveDto(
    val text: String,
    val images: List<String> = emptyList(),
)

@Serializable
private data class TargetDto(val target: String)

@Serializable
private data class WorkspaceOpenDto(val path: String)

@Serializable
private data class TaskCreateDto(val workspaceId: String, val title: String? = null)

class ApiException(val status: Int, override val message: String) : Exception(message)

class ApiClient(baseUrl: String) {
    @Volatile
    var baseUrl: String = normalizeBaseUrl(baseUrl)

    private val client = OkHttpClient.Builder()
        .connectTimeout(6, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .writeTimeout(30, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .build()

    private val json = Json {
        ignoreUnknownKeys = true
        explicitNulls = false
        coerceInputValues = true
        isLenient = true
    }

    private val jsonType = "application/json; charset=utf-8".toMediaType()

    companion object {
        fun normalizeBaseUrl(raw: String): String {
            var url = raw.trim()
            if (url.isEmpty()) return url
            if (!url.startsWith("http://") && !url.startsWith("https://")) url = "http://$url"
            return url.trimEnd('/')
        }
    }

    private suspend fun raw(
        path: String,
        method: String = "GET",
        body: String? = null,
    ): String = withContext(Dispatchers.IO) {
        val url = baseUrl.trimEnd('/') + "/api" + path
        val request = Request.Builder()
            .url(url)
            .method(method, body?.toRequestBody(jsonType))
            .build()
        try {
            client.newCall(request).execute().use { response ->
                val text = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    val serverMessage = runCatching {
                        json.parseToJsonElement(text).let { element ->
                            element.asObject()?.get("error")?.asString()
                        }
                    }.getOrNull()
                    throw ApiException(
                        response.code,
                        serverMessage ?: when (response.code) {
                            409 -> "当前状态不允许这个操作（409）"
                            else -> "请求失败（${response.code}）"
                        },
                    )
                }
                text
            }
        } catch (e: ApiException) {
            throw e
        } catch (e: IOException) {
            throw ApiException(0, "无法连接后端，请确认电脑服务已启动、手机与电脑在同一局域网")
        }
    }

    private inline fun <reified T> decode(text: String): T = json.decodeFromString<T>(text)

    private fun kotlinx.serialization.json.JsonElement.asObject(): kotlinx.serialization.json.JsonObject? =
        this as? kotlinx.serialization.json.JsonObject

    private fun kotlinx.serialization.json.JsonElement.asString(): String? =
        (this as? kotlinx.serialization.json.JsonPrimitive)?.contentOrNull

    suspend fun health(): Boolean = try {
        raw("/health")
        true
    } catch (e: Exception) {
        false
    }

    suspend fun workspaces(): List<WorkspaceDto> = decode(raw("/workspaces"))

    suspend fun tasks(): List<TaskDto> = decode(raw("/tasks"))

    suspend fun task(id: String): TaskDto = decode(raw("/tasks/$id"))

    suspend fun chat(id: String): List<ChatMessageDto> = decode(raw("/tasks/$id/chat"))

    suspend fun roleTurns(
        id: String,
        role: String,
        limit: Int = 3,
        afterOffset: Long? = null,
        beforeOffset: Long? = null,
    ): RoleFeedDto {
        val query = buildString {
            append("?limit=$limit")
            if (afterOffset != null) append("&afterOffset=$afterOffset")
            if (beforeOffset != null) append("&beforeOffset=$beforeOffset")
        }
        return decode(raw("/tasks/$id/sessions/$role/turns$query"))
    }

    suspend fun roleTurnSteps(
        id: String,
        role: String,
        turnId: String,
        offset: Int? = null,
        limit: Int = 20,
    ): RoleTurnDto {
        val query = buildString {
            append("?turn=${URLEncoder.encode(turnId, "UTF-8")}")
            append("&limit=$limit")
            if (offset != null) append("&offset=$offset")
        }
        return decode(raw("/tasks/$id/sessions/$role/steps$query"))
    }

    suspend fun roleStepDetail(id: String, role: String, offsets: List<Long>): RoleStepDetailDto =
        decode(raw("/tasks/$id/sessions/$role/step?offsets=${offsets.joinToString(",")}"))

    suspend fun draft(id: String): DraftDto = decode(raw("/tasks/$id/draft"))

    suspend fun saveDraft(id: String, text: String) {
        raw("/tasks/$id/draft", "PUT", json.encodeToString(DraftSaveDto.serializer(), DraftSaveDto(text)))
    }

    suspend fun sendChat(id: String, message: String) {
        raw("/tasks/$id/chat", "POST", json.encodeToString(ChatSendDto.serializer(), ChatSendDto(message)))
    }

    suspend fun stop(id: String, target: String) {
        raw("/tasks/$id/stop", "POST", json.encodeToString(TargetDto.serializer(), TargetDto(target)))
    }

    suspend fun stopPlan(id: String) {
        raw("/tasks/$id/plan/stop", "POST", "{}")
    }

    suspend fun updateAgents(id: String, patch: AgentsPatchDto): TaskDto =
        decode(raw("/tasks/$id/agents", "PUT", json.encodeToString(AgentsPatchDto.serializer(), patch)))

    suspend fun models(cli: String, refresh: Boolean = false): List<ModelDto> {
        val query = buildString {
            append("/models?cli=")
            append(URLEncoder.encode(cli, "UTF-8"))
            if (refresh) append("&refresh=true")
        }
        return decode(raw(query))
    }

    suspend fun activity(id: String, offset: Int? = null, limit: Int = 100): ActivityPageDto {
        val query = buildString {
            append("/tasks/$id/activity?limit=$limit")
            if (offset != null) append("&offset=$offset")
        }
        return decode(raw(query))
    }

    suspend fun notifications(since: Long): NotificationsDto = decode(raw("/notifications?since=$since"))

    /** 不带 since：后端只回当前 lastSeq，首次初始化用，不会把历史事件当新事件补发。 */
    suspend fun notifications(): NotificationsDto = decode(raw("/notifications"))

    suspend fun createTask(workspaceId: String, title: String? = null): TaskDto =
        decode(raw("/tasks", "POST", json.encodeToString(TaskCreateDto.serializer(), TaskCreateDto(workspaceId, title))))

    suspend fun openWorkspace(path: String): WorkspaceDto =
        decode(raw("/workspaces", "POST", json.encodeToString(WorkspaceOpenDto.serializer(), WorkspaceOpenDto(path))))
}
