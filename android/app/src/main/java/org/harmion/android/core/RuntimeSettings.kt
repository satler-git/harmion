package org.harmion.android.core

import android.content.Context
import android.content.Intent
import androidx.core.content.ContextCompat
import org.harmion.android.service.KeepAliveService

/** Small process-wide preferences that are not part of the node configuration. */
object RuntimeSettings {
    private const val PREFS = "org.harmion.android.runtime"
    private const val KEY_KEEP_ALIVE = "keep_alive"
    private const val KEY_KEEP_ALIVE_RUNNING = "keep_alive_running"
    private const val KEY_BACKGROUND_GRACE_MINUTES = "background_grace_minutes"
    private const val KEY_WIDGET_STATUS = "widget_status"
    private const val KEY_WIDGET_PEERS = "widget_peers"

    fun keepAlive(context: Context): Boolean =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY_KEEP_ALIVE, false)

    fun setKeepAlive(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_KEEP_ALIVE, enabled)
            .apply()
    }

    /**
     * How long an approved SDK client's lease keeps the node warm after its
     * last foreground heartbeat. Zero means stop as soon as the lease is released.
     */
    fun backgroundGraceMinutes(context: Context): Int {
        val stored =
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getInt(KEY_BACKGROUND_GRACE_MINUTES, DEFAULT_BACKGROUND_GRACE_MINUTES)
        return if (stored in BACKGROUND_GRACE_OPTIONS) stored else DEFAULT_BACKGROUND_GRACE_MINUTES
    }

    fun setBackgroundGraceMinutes(context: Context, minutes: Int) {
        val value = minutes.takeIf { it in BACKGROUND_GRACE_OPTIONS } ?: DEFAULT_BACKGROUND_GRACE_MINUTES
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_BACKGROUND_GRACE_MINUTES, value)
            .apply()
    }

    fun backgroundGraceMillis(context: Context): Long = backgroundGraceMinutes(context) * 60_000L

    /**
     * Start the optional always-on service.
     *
     * A `dataSync` foreground service can be refused for two different reasons:
     * the Android 15 six-hour daily budget is exhausted (reported from
     * `startForeground` inside the service) or the process is in the background
     * and a start is not allowed (API 31+). Only the budget is a reason to turn
     * the opt-in off; a background-start refusal is temporary, so the preference
     * is kept and [ensureKeepAlive] retries from the foreground. Returns whether
     * the start request was accepted.
     */
    fun startKeepAlive(context: Context): Boolean =
        try {
            ContextCompat.startForegroundService(
                context,
                Intent(context, KeepAliveService::class.java),
            )
            true
        } catch (_: IllegalStateException) {
            // ForegroundServiceStartNotAllowedException (API 31+) extends
            // IllegalStateException; catching the base type also covers API 29-30
            // without naming a class that is absent there. The preference is left
            // alone: a later foreground start can succeed.
            false
        }

    /**
     * Retry an opted-in always-on start. Called when the app reaches the
     * foreground, where a start is always allowed.
     */
    fun ensureKeepAlive(context: Context) {
        if (keepAlive(context)) startKeepAlive(context)
    }

    /** Whether the always-on service is currently running (best effort). */
    fun keepAliveRunning(context: Context): Boolean =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getBoolean(KEY_KEEP_ALIVE_RUNNING, false)

    fun setKeepAliveRunning(context: Context, running: Boolean) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_KEEP_ALIVE_RUNNING, running)
            .apply()
    }

    fun stopKeepAlive(context: Context) {
        context.stopService(Intent(context, KeepAliveService::class.java))
    }

    val BACKGROUND_GRACE_OPTIONS = listOf(0, 5, 15)
    const val DEFAULT_BACKGROUND_GRACE_MINUTES = 5

    /** Compact state for the home-screen widget; no identifiers or secrets. */
    data class WidgetState(val status: String, val peers: Int)

    fun widgetState(context: Context): WidgetState {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return WidgetState(
            status = prefs.getString(KEY_WIDGET_STATUS, "未起動").orEmpty(),
            peers = prefs.getInt(KEY_WIDGET_PEERS, 0),
        )
    }

    fun writeWidgetState(context: Context, status: String, peers: Int) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_WIDGET_STATUS, status)
            .putInt(KEY_WIDGET_PEERS, peers)
            .apply()
    }
}
