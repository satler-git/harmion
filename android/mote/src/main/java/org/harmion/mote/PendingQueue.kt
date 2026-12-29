package org.harmion.mote

import java.io.IOException
import org.harmion.sdk.AuthorizationIdentity

internal const val PENDING_CONFLICT_PREFIX = "pending-conflict:"

internal enum class PendingCheck { Idle, Checking, Matched, Mismatch, NotFound, Failed }

internal data class PendingRowUi(
    val key: String,
    val row: Capture,
    val state: PendingSendState,
    val check: PendingCheck = PendingCheck.Idle,
)

internal fun uniquePendingKey(base: String, used: MutableSet<String>): String {
    if (used.add(base)) return base
    val prefixed =
        if (base.startsWith(PENDING_CONFLICT_PREFIX)) "$base:2" else "$PENDING_CONFLICT_PREFIX$base"
    var candidate = prefixed
    var suffix = 2
    while (!used.add(candidate)) {
        candidate = "$prefixed:$suffix"
        suffix++
    }
    return candidate
}

/**
 * Rebuilds the in-memory queue from a journal. Duplicate content IDs are kept
 * (nothing is silently deleted) but forced into [PendingSendState.InFlight]
 * and given distinct queue keys so no view or action collides.
 */
internal fun restorePendingQueue(
    pendings: List<PendingCapture>,
    draft: CaptureDraft,
    nowMicros: Long,
): LinkedHashMap<String, QueuedCapture> {
    val counts = pendings.map { it.contentId }.filter { it.isNotEmpty() }.groupingBy { it }.eachCount()
    val normalized = pendings.map { pending ->
        if ((counts[pending.contentId] ?: 0) > 1) {
            pending.copy(state = PendingSendState.InFlight)
        } else {
            pending
        }
    }
    val queue = LinkedHashMap<String, QueuedCapture>()
    val used = mutableSetOf<String>()
    for (pending in normalized) {
        val row = pendingCaptureRow(pending, draft, nowMicros)
        val key = uniquePendingKey(row.id, used)
        queue[key] = QueuedCapture(key, pending, row)
    }
    return queue
}

/**
 * Pending creates that may be sent automatically after reaching Ready:
 * queued, belonging to the current authorization, and not colliding with a
 * node row or another pending entry. In-flight and duplicate entries are
 * never auto-sent; they require an explicit user decision.
 */
internal fun autoSendCandidates(
    entries: Collection<QueuedCapture>,
    nodeIds: Set<String>,
    currentIdentity: AuthorizationIdentity,
): List<QueuedCapture> {
    val counts = entries.groupingBy { it.pending.contentId }.eachCount()
    return entries.filter { entry ->
        val pending = entry.pending
        pending.state == PendingSendState.Queued &&
            pending.identity == currentIdentity &&
            pending.contentId.isNotEmpty() &&
            pending.contentId !in nodeIds &&
            (counts[pending.contentId] ?: 0) == 1
    }
}

/**
 * Marks one queued create in-flight and persists the whole queue before any
 * node I/O. On write failure the in-memory state is rolled back and false is
 * returned so the caller must not send.
 */
internal suspend fun markPendingInFlight(
    entries: LinkedHashMap<String, QueuedCapture>,
    key: String,
    persist: suspend (List<PendingCapture>) -> Unit,
): Boolean {
    val entry = entries[key] ?: return false
    if (entry.pending.state == PendingSendState.InFlight) return true
    val updated = entry.copy(pending = entry.pending.copy(state = PendingSendState.InFlight))
    entries[key] = updated
    return try {
        persist(entries.values.map { it.pending })
        true
    } catch (_: IOException) {
        if (entries.containsKey(key)) entries[key] = entry
        false
    }
}

/**
 * Removes one pending entry only after the journal write without it succeeds.
 * A failed write leaves the entry in place for retry/verification.
 */
internal suspend fun removePendingDurable(
    entries: LinkedHashMap<String, QueuedCapture>,
    key: String,
    persist: suspend (List<PendingCapture>) -> Unit,
): Boolean {
    if (!entries.containsKey(key)) return false
    val remaining = entries.values.filter { it.key != key }.map { it.pending }
    return try {
        persist(remaining)
        entries.remove(key)
        true
    } catch (_: IOException) {
        false
    }
}

/**
 * Explicit adoption of a pending create already confirmed by a fresh `get`.
 * Only a matched check under the same authorization can clear the entry.
 */
internal suspend fun adoptPendingDurable(
    entries: LinkedHashMap<String, QueuedCapture>,
    key: String,
    check: PendingCheck,
    currentIdentity: AuthorizationIdentity,
    persist: suspend (List<PendingCapture>) -> Unit,
): Boolean {
    val entry = entries[key] ?: return false
    if (check != PendingCheck.Matched) return false
    if (entry.pending.identity != currentIdentity) return false
    return removePendingDurable(entries, key, persist)
}
