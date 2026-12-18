package org.harmion.folio

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.sp

@Composable
internal fun CodeEditor(
    value: TextFieldValue,
    language: String,
    onValueChange: (TextFieldValue) -> Unit,
    onKeyEvent: (KeyEvent) -> Boolean,
    readOnly: Boolean,
    modifier: Modifier,
    onVisibleLine: (String?) -> Unit,
    onDelete: (() -> Unit)?,
) {
    val context = LocalContext.current
    var focused by remember { mutableStateOf(false) }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val lineNumbers =
        remember(value.text) {
            val lines = value.text.split('\n')
            val last = lines.indexOfLast { it.isNotEmpty() }
            var offset = 0
            var codeLine = 0
            buildList {
                lines.forEachIndexed { index, line ->
                    val fence = (index == 0 && isFenceLine(line)) ||
                        (index == last && index > 0 && org.harmion.folio.core.closesCodeFence(lines.first(), line))
                    if (index <= last && !fence) {
                        add(offset to (++codeLine).toString())
                    }
                    offset += line.length + 1
                }
            }
        }
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(vertical = 8.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(FolioColors.Surface1)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp)),
    ) {
        CodeHeader(
            language = language,
            onCopy = { copyCode(context, codeFenceBody(value.text)) },
            onDelete = onDelete,
        )
        HorizontalDivider(color = FolioColors.OutlineVariant)
        val display = remember(value.text, focused) { codeDisplayRange(value.text, hideFences = !focused) }
        val measured = layout?.takeIf { it.layoutInput.text.text == value.text.substring(display) }
        fun displayed(offset: Int) = (offset - display.first).coerceIn(0, display.last + 1 - display.first)
        Row(
            Modifier.fillMaxWidth().padding(vertical = 4.dp).drawBehind {
                val codeLayout = measured ?: return@drawBehind
                lineNumbers.forEachIndexed { index, (offset, _) ->
                    if (index % 2 == 0) return@forEachIndexed
                    val end = value.text.indexOf('\n', offset).let { if (it < 0) value.text.length else it }
                    val top = codeLayout.getLineTop(codeLayout.getLineForOffset(displayed(offset)))
                    val bottom = codeLayout.getLineBottom(codeLayout.getLineForOffset(displayed(end)))
                    drawRect(
                        color = FolioColors.Surface2.copy(alpha = 0.45f),
                        topLeft = Offset(0f, top),
                        size = Size(size.width, bottom - top),
                    )
                }
            }.padding(end = 12.dp),
        ) {
            Box(Modifier.padding(start = 10.dp, end = 4.dp).width(28.dp)) {
                if (measured != null) for ((offset, number) in lineNumbers) {
                    val top = measured.getLineTop(measured.getLineForOffset(displayed(offset)))
                    Text(
                        text = number,
                        color = FolioColors.Outline,
                        fontSize = 11.sp,
                        lineHeight = 20.sp,
                        style = TextStyle(lineHeightStyle = editorLineHeightStyle),
                        fontFamily = FontFamily.Monospace,
                        textAlign = TextAlign.End,
                        modifier = Modifier.fillMaxWidth().offset { IntOffset(0, top.toInt()) },
                    )
                }
            }
            BasicTextField(
                value = value,
                onValueChange = onValueChange,
                readOnly = readOnly,
                modifier = modifier.weight(1f).padding(start = 4.dp).reportVisibleLine(layout, onVisibleLine)
                    .onFocusChanged { focused = it.isFocused }
                    .onPreviewKeyEvent(onKeyEvent),
                textStyle = TextStyle(
                    color = FolioColors.CodeText,
                    fontSize = 12.sp,
                    lineHeight = 20.sp,
                    lineHeightStyle = editorLineHeightStyle,
                    fontFamily = FontFamily.Monospace,
                ),
                cursorBrush = SolidColor(FolioColors.Primary),
                visualTransformation = remember(language, focused) { CodeStyle(language, hideFences = !focused) },
                onTextLayout = { layout = it },
            )
        }
    }
}


