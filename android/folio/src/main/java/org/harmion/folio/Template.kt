package org.harmion.folio

import java.time.LocalDate
import org.harmion.folio.core.renderTemplate as coreRenderTemplate

/**
 * Fills a template's variables for a new page (D-37): `{title}` takes the new
 * title, `{today}` / `{yesterday}` the date, and an optional strftime-like
 * filter (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`). Unknown variables stay as written.
 */
fun renderTemplate(body: String, title: String, today: LocalDate): String =
    coreRenderTemplate(body, title, today.toString(), today.minusDays(1).toString())
