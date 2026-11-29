package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CodeHighlightTest {

    private fun styleAt(annotated: AnnotatedString, index: Int): SpanStyle? =
        annotated.spanStyles.lastOrNull { index >= it.start && index < it.end }?.item

    @Test
    fun `rust keywords strings numbers and comments`() {
        val text = "let x = 42; // note\nlet s = \"hi\";\n"
        val annotated = highlightCode(text, "rust")

        assertEquals(text, annotated.text)
        assertEquals(FolioColors.CodeKeyword, styleAt(annotated, text.indexOf("let"))?.color)
        assertEquals(FolioColors.CodeNumber, styleAt(annotated, text.indexOf("42"))?.color)
        assertEquals(FolioColors.CodeComment, styleAt(annotated, text.indexOf("//"))?.color)
        assertEquals(FolioColors.CodeString, styleAt(annotated, text.indexOf("\"hi\""))?.color)
    }

    @Test
    fun `python hash comments`() {
        val text = "def f(x):\n    return x  # result\n"
        val annotated = highlightCode(text, "python")

        assertEquals(FolioColors.CodeKeyword, styleAt(annotated, text.indexOf("def"))?.color)
        assertEquals(FolioColors.CodeComment, styleAt(annotated, text.indexOf("#"))?.color)
    }

    @Test
    fun `fence lines stay unstyled`() {
        val text = "```rust\nlet x = 1\n```\n"
        val annotated = highlightCode(text, "rust")
        val codeLine = text.indexOf("let")

        assertTrue(annotated.spanStyles.none { it.start < codeLine })
        assertEquals(FolioColors.CodeKeyword, styleAt(annotated, codeLine)?.color)
    }

    @Test
    fun `unknown language still styles strings and numbers`() {
        val text = "x = \"a\" + 1\n"
        val annotated = highlightCode(text, "mystery")

        assertEquals(FolioColors.CodeString, styleAt(annotated, text.indexOf("\"a\""))?.color)
        assertEquals(FolioColors.CodeNumber, styleAt(annotated, text.indexOf("1"))?.color)
        assertNull(styleAt(annotated, 0))
    }

    @Test
    fun `the transformation keeps the text and offsets`() {
        val text = "let x = 1\n"
        val transformed = CodeStyle("rust").filter(AnnotatedString(text))

        assertEquals(text, transformed.text.text)
        assertEquals(0, transformed.offsetMapping.originalToTransformed(0))
        assertEquals(text.length, transformed.offsetMapping.originalToTransformed(text.length))
    }
}
