package org.harmion.folio

import org.harmion.sdk.Alignment
import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.BlockRange
import org.harmion.sdk.Document
import org.harmion.sdk.TableCell
import org.harmion.sdk.TableRow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class TableEditTest {

    private val body = "| a | b |\n|---|---|\n| 1 | 2 |\n"

    private fun tableOf(body: String): DocBlock.Table {
        fun cell(text: String, from: Int): TableCell {
            val start = body.indexOf(text, from)
            require(start >= 0) { "missing $text" }
            return TableCell(text, start, start + text.length)
        }
        val a = cell("a", 0)
        val b = cell("b", a.end)
        val one = cell("1", b.end)
        val two = cell("2", one.end)
        return DocBlock.Table(
            range = BlockRange(0, body.length, 1, 3),
            align = listOf(Alignment.LEFT, Alignment.LEFT),
            rows =
                listOf(
                    TableRow(1, listOf(a, b)),
                    TableRow(3, listOf(one, two)),
                ),
        )
    }

    @Test
    fun `replaces only the edited cells and keeps the table syntax`() {
        val table = tableOf(body)
        val edited = listOf(listOf("alpha", ""), listOf("1", "2 | 3"))

        val updated = replaceTableCells(body, table, edited)

        assertEquals("| alpha |  |\n|---|---|\n| 1 | 2 \\| 3 |\n", updated)
    }

    @Test
    fun `empty cells are replaced without leaving a stray span`() {
        val table = tableOf(body)
        val edited = listOf(listOf("a", "b"), listOf("", ""))

        val updated = replaceTableCells(body, table, edited)

        assertEquals("| a | b |\n|---|---|\n|  |  |\n", updated)
    }

    @Test
    fun `pipes are escaped and newlines collapse`() {
        assertEquals("a\\|b", escapeTableCell("a|b"))
        assertEquals("a\\|b", escapeTableCell("a\\|b"))
        assertEquals("a b", escapeTableCell("a\nb"))
        assertEquals("a b", escapeTableCell("a\r\nb"))
        assertEquals("\\|", escapeTableCell("|"))
    }

    @Test
    fun `escaped pipes display unescaped`() {
        assertEquals("a|b", unescapeTableCell("a\\|b"))
        assertEquals("a\\b", unescapeTableCell("a\\b"))
    }

    @Test
    fun `finds the table containing an offset`() {
        val document = Document(listOf(tableOf(body)))

        assertEquals(tableOf(body), tableAt(document, 5))
        assertNull(tableAt(document, body.length))
        assertNull(tableAt(Document(listOf(DocBlock.Paragraph(BlockRange(0, 3, 1, 1), "x"))), 1))
    }

    @Test
    fun `a shape change is rejected`() {
        val error =
            try {
                replaceTableCells(body, tableOf(body), listOf(listOf("a")))
                null
            } catch (caught: IllegalArgumentException) {
                caught
            }
        assertNotNull(error)
    }
}
