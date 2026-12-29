package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LinkSelectionTest {
    private fun page(id: String, title: String, body: String = "") =
        Page(id, title, body, setOf("wiki"), 0)

    @Test
    fun `canonical id link keeps the fragment and adds the page title as label`() {
        assertEquals("[[id:abc123|Same]]", canonicalIdLink("[[Same]]", "abc123", "Same"))
        assertEquals("[[id:abc123#sec|Label]]", canonicalIdLink("[[Same#sec|Label]]", "abc123", "Same"))
        assertEquals("![[id:abc123|Same]]", canonicalIdLink("![[Same]]", "abc123", "Same"))
    }

    @Test
    fun `normalizing replaces only the chosen occurrence`() {
        val text = "[[Same]] and [[Same]]"
        val source = EditorLinkSource(0, 0, 8)
        val chosen = page("first", "Same")
        assertEquals("[[id:first|Same]] and [[Same]]", normalizeAmbiguousLink(text, source, chosen))
        assertNull(normalizeAmbiguousLink("plain", source, chosen))
    }

    @Test
    fun `pages with the same title are returned in index order`() {
        val first = page("a", "Same", "first body")
        val second = page("b", "Same", "second body")
        val index = LinkIndex(listOf(first, second))
        assertEquals(listOf("a", "b"), index.pagesWithTitle("Same").map { it.id })
        assertEquals(2, index.titleCount("Same"))
    }

    @Test
    fun `an ambiguous title link is not creatable and carries its candidates`() {
        val root = page("root", "Root", "[[Same]]")
        val first = page("a", "Same", "first")
        val second = page("b", "Same", "second")
        val index = LinkIndex(listOf(root, first, second))
        val target = buildLinkList(root, index).direct.single()
        assertTrue(target.ambiguous)
        assertTrue(!target.creatable)
        assertEquals(listOf("a", "b"), target.candidates.map { it.id })
    }

    @Test
    fun `an ambiguous alias is not creatable and keeps D-58 candidate order`() {
        val root = page("root", "Root", "[[共有別名]]")
        val first = Page(
            id = "b",
            title = "First",
            body = "",
            kinds = setOf("wiki"),
            updatedAt = 999,
            aliases = listOf("共有別名"),
            createdAt = 10,
        )
        val second = Page(
            id = "a",
            title = "Second",
            body = "",
            kinds = setOf("wiki"),
            updatedAt = 0,
            aliases = listOf("共有別名"),
            createdAt = 10,
        )
        val index = LinkIndex(listOf(root, first, second))
        val target = buildLinkList(root, index).direct.single()
        assertTrue(target.ambiguous)
        assertTrue(!target.creatable)
        assertEquals(listOf("a", "b"), target.candidates.map { it.id })
    }

    @Test
    fun `a resolved backlink is marked only when it is not an outgoing link`() {
        val a = page("a", "A", "[[id:b]]")
        val b = page("b", "B", "[[id:a]] [[id:c]]")
        val c = page("c", "C", "[[id:a]]")
        val index = LinkIndex(listOf(a, b, c))
        val links = buildLinkList(a, index)
        assertEquals("b", links.direct[0].id)
        assertTrue(!links.direct[0].backlink)
        assertEquals("c", links.direct[1].id)
        assertTrue(links.direct[1].backlink)
    }
}
