package org.harmion.mote

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CaptureRepositoryFieldsTest {
    @Test
    fun archivingUnsetsTheSnoozeInTheSameEdit() {
        val fields = archiveEditFields(archived = true, archivedAtMicros = 1_795_644_250_000_000L)
        val snooze = fields.single { it.optString("key") == "snoozed_until_micros" }
        assertTrue(snooze.optBoolean("absent"))
        assertFalse(snooze.has("value"))
    }

    @Test
    fun unarchivingOnlyClearsTheArchiveAttributes() {
        val fields = archiveEditFields(archived = false, archivedAtMicros = null)
        assertEquals(2, fields.size)
        assertTrue(fields.any { it.optString("key") == "archived" && it.has("value") })
        assertTrue(fields.any { it.optString("key") == "archived_at_micros" && it.optBoolean("absent") })
    }
}
