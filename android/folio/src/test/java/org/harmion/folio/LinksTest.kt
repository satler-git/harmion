package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LinksTest {
    private fun page(id: String, title: String, body: String = "", updated: Long = 0) =
        Page(id, title, body, setOf("wiki"), updated)

    @Test
    fun `a page that links both ways appears once`() {
        val a = page("a", "A", "[[id:b]]")
        val b = page("b", "B", "[[id:a]]")
        val index = LinkIndex(listOf(a, b))

        val links = buildLinkList(index.page("a")!!, index)

        assertEquals(1, links.direct.size)
        assertEquals("b", links.direct.single().id)
        assertTrue(links.groups.isEmpty())
    }

    @Test
    fun `direct links keep outgoing order then backlinks, with unresolved links in place`() {
        val a = page("a", "A", "[[id:b]] [[Ghost]]")
        val b = page("b", "B", "")
        val c = page("c", "C", "[[id:a]]")
        val index = LinkIndex(listOf(a, b, c))

        val links = buildLinkList(index.page("a")!!, index)

        assertEquals(listOf("b", null, "c"), links.direct.map { it.id })
        assertEquals("Ghost", links.direct[1].title)
        assertTrue(links.direct[1].creatable)
    }

    @Test
    fun `a direct page is not repeated as a 2-hop child`() {
        val root = page("root", "Root", "[[id:a]] [[id:c]]")
        val a = page("a", "A", "[[id:c]]")
        val c = page("c", "C", "")
        val index = LinkIndex(listOf(root, a, c))

        val links = buildLinkList(index.page("root")!!, index)

        assertEquals(listOf("a", "c"), links.direct.map { it.id })
        assertTrue(links.groups.isEmpty())
    }

    @Test
    fun `2-hop routes keep the via and ranked children`() {
        val root = page("root", "Root", "[[id:a]] [[id:b]]")
        val a = page("a", "A", "[[id:s]] [[id:x]]")
        val b = page("b", "B", "[[id:s]] [[id:y]]")
        val s = page("s", "S", "")
        val x = page("x", "X", "", updated = 1)
        val y = page("y", "Y", "", updated = 2)
        val index = LinkIndex(listOf(root, a, b, s, x, y))

        val links = buildLinkList(index.page("root")!!, index)

        assertEquals(listOf("a", "b"), links.direct.map { it.id })
        assertTrue(links.plainDirect.isEmpty())
        assertEquals(listOf("a", "b"), links.groups.map { it.via.id })
        assertEquals(listOf("s", "x"), links.groups[0].targets.map { it.id })
        assertEquals(listOf("y"), links.groups[1].targets.map { it.id })
    }

    @Test
    fun `a shared uncreated title is kept as a 2-hop via`() {
        val root = page("root", "Root", "[[Ghost]]")
        val b = page("b", "B", "[[Ghost]]")
        val index = LinkIndex(listOf(root, b))

        val links = buildLinkList(index.page("root")!!, index)

        assertEquals("Ghost", links.groups.single().via.title)
        assertNull(links.groups.single().via.id)
        assertTrue(links.groups.single().via.creatable)
        assertEquals(listOf("b"), links.groups.single().targets.map { it.id })
    }

    @Test
    fun `an uncreated 2-hop target through a backlink stays visible`() {
        val root = page("root", "Root", "")
        val c = page("c", "C", "[[Root]] [[Fresh]]")
        val index = LinkIndex(listOf(root, c))

        val links = buildLinkList(index.page("root")!!, index)

        val group = links.groups.single()
        assertEquals("c", group.via.id)
        val target = group.targets.single()
        assertEquals("Fresh", target.title)
        assertNull(target.id)
        assertTrue(target.creatable)
    }

    @Test
    fun `unresolved id links cannot be created`() {
        val a = page("a", "A", "[[id:0123]]")
        val index = LinkIndex(listOf(a))

        val link = buildLinkList(index.page("a")!!, index).direct.single()

        assertNull(link.page)
        assertFalse(link.creatable)
        assertEquals("id:0123", link.target)
    }

    @Test
    fun `a page with no links has an empty list`() {
        val a = page("a", "A", "")
        val index = LinkIndex(listOf(a))

        assertTrue(buildLinkList(index.page("a")!!, index).isEmpty)
    }

    @Test
    fun `the pull-up needs the bottom, no keyboard, links, distance and speed`() {
        assertTrue(shouldOpenLinks(true, false, true, 100f, 1000f, 48f, 600f))
        assertFalse(shouldOpenLinks(false, false, true, 100f, 1000f, 48f, 600f))
        assertFalse(shouldOpenLinks(true, true, true, 100f, 1000f, 48f, 600f))
        assertFalse(shouldOpenLinks(true, false, false, 100f, 1000f, 48f, 600f))
        assertFalse(shouldOpenLinks(true, false, true, 47f, 1000f, 48f, 600f))
        assertFalse(shouldOpenLinks(true, false, true, 100f, 599f, 48f, 600f))
    }
}
