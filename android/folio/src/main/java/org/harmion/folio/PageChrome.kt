package org.harmion.folio
import org.harmion.folio.core.dailyDate as coreDailyDate

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import org.harmion.sdk.resolveTimezone
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

/** A link written in the body, resolved to a page when the title or id is known. */
internal data class OutgoingLink(
    val target: String,
    val label: String,
    val page: Page?,
    val ambiguous: Boolean = false,
) {
    val creatable: Boolean
        get() = page == null && !ambiguous && !target.trim().startsWith("id:")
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
        val ambiguous =
            resolved == null &&
                !link.target.trim().startsWith("id:") &&
                index.candidates(link.target).size > 1
        links += OutgoingLink(link.target, label, resolved, ambiguous)
    }
    return links
}

private fun displayTarget(target: String): String {
    var value = target.trim().substringBefore('|').trim()
    if (value.startsWith("id:")) value = value.removePrefix("id:")
    return value.substringBefore('#').trim()
}

internal fun dayLabel(micros: Long, zone: ZoneId = resolveTimezone(null)): String =
    if (micros <= 0) "" else DAY_FORMAT.format(zoned(micros, zone))

internal fun shortDateLabel(micros: Long, zone: ZoneId = resolveTimezone(null)): String =
    if (micros <= 0) "" else SHORT_FORMAT.format(zoned(micros, zone))

internal fun monthLabel(micros: Long, zone: ZoneId = resolveTimezone(null)): String =
    if (micros <= 0) "" else MONTH_FORMAT.format(zoned(micros, zone))

private fun zoned(micros: Long, zone: ZoneId) =
    Instant.ofEpochSecond(
        Math.floorDiv(micros, 1_000_000L),
        Math.floorMod(micros, 1_000_000L) * 1_000L,
    ).atZone(zone)

@Composable
internal fun PageHeader(
    page: Page,
    onTitleClick: (() -> Unit)? = null,
    titleEditor: (@Composable () -> Unit)? = null,
) {
    if (titleEditor != null) {
        titleEditor()
        return
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            text = page.title.ifEmpty { stringResource(R.string.untitled) },
            color = FolioColors.OnSurface,
            fontSize = 26.sp,
            lineHeight = 33.sp,
            fontWeight = FontWeight.Bold,
            modifier =
                Modifier
                    .weight(1f)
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
                    )
                    .padding(top = 2.dp),
        )
        if (page.isTemplate) {
            Text(
                text = stringResource(R.string.label_template),
                color = FolioColors.OnSurfaceVariant,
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

@Composable
internal fun InlineTitleEditor(
    current: String,
    onRename: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var title by remember(current) { mutableStateOf(current) }
    val trimmed = title.trim()
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val label = stringResource(R.string.label_title)
    val valid = trimmed.isNotEmpty()
    var wasFocused by remember { mutableStateOf(false) }
    fun commitTitle() {
        if (!valid) return
        if (trimmed == current) onDismiss() else onRename(trimmed)
    }
    BackHandler {
        if (valid) commitTitle() else onDismiss()
        keyboard?.hide()
    }
    BasicTextField(
        value = title,
        onValueChange = { title = it },
        singleLine = true,
        textStyle = TextStyle(
            color = FolioColors.OnSurface,
            fontSize = 26.sp,
            lineHeight = 33.sp,
            fontWeight = FontWeight.Bold,
        ),
        cursorBrush = SolidColor(FolioColors.Primary),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = {
            if (valid) {
                focusManager.clearFocus()
                keyboard?.hide()
            }
        }),
        modifier = Modifier.fillMaxWidth().padding(top = 2.dp).focusRequester(focus)
            .onFocusChanged {
                if (it.isFocused) {
                    wasFocused = true
                } else if (wasFocused) {
                    wasFocused = false
                    if (trimmed.isEmpty()) onDismiss() else commitTitle()
                }
            }
            .semantics { contentDescription = label },
    )
    LaunchedEffect(Unit) { focus.requestFocus() }
}

/** Asks for one confirmation before deleting the open page. */
@Composable
internal fun DeletePageDialog(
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
                Row(
                    modifier = Modifier.fillMaxWidth().padding(top = 16.dp),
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
