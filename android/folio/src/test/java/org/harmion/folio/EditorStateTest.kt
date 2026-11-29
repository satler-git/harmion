package org.harmion.folio

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.harmion.sdk.Alignment
import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.BlockRange
import org.harmion.sdk.Document
import org.harmion.sdk.TableCell
import org.harmion.sdk.TableRow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class EditorStateTest {

    private fun paragraph(start: Int, end: Int) = DocBlock.Paragraph(BlockRange(start, end, 1, 1), "p")

    private fun table(start: Int, end: Int) =
        DocBlock.Table(
            range = BlockRange(start, end, 1, 1),
            align = listOf(Alignment.LEFT),
            rows = listOf(TableRow(1, listOf(TableCell("a", start + 2, start + 3)))),
        )

    @Test
    fun `unchanged fields keep their selection`() {
        val body = "p\n| a |\nq\n"
        val doc = Document(listOf(paragraph(0, 2), table(2, 8), paragraph(8, 10)))
        val segments = editorSegments(doc, body)
        val old =
            listOf(
                TextFieldValue("p", TextRange(1)),
                TextFieldValue(""),
                TextFieldValue("q\n", TextRange(1)),
            )

        val reconciled = reconcileTexts(old, segments, body)

        assertSame(old[0], reconciled[0])
        assertSame(old[2], reconciled[2])
    }

    @Test
    fun `a changed field takes the new source instead of dropping rows`() {
        val newBody = "a | b\n---|---\n1 | 2\n# x | y\nq\n"
        val doc = Document(listOf(table(0, 20), paragraph(20, newBody.length)))
        val segments = editorSegments(doc, newBody)
        val old =
            listOf(
                TextFieldValue(""),
                TextFieldValue(""),
                TextFieldValue("q\n", TextRange(1)),
            )

        val reconciled = reconcileTexts(old, segments, newBody)

        assertEquals(newBody.substring(20), reconciled[2].text)
        assertEquals(newBody, assembleBody(newBody, segments, reconciled.map { it.text }))
    }

    @Test
    fun `a leading field drops the newline now owned by the widget`() {
        val body = "x\n| a |\n|---|\n"
        val doc = Document(listOf(paragraph(0, 1), table(2, 14)))
        val segments = editorSegments(doc, body)
        val old =
            listOf(
                TextFieldValue("x\n", TextRange(2)),
                TextFieldValue(""),
                TextFieldValue(""),
            )

        val reconciled = reconcileTexts(old, segments, body)

        assertEquals("x", reconciled[0].text)
        assertEquals(body, assembleBody(body, segments, reconciled.map { it.text }))
    }
}
