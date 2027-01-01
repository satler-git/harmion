package org.harmion.sdk

import java.time.Instant
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HarmionSettingsTest {
    private fun micros(text: String): Long =
        Instant.parse(text).let { it.epochSecond * 1_000_000L + it.nano / 1_000L }

    private fun zone(name: String): ZoneId = ZoneId.of(name)

    @Test
    fun `day start parses strict zero padded values`() {
        assertEquals(DayStart(0, 0), parseDayStart("00:00"))
        assertEquals(DayStart(11, 59), parseDayStart("11:59"))
        assertEquals(DayStart(4, 30), parseDayStart("04:30"))
        assertEquals("04:30", formatDayStart(parseDayStart("04:30")!!))
    }

    @Test
    fun `day start rejects unpadded out of range and non numeric values`() {
        for (invalid in listOf("4:00", "12:00", "24:00", "04:60", "-1:00", "04:3", "04:300", "ab:cd")) {
            assertNull("$invalid must be rejected", parseDayStart(invalid))
        }
    }

    @Test
    fun `timezone validation accepts iana names and rejects garbage`() {
        for (valid in listOf("Asia/Tokyo", "UTC", "America/Los_Angeles", "asia/tokyo")) {
            assertTrue("$valid must be valid", validateTimezone(valid))
        }
        for (invalid in listOf("", "Not/AZone", " Asia/Tokyo", "Asia/Tokyo ", "Etc/Unknown")) {
            assertFalse("$invalid must be rejected", validateTimezone(invalid))
        }
    }

    @Test
    fun `resolve timezone uses valid values and falls back for invalid ones`() {
        assertEquals("Asia/Tokyo", resolveTimezone("Asia/Tokyo").id)
        assertEquals("Asia/Tokyo", resolveTimezone("  Asia/Tokyo ").id)
        assertEquals(resolveTimezone(null).id, resolveTimezone("Not/AZone").id)
    }

    @Test
    fun `day start boundary switches the logical date`() {
        val tokyo = zone("Asia/Tokyo")
        val dayStart = parseDayStart("04:30")!!
        assertEquals("2024-01-01", logicalDate(micros("2024-01-02T04:29:00+09:00"), tokyo, dayStart))
        assertEquals("2024-01-02", logicalDate(micros("2024-01-02T04:30:00+09:00"), tokyo, dayStart))
        assertEquals("2024-01-02", logicalDate(micros("2024-01-02T23:59:00+09:00"), tokyo, dayStart))
    }

    @Test
    fun `midnight day start keeps the calendar date`() {
        val tokyo = zone("Asia/Tokyo")
        val dayStart = parseDayStart("00:00")!!
        assertEquals("2024-01-01", logicalDate(micros("2024-01-01T00:00:00+09:00"), tokyo, dayStart))
        assertEquals("2024-01-01", logicalDate(micros("2024-01-01T00:00:00Z"), tokyo, dayStart))
    }

    @Test
    fun `same instant maps to each zones calendar and clock`() {
        val instant = micros("2024-01-01T00:00:00Z")
        val dayStart = parseDayStart("04:30")!!
        val cases =
            listOf(
                Triple("Asia/Tokyo", "2024-01-01", "09:00") to "2024-01-01 09:00:00",
                Triple("UTC", "2023-12-31", "00:00") to "2024-01-01 00:00:00",
                Triple("America/Los_Angeles", "2023-12-31", "16:00") to "2023-12-31 16:00:00",
            )
        for ((expected, now) in cases) {
            val (name, date, hhmm) = expected
            val timeZone = zone(name)
            assertEquals(name, date, logicalDate(instant, timeZone, dayStart))
            assertEquals(name, hhmm, formatLocalHhmm(instant, timeZone))
            assertEquals(name, now, formatLocalNow(instant, timeZone))
        }
    }

    @Test
    fun `dst spring gap uses the transition instant as the boundary`() {
        val losAngeles = zone("America/Los_Angeles")
        val dayStart = parseDayStart("02:30")!!
        // 2024-03-10 02:00 PST jumps to 03:00 PDT at 10:00Z.
        assertEquals("2024-03-09", logicalDate(micros("2024-03-10T09:59:59Z"), losAngeles, dayStart))
        assertEquals("2024-03-10", logicalDate(micros("2024-03-10T10:00:00Z"), losAngeles, dayStart))
        assertEquals(
            30L * 60 * 1000,
            millisUntilNextDayBoundary(micros("2024-03-10T09:30:00Z"), losAngeles, dayStart),
        )
        assertEquals(
            (23L * 60 * 60 * 1000) + (30L * 60 * 1000),
            millisUntilNextDayBoundary(micros("2024-03-10T10:00:00Z"), losAngeles, dayStart),
        )
    }

    @Test
    fun `dst fall fold handles both occurrences of day start`() {
        val losAngeles = zone("America/Los_Angeles")
        val dayStart = parseDayStart("01:30")!!
        // 2024-11-03 02:00 PDT falls back to 01:00 PST at 09:00Z.
        assertEquals("2024-11-02", logicalDate(micros("2024-11-03T08:29:00Z"), losAngeles, dayStart))
        assertEquals("2024-11-03", logicalDate(micros("2024-11-03T08:30:00Z"), losAngeles, dayStart))
        assertEquals("2024-11-02", logicalDate(micros("2024-11-03T09:00:00Z"), losAngeles, dayStart))
        assertEquals("2024-11-03", logicalDate(micros("2024-11-03T09:30:00Z"), losAngeles, dayStart))
        assertEquals(
            30L * 60 * 1000,
            millisUntilNextDayBoundary(micros("2024-11-03T08:00:00Z"), losAngeles, dayStart),
        )
        assertEquals(
            45L * 60 * 1000,
            millisUntilNextDayBoundary(micros("2024-11-03T08:45:00Z"), losAngeles, dayStart),
        )
        assertEquals(
            15L * 60 * 1000,
            millisUntilNextDayBoundary(micros("2024-11-03T09:15:00Z"), losAngeles, dayStart),
        )
        assertEquals(
            24L * 60 * 60 * 1000,
            millisUntilNextDayBoundary(micros("2024-11-03T09:30:00Z"), losAngeles, dayStart),
        )
    }

    @Test
    fun `next boundary is positive before the boundary and rounds up`() {
        val tokyo = zone("Asia/Tokyo")
        val dayStart = parseDayStart("04:30")!!
        assertEquals(
            1L,
            millisUntilNextDayBoundary(micros("2024-01-02T04:29:59.999500+09:00"), tokyo, dayStart),
        )
        assertEquals(
            60L * 1000,
            millisUntilNextDayBoundary(micros("2024-01-02T04:29:00+09:00"), tokyo, dayStart),
        )
        assertEquals(
            24L * 60 * 60 * 1000,
            millisUntilNextDayBoundary(micros("2024-01-02T04:30:00+09:00"), tokyo, dayStart),
        )
    }

    @Test
    fun `settings merge orders by updated at desc then id asc`() {
        val older =
            SettingsContent(
                id = "id-older",
                updatedAt = 100,
                attributes =
                    listOf(
                        SettingsAttribute(HARMION_TIMEZONE, "UTC"),
                        SettingsAttribute(FOLIO_DAILY_TEMPLATE, "old-daily"),
                    ),
            )
        val newerB =
            SettingsContent(
                id = "id-b",
                updatedAt = 200,
                attributes =
                    listOf(
                        SettingsAttribute(HARMION_TIMEZONE, "Asia/Tokyo"),
                        SettingsAttribute(FOLIO_HOME_SORT, "linked"),
                    ),
            )
        val newerA =
            SettingsContent(
                id = "id-a",
                updatedAt = 200,
                attributes =
                    listOf(
                        SettingsAttribute(HARMION_TIMEZONE, "America/Los_Angeles"),
                        SettingsAttribute(FOLIO_DAILY_TEMPLATE, "a-daily"),
                    ),
            )
        val resolved = resolveSettings(listOf(older, newerB, newerA))
        assertEquals("America/Los_Angeles", resolved.timezone)
        assertEquals("a-daily", resolved.folioDailyTemplate)
        assertEquals("linked", resolved.folioHomeSort)
        assertNull(resolved.folioNewPageTemplate)
    }

    @Test
    fun `settings merge skips empty invalid and untrimmed values per key`() {
        val high =
            SettingsContent(
                id = "high",
                updatedAt = 300,
                attributes =
                    listOf(
                        SettingsAttribute(HARMION_TIMEZONE, "   "),
                        SettingsAttribute(HARMION_DAY_START, "12:00"),
                        SettingsAttribute(FOLIO_NEW_PAGE_TEMPLATE, ""),
                    ),
            )
        val middle =
            SettingsContent(
                id = "middle",
                updatedAt = 200,
                attributes =
                    listOf(
                        SettingsAttribute(HARMION_TIMEZONE, "Not/AZone"),
                        SettingsAttribute(HARMION_DAY_START, " 04:30 "),
                        SettingsAttribute(FOLIO_NEW_PAGE_TEMPLATE, " page-tpl "),
                    ),
            )
        val low =
            SettingsContent(
                id = "low",
                updatedAt = 100,
                attributes =
                    listOf(
                        SettingsAttribute(HARMION_TIMEZONE, "UTC"),
                        SettingsAttribute(HARMION_DAY_START, "01:00"),
                        SettingsAttribute(FOLIO_NEW_PAGE_TEMPLATE, "low-tpl"),
                    ),
            )
        val resolved = resolveSettings(listOf(low, high, middle))
        assertEquals("UTC", resolved.timezone)
        assertEquals(DayStart(4, 30), resolved.dayStart)
        assertEquals("page-tpl", resolved.folioNewPageTemplate)
    }

    @Test
    fun `resolved settings default day start to midnight and honor timezone`() {
        val resolved = ResolvedSettings(timezone = "Asia/Tokyo")
        assertEquals(DayStart.MIDNIGHT, resolved.dayStartOrMidnight())
        assertEquals("Asia/Tokyo", resolved.resolveTimezone().id)
    }
}
