package org.harmion.folio

import java.time.LocalDate
import java.time.LocalDateTime
import org.junit.Assert.assertEquals
import org.junit.Test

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

    @Test
    fun `now receives the current local time`() {
        assertEquals(
            "2026-11-29 04:30",
            renderTemplate(
                "{now|%Y-%m-%d %H:%M}",
                "",
                today,
                templateNowString(today, today, LocalDateTime.of(2026, 11, 29, 4, 30)),
            ),
        )
    }
}
