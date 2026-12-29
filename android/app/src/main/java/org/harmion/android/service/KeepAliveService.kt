package org.harmion.android.service

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.harmion.android.HarmionApplication
import org.harmion.android.R
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.core.RuntimeSettings
import org.harmion.android.core.widgetDisplayState
import org.harmion.android.ui.MainActivity
import androidx.glance.appwidget.updateAll
import org.harmion.android.widget.HarmionWidget

/**
 * Optional always-on mode.
 *
 * The node itself is demand-driven: the UI, a bound SDK client or a worker keeps
 * it alive. This service is the explicit opt-in that keeps it running while the
 * app is in the background, with a persistent low-priority notification. It is
 * never started implicitly; the user enables it in Settings.
 */
class KeepAliveService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private lateinit var controller: NodeRuntimeController
    private var acquired = false

    override fun onCreate() {
        super.onCreate()
        controller = (application as HarmionApplication).runtime
        controller.acquire()
        acquired = true
        val notification = notification("ノードを起動しています…")
        try {
            ServiceCompat.startForeground(
                this,
                NOTIFICATION_ID,
                notification,
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
                } else {
                    0
                },
            )
        } catch (_: IllegalStateException) {
            // Android 15 refuses a dataSync foreground service once the six-hour
            // daily budget is exhausted, and throws
            // ForegroundServiceStartNotAllowedException (an IllegalStateException)
            // from startForeground itself. Letting it escape crashes the process,
            // and the stored opt-in would make the next start crash again, so turn
            // the mode off and stop.
            RuntimeSettings.setKeepAlive(this, false)
            RuntimeSettings.setKeepAliveRunning(this, false)
            RuntimeSettings.writeWidgetState(this, "停止中", 0)
            releaseController()
            stopSelf()
            return
        }
        RuntimeSettings.setKeepAliveRunning(this, true)
        scope.launch {
            if (!controller.ensureStarted()) {
                stopSelf()
                return@launch
            }
            controller.snapshot
                .map { snapshot -> snapshot.widgetDisplayState() }
                .distinctUntilChanged()
                .collect { state -> update(state) }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

    /**
     * Android 15 caps a `dataSync` foreground service at six hours per 24 hours.
     * When the limit is reached the system calls this and kills the process with
     * `RemoteServiceException` unless the service calls `stopSelf()` within a few
     * seconds. Stop here and turn the opt-in off so Settings no longer claims an
     * always-on mode the platform refuses to run.
     */
    override fun onTimeout(startId: Int, fgsType: Int) {
        stopFromTimeout()
    }

    /** The API 34 `shortService` timeout uses the single-argument callback. */
    override fun onTimeout(startId: Int) {
        stopFromTimeout()
    }

    private fun stopFromTimeout() {
        RuntimeSettings.setKeepAlive(this, false)
        RuntimeSettings.setKeepAliveRunning(this, false)
        RuntimeSettings.writeWidgetState(this, "停止中", 0)
        stopSelf()
    }

    override fun onDestroy() {
        RuntimeSettings.setKeepAliveRunning(this, false)
        scope.cancel()
        releaseController()
        super.onDestroy()
    }

    /** Release the runtime reference at most once, on either failure or destroy. */
    private fun releaseController() {
        if (!acquired) return
        acquired = false
        controller.release()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private suspend fun update(state: RuntimeSettings.WidgetState) {
        RuntimeSettings.writeWidgetState(this, state.status, state.peers)
        val text = "${state.status} ・ peer ${state.peers} 台"
        val manager = getSystemService(NotificationManager::class.java)
        manager.notify(NOTIFICATION_ID, notification(text))
        // The collector is the single update job: a slow widget refresh must not
        // spawn one launch per snapshot. StateFlow conflates newer snapshots.
        try {
            HarmionWidget().updateAll(this@KeepAliveService)
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Throwable) {
            // A widget refresh failure must not stop the keep-alive collector.
        }
    }

    private fun notification(text: String): Notification {
        val open =
            PendingIntent.getActivity(
                this,
                0,
                Intent(this, MainActivity::class.java),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        return NotificationCompat.Builder(this, HarmionApplication.CHANNEL_RUNTIME)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Harmion")
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .build()
    }

    private companion object {
        const val NOTIFICATION_ID = 0x4841
    }
}
