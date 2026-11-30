package org.harmion.mote

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CaptureFilterTest {
    private val now = 1_000_000_000_000L
    private val active = Capture("a", "one", 20L, archived = false, pinned = false, token = "1")
    private val activePin = active.copy(id = "b", createdAtMicros = 30L, pinned = true)
    private val archivedEarly = active.copy(
        id = "c",
        createdAtMicros = 40L,
        archived = true,
        archivedAtMicros = 100L,
    )
    private val archivedLate = active.copy(
        id = "d",
        createdAtMicros = 10L,
        archived = true,
        archivedAtMicros = 300L,
        pinned = true,
    )
    private val archivedLegacy = active.copy(
        id = "e",
        createdAtMicros = 50L,
        archived = true,
        archivedAtMicros = null,
    )
    private val captures = listOf(archivedLate, activePin, archivedLegacy, archivedEarly, active)

    @Test
    fun inboxHidesArchivedAndKeepsCreationOrder() {
        assertEquals(
            listOf(active, activePin),
            CaptureFilter(nowMicros = now).applyTo(captures),
        )
        assertEquals(
            listOf(activePin),
            CaptureFilter(pinnedOnly = true, nowMicros = now).applyTo(captures),
        )
    }

    @Test
    fun archivedUsesArchiveTimeOldestFirst() {
        assertEquals(
            listOf(archivedLegacy, archivedEarly, archivedLate),
            CaptureFilter(view = ArchiveView.Archived, nowMicros = now).applyTo(captures),
        )
        assertEquals(
            listOf(archivedLate),
            CaptureFilter(view = ArchiveView.Archived, pinnedOnly = true, nowMicros = now)
                .applyTo(captures),
        )
    }

    @Test
    fun undatedArchivesSortFirstByCreationTime() {
        val olderLegacy = archivedLegacy.copy(id = "f", createdAtMicros = 5L)
        val unordered = listOf(archivedEarly, archivedLegacy, olderLegacy)
        assertEquals(
            listOf(olderLegacy, archivedLegacy, archivedEarly),
            CaptureFilter(view = ArchiveView.Archived, nowMicros = now).applyTo(unordered),
        )
    }

    @Test
    fun archiveTiesUseCreationTimeThenId() {
        val first = archivedLate.copy(id = "g", createdAtMicros = 10L, archivedAtMicros = 200L)
        val second = archivedLate.copy(id = "h", createdAtMicros = 20L, archivedAtMicros = 200L)
        assertEquals(
            listOf(first, second),
            CaptureFilter(view = ArchiveView.Archived, nowMicros = now).applyTo(listOf(second, first)),
        )
    }

    @Test
    fun archiveTiesUseIdWhenCreationTimeAlsoTies() {
        val first = archivedLate.copy(id = "g", createdAtMicros = 10L, archivedAtMicros = 200L)
        val second = archivedLate.copy(id = "h", createdAtMicros = 10L, archivedAtMicros = 200L)
        assertEquals(
            listOf(first, second),
            CaptureFilter(view = ArchiveView.Archived, nowMicros = now).applyTo(listOf(second, first)),
        )
    }

    @Test
    fun missingTimesAndTiesHaveDeterministicOrderAcrossSnapshots() {
        val undated = active.copy(id = "z", createdAtMicros = null)
        val sameTime = active.copy(id = "b", pinned = true)
        val unordered = listOf(sameTime, active, undated)
        val expected = listOf(undated, active, sameTime)
        val filter = CaptureFilter(nowMicros = now)
        assertEquals(expected, filter.applyTo(unordered))
        assertEquals(expected, filter.applyTo(unordered.reversed()))
    }

    @Test
    fun futureSnoozesLeaveTheInboxForTheSnoozedView() {
        val near = active.copy(id = "n", snoozedUntilMicros = now + 60_000_000L)
        val far = active.copy(id = "f", snoozedUntilMicros = now + 120_000_000L)
        val returned = active.copy(id = "r", createdAtMicros = 10L, snoozedUntilMicros = now - 60_000_000L)
        val unordered = listOf(near, active, far, returned)

        assertTrue(near.isSnoozed(now))
        assertFalse(returned.isSnoozed(now))
        assertEquals(
            listOf(active, returned),
            CaptureFilter(nowMicros = now).applyTo(unordered),
        )
        // The nearest deadline sits at the bottom, as in the timeline.
        assertEquals(
            listOf(far, near),
            CaptureFilter(view = ArchiveView.Snoozed, nowMicros = now).applyTo(unordered),
        )
        val pinnedNear = near.copy(pinned = true)
        assertEquals(
            listOf(pinnedNear),
            CaptureFilter(view = ArchiveView.Snoozed, pinnedOnly = true, nowMicros = now)
                .applyTo(listOf(pinnedNear, active)),
        )
    }

    @Test
    fun aReturnedSnoozeUsesItsDeadlineForTheInboxPosition() {
        val returned = active.copy(id = "r", createdAtMicros = 10L, snoozedUntilMicros = now - 60_000_000L)
        val later = active.copy(id = "l", createdAtMicros = now - 30_000_000L)
        assertEquals(
            listOf(returned, later),
            CaptureFilter(nowMicros = now).applyTo(listOf(later, returned)),
        )
        assertEquals(now - 60_000_000L, returned.inboxTime(now))
        assertEquals(10L, returned.createdAtMicros)
    }

    @Test
    fun archivedSnoozesStayOutOfBothActiveViews() {
        val archivedSnoozed = archivedEarly.copy(snoozedUntilMicros = now + 60_000_000L)
        val list = listOf(archivedSnoozed)
        assertTrue(CaptureFilter(view = ArchiveView.Snoozed, nowMicros = now).applyTo(list).isEmpty())
        assertEquals(
            listOf(archivedSnoozed),
            CaptureFilter(view = ArchiveView.Archived, nowMicros = now).applyTo(list),
        )
    }
}
