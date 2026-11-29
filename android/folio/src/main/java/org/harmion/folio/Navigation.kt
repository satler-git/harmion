package org.harmion.folio

/**
 * The page history after opening [target]. Opening from the list starts a new
 * history; opening the page already shown does not grow it.
 */
fun pushHistory(current: String?, target: String, history: List<String>): List<String> =
    when {
        current == null -> emptyList()
        current == target -> history
        else -> history + current
    }
