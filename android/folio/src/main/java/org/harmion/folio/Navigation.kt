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

/** A picker replaces the root page in its tab. Its next result must reuse that tab. */
internal fun returnToTabOrigin(state: FolioViewModel.State): FolioViewModel.State {
    val picker = state.origin != FolioViewModel.Origin.Home
    return state.copy(
        activeTab = if (picker) state.activeTab else null,
        tabs = if (picker) state.tabs.map {
            if (it.key == state.activeTab) it.copy(page = null, history = emptyList()) else it
        } else state.tabs,
        open = null,
        history = emptyList(),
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
