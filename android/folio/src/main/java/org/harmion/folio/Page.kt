package org.harmion.folio

import java.text.BreakIterator
import org.harmion.folio.core.PageRef as CorePageRef
import org.harmion.folio.core.PageUpdate as CorePageUpdate
import org.harmion.folio.core.plainExcerpt
import org.harmion.folio.core.isVisibleProperty as coreIsVisibleProperty
import org.harmion.folio.core.LinkGraphHandle as CoreLinkGraph
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicInteger
import org.json.JSONArray
import org.json.JSONObject

/** One wiki page as the node reports it. */
data class Page(
    val id: String,
    val title: String,
    val body: String,
    val kinds: Set<String>,
    val updatedAt: Long,
    /** `wiki.aliases` entries; title-like link targets but not page titles. */
    val aliases: List<String> = emptyList(),
    /** `wiki.type` value (`page`, `snippet`, `attachment`, ...). */
    val contentType: String = "page",
    /** Node creation time in Unix epoch microseconds; zero when unavailable. */
    val createdAt: Long = 0L,
    val token: String = "",
    val conflicts: Set<String> = emptySet(),
    val deletedConflict: Boolean = false,
    val attributes: List<PageAttribute> = emptyList(),
    /** The node's selected body version; absent on nodes that predate it. */
    val bodyUpdateId: String? = null,
) {
    val isTemplate: Boolean get() = "template" in kinds

    /** An ordinary page, excluding snippets, attachments and other Content types. */
    val isPage: Boolean get() = contentType == "page"

    /** Whether this row belongs in normal page lists and title/link candidates. */
    val isNormalPage: Boolean get() = isPage && WIKI in kinds
}

/** One content attribute. Only user.* is writable from the app (android-design §16). */
data class PageAttribute(
    val namespace: String,
    val key: String,
    val value: String,
    /** String members for list-valued attributes; a scalar is one value. */
    val values: List<String> = listOf(value),
) {
    val id: String get() = "$namespace.$key"
    val editable: Boolean get() = coreIsVisibleProperty(namespace, key)
}

/**
 * Only `user.*` is useful to the reader. `wiki.*` is bookkeeping (title, date,
 * template, updated_at) and stays out of the page; other apps' attributes are
 * hidden by default so a page does not turn into a dump of metadata.
 */
fun visibleProperties(page: Page): List<PageAttribute> = page.attributes.filter { it.editable }

/**
 * A link as written in a body: the raw text between `[[` and `]]`. It may carry a
 * `|label` suffix, so resolution tries the whole string first and the prefix second.
 */
data class Link(val target: String) {
    val id: String?
        get() = target.substringBefore('|').removePrefix("id:").takeIf { target.startsWith("id:") }
}

/** A page two steps away, with the page that connects it. */
data class Related(val page: String, val via: String, val weight: Int)

/**
 * One native link-graph handle shared by every index derived from it. The
 * handle is closed only when the last index owner and every in-flight reader
 * have released it, so a Compose render or a background reconcile holding a
 * superseded index can never reach a freed UniFFI object.
 */
private class LinkGraphLease(
    private val graph: CoreLinkGraph,
    references: Int = 1,
) {
    private val refs = AtomicInteger(references)
    private val released = AtomicBoolean(false)

    val isReleased: Boolean get() = released.get()

    fun retain(): Boolean {
        while (true) {
            val current = refs.get()
            if (current <= 0) return false
            if (refs.compareAndSet(current, current + 1)) return true
        }
    }

    fun release() {
        if (refs.decrementAndGet() == 0 && released.compareAndSet(false, true)) {
            runCatching { graph.close() }
        }
    }

    /** Leases the graph for one call; returns [fallback] once the handle is freed. */
    fun <T> use(fallback: () -> T, block: (CoreLinkGraph) -> T): T {
        if (!retain()) return fallback()
        return try {
            block(graph)
        } finally {
            release()
        }
    }

    fun applyDelta(upserted: List<CorePageUpdate>, removed: List<String>): LinkGraphLease? {
        if (!retain()) return null
        return try {
            LinkGraphLease(graph.applyDelta(upserted, removed))
        } finally {
            release()
        }
    }
}

