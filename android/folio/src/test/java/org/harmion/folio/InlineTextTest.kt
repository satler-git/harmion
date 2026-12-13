package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextDecoration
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
    fun `canonical Content outside the wiki index keeps its label and can be opened`() {
        val id = "a".repeat(64)
        val rendered = inlineText("[[id:$id|14:32]]", ::resolve) {}
        assertEquals("14:32", rendered.text)
        assertEquals(id, rendered.getLinkAnnotations(0, rendered.length)
            .single().item.let { (it as androidx.compose.ui.text.LinkAnnotation.Clickable).tag })
    }

    @Test
    fun `web links keep their authored labels and browser destinations`() {
        val rendered = inlineText("🔗 [仕様](https://example.net/a) https://example.org/。", ::resolve) {}
        assertEquals("🔗 仕様 https://example.org/。", rendered.text)
        val urls = rendered.getLinkAnnotations(0, rendered.length).map {
            (it.item as androidx.compose.ui.text.LinkAnnotation.Url).url
        }
        assertEquals(listOf("https://example.net/a", "https://example.org/"), urls)
    }

    @Test
    fun `syntax markers are not rendered`() {
        assertEquals("a bold code", inlineText("a **bold** `code`", ::resolve) {}.text)
    }
    @Test
    fun `strikethrough hides its delimiters and keeps the line`() {
        val rendered = inlineText("a ~~done~~ b", ::resolve) {}
        assertEquals("a done b", rendered.text)
        org.junit.Assert.assertTrue(
            rendered.spanStyles.any { it.item.textDecoration == TextDecoration.LineThrough },
        )
    }

    @Test
    fun `task marker is parsed from the list text`() {
        assertEquals(TaskText(false, "buy milk"), taskText("[ ] buy milk"))
        assertEquals(TaskText(true, "done"), taskText("[x] done"))
        assertEquals(null, taskText("plain"))
    }

}
