package org.harmion.folio
import org.harmion.folio.core.dailyDate as coreDailyDate

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

internal const val INLINE_RELATED = 40
internal const val INLINE_BACKLINKS = 20
internal const val INLINE_OUTGOING = 20

/** A link written in the body, resolved to a page when the title or id is known. */
internal data class OutgoingLink(
    val target: String,
    val label: String,
    val page: Page?,
) {
    val creatable: Boolean get() = page == null && !target.trim().startsWith("id:")
}

private val ISO_DATE = Regex("""\d{4}-\d{2}-\d{2}""")
private val DAY_FORMAT = DateTimeFormatter.ofPattern("M月d日", Locale.JAPANESE)
private val SHORT_FORMAT = DateTimeFormatter.ofPattern("M/d", Locale.JAPANESE)
private val MONTH_FORMAT = DateTimeFormatter.ofPattern("yyyy年M月", Locale.JAPANESE)

/**
 * The date a daily page stands for. Daily pages carry `wiki.date`; a date-titled
 * page that a daily template created also counts even if the attribute was lost.
 * A page without either is an ordinary page, even when its title looks like a date.
 */
internal fun dailyDate(page: Page): LocalDate? {
    fun attribute(key: String): String? =
        page.attributes
            .firstOrNull { it.namespace == "wiki" && it.key == key }
            ?.value
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
    return coreDailyDate(
        date = attribute("date"),
        period = attribute("period"),
        template = attribute("template"),
        title = page.title,
    )?.let { runCatching { LocalDate.parse(it) }.getOrNull() }
}

/** Outgoing links in source order, deduplicated by target (resolved id or raw name). */
internal fun outgoingLinks(index: LinkIndex, page: Page): List<OutgoingLink> {
    val seen = HashSet<String>()
    val links = ArrayList<OutgoingLink>()
    for (link in index.linksOf(page.id)) {
        val resolved = index.resolve(link.target)?.let(index::page)
        val key = resolved?.id ?: "raw:" + displayTarget(link.target)
        if (!seen.add(key)) continue
        val label =
            resolved?.title?.takeIf { it.isNotBlank() }
                ?: displayTarget(link.target)
        links += OutgoingLink(link.target, label, resolved)
    }
    return links
}

private fun displayTarget(target: String): String {
    var value = target.trim().substringBefore('|').trim()
    if (value.startsWith("id:")) value = value.removePrefix("id:")
    return value.substringBefore('#').trim()
}

internal fun dayLabel(micros: Long): String =
    if (micros <= 0) "" else DAY_FORMAT.format(zoned(micros))

internal fun shortDateLabel(micros: Long): String =
    if (micros <= 0) "" else SHORT_FORMAT.format(zoned(micros))

internal fun monthLabel(micros: Long): String =
    if (micros <= 0) "" else MONTH_FORMAT.format(zoned(micros))

private fun zoned(micros: Long) = Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault())

@Composable
internal fun PageHeader(
    page: Page,
    relatedCount: Int,
    backlinkCount: Int,
    onTitleClick: (() -> Unit)? = null,
) {
    Text(
        text = page.title.ifEmpty { stringResource(R.string.untitled) },
        color = FolioColors.OnSurface,
        fontSize = 26.sp,
        lineHeight = 33.sp,
        fontWeight = FontWeight.Bold,
        modifier =
            Modifier
                .padding(top = 2.dp)
                .then(
                    if (onTitleClick != null) {
                        Modifier.clickable(
                            role = Role.Button,
                            onClickLabel = stringResource(R.string.action_rename_title),
                            onClick = onTitleClick,
                        )
                    } else {
                        Modifier
                    },
                ),
    )
    PageMetaLine(page, relatedCount, backlinkCount)
}

@Composable
private fun PageMetaLine(
    page: Page,
    relatedCount: Int,
    backlinkCount: Int,
) {
    val date = dailyDate(page)
    val parts =
        buildList {
            if (date != null) {
                add(stringResource(R.string.label_daily))
            } else if (page.updatedAt > 0) {
                add(dayLabel(page.updatedAt))
            }
            if (page.isTemplate) add(stringResource(R.string.label_template))
            if (relatedCount > 0) add(stringResource(R.string.count_related, relatedCount))
            if (backlinkCount > 0) add(stringResource(R.string.count_backlinks, backlinkCount))
        }
    if (parts.isEmpty()) return
    Text(
        text = parts.joinToString(" · "),
        color = FolioColors.Outline,
        fontSize = 12.sp,
        modifier = Modifier.padding(top = 3.dp, bottom = 2.dp),
    )
}

