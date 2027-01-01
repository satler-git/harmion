package org.harmion.folio

import java.time.LocalDate
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Test
import org.harmion.sdk.ResolvedSettings

class TemplateTest {
    private val today = LocalDate.of(2026, 11, 29)

    @Test
    fun `title and dates are substituted`() {
        assertEquals(
            "2026-11-29\n2026-11-28\n読書メモ",
            renderTemplate("{today}\n{yesterday}\n{title}", "読書メモ", today),
        )
    }

    @Test
    fun `filters format the date`() {
        assertEquals(
            "11/29 2026/11/28",
            renderTemplate("{today|%m/%d} {yesterday|%Y/%m/%d}", "", today),
        )
    }

    @Test
    fun `unknown variables stay visible`() {
        assertEquals("{author} x", renderTemplate("{author} {title}", "x", today))
    }

    @Test
    fun `braces without a name are left alone`() {
        assertEquals("{{ }} x", renderTemplate("{{ }} {title}", "x", today))
    }

    private fun micros(text: String): Long =
        Instant.parse(text).let { it.epochSecond * 1_000_000L + it.nano / 1_000L }

    @Test
    fun `now follows the configured timezone on today`() {
        val settings = ResolvedSettings(timezone = "Asia/Tokyo")
        val now = micros("2026-11-29T04:30:00+09:00")
        assertEquals(
            "2026-11-29 04:30:00",
            templateNowString(today, today, settings, now),
        )
        assertEquals(
            "2026-11-29 04:30",
            renderTemplate(
                "{now|%Y-%m-%d %H:%M}",
                "",
                today,
                templateNowString(today, today, settings, now),
            ),
        )
    }

    @Test
    fun `now uses the zone wall clock even when the local date differs`() {
        val settings = ResolvedSettings(timezone = "America/Los_Angeles")
        val now = micros("2026-11-29T00:00:00Z")
        assertEquals(
            "2026-11-28 16:00:00",
            templateNowString(LocalDate.of(2026, 11, 28), LocalDate.of(2026, 11, 28), settings, now),
        )
    }

    @Test
    fun `now on another day is that date at midnight`() {
        val other = LocalDate.of(2026, 11, 28)
        assertEquals(
            "2026-11-28 00:00:00",
            templateNowString(other, today, ResolvedSettings(timezone = "Asia/Tokyo"), 0L),
        )
    }
}
