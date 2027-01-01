package org.harmion.folio

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material3.Button
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import com.mikepenz.aboutlibraries.ui.compose.android.produceLibraries
import com.mikepenz.aboutlibraries.ui.compose.m3.LibrariesContainer
import com.mikepenz.aboutlibraries.ui.compose.variant.LibraryDetailMode
import org.harmion.sdk.parseDayStart
import org.harmion.sdk.validateTimezone
import java.time.format.DateTimeFormatter

@Composable
internal fun AboutScreen(
    onBack: () -> Unit,
    onLicenses: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.settings_about),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            AboutCard(stringResource(R.string.label_version)) {
                AboutInfo(stringResource(R.string.label_app), BuildConfig.VERSION_NAME, emphasis = true)
                AboutInfo(
                    stringResource(R.string.label_build),
                    stringResource(
                        if (BuildConfig.OFFICIAL_RELEASE) R.string.build_official else R.string.build_dev,
                    ),
                )
                AboutInfo(stringResource(R.string.label_build_type), BuildConfig.BUILD_TYPE)
                AboutInfo(stringResource(R.string.label_build_time), aboutBuildTime(BuildConfig.BUILD_TIME))
                AboutInfo(stringResource(R.string.label_package), BuildConfig.APPLICATION_ID)
            }
            AboutCard(stringResource(R.string.label_revision)) {
                AboutInfo(
                    stringResource(R.string.label_commit),
                    BuildConfig.GIT_REVISION.ifBlank { "—" } +
                        if (BuildConfig.GIT_DIRTY) " (変更あり)" else "",
                    emphasis = true,
                )
                AboutInfo(
                    stringResource(R.string.label_branch),
                    BuildConfig.GIT_BRANCH.ifBlank { "—" },
                )
            }
            Row(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(FolioColors.Surface1)
                        .clickable(role = Role.Button, onClick = onLicenses)
                        .padding(horizontal = 16.dp, vertical = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.label_licenses),
                    color = FolioColors.OnSurface,
                    fontSize = 14.sp,
                )
            }
        }
    }
}

@Composable
internal fun AboutCard(
    title: String,
    content: @Composable androidx.compose.foundation.layout.ColumnScope.() -> Unit,
) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(14.dp))
                .background(FolioColors.Surface1)
                .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = title,
            color = FolioColors.Outline,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
        )
        content()
    }
}

@Composable
internal fun AboutInfo(
    label: String,
    value: String,
    emphasis: Boolean = false,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Text(
            text = label,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 12.sp,
            modifier = Modifier.width(88.dp),
        )
        Text(
            text = value,
            color = FolioColors.OnSurface,
            fontSize = 13.sp,
            textAlign = TextAlign.End,
            fontWeight = if (emphasis) FontWeight.SemiBold else FontWeight.Normal,
            modifier = Modifier.weight(1f),
        )
    }
}

internal fun aboutBuildTime(raw: String): String =
    runCatching {
        java.time.OffsetDateTime
            .parse(raw)
            .format(DateTimeFormatter.ofPattern("yyyy/M/d HH:mm"))
    }.getOrDefault(raw)

@Composable
internal fun LicenseScreen(onBack: () -> Unit) {
    val libraries by produceLibraries(R.raw.aboutlibraries)
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.label_licenses),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        LibrariesContainer(
            libraries = libraries,
            modifier = Modifier.weight(1f).fillMaxWidth(),
            detailMode = LibraryDetailMode.Dialog,
            licenseDialogConfirmText = stringResource(R.string.action_close),
        )
    }
}

