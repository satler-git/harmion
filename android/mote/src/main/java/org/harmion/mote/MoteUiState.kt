package org.harmion.mote

import org.harmion.sdk.ResolvedSettings

internal enum class MoteConnection { Loading, NeedsApproval, Approving, Ready, Unavailable, Failed }

/** Touch signals for writes. Most fire when the row is shown as written, not when the node answers. */
internal enum class MoteHapticEvent {
    /** A row write is projected ahead of the node's echo. */
    Changed,
    /** A capture is committed to the local queue and no longer occupies the composer. */
    Queued,
    PinnedOn,
    PinnedOff,
    Saved,
    Deleted,
    LongAppended,
    LongFinished,
}

internal data class MoteUiState(
    val connection: MoteConnection = MoteConnection.Loading,
    val captures: List<Capture> = emptyList(),
    val draft: String = "",
    val photoId: String? = null,
    /** True while the composer's own create is being committed locally. */
    val submitting: Boolean = false,
    /** True while the queue holds a create the node has not confirmed. */
    val pending: Boolean = false,
    /** The rows for queued creates, oldest first; they sit at the newest end of the timeline. */
    val sending: List<PendingRowUi> = emptyList(),
    /** Writes this device has in flight. The composer and the send button are not gated by it. */
    val writesInFlight: Int = 0,
    val message: String? = null,
    val draftAvailable: Boolean = false,
    val archiveNotice: ArchiveNotice? = null,
    /** Writes this device made that the node has not echoed through the subscription yet. */
    val previews: CapturePreviews = CapturePreviews(),
    val longCapture: LongCaptureUi? = null,
    val longCaptureVisible: Boolean = false,
    val longCaptureAvailable: Boolean = false,
    val longCaptureStorageFailed: Boolean = false,
    val sharedDraft: String = "",
    val sharedPending: Boolean = false,
    val sharedAvailable: Boolean = false,
    val sharedVisible: Boolean = false,
    val sharedMessage: String? = null,
    val sharedReturn: Long = 0L,
    /** True once a complete snapshot has been shown; cached captures stay visible on reconnect. */
    val snapshotLoaded: Boolean = false,
    /** A persisted read-only snapshot was restored before the node answered. */
    val cacheLoaded: Boolean = false,
    /** When the displayed cached snapshot was last confirmed by the node. */
    val cacheSavedAtMicros: Long? = null,
    /** Target of the short-capture reply currently being composed. */
    val replyTo: String? = null,
    /** Short capture being edited in the home composer. */
    val editingId: String? = null,
    val submittedCaptureId: String? = null,
    val sync: SyncUi = SyncUi(),
    val syncRequestBusy: Boolean = false,
    val wikiCopyAvailable: Boolean = false,
    val wikiCopyGranted: Boolean = false,
    val wikiCopyPending: Boolean = false,
    val wikiCopyBusy: Boolean = false,
    /** Resolved `harmion-settings`; defaults to the device zone and midnight. */
    val settings: ResolvedSettings = ResolvedSettings(),
    val search: MoteSearchUi = MoteSearchUi(),
) {
    /** True while any write is running. It is not a reason to refuse a new one. */
    val busy: Boolean get() = writesInFlight > 0

    override fun toString(): String = "MoteUiState(connection=$connection)"
}

internal data class SyncUi(
    val enabled: Boolean = true,
    val permitted: Boolean = true,
    val blockedCode: String? = null,
    val blockedMessage: String? = null,
    val lastSuccessAtMicros: Long? = null,
    val lastError: String? = null,
    val inFlight: Boolean = false,
    val retrying: Int = 0,
)

internal data class ArchiveNotice(val capture: Capture, val archived: Boolean, val sequence: Long)
internal data class ArchivePreview(val archived: Boolean, val sequence: Long, val archivedAtMicros: Long? = null)

/**
 * The rows as this device expects them while the node's echo is still in flight.
 *
 * Every entry is dropped as soon as a snapshot already shows the written value, so a
 * slow echo never re-forms the row the user just changed and a failed write can be
 * rolled back by removing its entry.
 */
internal data class CapturePreviews(
    val archive: Map<String, ArchivePreview> = emptyMap(),
    val pin: Map<String, Boolean> = emptyMap(),
    /** A null value clears the snooze attribute. */
    val snooze: Map<String, Long?> = emptyMap(),
    val body: Map<String, String> = emptyMap(),
    val deleted: Set<String> = emptySet(),
) {
    /** IDs with a write still to be echoed. Their rows accept no second tap. */
    val ids: Set<String> get() = archive.keys + pin.keys + snooze.keys + body.keys + deleted

    val isEmpty: Boolean
        get() = archive.isEmpty() && pin.isEmpty() && snooze.isEmpty() && body.isEmpty() && deleted.isEmpty()

    /** The row to show for [item], or null when this device deleted it. */
    fun apply(item: Capture): Capture? {
        if (item.id in deleted) return null
        val archived = archive[item.id]
        val pinned = pin[item.id]
        val edited = body[item.id]
        val snoozes = snooze.containsKey(item.id)
        if (archived == null && pinned == null && edited == null && !snoozes) return item
        return item.copy(
            archived = archived?.archived ?: item.archived,
            // An unarchive writes no time, so the projection's null must replace the old one.
            archivedAtMicros = if (archived == null) item.archivedAtMicros else archived.archivedAtMicros,
            pinned = pinned ?: item.pinned,
            snoozedUntilMicros = if (snoozes) snooze[item.id] else item.snoozedUntilMicros,
            body = edited ?: item.body,
        )
    }

    /** Drops the entries a snapshot already shows. */
    fun reconcile(items: List<Capture>): CapturePreviews {
        if (isEmpty) return this
        val byId = items.associateBy(Capture::id)
        return CapturePreviews(
            archive = archive.filter { (id, preview) -> byId[id]?.archived != preview.archived },
            pin = pin.filter { (id, value) -> byId[id]?.pinned != value },
            snooze = snooze.filter { (id, value) ->
                !byId.containsKey(id) || byId[id]?.snoozedUntilMicros != value
            },
            body = body.filter { (id, value) -> byId[id]?.body != value },
            deleted = deleted.filter { it in byId }.toSet(),
        )
    }

    /** Reconcile only the captures a differential event changed or removed. */
    fun reconcile(changed: List<Capture>, removedIds: List<String>): CapturePreviews {
        if (isEmpty) return this
        val byId = changed.associateBy(Capture::id)
        val removed = removedIds.toSet()
        return CapturePreviews(
            archive = archive.filter { (id, preview) ->
                id !in removed && (byId[id]?.archived?.let { it != preview.archived } ?: true)
            },
            pin = pin.filter { (id, value) ->
                id !in removed && (byId[id]?.pinned?.let { it != value } ?: true)
            },
            snooze = snooze.filter { (id, value) ->
                id !in removed && (byId[id] == null || byId[id]?.snoozedUntilMicros != value)
            },
            body = body.filter { (id, value) ->
                id !in removed && (byId[id]?.body?.let { it != value } ?: true)
            },
            deleted = deleted.filter { it !in removed }.toSet(),
        )
    }
}

internal data class LongCaptureUi(
    val captureId: String,
    val body: String = "",
    val draft: String = "",
    val pending: Boolean = false,
    val finishing: Boolean = false,
    val canUseNode: Boolean = false,
    val canFinishLocally: Boolean = false,
    val busy: Boolean = false,
    val message: String? = null,
) {
    override fun toString(): String = "LongCaptureUi(redacted)"
}
