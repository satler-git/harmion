package org.harmion.android.service

import android.app.Notification
import android.app.Service
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Binder
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import java.security.MessageDigest
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.harmion.android.HarmionApplication
import org.harmion.android.R
import org.harmion.android.approval.ApprovalRegistry
import org.harmion.android.core.NodeRuntimeController
import org.harmion.android.core.RuntimeSettings
import org.harmion.sdk.Hex
import org.json.JSONObject

/**
 * Bound control-plane service.
 *
 * Third-party apps bind here to discover the pinned App API endpoint, start the
 * node on demand and register an approval request. Data operations stay on the
 * HTTPS App API with OAuth credentials.
 *
 * The service is exported without a signature permission on purpose: any app may
 * ask. Everything that grants access is still gated by the verified Binder UID
 * and the owner's approval activity. Long operations are rate-limited per UID so
 * one app cannot pin the node or flood the binder.
 */
class HarmionNodeService : Service() {
    private lateinit var controller: NodeRuntimeController
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val binder = HarmionBinder()
    private val throttleLock = Any()
    private val startThrottle = mutableMapOf<Int, Long>()
    private val approvalThrottle = mutableMapOf<Int, Long>()
    private val syncThrottle = mutableMapOf<Int, Long>()
    private val discoveryThrottle = mutableMapOf<Int, Long>()
    private val statusThrottle = mutableMapOf<Int, Long>()
    private val callerRegistrationThrottle = mutableMapOf<Int, Long>()
    private val startLock = Any()
    private var lastGlobalStart = 0L

    /**
     * Bound the binder threads a synchronous native or loopback-admin call may
     * hold. The binder pool is small, so a stalled node must not let unapproved
     * callers pin every thread (AA-3). At most [MAX_CONCURRENT_BINDER_CALLS]
     * calls run at once and each is bounded by [BINDER_CALL_TIMEOUT_MILLIS]; a
     * caller that cannot get a slot quickly fails instead of blocking.
     */
    private val binderSlots = Semaphore(MAX_CONCURRENT_BINDER_CALLS)

    private fun <T> boundedBinderCall(block: suspend () -> T): T? {
        if (!binderSlots.tryAcquire(BINDER_SLOT_WAIT_MILLIS, TimeUnit.MILLISECONDS)) {
            return null
        }
        return try {
            runBlocking { withTimeoutOrNull(BINDER_CALL_TIMEOUT_MILLIS) { block() } }
        } catch (cancellation: CancellationException) {
            throw cancellation
        } catch (_: Throwable) {
            null
        } finally {
            binderSlots.release()
        }
    }

    /**
     * The start currently being performed, shared by concurrent callers. Guarded
     * by [startLock].
     */
    private var startInFlight: CompletableDeferred<Boolean>? = null

    override fun onCreate() {
        super.onCreate()
        controller = (application as HarmionApplication).runtime
    }

    override fun onDestroy() {
        // Cancelling a pending bootstrap hold releases its runtime reference.
        serviceScope.cancel()
        // The scope is already cancelled, so a start coroutine may never reach its
        // finally; clear and complete the shared start here or every later
        // ensureRunning would time out against a stale deferred.
        val pending =
            synchronized(startLock) {
                val current = startInFlight
                startInFlight = null
                current
            }
        pending?.complete(false)
        super.onDestroy()
    }

