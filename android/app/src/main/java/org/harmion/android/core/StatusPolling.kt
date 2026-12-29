package org.harmion.android.core

/**
 * Adaptive status poll cadence. Active syncs and a runtime that is still
 * starting/recovering are polled at the interactive 2s interval; an idle
 * running node backs off to 10s and then 30s while its snapshot is unchanged.
 */
internal object StatusPolling {
    const val ACTIVE_MILLIS = 2_000L
    const val IDLE_MILLIS = 10_000L
    const val IDLE_MAX_MILLIS = 30_000L
    const val IDLE_POLLS_BEFORE_MAX = 3

    fun delayMillis(snapshot: RuntimeSnapshot?, phase: NodePhase, unchangedPolls: Int): Long {
        val active =
            snapshot == null ||
                snapshot.inflight.isNotEmpty() ||
                phase != NodePhase.RUNNING
        if (active) return ACTIVE_MILLIS
        return if (unchangedPolls >= IDLE_POLLS_BEFORE_MAX) IDLE_MAX_MILLIS else IDLE_MILLIS
    }
}
