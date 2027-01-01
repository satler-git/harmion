package org.harmion.folio

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.sdk.AuthorizationIdentity
import org.harmion.sdk.HARMION_SETTINGS_KIND
import org.harmion.sdk.HarmionException
import org.harmion.sdk.HarmionSession
import org.harmion.sdk.Requests
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.SaveResult
import org.harmion.sdk.SettingsAttribute
import org.harmion.sdk.SettingsContent
import org.harmion.sdk.resolveSettings
import org.json.JSONObject

internal const val HARMION_SETTINGS_TITLE = "Harmion Settings"

/** One `harmion-settings` Content read from a view, including its edit token. */
internal data class SettingsCandidate(
    val id: String,
    val token: String,
    val updatedAt: Long,
    val attributes: List<SettingsAttribute>,
) {
    fun content(): SettingsContent = SettingsContent(id, updatedAt, attributes)
}

/** A Content field for a settings key; a null value removes the attribute. */
internal data class SettingsField(
    val namespace: String,
    val key: String,
    val value: String?,
)

internal fun settingsFieldFor(fullKey: String, value: String?): SettingsField? {
    val separator = fullKey.indexOf('.')
    if (separator <= 0 || separator == fullKey.lastIndex) return null
    return SettingsField(
        namespace = fullKey.substring(0, separator),
        key = fullKey.substring(separator + 1),
        value = value,
    )
}

/** Parse a view only when its single kind is `harmion-settings` (never `wiki`). */
internal fun settingsCandidateFrom(view: JSONObject): SettingsCandidate? {
    val content = view.optJSONObject("content") ?: return null
    val id = content.optString("id").takeIf { it.isNotEmpty() } ?: return null
    val kinds =
        content.optJSONArray("kinds")?.let { array ->
            buildSet {
                for (index in 0 until array.length()) add(array.optString(index))
            }
        }.orEmpty()
    if (kinds != setOf(HARMION_SETTINGS_KIND)) return null
    val token = view.optString("edit_token")
    val updatedAt = view.optString("updated_at").toLongOrNull() ?: 0L
    val attributes =
        content.optJSONArray("attributes")?.let { array ->
            buildList {
                for (index in 0 until array.length()) {
                    val entry = array.optJSONObject(index) ?: continue
                    val namespace = entry.optString("namespace")
                    val key = entry.optString("key")
                    if (namespace.isEmpty() || key.isEmpty()) continue
                    val value =
                        if (entry.isNull("value")) {
                            ""
                        } else {
                            entry.opt("value")?.toString().orEmpty()
                        }
                    add(SettingsAttribute("$namespace.$key", value))
                }
            }
        }.orEmpty()
    return SettingsCandidate(id = id, token = token, updatedAt = updatedAt, attributes = attributes)
}

internal fun settingsContentsFrom(views: List<JSONObject>): List<SettingsContent> =
    views.mapNotNull(::settingsCandidateFrom).map(SettingsCandidate::content)

internal fun resolveSettingsFromViews(views: List<JSONObject>): ResolvedSettings =
    resolveSettings(settingsContentsFrom(views))

internal fun settingsCondition(): JSONObject = Requests.kindIs(HARMION_SETTINGS_KIND)

internal fun settingsCreateRequest(
    id: String,
    kinds: List<String>,
    title: String,
    body: String,
    fields: List<SettingsField>,
    requestId: String = Requests.randomIdHex(),
): String {
    val safeTitle = title.trim().ifEmpty { HARMION_SETTINGS_TITLE }
    val jsonFields =
        buildList {
            add(Requests.body(body))
            add(Requests.attribute("wiki", "title", safeTitle))
            kinds.forEach { add(Requests.kind(it)) }
            fields.forEach { field ->
                val value = field.value ?: return@forEach
                add(Requests.attribute(field.namespace, field.key, value))
            }
        }
    return Requests.create(id, jsonFields, requestId)
}

