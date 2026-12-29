package org.harmion.folio

import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import org.harmion.folio.core.TableCellSpan
import org.harmion.folio.core.TableCellPos
import org.harmion.folio.core.TableEditResult
import org.harmion.folio.core.ColumnPosition as CoreColumnPosition
import org.harmion.folio.core.RowPosition as CoreRowPosition
import org.harmion.folio.core.escapeTableCell as coreEscapeTableCell
import org.harmion.folio.core.Alignment as CoreTableAlignment
import org.harmion.folio.core.deleteTableColumn as coreDeleteTableColumn
import org.harmion.folio.core.deleteTableRow as coreDeleteTableRow
import org.harmion.folio.core.insertTableColumn as coreInsertTableColumn
import org.harmion.folio.core.insertTableRow as coreInsertTableRow
import org.harmion.folio.core.renderTable as coreRenderTable
import org.harmion.folio.core.replaceTableCells as coreReplaceTableCells
import org.harmion.folio.core.unescapeTableCell as coreUnescapeTableCell


/** The table whose range contains [offset], if any. Offsets are UTF-16. */
fun tableAt(document: Document, offset: Int): Block.Table? =
    document.blocks
        .filterIsInstance<Block.Table>()
        .firstOrNull { offset >= it.range.start && offset < it.range.end }

/**
 * Replace only the edited cell spans in [body]. The table's pipes, padding and
 * alignment row stay exactly as written; the table is never re-normalized.
 */
fun replaceTableCells(
    body: String,
    table: Block.Table,
    edited: List<List<String>>,
): String {
    require(edited.size == table.rows.size) { "row count changed" }
    val spans = table.rows.flatMap { row -> row.cells.map { TableCellSpan(it.start, it.end) } }
    return requireNotNull(coreReplaceTableCells(body, spans, edited)) {
        "cell count changed"
    }
}

/** For display only: a cell keeps `\|` in the source, but shows the pipe. */
fun unescapeTableCell(text: String): String = coreUnescapeTableCell(text)

/** Structural table edits go through wiki-core's canonical Markdown table editor. */
fun insertTableRowBelow(block: String, row: Int, col: Int): TableEditResult? =
    coreInsertTableRow(block, TableCellPos(row, col), CoreRowPosition.BELOW)

fun deleteTableRowAt(block: String, row: Int, col: Int): TableEditResult? =
    coreDeleteTableRow(block, TableCellPos(row, col))

fun insertTableColumnRight(block: String, row: Int, col: Int): TableEditResult? =
    coreInsertTableColumn(block, TableCellPos(row, col), CoreColumnPosition.RIGHT)

fun deleteTableColumnAt(block: String, row: Int, col: Int): TableEditResult? =
    coreDeleteTableColumn(block, TableCellPos(row, col))

fun nextAlignment(alignment: Alignment): Alignment =
    when (alignment) {
        Alignment.NONE -> Alignment.LEFT
        Alignment.LEFT -> Alignment.CENTER
        Alignment.CENTER -> Alignment.RIGHT
        Alignment.RIGHT -> Alignment.NONE
    }

data class TableSavePlan(
    val cells: List<List<String>>,
    val structural: Boolean,
)

/**
 * Keep a cell-only save on the range path even when the table is ragged or the
 * delimiter row is narrower than the header. The dialog pads rows and the
 * alignment to the widest column; those padded cells are ignored unless the
 * user filled one or changed a padded column's alignment.
 */
fun planTableSave(
    table: Block.Table,
    cells: List<List<String>>,
    align: List<Alignment>,
): TableSavePlan {
    if (cells.size != table.rows.size) return TableSavePlan(cells, true)
    val trimmed = ArrayList<List<String>>(cells.size)
    var structural = false
    cells.forEachIndexed { rowIndex, row ->
        val width = table.rows[rowIndex].cells.size
        if (row.size < width) {
            structural = true
            trimmed += row
        } else {
            if (row.drop(width).any { it.isNotEmpty() }) structural = true
            trimmed += row.take(width)
        }
    }
    if (align.size < table.align.size ||
        align.take(table.align.size) != table.align ||
        align.drop(table.align.size).any { it != Alignment.NONE }
    ) {
        structural = true
    }
    return TableSavePlan(if (structural) cells else trimmed, structural)
}

/**
 * Canonical table text for a structural edit (rows, columns or alignment).
 * Cell-only edits do not use this: they keep the authored layout.
 */
fun renderTable(rows: List<List<String>>, align: List<Alignment>): String =
    coreRenderTable(
        rows,
        align.map {
            when (it) {
                Alignment.NONE -> CoreTableAlignment.NONE
                Alignment.LEFT -> CoreTableAlignment.LEFT
                Alignment.CENTER -> CoreTableAlignment.CENTER
                Alignment.RIGHT -> CoreTableAlignment.RIGHT
            }
        },
    )

/** Replace the table's source range, keeping the trailing newline state. */
fun replaceTable(body: String, table: Block.Table, rendered: String): String {
    val original = body.substring(table.range.start, table.range.end)
    val newline = if (original.endsWith("\n")) "\n" else ""
    return body.replaceRange(table.range.start, table.range.end, rendered + newline)
}

/** Keep one cell on one line and escape a pipe that is not already escaped. */
fun escapeTableCell(text: String): String = coreEscapeTableCell(text)

/** Header separator and the first column divider are slightly stronger than the rest of the grid. */
internal val TableStrongLine = Color(0xFF5C586E)
internal val TableSoftLine = Color(0x1CFFFFFF)

internal fun Modifier.tableColumnDivider(column: Int): Modifier =
    if (column <= 0) {
        this
    } else {
        drawBehind {
            drawLine(
                color = if (column == 1) TableStrongLine else TableSoftLine,
                start = Offset(0f, 0f),
                end = Offset(0f, size.height),
                strokeWidth = 1.dp.toPx(),
            )
        }
    }

/** Widest column count used while editing, including a trailing alignment-only column. */
fun tableColumns(table: Block.Table): Int =
    maxOf(table.rows.maxOfOrNull { it.cells.size } ?: 1, table.align.size, 1)

/** Current cell values with pipes unescaped, padded to [columns]. */
fun editableTableCells(table: Block.Table, columns: Int = tableColumns(table)): List<List<String>> =
    table.rows.map { row ->
        List(columns) { index ->
            unescapeTableCell(row.cells.getOrNull(index)?.text ?: "")
        }
    }

/** Current column alignments padded to [columns]. */
fun editableTableAlignments(table: Block.Table, columns: Int = tableColumns(table)): List<TableAlignment> =
    List(columns) { index -> table.align.getOrNull(index) ?: Alignment.NONE }
