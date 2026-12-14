package org.harmion.folio

import android.content.Context

/** App settings that are not content. */
class SettingsStore(context: Context) {
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)

    fun dailyTemplate(): String? = prefs.getString("daily_template", null)

    fun setDailyTemplate(id: String?) {
        prefs
            .edit()
            .apply {
                if (id == null) remove("daily_template") else putString("daily_template", id)
            }
            .apply()
    }

    fun listContinuation(): Boolean = prefs.getBoolean("list_continuation", true)

    fun setListContinuation(enabled: Boolean) {
        prefs.edit().putBoolean("list_continuation", enabled).apply()
    }

    fun textSize(): BodyTextSize =
        when (prefs.getString("text_size", null)) {
            BodyTextSize.Small.storageKey -> BodyTextSize.Small
            BodyTextSize.Large.storageKey -> BodyTextSize.Large
            else -> BodyTextSize.Medium
        }

    fun setTextSize(size: BodyTextSize) {
        prefs.edit().putString("text_size", size.storageKey).apply()
    }

    /** Debug-only: log link-resolution failures for the next occurrence. */
    fun linkTrace(): Boolean = prefs.getBoolean("link_trace", false)

    fun setLinkTrace(enabled: Boolean) {
        prefs.edit().putBoolean("link_trace", enabled).apply()
    }
}
