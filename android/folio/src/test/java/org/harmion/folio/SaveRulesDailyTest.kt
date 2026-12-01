package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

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
    fun `an empty title finds nothing`() {
        assertNull(findDailyPage(listOf(page("p", "")), "  "))
    }
}
