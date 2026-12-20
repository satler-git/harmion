package org.harmion.folio

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.List
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.key
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

@Composable
internal fun TemplatePickerScreen(
    templates: List<Page>,
    onSearch: suspend (String) -> List<Page>,
    onDismiss: () -> Unit,
    onCreate: (String, String) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    var results by remember { mutableStateOf<List<Page>?>(null) }
    LaunchedEffect(query, templates) {
        if (query.isBlank()) {
            results = null
            return@LaunchedEffect
        }
        delay(150)
        results = runCatchingCancellable { onSearch(query) }.getOrDefault(emptyList())
    }
    val visible = if (query.isBlank()) templates else results.orEmpty()
    BackHandler(onBack = onDismiss)
    Column(
        modifier =
            Modifier
                .fillMaxSize()
                .background(FolioColors.Surface)
                .safeDrawingPadding()
                .imePadding(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BackButton(onDismiss)
            Text(
                text = stringResource(R.string.action_templates),
                color = FolioColors.OnSurface,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Surface(
            color = FolioColors.Surface2,
            shape = RoundedCornerShape(26.dp),
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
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
                val fieldStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 15.sp, lineHeight = 20.sp)
                BasicTextField(
                    value = query,
                    onValueChange = { query = it },
                    singleLine = true,
                    textStyle = fieldStyle,
                    cursorBrush = SolidColor(FolioColors.Primary),
                    modifier = Modifier.weight(1f).padding(horizontal = 10.dp, vertical = 15.dp),
                    decorationBox = { inner ->
                        Box {
                            if (query.isEmpty()) {
                                Text(
                                    text = stringResource(R.string.template_search_hint),
                                    style = fieldStyle.copy(color = FolioColors.Outline),
                                )
                            }
                            inner()
                        }
                    },
                )
                Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                    if (query.isNotEmpty()) {
                        IconAction(
                            Icons.Outlined.Close,
                            label = stringResource(R.string.action_clear_search),
                            tint = FolioColors.Outline,
                            buttonSize = 48.dp,
                            iconSize = 18.dp,
                        ) { query = "" }
                    }
                }
            }
        }
        if (templates.isEmpty() || visible.isEmpty()) {
            Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                Text(
                    text =
                        stringResource(
                            if (templates.isEmpty()) R.string.label_templates_empty else R.string.template_search_empty,
                        ),
                    color = FolioColors.Outline,
                    fontSize = 13.sp,
                )
            }
        } else {
            LazyColumn(
                modifier = Modifier.fillMaxWidth().weight(1f),
                contentPadding = PaddingValues(bottom = 24.dp),
            ) {
                items(visible, key = { it.id }) { template ->
                    val preview =
                        template.body
                            .lineSequence()
                            .filter { it.isNotBlank() }
                            .take(2)
                            .joinToString(" ")
                    val title = template.title.ifBlank { stringResource(R.string.action_new_page) }
                    Column {
                        Column(
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button) { onCreate(template.id, title) }
                                    .padding(horizontal = 20.dp, vertical = 11.dp),
                        ) {
                            Text(
                                text = title,
                                color = FolioColors.OnSurface,
                                fontSize = 15.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            if (preview.isNotEmpty()) {
                                Text(
                                    text = preview,
                                    color = FolioColors.OnSurfaceVariant,
                                    fontSize = 12.5.sp,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(top = 2.dp),
                                )
                            }
                        }
                        HorizontalDivider(color = FolioColors.Hairline)
                    }
                }
            }
        }
    }
}