/** Per-page link totals precomputed once per graph build/update (H-5). */
private class LinkCounts(
    val links: Map<String, Int>,
    val backlinks: Map<String, Int>,
) {
    companion object {
        val EMPTY = LinkCounts(emptyMap(), emptyMap())

        fun from(ids: Collection<String>, graph: LinkGraphLease): LinkCounts {
            if (ids.isEmpty()) return EMPTY
            val links = HashMap<String, Int>(ids.size)
            val backlinks = HashMap<String, Int>(ids.size)
            for (id in ids) {
                val (outgoing, incoming) =
                    graph.use({ 0 to 0 }) { handle ->
                        handle.linksOf(id).size to handle.backlinks(id).size
                    }
                links[id] = outgoing
                backlinks[id] = incoming
            }
            return LinkCounts(links, backlinks)
        }
    }
}

/**
 * Link graph over the pages the app holds. Rebuilt whenever the page set changes;
 * the bodies are the source of truth, so nothing here is persisted.
 *
 * Titles are only used when they are unambiguous. Two pages with the same title
 * make `[[Title]]` unresolvable instead of silently picking one; the canonical
 * `id:` form is always resolvable.
 */
class LinkIndex private constructor(
    private val byId: Map<String, Page>,
    private val graph: LinkGraphLease,
    /**
     * Pages whose only link-graph-visible change was `updatedAt` while they
     * had no graph edges. Their body and metadata are sent with the next
     * delta before it can create an edge involving them.
     */
    private val pending: Map<String, Page>,
    precomputedCounts: LinkCounts? = null,
) {
    private val counts: LinkCounts = precomputedCounts ?: LinkCounts.from(byId.keys, graph)
    private val closed = AtomicBoolean(false)

    constructor(pages: List<Page>) : this(
        byId = pages.associateBy { it.id },
        graph =
            LinkGraphLease(
                CoreLinkGraph(
                    pages.map(::coreRef),
                    pages.associate { it.id to it.body },
                ),
            ),
        pending = emptyMap(),
    )

    /**
     * Releases this index's ownership of the native graph. In-flight readers
     * keep the handle alive; once it is freed, graph-backed calls return safe
     * in-memory fallbacks instead of touching the freed handle.
     */
    fun close() {
        if (closed.compareAndSet(false, true)) graph.release()
    }

    internal val isClosed: Boolean get() = closed.get()

    internal val isGraphReleased: Boolean get() = graph.isReleased

    internal fun retainGraphForTest(): Boolean = graph.retain()

    internal fun releaseGraphForTest() {
        graph.release()
    }

    /** Changes whenever a new index is built; diagnostic correlation id. */
    val generation: Long = NEXT_GENERATION.getAndIncrement()

    /** Number of pages this index was built from. */
    val pageCount: Int get() = byId.size

    fun page(id: String): Page? = byId[id]

    /** How many ordinary pages match this title or alias; more than one is ambiguous. */
    fun titleCount(title: String): Int = graph.use({ 0 }) { it.titleCount(title) }

    /**
     * Ordinary pages carrying exactly [title], oldest creation first then
     * Content ID (D-58), as ordered by wiki-core.
     */
    fun pagesWithTitle(title: String): List<Page> =
        graph.use({ emptyList() }) { it.titleCandidates(title) }
            .mapNotNull(byId::get)
            .filter { it.isNormalPage }

    /** Matching pages for an authored target in the shared resolution branch, D-58 order. */
    fun candidates(target: String): List<Page> =
        graph.use({ emptyList() }) { it.candidates(target) }
            .mapNotNull(byId::get)
            .filter { it.isNormalPage }

    /** Canonical id for an authored target, or null when it is missing or ambiguous. */
    fun resolve(target: String): String? {
        val id = graph.use<String?>({ null }) { it.resolve(target) } ?: return null
        val page = byId[id]
        if (page != null && WIKI !in page.kinds && explicitContentId(target) == null) return null
        return id
    }

    fun linksOf(id: String): List<Link> =
        graph.use({ emptyList() }) { it.linksOf(id) }.map(::Link)

    fun backlinks(id: String): List<Page> =
        graph.use({ emptyList() }) { it.backlinks(id) }.mapNotNull(byId::get)

    /** Outgoing link count, precomputed at graph build/update time. */
    fun linkCount(id: String): Int = counts.links[id] ?: 0

    /** Incoming link count, precomputed at graph build/update time. */
    fun backlinkCount(id: String): Int = counts.backlinks[id] ?: 0

    /** Outgoing plus incoming link count for list sorting and display. */
    fun linkTotal(id: String): Int = linkCount(id) + backlinkCount(id)

    /**
     * Pages two steps away in the link graph, excluding direct neighbours (those
     * are already shown as links and backlinks). Ranked by how many distinct
     * intermediate pages reach them, then deterministically.
     */
    fun related(id: String, limit: Int = 40): List<Related> =
        graph.use({ emptyList() }) { it.related(id, limit) }
            .map { Related(it.page, it.via, it.weight) }

    /**
     * Build the next index from only the pages that differ from this one.
     * Unchanged [Page] instances are reused and only the changed/removed IDs
     * cross the UniFFI boundary.
     */
    internal fun reconcile(pages: List<Page>): LinkIndex {
        val nextById = HashMap<String, Page>(maxOf(byId.size, pages.size))
        nextById.putAll(byId)
        val targetIds = HashSet<String>(pages.size)
        val upsertCandidates = ArrayList<Page>()
        val removed = ArrayList<String>()
        var mapChanged = false
        var hasHardGraphChange = false
        for (page in pages) {
            targetIds += page.id
            val old = byId[page.id]
            if (old === page) continue
            mapChanged = true
            nextById[page.id] = page
            if (old == null) {
                upsertCandidates += page
                hasHardGraphChange = true
                continue
            }
            val fieldsChanged =
                old.title != page.title ||
                    old.body != page.body ||
                    old.aliases != page.aliases ||
                    old.contentType != page.contentType ||
                    old.isNormalPage != page.isNormalPage ||
                    old.createdAt != page.createdAt
            val updatedAtChanged = old.updatedAt != page.updatedAt
            val linked =
                (counts.links[page.id] ?: 0) > 0 ||
                    (counts.backlinks[page.id] ?: 0) > 0
            if (fieldsChanged || updatedAtChanged) {
                upsertCandidates += page
            }
            if (fieldsChanged || (updatedAtChanged && linked)) {
                hasHardGraphChange = true
            }
        }
        for (id in byId.keys) {
            if (id !in targetIds) {
                mapChanged = true
                nextById.remove(id)
                removed += id
                hasHardGraphChange = true
            }
        }
        if (!hasHardGraphChange) {
            // No edge can be created or removed by this update. Keep the FFI
            // snapshot untouched and remember metadata-only changes for the
            // next real delta.
            val nextPending = HashMap<String, Page>(pending)
            for (id in removed) nextPending.remove(id)
            for (page in upsertCandidates) nextPending[page.id] = page
            if (mapChanged) {
                return if (graph.retain()) {
                    LinkIndex(nextById, graph, nextPending, counts)
                } else {
                    // This index already released its graph; rebuild from
                    // the pages still held in memory.
                    LinkIndex(
                        nextById,
                        LinkGraphLease(
                            CoreLinkGraph(
                                nextById.values.map(::coreRef),
                                nextById.mapValues { it.value.body },
                            ),
                        ),
                        nextPending,
                    )
                }
            }
            return this
        }
        val upserted = ArrayList<CorePageUpdate>(upsertCandidates.size + pending.size)
        val included = HashSet<String>(upsertCandidates.size + pending.size)
        for (page in upsertCandidates) {
            upserted += coreUpdate(page)
            included += page.id
        }
        for ((id, page) in pending) {
            if (id in removed || id !in targetIds || id in included) continue
            upserted += coreUpdate(page)
            included += id
        }
        val removedIds = removed.toMutableList()
        for (id in pending.keys) {
            if (id !in targetIds && id !in removedIds && id !in included) removedIds += id
        }
        val nextGraph = graph.applyDelta(upserted, removedIds)
        val heldGraph =
            nextGraph ?: LinkGraphLease(
                CoreLinkGraph(
                    nextById.values.map(::coreRef),
                    nextById.mapValues { it.value.body },
                ),
            )
        // A changed graph changes link counts; recompute them once off the UI.
        return LinkIndex(nextById, heldGraph, emptyMap())
    }

    private companion object {
        val NEXT_GENERATION = AtomicLong(0)

        fun explicitContentId(target: String): String? {
            val base = target.trim().substringBefore('|').trim()
            if (base.startsWith("id:")) {
                return base.removePrefix("id:").substringBefore('#').trim().takeIf { it.isNotEmpty() }
            }
            val value = base.substringBefore('#').trim()
            if (value.length != 64 || value.any { !it.isDigit() && it.lowercaseChar() !in 'a'..'f' }) {
                return null
            }
            return value.lowercase()
        }
    }
}

