package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AllPagesSortTest {
    private fun page(id: String, body: String = "", updatedAt: Long = 0) =
        Page(
            id = id,
            title = id.uppercase(),
            body = body,
            kinds = setOf("wiki"),
            updatedAt = updatedAt,
        )

    private val hub = page("hub", "[[id:leaf]] [[id:other]]", updatedAt = 10)
    private val leaf = page("leaf", "", updatedAt = 20)
    private val other = page("other", "", updatedAt = 5)
    private val island = page("island", "", updatedAt = 30)
    private val pages = listOf(hub, leaf, other, island)

    @Test
    fun `link order uses precomputed outgoing plus incoming counts`() {
        val index = LinkIndex(pages)
        assertEquals(2, index.linkCount("hub"))
        assertEquals(0, index.backlinkCount("hub"))
        assertEquals(0, index.linkCount("leaf"))
        assertEquals(1, index.backlinkCount("leaf"))
        assertEquals(0, index.linkTotal("island"))

        val ordered = orderedPages(pages, AllPagesSort.Links, index)
        // hub: 2 outgoing; leaf: 1 incoming + newer tie; other: 1 incoming;
        // island: 0 links.
        assertEquals(listOf("hub", "leaf", "other", "island"), ordered.map { it.id })
    }

    @Test
    fun `orphans are pages no other page links to`() {
        val index = LinkIndex(pages)
        val orphans = orderedPages(pages, AllPagesSort.Orphans, index)
        // hub has no incoming links, island is isolated; leaf and other are backlinked.
        assertEquals(listOf("hub", "island"), orphans.map { it.id })
    }

    @Test
    fun `sorting and filtering keep working after the graph handle is released`() {
        val index = LinkIndex(pages)
        index.close()
        assertTrue(index.isGraphReleased)
        // Graph-backed calls fall back to empty after close...
        assertTrue(index.backlinks("leaf").isEmpty())
        // ...but the precomputed memory counts still order the list correctly.
        assertEquals(
            listOf("hub", "leaf", "other", "island"),
            orderedPages(pages, AllPagesSort.Links, index).map { it.id },
        )
        assertEquals(
            listOf("hub", "island"),
            orderedPages(pages, AllPagesSort.Orphans, index).map { it.id },
        )
    }
}
