package org.harmion.folio

import android.util.Log

private const val TAG = "FolioLink"
private const val TARGET_CAP = 80

private fun capped(value: String): String =
    value.replace('\n', ' ').take(TARGET_CAP)

/**
 * Debug-only: records the exact state that made a rendered link look missing.
 * Called once per (index generation, target) from EditorTextRun, never from the
 * visual transformation itself.
 */
internal fun traceMissingLink(
    state: FolioViewModel.State,
    openPage: Page,
    target: String,
    index: LinkIndex = state.index,
) {
    if (!BuildConfig.DEBUG || !state.linkTrace) return
    val exact = state.pages.filter { it.title == target }
    val nfkc = state.pages.filter { titlesMatch(it.title, target) }
    Log.i(
        TAG,
        "missing target=[${capped(target)}] len=${target.length} " +
            "resolve=${index.resolve(target)} titleCount=${index.titleCount(target)} " +
            "pages=${state.pages.size} gen=${index.generation} indexPages=${index.pageCount} " +
            "live=${state.live} cached=${state.cached} open=${openPage.id} " +
            "exact=${exact.take(3).joinToString(",") { "${it.id.take(8)}:${it.title.length}:${it.updatedAt}" }} " +
            "nfkc=${nfkc.take(3).joinToString(",") { "${it.id.take(8)}:${it.title.length}:${capped(it.title)}" }} " +
            "openInIndex=${index.page(openPage.id) != null}",
    )
}

/** Debug-only: records the create/snapshot window that can drop a new page. */
internal fun tracePendingSnapshot(
    state: FolioViewModel.State,
    live: Boolean,
    confirm: Boolean,
    incoming: List<Page>,
    pending: Map<String, PendingCreate>,
    retained: Map<String, PendingCreate>,
) {
    if (!BuildConfig.DEBUG || !state.linkTrace || pending.isEmpty()) return
    Log.i(
        TAG,
        "snapshot live=$live confirm=$confirm incoming=${incoming.size} " +
            "pending=${pending.keys.take(4).joinToString(",") { it.take(8) }} " +
            "retained=${retained.keys.take(4).joinToString(",") { it.take(8) }} " +
            "pages=${state.pages.size}",
    )
}

/** Debug-only: records the page just built by create(). */
internal fun traceCreated(
    state: FolioViewModel.State,
    page: Page,
    updateId: String,
) {
    if (!BuildConfig.DEBUG || !state.linkTrace) return
    Log.i(
        TAG,
        "create id=${page.id.take(8)} title=[${capped(page.title)}] titleLen=${page.title.length} " +
            "update=${updateId.take(8)}",
    )
}