private fun coreRef(page: Page): CorePageRef =
    CorePageRef(
        id = page.id,
        title = page.title,
        updatedAt = page.updatedAt,
        aliases = page.aliases,
        contentType = page.contentType,
        createdAt = page.createdAt,
    )

private fun coreUpdate(page: Page): CorePageUpdate =
    CorePageUpdate(
        id = page.id,
        title = page.title,
        updatedAt = page.updatedAt,
        aliases = page.aliases,
        contentType = page.contentType,
        createdAt = page.createdAt,
        body = page.body,
    )

fun parseLinks(body: String): List<Link> = FolioDocuments.parseLinks(body)

/** Exact title equality: case and Unicode width are significant (D14). */
fun titlesMatch(a: String, b: String): Boolean = a == b

fun pageFrom(view: JSONObject): Page? = runCatching {
    val content = view.optJSONObject("content") ?: return@runCatching null
    val id = content.optString("id").takeIf { it.isNotEmpty() } ?: return@runCatching null
    val kinds = content.optJSONArray("kinds")?.toStringSet().orEmpty()
    val attributesJson = content.optJSONArray("attributes") ?: JSONArray()
    var title = ""
    // The node stamps these; the wiki.* attributes are the fallback for an older node.
    var updatedAt = view.optString("updated_at").toLongOrNull() ?: 0L
    var createdAt = jsonLong(view, "created_at") ?: jsonLong(content, "created_at") ?: 0L
    var contentType = content.optString("type").takeIf { it.isNotEmpty() } ?: ""
    val aliases = LinkedHashSet<String>()
    content.optJSONArray("aliases")?.let { values ->
        for (i in 0 until values.length()) {
            values.optString(i).trim().takeIf { it.isNotEmpty() }?.let(aliases::add)
        }
    }
    val attributes = mutableListOf<PageAttribute>()
    for (i in 0 until attributesJson.length()) {
        val entry = attributesJson.optJSONObject(i) ?: continue
        val namespace = entry.optString("namespace")
        val key = entry.optString("key")
        if (namespace.isEmpty() || key.isEmpty()) continue
        if (namespace == "wiki" && key == "title") {
            title = entry.optString("value")
            continue
        }
        if (namespace == "wiki" && key == "updated_at") {
            if (updatedAt <= 0L) updatedAt = entry.optLong("value")
            continue
        }
        if (namespace == "wiki" && key == "created_at") {
            if (createdAt <= 0L) createdAt = entry.longValue() ?: 0L
            continue
        }
        if (namespace == "wiki" && key == "type") {
            if (contentType.isEmpty()) contentType = entry.opt("value")?.toString().orEmpty()
        }
        val raw = if (entry.isNull("value")) null else entry.opt("value")
        val value = raw?.toString().orEmpty()
        val values =
            if (raw is JSONArray) {
                (0 until raw.length()).mapNotNull { index ->
                    raw.opt(index)?.toString()?.takeIf { it.isNotEmpty() }
                }
            } else {
                listOf(value)
            }
        if (namespace == "wiki" && key == "aliases") {
            values.mapNotNull { it.trim().takeIf(String::isNotEmpty) }.forEach(aliases::add)
        }
        attributes += PageAttribute(namespace, key, value, values)
    }
    if (contentType.isEmpty()) {
        contentType = if ("attachment" in kinds) "attachment" else "page"
    }
    val body = content.optString("body")
    Page(
        id = id,
        title = title.ifEmpty { headingOf(body) }.ifEmpty {
            attributes.firstOrNull { "attachment" in kinds && it.namespace == "attachment" && it.key == "name" }?.value.orEmpty()
        },
        body = body,
        kinds = kinds,
        updatedAt = updatedAt,
        aliases = aliases.toList(),
        contentType = contentType,
        createdAt = createdAt,
        token = view.optString("edit_token"),
        conflicts = view.optJSONArray("conflicts")?.toFieldNames().orEmpty(),
        deletedConflict = view.optBoolean("deletion_conflict"),
        attributes = attributes,
        bodyUpdateId = view.optString("body_update_id").takeIf { it.isNotEmpty() },
    )
}.getOrNull()

