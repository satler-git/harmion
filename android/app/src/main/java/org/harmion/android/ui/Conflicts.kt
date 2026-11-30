package org.harmion.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.android.core.NodeRuntimeController

/**
 * Entry card for the conflict screens. The card only counts the first page;
 * the list screen loads every page when opened.
 */
@Composable
fun ConflictsSection(
    controller: NodeRuntimeController,
    onOpen: () -> Unit,
) {
    var count by remember { mutableStateOf<Int?>(null) }
    var more by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }

    LaunchedEffect(Unit) { refresh++ }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { refresh++ }
    LaunchedEffect(refresh) {
        runCatching {
            withContext(Dispatchers.IO) {
                val admin = controller.adminClient()
                try {
                    val page = admin.query("""{"type":"conflicted"}""", 32)
                    val items = page.optJSONArray("items")?.length() ?: 0
                    val next = (page.opt("next") as? String)?.takeIf { it.isNotEmpty() } != null
                    items to next
                } finally {
                    admin.close()
                }
            }
        }.onSuccess { (items, hasNext) ->
            count = items
            more = hasNext
            error = null
        }.onFailure {
            error = it.conflictMessage()
        }
    }

    if (error == null && (count == null || count == 0)) return

    HarmionCard(containerColor = MaterialTheme.colorScheme.errorContainer) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(Icons.Rounded.Warning, contentDescription = null, modifier = Modifier.size(20.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    when {
                        error != null -> "競合を確認できません"
                        count == 0 -> "競合あり"
                        more -> "競合 ${count}+ 件"
                        else -> "競合 $count 件"
                    },
                    style = MaterialTheme.typography.titleSmall,
                )
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall)
                }
            }
            TextButton(onClick = onOpen) { Text("解決") }
        }
    }
}
