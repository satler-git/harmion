package org.harmion.mote

import java.time.LocalDateTime
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Test

class MoteSnoozeTimesTest {
    private val zone = ZoneId.of("Asia/Tokyo")

    private fun micros(text: String): Long =
        LocalDateTime.parse(text).atZone(zone).toInstant().toEpochMilli() * 1_000L

    @Test
    fun presetsUseTheLocalClockForTheNextMondayAndMorning() {
        val now = micros("2026-12-01T10:00:00")
        val presets = snoozePresets(now, zone).associate { it.label to it.atMicros }

        assertEquals(now + 3_600_000_000L, presets["1時間後"])
        assertEquals(now + 3 * 3_600_000_000L, presets["3時間後"])
        assertEquals(micros("2026-12-02T09:00:00"), presets["明日の朝"])
        assertEquals(micros("2026-12-07T09:00:00"), presets["来週月曜"])
    }

    @Test
    fun aMondaySnoozeGoesToTheFollowingMonday() {
        val monday = micros("2026-12-07T10:00:00")
        val presets = snoozePresets(monday, zone).associate { it.label to it.atMicros }
        assertEquals(micros("2026-12-14T09:00:00"), presets["来週月曜"])
    }

    @Test
    fun labelsUseTodayTomorrowAndTheMonthDay() {
        val now = micros("2026-12-01T10:00:00")
        assertEquals("今日 15:30", snoozeWhen(micros("2026-12-01T15:30:00"), now, zone))
        assertEquals("明日 09:00", snoozeWhen(micros("2026-12-02T09:00:00"), now, zone))
        assertEquals("12月9日 09:00", snoozeWhen(micros("2026-12-09T09:00:00"), now, zone))
    }
}