@Composable
internal fun LinkSectionHeader(
    title: String,
    count: Int,
    showAll: Boolean,
    onAll: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(top = 26.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.4.sp,
            modifier = Modifier.semantics { heading() },
        )
        Spacer(Modifier.width(8.dp))
        Text(text = count.toString(), color = FolioColors.Outline, fontSize = 11.sp)
        Spacer(Modifier.weight(1f))
        if (showAll) {
            Text(
                text = stringResource(R.string.label_all),
                color = FolioColors.Primary,
                fontSize = 12.sp,
                modifier =
                    Modifier
                        .clickable(role = Role.Button, onClick = onAll)
                        .padding(horizontal = 8.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
internal fun PageLinkRow(
    title: String,
    detail: String? = null,
    tag: String? = null,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                color = if (enabled) FolioColors.OnSurface else FolioColors.Outline,
                fontSize = 14.5.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!detail.isNullOrBlank()) {
                Text(
                    text = detail,
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 11.5.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (tag != null) {
            Text(
                text = tag,
                color = FolioColors.Outline,
                fontSize = 10.sp,
                modifier =
                    Modifier
                        .padding(start = 8.dp)
                        .background(FolioColors.Surface2, RoundedCornerShape(4.dp))
                        .padding(horizontal = 5.dp, vertical = 2.dp),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun OutgoingChips(
    links: List<OutgoingLink>,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
) {
    FlowRow(
        modifier = Modifier.fillMaxWidth().padding(top = 6.dp, bottom = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (link in links) {
            val page = link.page
            val label =
                when {
                    page != null && page.title.isNotBlank() -> page.title
                    link.target.trim().startsWith("id:") -> stringResource(R.string.embed_unresolved)
                    else -> link.label
                }
            val shape = RoundedCornerShape(999.dp)
            Row(
                modifier =
                    Modifier
                        .background(
                            if (page != null) FolioColors.Surface2 else Color.Transparent,
                            shape,
                        )
                        .then(
                            if (page == null) {
                                Modifier.border(1.dp, FolioColors.OutlineVariant, shape)
                            } else {
                                Modifier
                            },
                        )
                        .clickable(
                            enabled = page != null || link.creatable,
                            role = Role.Button,
                        ) {
                            if (page != null) onOpen(page.id) else onCreate(link.label)
                        }
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = label,
                    color = if (page != null) FolioColors.OnSurface else FolioColors.Outline,
                    fontSize = 13.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

internal enum class LinksTab(@StringRes val label: Int) {
    Related(R.string.section_related),
    Backlinks(R.string.section_backlinks),
    Outgoing(R.string.label_links_outgoing),
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LinksSheet(
    pageTitle: String,
    related: List<Related>,
    backlinks: List<Page>,
    outgoing: List<OutgoingLink>,
    index: LinkIndex,
    initialTab: LinksTab,
    onDismiss: () -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
) {
    var tab by remember(initialTab) { mutableStateOf(initialTab) }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = FolioColors.Surface1,
        contentColor = FolioColors.OnSurface,
        dragHandle = { androidx.compose.material3.BottomSheetDefaults.DragHandle() },
    ) {
        Column(modifier = Modifier.fillMaxWidth().fillMaxHeight(0.88f)) {
            Text(
                text = pageTitle.ifEmpty { stringResource(R.string.untitled) },
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 6.dp),
            )
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 4.dp)
                        .background(FolioColors.Surface2, RoundedCornerShape(999.dp))
                        .padding(4.dp),
            ) {
                for (candidate in LinksTab.entries) {
                    val selected = candidate == tab
                    Row(
                        modifier =
                            Modifier
                                .weight(1f)
                                .background(
                                    if (selected) FolioColors.Surface1 else Color.Transparent,
                                    RoundedCornerShape(999.dp),
                                )
                                .selectable(
                                    selected = selected,
                                    role = Role.Tab,
                                ) { tab = candidate }
                                .padding(vertical = 8.dp),
                        horizontalArrangement = Arrangement.Center,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = stringResource(candidate.label),
                            color = if (selected) FolioColors.OnSurface else FolioColors.OnSurfaceVariant,
                            fontSize = 12.sp,
                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                        )
                        Spacer(Modifier.width(5.dp))
                        Text(
                            text =
                                when (candidate) {
                                    LinksTab.Related -> related.size
                                    LinksTab.Backlinks -> backlinks.size
                                    LinksTab.Outgoing -> outgoing.size
                                }.toString(),
                            color = FolioColors.Outline,
                            fontSize = 10.5.sp,
                        )
                    }
                }
            }
            HorizontalDivider(
                color = FolioColors.Hairline,
                modifier = Modifier.padding(top = 10.dp),
            )
            LazyColumn(
                modifier = Modifier.fillMaxWidth().weight(1f),
                contentPadding = PaddingValues(start = 20.dp, end = 20.dp, bottom = 28.dp),
            ) {
                when (tab) {
                    LinksTab.Related -> {
                        items(related, key = { "r-" + it.page }) { entry ->
                            val target = index.page(entry.page)
                            if (target != null) {
                                val via = index.page(entry.via)
                                PageLinkRow(
                                    title = target.title.ifEmpty { stringResource(R.string.untitled) },
                                    detail =
                                        via?.let {
                                            stringResource(
                                                R.string.related_via,
                                                it.title.ifEmpty { stringResource(R.string.untitled) },
                                            )
                                        },
                                    onClick = {
                                        onDismiss()
                                        onOpen(target.id)
                                    },
                                )
                            }
                        }
                        if (related.isEmpty()) {
                            item { EmptyLinks() }
                        }
                    }
                    LinksTab.Backlinks -> {
                        items(backlinks, key = { "b-" + it.id }) { source ->
                            PageLinkRow(
                                title = source.title.ifEmpty { stringResource(R.string.untitled) },
                                detail = shortDateLabel(source.updatedAt).ifEmpty { null },
                                onClick = {
                                    onDismiss()
                                    onOpen(source.id)
                                },
                            )
                        }
                        if (backlinks.isEmpty()) {
                            item { EmptyLinks() }
                        }
                    }
                    LinksTab.Outgoing -> {
                        items(outgoing, key = { "o-" + it.label + it.target }) { link ->
                            val target = link.page
                            PageLinkRow(
                                title =
                                    when {
                                        target != null && target.title.isNotBlank() -> target.title
                                        link.target.trim().startsWith("id:") ->
                                            stringResource(R.string.embed_unresolved)
                                        else -> link.label
                                    },
                                detail = target?.let { shortDateLabel(it.updatedAt).ifEmpty { null } },
                                tag =
                                    if (target == null && link.creatable) {
                                        stringResource(R.string.embed_uncreated)
                                    } else {
                                        null
                                    },
                                enabled = target != null || link.creatable,
                                onClick = {
                                    onDismiss()
                                    if (target != null) onOpen(target.id) else onCreate(link.label)
                                },
                            )
                        }
                        if (outgoing.isEmpty()) {
                            item { EmptyLinks() }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun EmptyLinks() {
    Text(
        text = stringResource(R.string.label_no_links),
        color = FolioColors.Outline,
        fontSize = 13.sp,
        modifier = Modifier.padding(vertical = 18.dp),
    )
}

@Composable
internal fun RenameDialog(
    current: String,
    existingTitles: List<String>,
    onRename: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var title by remember(current) { mutableStateOf(current) }
    val trimmed = title.trim()
    val duplicate =
        trimmed.isNotEmpty() && !titlesMatch(trimmed, current) &&
            existingTitles.any { titlesMatch(it, trimmed) }
    val focus = remember { FocusRequester() }
    val colors =
        OutlinedTextFieldDefaults.colors(
            focusedBorderColor = FolioColors.Primary,
            unfocusedBorderColor = FolioColors.Hairline,
            errorBorderColor = MaterialTheme.colorScheme.error,
            focusedTextColor = FolioColors.OnSurface,
            unfocusedTextColor = FolioColors.OnSurface,
            cursorColor = FolioColors.Primary,
        )
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(16.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).imePadding(),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = stringResource(R.string.action_rename_title),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                OutlinedTextField(
                    value = title,
                    onValueChange = { title = it },
                    label = { Text(stringResource(R.string.label_title), fontSize = 12.sp) },
                    singleLine = true,
                    isError = duplicate,
                    supportingText =
                        if (duplicate) {
                            {
                                Text(
                                    text = stringResource(R.string.error_title_taken),
                                    color = MaterialTheme.colorScheme.error,
                                    fontSize = 11.sp,
                                )
                            }
                        } else {
                            null
                        },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions =
                        KeyboardActions(
                            onDone = {
                                if (trimmed.isNotEmpty() && !duplicate && trimmed != current) {
                                    onRename(trimmed)
                                }
                            },
                        ),
                    textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                    colors = colors,
                    modifier =
                        Modifier
                            .fillMaxWidth()
                            .padding(top = 12.dp)
                            .focusRequester(focus),
                )
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) {
                        Text(stringResource(R.string.action_cancel))
                    }
                    TextButton(
                        onClick = { onRename(trimmed) },
                        enabled = trimmed.isNotEmpty() && !duplicate && trimmed != current,
                    ) {
                        Text(stringResource(R.string.action_save))
                    }
                }
            }
        }
    }
    LaunchedEffect(Unit) { focus.requestFocus() }
}

/**
 * Confirms deleting [title]. The node keeps no app-visible undo, so the dialog
 * says the page cannot be restored from here.
 */
@Composable
internal fun DeletePageDialog(
    title: String,
    onDelete: () -> Unit,
    onDismiss: () -> Unit,
) {
    Dialog(onDismissRequest = onDismiss) {
        Surface(
            color = FolioColors.Surface1,
            shape = RoundedCornerShape(16.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp),
        ) {
            Column(modifier = Modifier.padding(20.dp)) {
                Text(
                    text = stringResource(R.string.action_delete_page),
                    color = FolioColors.OnSurface,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = title,
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 14.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 10.dp),
                )
                Text(
                    text = stringResource(R.string.delete_page_warning),
                    color = MaterialTheme.colorScheme.error,
                    fontSize = 12.sp,
                    modifier = Modifier.padding(top = 6.dp),
                )
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                    horizontalArrangement = Arrangement.End,
                ) {
                    TextButton(onClick = onDismiss) {
                        Text(stringResource(R.string.action_cancel))
                    }
                    TextButton(onClick = onDelete) {
                        Text(
                            text = stringResource(R.string.action_delete),
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
        }
    }
}
