package org.harmion.android.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.fragment.app.FragmentActivity
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.android.HarmionApplication
import org.harmion.android.core.NodeRuntimeController
import org.json.JSONArray
import org.json.JSONObject

internal data class PeersData(
    val members: List<JSONObject>,
    val pendingRetirements: List<JSONObject>,
    val syncByNode: Map<String, JSONObject>,
    val syncStatusError: String?,
    val selfNodeId: String,
    val invite: String?,
)

/**
 * One line of sync evidence for a peer. "Reachability" is not a live probe, so
 * the UI shows the recorded last sync instead of inventing an online state.
 */
internal data class PeerSyncLine(
    val text: String,
    val isError: Boolean,
)

internal suspend fun loadPeersData(controller: NodeRuntimeController): PeersData =
    withContext(Dispatchers.IO) {
        val admin = controller.adminClient()
        try {
            val view = admin.memberView()
            val members = view.optJSONArray("members").toObjectList()
            val pending = view.optJSONArray("pending_retirements").toObjectList()
            // Sync observations are optional context, but a failed
            // request must be distinguishable from "no record": do
            // not render every peer as "未同期" when the source
            // itself could not be read.
            val syncResult =
                if (members.isEmpty()) {
                    null
                } else {
                    runCatching { admin.call("sync-status") }
                }
            val sync = syncResult?.getOrNull()
            val syncStatusError =
                syncResult?.exceptionOrNull()?.let {
                    "同期記録を取得できませんでした: ${errorLabel(it)}"
                }
            val syncByNode =
                sync?.optJSONArray("peers").toObjectList().associateBy {
                    it.optString("node")
                }.orEmpty()
            val self =
                runCatching { admin.identity().optString("node_id") }
                    .getOrDefault("")
            val peerFile = File(controller.nodeRoot, "peer.json")
            val code =
                if (peerFile.isFile) PeerCode.encode(peerFile.readBytes()) else null
            PeersData(members, pending, syncByNode, syncStatusError, self, code)
        } finally {
            admin.close()
        }
    }

internal suspend fun callOwnerOperation(
    controller: NodeRuntimeController,
    application: HarmionApplication,
    activity: FragmentActivity?,
    operation: String,
    body: ByteArray,
) {
    withContext(Dispatchers.IO) {
        val admin = controller.adminClient()
        try {
            application.ownerAdmin.call(admin, activity, operation, body)
        } finally {
            admin.close()
        }
    }
}

internal suspend fun approveNodeRequest(
    controller: NodeRuntimeController,
    application: HarmionApplication,
    activity: FragmentActivity?,
    bytes: ByteArray,
) {
    withContext(Dispatchers.IO) {
        val admin = controller.adminClient()
        try {
            application.ownerAdmin.approveNode(admin, activity, bytes)
        } finally {
            admin.close()
        }
    }
}

internal fun peerSyncLine(
    state: String,
    self: Boolean,
    sync: JSONObject?,
    inFlight: Boolean,
    syncAvailable: Boolean,
): PeerSyncLine? {
    // This node is not its own peer; a sync record for it would always be empty.
    if (self || state != "active") return null
    if (inFlight) return PeerSyncLine("同期中", isError = false)
    if (!syncAvailable) return null
    val data = sync ?: return null
    val successAt = data.optString("last_success_at").toLongOrNull()
    val failureAt =
        data.optJSONObject("last_failure")?.optString("attempted_at")?.toLongOrNull()
    return when {
        failureAt != null && (successAt == null || failureAt > successAt) ->
            PeerSyncLine("最終失敗 ${absoluteMicros(failureAt)}", isError = true)
        successAt != null -> PeerSyncLine("最終同期 ${absoluteMicros(successAt)}", isError = false)
        else -> PeerSyncLine("同期記録なし", isError = false)
    }
}

@Composable
internal fun memberStateColors(state: String): Pair<Color, Color> =
    when (state) {
        "active" ->
            MaterialTheme.colorScheme.primaryContainer to
                MaterialTheme.colorScheme.onPrimaryContainer
        "retired", "conflict" ->
            MaterialTheme.colorScheme.errorContainer to
                MaterialTheme.colorScheme.onErrorContainer
        "unconfirmed" ->
            MaterialTheme.colorScheme.tertiaryContainer to
                MaterialTheme.colorScheme.onTertiaryContainer
        else ->
            MaterialTheme.colorScheme.surfaceContainerHighest to
                MaterialTheme.colorScheme.onSurfaceVariant
    }

internal fun JSONArray?.toObjectList(): List<JSONObject> {
    if (this == null) return emptyList()
    return (0 until length()).mapNotNull { index ->
        optJSONObject(index)
    }
}