private fun jsonLong(objectValue: JSONObject, key: String): Long? =
    if (!objectValue.has(key) || objectValue.isNull(key)) {
        null
    } else {
        when (val raw = objectValue.opt(key)) {
            is Number -> raw.toLong()
            is String -> raw.trim().toLongOrNull()
            else -> null
        }
    }

private fun JSONObject.longValue(): Long? =
    when (val raw = opt("value")) {
        is Number -> raw.toLong()
        is String -> raw.trim().toLongOrNull()
        else -> null
    }

private fun JSONArray.toStringSet(): Set<String> {
    val out = LinkedHashSet<String>()
    for (i in 0 until length()) out.add(optString(i))
    return out
}

private fun headingOf(body: String): String =
    body.lineSequence().firstOrNull { it.startsWith("# ") }?.removePrefix("# ")?.trim().orEmpty()

private fun JSONArray.toFieldNames(): Set<String> {
    val out = LinkedHashSet<String>()
    for (i in 0 until length()) {
        val field = optJSONObject(i) ?: continue
        val name = when (field.optString("type")) {
            "body" -> "body"
            "attribute" -> listOf(field.optString("namespace"), field.optString("key"))
                .filter { it.isNotEmpty() }
                .joinToString("/")
            "kind" -> "kinds"
            else -> field.optString("type")
        }
        if (name.isNotEmpty()) out += name
    }
    return out
}

internal fun Page.bodyExcerpt(maxChars: Int = 160): String? =
    plainExcerpt(body).takeIf { it.isNotBlank() }?.takeExcerptPrefix(maxChars)

/** Returns the first [maxLines] non-empty lines with inline syntax rendered. */
internal fun plainLinePreview(body: String, maxLines: Int): String =
    body
        .lineSequence()
        .map { plainExcerpt(it) }
        .filter { it.isNotBlank() }
        .take(maxLines)
        .joinToString(" ")

/** Limit a preview without splitting a displayed character at the boundary. */
internal fun String.takeExcerptPrefix(maxChars: Int = 160): String {
    if (length <= maxChars) return this
    val boundaries = BreakIterator.getCharacterInstance(Locale.ROOT).apply { setText(this@takeExcerptPrefix) }
    val end = boundaries.next(maxChars)
    return if (end == BreakIterator.DONE) this else substring(0, end)
}
