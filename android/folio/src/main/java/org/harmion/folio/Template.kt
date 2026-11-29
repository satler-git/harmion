package org.harmion.folio

import java.time.LocalDate

private val VARIABLE = Regex("""\{([A-Za-z_][A-Za-z0-9_.]*)(?:\|([^}]*))?\}""")

/**
 * Fills a template's variables for a new page (D-37): `{title}` takes the new
 * title, `{today}` / `{yesterday}` the date, and an optional strftime-like
 * filter (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`). Unknown variables stay as written
 * so a typo is visible in the page instead of silently disappearing.
 */
fun renderTemplate(body: String, title: String, today: LocalDate): String =
    VARIABLE.replace(body) { match ->
        val name = match.groupValues[1]
        val format = match.groupValues[2].ifEmpty { "%Y-%m-%d" }
        when (name) {
            "title" -> title
            "today" -> formatDate(today, format)
            "yesterday" -> formatDate(today.minusDays(1), format)
            else -> match.value
        }
    }

private fun formatDate(date: LocalDate, format: String): String =
    format
        .replace("%Y", date.year.toString().padStart(4, '0'))
        .replace("%m", date.monthValue.toString().padStart(2, '0'))
        .replace("%d", date.dayOfMonth.toString().padStart(2, '0'))
        .replace("%H", "00")
        .replace("%M", "00")
        .replace("%S", "00")
