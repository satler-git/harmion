package org.harmion.folio

import java.time.LocalDate
import java.time.ZonedDateTime
import org.harmion.folio.core.dailyDateForTime as coreDailyDateForTime
import org.harmion.folio.core.dailyPriorityMatch as coreDailyPriorityMatch
import org.harmion.folio.core.dailyStartHour as coreDailyStartHour

/**
 * Finds the daily page a date title stands for.
 *
 * A daily is identified by `wiki.period=daily` and its `wiki.date`; older pages
 * carry `wiki.template=daily` instead, so that marker is the fallback. Only when
 * no daily carries the date does a page with that title count, which keeps an
 * ordinary date-titled page from being duplicated when it is opened.
 */
internal fun findDailyPage(pages: List<Page>, title: String): Page? {
    if (title.trim().isEmpty()) return null
    var best: Page? = null
    var bestPriority = 0
    for (page in pages) {
        val priority =
            coreDailyPriorityMatch(
                wikiValue(page, "period"),
                wikiValue(page, "date"),
                wikiValue(page, "template"),
                page.title,
                title,
            )
        if (priority > bestPriority) {
            best = page
            bestPriority = priority
        }
    }
    return best
}

private fun wikiValue(page: Page, key: String): String? =
    page.attributes
        .firstOrNull { it.namespace == "wiki" && it.key == key }
        ?.value
        ?.trim()
        ?.takeIf { it.isNotEmpty() }

/**
 * The settings Content that carries Folio's user settings. The subscribed page
 * list is newest-write first, matching the Desktop read order.
 */
private fun dailySettingsPage(pages: List<Page>): Page? =
    pages.firstOrNull { it.isSettings }
        ?: pages.firstOrNull { !it.isSettings && it.title == "設定" }

/** `user.daily-day-start-hour`, with the core 0..6 validation. */
internal fun dailyStartHour(pages: List<Page>): Int {
    val value =
        dailySettingsPage(pages)
            ?.attributes
            ?.firstOrNull { it.namespace == "user" && it.key == "daily-day-start-hour" }
            ?.value
    return coreDailyStartHour(value)
}

/** The daily date for the current local clock, including the start-hour shift. */
internal fun dailyToday(
    pages: List<Page>,
    now: ZonedDateTime = ZonedDateTime.now(),
): LocalDate {
    val local = now.toLocalDate()
    val shifted = coreDailyDateForTime(local.toString(), now.hour, dailyStartHour(pages))
    return runCatching { LocalDate.parse(shifted) }.getOrDefault(local)
}
