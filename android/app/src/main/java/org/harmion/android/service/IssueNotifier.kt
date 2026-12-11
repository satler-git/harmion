package org.harmion.android.service

import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CancellationException
import org.harmion.android.HarmionApplication
import org.harmion.android.R
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.ui.MainActivity

/**
 * Conflict and storage notifications after a background sync round.
 *
 * This used to be a separate periodic worker. It started the node a second time
 * every 30 minutes only to read local state, which on a device with an offline
 * peer meant paying the peer timeout again. The sync worker now checks while the
 * runtime it already started is still acquired.
 */
internal object IssueNotifier {
    /** The removed worker's unique work name, cancelled on upgrade. */
    const val LEGACY_WORK = "harmion-issues"

    suspend fun check(application: HarmionApplication, controller: NodeRuntimeController) {
        if (!controller.running) return
        val conflicts =
            try {
                countConflicts(controller)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Throwable) {
                // Keep the existing notification rather than reporting "none".
                return
            }
        notify(application, conflicts.first, conflicts.second, storageProblem(controller))
    }

    private suspend fun countConflicts(controller: NodeRuntimeController): Pair<Int, Boolean> {
        val admin = controller.adminClient()
        return try {
            var page = admin.query("""{"type":"conflicted"}""", 32)
            var count = page.optJSONArray("items")?.length() ?: 0
            var next = page.opt("next") as? String
            var pages = 1
            while (!next.isNullOrBlank() && pages < 16) {
                page = admin.queryNext(next, 32)
                count += page.optJSONArray("items")?.length() ?: 0
                next = page.opt("next") as? String
                pages++
            }
            count to !next.isNullOrBlank()
        } finally {
            admin.close()
        }
    }

    private fun storageProblem(controller: NodeRuntimeController): String? {
        val error = controller.snapshot.value?.lastError ?: return null
        val text = error.lowercase()
        return if (listOf("storage", "disk", "database", "corrupt", "quota", "full").any(text::contains)) {
            error
        } else {
            null
        }
    }

    private fun notify(context: Context, conflicts: Int, truncated: Boolean, storage: String?) {
        val manager = context.getSystemService(NotificationManager::class.java)
        if (conflicts > 0 || truncated) {
            val title =
                when {
                    conflicts == 0 -> "競合あり"
                    truncated -> "競合 $conflicts+ 件"
                    else -> "競合 $conflicts 件"
                }
            manager.notify(CONFLICT_ID, build(context, title, "タップして解決", CONFLICT_ID, openConflicts = true))
        } else {
            manager.cancel(CONFLICT_ID)
        }
        if (storage != null) {
            manager.notify(
                STORAGE_ID,
                build(context, "保存に問題があります", storage.take(120), STORAGE_ID, openConflicts = false),
            )
        } else {
            manager.cancel(STORAGE_ID)
        }
    }

    private fun build(
        context: Context,
        title: String,
        text: String,
        requestCode: Int,
        openConflicts: Boolean,
    ) =
        NotificationCompat.Builder(context, HarmionApplication.CHANNEL_ISSUES)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(
                PendingIntent.getActivity(
                    context,
                    requestCode,
                    Intent(context, MainActivity::class.java).apply {
                        if (openConflicts) putExtra(MainActivity.EXTRA_CONFLICT, true)
                    },
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            )
            .setAutoCancel(true)
            .build()

    private const val CONFLICT_ID = 0x4842
    private const val STORAGE_ID = 0x4843
}
