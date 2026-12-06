package org.harmion.mote

import java.time.LocalDateTime
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MoteSnoozeTimesTest {
    private val zone = ZoneId.of("Asia/Tokyo")

    private fun micros(text: String): Long =
        LocalDateTime.parse(text).atZone(zone).toInstant().toEpochMilli() * 1_000L

    @Test
    fun presetsPickMorningsOnTheLocalDate() {
        val now = micros("2026-12-01T10:30:00")
        val presets = snoozePresets(now, zone).associate { it.label to it.atMicros }

        assertEquals(micros("2026-12-02T09:00:00"), presets["明日の朝"])
        assertEquals(micros("2026-12-04T09:00:00"), presets["3日後の朝"])
        assertEquals(micros("2026-12-08T09:00:00"), presets["1週間後の朝"])
        assertEquals(micros("2026-12-15T09:00:00"), presets["2週間後の朝"])
    }

    @Test
    fun everyPresetIsInTheFutureEvenJustAfterMorning() {
        val now = micros("2026-12-01T09:30:00")
        val presets = snoozePresets(now, zone)
        assertEquals(4, presets.size)
        assertTrue(presets.all { it.atMicros > now })
    }

    @Test
    fun labelsUseTodayTomorrowAndTheMonthDay() {
        val now = micros("2026-12-01T10:00:00")
        assertEquals("今日 15:30", snoozeWhen(micros("2026-12-01T15:30:00"), now, zone))
        assertEquals("明日 09:00", snoozeWhen(micros("2026-12-02T09:00:00"), now, zone))
        assertEquals("12月9日 09:00", snoozeWhen(micros("2026-12-09T09:00:00"), now, zone))
    }
}
