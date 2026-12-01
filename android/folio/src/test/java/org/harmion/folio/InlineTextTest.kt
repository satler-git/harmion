package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import org.junit.Assert.assertEquals
import org.junit.Test

class InlineTextTest {
    private fun page(id: String, title: String) = Page(id, title, "", setOf("wiki"), 0)

    private fun resolve(target: String): Page? =
        when (target) {
            "id:b" -> page("b", "B")
            "B" -> page("b", "B")
            else -> null
        }

    private fun links(text: AnnotatedString): Int = text.getLinkAnnotations(0, text.length).size

    @Test
    fun `a link shows the current title and stays clickable inside bold`() {
        val rendered = inlineText("**[[id:b|stale]]**", ::resolve) {}
        assertEquals("B", rendered.text)
        assertEquals(1, links(rendered))
    }

    @Test
    fun `an unresolved link is muted and not clickable`() {
        val rendered = inlineText("[[missing]]", ::resolve) {}
        assertEquals("missing", rendered.text)
        assertEquals(0, links(rendered))
    }

    @Test
    fun `syntax markers are not rendered`() {
        assertEquals("a bold code", inlineText("a **bold** `code`", ::resolve) {}.text)
    }
}