internal fun settingsEditRequest(
    id: String,
    token: String,
    fields: List<SettingsField>,
    requestId: String = Requests.randomIdHex(),
): String {
    require(fields.isNotEmpty()) { "settings edit needs at least one field" }
    val jsonFields =
        fields.map { field ->
            if (field.value == null) {
                Requests.unsetAttribute(field.namespace, field.key)
            } else {
                Requests.attribute(field.namespace, field.key, field.value)
            }
        }
    return Requests.edit(id, token, jsonFields, requestId)
}

internal interface SettingsGateway {
    suspend fun read(): List<JSONObject>

    suspend fun create(
        kinds: List<String>,
        title: String,
        body: String,
        fields: List<SettingsField>,
    ): SaveResult

    suspend fun edit(
        id: String,
        token: String,
        fields: List<SettingsField>,
    ): SaveResult
}

internal class SessionSettingsGateway(
    private val session: HarmionSession,
    private val identity: AuthorizationIdentity,
) : SettingsGateway {
    override suspend fun read(): List<JSONObject> =
        withContext(Dispatchers.IO) { session.queryAll(settingsCondition(), identity) }

    override suspend fun create(
        kinds: List<String>,
        title: String,
        body: String,
        fields: List<SettingsField>,
    ): SaveResult =
        withContext(Dispatchers.IO) {
            session.save(
                settingsCreateRequest(
                    id = Requests.randomIdHex(),
                    kinds = kinds,
                    title = title,
                    body = body,
                    fields = fields,
                ),
            )
        }

    override suspend fun edit(
        id: String,
        token: String,
        fields: List<SettingsField>,
    ): SaveResult =
        withContext(Dispatchers.IO) {
            session.save(settingsEditRequest(id, token, fields))
        }
}

internal suspend fun readResolvedSettings(gateway: SettingsGateway): ResolvedSettings =
    resolveSettingsFromViews(gateway.read())

internal sealed interface SettingsWriteResult {
    data class Saved(val view: JSONObject?) : SettingsWriteResult

    data object Unchanged : SettingsWriteResult

    data object Conflicted : SettingsWriteResult
}

private val SETTINGS_RETRY_CODES =
    setOf("http_409", "http_410", "token_expired", "invalid_token")

internal fun isSettingsWriteRetryable(failure: HarmionException): Boolean =
    failure.code in SETTINGS_RETRY_CODES ||
        failure.httpStatus == 409 ||
        failure.httpStatus == 410 ||
        failure.apiCode in setOf("token_expired", "conflict")

/**
 * Sets or clears one settings key. A conflicted receipt or a 409/410 response
 * re-reads the latest `harmion-settings` Contents and re-applies only [key].
 */
internal suspend fun writeSettingsKey(
    gateway: SettingsGateway,
    key: String,
    value: String?,
    maxAttempts: Int = 3,
): SettingsWriteResult {
    val field = settingsFieldFor(key, value) ?: return SettingsWriteResult.Conflicted
    for (attempt in 0 until maxAttempts) {
        val candidates =
            gateway
                .read()
                .mapNotNull(::settingsCandidateFrom)
                .sortedWith(
                    compareByDescending<SettingsCandidate> { it.updatedAt }
                        .thenBy { it.id }
                )
        val target = candidates.firstOrNull()
        try {
            val result =
                if (target == null) {
                    if (value == null) return SettingsWriteResult.Unchanged
                    gateway.create(
                        kinds = listOf(HARMION_SETTINGS_KIND),
                        title = HARMION_SETTINGS_TITLE,
                        body = "",
                        fields = listOf(field),
                    )
                } else {
                    gateway.edit(target.id, target.token, listOf(field))
                }
            if (!result.conflicted) return SettingsWriteResult.Saved(result.view)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: HarmionException) {
            if (!isSettingsWriteRetryable(failure)) throw failure
        }
    }
    return SettingsWriteResult.Conflicted
}
