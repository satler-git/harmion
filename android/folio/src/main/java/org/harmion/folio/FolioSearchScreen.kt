package org.harmion.folio

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.key
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun SearchScreen(
    state: FolioViewModel.State,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
    onCreate: (String) -> Unit,
    onQueryChange: (String) -> Unit,
    onTabs: () -> Unit,
    onDaily: () -> Unit,
) {
    val query = state.searchQuery
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val visiblePages = remember(state.pages) { state.pages.filter { it.isNormalPage } }
    val zone = state.resolvedSettings.resolveTimezone()
    val results = state.searchResults
    val needsCreate = state.searchNeedsCreate && !state.searchLoading && !state.searchFailed
    val now = remember { System.currentTimeMillis() * 1000L }
    val today = dailyToday(state.resolvedSettings).toString()
    val daily = remember(visiblePages, today) {
        findDailyPage(visiblePages, today)
    }
    val suggestions =
        remember(visiblePages, state.recentIds, state.index, state.frecency, now, daily) {
            frecencyOrder(visiblePages, state.frecency, now, limit = 20)
                .filterNot { it.id == daily?.id }
                .ifEmpty {
                    state.recentIds
                        .mapNotNull(state.index::page)
                        .filterNot { !it.isNormalPage || it.id == daily?.id }
                        .take(20)
                }
        }
    val titleHits = remember(results) { results.filter { it.titleMatch } }
    val bodyHits = remember(results) { results.filterNot { it.titleMatch } }
    // The placeholder and the field must share a line height, or the caret
    // changes size and vertical position between the empty and typed states.
    val fieldStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp, lineHeight = 20.sp)
    Column(modifier = Modifier.fillMaxSize().background(FolioColors.Surface).safeDrawingPadding().imePadding()) {
        if (state.externalChange) {
            StatusLine(stringResource(R.string.state_conflict_open_blocked))
        }
        LazyColumn(
            modifier = Modifier.fillMaxWidth().weight(1f),
            contentPadding = PaddingValues(bottom = 24.dp),
        ) {
            if (query.isBlank()) {
                item {
                    if (daily != null) {
                        PageRow(daily, onOpen, zone = zone)
                    } else {
                        CreateNamedRow(today) { onDaily() }
                    }
                }
                items(suggestions, key = { it.id }) { page -> PageRow(page, onOpen, zone = zone) }
            } else {
                if (state.searchLoading) {
                    item { StatusLine(stringResource(R.string.search_loading)) }
                }
                if (state.searchFailed) {
                    item { StatusLine(stringResource(R.string.search_error)) }
                }
                if (titleHits.isNotEmpty()) {
                        item { SearchGroupHeader(R.string.search_group_pages) }
                        items(titleHits, key = { "t-" + it.page.id }) { hit ->
                            SearchRow(hit, query, onOpen)
                        }
                    }
                    if (bodyHits.isNotEmpty()) {
                        item { SearchGroupHeader(R.string.search_group_body) }
                        items(bodyHits, key = { "b-" + it.page.id }) { hit ->
                            SearchRow(hit, query, onOpen)
                        }
                    }
            }
        }
        if (query.isNotBlank() && !state.searchLoading && needsCreate) {
            CreateNamedRow(query.trim(), onCreate)
        }
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 12.dp, top = 6.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onBack)
            Surface(
                color = FolioColors.Surface2,
                shape = RoundedCornerShape(26.dp),
                modifier = Modifier.weight(1f),
            ) {
                Row(
                    modifier = Modifier.padding(start = 14.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        Icons.Outlined.Search,
                        contentDescription = null,
                        tint = FolioColors.Outline,
                        modifier = Modifier.size(18.dp),
                    )
                    BasicTextField(
                        value = query,
                        onValueChange = onQueryChange,
                        singleLine = true,
                        textStyle = fieldStyle,
                        cursorBrush = SolidColor(FolioColors.Primary),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        modifier =
                            Modifier
                                .weight(1f)
                                .focusRequester(focus)
                                .padding(horizontal = 10.dp, vertical = 15.dp),
                        decorationBox = { inner ->
                            Box {
                                if (query.isEmpty()) {
                                    Text(
                                        text = stringResource(R.string.search_hint),
                                        style = fieldStyle.copy(color = FolioColors.Outline),
                                    )
                                }
                                inner()
                            }
                        },
                    )
                    // Reserve the clear action's width even while it is hidden,
                    // so typing does not shrink the field and move the caret.
                    Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                        if (query.isNotEmpty()) {
                            IconAction(
                                icon = Icons.Outlined.Close,
                                label = stringResource(R.string.action_clear_search),
                                tint = FolioColors.Outline,
                                buttonSize = 48.dp,
                                iconSize = 18.dp,
                            ) { onQueryChange("") }
                        }
                    }
                }
            }
            if (state.activeTab != null) TabCountButton(state.tabs.size, onTabs)
        }
    }
}

@Composable
internal fun SearchGroupHeader(@StringRes label: Int) {
    Text(
        text = stringResource(label),
        color = FolioColors.Outline,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier = Modifier
            .semantics { heading() }
            .padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 2.dp),
    )
}

@Composable
internal fun CreateNamedRow(title: String, onCreate: (String) -> Unit) {
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 12.dp)
                .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(16.dp))
                .clickable(role = Role.Button) { onCreate(title) }
                .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier =
                Modifier
                    .size(30.dp)
                    .background(FolioColors.Surface2, RoundedCornerShape(9.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Outlined.Add,
                contentDescription = null,
                tint = FolioColors.Primary,
                modifier = Modifier.size(18.dp),
            )
        }
        Text(
            text = stringResource(R.string.action_create_named, title),
            color = FolioColors.OnSurface,
            fontSize = 14.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = 10.dp),
        )
    }
}

@Composable
internal fun SearchRow(hit: SearchHit, query: String, onOpen: (String) -> Unit) {
    Column(
        modifier =
            Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button) { onOpen(hit.page.id) }
                .padding(horizontal = 20.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = highlighted(hit.page.title.ifEmpty { stringResource(R.string.untitled) }, query),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (hit.empty) Tag(stringResource(R.string.label_empty_page))
            if (hit.page.isTemplate) Tag(stringResource(R.string.label_template))
        }
        if (hit.excerpt.isNotEmpty()) {
            Text(
                text = highlighted(hit.excerpt, query),
                color = FolioColors.OnSurfaceVariant,
                fontSize = 12.5.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
    }
}
