package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.sp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LivePreviewTest {
    private fun transformed(
        source: String,
        cursor: Int = source.length,
        focused: Boolean = true,
    ) =
        livePreview(
            TextFieldValue(source, selection = TextRange(cursor)),
            focused,
        ).filter(AnnotatedString(source))

    /** The transformed text without newlines; anchors mark the line ends. */
    private fun rendered(result: TransformedText): String =
        result.text.text.replace(LINE_ANCHOR.toString(), "\n")

    @Test
    fun `an empty body stays empty`() {
        assertEquals("", transformed("").text.text)
    }

    @Test
    fun `list lines are paragraphs without phantom lines`() {
        val result = transformed("- a\n- b\n")
        // Every source newline becomes an anchor; the final empty line is a
        // zero-length paragraph, so no line ends with a newline.
        assertEquals("●\u00A0a\u2060●\u00A0b\u2060", result.text.text)
        assertEquals(3, result.text.paragraphStyles.size)
    }

    @Test
    fun `markers are hidden on an inactive line`() {
        assertEquals("Title\nbody", rendered(transformed("# Title\nbody")))
    }

    @Test
    fun `the cursor line keeps its markers`() {
        val result = transformed("# Title\nbody", cursor = 2)
        assertEquals("# Title\nbody", rendered(result))
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 24.sp })
    }

    @Test
    fun `emphasis code and links render their content`() {
        assertEquals(
            "a bold code label\nx",
            rendered(transformed("a **bold** `code` [[Title|label]]\nx")),
        )
    }

    @Test
    fun `mapping follows the hidden markers`() {
        val result = transformed("# H\nx")
        assertEquals(0, result.offsetMapping.originalToTransformed(0))
        assertEquals(0, result.offsetMapping.originalToTransformed(2))
        assertEquals(2, result.offsetMapping.transformedToOriginal(0))
        assertEquals(2, result.offsetMapping.originalToTransformed(4))
        assertEquals(4, result.offsetMapping.transformedToOriginal(2))
    }

    @Test
    fun `an empty heading and a second-line heading render`() {
        assertEquals("x\n\nz", rendered(transformed("x\n# \nz", cursor = 0)))
        assertEquals("x\nH\nz", rendered(transformed("x\n# H\nz", cursor = 0)))
    }

    @Test
    fun `a later italic close is used`() {
        assertEquals("a * b\nx", rendered(transformed("*a * b*\nx")))
    }

    @Test
    fun `bold surrounded by spaces stays literal`() {
        assertEquals("** spaced **\nx", rendered(transformed("** spaced **\nx")))
    }

    @Test
    fun `intraword underscores and spaced asterisks stay literal`() {
        assertEquals("snake_case_name\nx", rendered(transformed("snake_case_name\nx")))
        assertEquals("2 * 3 * 4\nx", rendered(transformed("2 * 3 * 4\nx")))
    }

    @Test
    fun `list and quote markers render on inactive lines`() {
        assertEquals(
            "●\u00A0item\n1.\u00A0first\nquote\nx",
            rendered(transformed("- item\n1. first\n> quote\nx")),
        )
    }

    @Test
    fun `newlines become paragraph boundaries and caret anchors`() {
        val result = transformed("# H\nx")
        assertEquals("H\u2060x", result.text.text)
        assertEquals(2, result.text.paragraphStyles.size)
        // The newline offset maps to the anchor at the end of its own line.
        assertEquals(1, result.offsetMapping.originalToTransformed(3))
    }

    @Test
    fun `a trailing newline keeps a final empty line`() {
        val result = transformed("a\n")
        assertEquals("a\u2060", result.text.text)
        assertEquals("a\n", rendered(result))
        assertTrue(result.text.paragraphStyles.any { it.start == 2 && it.end == 2 })
    }

    @Test
    fun `a list marker stays with the first word`() {
        // The separating space cannot break, so a long bare URL wraps inside the
        // URL instead of leaving the marker alone on the item's first line.
        val text = rendered(transformed("- https://wiki.resonite.com/Component:VirtualKeyboard\nx"))
        assertEquals("●\u00A0https://wiki.resonite.com/Component:VirtualKeyboard\nx", text)
    }

    @Test
    fun `consecutive quote lines share one block marker`() {
        assertEquals(
            "first\nsecond\nx",
            rendered(transformed("> first\n> second\nx")),
        )
    }

    @Test
    fun `the cursor line keeps its list marker`() {
        assertEquals("- item\nx", rendered(transformed("- item\nx", cursor = 3)))
        assertEquals("1. item\nx", rendered(transformed("1. item\nx", cursor = 3)))
    }

    @Test
    fun `an indented list keeps its indent`() {
        assertEquals("  ●\u00A0nested\nx", rendered(transformed("  - nested\nx")))
    }

    @Test
    fun `an italic pair still renders`() {
        assertEquals("italic\nx", rendered(transformed("_italic_\nx")))
    }

    @Test
    fun `an unfocused field renders every line`() {
        val result = transformed("# H\nbody", focused = false)
        assertEquals("H\nbody", rendered(result))
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 24.sp })
    }

    @Test
    fun `a composing line stays plain`() {
        val value =
            TextFieldValue(
                "# Heading",
                selection = TextRange(9),
                composition = TextRange(2, 9),
            )
        val result = livePreview(value).filter(AnnotatedString("# Heading"))
        assertEquals("# Heading", rendered(result))
        assertFalse(result.text.spanStyles.any { it.item.fontSize == 24.sp })
    }

    @Test
    fun `a committed link keeps its color while composing later on the same line`() {
        val source = "[[ToDo]] にほん"
        val value =
            TextFieldValue(
                source,
                selection = TextRange(source.length),
                composition = TextRange(9, source.length),
            )
        val spans = livePreview(value, missingLinks = emptySet()).filter(AnnotatedString(source)).text.spanStyles
        assertTrue(spans.any { it.start <= 2 && it.end >= 6 && it.item.color == FolioColors.Primary })
        assertTrue(spans.none { it.start <= 9 && it.end >= source.length && it.item.color == FolioColors.Primary })
    }

    @Test
    fun `an empty link label shows the target`() {
        assertEquals("Title\nx", rendered(transformed("[[Title|]]\nx")))
    }

    @Test
    fun `a folded task subtree is hidden with an ellipsis`() {
        val source = "- [ ] a\n  - [ ] b\n  - [ ] c\n- [ ] d"
        val folded =
            livePreview(TextFieldValue(source, TextRange(source.length)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("\u2003\u2003\u00A0a …\n- [ ] d", rendered(folded))
    }

    @Test
    fun `a folded task on the cursor line keeps its source marker`() {
        val source = "- [ ] a\n  - [ ] b\n- [ ] c"
        val folded =
            livePreview(TextFieldValue(source, TextRange(2)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("- [ ] a …\n\u2003\u00A0c", rendered(folded))
    }

    @Test
    fun `folding a task without children changes nothing`() {
        val source = "- [ ] a\n- [ ] b"
        val folded =
            livePreview(TextFieldValue(source, TextRange(source.length)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("\u2003\u00A0a\n- [ ] b", rendered(folded))
    }

    @Test
    fun `bullet and ordered folds reserve a chevron slot`() {
        val source = "- a\n  - b\n- c"
        val folded =
            livePreview(TextFieldValue(source, TextRange(source.length)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("\u2003●\u00A0a …\n- c", rendered(folded))

        val ordered = "1. alpha\n   beta\n2. gamma"
        val orderedFolded =
            livePreview(
                TextFieldValue(ordered, TextRange(ordered.length)),
                foldedStarts = setOf(0),
            ).filter(AnnotatedString(ordered))
        assertEquals("\u20031.\u00A0alpha …\n2. gamma", rendered(orderedFolded))
    }

    @Test
    fun `a bullet with children shows its chevron slot even when open`() {
        val source = "- parent\n  - child\n- leaf"
        val result =
            livePreview(TextFieldValue(source, TextRange(source.length)))
                .filter(AnnotatedString(source))
        assertEquals("\u2003●\u00A0parent\n  ●\u00A0child\n- leaf", rendered(result))
    }

    @Test
    fun `heading styles come before inline styles`() {
        val result = transformed("# a `b`\nx")
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 24.sp })
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 13.sp })
    }
    @Test
    fun `strikethrough at the end of a line is styled`() {
        val source = "~~done~~\nplain"
        val result =
            livePreview(TextFieldValue(source, TextRange(source.length)))
                .filter(AnnotatedString(source))
        assertEquals("done\nplain", rendered(result))
        assertTrue(result.text.spanStyles.any { it.item.textDecoration == TextDecoration.LineThrough })
    }

    @Test
    fun `task items reserve icon slots and keep the indentation`() {
        val source = "  - [ ] nested\n- [x] done\nplain"
        val result =
            livePreview(TextFieldValue(source, TextRange(source.length)))
                .filter(AnnotatedString(source))
        val text = rendered(result)
        assertEquals("  \u2003\u00A0nested\n\u2003\u00A0done\nplain", text)
        assertFalse(text.contains("☐"))
        assertFalse(text.contains("☑"))
        assertFalse(text.contains("[ ]"))
        assertFalse(text.contains("[x]"))
    }

    @Test
    fun `a visual line start maps to its own source line end`() {
        val source = "# H\nx\nplain"
        val text =
            livePreview(TextFieldValue(source, TextRange(source.length)))
                .filter(AnnotatedString(source))
        assertEquals(3, sourceLineEndForVisualStart(source, 0, text.offsetMapping))
        assertEquals(5, sourceLineEndForVisualStart(source, text.text.indexOf('x'), text.offsetMapping))
    }


    @Test
    fun `a missing title link uses the muted colour and maps the dashed range`() {
        val source = "[[Missing]]"
        val spans = FolioDocuments.inlineSpans(source)
        val missing = setOf("Missing")
        val result = livePreview(TextFieldValue(source, TextRange(source.length)), missingLinks = missing).filter(AnnotatedString(source))
        assertTrue(result.text.spanStyles.any { it.item.color == FolioColors.MissingLinkBody })
        assertEquals(listOf(2..8), missingLinkRanges(spans, missing))
    }
}
