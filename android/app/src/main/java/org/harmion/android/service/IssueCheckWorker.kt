package org.harmion.android.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import kotlinx.coroutines.CancellationException
import org.harmion.android.HarmionApplication
import org.harmion.android.R
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.ui.MainActivity

/** Periodic, low-frequency check for conflicts and storage failures. */
class IssueCheckWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {
    override suspend fun doWork(): Result {
        val application = applicationContext as? HarmionApplication ?: return Result.success()
        val controller: NodeRuntimeController = application.runtime
        if (!controller.isInitialized) return Result.success()
        controller.acquire(resetRetryBudget = false)
        return try {
            if (!controller.ensureStarted()) {
                // A node that cannot start may recover after the next process
                // launch. Retry a few times, then wait for the periodic window.
                return if (runAttemptCount < MAX_ATTEMPTS) Result.retry() else Result.success()
            }
            val conflicts =
                try {
                    countConflicts(controller)
                } catch (cancel: CancellationException) {
                    throw cancel
                } catch (_: Throwable) {
                    0 to false
                }
            val storage = storageProblem(controller.snapshot.value?.lastError)
            notify(conflicts.first, conflicts.second, storage)
            Result.success()
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Throwable) {
            // A periodic worker must not retry forever; stop this round and let
            // the next period try again.
            if (runAttemptCount < MAX_ATTEMPTS) Result.retry() else Result.success()
        } finally {
            controller.release()
        }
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

    private fun storageProblem(error: String?): String? {
        val text = error?.lowercase() ?: return null
        return if (listOf("storage", "disk", "database", "corrupt", "quota", "full").any(text::contains)) {
            error
        } else {
            null
        }
    }

    private fun notify(conflicts: Int, truncated: Boolean, storage: String?) {
        val manager = applicationContext.getSystemService(NotificationManager::class.java)
        if (conflicts > 0 || truncated) {
            val title =
                when {
                    conflicts == 0 -> "競合あり"
                    truncated -> "競合 $conflicts+ 件"
                    else -> "競合 $conflicts 件"
                }
            manager.notify(CONFLICT_ID, build(title, "タップして解決", CONFLICT_ID, openConflicts = true))
        } else {
            manager.cancel(CONFLICT_ID)
        }
        if (storage != null) {
            manager.notify(
                STORAGE_ID,
                build("保存に問題があります", storage.take(120), STORAGE_ID, openConflicts = false),
            )
        } else {
            manager.cancel(STORAGE_ID)
        }
    }

    private fun build(
        title: String,
        text: String,
        requestCode: Int,
        openConflicts: Boolean,
    ) =
        NotificationCompat.Builder(applicationContext, HarmionApplication.CHANNEL_ISSUES)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(
                PendingIntent.getActivity(
                    applicationContext,
                    requestCode,
                    Intent(applicationContext, MainActivity::class.java).apply {
                        if (openConflicts) putExtra(MainActivity.EXTRA_CONFLICT, true)
                    },
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            )
            .setAutoCancel(true)
            .build()

    private companion object {
        const val CONFLICT_ID = 0x4842
        const val STORAGE_ID = 0x4843
        const val MAX_ATTEMPTS = 3
    }
}
