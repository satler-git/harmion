package org.harmion.folio

/**
 * One row of the link panel. A resolved row points at a page; an unresolved row
 * keeps the authored label and can be created from the panel.
 */
internal data class LinkTarget(
    val page: Page?,
    val title: String,
    val target: String?,
    val creatable: Boolean,
    /** True only for rows that come from a backlink and not from an outgoing link. */
    val backlink: Boolean = false,
    /** True when a title reference matches more than one page. */
    val ambiguous: Boolean = false,
    val candidates: List<Page> = emptyList(),
) {
    val id: String? get() = page?.id
}

/**
 * A 2-hop route: the direct node that connects it, and the nodes beyond it.
 * Either side can be an uncreated title (`missing:<title>`), represented as a
 * creatable [LinkTarget] instead of a stored [Page].
 */
internal data class LinkGroup(
    val via: LinkTarget,
    val targets: List<LinkTarget>,
)

/**
 * The panel's contents. Direct links come first; 2-hop routes follow. A page
 * that is both direct and a 2-hop target is kept as a direct link.
 */
internal data class LinkList(
    val direct: List<LinkTarget>,
    val groups: List<LinkGroup>,
) {
    private val viaIds = groups.mapNotNullTo(HashSet()) { it.via.id }

    /** Direct links that are not already shown as a route's parent row. */
    val plainDirect: List<LinkTarget> = direct.filter { it.id == null || it.id !in viaIds }

    val isEmpty: Boolean get() = direct.isEmpty() && groups.isEmpty()
}

/**
 * Merges outgoing links, backlinks and 2-hop routes for one page. Directions
 * are not labelled: a page that links both ways appears once. Unresolved
 * authored links stay visible so they can be created.
 */
internal fun buildLinkList(page: Page, index: LinkIndex): LinkList {
    val direct = LinkedHashMap<String, LinkTarget>()
    for (link in outgoingLinks(index, page)) {
        val resolved = link.page
        val key = resolved?.id ?: "raw:" + link.label
        direct.putIfAbsent(
            key,
            if (resolved != null) {
                LinkTarget(resolved, resolved.title, null, false)
            } else {
                LinkTarget(
                    page = null,
                    title = link.label,
                    target = link.target,
                    creatable = link.creatable,
                    ambiguous = link.ambiguous,
                    candidates = if (link.ambiguous) index.pagesWithTitle(link.label) else emptyList(),
                )
            },
        )
    }
    for (backlink in index.backlinks(page.id)) {
        direct.putIfAbsent(
            backlink.id,
            LinkTarget(backlink, backlink.title, null, false, backlink = true),
        )
    }

    val directIds = direct.values.mapNotNullTo(HashSet()) { it.id }
    val groupsByVia = LinkedHashMap<String, MutableList<LinkTarget>>()
    for (entry in index.related(page.id, limit = Int.MAX_VALUE)) {
        if (entry.page in directIds) continue
        val target = linkTargetForNode(index, entry.page) ?: continue
        groupsByVia.getOrPut(entry.via) { mutableListOf() }.add(target)
    }
    val groups =
        groupsByVia.mapNotNull { (viaId, targets) ->
            val via = linkTargetForNode(index, viaId) ?: return@mapNotNull null
            targets.takeIf { it.isNotEmpty() }?.let { LinkGroup(via, it) }
        }
    return LinkList(direct.values.toList(), groups)
}

/** A stored page, or a virtual creatable target for a `missing:<title>` node. */
private fun linkTargetForNode(index: LinkIndex, node: String): LinkTarget? {
    index.page(node)?.let { page ->
        return LinkTarget(page, page.title, null, false)
    }
    if (!node.startsWith("missing:")) return null
    val title = node.removePrefix("missing:").trim()
    if (title.isEmpty()) return null
    return LinkTarget(
        page = null,
        title = title,
        target = title,
        creatable = true,
    )
}

/**
 * The overscroll decision. The gesture must begin at the bottom, no keyboard
 * may be up, the page must have links, and the release needs both distance and
 * upward speed. A fling that merely arrives at the bottom never starts here.
 */
internal fun shouldOpenLinks(
    atBottom: Boolean,
    keyboardOpen: Boolean,
    hasLinks: Boolean,
    distance: Float,
    velocity: Float,
    distanceThreshold: Float,
    velocityThreshold: Float,
): Boolean =
    atBottom &&
        !keyboardOpen &&
        hasLinks &&
        distance >= distanceThreshold &&
        velocity >= velocityThreshold
