package org.harmion.mote

internal data class TimelineEntry(
    /** Unique LazyColumn key. A conflicting pending uses the pending-conflict namespace. */
    val key: String,
    val capture: Capture,
    val pending: Boolean = false,
    val needsReview: Boolean = false,
    /** Queue key used by pending actions; null for node rows. */
    val pendingKey: String? = null,
    val check: PendingCheck = PendingCheck.Idle,
)

/** Everything the timeline derives from the capture list for one frame. */
internal data class TimelineDerivation(
    val entries: List<TimelineEntry>,
    val byId: Map<String, Capture>,
)

/**
 * Runs the full-timeline derivation off the main thread (M-1): preview
 * projection, conflict isolation, filtering/sorting and the ID lookup map.
 */
internal fun deriveTimeline(
    captures: List<Capture>,
    sending: List<PendingRowUi>,
    previews: CapturePreviews,
    archiveView: ArchiveView,
    pinnedOnly: Boolean,
    nowMicros: Long,
    localLongId: String? = null,
): TimelineDerivation =
    TimelineDerivation(
        entries =
            buildTimelineEntries(
                captures = captures,
                sending = sending,
                previews = previews,
                archiveView = archiveView,
                pinnedOnly = pinnedOnly,
                nowMicros = nowMicros,
                localLongId = localLongId,
            ),
        byId = captures.associateBy(Capture::id),
    )

/**
 * Builds the visible timeline with one row per display key.
 *
 * Node rows win when a pending create has the same Content ID. That pending is
 * not shown as a second normal row; it is isolated as a needs-review entry with
 * a dedicated key namespace. Duplicate pending Content IDs are isolated the
 * same way, and nothing is deleted from the journal or queue here.
 */
internal fun buildTimelineEntries(
    captures: List<Capture>,
    sending: List<PendingRowUi>,
    previews: CapturePreviews,
    archiveView: ArchiveView,
    pinnedOnly: Boolean,
    nowMicros: Long,
    localLongId: String? = null,
): List<TimelineEntry> {
    val usedKeys = HashSet<String>()
    val nodeCandidates = LinkedHashMap<String, Capture>()
    val allNodeIds = HashSet<String>()
    for (item in captures) {
        allNodeIds += item.id
        if (item.sessionOpen && item.id == localLongId) continue
        val applied = previews.apply(item) ?: continue
        nodeCandidates.putIfAbsent(applied.id, applied)
    }
    val entries = mutableListOf<TimelineEntry>()
    for ((id, capture) in nodeCandidates) {
        if (usedKeys.add(id)) entries += TimelineEntry(key = id, capture = capture)
    }
    val pendingContentCounts = sending.groupingBy { it.row.id }.eachCount()
    for (pending in sending) {
        val id = pending.row.id
        val duplicateNode = id in allNodeIds
        val duplicatePending = (pendingContentCounts[id] ?: 0) > 1
        val needsReview = duplicateNode || duplicatePending || pending.state == PendingSendState.InFlight
        val key =
            if (duplicateNode || duplicatePending) {
                uniqueTimelineKey("$PENDING_CONFLICT_PREFIX$id", usedKeys)
            } else {
                uniqueTimelineKey(id, usedKeys)
            }
        entries +=
            TimelineEntry(
                key = key,
                capture = pending.row,
                pending = true,
                needsReview = needsReview,
                pendingKey = pending.key,
                check = pending.check,
            )
    }
    return CaptureFilter(archiveView, pinnedOnly, nowMicros).applyTo(entries, TimelineEntry::capture)
}

private fun uniqueTimelineKey(base: String, used: MutableSet<String>): String {
    if (used.add(base)) return base
    var suffix = 2
    while (true) {
        val candidate = "$base#$suffix"
        if (used.add(candidate)) return candidate
        suffix++
    }
}
