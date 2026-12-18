package org.harmion.mote

internal enum class MoteConnection { Loading, NeedsApproval, Approving, Ready, Unavailable, Failed }

/** Signals that are worth touching only after the write has actually landed. */
internal enum class MoteHapticEvent { Saved, Deleted, LongAppended, LongFinished }

internal data class MoteUiState(
    val connection: MoteConnection = MoteConnection.Loading,
    val captures: List<Capture> = emptyList(),
    val draft: String = "",
    val photoId: String? = null,
    val pending: Boolean = false,
    val busy: Boolean = false,
    val message: String? = null,
    val draftAvailable: Boolean = false,
    val archiveNotice: ArchiveNotice? = null,
    val archivePreviews: Map<String, ArchivePreview> = emptyMap(),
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
    val search: MoteSearchUi = MoteSearchUi(),
) {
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
