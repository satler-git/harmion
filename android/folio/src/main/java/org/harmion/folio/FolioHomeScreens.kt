package org.harmion.folio

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Home
import androidx.compose.material.icons.outlined.List
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material.icons.outlined.Today
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.key
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.key
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun HomeScreen(
    navigation: @Composable () -> Unit,
    state: FolioViewModel.State,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onDaily: () -> Unit,
    onAllPages: () -> Unit,
    onCreate: () -> Unit,
) {
    val visiblePages = state.pages.filter { it.isNormalPage }
    val zone = state.resolvedSettings.resolveTimezone()
    val recent =
        state.recentIds
            .mapNotNull(state.index::page)
            .filter { it.isNormalPage }
            .ifEmpty { visiblePages.take(10) }
            .take(10)
    Box(Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Column(modifier = Modifier.fillMaxSize()) {
            TopBar(
                title = stringResource(R.string.label_home),
                status = state.status,
                onRetry = onRetry,
            )
            ConnectionLines(state, onRetry)
            DailyCard(onClick = onDaily, today = dailyToday(state.resolvedSettings))
            if (visiblePages.isEmpty()) {
                EmptyCreate(
                    ready = state.status == FolioViewModel.Status.Ready,
                    onCreate = onCreate,
                    modifier = Modifier.weight(1f),
                )
            } else {
                LazyColumn(
                    modifier = Modifier.weight(1f),
                    contentPadding = PaddingValues(bottom = 72.dp),
                ) {
                    item {
                        HomeSectionHeader(
                            title = stringResource(R.string.label_recent),
                            action = stringResource(R.string.label_all).takeIf {
                                visiblePages.size > recent.size
                            },
                            onAction = onAllPages,
                        )
                    }
                    items(recent, key = { it.id }) { page -> PageRow(page, onOpen, zone = zone) }
                }
            }
        }
        Box(Modifier.align(Alignment.BottomCenter)) { navigation() }
    }
}

@Composable
internal fun HomeSectionHeader(
    title: String,
    action: String?,
    onAction: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 26.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = FolioColors.OnSurfaceVariant,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = 0.8.sp,
            modifier = Modifier.semantics { heading() },
        )
        Spacer(Modifier.weight(1f))
        if (action != null) {
            Text(
                text = action,
                color = FolioColors.Primary,
                fontSize = 12.sp,
                modifier =
                    Modifier
                        .clickable(role = Role.Button, onClick = onAction)
                        .padding(horizontal = 12.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
internal fun AllPagesScreen(
    state: FolioViewModel.State,
    onOpen: (String) -> Unit,
    onRetry: () -> Unit,
    onSearch: () -> Unit,
    onBack: () -> Unit,
    onCreate: () -> Unit,
    onMenu: () -> Unit,
) {
    var sort by rememberSaveable { mutableStateOf(AllPagesSort.Updated) }
    val pages =
        remember(state.pages, state.index, sort) {
            orderedPages(state.pages, sort, state.index)
        }
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                BackButton(onBack)
                Text(
                    text = stringResource(R.string.action_all_pages),
                    color = FolioColors.OnSurface,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                SearchButton(onSearch)
                MenuButton(onClick = onMenu)
            }
            SortSelector(sort) { sort = it }
            ConnectionLines(state, onRetry)
            if (pages.isEmpty() && state.pages.none { it.isNormalPage }) {
                EmptyCreate(
                    ready = state.status == FolioViewModel.Status.Ready,
                    onCreate = onCreate,
                    modifier = Modifier.weight(1f),
                )
            } else if (pages.isEmpty()) {
                Box(
                    modifier = Modifier.fillMaxWidth().weight(1f),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = stringResource(R.string.label_no_orphans),
                        color = FolioColors.Outline,
                        fontSize = 13.sp,
                    )
                }
            } else {
                PageLazyList(
                    pages = pages,
                    sort = sort,
                    index = state.index,
                    onOpen = onOpen,
                    zone = state.resolvedSettings.resolveTimezone(),
                    modifier = Modifier.weight(1f),
                )
            }
    }
}

@Composable
internal fun SortSelector(sort: AllPagesSort, onSort: (AllPagesSort) -> Unit) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 4.dp)
                .background(FolioColors.Surface2, RoundedCornerShape(999.dp))
                .padding(4.dp),
    ) {
        for (option in AllPagesSort.entries) {
            val selected = option == sort
            Box(
                modifier =
                    Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(999.dp))
                        .background(if (selected) FolioColors.PrimaryContainer else Color.Transparent)
                        .selectable(
                            selected = selected,
                            role = Role.RadioButton,
                        ) { onSort(option) }
                        .padding(vertical = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(option.label),
                    color = if (selected) FolioColors.OnPrimaryContainer else FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
internal fun SyncScreen(
    status: FolioViewModel.Status,
    cached: Boolean,
    onBack: () -> Unit,
    onRetry: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Text(
                text = stringResource(R.string.action_sync),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Column(
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                StatusDot(status)
                Spacer(Modifier.width(10.dp))
                Text(statusText(status, cached), color = FolioColors.OnSurface, fontSize = 15.sp)
            }
            if (status == FolioViewModel.Status.Denied || status == FolioViewModel.Status.Failed) {
                TextButton(onClick = onRetry) {
                    Text(stringResource(R.string.action_retry))
                }
            }
        }
    }
}

@Composable
internal fun TopBar(
    title: String,
    status: FolioViewModel.Status,
    onRetry: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 16.dp, top = 16.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.headlineLarge,
            color = FolioColors.OnSurface,
        )
        Spacer(Modifier.weight(1f))
        StatusDot(status, onRetry = onRetry)
    }
}

