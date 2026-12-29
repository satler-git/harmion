package org.harmion.mote

/**
 * Bounded, foreground-only reconnect policy.
 *
 * It only decides whether a *connection* may be retried. It never resends a write:
 * the frozen capture request and its manual "再送" path stay untouched.
 */
internal object AutoReconnectPolicy {
    const val MaxAttempts = 2
    const val AttemptTimeoutMillis = 12_000L
    const val RetryDelayMillis = 2_000L
    const val SettleMillis = 300L

    fun shouldAttempt(connection: MoteConnection): Boolean =
        connection == MoteConnection.Unavailable || connection == MoteConnection.Failed

    fun isTerminal(connection: MoteConnection): Boolean = when (connection) {
        MoteConnection.Ready,
        MoteConnection.NeedsApproval,
        MoteConnection.Unavailable,
        MoteConnection.Failed -> true
        MoteConnection.Loading, MoteConnection.Approving -> false
    }
}

/**
 * App foreground lifecycle for the connection transport (H-1). Backgrounding
 * stops every long-lived job; a live connection is published as Unavailable so
 * the existing bounded reconnect reopens it after returning to the foreground.
 */
internal object MoteAppLifecycle {
    fun suspendsConnection(connection: MoteConnection): Boolean = when (connection) {
        MoteConnection.Ready,
        MoteConnection.Loading,
        MoteConnection.Approving -> true
        MoteConnection.NeedsApproval,
        MoteConnection.Unavailable,
        MoteConnection.Failed -> false
    }

    fun background(
        connection: MoteConnection,
        cancelAutoReconnect: () -> Unit,
        cancelConnection: () -> Unit,
        cancelSyncPoll: () -> Unit,
    ): MoteConnection {
        cancelAutoReconnect()
        cancelSyncPoll()
        cancelConnection()
        return if (suspendsConnection(connection)) MoteConnection.Unavailable else connection
    }

    /** Foreground resumes through the bounded reconnect policy. */
    fun resumesOnForeground(connection: MoteConnection): Boolean =
        AutoReconnectPolicy.shouldAttempt(connection)
}
