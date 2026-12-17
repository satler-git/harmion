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
    // Back from a page opened by Search returns to the Search screen. Keep the
    // temporary tab state; closing Search restores the tab snapshot taken when
    // Search opened, so neither Search nor its result enters the page history.
    if (state.origin == FolioViewModel.Origin.Search && state.searchReturn != null) {
        return state.copy(
            search = true,
            allPages = false,
            editing = false,
            draft = null,
            savedBody = null,
            editToken = null,
            saving = false,
            finishing = false,
            saveFailed = false,
            externalChange = false,
        )
    }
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

/**
 * Leaves Search. The overlay never edited the tab history, so the tab state
 * captured when Search opened is restored as it was; tabs created while Search
 * was open are kept instead of being deleted with it.
 */
internal fun closeSearchState(
    state: FolioViewModel.State,
    snapshot: FolioViewModel.SearchReturn,
    pending: Draft? = null,
    ownPageBody: Boolean = false,
): FolioViewModel.State {
    val restoredTab = snapshot.tab
    val unchanged =
        state.open == snapshot.open &&
            state.history == snapshot.history &&
            state.forward == snapshot.forward &&
            state.activeTab == snapshot.tabKey &&
            state.origin == snapshot.origin &&
            (restoredTab == null || state.tabs.any { it.key == restoredTab.key && it == restoredTab })
    if (unchanged) {
        return state.copy(
            search = false,
            searchQuery = "",
            searchReturn = null,
            allPages = snapshot.allPages,
        )
    }
    val tabs =
        if (restoredTab != null) {
            state.tabs.map { if (it.key == restoredTab.key) restoredTab else it }
        } else {
            state.tabs
        }
    val target = snapshot.open
    val page = target?.let(state.index::page)
    val pendingForPage =
        if (page != null && pending != null && pending.body != page.body) pending else null
    val hasPage = target != null && page != null
    return state.copy(
        search = false,
        searchQuery = "",
        searchReturn = null,
        allPages = snapshot.allPages,
        activeTab = if (restoredTab != null) snapshot.tabKey else null,
        tabs = tabs,
        open = if (hasPage) target else null,
        history = snapshot.history,
        forward = snapshot.forward,
        origin = snapshot.origin,
        editing = hasPage,
        draft = if (hasPage) pendingForPage?.body ?: page!!.body else null,
        savedBody = if (hasPage) page!!.body else null,
        editToken = if (hasPage) page!!.token else null,
        editSession = if (hasPage) state.editSession + 1 else state.editSession,
        saving = false,
        finishing = false,
        saveFailed = false,
        externalChange =
            hasPage && pendingForPage != null && pendingForPage.base != page!!.body && !ownPageBody,
        deletedRemotely = false,
        deleteFailed = false,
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
