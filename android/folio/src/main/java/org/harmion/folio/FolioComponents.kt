package org.harmion.folio

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.ArrowForward
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.List
import androidx.compose.material.icons.outlined.Menu
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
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
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.harmion.sdk.resolveTimezone
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

@Composable
internal fun IconAction(
    icon: ImageVector,
    label: String,
    tint: Color = FolioColors.OnSurface,
    buttonSize: Dp = 48.dp,
    iconSize: Dp = 22.dp,
    enabled: Boolean = true,
    shape: androidx.compose.ui.graphics.Shape = CircleShape,
    onClick: () -> Unit,
) {
    Box(
        modifier =
            Modifier
                .size(buttonSize)
                .clip(shape)
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
                .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(iconSize))
    }
}

@Composable
internal fun FloatingNavigation(
    count: Int,
    showHistory: Boolean,
    showLinks: Boolean,
    showNew: Boolean,
    canGoBack: Boolean,
    canGoForward: Boolean,
    canOpenLinks: Boolean,
    onBack: () -> Unit,
    onForward: () -> Unit,
    onLinks: () -> Unit,
    onSearch: () -> Unit,
    onNew: () -> Unit,
    onTabs: () -> Unit,
    onMenu: () -> Unit,
) {
    Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
        Surface(
            shape = CircleShape,
            color = FolioColors.Surface2,
            shadowElevation = 4.dp,
            modifier = Modifier.animateContentSize(animationSpec = tween(180)),
        ) {
            Row(Modifier.padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                if (showHistory) {
                    IconAction(
                        icon = Icons.AutoMirrored.Outlined.ArrowBack,
                        label = stringResource(R.string.action_back),
                        tint = if (canGoBack) FolioColors.OnSurface else FolioColors.Outline,
                        enabled = canGoBack,
                        onClick = onBack,
                    )
                    IconAction(
                        icon = Icons.AutoMirrored.Outlined.ArrowForward,
                        label = stringResource(R.string.action_forward),
                        tint = if (canGoForward) FolioColors.OnSurface else FolioColors.Outline,
                        enabled = canGoForward,
                        onClick = onForward,
                    )
                }
                if (showLinks) {
                    IconAction(
                        icon = Icons.Outlined.Link,
                        label = stringResource(R.string.action_links),
                        tint = if (canOpenLinks) FolioColors.OnSurface else FolioColors.Outline,
                        enabled = canOpenLinks,
                        onClick = onLinks,
                    )
                }
                SearchButton(onSearch)
                if (showNew) {
                    IconAction(Icons.Outlined.Add, stringResource(R.string.action_new_tab), onClick = onNew)
                }
                TabCountButton(count, onTabs)
                IconAction(
                    icon = Icons.Outlined.MoreVert,
                    label = stringResource(R.string.action_menu),
                    tint = FolioColors.OnSurfaceVariant,
                    onClick = onMenu,
                )
            }
        }
    }
}

/**
 * One tab outline with the count inside, on the same transparent background as
 * the other navigation icons (the clarity of Firefox's tab counter). The shape
 * is drawn from Compose primitives; no external drawable is copied.
 */
