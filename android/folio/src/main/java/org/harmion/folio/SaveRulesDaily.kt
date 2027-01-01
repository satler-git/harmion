package org.harmion.folio

import java.time.LocalDate
import org.harmion.folio.core.dailyPriorityMatch as coreDailyPriorityMatch
import org.harmion.sdk.ResolvedSettings
import org.harmion.sdk.logicalDate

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

/** The logical daily date for [nowMicros] under the resolved settings. */
internal fun dailyToday(
    settings: ResolvedSettings,
    nowMicros: Long = nowMicros(),
): LocalDate =
    LocalDate.parse(
        logicalDate(nowMicros, settings.resolveTimezone(), settings.dayStartOrMidnight())
    )
