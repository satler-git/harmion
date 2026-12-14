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

/** True when Back has no destination: a tab root opened from Home. */
internal fun isAtHomeRoot(state: FolioViewModel.State): Boolean =
    state.open != null && state.history.isEmpty() && state.origin == FolioViewModel.Origin.Home

/** A picker replaces the root page in its tab. Its next result must reuse that tab. */
internal fun returnToTabOrigin(state: FolioViewModel.State): FolioViewModel.State {
    val picker = state.origin != FolioViewModel.Origin.Home
    return state.copy(
        activeTab = if (picker) state.activeTab else null,
        tabs = if (picker) state.tabs.map {
            if (it.key == state.activeTab) {
                it.copy(page = null, history = emptyList(), forward = emptyList())
            } else {
                it
            }
        } else state.tabs,
        open = null,
        history = emptyList(),
        forward = emptyList(),
        editing = false,
        draft = null,
        savedBody = null,
        editToken = null,
        saving = false,
        finishing = false,
        saveFailed = false,
        externalChange = false,
        deletedRemotely = false,
        search = state.origin == FolioViewModel.Origin.Search,
        allPages = state.origin == FolioViewModel.Origin.AllPages,
    )
}

/** One Back/Forward move: the page to show and the two stacks after it. */
data class HistoryStep(
    val target: String,
    val history: List<String>,
    val forward: List<String>,
)

/**
 * The next page in one direction. Back pulls from [history] and pushes the
 * current page onto [forward]; Forward is the mirror. Null when that direction
 * has no page.
 */
fun stepHistory(
    current: String?,
    history: List<String>,
    forward: List<String>,
    back: Boolean,
): HistoryStep? {
    val target = (if (back) history.lastOrNull() else forward.firstOrNull()) ?: return null
    if (target == current) return null
    return if (back) {
        HistoryStep(target, history.dropLast(1), listOfNotNull(current) + forward)
    } else {
        HistoryStep(target, history + listOfNotNull(current), forward.drop(1))
    }
}
