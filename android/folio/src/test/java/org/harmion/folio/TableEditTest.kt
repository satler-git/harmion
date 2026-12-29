package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TableEditTest {

    private val body = "| a | b |\n|---|---|\n| 1 | 2 |\n"

    private fun tableOf(body: String): Block.Table {
        fun cell(text: String, from: Int): TableCell {
            val start = body.indexOf(text, from)
            require(start >= 0) { "missing $text" }
            return TableCell(text, start, start + text.length)
        }
        val a = cell("a", 0)
        val b = cell("b", a.end)
        val one = cell("1", b.end)
        val two = cell("2", one.end)
        return Block.Table(
            range = BlockRange(0, body.length, 1, 3),
            align = listOf(Alignment.NONE, Alignment.NONE),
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
        assertNull(tableAt(Document(listOf(Block.Paragraph(BlockRange(0, 3, 1, 1), "x"))), 1))
    }

    @Test
    fun `renders a canonical table with alignment`() {
        assertEquals(
            "| a | b |\n| :--- | ---: |\n| 1 | 2 |",
            renderTable(
                listOf(listOf("a", "b"), listOf("1", "2")),
                listOf(Alignment.LEFT, Alignment.RIGHT),
            ),
        )
    }

    @Test
    fun `rendering escapes pipes`() {
        assertEquals(
            "| a\\|b |\n| --- |",
            renderTable(listOf(listOf("a|b")), listOf(Alignment.NONE)),
        )
    }

    @Test
    fun `replaceTable keeps the surrounding text and newline`() {
        val body = "p\n| a |\n|---|\nq\n"
        val table =
            Block.Table(
                BlockRange(2, 14, 1, 3),
                listOf(Alignment.NONE),
                listOf(TableRow(1, listOf(TableCell("a", 4, 5)))),
            )

        assertEquals("p\n| x |\n|---|\nq\n", replaceTable(body, table, "| x |\n|---|"))
    }

    @Test
    fun `structure helpers go through core and keep the header and one column`() {
        val block = "| 項目 | 値 |\n| --- | --- |\n| りんご | 100 |\n"

        val added = insertTableRowBelow(block, 1, 1)!!
        assertEquals(2, added.focus.row)
        assertTrue(added.text.contains("| りんご | 100 |\n|  |  |"))
        val removedRow = deleteTableRowAt(added.text, 2, 1)!!
        assertEquals(block, removedRow.text)

        val addedColumn = insertTableColumnRight(block, 1, 1)!!
        assertEquals(2, addedColumn.focus.col)
        assertTrue(addedColumn.text.contains("| 項目 | 値 |  |"))
        val removedColumn = deleteTableColumnAt(addedColumn.text, 1, 2)!!
        assertEquals(block, removedColumn.text)

        assertNull(deleteTableRowAt(block, 0, 0))
        assertNull(deleteTableColumnAt("| a |\n| --- |", 0, 0))
        assertNull(deleteTableRowAt("| a |\n| --- |", 0, 0))
        assertEquals(Alignment.CENTER, nextAlignment(Alignment.LEFT))
        assertEquals(Alignment.NONE, nextAlignment(Alignment.RIGHT))
    }

    @Test
    fun `a trailing backslash does not escape the closing pipe`() {
        val body = "| a | b |\n|---|---|\n| 1 |  |\n"
        val table =
            Block.Table(
                BlockRange(0, body.length, 1, 3),
                listOf(Alignment.NONE, Alignment.NONE),
                listOf(
                    TableRow(1, listOf(TableCell("a", 2, 3), TableCell("b", 6, 7))),
                    TableRow(3, listOf(TableCell("1", 22, 23), TableCell("", 27, 27))),
                ),
            )

        val updated =
            replaceTableCells(body, table, listOf(listOf("a", "b"), listOf("1", "\\")))

        assertEquals("| a | b |\n|---|---|\n| 1 |  \\ |\n", updated)
        assertFalse(updated.contains("\\|"))
    }

    @Test
    fun `a compact table keeps the pipe after a trailing backslash`() {
        val body = "|a|b|\n|---|---|\n|1|2|\n"
        val table =
            Block.Table(
                BlockRange(0, body.length, 1, 3),
                listOf(Alignment.NONE, Alignment.NONE),
                listOf(
                    TableRow(1, listOf(TableCell("a", 1, 2), TableCell("b", 3, 4))),
                    TableRow(3, listOf(TableCell("1", 17, 18), TableCell("2", 19, 20))),
                ),
            )

        val updated =
            replaceTableCells(body, table, listOf(listOf("a\\", "b"), listOf("1", "2")))

        assertTrue(updated.startsWith("|a\\ |b|"))
    }

    @Test
    fun `ragged padding stays on the cell path until it is filled`() {
        val table =
            Block.Table(
                BlockRange(0, 10, 1, 3),
                listOf(Alignment.NONE),
                listOf(
                    TableRow(1, listOf(TableCell("a", 2, 3), TableCell("b", 6, 7))),
                    TableRow(3, listOf(TableCell("1", 10, 11))),
                ),
            )

        val empty =
            planTableSave(
                table,
                listOf(listOf("a", "b"), listOf("1", "")),
                listOf(Alignment.NONE, Alignment.NONE),
            )
        assertFalse(empty.structural)
        assertEquals(listOf("1"), empty.cells[1])

        val filled =
            planTableSave(
                table,
                listOf(listOf("a", "b"), listOf("1", "x")),
                listOf(Alignment.NONE, Alignment.NONE),
            )
        assertTrue(filled.structural)
    }

    @Test
    fun `an alignment change becomes structural`() {
        val table =
            Block.Table(
                BlockRange(0, 10, 1, 3),
                listOf(Alignment.NONE),
                listOf(
                    TableRow(1, listOf(TableCell("a", 2, 3), TableCell("b", 6, 7))),
                    TableRow(3, listOf(TableCell("1", 10, 11), TableCell("2", 13, 14))),
                ),
            )

        assertTrue(
            planTableSave(
                table,
                listOf(listOf("a", "b"), listOf("1", "2")),
                listOf(Alignment.LEFT, Alignment.NONE),
            ).structural,
        )
    }

    @Test
    fun `a short delimiter row does not force a rewrite`() {
        val table =
            Block.Table(
                BlockRange(0, 10, 1, 3),
                listOf(Alignment.LEFT),
                listOf(
                    TableRow(1, listOf(TableCell("a", 2, 3), TableCell("b", 6, 7))),
                    TableRow(3, listOf(TableCell("1", 10, 11), TableCell("2", 13, 14))),
                ),
            )

        val plan =
            planTableSave(
                table,
                listOf(listOf("a", "b"), listOf("1", "2")),
                listOf(Alignment.LEFT, Alignment.NONE),
            )

        assertFalse(plan.structural)
    }


    @Test
    fun `editable table pads ragged rows and unescapes cells`() {
        val table =
            Block.Table(
                BlockRange(0, 10, 1, 3),
                listOf(Alignment.LEFT),
                listOf(
                    TableRow(1, listOf(TableCell("a", 2, 3), TableCell("b\\|c", 4, 7))),
                    TableRow(3, listOf(TableCell("1", 10, 11))),
                ),
            )

        assertEquals(2, tableColumns(table))
        assertEquals(
            listOf(listOf("a", "b|c"), listOf("1", "")),
            editableTableCells(table),
        )
        assertEquals(
            listOf(Alignment.LEFT, Alignment.NONE),
            editableTableAlignments(table, 2),
        )
    }

    @Test
    fun `a wikilink after a table stays a paragraph and pipes inside links stay in cells`() {
        val body = "| a | b |\n|---|---|\n| [[id:abc|label]] | 2 |\n[[id:abc|Infobox]]\n"
        val document = FolioDocuments.parse(body)
        assertEquals(2, document.blocks.size)
        val table = document.blocks[0] as Block.Table
        assertEquals(2, table.rows.size)
        assertEquals(2, table.rows[1].cells.size)
        assertEquals("[[id:abc|label]]", table.rows[1].cells[0].text)
        assertEquals("2", table.rows[1].cells[1].text)
        assertEquals("[[id:abc|Infobox]]", (document.blocks[1] as Block.Paragraph).text)
    }

    @Test
    fun `renderTable keeps at least one column`() {
        assertEquals("|  |\n| --- |", renderTable(listOf(emptyList()), emptyList()))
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
