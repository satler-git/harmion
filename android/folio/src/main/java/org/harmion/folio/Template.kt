package org.harmion.folio

import java.time.LocalDate
import org.harmion.folio.core.renderTemplate as coreRenderTemplate
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.formatLocalNow

/**
 * Fills a template's variables for a new page (D-37): `{title}` takes the new
 * title, `{today}` / `{yesterday}` the date, and an optional strftime-like
 * filter (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`). Unknown variables stay as written.
 */
fun renderTemplate(
    body: String,
    title: String,
    today: LocalDate,
    now: String = templateNowString(today, today),
): String =
    coreRenderTemplate(body, title, today.toString(), today.minusDays(1).toString(), now)

/**
 * `{now}` is the real local clock on the effective current day and midnight on
 * any other day, matching Desktop's daily template expansion.
 */
internal fun templateNowString(
    date: LocalDate,
    today: LocalDate,
    settings: ResolvedSettings = ResolvedSettings(),
    now: Long = nowMicros(),
): String =
    if (date == today) {
        formatLocalNow(now, settings.resolveTimezone())
    } else {
        "$date 00:00:00"
    }
