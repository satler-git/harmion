package org.harmion.folio

import org.harmion.folio.core.CollectionTerm
import org.junit.Assert.assertEquals
import org.junit.Test

class CollectionSelectionTest {
    private fun page(id: String, vararg kinds: String) =
        Page(id, id, "", setOf("wiki") + kinds, 0)

    @Test
    fun `collection excludes settings and caps the rendered pages`() {
        val settings = page("settings", "folio-settings")
        val pages = (1..101).map { page(it.toString().padStart(3, '0')) }

        val result =
            selectCollectionPages(
                listOf(CollectionTerm.Kind("wiki")),
                listOf(settings) + pages,
                emptySet(),
            )

        assertEquals(100, result.pages.size)
        assertEquals(1, result.hidden)
        assertEquals("001", result.pages.first().id)
    }

    @Test
    fun `collection drops ancestors before applying the limit`() {
        val pages = listOf(page("a"), page("b"), page("c"))

        val result =
            selectCollectionPages(
                listOf(CollectionTerm.Kind("wiki")),
                pages,
                setOf("a"),
            )

        assertEquals(listOf("b", "c"), result.pages.map { it.id })
        assertEquals(0, result.hidden)
    }
}
