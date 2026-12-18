package org.harmion.folio

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.key
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

@Composable
internal fun PropertiesSection(
    page: Page,
    enabled: Boolean,
    editing: PageAttribute?,
    adding: Boolean,
    onStartEdit: (PageAttribute) -> Unit,
    onStartAdd: () -> Unit,
    onSave: (PageAttribute?, String, String) -> Unit,
    onDelete: (PageAttribute) -> Unit,
    onDismiss: () -> Unit,
) {
    val properties = visibleProperties(page)
    val editingActive = adding || editing != null
    var expanded by rememberSaveable(page.id) { mutableStateOf(false) }
    LaunchedEffect(editingActive) { if (editingActive) expanded = true }
    if (properties.isEmpty() && !editingActive) return
    Column(modifier = Modifier.fillMaxWidth().padding(top = 6.dp).animateContentSize()) {
        Row(
            modifier =
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(enabled = !editingActive, role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 2.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text =
                    if (properties.isEmpty()) {
                        stringResource(R.string.label_properties)
                    } else {
                        stringResource(R.string.properties_count, properties.size)
                    },
                color = FolioColors.OnSurfaceVariant,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                letterSpacing = 0.8.sp,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = if (expanded) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore,
                contentDescription = null,
                tint = FolioColors.Outline,
                modifier = Modifier.size(18.dp),
            )
        }
        if (expanded) {
            Column(
                modifier =
                    Modifier
                        .fillMaxWidth()
                        .padding(top = 2.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .border(1.dp, FolioColors.OutlineVariant, RoundedCornerShape(10.dp))
                        .background(FolioColors.Surface1),
            ) {
                var shown = false
                for (property in properties) {
                    if (shown) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    if (editing != null && editing.id == property.id) {
                        InlinePropertyEditor(
                            existing = property,
                            enabled = enabled,
                            onSave = { key, value -> onSave(property, key, value) },
                            onDelete = { onDelete(property) },
                            onDismiss = onDismiss,
                        )
                    } else {
                        Row(
                            modifier =
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 44.dp)
                                    .clickable(
                                        enabled = enabled && !editingActive,
                                        role = Role.Button,
                                    ) { onStartEdit(property) }
                                    .padding(start = 12.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = property.key,
                                color = FolioColors.OnSurfaceVariant,
                                fontSize = 12.sp,
                                lineHeight = 18.sp,
                                modifier = Modifier.weight(0.38f).padding(end = 10.dp),
                            )
                            Text(
                                text = property.value.ifBlank { "—" },
                                color = FolioColors.OnSurface,
                                fontSize = 13.sp,
                                lineHeight = 19.sp,
                                modifier = Modifier.weight(0.62f),
                            )
                            Icon(
                                Icons.Outlined.ChevronRight,
                                contentDescription = null,
                                tint = FolioColors.Outline,
                                modifier = Modifier.padding(start = 6.dp).size(18.dp),
                            )
                        }
                    }
                    shown = true
                }
                if (adding) {
                    if (shown) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    InlinePropertyEditor(
                        existing = null,
                        enabled = enabled,
                        onSave = { key, value -> onSave(null, key, value) },
                        onDelete = null,
                        onDismiss = onDismiss,
                    )
                    shown = true
                }
                if (!adding) {
                    if (shown) {
                        HorizontalDivider(
                            color = FolioColors.Hairline,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    Row(
                        modifier =
                            Modifier
                                .fillMaxWidth()
                                .clickable(
                                    enabled = enabled && !editingActive,
                                    role = Role.Button,
                                    onClick = onStartAdd,
                                )
                                .padding(horizontal = 12.dp, vertical = 11.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            Icons.Outlined.Add,
                            contentDescription = null,
                            tint = if (enabled && !editingActive) FolioColors.Primary else FolioColors.Outline,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = stringResource(R.string.action_add_property),
                            color = if (enabled && !editingActive) FolioColors.Primary else FolioColors.Outline,
                            fontSize = 12.sp,
                            modifier = Modifier.padding(start = 8.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun InlinePropertyEditor(
    existing: PageAttribute?,
    enabled: Boolean,
    onSave: (String, String) -> Unit,
    onDelete: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    var key by remember(existing?.id) { mutableStateOf(existing?.key ?: "") }
    var value by remember(existing?.id) { mutableStateOf(existing?.value ?: "") }
    var keyFocused by remember { mutableStateOf(false) }
    var valueFocused by remember { mutableStateOf(false) }
    var hadFocus by remember { mutableStateOf(false) }
    var finished by remember { mutableStateOf(false) }
    val keyFocus = remember { FocusRequester() }
    val valueFocus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    fun end(commit: Boolean) {
        if (finished) return
        finished = true
        focusManager.clearFocus(force = true)
        keyboard?.hide()
        if (!commit) {
            onDismiss()
            return
        }
        val trimmed = key.trim()
        if (trimmed.isEmpty()) onDismiss() else onSave(trimmed, value)
    }
    LaunchedEffect(existing?.id) {
        if (existing == null) keyFocus.requestFocus() else valueFocus.requestFocus()
    }
    LaunchedEffect(keyFocused, valueFocused) {
        if (keyFocused || valueFocused) {
            hadFocus = true
        } else if (hadFocus && !finished) {
            // Moving between the two fields passes through a frame with neither
            // focused; only leave the editor when focus actually went elsewhere.
            kotlinx.coroutines.delay(30)
            if (!keyFocused && !valueFocused) {
                hadFocus = false
                end(commit = true)
            }
        }
    }
    Row(
        modifier =
            Modifier
                .fillMaxWidth()
                .padding(start = 12.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        InlinePropertyField(
            value = key,
            onValueChange = { key = it },
            placeholder = stringResource(R.string.label_key),
            focused = keyFocused,
            enabled = enabled,
            textStyle = TextStyle(color = FolioColors.OnSurfaceVariant, fontSize = 12.sp, lineHeight = 18.sp),
            focusRequester = keyFocus,
            imeAction = ImeAction.Next,
            onFocusChanged = { keyFocused = it },
            onImeAction = { valueFocus.requestFocus() },
            modifier = Modifier.weight(0.36f),
        )
        Spacer(Modifier.width(10.dp))
        InlinePropertyField(
            value = value,
            onValueChange = { value = it },
            placeholder = stringResource(R.string.label_value),
            focused = valueFocused,
            enabled = enabled,
            textStyle = TextStyle(color = FolioColors.OnSurface, fontSize = 13.sp, lineHeight = 19.sp),
            focusRequester = valueFocus,
            imeAction = ImeAction.Done,
            onFocusChanged = { valueFocused = it },
            onImeAction = { end(commit = true) },
            modifier = Modifier.weight(1f),
        )
        if (onDelete != null) {
            Text(
                text = stringResource(R.string.action_delete),
                color = MaterialTheme.colorScheme.error,
                fontSize = 12.sp,
                modifier =
                    Modifier
                        .clickable(enabled = enabled, role = Role.Button) {
                            if (finished) return@clickable
                            finished = true
                            focusManager.clearFocus(force = true)
                            keyboard?.hide()
                            onDelete()
                        }
                        .padding(start = 8.dp, top = 10.dp, bottom = 10.dp, end = 2.dp),
            )
        }
    }
}

@Composable
internal fun InlinePropertyField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    focused: Boolean,
    enabled: Boolean,
    textStyle: TextStyle,
    focusRequester: FocusRequester,
    imeAction: ImeAction,
    onFocusChanged: (Boolean) -> Unit,
    onImeAction: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier) {
        BasicTextField(
            value = value,
            onValueChange = onValueChange,
            singleLine = true,
            enabled = enabled,
            textStyle = textStyle,
            cursorBrush = SolidColor(FolioColors.Primary),
            keyboardOptions = KeyboardOptions(imeAction = imeAction),
            keyboardActions =
                KeyboardActions(
                    onNext = { onImeAction() },
                    onDone = { onImeAction() },
                ),
            modifier =
                Modifier
                    .fillMaxWidth()
                    .focusRequester(focusRequester)
                    .onFocusChanged { onFocusChanged(it.isFocused) }
                    .padding(vertical = 4.dp),
            decorationBox = { inner ->
                Box {
                    if (value.isEmpty()) {
                        Text(
                            text = placeholder,
                            style = textStyle.copy(color = FolioColors.Outline),
                        )
                    }
                    inner()
                }
            },
        )
        HorizontalDivider(
            color = if (focused) FolioColors.Primary else FolioColors.OutlineVariant,
        )
    }
}
