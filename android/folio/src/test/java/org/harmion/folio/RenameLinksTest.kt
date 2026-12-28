package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RenameLinksTest {
    private fun page(id: String, title: String, body: String) =
        Page(id, title, body, setOf("wiki"), 0)

    @Test
    fun `renaming rewrites title links and leaves the source and ids alone`() {
        val source = page("old", "Old", "[[Old]]")
        val body = "[[Old]] [[Old|alias]] ![[Old]] [[id:abc|Old]] `[[Old]]`"
        val reference = page("ref", "Ref", body)

        val updates = rewriteTitleReferences(listOf(source, reference), "old", "Old", "New")

        assertEquals(listOf("ref"), updates.map { it.page.id })
        val rewritten = updates.single().body
        assertTrue(rewritten.contains("[[New]] [[New|alias]] ![[New]]"))
        assertTrue(rewritten.contains("[[id:abc|Old]]"))
        assertTrue(rewritten.contains("`[[Old]]`"))
    }

    @Test
    fun `a page without a title link is not rewritten`() {
        val pages =
            listOf(
                page("old", "Old", ""),
                page("ref", "Ref", "[[Other]]"),
            )
        assertEquals(emptyList<RenameLinkUpdate>(), rewriteTitleReferences(pages, "old", "Old", "New"))
    }
}
