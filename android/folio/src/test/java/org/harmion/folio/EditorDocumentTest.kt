package org.harmion.folio

import org.harmion.sdk.Alignment
import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.BlockRange
import org.harmion.sdk.Document
import org.harmion.sdk.TableCell
import org.harmion.sdk.TableRow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class EditorDocumentTest {

    private fun paragraph(start: Int, end: Int) = DocBlock.Paragraph(BlockRange(start, end, 1, 1), "p")

    private fun table(start: Int, end: Int) =
        DocBlock.Table(
            range = BlockRange(start, end, 1, 1),
            align = listOf(Alignment.LEFT),
            rows = listOf(TableRow(1, listOf(TableCell("a", start + 2, start + 3)))),
        )

    private fun pageEmbed(start: Int, end: Int) =
        DocBlock.Embed.Page(
            BlockRange(start, end, 1, 1),
            "id:1|B",
            "1",
            null,
            null,
            "B",
        )

    private val body = "p0\n| a |\np1\n"
    private val document = Document(listOf(paragraph(0, 3), table(3, 9), paragraph(9, 12)))
    private val segments = editorSegments(document, body)

    @Test
    fun `a page without widgets is one text run`() {
        val text = "# a\n\nparagraph\n"
        val doc = Document(listOf(DocBlock.Heading(BlockRange(0, 3, 1, 1), 1, "a"), paragraph(5, 13)))

        assertEquals(listOf(TextSegment(0, text.length)), editorSegments(doc, text))
    }

    @Test
    fun `a table owns the newline before it`() {
        assertEquals(
            listOf(
                TextSegment(0, 2),
                WidgetSegment(3, 9, document.blocks[1], 2),
                TextSegment(9, 12),
            ),
            segments,
        )
    }

    @Test
    fun `the initial texts rebuild the body exactly`() {
        val initial = listOf("p0", "", "p1\n")
        assertEquals(body, assembleBody(body, segments, initial))
    }

    @Test
    fun `typing at the boundary keeps the table on its own line`() {
        val assembled = assembleBody(body, segments, listOf("px", "", "p1\n"))

        assertEquals("px\n| a |\np1\n", assembled)
        assertTrue(assembled.lineSequence().any { it == "| a |" })
    }

    @Test
    fun `text edits before the table move its content start`() {
        assertEquals(7, editorOffset(body, segments, listOf("before", "", "after"), 1))
    }

    @Test
    fun `segment starts cover text runs and widgets`() {
        val layout = layoutEditor(body, segments, listOf("p0", "", "p1\n"))
        assertEquals(listOf(0, 3, 9), layout.segmentStarts.toList())
        assertEquals(listOf(-1, 3, -1), layout.widgetStarts.toList())
        assertEquals(13, editorSegmentStart(body, segments, listOf("before", "", "after"), 2))
    }

    @Test
    fun `embed removal takes the whole line and its newline`() {
        val body = "a\n![[B]]\nc"
        val range = embedRemovalRange(body, body.indexOf("![[B]]"), "![[B]]".length)!!
        assertEquals("a\nc", body.removeRange(range.first, range.last + 1))
    }

    @Test
    fun `removing the last embed leaves the preceding line intact`() {
        val body = "a\n![[B]]"
        val range = embedRemovalRange(body, body.indexOf("![[B]]"), "![[B]]".length)!!
        assertEquals("a\n", body.removeRange(range.first, range.last + 1))
        assertNull(embedRemovalRange(body, -1, 3))
    }

    @Test
    fun `an offset maps to the nearest editable segment`() {
        assertEquals(0, textSegmentIndexForOffset(segments, 1))
        assertEquals(0, textSegmentIndexForOffset(segments, 4))
        assertEquals(2, textSegmentIndexForOffset(segments, 10))
        assertNull(textSegmentIndexForOffset(emptyList(), 3))
    }

    @Test
    fun `a leading widget gets an empty text run above it`() {
        val text = "| a |\n"
        val doc = Document(listOf(table(0, 6)))

        assertEquals(
            listOf(TextSegment(0, 0), WidgetSegment(0, 6, doc.blocks[0], 0), TextSegment(6, 6)),
            editorSegments(doc, text),
        )
        assertEquals("# h\n| a |\ntail", assembleBody(text, editorSegments(doc, text), listOf("# h", "", "tail")))
    }

    @Test
    fun `a trailing widget without a newline still lets text follow`() {
        val text = "p\n| a |"
        val doc = Document(listOf(paragraph(0, 2), table(2, 7)))
        val parts = editorSegments(doc, text)

        assertEquals("p\n| a |\nx", assembleBody(text, parts, listOf("p", "", "x")))
    }

    @Test
    fun `crlf is owned by the widget`() {
        val text = "p\r\n| a |\r\n"
        val doc = Document(listOf(paragraph(0, 3), table(3, 10)))
        val parts = editorSegments(doc, text)

        assertEquals(
            listOf(
                TextSegment(0, 1),
                WidgetSegment(3, 10, doc.blocks[1], 1),
                TextSegment(10, 10),
            ),
            parts,
        )
        assertEquals("px\r\n| a |\r\n", assembleBody(text, parts, listOf("px", "", "")))
    }

    @Test
    fun `utf16 offsets survive emoji before a table`() {
        val text = "😀\n| a |\n"
        val doc = Document(listOf(paragraph(0, 2), table(3, 9)))
        val parts = editorSegments(doc, text)

        assertEquals(TextSegment(0, 2), parts[0])
        assertEquals(WidgetSegment(3, 9, doc.blocks[1], 2), parts[1])
        assertEquals(text, assembleBody(text, parts, listOf("😀", "")))
    }

    @Test
    fun `adjacent widgets are not separated twice`() {
        val text = "| a |\n![[id:1|B]]\n"
        val doc = Document(listOf(table(0, 6), pageEmbed(6, 18)))
        val parts = editorSegments(doc, text)

        assertEquals(
            listOf(
                TextSegment(0, 0),
                WidgetSegment(0, 6, doc.blocks[0], 0),
                WidgetSegment(6, 18, doc.blocks[1], 6),
                TextSegment(18, 18),
            ),
            parts,
        )
        assertEquals(text, assembleBody(text, parts, listOf("", "", "", "")))
    }

    @Test
    fun `a code fence is its own editable segment`() {
        val text = "p\n```rust\nx\n```\nq\n"
        val doc = Document(listOf(paragraph(0, 2), DocBlock.Code(BlockRange(2, 16, 2, 5), "rust", "rust", "x", true), paragraph(16, 18)))
        val parts = editorSegments(doc, text)

        assertEquals(
            listOf(
                TextSegment(0, 1),
                CodeSegment(2, 16, doc.blocks[1] as DocBlock.Code, 1),
                TextSegment(16, 18),
            ),
            parts,
        )
        val initial = listOf("p", text.substring(2, 16), "q\n")
        assertEquals(text, assembleBody(text, parts, initial))
        val edited = listOf("p", "```rust\ny\n```\n", "q\n")
        assertEquals("p\n```rust\ny\n```\nq\n", assembleBody(text, parts, edited))
    }

    @Test
    fun `an empty body still has one text run`() {
        assertEquals(listOf(TextSegment(0, 0)), editorSegments(Document(emptyList()), ""))
    }
}
