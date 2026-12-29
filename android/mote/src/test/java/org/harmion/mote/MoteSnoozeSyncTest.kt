package org.harmion.mote

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MoteSnoozeSyncTest {
    private fun capture(
        id: String,
        body: String = "capture $id",
        archived: Boolean = false,
        snoozedUntilMicros: Long? = null,
    ) =
        Capture(
            id = id,
            body = body,
            createdAtMicros = 0L,
            archived = archived,
            pinned = false,
            token = "token-$id",
            snoozedUntilMicros = snoozedUntilMicros,
        )

    @Test
    fun `unrelated capture updates do not reschedule existing snoozes`() {
        val now = 1_000_000L
        val until = now + 60_000_000L
        val snoozed = capture("a", snoozedUntilMicros = until)
        val first = planSnoozeSync(listOf(snoozed), emptySet(), now)
        assertEquals(1, first.schedule.size)
        assertEquals(1, first.scheduledIds.size)
        assertTrue(first.cancel.isEmpty())

        // An unrelated capture update leaves the existing scheduled reminder
        // untouched (L-2).
        val second =
            planSnoozeSync(
                captures =
                    listOf(
                        snoozed,
                        capture("b"),
                    ),
                previousPending = first.pending,
                nowMicros = now + 1_000L,
                previousScheduled = first.scheduledIds,
            )
        assertTrue(second.schedule.isEmpty())
        assertTrue(second.cancel.isEmpty())
        assertEquals(first.pending, second.pending)

        // A newly snoozed capture is the only one scheduled.
        val third =
            planSnoozeSync(
                captures = listOf(snoozed, capture("c", snoozedUntilMicros = until)),
                previousPending = second.pending,
                nowMicros = now + 2_000L,
                previousScheduled = second.scheduledIds,
            )
        assertEquals(setOf("c"), third.schedule.map { it.id }.toSet())
    }

    @Test
    fun `deadline changes reschedule and removed snoozes cancel`() {
        val now = 1_000_000L
        val until = now + 60_000_000L
        val snoozed = capture("a", snoozedUntilMicros = until)
        val first = planSnoozeSync(listOf(snoozed), emptySet(), now)
        val changedUntil = until + 30_000_000L

        val moved =
            planSnoozeSync(
                captures = listOf(snoozed.copy(snoozedUntilMicros = changedUntil)),
                previousPending = first.pending,
                nowMicros = now + 1_000L,
                previousScheduled = first.scheduledIds,
            )
        assertEquals(listOf("a"), moved.schedule.map { it.id })
        assertEquals(changedUntil, moved.schedule.single().untilMicros)
        assertTrue(moved.cancel.isEmpty())

        val removed =
            planSnoozeSync(
                captures = listOf(snoozed.copy(archived = true)),
                previousPending = first.pending,
                nowMicros = now + 1_000L,
                previousScheduled = first.scheduledIds,
            )
        assertTrue(removed.schedule.isEmpty())
        assertEquals(setOf("a"), removed.cancel)
        assertTrue(removed.scheduledIds.isEmpty())
        assertTrue(removed.pending.isEmpty())
    }
}
