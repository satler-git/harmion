package org.harmion.folio

import java.text.BreakIterator
import java.text.Normalizer
import org.harmion.folio.core.PageRef as CorePageRef
import org.harmion.folio.core.plainExcerpt
import org.harmion.folio.core.isVisibleProperty as coreIsVisibleProperty
import org.harmion.folio.core.linkGraphBacklinks as coreLinkGraphBacklinks
import org.harmion.folio.core.linkGraphFree as coreLinkGraphFree
import org.harmion.folio.core.linkGraphLinksOf as coreLinkGraphLinksOf
import org.harmion.folio.core.linkGraphNew as coreLinkGraphNew
import org.harmion.folio.core.linkGraphRelated as coreLinkGraphRelated
import org.harmion.folio.core.linkGraphResolve as coreLinkGraphResolve
import org.harmion.folio.core.linkGraphTitleCount as coreLinkGraphTitleCount
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONArray
import org.json.JSONObject

/** One wiki page as the node reports it. */
data class Page(
    val id: String,
    val title: String,
    val body: String,
    val kinds: Set<String>,
    val updatedAt: Long,
    val token: String = "",
    val conflicts: Set<String> = emptySet(),
    val deletedConflict: Boolean = false,
    val attributes: List<PageAttribute> = emptyList(),
    /** The node's selected body version; absent on nodes that predate it. */
    val bodyUpdateId: String? = null,
) {
    val isTemplate: Boolean get() = "template" in kinds

    /** App-internal content (cluster settings) is not a user page. */
    val isSettings: Boolean get() = "folio-settings" in kinds
}

/** One content attribute. Only user.* is writable from the app (android-design §16). */
data class PageAttribute(
    val namespace: String,
    val key: String,
    val value: String,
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
 * Link graph over the pages the app holds. Rebuilt whenever the page set changes;
 * the bodies are the source of truth, so nothing here is persisted.
 *
 * Titles are only used when they are unambiguous. Two pages with the same title
 * make `[[Title]]` unresolvable instead of silently picking one; the canonical
 * `id:` form is always resolvable.
 */
class LinkIndex(pages: List<Page>) {
    /** Changes whenever a new index is built; diagnostic correlation id. */
    val generation: Long = NEXT_GENERATION.getAndIncrement()

    /** Number of pages this index was built from. */
    val pageCount: Int = pages.size

    private val byId = pages.associateBy { it.id }
    private val byTitle = pages.filter { it.title.isNotEmpty() }.groupBy { it.title }
    private val handle =
        coreLinkGraphNew(
            pages.map { page -> CorePageRef(page.id, page.title, page.updatedAt) },
            pages.associate { it.id to it.body },
        )

    fun page(id: String): Page? = byId[id]

    /** How many pages carry this title; more than one makes a title link ambiguous. */
    fun titleCount(title: String): Int = coreLinkGraphTitleCount(handle, title)

    /** The pages carrying [title], in the order they were given to the index. */
    fun pagesWithTitle(title: String): List<Page> = byTitle[title.trim()].orEmpty()

    /** Canonical id for an authored target, or null when it is missing or ambiguous. */
    fun resolve(target: String): String? = coreLinkGraphResolve(handle, target)

    fun linksOf(id: String): List<Link> = coreLinkGraphLinksOf(handle, id).map(::Link)

    fun backlinks(id: String): List<Page> = coreLinkGraphBacklinks(handle, id).mapNotNull(byId::get)

    /**
     * Pages two steps away in the link graph, excluding direct neighbours (those
     * are already shown as links and backlinks). Ranked by how many distinct
     * intermediate pages reach them, then deterministically.
     */
    fun related(id: String, limit: Int = 40): List<Related> =
        coreLinkGraphRelated(handle, id, limit).map { Related(it.page, it.via, it.weight) }

    @Suppress("deprecation")
    protected fun finalize() {
        runCatching { coreLinkGraphFree(handle) }
    }

    private companion object {
        val NEXT_GENERATION = AtomicLong(0)
    }
}

fun parseLinks(body: String): List<Link> = FolioDocuments.parseLinks(body)

/** NFKC and case-insensitive comparison for "a page with this title already exists". */
fun titlesMatch(a: String, b: String): Boolean = normalizeTitle(a) == normalizeTitle(b)

private fun normalizeTitle(value: String): String =
    Normalizer.normalize(value.trim(), Normalizer.Form.NFKC).lowercase(Locale.ROOT)

fun pageFrom(view: JSONObject): Page? = runCatching {
    val content = view.optJSONObject("content") ?: return@runCatching null
    val id = content.optString("id").takeIf { it.isNotEmpty() } ?: return@runCatching null
    val kinds = content.optJSONArray("kinds")?.toStringSet().orEmpty()
    val attributesJson = content.optJSONArray("attributes") ?: JSONArray()
    var title = ""
    // The node stamps these; the wiki.* attributes are the fallback for an older node.
    var updatedAt = view.optString("updated_at").toLongOrNull() ?: 0L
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
        val value = if (entry.isNull("value")) "" else entry.opt("value").toString()
        attributes += PageAttribute(namespace, key, value)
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
        token = view.optString("edit_token"),
        conflicts = view.optJSONArray("conflicts")?.toFieldNames().orEmpty(),
        deletedConflict = view.optBoolean("deletion_conflict"),
        attributes = attributes,
        bodyUpdateId = view.optString("body_update_id").takeIf { it.isNotEmpty() },
    )
}.getOrNull()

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

/** Limit a preview without splitting a displayed character at the boundary. */
internal fun String.takeExcerptPrefix(maxChars: Int = 160): String {
    if (length <= maxChars) return this
    val boundaries = BreakIterator.getCharacterInstance(Locale.ROOT).apply { setText(this@takeExcerptPrefix) }
    val end = boundaries.next(maxChars)
    return if (end == BreakIterator.DONE) this else substring(0, end)
}
