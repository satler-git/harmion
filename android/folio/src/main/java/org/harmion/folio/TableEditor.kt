package org.harmion.folio

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

private val cellsSaver = listSaver<List<List<String>>, ArrayList<String>>(
    save = { rows -> rows.map { ArrayList(it) } },
    restore = { rows -> rows },
)

private val alignmentSaver = listSaver<List<TableAlignment>, String>(
    save = { columns -> columns.map { it.name } },
    restore = { names -> names.map { TableAlignment.valueOf(it) } },
)

/**
 * Edits a table cell by cell and adds/removes rows and columns. Cell-only saves
 * replace the cell spans; a structural or alignment change rewrites the table.
 */
@Composable
fun TableEditorDialog(
    table: Block.Table,
    enabled: Boolean = true,
    onDismiss: () -> Unit,
    onSave: (List<List<String>>, List<TableAlignment>) -> Unit,
) {
    val initialColumns =
        maxOf(table.rows.maxOfOrNull { it.cells.size } ?: 1, table.align.size, 1)
    var cells by rememberSaveable(table, stateSaver = cellsSaver) {
        mutableStateOf(
            table.rows.map { row ->
                List(initialColumns) { index -> row.cells.getOrNull(index)?.text ?: "" }
            },
        )
    }
    var align by rememberSaveable(table, stateSaver = alignmentSaver) {
        mutableStateOf(
            List(initialColumns) { index ->
                table.align.getOrNull(index) ?: TableAlignment.NONE
            },
        )
    }
    val columns = cells.maxOfOrNull { it.size } ?: 1
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Box(
            modifier = Modifier.fillMaxSize().padding(16.dp),
            contentAlignment = Alignment.Center,
        ) {
            Surface(
                color = FolioColors.Surface,
                shape = RoundedCornerShape(14.dp),
                modifier = Modifier.fillMaxWidth().widthIn(max = 720.dp),
            ) {
                Column(modifier = Modifier.padding(16.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.End,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TableAction(stringResource(R.string.table_add_row)) {
                            cells = addRow(cells, columns)
                        }
                        TableAction(
                            label = stringResource(R.string.table_delete_row),
                            enabled = cells.size > 1,
                        ) {
                            cells = deleteRow(cells)
                        }
                        TableAction(stringResource(R.string.table_add_column)) {
                            cells = addColumn(cells)
                            align = align + TableAlignment.NONE
                        }
                        TableAction(
                            label = stringResource(R.string.table_delete_column),
                            enabled = columns > 1,
                        ) {
                            cells = deleteColumn(cells)
                            align = align.dropLast(1)
                        }
                    }
                    Row(modifier = Modifier.fillMaxWidth().padding(bottom = 4.dp)) {
                        for (column in 0 until columns) {
                            Text(
                                text =
                                    stringResource(
                                        alignmentRes(
                                            align.getOrElse(column) { TableAlignment.NONE },
                                        ),
                                    ),
                                color = FolioColors.OnSurfaceVariant,
                                fontSize = 11.sp,
                                textAlign = TextAlign.Center,
                                modifier =
                                    Modifier
                                        .weight(1f)
                                        .clickable(role = Role.Button) {
                                            align =
                                                align.toMutableList().also {
                                                    it[column] = nextAlignment(it[column])
                                                }
                                        }
                                        .padding(vertical = 4.dp),
                            )
                        }
                    }
                    Column(
                        modifier =
                            Modifier
                                .heightIn(max = 420.dp)
                                .verticalScroll(rememberScrollState()),
                    ) {
                        cells.forEachIndexed { rowIndex, row ->
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp),
                            ) {
                                for (cellIndex in 0 until columns) {
                                    if (cellIndex > 0) {
                                        Spacer(Modifier.width(6.dp))
                                    }
                                    BasicTextField(
                                        value = row.getOrElse(cellIndex) { "" },
                                        onValueChange = { value ->
                                            cells = cells.withCell(rowIndex, cellIndex, value)
                                        },
                                        singleLine = true,
                                        textStyle =
                                            TextStyle(
                                                color =
                                                    if (rowIndex == 0) {
                                                        FolioColors.OnSurface
                                                    } else {
                                                        FolioColors.BodyText
                                                    },
                                                fontSize = 13.sp,
                                                fontWeight =
                                                    if (rowIndex == 0) {
                                                        FontWeight.SemiBold
                                                    } else {
                                                        FontWeight.Normal
                                                    },
                                            ),
                                        modifier =
                                            Modifier
                                                .weight(1f)
                                                .border(
                                                    1.dp,
                                                    FolioColors.OutlineVariant,
                                                    RoundedCornerShape(4.dp),
                                                )
                                                .padding(horizontal = 6.dp, vertical = 5.dp),
                                    )
                                }
                            }
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(onClick = onDismiss) {
                            Text(
                                text = stringResource(R.string.action_cancel),
                                color = FolioColors.OnSurfaceVariant,
                                fontSize = 13.sp,
                            )
                        }
                        TextButton(
                            onClick = { onSave(cells, align) },
                            enabled = enabled,
                        ) {
                            Text(
                                text = stringResource(R.string.action_save),
                                color = if (enabled) FolioColors.Primary else FolioColors.Outline,
                                fontSize = 13.sp,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TableAction(
    label: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Text(
        text = label,
        color = if (enabled) FolioColors.Primary else FolioColors.Outline,
        fontSize = 12.sp,
        modifier =
            Modifier
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(horizontal = 6.dp, vertical = 6.dp),
    )
}

private fun alignmentRes(alignment: TableAlignment): Int =
    when (alignment) {
        TableAlignment.NONE -> R.string.align_none
        TableAlignment.LEFT -> R.string.align_left
        TableAlignment.CENTER -> R.string.align_center
        TableAlignment.RIGHT -> R.string.align_right
    }

private fun List<List<String>>.withCell(row: Int, cell: Int, value: String): List<List<String>> =
    mapIndexed { rowIndex, cells ->
        if (rowIndex != row) {
            cells
        } else {
            cells.mapIndexed { cellIndex, text -> if (cellIndex == cell) value else text }
        }
    }