@Composable
internal fun ConnectionLines(state: FolioViewModel.State, onRetry: () -> Unit) {
    when (state.status) {
        FolioViewModel.Status.Denied ->
            StatusLine(stringResource(R.string.state_denied), stringResource(R.string.action_retry), onRetry)
        else -> Unit
    }
    if (state.externalChange) {
        StatusLine(stringResource(R.string.state_conflict_open_blocked))
    }
    if (state.deletedRemotely) {
        StatusLine(stringResource(R.string.state_deleted_remotely))
    }
}

@Composable
internal fun EmptyCreate(
    ready: Boolean,
    onCreate: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(modifier = modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        if (ready) {
            Button(
                onClick = onCreate,
                colors = ButtonDefaults.buttonColors(
                    containerColor = FolioColors.PrimaryContainer,
                    contentColor = FolioColors.OnPrimaryContainer,
                ),
            ) {
                Text(stringResource(R.string.action_new_page), fontSize = 15.sp)
            }
        }
    }
}

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun GlobalMenuSheet(
    onDismiss: () -> Unit,
    onHome: () -> Unit,
    onDaily: () -> Unit,
    onAllPages: () -> Unit,
    onTemplates: () -> Unit,
    onSync: () -> Unit,
    onSettings: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState, containerColor = FolioColors.Surface1) {
        TransparentSheetBars()
        Column(Modifier.fillMaxWidth().padding(vertical = 12.dp)) {
            MenuSheetRow(stringResource(R.string.label_home), Icons.Outlined.Home) { onDismiss(); onHome() }
            MenuSheetRow(stringResource(R.string.daily_today), Icons.Outlined.Today) { onDismiss(); onDaily() }
            MenuSheetRow(stringResource(R.string.action_all_pages), Icons.Outlined.List) { onDismiss(); onAllPages() }
            MenuSheetRow(stringResource(R.string.action_templates), Icons.Outlined.Description) {
                onDismiss()
                onTemplates()
            }
            MenuSheetRow(stringResource(R.string.action_sync), Icons.Outlined.Sync) { onDismiss(); onSync() }
            MenuSheetRow(stringResource(R.string.action_settings), Icons.Outlined.Settings) { onDismiss(); onSettings() }
        }
    }
}

@Composable
internal fun MenuSheetRow(
    label: String,
    icon: ImageVector,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .padding(horizontal = 24.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val tint = if (enabled) FolioColors.OnSurfaceVariant else FolioColors.Outline
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
        Text(
            text = label,
            color = if (enabled) FolioColors.OnSurface else FolioColors.Outline,
            fontSize = 15.sp,
            modifier = Modifier.padding(start = 16.dp),
        )
    }
}


internal enum class AllPagesSort(@StringRes val label: Int) {
    Updated(R.string.action_sort_updated),
    Links(R.string.action_sort_links),
    Orphans(R.string.action_sort_orphans),
}

/**
 * Orders the normal pages for the All Pages screen. Link and orphan sorting
 * read only the counts precomputed with the index; no UniFFI call runs during
 * composition or inside a comparator (H-5).
 */
internal fun orderedPages(
    pages: List<Page>,
    sort: AllPagesSort,
    index: LinkIndex,
): List<Page> {
    val visible = pages.filter { it.isNormalPage }
    return when (sort) {
        AllPagesSort.Updated -> visible
        AllPagesSort.Links ->
            visible.sortedWith(
                compareByDescending<Page> { index.linkTotal(it.id) }
                    .thenByDescending { it.updatedAt }
                    .thenBy { it.id },
            )
        AllPagesSort.Orphans ->
            visible
                .filter { index.backlinkCount(it.id) == 0 }
                .sortedWith(compareBy<Page> { it.updatedAt }.thenBy { it.id })
    }
}
