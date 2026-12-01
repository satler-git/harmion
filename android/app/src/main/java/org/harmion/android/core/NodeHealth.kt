package org.harmion.android.core

/** Coarse runtime state. The management UI and the recovery loop share it. */
enum class NodePhase {
    /** No runtime is running and none is being started. */
    STOPPED,

    /** A start call is in flight. */
    STARTING,

    /** The runtime answered a status call. */
    RUNNING,

    /** The runtime is not healthy but automatic recovery is still in progress. */
    DEGRADED,

    /** Automatic recovery gave up; the user has to retry explicitly. */
    FAILED,
}

/**
 * Health of the embedded runtime.
 *
 * This is host state, not node state: it survives a failed start and is cleared
 * by a successful status read. The native status view remains authoritative for
 * sync progress and peer counts.
 */
data class NodeHealth(
    val phase: NodePhase = NodePhase.STOPPED,
    val lastErrorCode: String? = null,
    val lastErrorMessage: String? = null,
    val consecutiveFailures: Int = 0,
    val restarts: Int = 0,
    val nextRetryAtMillis: Long? = null,
    val lastHealthyAtMillis: Long? = null,
)

/**
 * Bounded recovery policy.
 *
 * Start failures are retried a few times with exponential backoff. A runtime
 * that stops answering status calls is restarted once; a restart uses the same
 * start path and therefore the same retry budget. Counters are intentionally
 * simple so the behaviour is testable without Android or the native library.
 */
internal object RecoveryPolicy {
    /** Total start attempts (the first try plus automatic retries). */
    const val MAX_START_ATTEMPTS = 4

    /** Consecutive status failures before the runtime is restarted. */
    const val MAX_STATUS_FAILURES = 3

    /** Restarts allowed after status failures before the UI must retry. */
    const val MAX_RECOVERIES = 3

    /** Consecutive successful status reads that make a recovery stable. */
    const val STABLE_STATUS_READS = 3

    /** Total WorkManager attempts for a transient background sync failure. */
    const val MAX_SYNC_ATTEMPTS = 4

    private val BACKOFF_MILLIS = longArrayOf(1_000, 5_000, 15_000, 60_000)

    /** Delay after [attempt] failed start attempts; 1 is the first failure. */
    fun backoffMillis(attempt: Int): Long =
        BACKOFF_MILLIS[(attempt - 1).coerceIn(0, BACKOFF_MILLIS.lastIndex)]

    /** True when another automatic start should follow this failure. */
    fun shouldAutoRetry(attempt: Int): Boolean = attempt < MAX_START_ATTEMPTS

    /** True when a status watchdog should restart the runtime. */
    fun shouldRestartAfterStatusFailures(failures: Int): Boolean =
        failures >= MAX_STATUS_FAILURES

    /** True while [recoveries] is within the watchdog restart budget. */
    fun shouldRecover(recoveries: Int): Boolean = recoveries <= MAX_RECOVERIES
}