@Composable
internal fun SettingsScreen(
    state: FolioViewModel.State,
    onBack: () -> Unit,
    onSelectDaily: (String?) -> Unit,
    onSetTimezone: (String?) -> Unit,
    onSetDayStart: (String?) -> Unit,
    onListContinuation: (Boolean) -> Unit,
    onSelectTextSize: (BodyTextSize) -> Unit,
    onLinkTrace: (Boolean) -> Unit,
    onAbout: () -> Unit,
    onSync: () -> Unit,
) {
    var picker by remember { mutableStateOf(false) }
    var textSizePicker by remember { mutableStateOf(false) }
    val settings = state.resolvedSettings
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.action_settings),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp),
        ) {
            SettingsSectionLabel(R.string.settings_daily)
            Box {
                SettingsRow(
                    title = stringResource(R.string.settings_daily_template),
                    value =
                        settings.folioDailyTemplate?.let { state.index.page(it)?.title }
                            ?: stringResource(R.string.action_none),
                ) { picker = true }
                DropdownMenu(
                    expanded = picker,
                    onDismissRequest = { picker = false },
                    modifier = Modifier.width(240.dp),
                ) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.action_none)) },
                        onClick = {
                            onSelectDaily(null)
                            picker = false
                        },
                    )
                    for (template in state.pages.filter { it.isTemplate }) {
                        val preview =
                            template.body
                                .lineSequence()
                                .filter { it.isNotBlank() }
                                .take(2)
                                .joinToString(" ")
                        DropdownMenuItem(
                            text = {
                                Column {
                                    Text(
                                        text = template.title.ifEmpty { stringResource(R.string.untitled) },
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    if (preview.isNotEmpty()) {
                                        Text(
                                            text = preview,
                                            color = FolioColors.Outline,
                                            fontSize = 11.sp,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            },
                            onClick = {
                                onSelectDaily(template.id)
                                picker = false
                            },
                        )
                    }
                }
            }
            SettingsSectionLabel(R.string.settings_section_time)
            SettingsValueRow(
                title = stringResource(R.string.settings_timezone),
                value = settings.timezone ?: stringResource(R.string.settings_timezone_default),
                initial = settings.timezone.orEmpty(),
                error = stringResource(R.string.settings_timezone_invalid),
                validate = ::validateTimezone,
                onSave = onSetTimezone,
            )
            SettingsValueRow(
                title = stringResource(R.string.settings_day_start),
                value =
                    settings.dayStart?.format()
                        ?: stringResource(R.string.settings_day_start_default),
                initial = settings.dayStart?.format().orEmpty(),
                error = stringResource(R.string.settings_day_start_invalid),
                validate = { parseDayStart(it) != null },
                onSave = onSetDayStart,
            )
            SettingsSectionLabel(R.string.settings_section_display)
            Box {
                SettingsRow(
                    title = stringResource(R.string.settings_text_size),
                    value = stringResource(textSizeLabel(state.textSize)),
                ) { textSizePicker = true }
                DropdownMenu(
                    expanded = textSizePicker,
                    onDismissRequest = { textSizePicker = false },
                    modifier = Modifier.width(200.dp),
                ) {
                    for (size in BodyTextSize.entries) {
                        DropdownMenuItem(
                            text = {
                                Text(
                                    text = stringResource(textSizeLabel(size)),
                                    color = if (size == state.textSize) FolioColors.Primary else FolioColors.OnSurface,
                                )
                            },
                            onClick = {
                                onSelectTextSize(size)
                                textSizePicker = false
                            },
                        )
                    }
                }
            }
            SettingsSectionLabel(R.string.settings_section_editing)
            SettingsToggle(
                title = stringResource(R.string.settings_list_continuation),
                checked = state.listContinuation,
                onCheckedChange = onListContinuation,
            )
            if (BuildConfig.DEBUG) {
                SettingsToggle(
                    title = stringResource(R.string.settings_link_trace),
                    checked = state.linkTrace,
                    onCheckedChange = onLinkTrace,
                )
            }
            SettingsSectionLabel(R.string.settings_section_sync)
            SettingsRow(
                title = stringResource(R.string.settings_node_status),
                value = statusText(state.status, state.cached),
            ) { onSync() }
            SettingsSectionLabel(R.string.settings_section_about)
            SettingsRow(title = stringResource(R.string.settings_about)) { onAbout() }
            Spacer(Modifier.height(24.dp))
        }
    }}

@Composable
private fun SettingsValueRow(
    title: String,
    value: String,
    initial: String,
    error: String,
    validate: (String) -> Boolean,
    onSave: (String?) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    SettingsRow(title = title, value = value) { open = true }
    if (open) {
        var text by remember { mutableStateOf(initial) }
        val trimmed = text.trim()
        val valid = trimmed.isEmpty() || validate(trimmed)
        AlertDialog(
            onDismissRequest = { open = false },
            title = { Text(title) },
            text = {
                Column {
                    OutlinedTextField(
                        value = text,
                        onValueChange = { text = it },
                        singleLine = true,
                        isError = !valid,
                        textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp),
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                    )
                    if (!valid) {
                        Text(
                            text = error,
                            color = MaterialTheme.colorScheme.error,
                            fontSize = 12.sp,
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        onSave(trimmed.takeIf { it.isNotEmpty() })
                        open = false
                    },
                    enabled = valid,
                ) { Text(stringResource(R.string.action_save)) }
            },
            dismissButton = {
                TextButton(onClick = { open = false }) {
                    Text(stringResource(R.string.action_cancel))
                }
            },
        )
    }
}

@Composable
internal fun SettingsSectionLabel(@StringRes label: Int) {
    Text(
        text = stringResource(label),
        color = FolioColors.Outline,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier = Modifier
            .semantics { heading() }
            .padding(top = 22.dp, bottom = 4.dp),
    )
}

@Composable
internal fun SettingsRow(
    title: String,
    value: String? = null,
    onClick: () -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button, onClick = onClick)
                .padding(vertical = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurface,
            fontSize = 15.sp,
            modifier = Modifier.weight(1f),
        )
        if (value != null) {
            Text(
                text = value,
                color = FolioColors.OnSurfaceVariant,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 12.dp),
            )
        }
        Icon(
            Icons.Outlined.ChevronRight,
            contentDescription = null,
            tint = FolioColors.Outline,
            modifier = Modifier.padding(start = 6.dp).size(18.dp),
        )
    }
    HorizontalDivider(color = FolioColors.Hairline)
}

@Composable
internal fun SettingsToggle(
    title: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .toggleable(
                    value = checked,
                    role = Role.Switch,
                    onValueChange = onCheckedChange,
                )
                .padding(vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurface,
            fontSize = 15.sp,
            modifier = Modifier.weight(1f),
        )
        Switch(checked = checked, onCheckedChange = null)
    }
    HorizontalDivider(color = FolioColors.Hairline)
}

@StringRes
internal fun textSizeLabel(size: BodyTextSize): Int =
    when (size) {
        BodyTextSize.Small -> R.string.text_size_small
        BodyTextSize.Medium -> R.string.text_size_medium
        BodyTextSize.Large -> R.string.text_size_large
    }
