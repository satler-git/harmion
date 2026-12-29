package org.harmion.mote

/** Read projection of one `capture` Content, not a payload to write back in full. */
data class Capture(
    val id: String,
    val body: String,
    /** UTC Unix microseconds recorded on create. Other writers may omit this attribute. */
    val createdAtMicros: Long?,
    val archived: Boolean,
    val pinned: Boolean,
    /** Opaque edit token of the displayed Harmion read view; it is not a credential. */
    val token: String,
    val sessionOpen: Boolean = false,
    /** Finished long captures retain the session attribute with a false value. */
    val isLong: Boolean = sessionOpen,
    /** Capture ID this one replies to, if any. The target may have been deleted. */
    val replyTo: String? = null,
    /**
     * UTC Unix microseconds recorded when the capture was archived.
     * Absent for captures archived before this attribute was introduced.
     */
    val archivedAtMicros: Long? = null,
    /**
     * UTC Unix microseconds when the capture should return to the inbox.
     * A future value keeps an unarchived capture out of the inbox; an expired
     * value only changes where it is shown once it returns.
     */
    val snoozedUntilMicros: Long? = null,
    /** Fields the node reports as conflicted, named `body`, `kinds`, or `namespace/key`. */
    val conflictFields: Set<String> = emptySet(),
    /** The Content was deleted on one side and edited on the other. */
    val deletionConflict: Boolean = false,
    val photoId: String? = null,
) {
    val conflicted: Boolean get() = conflictFields.isNotEmpty() || deletionConflict

    /** Hidden from the inbox while an unarchived snooze is still in the future. */
    fun isSnoozed(nowMicros: Long): Boolean =
        !archived && snoozedUntilMicros != null && snoozedUntilMicros > nowMicros

    /**
     * The time the inbox uses for its day headers and order. A returned snooze
     * takes the deadline position without writing an attribute.
     */
    fun inboxTime(nowMicros: Long): Long? =
        if (!archived && snoozedUntilMicros != null && snoozedUntilMicros <= nowMicros) {
            snoozedUntilMicros
        } else {
            createdAtMicros
        }

    /** The timestamp the selected view shows and groups by. */
    fun displayTime(view: ArchiveView, nowMicros: Long): Long? = when (view) {
        ArchiveView.Snoozed -> snoozedUntilMicros ?: createdAtMicros
        ArchiveView.Inbox -> inboxTime(nowMicros)
        ArchiveView.Archived -> createdAtMicros
    }

    // Avoid including private capture text or the node-local edit token in diagnostic logs.
    override fun toString(): String = "Capture(id=$id)"
}

/** Which archive axis the list shows. */
enum class ArchiveView { Snoozed, Inbox, Archived }

private fun inboxOrder(nowMicros: Long) =
    compareBy<Capture>({ it.inboxTime(nowMicros) }, Capture::id)

/**
 * Oldest archive first. Captures without an archive time sort first, by creation
 * time, so they stay at the top instead of being mixed into the dated sequence.
 */
private val archiveOrder = compareBy<Capture> { it.archivedAtMicros ?: Long.MIN_VALUE }
    .thenBy(Capture::createdAtMicros)
    .thenBy(Capture::id)

/** Farthest deadline first, so the next capture to return sits at the bottom. */
private val snoozedOrder = compareByDescending<Capture> { it.snoozedUntilMicros ?: Long.MIN_VALUE }
    .thenBy(Capture::createdAtMicros)
    .thenBy(Capture::id)

/**
 * Inbox shows unarchived captures that are not snoozed, Archived shows archived
 * captures in archive order, and Snoozed shows future deadlines. Pinning filters
 * whichever view is selected; it never changes the order.
 */
data class CaptureFilter(
    val view: ArchiveView = ArchiveView.Inbox,
    val pinnedOnly: Boolean = false,
    val nowMicros: Long = System.currentTimeMillis() * 1_000L,
) {
    fun matches(capture: Capture): Boolean {
        val inView = when (view) {
            ArchiveView.Snoozed -> capture.isSnoozed(nowMicros)
            ArchiveView.Inbox -> !capture.archived && !capture.isSnoozed(nowMicros)
            ArchiveView.Archived -> capture.archived
        }
        return inView && (!pinnedOnly || capture.pinned)
    }

    private fun order(): Comparator<Capture> =
        when (view) {
            ArchiveView.Snoozed -> snoozedOrder
            ArchiveView.Inbox -> inboxOrder(nowMicros)
            ArchiveView.Archived -> archiveOrder
        }

    fun applyTo(captures: Iterable<Capture>): List<Capture> =
        captures.filter(::matches).sortedWith(order())

    /** Filters and sorts arbitrary rows by their [Capture] projection. */
    fun <T> applyTo(items: Iterable<T>, capture: (T) -> Capture): List<T> {
        val comparator = Comparator<T> { a, b -> order().compare(capture(a), capture(b)) }
        return items.filter { matches(capture(it)) }.sortedWith(comparator)
    }
}