    /**
     * Binding-only service: nothing in this app starts it with
     * `startService`/`startForegroundService`. A start request from another app
     * still arrives here, and a service started that way must post its
     * foreground notification within five seconds.
     *
     * `stopSelf()` alone does not satisfy that: AOSP's
     * `ActiveServices.bringDownServiceLocked()` crashes the process whenever a
     * service is brought down while `fgRequired` is still set ("started as
     * foreground, but being brought down before actually showing a
     * notification"), and only `startForeground()` clears that flag. Post a
     * throwaway notification first, then remove it and stop, so an unapproved
     * caller cannot take the node down.
     */
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            ServiceCompat.startForeground(
                this,
                STRAY_START_NOTIFICATION_ID,
                strayNotification(),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } catch (_: IllegalStateException) {
            // ForegroundServiceStartNotAllowedException (an IllegalStateException)
            // is thrown after the framework has already cleared fgRequired, so
            // swallowing it here leaves nothing for the crash check to find.
        }
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf(startId)
        return START_NOT_STICKY
    }

    private fun strayNotification(): Notification =
        NotificationCompat.Builder(this, HarmionApplication.CHANNEL_RUNTIME)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Harmion")
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            // Keep the throwaway notification out of the shade where the device
            // supports FGS notification deferral.
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_DEFERRED)
            .build()

    // Binding no longer keeps the runtime alive: any app can bind, so a held
    // binding must not defeat the idle stop. The UI, keep-alive service and
    // workers own explicit references; SDK calls start the node on demand.
    override fun onBind(intent: Intent?): IBinder = binder

    override fun onUnbind(intent: Intent?): Boolean = false

    private inner class HarmionBinder : IHarmionNodeService.Stub() {
        override fun connectionInfo(): String {
            val uid = Binder.getCallingUid()
            if (!admit(discoveryThrottle, uid, DISCOVERY_THROTTLE_MILLIS)) {
                return failure("rate_limited", "too many discovery requests")
            }
            if (!controller.isInitialized) {
                return failure("not_initialized", "the node is not initialized yet")
            }
            val connection =
                controller.nodeConnection()
                    ?: return failure("not_running", "the node has no discovery information")
            val identity = callerIdentity(uid)
            val approved =
                identity != null &&
                    CallerAccess.isAllowed(
                        this@HarmionNodeService,
                        identity.packageName,
                        identity.certificateSha256,
                    )
            return JSONObject()
                .put("ok", true)
                .put("endpoint", connection.endpoint)
                .put("certificate", Hex.encode(connection.certificate))
                .put("node_id", connection.nodeId)
                .put("cluster_id", connection.clusterId)
                .apply {
                    // OAuth trust material is only useful after approval; keep it
                    // out of the unauthenticated discovery response.
                    if (approved) {
                        connection.oauthOrigin?.let { put("oauth_origin", it) }
                        connection.oauthRoot?.let { put("oauth_root", Hex.encode(it)) }
                    }
                }
                .toString()
        }

        override fun status(): String {
            requireApproved()
            if (!controller.isInitialized) {
                return JSONObject()
                    .put("ok", true)
                    .put("running", false)
                    .put("membership", "uninitialized")
                    .toString()
            }
            val uid = Binder.getCallingUid()
            if (!admit(statusThrottle, uid, STATUS_THROTTLE_MILLIS)) {
                throw SecurityException("status rate limit exceeded")
            }
            val result =
                boundedBinderCall { controller.statusJson() }
                    ?: JSONObject().put("ok", false).put("error", "timeout")
            return result.toString()
        }

        override fun ensureRunning(): Boolean {
            val uid = Binder.getCallingUid()
            val identity = callerIdentity(uid)
            val approved =
                identity != null &&
                    CallerAccess.isAllowed(
                        this@HarmionNodeService,
                        identity.packageName,
                        identity.certificateSha256,
                    )
            // Refresh the lease before the running check: a client that arrives
            // during the idle window must cancel the pending stop.
            if (identity != null && approved && controller.isInitialized) {
                controller.holdClient(
                    key = identity.packageName,
                    millis =
                        maxOf(
                            RuntimeSettings.backgroundGraceMillis(this@HarmionNodeService),
                            FOREGROUND_LEASE_MILLIS,
                        ),
                )
            }
            if (controller.running) return true
            if (!controller.isInitialized) return false
            // A called start can take a while. Answer a concurrent caller with the
            // same in-flight start instead of failing its start throttle; the SDK's
            // foreground heartbeat and the subscription both ask for the node.
            inFlightStart()?.let { return awaitStart(it) }
            // Re-evaluate Wi-Fi/battery policy before the runtime starts, so the
            // scheduler never opens with a stale "permitted" gate.
            controller.refreshPolicy()
            val window = if (approved) START_THROTTLE_MILLIS else BOOTSTRAP_START_THROTTLE_MILLIS
            if (!admit(startThrottle, uid, window)) return false
            val pending = claimStart(approved)
            if (pending == null) {
                // The gate is closed because another caller started moments ago.
                // It claims the gate and registers its start under the same lock,
                // so join that start while it runs; otherwise report the state now.
                inFlightStart()?.let { return awaitStart(it) }
                return controller.running
            }
            return awaitStart(pending)
        }

        private fun inFlightStart(): Deferred<Boolean>? =
            synchronized(startLock) { startInFlight }

        /**
         * Register a start and claim the global start gate atomically, so a caller
         * that loses the gate joins the same start instead of getting false.
         * Returns the shared completion, or null while the gate is still closed.
         */
        private fun claimStart(approved: Boolean): Deferred<Boolean>? =
            synchronized(startLock) {
                startInFlight?.let { return@synchronized it }
                val now = System.currentTimeMillis()
                if (now - lastGlobalStart < GLOBAL_START_GATE_MILLIS) {
                    return@synchronized null
                }
                lastGlobalStart = now
                CompletableDeferred<Boolean>().also { deferred ->
                    startInFlight = deferred
                    serviceScope.launch {
                        try {
                            val started =
                                try {
                                    controller.ensureStarted()
                                } catch (cancellation: CancellationException) {
                                    throw cancellation
                                } catch (_: Throwable) {
                                    false
                                }
                            if (started && !approved) {
                                // A bootstrap start must not leave the node
                                // resident forever. Hold it for a short window,
                                // then let the normal idle stop run.
                                controller.acquire()
                                serviceScope.launch {
                                    try {
                                        delay(BOOTSTRAP_HOLD_MILLIS)
                                    } finally {
                                        controller.release()
                                    }
                                }
                            }
                            deferred.complete(started)
                        } finally {
                            synchronized(startLock) {
                                if (startInFlight === deferred) startInFlight = null
                            }
                            deferred.complete(false)
                        }
                    }
                }
            }

        /**
         * Wait for the shared start. The binder method is synchronous, so the
         * calling binder thread is still occupied for up to [START_WAIT_MILLIS]:
         * cancellation cannot interrupt a blocking `runBlocking`. The wait is
         * bounded and every concurrent caller shares one start, which is the
         * mitigation; removing the residual wait would need an asynchronous
         * service API. On timeout, report the runtime state observed now.
         */
        private fun awaitStart(pending: Deferred<Boolean>): Boolean =
            runBlocking { withTimeoutOrNull(START_WAIT_MILLIS) { pending.await() } }
                ?: controller.running

        override fun releaseNode() {
            val identity = requireApproved()
            controller.releaseClient(identity.packageName)
        }

        override fun requestSync() {
            requireApproved()
            val uid = Binder.getCallingUid()
            if (!admit(syncThrottle, uid, SYNC_THROTTLE_MILLIS)) return
            controller.requestSync("app_connect")
        }

        override fun beginApproval(connectionId: String, requestSecret: String): String {
            val uid = Binder.getCallingUid()
            val identity = callerIdentity(uid)
                ?: return failure("unknown_caller", "the calling app could not be identified")
            if (!connectionId.matches(CONNECTION_ID_PATTERN) ||
                !requestSecret.matches(SECRET_PATTERN)
            ) {
                return failure("invalid_connection", "malformed connection credentials")
            }
            if (!admit(approvalThrottle, uid, APPROVAL_THROTTLE_MILLIS)) {
                return failure("rate_limited", "too many approval requests")
            }
            // The secret binds the approval token to the request that this app
            // created. A guessed connection id alone is not enough.
            val pending =
                boundedBinderCall {
                    val admin = controller.adminClient()
                    try {
                        admin
                            .call(
                                "connect-status",
                                JSONObject()
                                    .put("connection_id", connectionId)
                                    .put("request_secret", requestSecret)
                                    .toString()
                                    .toByteArray(Charsets.UTF_8),
                            )
                            .optString("status") == "pending"
                    } finally {
                        admin.close()
                    }
                } ?: false
            if (!pending) {
                return failure("unknown_connection", "no such pending connection")
            }
            val grant =
                ApprovalRegistry.register(
                    connectionId = connectionId,
                    uid = identity.uid,
                    packageName = identity.packageName,
                    certificateSha256 = identity.certificateSha256,
                )
                    ?: return failure("too_many_requests", "too many pending approvals")
            return JSONObject().put("ok", true).put("token", grant.token).toString()
        }

        override fun registerCaller(connectionId: String, requestSecret: String): Boolean {
            val uid = Binder.getCallingUid()
            val identity = callerIdentity(uid) ?: return false
            if (!connectionId.matches(CONNECTION_ID_PATTERN) ||
                !requestSecret.matches(SECRET_PATTERN)
            ) {
                return false
            }
            if (!admit(callerRegistrationThrottle, uid, CALLER_REGISTRATION_THROTTLE_MILLIS)) {
                return false
            }
            val verified =
                boundedBinderCall {
                    val admin = controller.adminClient()
                    try {
                        val status =
                            admin
                                .call(
                                    "connect-status",
                                    JSONObject()
                                        .put("connection_id", connectionId)
                                        .put("request_secret", requestSecret)
                                        .toString()
                                        .toByteArray(Charsets.UTF_8),
                                )
                                .optString("status")
                        if (status != "completed") {
                            null
                        } else {
                            admin
                                .connections()
                                .firstOrNull { it.optString("connection_id") == connectionId }
                                ?.optString("app_id")
                                .orEmpty()
                                .ifEmpty { null }
                        }
                    } finally {
                        admin.close()
                    }
                }
            if (verified == null) return false
            // Only the package the owner approved for this connection may be
            // recorded, even if another app learned the request secret.
            if (
                !ApprovalRegistry.takeApproved(
                    connectionId,
                    identity.uid,
                    identity.packageName,
                    identity.certificateSha256,
                )
            ) {
                return false
            }
            CallerAccess.record(
                this@HarmionNodeService,
                identity.packageName,
                identity.certificateSha256,
                verified,
            )
            return true
        }

        override fun nodeSummary(): String {
            requireApproved()
            val identifiers = boundedBinderCall { controller.identifiers() }
            return JSONObject()
                .put("ok", true)
                .put("name", "Harmion")
                .put("initialized", controller.isInitialized)
                .put("running", controller.running)
                .put("node_id", identifiers?.optString("node_id").orEmpty())
                .put("cluster_id", identifiers?.optString("cluster_id").orEmpty())
                .put("founder", identifiers?.optBoolean("founder") ?: false)
                .toString()
        }
    }

    private data class CallerIdentity(
        val uid: Int,
        val packageName: String,
        val certificateSha256: String,
    )

    private fun requireApproved(): CallerIdentity {
        val identity = callerIdentity(Binder.getCallingUid())
        if (identity == null ||
            !CallerAccess.isAllowed(this, identity.packageName, identity.certificateSha256)
        ) {
            throw SecurityException("app is not approved")
        }
        return identity
    }

    /**
     * Package names and signing certificates are read from the package manager,
     * never from the caller's self-report. Multiple packages sharing one UID are
     * one identity: prefer the package that is already approved so the choice
     * does not depend on PackageManager ordering.
     */
    private fun callerIdentity(uid: Int): CallerIdentity? {
        val packages = packageManager.getPackagesForUid(uid) ?: return null
        val candidates =
            packages.mapNotNull { name ->
                val info =
                    try {
                        packageManager.getPackageInfo(name, PackageManager.GET_SIGNING_CERTIFICATES)
                    } catch (_: PackageManager.NameNotFoundException) {
                        return@mapNotNull null
                    }
                val signers = info.signingInfo?.apkContentsSigners ?: return@mapNotNull null
                val signer = signers.firstOrNull() ?: return@mapNotNull null
                val digest = MessageDigest.getInstance("SHA-256").digest(signer.toByteArray())
                CallerIdentity(uid, name, Hex.encode(digest))
            }
        return candidates.firstOrNull {
            CallerAccess.isAllowed(this, it.packageName, it.certificateSha256)
        } ?: candidates.firstOrNull()
    }

    /** Per-UID minimum interval. Guarded because binder calls arrive concurrently. */
    private fun admit(map: MutableMap<Int, Long>, uid: Int, windowMillis: Long): Boolean =
        synchronized(throttleLock) {
            val now = System.currentTimeMillis()
            val last = map[uid] ?: 0L
            if (now - last < windowMillis) {
                false
            } else {
                map[uid] = now
                true
            }
        }

    private fun failure(code: String, message: String): String =
        JSONObject()
            .put("ok", false)
            .put("error", JSONObject().put("code", code).put("message", message))
            .toString()

    private companion object {
        const val START_THROTTLE_MILLIS = 10_000L
        const val BOOTSTRAP_START_THROTTLE_MILLIS = 60_000L
        const val GLOBAL_START_GATE_MILLIS = 5_000L
        const val APPROVAL_THROTTLE_MILLIS = 1_000L
        const val SYNC_THROTTLE_MILLIS = 60_000L
        const val BOOTSTRAP_HOLD_MILLIS = 15_000L
        const val FOREGROUND_LEASE_MILLIS = 90_000L
        const val START_WAIT_MILLIS = 10_000L
        // Distinct from KeepAliveService (0x4841), IssueNotifier's conflict and
        // storage notifications (0x4842/0x4843): a stray start must not cancel
        // an issue the owner still has to act on (AA-1).
        const val STRAY_START_NOTIFICATION_ID = 0x4844
        const val DISCOVERY_THROTTLE_MILLIS = 500L
        const val STATUS_THROTTLE_MILLIS = 1_000L
        const val CALLER_REGISTRATION_THROTTLE_MILLIS = 1_000L
        const val BINDER_CALL_TIMEOUT_MILLIS = 20_000L
        const val BINDER_SLOT_WAIT_MILLIS = 250L
        const val MAX_CONCURRENT_BINDER_CALLS = 4
        val CONNECTION_ID_PATTERN = Regex("^[0-9a-f]{64}$")
        val SECRET_PATTERN = Regex("^[0-9a-f]{64}$")
    }
}
