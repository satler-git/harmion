package org.harmion.mote

import java.time.LocalDate
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.sdk.HARMION_SETTINGS_KIND
import org.harmion.sdk.Requests
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.SettingsAttribute
import org.harmion.sdk.SettingsContent
import org.harmion.sdk.logicalDate
import org.harmion.sdk.resolveSettings
import org.json.JSONObject

internal fun settingsCondition(): JSONObject = Requests.kindIs(HARMION_SETTINGS_KIND)

/** Parse a view only when its single kind is `harmion-settings` (never `wiki`). */
internal fun settingsCandidateFrom(view: JSONObject): SettingsContent? {
    val content = view.optJSONObject("content") ?: return null
    val id = content.optString("id").takeIf { it.isNotEmpty() } ?: return null
    val kinds =
        content.optJSONArray("kinds")?.let { array ->
            buildSet {
                for (index in 0 until array.length()) add(array.optString(index))
            }
        }.orEmpty()
    if (kinds != setOf(HARMION_SETTINGS_KIND)) return null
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
    return SettingsContent(id = id, updatedAt = updatedAt, attributes = attributes)
}

internal fun resolveSettingsFromViews(views: List<JSONObject>): ResolvedSettings =
    resolveSettings(views.mapNotNull(::settingsCandidateFrom))

/**
 * Reads and resolves `harmion-settings`. An old approval without the read grant
 * and a transient node failure both fall back to device-local midnight defaults
 * so the Wiki transfer stays usable.
 */
internal suspend fun readMoteSettings(read: suspend () -> List<JSONObject>): ResolvedSettings =
    try {
        withContext(Dispatchers.IO) { resolveSettingsFromViews(read()) }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        ResolvedSettings()
    }

/** The logical date of [nowMicros] under the configured time zone and day start. */
internal fun logicalToday(nowMicros: Long, settings: ResolvedSettings): LocalDate =
    LocalDate.parse(logicalDate(nowMicros, settings.resolveTimezone(), settings.dayStartOrMidnight()))
