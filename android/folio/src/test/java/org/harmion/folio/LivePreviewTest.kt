package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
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

    @Test
    fun `markers are hidden on an inactive line`() {
        assertEquals("Title\nbody", transformed("# Title\nbody").text.text)
    }

    @Test
    fun `the cursor line keeps its markers`() {
        val result = transformed("# Title\nbody", cursor = 2)
        assertEquals("# Title\nbody", result.text.text)
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 24.sp })
    }

    @Test
    fun `emphasis code and links render their content`() {
        assertEquals(
            "a bold code label\nx",
            transformed("a **bold** `code` [[Title|label]]\nx").text.text,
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
        assertEquals("x\n\nz", transformed("x\n# \nz", cursor = 0).text.text)
        assertEquals("x\nH\nz", transformed("x\n# H\nz", cursor = 0).text.text)
    }

    @Test
    fun `a later italic close is used`() {
        assertEquals("a * b\nx", transformed("*a * b*\nx").text.text)
    }

    @Test
    fun `bold surrounded by spaces stays literal`() {
        assertEquals("** spaced **\nx", transformed("** spaced **\nx").text.text)
    }

    @Test
    fun `intraword underscores and spaced asterisks stay literal`() {
        assertEquals("snake_case_name\nx", transformed("snake_case_name\nx").text.text)
        assertEquals("2 * 3 * 4\nx", transformed("2 * 3 * 4\nx").text.text)
    }

    @Test
    fun `list and quote markers render on inactive lines`() {
        assertEquals(
            "● item\n1. first\nquote\nx",
            transformed("- item\n1. first\n> quote\nx").text.text,
        )
    }

    @Test
    fun `consecutive quote lines share one block marker`() {
        assertEquals(
            "first\nsecond\nx",
            transformed("> first\n> second\nx").text.text,
        )
    }

    @Test
    fun `the cursor line keeps its list marker`() {
        assertEquals("- item\nx", transformed("- item\nx", cursor = 3).text.text)
        assertEquals("1. item\nx", transformed("1. item\nx", cursor = 3).text.text)
    }

    @Test
    fun `an indented list keeps its indent`() {
        assertEquals("  ● nested\nx", transformed("  - nested\nx").text.text)
    }

    @Test
    fun `an italic pair still renders`() {
        assertEquals("italic\nx", transformed("_italic_\nx").text.text)
    }

    @Test
    fun `an unfocused field renders every line`() {
        val result = transformed("# H\nbody", focused = false)
        assertEquals("H\nbody", result.text.text)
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
        assertEquals("# Heading", result.text.text)
        assertFalse(result.text.spanStyles.any { it.item.fontSize == 24.sp })
    }

    @Test
    fun `an empty link label shows the target`() {
        assertEquals("Title\nx", transformed("[[Title|]]\nx").text.text)
    }

    @Test
    fun `a folded subtree is hidden with an ellipsis`() {
        val source = "- a\n  - b\n  - c\n- d"
        val folded =
            livePreview(TextFieldValue(source, TextRange(source.length)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("● a …\n- d", folded.text.text)
    }

    @Test
    fun `a folded parent on the cursor line keeps its marker`() {
        val source = "- a\n  - b\n- c"
        val folded =
            livePreview(TextFieldValue(source, TextRange(2)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("- a …\n● c", folded.text.text)
    }

    @Test
    fun `folding without children changes nothing`() {
        val source = "- a\n- b"
        val folded =
            livePreview(TextFieldValue(source, TextRange(source.length)), foldedStarts = setOf(0))
                .filter(AnnotatedString(source))
        assertEquals("● a\n- b", folded.text.text)
    }

    @Test
    fun `a fold with a blank line keeps the next sibling visible`() {
        val source = "- alpha\n1. beta\n\n  delta\n- epsilon\nlink"
        val cursor = source.length
        val folded =
            livePreview(
                TextFieldValue(source, TextRange(cursor)),
                foldedStarts = setOf(source.indexOf("1. beta")),
            ).filter(AnnotatedString(source))
        assertEquals("● alpha\n1. beta …\n● epsilon\nlink", folded.text.text)
    }

    @Test
    fun `heading styles come before inline styles`() {
        val result = transformed("# a `b`\nx")
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 24.sp })
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 13.sp })
    }
}
