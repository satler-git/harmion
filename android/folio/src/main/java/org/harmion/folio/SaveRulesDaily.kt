package org.harmion.folio

/**
 * Finds the daily page a date title stands for.
 *
 * A daily is identified by `wiki.period=daily` and its `wiki.date`; older pages
 * carry `wiki.template=daily` instead, so that marker is the fallback. Only when
 * no daily carries the date does a page with that title count, which keeps an
 * ordinary date-titled page from being duplicated when it is opened.
 */
internal fun findDailyPage(pages: List<Page>, title: String): Page? {
    val wanted = title.trim()
    if (wanted.isEmpty()) return null
    fun wikiValue(page: Page, key: String): String? =
        page.attributes
            .firstOrNull { it.namespace == "wiki" && it.key == key }
            ?.value
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
    fun sameDay(page: Page): Boolean = wikiValue(page, "date") == wanted

    pages.firstOrNull { wikiValue(it, "period") == "daily" && sameDay(it) }?.let { return it }
    pages
        .firstOrNull {
            wikiValue(it, "period") == null &&
                wikiValue(it, "template") == "daily" &&
                (sameDay(it) || titlesMatch(it.title, wanted))
        }?.let { return it }
    return pages.firstOrNull { titlesMatch(it.title, wanted) }
}
