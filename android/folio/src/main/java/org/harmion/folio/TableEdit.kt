package org.harmion.folio

import org.harmion.sdk.Alignment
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

/** Append an empty row with [columns] cells; the header is row 0. */
fun addRow(cells: List<List<String>>, columns: Int): List<List<String>> =
    cells + listOf(List(columns) { "" })

/** Delete the last body row; the header row is kept. */
fun deleteRow(cells: List<List<String>>): List<List<String>> =
    if (cells.size > 1) cells.dropLast(1) else cells

fun addColumn(cells: List<List<String>>): List<List<String>> = cells.map { it + "" }

fun deleteColumn(cells: List<List<String>>): List<List<String>> {
    val columns = cells.maxOfOrNull { it.size } ?: 1
    return if (columns > 1) cells.map { it.dropLast(1) } else cells
}

fun nextAlignment(alignment: Alignment): Alignment =
    when (alignment) {
        Alignment.NONE -> Alignment.LEFT
        Alignment.LEFT -> Alignment.CENTER
        Alignment.CENTER -> Alignment.RIGHT
        Alignment.RIGHT -> Alignment.NONE
    }

/**
 * Canonical table text for a structural edit (rows, columns or alignment).
 * Cell-only edits do not use this: they keep the authored layout.
 */
fun renderTable(rows: List<List<String>>, align: List<Alignment>): String {
    val columns = rows.maxOfOrNull { it.size } ?: 1
    val builder = StringBuilder()
    rows.forEachIndexed { rowIndex, row ->
        builder.append("| ")
        for (column in 0 until columns) {
            if (column > 0) builder.append(" | ")
            builder.append(escapeTableCell(row.getOrElse(column) { "" }))
        }
        builder.append(" |")
        if (rowIndex == 0) {
            builder.append('\n').append("| ")
            for (column in 0 until columns) {
                if (column > 0) builder.append(" | ")
                builder.append(
                    when (align.getOrElse(column) { Alignment.NONE }) {
                        Alignment.NONE -> "---"
                        Alignment.LEFT -> ":---"
                        Alignment.CENTER -> ":---:"
                        Alignment.RIGHT -> "---:"
                    },
                )
            }
            builder.append(" |")
        }
        if (rowIndex < rows.lastIndex) builder.append('\n')
    }
    return builder.toString()
}

/** Replace the table's source range, keeping the trailing newline state. */
fun replaceTable(body: String, table: DocBlock.Table, rendered: String): String {
    val original = body.substring(table.range.start, table.range.end)
    val newline = if (original.endsWith("\n")) "\n" else ""
    return body.replaceRange(table.range.start, table.range.end, rendered + newline)
}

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
