package org.harmion.folio

import org.harmion.folio.core.CollectionTerm
import org.junit.Assert.assertEquals
import org.junit.Test

class CollectionSelectionTest {
    private fun page(id: String, vararg kinds: String) =
        Page(id, id, "", setOf("wiki") + kinds, 0)

    private fun settingsPage() =
        Page("settings", "Settings", "", setOf("harmion-settings"), 0)

    @Test
    fun `collection excludes settings and caps the rendered pages`() {
        val settings = settingsPage()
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
    fun `collection excludes harmion settings even when a term matches`() {
        val settings =
            Page(
                id = "settings",
                title = "Settings",
                body = "",
                kinds = setOf("harmion-settings"),
                updatedAt = 0,
                attributes = listOf(PageAttribute("wiki", "period", "daily")),
            )

        val result =
            selectCollectionPages(
                listOf(CollectionTerm.StringEquals("wiki", "period", "daily")),
                listOf(settings, page("a")),
                emptySet(),
            )

        assertEquals(emptyList<String>(), result.pages.map { it.id })
        assertEquals(0, result.hidden)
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
