package org.harmion.android.core

/**
 * The only snapshot fields the home-screen widget and runtime notification
 * display. Equality of this value is the distinctUntilChanged key for updates.
 */
internal fun RuntimeSnapshot?.widgetDisplayState(): RuntimeSettings.WidgetState {
    val snapshot = this
    val status =
        if (snapshot?.running != true) {
            "停止中"
        } else {
            when {
                snapshot.syncBlockedCode != null -> "同期待機"
                snapshot.inflight.isNotEmpty() -> "同期中"
                else -> "稼働中"
            }
        }
    return RuntimeSettings.WidgetState(status, snapshot?.peers ?: 0)
}
