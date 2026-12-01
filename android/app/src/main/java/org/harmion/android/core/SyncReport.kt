package org.harmion.android.core

import org.json.JSONObject

/** Per-peer outcome of one manual sync call. */
internal data class SyncOutcome(val synced: Int, val unreachable: Int, val failed: Int)

/**
 * Reads the per-peer report returned by `sync_now`. A transport-level success
 * can still have failed every peer, so the UI must not show success without
 * looking at the report. Retired and conflicted peers are expected to be
 * skipped by the runtime. Reachability failures are ordinary (nodes are not
 * assumed to be online) and stay out of the error count.
 */
internal fun readSyncOutcome(reply: JSONObject): SyncOutcome {
    val peers = reply.optJSONObject("report")?.optJSONArray("peers") ?: return SyncOutcome(0, 0, 0)
    var synced = 0
    var unreachable = 0
    var failed = 0
    for (index in 0 until peers.length()) {
        val peer = peers.optJSONObject(index) ?: continue
        when (peer.optString("error")) {
            "" -> synced++
            "membership" -> Unit
            "timeout", "transport_error", "capacity" -> unreachable++
            else -> failed++
        }
    }
    return SyncOutcome(synced, unreachable, failed)
}

/** What WorkManager should do after one background sync attempt. */
internal enum class SyncWorkerOutcome {
    SUCCESS,
    RETRY,
    FAILURE,
}

/**
 * Decides whether a failed background sync is worth retrying.
 *
 * The runtime already retries individual peers with its own backoff. WorkManager
 * only retries failures of the whole call (the node could not start, the
 * runtime handle disappeared, or the bridge threw), and only a bounded number
 * of times so a permanently broken node does not keep a periodic worker awake.
 */
internal object SyncWorkerPolicy {
    private val TRANSIENT =
        setOf(
            "bridge",
            "codec",
            "io",
            "invalid_json",
            "node",
            "not_running",
            "start_failed",
            "stopped",
            "transport",
            "unknown_handle",
        )

    fun isTransient(code: String): Boolean = code in TRANSIENT

    fun decide(
        initialized: Boolean,
        permitted: Boolean,
        started: Boolean,
        errorCode: String?,
        attempt: Int,
    ): SyncWorkerOutcome {
        // An uninitialized or policy-blocked node is not a failure: there is
        // nothing to retry until the user acts or the policy changes.
        if (!initialized || !permitted) return SyncWorkerOutcome.SUCCESS
        if (!started) {
            return if (attempt < RecoveryPolicy.MAX_SYNC_ATTEMPTS) {
                SyncWorkerOutcome.RETRY
            } else {
                SyncWorkerOutcome.FAILURE
            }
        }
        if (errorCode == null) return SyncWorkerOutcome.SUCCESS
        return if (isTransient(errorCode) && attempt < RecoveryPolicy.MAX_SYNC_ATTEMPTS) {
            SyncWorkerOutcome.RETRY
        } else {
            SyncWorkerOutcome.FAILURE
        }
    }
}
