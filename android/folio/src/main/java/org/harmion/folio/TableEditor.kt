package org.harmion.folio

import androidx.compose.foundation.border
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import org.harmion.sdk.Block as DocBlock

/**
 * Edits a table cell by cell. Saving replaces only the cell spans; the table's
 * pipes, padding and alignment row are left untouched.
 */
@Composable
fun TableEditorDialog(
    table: DocBlock.Table,
    onDismiss: () -> Unit,
    onSave: (List<List<String>>) -> Unit,
) {
    var cells by remember(table) {
        mutableStateOf(table.rows.map { row -> row.cells.map { it.text } })
    }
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
                                row.forEachIndexed { cellIndex, text ->
                                    if (cellIndex > 0) {
                                        Spacer(Modifier.width(6.dp))
                                    }
                                    BasicTextField(
                                        value = text,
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
                        TextButton(onClick = { onSave(cells) }) {
                            Text(
                                text = stringResource(R.string.action_save),
                                color = FolioColors.Primary,
                                fontSize = 13.sp,
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun List<List<String>>.withCell(row: Int, cell: Int, value: String): List<List<String>> =
    mapIndexed { rowIndex, cells ->
        if (rowIndex != row) {
            cells
        } else {
            cells.mapIndexed { cellIndex, text -> if (cellIndex == cell) value else text }
        }
    }
