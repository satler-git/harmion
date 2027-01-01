package org.harmion.folio

import android.util.Log
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withLock
import org.harmion.sdk.FOLIO_DAILY_TEMPLATE
import org.harmion.sdk.FOLIO_HOME_SORT
import org.harmion.sdk.FOLIO_NEW_PAGE_TEMPLATE
import org.harmion.sdk.HARMION_DAY_START
import org.harmion.sdk.HARMION_TIMEZONE
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.parseDayStart
import org.harmion.sdk.validateTimezone

internal data class PendingSetting(val value: String?)

/** Overlay local pending choices onto settings read from the cluster. */
internal fun applyPendingSettings(
    resolved: ResolvedSettings,
    pending: Map<String, PendingSetting>,
): ResolvedSettings {
    var result = resolved
    for ((key, setting) in pending) {
        result =
            when (key) {
                HARMION_TIMEZONE -> result.copy(timezone = setting.value)
                HARMION_DAY_START -> result.copy(dayStart = setting.value?.let(::parseDayStart))
                FOLIO_DAILY_TEMPLATE -> result.copy(folioDailyTemplate = setting.value)
                FOLIO_NEW_PAGE_TEMPLATE -> result.copy(folioNewPageTemplate = setting.value)
                FOLIO_HOME_SORT -> result.copy(folioHomeSort = setting.value)
                else -> result
            }
    }
    return result
}

internal fun FolioViewModel.setDailyTemplate(id: String?) {
    settingsStore.setDailyTemplate(id)
    setPendingSetting(FOLIO_DAILY_TEMPLATE, id)
}

internal fun FolioViewModel.setTimezone(value: String?) {
    val normalized = value?.trim()?.takeIf { it.isNotEmpty() }
    if (normalized != null && !validateTimezone(normalized)) return
    setPendingSetting(HARMION_TIMEZONE, normalized)
}

internal fun FolioViewModel.setDayStart(value: String?) {
    val normalized = value?.trim()?.takeIf { it.isNotEmpty() }
    if (normalized != null && parseDayStart(normalized) == null) return
    setPendingSetting(HARMION_DAY_START, normalized)
}

private fun FolioViewModel.setPendingSetting(key: String, value: String?) {
    val pending = PendingSetting(value)
    pendingSettings[key] = pending
    _state.update { current ->
        current.copy(
            resolvedSettings =
                applyPendingSettings(current.resolvedSettings, mapOf(key to pending)),
        )
    }
    syncPendingSettings()
}

/** Pushes queued settings edits to the cluster one key at a time. */
internal fun FolioViewModel.syncPendingSettings() {
    if (!_state.value.live || session == null) return
    if (settingsSyncJob?.isActive == true) return
    settingsSyncJob =
        viewModelScope.launch {
            try {
                while (true) {
                    val key = pendingSettings.keys.firstOrNull() ?: break
                    val pending = pendingSettings[key] ?: break
                    val live = session ?: break
                    if (!_state.value.live || live !== session) break
                    val identity = cachedIdentity ?: break
                    val gateway = SessionSettingsGateway(live, identity)
                    val result =
                        try {
                            settingsMutex.withLock {
                                writeMutex.withLock {
                                    writeSettingsKey(gateway, key, pending.value)
                                }
                            }
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (failure: Exception) {
                            Log.w("Folio", "settings sync failed", failure)
                            break
                        }
                    if (result is SettingsWriteResult.Conflicted) {
                        Log.w("Folio", "settings sync conflicted")
                        break
                    }
                    if (pendingSettings[key] == pending) pendingSettings.remove(key)
                }
            } finally {
                settingsSyncJob = null
            }
        }
}

/** Reads every `harmion-settings` Content and merges it key by key. */
internal suspend fun FolioViewModel.refreshSettingsFromCluster() {
    val live = session ?: return
    val identity = cachedIdentity ?: return
    val gateway = SessionSettingsGateway(live, identity)
    settingsMutex.withLock {
        val resolved =
            try {
                readResolvedSettings(gateway)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                Log.w("Folio", "settings read failed", failure)
                return
            }
        if (live !== session || identity != cachedIdentity) return
        applyClusterSettings(resolved)
    }
}

internal fun FolioViewModel.scheduleSettingsRefresh() {
    if (!_state.value.live || session == null) return
    if (settingsRefreshJob?.isActive == true) return
    settingsRefreshJob =
        viewModelScope.launch {
            try {
                refreshSettingsFromCluster()
            } finally {
                settingsRefreshJob = null
            }
        }
}

internal fun FolioViewModel.applyClusterSettings(resolved: ResolvedSettings) {
    val pending = pendingSettings.toMap()
    val merged = applyPendingSettings(resolved, pending)
    _state.update { it.copy(resolvedSettings = merged) }
    if (FOLIO_DAILY_TEMPLATE !in pending) {
        settingsStore.setDailyTemplate(merged.folioDailyTemplate)
    }
}
