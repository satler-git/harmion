package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.time.Instant
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.parseDayStart

/** How a date title finds its daily page without taking over an ordinary page. */
class SaveRulesDailyTest {
    private fun page(
        id: String,
        title: String,
        vararg attributes: Pair<String, String>,
    ) = Page(
        id = id,
        title = title,
        body = "",
        kinds = setOf("wiki"),
        updatedAt = 0,
        attributes = attributes.map { (key, value) -> PageAttribute("wiki", key, value) },
    )

    @Test
    fun `the period and date identify the daily before its title`() {
        val ordinary = page("p", "2026-12-01")
        val daily = page("d", "Today", "period" to "daily", "date" to "2026-12-01")
        assertEquals("d", findDailyPage(listOf(ordinary, daily), "2026-12-01")?.id)
    }

    @Test
    fun `a period daily is found even when its title is not the date`() {
        val daily = page("d", "Today", "period" to "daily", "date" to "2026-12-01")
        assertEquals("d", findDailyPage(listOf(daily), "2026-12-01")?.id)
    }

    @Test
    fun `the legacy template marker is the fallback`() {
        val daily = page("d", "2026-12-01", "template" to "daily")
        assertEquals("d", findDailyPage(listOf(daily), "2026-12-01")?.id)
    }

    @Test
    fun `a legacy daily is found by date even with another title`() {
        val daily = page("d", "Today", "template" to "daily", "date" to "2026-12-01")
        assertEquals("d", findDailyPage(listOf(daily), "2026-12-01")?.id)
    }

    @Test
    fun `a plain date-titled page is still found`() {
        val ordinary = page("p", "2026-12-01")
        assertEquals("p", findDailyPage(listOf(ordinary), "2026-12-01")?.id)
    }

    @Test
    fun `a daily for another day does not match`() {
        val daily = page("d", "2026-11-30", "period" to "daily", "date" to "2026-11-30")
        assertNull(findDailyPage(listOf(daily), "2026-12-01"))
    }

    @Test
    fun `a page with a date for another day is not reused by its title`() {
        val other = page("o", "2026-12-01", "date" to "2026-12-02")
        assertNull(findDailyPage(listOf(other), "2026-12-01"))
    }

    @Test
    fun `a non-daily period is never reused by its title`() {
        val weekly = page("w", "2026-12-01", "period" to "weekly", "date" to "2026-12-02")
        assertNull(findDailyPage(listOf(weekly), "2026-12-01"))
    }

    private fun micros(text: String): Long =
        Instant.parse(text).let { it.epochSecond * 1_000_000L + it.nano / 1_000L }

    @Test
    fun `the harmion day start shifts the effective today`() {
        val settings =
            ResolvedSettings(
                timezone = "Asia/Tokyo",
                dayStart = parseDayStart("05:00"),
            )
        assertEquals(
            "2026-12-21",
            dailyToday(settings, micros("2026-12-21T19:30:00Z")).toString(),
        )
        assertEquals(
            "2026-12-22",
            dailyToday(settings, micros("2026-12-21T20:00:00Z")).toString(),
        )
    }

    @Test
    fun `the harmion timezone determines the logical date`() {
        val now = micros("2026-12-22T00:30:00Z")
        assertEquals(
            "2026-12-21",
            dailyToday(ResolvedSettings(timezone = "America/Los_Angeles"), now).toString(),
        )
        assertEquals(
            "2026-12-22",
            dailyToday(ResolvedSettings(timezone = "Asia/Tokyo"), now).toString(),
        )
    }

    @Test
    fun `an empty title finds nothing`() {
        assertNull(findDailyPage(listOf(page("p", "")), "  "))
    }
}
