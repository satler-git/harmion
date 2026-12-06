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
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.harmion.android.core.NodeRuntimeController

/**
 * Entry card for the conflict screens. The card only counts the first page;
 * the list screen loads every page when opened.
 */
@Composable
fun ConflictsSection(
    controller: NodeRuntimeController,
    running: Boolean,
    onOpen: () -> Unit,
) {
    var count by remember { mutableStateOf<Int?>(null) }
    var more by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { refresh++ }
    LaunchedEffect(running, refresh) {
        if (!running) return@LaunchedEffect
        // The admin socket can lag the runtime snapshot by a moment while the
        // node starts. Retry before surfacing an error, and keep the last known
        // count when one exists, so this card does not flash in and out.
        var lastFailure: Throwable? = null
        repeat(3) { attempt ->
            try {
                val (items, hasNext) =
                    withContext(Dispatchers.IO) {
                        val admin = controller.adminClient()
                        try {
                            val page = admin.query("""{"type":"conflicted"}""", 32)
                            val itemCount = page.optJSONArray("items")?.length() ?: 0
                            val next = (page.opt("next") as? String)?.takeIf { it.isNotEmpty() } != null
                            itemCount to next
                        } finally {
                            admin.close()
                        }
                    }
                count = items
                more = hasNext
                error = null
                return@LaunchedEffect
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                lastFailure = failure
                if (attempt < 2) delay(600L)
            }
        }
        if (count == null) error = lastFailure?.conflictMessage()
    }

    if (!running) return
    if (error == null && (count == null || count == 0)) return

    HarmionCard(
        containerColor = MaterialTheme.colorScheme.errorContainer,
        contentColor = MaterialTheme.colorScheme.onErrorContainer,
    ) {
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
