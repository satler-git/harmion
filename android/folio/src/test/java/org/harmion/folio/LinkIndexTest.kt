package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LinkIndexTest {

    private fun page(id: String, title: String, body: String, updated: Long = 0) =
        Page(id, title, body, setOf("wiki"), updated)

    private val a = page("a", "A", "see [[id:b|B]] and ![[id:c]]")
    private val b = page("b", "B", "back to [[id:a]]")
    private val c = page("c", "C", "points at [[id:d]]")
    private val d = page("d", "D", "leaf")

    @Test
    fun `parses inline and embed links`() {
        assertEquals(listOf("id:b|B", "id:c"), parseLinks(a.body).map { it.target })
    }

    @Test
    fun `links inside fenced code are not links`() {
        val body = "text\n```\n[[id:ghost]]\n```\n[[id:b]]"
        assertEquals(listOf("id:b"), parseLinks(body).map { it.target })
    }

    @Test
    fun `links inside inline code are not links`() {
        assertEquals(listOf("id:b"), parseLinks("use `[[id:ghost]]` then [[id:b]]").map { it.target })
    }

    @Test
    fun `a single bracket inside the label still parses`() {
        val body = "[[id:b|Title ] x]]"
        assertEquals(listOf("id:b|Title ] x"), parseLinks(body).map { it.target })
    }

    @Test
    fun `resolves ids and unambiguous titles`() {
        val index = LinkIndex(listOf(a, b, c, d))
        assertEquals("b", index.resolve("id:b"))
        assertEquals("b", index.resolve("B"))
        assertNull(index.resolve("missing"))
        assertNull(index.resolve("id:zzzz"))
    }

    @Test
    fun `canonical id links with a label or fragment resolve`() {
        val index = LinkIndex(listOf(a, b, c, d))
        assertEquals("b", index.resolve("id:b|B"))
        assertEquals("b", index.resolve("id:b#section"))
        // `a` links to `b` only through the canonical, labelled form.
        assertEquals(listOf("a"), index.backlinks("b").map { it.id })
    }

    @Test
    fun `a title fragment resolves to the page`() {
        val index = LinkIndex(listOf(a, b, c, d))
        assertEquals("b", index.resolve("B#section"))
    }

    @Test
    fun `a title link resolves even when the target comes later in the list`() {
        val source = page("s", "S", "see [[Later]]")
        val target = page("t", "Later", "x", updated = 1)
        val index = LinkIndex(listOf(source, target))
        assertEquals("t", index.resolve("Later"))
        assertEquals(listOf("s"), index.backlinks("t").map { it.id })
    }

    @Test
    fun `duplicate titles stay unresolved instead of picking one`() {
        val index = LinkIndex(listOf(page("1", "Same", ""), page("2", "Same", ""), page("3", "Other", "[[Same]]")))
        assertNull(index.resolve("Same"))
        assertTrue(index.backlinks("1").isEmpty())
        assertTrue(index.backlinks("2").isEmpty())
    }

    @Test
    fun `a title containing a pipe is preferred over the label split`() {
        val index = LinkIndex(listOf(page("x", "A|B", ""), page("y", "A", ""), page("z", "Z", "[[A|B]]")))
        assertEquals("x", index.resolve("A|B"))
    }

    @Test
    fun `backlinks follow the body and exclude self links`() {
        val index = LinkIndex(listOf(a, b, c, d))
        assertEquals(listOf("b"), index.backlinks("a").map { it.id })
        assertEquals(listOf("c"), index.backlinks("d").map { it.id })
        val selfish = page("s", "S", "[[id:s]]")
        assertTrue(LinkIndex(listOf(selfish)).backlinks("s").isEmpty())
    }

    @Test
    fun `two hop finds pages two steps away and reports the route`() {
        val index = LinkIndex(listOf(a, b, c, d))
        assertEquals("c", index.related("a").firstOrNull { it.page == "d" }?.via)
    }

    @Test
    fun `direct neighbours are not repeated as related`() {
        val ids = LinkIndex(listOf(a, b, c, d)).related("a").map { it.page }
        assertFalse("b" in ids)
        assertFalse("c" in ids)
    }

    @Test
    fun `a page never relates to itself`() {
        assertTrue(LinkIndex(listOf(a, b, c, d)).related("a").none { it.page == "a" })
    }

    @Test
    fun `related is capped and ordered deterministically`() {
        val leaves = (1..60).map { page("q$it", "Q$it", "") }
        val roots = (1..60).map { page("p$it", "P$it", "[[id:root]] [[id:q$it]]") }
        val index = LinkIndex(leaves + roots + page("root", "Root", ""))
        val first = index.related("root")
        assertEquals(40, first.size)
        assertEquals(first.map { it.page }, index.related("root").map { it.page })
    }

    @Test
    fun `related groups retain the route and ranked targets without duplicating shared destinations`() {
        val root = page("root", "観察", "[[A]] [[B]]")
        val viaA = page("a", "A", "[[共有]] [[葉A]]")
        val viaB = page("b", "B", "[[共有]] [[葉B]]")
        val shared = page("s", "共有", "")
        val leafA = page("x", "葉A", "", updated = 1)
        val leafB = page("y", "葉B", "", updated = 2)
        val index = LinkIndex(listOf(root, viaA, viaB, shared, leafA, leafB))
        val ranked = index.related(root.id)

        assertEquals(listOf(RelatedGroup(viaA, listOf(shared, leafA)), RelatedGroup(viaB, listOf(leafB))),
            relatedGroups(ranked, index))
        assertEquals(listOf(RelatedGroup(viaA, listOf(shared)), RelatedGroup(viaB, listOf(leafB))),
            relatedGroups(ranked.take(2), index))
        assertTrue(relatedGroups(emptyList(), index).isEmpty())
    }

    @Test
    fun `related excerpts show plain labels and omit an empty body`() {
        assertEquals("次の植物 と 紅葉", a.copy(body = "[[次の植物]] と [[id:b|紅葉]]").bodyExcerpt())
        assertNull(a.copy(body = " \n\t").bodyExcerpt())
    }

    @Test
    fun `preview boundary preserves emoji and combining characters`() {
        val prefix = "あ".repeat(159)
        for (character in listOf("🌱", "e\u0301")) {
            assertEquals(prefix + character, a.copy(body = prefix + character + "後").bodyExcerpt())
        }
    }

    @Test
    fun `a malformed view is dropped instead of failing the batch`() {
        val broken = org.json.JSONObject().put("content", org.json.JSONObject().put("id", "x"))
        assertEquals("x", pageFrom(broken)?.id)
    }
}
