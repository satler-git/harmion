package org.harmion.folio

import java.text.Normalizer
import java.util.Locale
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
) {
    val isTemplate: Boolean get() = "template" in kinds
}

/** One content attribute. Only user.* is writable from the app (android-design §16). */
data class PageAttribute(
    val namespace: String,
    val key: String,
    val value: String,
) {
    val id: String get() = "$namespace.$key"
    val editable: Boolean get() = namespace == "user"
}

private val SHOWN_WIKI_PROPERTIES = setOf("template", "date")

/** user.* and the daily's wiki keys; other apps' attributes stay hidden by default. */
fun visibleProperties(page: Page): List<PageAttribute> =
    page.attributes.filter {
        it.editable || (it.namespace == "wiki" && it.key in SHOWN_WIKI_PROPERTIES)
    }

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
class LinkIndex(private val pages: List<Page>) {
    private val byId = pages.associateBy { it.id }
    private val byTitle = HashMap<String, MutableList<String>>()
    private val outgoing = HashMap<String, List<Link>>()
    private val incoming = HashMap<String, MutableSet<String>>()

    init {
        // Pass one: every title is known before any link is resolved.
        for (page in pages) {
            if (page.title.isNotEmpty()) byTitle.getOrPut(page.title) { ArrayList() }.add(page.id)
        }
        // Pass two: resolve and record edges.
        for (page in pages) {
            val links = parseLinks(page.body)
            outgoing[page.id] = links
            for (link in links) {
                val target = resolveLink(link.target) ?: continue
                if (target == page.id) continue
                incoming.getOrPut(target) { LinkedHashSet() }.add(page.id)
            }
        }
    }

    fun page(id: String): Page? = byId[id]

    /** How many pages carry this title; more than one makes a title link ambiguous. */
    fun titleCount(title: String): Int = byTitle[title.trim()]?.size ?: 0

    /** Canonical id for an authored target, or null when it is missing or ambiguous. */
    fun resolve(target: String): String? = resolveLink(target)

    private fun resolveLink(authored: String): String? {
        val raw = authored.trim()
        // `A|B` may be a label for page A, or the title of a page literally named A|B.
        // Prefer the whole string so a title containing `|` still resolves.
        byTitle[raw]?.let { ids -> if (ids.size == 1) return ids.single() }
        val target = raw.substringBefore('|').trim()
        if (target.startsWith("id:")) {
            // Canonical `id:<hex>|label` and `id:<hex>#section` both name the Content.
            val id = target.removePrefix("id:").substringBefore('#').trim()
            return id.takeIf(byId::containsKey)
        }
        // Titles are matched without the `#section` suffix (`[[Title#section]]`).
        val title = target.substringBefore('#').trim()
        if (title.isNotEmpty()) {
            byTitle[title]?.let { ids -> if (ids.size == 1) return ids.single() }
        }
        return null
    }

    fun linksOf(id: String): List<Link> = outgoing[id].orEmpty()

    fun backlinks(id: String): List<Page> =
        incoming[id].orEmpty()
            .asSequence()
            .filter { it != id }
            .mapNotNull(byId::get)
            .sortedWith(compareByDescending<Page> { it.updatedAt }.thenBy { it.id })
            .toList()

    /**
     * Pages two steps away in the link graph, excluding direct neighbours (those
     * are already shown as links and backlinks). Ranked by how many distinct
     * intermediate pages reach them, then deterministically.
     */
    fun related(id: String, limit: Int = 40): List<Related> {
        val direct = LinkedHashSet<String>()
        for (link in linksOf(id)) resolveLink(link.target)?.let(direct::add)
        direct.addAll(incoming[id].orEmpty())

        val weight = HashMap<String, Int>()
        val via = HashMap<String, String>()
        for (first in direct) {
            val second = LinkedHashSet<String>()
            for (link in linksOf(first)) resolveLink(link.target)?.let(second::add)
            second.addAll(incoming[first].orEmpty())
            for (target in second) {
                if (target == id || target in direct) continue
                weight[target] = (weight[target] ?: 0) + 1
                via.putIfAbsent(target, first)
            }
        }
        return weight.entries
            .mapNotNull { (target, count) -> byId[target]?.let { Related(it.id, via[target] ?: "", count) } }
            .sortedWith(
                compareByDescending<Related> { it.weight }
                    .thenByDescending { byId[it.page]?.updatedAt ?: 0 }
                    .thenBy { byId[it.page]?.title ?: "" }
                    .thenBy { it.page },
            )
            .take(limit)
    }
}

private val LINK = Regex("""!?\[\[""")

/**
 * Link targets in a body, in order. Fenced code and inline code are skipped: a
 * page that shows `[[x]]` inside a code block is not linking to x.
 */
fun parseLinks(body: String): List<Link> {
    val out = ArrayList<Link>()
    var inFence = false
    for (line in body.lineSequence()) {
        if (line.trimStart().startsWith("```")) {
            inFence = !inFence
            continue
        }
        if (inFence) continue
        scanLine(line, out)
    }
    return out
}

private fun scanLine(line: String, out: MutableList<Link>) {
    var i = 0
    while (i < line.length) {
        if (line[i] == '`') {
            // Skip an inline code span.
            val close = line.indexOf('`', i + 1)
            if (close > i) {
                i = close + 1
                continue
            }
        }
        val match = LINK.find(line, i)
        if (match == null) return
        if (match.range.first > i && insideCodeSpan(line, match.range.first)) {
            i = match.range.first + 2
            continue
        }
        val start = match.range.last + 1
        val end = line.indexOf("]]", start)
        if (end < 0) return
        val inner = line.substring(start, end).trim()
        if (inner.isNotEmpty()) out += Link(inner)
        i = end + 2
    }
}

private fun insideCodeSpan(line: String, position: Int): Boolean =
    line.take(position).count { it == '`' } % 2 == 1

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
    var updatedAt = 0L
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
            updatedAt = entry.optLong("value")
            continue
        }
        val value = if (entry.isNull("value")) "" else entry.opt("value").toString()
        attributes += PageAttribute(namespace, key, value)
    }
    val body = content.optString("body")
    Page(
        id = id,
        title = title.ifEmpty { headingOf(body) },
        body = body,
        kinds = kinds,
        updatedAt = updatedAt,
        token = view.optString("edit_token"),
        conflicts = view.optJSONArray("conflicts")?.toFieldNames().orEmpty(),
        deletedConflict = view.optBoolean("deletion_conflict"),
        attributes = attributes,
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