@Composable
internal fun TabCountButton(count: Int, onTabs: () -> Unit) {
    val label = stringResource(R.string.tab_count, count)
    Box(Modifier.size(48.dp).clip(CircleShape).clickable(role = Role.Button, onClick = onTabs)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) {
        Box(
            Modifier
                .size(width = 24.dp, height = 20.dp)
                .border(1.5.dp, FolioColors.OnSurface, RoundedCornerShape(5.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = count.toString(),
                color = FolioColors.OnSurface,
                fontSize =
                    when {
                        count < 10 -> 11.sp
                        count < 100 -> 9.5.sp
                        else -> 8.sp
                    },
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().offset(y = (-3.5).dp),
            )
        }
    }
}

@Composable
internal fun SearchButton(onClick: () -> Unit) {
    IconAction(
        icon = Icons.Outlined.Search,
        label = stringResource(R.string.action_search),
        tint = FolioColors.OnSurfaceVariant,
        iconSize = 20.dp,
        onClick = onClick,
    )
}


internal fun highlighted(text: String, query: String): AnnotatedString =
    buildAnnotatedString {
        append(text)
        for (range in searchHighlight(text, query)) {
            addStyle(
                SpanStyle(color = FolioColors.Primary, fontWeight = FontWeight.SemiBold),
                range.first,
                range.last + 1,
            )
        }
    }

@Composable
internal fun StatusDot(
    status: FolioViewModel.Status,
    onRetry: (() -> Unit)? = null,
) {
    val description = statusText(status)
    val retry = onRetry
    val retryable = retry != null &&
        (status == FolioViewModel.Status.Failed || status == FolioViewModel.Status.Denied)
    val action =
        if (retryable) {
            Modifier.clickable(role = Role.Button, onClick = { retry() })
        } else {
            Modifier
        }
    Box(
        modifier = Modifier
            .size(48.dp)
            .then(action)
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        when (status) {
            FolioViewModel.Status.Connecting, FolioViewModel.Status.AwaitingApproval ->
                CircularProgressIndicator(
                    modifier = Modifier.size(13.dp),
                    color = FolioColors.OnSurfaceVariant,
                    strokeWidth = 1.5.dp,
                )
            FolioViewModel.Status.Ready ->
                Box(Modifier.size(8.dp).clip(CircleShape).background(FolioColors.Primary))
            FolioViewModel.Status.Denied, FolioViewModel.Status.Failed ->
                Box(Modifier.size(8.dp).clip(CircleShape).background(MaterialTheme.colorScheme.error))
        }
    }
}

@Composable
internal fun MenuButton(onClick: () -> Unit) {
    IconAction(
        icon = Icons.Outlined.Menu,
        label = stringResource(R.string.action_menu),
        iconSize = 22.dp,
        onClick = onClick,
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun PageLazyList(
    pages: List<Page>,
    sort: AllPagesSort,
    index: LinkIndex,
    onOpen: (String) -> Unit,
    zone: ZoneId = resolveTimezone(null),
    modifier: Modifier = Modifier.fillMaxSize(),
) {
    val listState = rememberLazyListState()
    LazyColumn(
        state = listState,
        modifier = modifier,
        contentPadding = PaddingValues(bottom = 24.dp),
    ) {
        if (sort == AllPagesSort.Updated) {
            var month = ""
            for (page in pages) {
                val label = monthLabel(page.updatedAt, zone)
                if (label.isNotEmpty() && label != month) {
                    month = label
                    stickyHeader(key = "m-$label") { MonthHeader(label) }
                }
                item(key = page.id) { PageRow(page, onOpen, zone = zone) }
            }
        } else {
            items(pages, key = { it.id }) { page ->
                val trailing =
                    if (sort == AllPagesSort.Links) {
                        stringResource(
                            R.string.count_links,
                            index.linkTotal(page.id),
                        )
                    } else {
                        null
                    }
                PageRow(page, onOpen, trailing = trailing, zone = zone)
            }
        }
    }
}

@Composable
internal fun statusText(status: FolioViewModel.Status, cached: Boolean = false): String =
    when (status) {
        FolioViewModel.Status.Ready -> stringResource(R.string.status_ready)
        FolioViewModel.Status.Connecting -> stringResource(R.string.state_connecting)
        FolioViewModel.Status.AwaitingApproval -> stringResource(R.string.state_awaiting_approval)
        FolioViewModel.Status.Denied -> stringResource(R.string.state_denied)
        FolioViewModel.Status.Failed ->
            stringResource(if (cached) R.string.state_offline else R.string.state_unavailable)
    }

@Composable
internal fun StatusLine(text: String, action: String? = null, onAction: () -> Unit = {}) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, color = FolioColors.OnSurfaceVariant, fontSize = 13.sp, modifier = Modifier.weight(1f))
        if (action != null) {
            Text(
                text = action,
                color = FolioColors.Primary,
                fontSize = 13.sp,
                modifier = Modifier
                    .clickable(role = Role.Button, onClick = onAction)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
            )
        }
    }
}

@Composable
internal fun MonthHeader(label: String) {
    Text(
        text = label,
        color = FolioColors.OnSurfaceVariant,
        fontSize = 11.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.8.sp,
        modifier = Modifier
            .fillMaxWidth()
            .background(FolioColors.Surface)
            .semantics { heading() }
            .padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 6.dp),
    )
}

@Composable
internal fun PageRow(
    page: Page,
    onOpen: (String) -> Unit,
    trailing: String? = null,
    zone: ZoneId = resolveTimezone(null),
) {
    Column(modifier = Modifier.background(FolioColors.Surface)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button) { onOpen(page.id) }
                .padding(horizontal = 20.dp, vertical = 13.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = page.title.ifEmpty { stringResource(R.string.untitled) },
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (page.isTemplate) Tag(stringResource(R.string.label_template))
            val detail = trailing ?: shortDateLabel(page.updatedAt, zone)
            if (detail.isNotEmpty()) {
                Text(
                    text = detail,
                    color = FolioColors.OnSurfaceVariant,
                    fontSize = 12.sp,
                    modifier = Modifier.padding(start = 10.dp),
                )
            }
        }
        Spacer(Modifier.fillMaxWidth().padding(horizontal = 20.dp).height(1.dp).background(FolioColors.Hairline))
    }
}

@Composable
internal fun Tag(text: String) {
    Text(
        text = text,
        color = FolioColors.Outline,
        fontSize = 10.sp,
        modifier = Modifier
            .padding(start = 8.dp)
            .background(FolioColors.Surface2, RoundedCornerShape(4.dp))
            .padding(horizontal = 5.dp, vertical = 2.dp),
    )
}

@Composable
internal fun BackButton(onBack: () -> Unit) {
    IconAction(
        icon = Icons.AutoMirrored.Outlined.ArrowBack,
        label = stringResource(R.string.action_back),
        onClick = onBack,
    )
}


@Composable
internal fun DailyCard(onClick: () -> Unit, today: LocalDate) {
    val date = today.format(DateTimeFormatter.ofPattern("M月d日 EEEE", Locale.JAPANESE))
    Surface(
        onClick = onClick,
        color = FolioColors.PrimaryContainer,
        contentColor = FolioColors.OnPrimaryContainer,
        shape = RoundedCornerShape(20.dp),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 18.dp, vertical = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = date,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = stringResource(R.string.daily_today),
                    color = FolioColors.OnPrimaryContainer.copy(alpha = 0.72f),
                    fontSize = 12.sp,
                    modifier = Modifier.padding(top = 2.dp),
                )
            }
            Icon(
                Icons.Outlined.ChevronRight,
                contentDescription = null,
                tint = FolioColors.OnPrimaryContainer,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}
