package org.harmion.folio

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

enum class AmbiguousOpenMode { Once, Always }

/** One occurrence of a link in the open page's body that "Always" can rewrite. */
internal data class EditorLinkSource(
    val segment: Int,
    val start: Int,
    val end: Int,
)

internal data class AmbiguousLinkRequest(
    val title: String,
    val candidates: List<Page>,
    val source: EditorLinkSource?,
)

/** The title part of an authored link target, before a fragment or label. */
internal fun authoredLinkTitle(target: String): String =
    target.trim().substringBefore('|').substringBefore('#').trim()

/**
 * Replaces the target inside one `[[...]]` (or `![[...]]`) occurrence with the
 * canonical Content ID, keeping a `#fragment` and the authored label. Without
 * an authored label the chosen page's title becomes the label so the id is not
 * what the reader sees.
 */
internal fun canonicalIdLink(raw: String, id: String, fallbackLabel: String): String {
    val embed = raw.startsWith("![[")
    val open = if (embed) "![[" else "[["
    if (!raw.startsWith(open) || !raw.endsWith("]]")) return raw
    val inner = raw.substring(open.length, raw.length - 2)
    val pipe = inner.indexOf('|')
    val targetPart = (if (pipe >= 0) inner.substring(0, pipe) else inner).trim()
    val labelPart = if (pipe >= 0) inner.substring(pipe + 1).trim() else null
    val hash = targetPart.indexOf('#')
    val fragment = if (hash >= 0) targetPart.substring(hash) else ""
    val label = labelPart?.takeIf { it.isNotEmpty() } ?: fallbackLabel.trim()
    val suffix = if (label.isNotEmpty()) "|$label" else ""
    return "$open" + "id:$id$fragment$suffix]]"
}

/** Rewrites [source] in [text] to the chosen page's id link, or null when unchanged. */
internal fun normalizeAmbiguousLink(text: String, source: EditorLinkSource, page: Page): String? {
    if (source.start !in 0..text.length || source.end !in source.start..text.length) return null
    val raw = text.substring(source.start, source.end)
    if (!raw.contains("[[")) return null
    val replacement = canonicalIdLink(raw, page.id, page.title)
    if (replacement == raw) return null
    return text.replaceRange(source.start, source.end, replacement)
}

/**
 * Bottom sheet for a title link that matches more than one page. The header
 * says the link is ambiguous and names the title; every row shows a longer
 * body preview (the title is the same in every row, so it is not repeated),
 * and choosing a row opens it once or rewrites the link to the chosen page's
 * id ("Always") when [request] came from an editable occurrence.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AmbiguousLinkSheet(
    request: AmbiguousLinkRequest,
    onDismiss: () -> Unit,
    onChoose: (Page, AmbiguousOpenMode) -> Unit,
) {
    var mode by remember(request) { mutableStateOf(AmbiguousOpenMode.Once) }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = FolioColors.Surface1,
    ) {
        TransparentSheetBars()
        Column(Modifier.fillMaxWidth().padding(bottom = 20.dp)) {
            Column(
                modifier =
                    Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 8.dp),
            ) {
                Text(
                    text = stringResource(R.string.ambiguous_link_heading),
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                    lineHeight = 17.sp,
                )
                Text(
                    text = request.title.ifEmpty { stringResource(R.string.untitled) },
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    lineHeight = 22.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (request.source != null) {
                Row(
                    modifier =
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 20.dp, vertical = 4.dp)
                            .background(FolioColors.Surface2, RoundedCornerShape(999.dp))
                            .padding(4.dp),
                ) {
                    for (option in AmbiguousOpenMode.entries) {
                        val selected = option == mode
                        Box(
                            modifier =
                                Modifier
                                    .weight(1f)
                                    .clip(RoundedCornerShape(999.dp))
                                    .background(if (selected) FolioColors.PrimaryContainer else Color.Transparent)
                                    .selectable(
                                        selected = selected,
                                        role = Role.RadioButton,
                                    ) { mode = option }
                                    .padding(vertical = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text =
                                    stringResource(
                                        if (option == AmbiguousOpenMode.Once) {
                                            R.string.ambiguous_open_once
                                        } else {
                                            R.string.ambiguous_open_always
                                        },
                                    ),
                                color =
                                    if (selected) {
                                        FolioColors.OnPrimaryContainer
                                    } else {
                                        FolioColors.OnSurfaceVariant
                                    },
                                fontSize = 13.sp,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                            )
                        }
                    }
                }
            }
            LazyColumn(
                modifier = Modifier.fillMaxWidth().heightIn(max = 520.dp).padding(top = 6.dp),
            ) {
                items(request.candidates, key = { it.id }) { page ->
                    val preview = remember(page.body) { page.bodyExcerpt(maxChars = 360) }
                    val blank = preview.isNullOrBlank()
                    Text(
                        text = if (blank) stringResource(R.string.label_empty_page) else preview!!,
                        color = FolioColors.OnSurfaceVariant,
                        fontSize = 13.sp,
                        lineHeight = 19.sp,
                        maxLines = 4,
                        overflow = TextOverflow.Ellipsis,
                        modifier =
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clickable(role = Role.Button) { onChoose(page, mode) }
                                .padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                    HorizontalDivider(
                        color = FolioColors.Hairline,
                        modifier = Modifier.padding(horizontal = 20.dp),
                    )
                }
            }
        }
    }
}
