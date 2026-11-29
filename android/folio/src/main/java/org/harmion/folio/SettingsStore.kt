package org.harmion.folio

import android.content.Context

/** App settings that are not content: currently the daily template's id. */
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
}
