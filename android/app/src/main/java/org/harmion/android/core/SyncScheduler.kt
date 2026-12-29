package org.harmion.android.core

import android.content.Context
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.android.HarmionApplication
import org.harmion.android.service.IssueNotifier

/**
 * WorkManager glue. It only decides *when* to wake the node; the runtime's policy
 * gate and durable sync cursor decide whether a round may run and where to resume.
 */
object SyncScheduler {
    const val PERIODIC_WORK = "harmion-periodic-sync"
    const val IMMEDIATE_WORK = "harmion-immediate-sync"

    fun configure(context: Context, settings: SyncSettings) {
        val manager = WorkManager.getInstance(context)
        if (!settings.autoSync) {
            manager.cancelUniqueWork(PERIODIC_WORK)
            return
        }
        val constraints = constraintsFor(settings).toConstraints()
        val request =
            PeriodicWorkRequestBuilder<SyncWorker>(
                settings.intervalMinutes.coerceIn(SyncSettings.MIN_INTERVAL, SyncSettings.MAX_INTERVAL)
                    .toLong(),
                TimeUnit.MINUTES,
            )
                .setConstraints(constraints)
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
                .build()
        manager.enqueueUniquePeriodicWork(
            PERIODIC_WORK,
            ExistingPeriodicWorkPolicy.UPDATE,
            request,
        )
    }

    /** One-off pass, for example after the network came back. */
    fun requestImmediate(context: Context) {
        val settings = SyncPolicyStore(context.applicationContext).load()
        val request =
            OneTimeWorkRequestBuilder<SyncWorker>()
                .setConstraints(constraintsFor(settings).toConstraints())
                .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.SECONDS)
                .build()
        WorkManager.getInstance(context).enqueueUniqueWork(
            IMMEDIATE_WORK,
            androidx.work.ExistingWorkPolicy.REPLACE,
            request,
        )
    }
}

/** WorkManager constraints approximating [SyncSettings]; the runtime gate stays final. */
internal data class SyncWorkConstraints(
    val networkType: NetworkType,
    val requiresCharging: Boolean,
    val requiresBatteryNotLow: Boolean,
) {
    fun toConstraints(): Constraints =
        Constraints.Builder()
            .setRequiredNetworkType(networkType)
            .setRequiresCharging(requiresCharging)
            .setRequiresBatteryNotLow(requiresBatteryNotLow)
            .build()
}

internal fun constraintsFor(settings: SyncSettings): SyncWorkConstraints {
    val networkType =
        when {
            // WorkManager can express one network condition. Wi-Fi-only and
            // metered-sensitive rules must not degrade to NOT_ROAMING, which
            // still wakes on a metered non-roaming cellular network.
            settings.network == NetworkRule.WIFI_ONLY -> NetworkType.UNMETERED
            settings.network == NetworkRule.UNMETERED -> NetworkType.UNMETERED
            !settings.allowRoaming -> NetworkType.NOT_ROAMING
            else -> NetworkType.CONNECTED
        }
    return SyncWorkConstraints(
        networkType = networkType,
        requiresCharging = settings.battery == BatteryRule.CHARGING_ONLY,
        requiresBatteryNotLow = settings.battery == BatteryRule.PAUSE_LOW,
    )
}

class SyncWorker(
    context: Context,
    parameters: WorkerParameters,
) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val application = applicationContext as HarmionApplication
        val controller = application.runtime
        if (!controller.isInitialized) return@withContext Result.success()
        val decision = application.policy.evaluate()
        controller.applyPolicy(decision)
        if (!decision.permitted) return@withContext Result.success()
        controller.acquire(resetRetryBudget = false)
        try {
            val started = controller.ensureStarted()
            val error =
                if (!started) {
                    null
                } else {
                    try {
                        // Gate-respecting: a periodic wake-up must not override
                        // the policy.
                        controller.syncGated()
                        null
                    } catch (cancel: CancellationException) {
                        throw cancel
                    } catch (failure: Throwable) {
                        failure
                    }
                }
            if (started) {
                try {
                    // Read conflicts while the runtime this worker already owns
                    // is alive; a second worker only for this cost a node start.
                    IssueNotifier.check(application, controller)
                } catch (cancel: CancellationException) {
                    throw cancel
                } catch (_: Throwable) {
                    // Notifications must not change the sync outcome.
                }
            }
            val code =
                when {
                    !started -> "start_failed"
                    error is NativeFailure -> error.code
                    error != null -> "bridge"
                    else -> null
                }
            when (
                SyncWorkerPolicy.decide(
                    initialized = true,
                    permitted = true,
                    started = started,
                    errorCode = code,
                    attempt = runAttemptCount,
                )
            ) {
                SyncWorkerOutcome.SUCCESS -> Result.success()
                SyncWorkerOutcome.RETRY -> Result.retry()
                SyncWorkerOutcome.FAILURE -> {
                    // WorkManager never re-enqueues a periodic request that
                    // returned failure. Stop this period's retries and let the
                    // next period (or the user) try again instead of silently
                    // killing background sync.
                    Result.success()
                }
            }
        } finally {
            controller.releaseAfterWork()
        }
    }
}
