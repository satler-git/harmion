package org.harmion.folio

import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.Document

/** The table whose range contains [offset], if any. Offsets are UTF-16. */
fun tableAt(document: Document, offset: Int): DocBlock.Table? =
    document.blocks
        .filterIsInstance<DocBlock.Table>()
        .firstOrNull { offset >= it.range.start && offset < it.range.end }

/**
 * Replace only the edited cell spans in [body]. The table's pipes, padding and
 * alignment row stay exactly as written; the table is never re-normalized.
 */
fun replaceTableCells(
    body: String,
    table: DocBlock.Table,
    edited: List<List<String>>,
): String {
    require(edited.size == table.rows.size) { "row count changed" }
    val replacements = ArrayList<Triple<Int, Int, String>>()
    table.rows.forEachIndexed { rowIndex, row ->
        val cells = edited[rowIndex]
        require(cells.size == row.cells.size) { "cell count changed" }
        row.cells.forEachIndexed { cellIndex, cell ->
            replacements +=
                Triple(cell.start, cell.end, escapeTableCell(cells[cellIndex]))
        }
    }
    val out = StringBuilder(body)
    for ((start, end, text) in replacements.sortedByDescending { it.first }) {
        out.replace(start, end, text)
    }
    return out.toString()
}

/** For display only: a cell keeps `\|` in the source, but shows the pipe. */
fun unescapeTableCell(text: String): String = text.replace("\\|", "|")

/** Keep one cell on one line and escape a pipe that is not already escaped. */
fun escapeTableCell(text: String): String {
    val out = StringBuilder(text.length)
    var i = 0
    while (i < text.length) {
        val ch = text[i]
        when {
            ch == '\\' && i + 1 < text.length && text[i + 1] == '|' -> {
                out.append("\\|")
                i += 2
            }
            ch == '|' -> {
                out.append("\\|")
                i++
            }
            ch == '\r' -> {
                i++
            }
            ch == '\n' -> {
                out.append(' ')
                i++
            }
            else -> {
                out.append(ch)
                i++
            }
        }
    }
    return out.toString()
}
