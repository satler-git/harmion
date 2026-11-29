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
    fun `go and javascript use the library grammars`() {
        val go = highlightCode("func main() { // note\n\treturn }", "go")
        assertEquals(FolioColors.CodeKeyword, styleAt(go, 0)?.color)
        assertEquals(FolioColors.CodeComment, styleAt(go, go.text.indexOf("//"))?.color)

        val json = highlightCode("{\"a\": 42}", "json")
        assertEquals(FolioColors.CodeString, styleAt(json, 1)?.color)
        assertEquals(FolioColors.CodeNumber, styleAt(json, json.text.indexOf("42"))?.color)
    }

    @Test
    fun `block comments and triple strings cross lines`() {
        val rust = highlightCode("/* one\n two */\nlet x = 1", "rust")
        assertEquals(FolioColors.CodeComment, styleAt(rust, 2)?.color)
        assertEquals(FolioColors.CodeComment, styleAt(rust, rust.text.indexOf("*/"))?.color)
        assertEquals(FolioColors.CodeKeyword, styleAt(rust, rust.text.indexOf("let"))?.color)

        val python = highlightCode("x = \"\"\"one\ntwo\"\"\"\ny = 2", "python")
        assertEquals(FolioColors.CodeString, styleAt(python, python.text.indexOf("one"))?.color)
        assertEquals(FolioColors.CodeString, styleAt(python, python.text.indexOf("two"))?.color)
    }

    @Test
    fun `ledger directives dates accounts amounts and comments`() {
        val text =
            "2026-11-16 * 買い物\n  支出:食費  1,200 JPY\n  資産:現金  -1,200 JPY\n; note"
        val annotated = highlightCode(text, "ledger")

        assertEquals(FolioColors.CodeNumber, styleAt(annotated, text.indexOf("2026"))?.color)
        assertEquals(FolioColors.CodeKeyword, styleAt(annotated, text.indexOf("*"))?.color)
        assertEquals(FolioColors.CodeType, styleAt(annotated, text.indexOf("支出"))?.color)
        assertEquals(FolioColors.CodeString, styleAt(annotated, text.indexOf("1,200"))?.color)
        assertEquals(FolioColors.CodeNumber, styleAt(annotated, text.indexOf("-1,200"))?.color)
        assertEquals(FolioColors.CodeComment, styleAt(annotated, text.indexOf("; note"))?.color)
    }

    @Test
    fun `unknown language stays plain`() {
        val text = "x = \"a\" + 1\n"
        val annotated = highlightCode(text, "mystery")

        assertTrue(annotated.spanStyles.isEmpty())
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
