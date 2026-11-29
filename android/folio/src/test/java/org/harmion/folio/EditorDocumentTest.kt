package org.harmion.folio

import org.harmion.sdk.Alignment
import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.BlockRange
import org.harmion.sdk.Document
import org.harmion.sdk.TableCell
import org.harmion.sdk.TableRow
import org.junit.Assert.assertEquals
import org.junit.Test

class EditorDocumentTest {

    private fun paragraph(start: Int, end: Int) = DocBlock.Paragraph(BlockRange(start, end, 1, 1), "p")

    private fun table(start: Int, end: Int) =
        DocBlock.Table(
            range = BlockRange(start, end, 1, 1),
            align = listOf(Alignment.LEFT),
            rows = listOf(TableRow(1, listOf(TableCell("a", start + 2, start + 3)))),
        )

    @Test
    fun `a page without widgets is one text run`() {
        val body = "# a\n\nparagraph\n"
        val document = Document(listOf(DocBlock.Heading(BlockRange(0, 3, 1, 1), 1, "a"), paragraph(5, 13)))

        val segments = editorSegments(document, body)

        assertEquals(listOf(TextSegment(0, body.length)), segments)
    }

    @Test
    fun `tables split the body into text runs`() {
        val body = "p0\n| a |\np1\n"
        val document = Document(listOf(paragraph(0, 3), table(3, 9), paragraph(9, 12)))

        val segments = editorSegments(document, body)

        assertEquals(
            listOf(TextSegment(0, 3), WidgetSegment(3, 9, document.blocks[1]), TextSegment(9, 12)),
            segments,
        )
    }

    @Test
    fun `reassembly keeps the table source and replaces text runs`() {
        val body = "p0\n| a |\np1\n"
        val document = Document(listOf(paragraph(0, 3), table(3, 9), paragraph(9, 12)))
        val segments = editorSegments(document, body)

        val assembled = assembleBody(body, segments, listOf("before", "", "after"))

        assertEquals("before" + body.substring(3, 9) + "after", assembled)
    }

    @Test
    fun `a widget moves with text edits before it`() {
        val body = "p0\n| a |\np1\n"
        val document = Document(listOf(paragraph(0, 3), table(3, 9), paragraph(9, 12)))
        val segments = editorSegments(document, body)

        assertEquals(6, editorOffset(segments, listOf("before", "", "after"), 1))
        assertEquals(12, editorOffset(segments, listOf("before", "", "after"), 2))
    }

    @Test
    fun `adjacent widgets have no text run between them`() {
        val body = "| a || b |"
        val document =
            Document(
                listOf(
                    table(0, 5),
                    DocBlock.Embed.Page(
                        BlockRange(5, 10, 1, 1),
                        "id:1|B",
                        "1",
                        null,
                        null,
                        "B",
                    ),
                ),
            )

        val segments = editorSegments(document, body)

        assertEquals(2, segments.size)
        assertEquals(WidgetSegment(5, 10, document.blocks[1]), segments[1])
    }

    @Test
    fun `utf16 offsets survive emoji before a table`() {
        val body = "😀\n| a |\n"
        val document = Document(listOf(paragraph(0, 3), table(3, 9)))

        val segments = editorSegments(document, body)

        assertEquals(TextSegment(0, 3), segments[0])
        assertEquals(WidgetSegment(3, 9, document.blocks[1]), segments[1])
    }
}
