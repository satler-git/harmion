package org.harmion.folio

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.withTimeoutOrNull

/**
 * One editable text run of the document. Renders the live preview, turns taps
 * on a bullet into fold toggles and taps on `[[links]]` into navigation, and
 * leaves long presses to the platform so selection still works.
 */
@Composable
internal fun EditorTextRun(
    value: TextFieldValue,
    segmentIndex: Int,
    textSize: BodyTextSize,
    readOnly: Boolean,
    foldedStarts: Set<Int>,
    onValueChange: (TextFieldValue) -> Unit,
    onToggleFold: (Int) -> Unit,
    onOpenLink: (String) -> Unit,
    onKeyEvent: (KeyEvent) -> Boolean,
    modifier: Modifier = Modifier,
) {
    val interaction = remember(segmentIndex) { MutableInteractionSource() }
    val focused by interaction.collectIsFocusedAsState()
    val preview = livePreview(value, focused, foldedStarts)
    val transformed = remember(value, focused, foldedStarts) {
        preview.filter(AnnotatedString(value.text))
    }
    var layout by remember(segmentIndex) { mutableStateOf<TextLayoutResult?>(null) }
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        readOnly = readOnly,
        modifier =
            modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 24.dp)
                .onPreviewKeyEvent(onKeyEvent)
                .pointerInput(value.text, foldedStarts, readOnly) {
                    if (readOnly) return@pointerInput
                    val tapTimeoutMs = 300L
                    awaitEachGesture {
                        val down =
                            awaitFirstDown(
                                requireUnconsumed = false,
                                pass = PointerEventPass.Final,
                            )
                        var upChange: PointerInputChange? = null
                        withTimeoutOrNull(tapTimeoutMs) {
                            while (true) {
                                val event = awaitPointerEvent(PointerEventPass.Final)
                                val change = event.changes.firstOrNull { it.id == down.id } ?: break
                                if (!change.pressed) {
                                    upChange = change
                                    break
                                }
                            }
                        }
                        val up = upChange ?: return@awaitEachGesture
                        val slop = viewConfiguration.touchSlop
                        val dx = up.position.x - down.position.x
                        val dy = up.position.y - down.position.y
                        if (dx * dx + dy * dy > slop * slop) return@awaitEachGesture
                        val layoutResult = layout ?: return@awaitEachGesture
                        val transformedOffset = layoutResult.getOffsetForPosition(up.position)
                        val sourceOffset =
                            transformed.offsetMapping
                                .transformedToOriginal(transformedOffset)
                                .coerceIn(0, value.text.length)
                        val marker = tapOnOutlineMarker(value.text, sourceOffset)
                        if (marker != null) {
                            onToggleFold(marker.start)
                            return@awaitEachGesture
                        }
                        val link = linkAt(value.text, sourceOffset) ?: return@awaitEachGesture
                        val target = link.target.substringBefore('#').trim()
                        if (target.isEmpty() || link.target.startsWith("id:")) {
                            return@awaitEachGesture
                        }
                        onOpenLink(target)
                    }
                },
        textStyle =
            TextStyle(
                color = FolioColors.BodyText,
                fontSize = textSize.bodySp.sp,
                lineHeight = textSize.lineSp.sp,
            ),
        cursorBrush = SolidColor(FolioColors.Primary),
        interactionSource = interaction,
        visualTransformation = preview,
        onTextLayout = { layout = it },
    )
}
