package org.harmion.folio

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Copies code to the platform clipboard. */
fun copyCode(context: Context, text: String) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    clipboard.setPrimaryClip(ClipData.newPlainText("code", text))
}

/** The body of a fenced block, without its opening and closing fence lines. */
fun codeFenceBody(text: String): String {
    val lines = text.split('\n').toMutableList()
    if (lines.isNotEmpty() && isFenceLine(lines.first())) lines.removeAt(0)
    val lastNonBlank = lines.indexOfLast { it.isNotBlank() }
    if (lastNonBlank >= 0 && isFenceLine(lines[lastNonBlank])) {
        while (lines.size > lastNonBlank) lines.removeAt(lines.lastIndex)
    }
    return lines.joinToString("\n").trimEnd('\n')
}

internal fun isFenceLine(line: String): Boolean {
    val trimmed = line.trimStart()
    return trimmed.startsWith("```") || trimmed.startsWith("~~~")
}

/** A shared cap for rendered and editable code: language, copy, and line rules. */
@Composable
internal fun CodeHeader(
    language: String,
    onCopy: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val label = language.ifBlank { stringResource(R.string.code_label) }
    Row(
        modifier =
            modifier
                .fillMaxWidth()
                .padding(start = 10.dp, end = 6.dp, top = 3.dp, bottom = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            color = FolioColors.OnSurfaceVariant,
            fontFamily = FontFamily.Monospace,
            fontSize = 10.sp,
            fontWeight = FontWeight.Medium,
            modifier = Modifier.weight(1f),
        )
        Row(
            modifier =
                Modifier
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(role = Role.Button, onClick = onCopy)
                    .padding(horizontal = 5.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                Icons.Outlined.ContentCopy,
                contentDescription = null,
                tint = FolioColors.Primary,
                modifier = Modifier.size(13.dp),
            )
            Spacer(Modifier.width(5.dp))
            Text(
                text = stringResource(R.string.action_copy),
                color = FolioColors.Primary,
                fontSize = 11.sp,
            )
        }
    }
}

/** Rendered fenced code with a line-number gutter, line bands and a copy action. */
@Composable
internal fun CodeView(
    text: String,
    language: String,
    modifier: Modifier = Modifier,
    onEdit: (() -> Unit)? = null,
    reserveFenceSpace: Boolean = false,
) {
    val context = LocalContext.current
    val editLabel = if (onEdit != null) stringResource(R.string.action_edit_code) else null
    val annotated = remember(text, language) { highlightCode(text, language) }
    val lines = remember(text) { text.split('\n') }
    val lineCount = lines.size
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .then(modifier)
                .padding(vertical = 8.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(FolioColors.Surface1)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp))
                .then(
                    if (onEdit != null) {
                        Modifier
                            .clickable(role = Role.Button, onClick = onEdit)
                            .semantics { if (editLabel != null) contentDescription = editLabel }
                    } else {
                        Modifier
                    },
                ),
    ) {
        CodeHeader(
            language = language,
            onCopy = { copyCode(context, text) },
        )
        HorizontalDivider(color = FolioColors.OutlineVariant)
        if (reserveFenceSpace) Spacer(Modifier.height(32.dp))
        var start = 0
        lines.forEachIndexed { index, line ->
            val lineText = line.substring(0, minOf(line.length, annotated.length - start).coerceAtLeast(0))
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .background(
                            if (index % 2 == 1) {
                                FolioColors.Surface2.copy(alpha = 0.45f)
                            } else {
                                Color.Transparent
                            },
                        )
                        .padding(horizontal = 8.dp, vertical = if (reserveFenceSpace) 0.dp else 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "${index + 1}",
                    color = FolioColors.Outline,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 11.sp,
                    lineHeight = 20.sp,
                    textAlign = TextAlign.End,
                    modifier = Modifier.width(28.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text(
                    text =
                        if (start + lineText.length <= annotated.length) {
                            annotated.subSequence(start, start + lineText.length)
                        } else {
                            AnnotatedString(lineText)
                        },
                    color = FolioColors.CodeText,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                    lineHeight = 20.sp,
                    modifier = Modifier.weight(1f),
                )
            }
            start += line.length + if (index < lineCount - 1) 1 else 0
        }
        if (reserveFenceSpace) Spacer(Modifier.height(32.dp))
    }
}
