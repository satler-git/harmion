package org.harmion.android.core

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.os.SystemClock
import java.io.File
import java.net.Inet4Address
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlin.coroutines.coroutineContext
import org.harmion.sdk.HarmionAdminClient
import org.harmion.sdk.HarmionException
import org.harmion.sdk.Hex
import org.harmion.sdk.NodeConnection
import org.json.JSONObject

/**
 * The single owner of the embedded node runtime.
 *
 * Activities, the bound service and WorkManager never open the database or the
 * core themselves. They acquire the controller, which starts one runtime on
 * demand and stops it after the last user has gone and an idle grace period has
 * elapsed. Every start/stop is serialized by a mutex.
 */
class NodeRuntimeController(
    context: Context,
    private val policy: PolicyEvaluator,
) {
    private val application = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val startMutex = Mutex()
    private val syncMutex = Mutex()
    private val usersLock = Any()
    private var users = 0
    /** Approved SDK clients, keyed by package/UID, with a monotonic lease deadline. */
    private val clientLeases = mutableMapOf<String, Long>()
    private var idleJob: Job? = null
    private var pollJob: Job? = null
    private var retryJob: Job? = null
    private var recoveryJob: Job? = null

    @Volatile
    private var startFailures = 0

    @Volatile
    private var statusFailures = 0

    @Volatile
    private var recoveries = 0

    @Volatile
    private var healthyStatusReads = 0

    @Volatile
    private var restarts = 0

    @Volatile
    private var handle: Long = 0L

    @Volatile
    private var policyDecision: PolicyDecision = PolicyDecision.Allowed

    private val policyStore = SyncPolicyStore(application)
    private val _snapshot = MutableStateFlow<RuntimeSnapshot?>(null)
    private val _health = MutableStateFlow(NodeHealth())

    /** Latest status, polled while the runtime is running. */
    val snapshot: StateFlow<RuntimeSnapshot?> = _snapshot.asStateFlow()

    /** Latest runtime health; independent of whether a status poll succeeded. */
    val health: StateFlow<NodeHealth> = _health.asStateFlow()

    val nodeRoot: File = File(application.filesDir, "harmion/node")

    val isInitialized: Boolean
        get() = File(nodeRoot, "node.json").isFile

    val running: Boolean
        get() = handle != 0L

    fun acquire(resetRetryBudget: Boolean = true) {
        synchronized(usersLock) {
            // A new foreground user gets a fresh retry budget. Automatic retries
            // and background workers do not, so a permanently broken node cannot
            // spin forever.
            if (resetRetryBudget &&
                users == 0 &&
                (_health.value.phase == NodePhase.FAILED || _health.value.phase == NodePhase.DEGRADED)
            ) {
                startFailures = 0
                statusFailures = 0
                _health.update { it.copy(nextRetryAtMillis = null) }
            }
            users += 1
            idleJob?.cancel()
            idleJob = null
        }
    }

    fun release() = release(IDLE_STOP_MILLIS)

    /**
     * Releases a background worker. The UI keeps the runtime for a transition
     * grace period, but a worker that already finished its round should not keep
     * the node (and its relay connection) alive for another 30 seconds.
     */
    fun releaseAfterWork() = release(WORKER_IDLE_STOP_MILLIS)

    private fun release(lingerMillis: Long) {
        synchronized(usersLock) {
            users = (users - 1).coerceAtLeast(0)
            if (users == 0) {
                pruneLeasesLocked()
                if (clientLeases.isEmpty()) {
                    retryJob?.cancel()
                    retryJob = null
                    if (_health.value.phase == NodePhase.DEGRADED) {
                        _health.update {
                            it.copy(phase = NodePhase.STOPPED, nextRetryAtMillis = null)
                        }
                    }
                    armIdleStopLocked(lingerMillis)
                } else {
                    armIdleStopLocked(nextLeaseRemainingLocked() ?: lingerMillis)
                }
            }
        }
    }

    /**
     * Holds the runtime for an approved SDK client. The lease is a deadline, not
     * a refcount: a dead client expires without leaking a permanent holder.
     */
    fun holdClient(key: String, millis: Long) {
        val ttl = millis.coerceAtLeast(0L)
        synchronized(usersLock) {
            pruneLeasesLocked()
            val firstHolder = users == 0 && clientLeases.isEmpty()
            if (firstHolder &&
                (_health.value.phase == NodePhase.FAILED || _health.value.phase == NodePhase.DEGRADED)
            ) {
                startFailures = 0
                statusFailures = 0
                _health.update { it.copy(nextRetryAtMillis = null) }
            }
            clientLeases[key] = SystemClock.elapsedRealtime() + ttl
            idleJob?.cancel()
            idleJob = null
            if (users == 0) armIdleStopLocked(ttl)
        }
    }

    /** Releases an explicit client hold and starts the configured background grace. */
    fun releaseClient(key: String) {
        synchronized(usersLock) {
            if (clientLeases.remove(key) == null) return
            if (users == 0) {
                val next = nextLeaseRemainingLocked()
                if (next == null) {
                    retryJob?.cancel()
                    retryJob = null
                    armIdleStopLocked(RuntimeSettings.backgroundGraceMillis(application))
                } else {
                    armIdleStopLocked(next)
                }
            }
        }
    }

    private fun hasHolders(): Boolean =
        synchronized(usersLock) {
            pruneLeasesLocked()
            users > 0 || clientLeases.isNotEmpty()
        }

    private fun pruneLeasesLocked() {
        val now = SystemClock.elapsedRealtime()
        clientLeases.entries.removeAll { it.value <= now }
    }

    private fun nextLeaseRemainingLocked(): Long? {
        pruneLeasesLocked()
        val now = SystemClock.elapsedRealtime()
        return clientLeases.values.minOrNull()?.minus(now)?.coerceAtLeast(1L)
    }

    /**
     * Arms the single idle-stop timer. The caller holds [usersLock]. The timer
     * re-checks the user count and the handle under [startMutex] so a user that
     * arrives while the native stop is in flight gets a fresh runtime.
     */
    private fun armIdleStopLocked(lingerMillis: Long = IDLE_STOP_MILLIS) {
        idleJob?.cancel()
        val expected = handle
        idleJob =
            scope.launch {
                delay(lingerMillis)
                startMutex.withLock {
                    if (handle != expected) return@withLock
                    val next =
                        synchronized(usersLock) {
                            pruneLeasesLocked()
                            when {
                                users > 0 -> null
                                clientLeases.isEmpty() -> 0L
                                else -> nextLeaseRemainingLocked() ?: 0L
                            }
                        }
                    if (next == null) return@withLock
                    if (next > 0L) {
                        armIdleStopLocked(next)
                        return@withLock
                    }
                    stopLocked()
                    if (hasHolders()) startLocked()
                }
            }
    }

    /** Initializes the node directory. A no-op when it already exists. */
    suspend fun initialize(clusterId: String? = null, useIroh: Boolean = true): JSONObject =
        withContext(Dispatchers.IO) {
            nodeRoot.parentFile?.mkdirs()
            val settings = policyStore.load()
            val options =
                JSONObject()
                    .apply {
                        if (clusterId != null) put("cluster_id", clusterId)
                        put("use_iroh", useIroh)
                        put("public_lookup", useIroh)
                        put("sync_seconds", settings.syncSeconds())
                    }
                    .toString()
            native(HarmionNative.initialize(nodeRoot.path, options)).require()
        }

    suspend fun identifiers(): JSONObject =
        withContext(Dispatchers.IO) {
            native(HarmionNative.identifiers(nodeRoot.path)).require()
        }

    suspend fun ensureStarted(): Boolean =
        startMutex.withLock {
            retryJob?.cancel()
            retryJob = null
            startLocked()
        }

    private suspend fun startLocked(): Boolean = withContext(Dispatchers.IO) { startLockedOnIo() }

    /**
     * Starts the runtime once. Failures are recorded in [health] and, while the
     * retry budget lasts, retried automatically with backoff. The caller holds
     * [startMutex].
     */
    private suspend fun startLockedOnIo(): Boolean {
        if (handle != 0L) return true
        if (!isInitialized) {
            _health.value = NodeHealth(phase = NodePhase.STOPPED, restarts = restarts)
            return false
        }
        idleJob?.cancel()
        idleJob = null
        _health.update {
            it.copy(
                phase = NodePhase.STARTING,
                nextRetryAtMillis = null,
            )
        }
        val settings = policyStore.load()
        val decision = policy.evaluate()
        policyDecision = decision
        val started = startRuntime(settings, decision)
        if (started == null) return false
        handle = started
        startFailures = 0
        statusFailures = 0
        healthyStatusReads = 0
        _health.value =
            NodeHealth(
                phase = NodePhase.RUNNING,
                restarts = restarts,
                lastHealthyAtMillis = System.currentTimeMillis(),
            )
        applyPolicy(decision)
        startPolling()
        synchronized(usersLock) {
            if (users == 0) {
                armIdleStopLocked(nextLeaseRemainingLocked() ?: IDLE_STOP_MILLIS)
            }
        }
        return true
    }

    /**
     * Tries iroh first, then the HTTPS peer listener on the current LAN address.
     * Returns the native handle, or null after recording the failure.
     */
    private suspend fun startRuntime(
        settings: SyncSettings,
        decision: PolicyDecision,
    ): Long? {
        var lastCode: String? = null
        var lastMessage: String? = null

        fun attempt(useIroh: Boolean, peerListen: String? = null): Long? {
            val reply =
                try {
                    native(
                        HarmionNative.start(
                            nodeRoot.path,
                            startOptions(settings, useIroh, peerListen, decision),
                        ),
                    )
                } catch (cancel: CancellationException) {
                    throw cancel
                } catch (error: Throwable) {
                    lastCode = "bridge"
                    lastMessage = error.message ?: error.javaClass.simpleName
                    return null
                }
            if (!reply.ok) {
                lastCode = reply.code.ifEmpty { "start_failed" }
                lastMessage = reply.message.ifEmpty { "node start failed" }
                return null
            }
            val value =
                try {
                    reply.json.getLong("handle")
                } catch (error: Exception) {
                    lastCode = "bridge"
                    lastMessage = error.message ?: "start reply has no handle"
                    return null
                }
            return value.takeIf { it != 0L }
        }

        attempt(useIroh = true)?.let { return it }
        // iroh needs UDP and the platform's interface APIs. When the node cannot
        // bind it, fall back to the HTTPS peer listener on the current LAN
        // address so local clusters still work.
        attempt(useIroh = false, peerListen = localPeerAddress())?.let { return it }
        recordStartFailure(lastCode ?: "start_failed", lastMessage ?: "node start failed")
        return null
    }

    private suspend fun recordStartFailure(code: String, message: String) {
        startFailures += 1
        val retry = RecoveryPolicy.shouldAutoRetry(startFailures)
        val delayMillis = RecoveryPolicy.backoffMillis(startFailures)
        _health.update {
            it.copy(
                phase = if (retry) NodePhase.DEGRADED else NodePhase.FAILED,
                lastErrorCode = code,
                lastErrorMessage = message,
                consecutiveFailures = startFailures,
                restarts = restarts,
                nextRetryAtMillis =
                    if (retry) System.currentTimeMillis() + delayMillis else null,
            )
        }
        if (retry) scheduleRetry(delayMillis, coroutineContext[Job])
    }

    private fun scheduleRetry(delayMillis: Long, caller: Job?) {
        // A retry rescheduling itself must not cancel its own coroutine. Any
        // other pending retry is superseded.
        if (retryJob !== caller) retryJob?.cancel()
        retryJob =
            scope.launch {
                delay(delayMillis)
                if (!hasHolders()) return@launch
                startMutex.withLock {
                    if (handle == 0L) startLocked()
                }
            }
    }

    /**
     * Restarts a runtime that stopped answering status calls. Recovery is
     * coalesced: at most one restart runs at a time, and the start path keeps
     * its own bounded retry budget. The recovery budget is separate so a
     * persistent status failure cannot loop forever.
     */
    private fun scheduleRecovery(code: String, message: String) {
        if (recoveryJob?.isActive == true) return
        recoveryJob =
            scope.launch {
                syncMutex.withLock {
                    startMutex.withLock {
                        if (handle == 0L) return@withLock
                        restarts += 1
                        _health.update {
                            it.copy(
                                phase = NodePhase.DEGRADED,
                                lastErrorCode = code,
                                lastErrorMessage = message,
                                restarts = restarts,
                            )
                        }
                        stopLocked()
                        startLocked()
                    }
                }
            }
    }

    /** Explicit restart for the management UI. Resets the retry budget. */
    suspend fun restart(): Boolean =
        syncMutex.withLock {
            startMutex.withLock {
                retryJob?.cancel()
                retryJob = null
                recoveryJob?.cancel()
                recoveryJob = null
                startFailures = 0
                statusFailures = 0
                recoveries = 0
                healthyStatusReads = 0
                if (handle != 0L) {
                    restarts += 1
                    stopLocked()
                }
                startLocked()
            }
        }

    private suspend fun stopLocked() {
        // A stop must complete even when the caller is cancelled (idle stop,
        // restart, recovery). Otherwise the native runtime keeps the directory
        // lock and the Kotlin handle is already gone.
        withContext(NonCancellable) {
            val current = handle
            handle = 0L
            retryJob?.cancel()
            retryJob = null
            pollJob?.cancel()
            pollJob = null
            if (current != 0L) {
                withContext(Dispatchers.IO) {
                    runCatching { native(HarmionNative.stop(current)) }
                }
            }
            _snapshot.value = null
            _health.update {
                NodeHealth(
                    phase = NodePhase.STOPPED,
                    restarts = restarts,
                    lastHealthyAtMillis = it.lastHealthyAtMillis,
                )
            }
        }
    }

    /** Stops the runtime even while the UI is still open. */
    suspend fun stop() = startMutex.withLock { stopLocked() }

    suspend fun refreshStatus(): RuntimeSnapshot? =
        withContext(Dispatchers.IO) {
            val current = handle
            if (current == 0L) {
                _snapshot.value = null
                return@withContext null
            }
            val reply = runCatching { native(HarmionNative.status(current)) }.getOrNull()
            // A stop or restart may have replaced the handle while the call was
            // in flight; its answer no longer describes this runtime.
            if (handle != current) return@withContext null
            if (reply == null) {
                onStatusFailure("bridge", "status call failed", current)
                return@withContext _snapshot.value
            }
            if (!reply.ok) {
                if (reply.code == "unknown_handle") {
                    // The native registry lost the handle. Recover immediately
                    // instead of waiting for the status-failure threshold.
                    recoverAfterHandleProblem(reply.code, reply.message, current)
                } else {
                    onStatusFailure(reply.code.ifEmpty { "status" }, reply.message, current)
                }
                return@withContext _snapshot.value
            }
            val snapshot = RuntimeSnapshot.fromJson(reply.json)
            if (!snapshot.running) {
                onStatusFailure("stopped", "runtime stopped unexpectedly", current)
                return@withContext _snapshot.value
            }
            statusFailures = 0
            healthyStatusReads += 1
            if (healthyStatusReads >= RecoveryPolicy.STABLE_STATUS_READS) {
                // A successful recovery is only considered stable after a few
                // reads, so a flapping runtime still consumes the budget.
                recoveries = 0
            }
            _snapshot.value = snapshot
            if (_health.value.phase != NodePhase.RUNNING) {
                _health.update {
                    it.copy(
                        phase = NodePhase.RUNNING,
                        lastErrorCode = null,
                        lastErrorMessage = null,
                        consecutiveFailures = 0,
                        nextRetryAtMillis = null,
                        lastHealthyAtMillis = System.currentTimeMillis(),
                    )
                }
            }
            snapshot
        }

    private fun onStatusFailure(code: String, message: String, expectedHandle: Long) {
        statusFailures += 1
        if (!RecoveryPolicy.shouldRestartAfterStatusFailures(statusFailures)) return
        statusFailures = 0
        recoverAfterHandleProblem(code, message, expectedHandle)
    }

    /**
     * The runtime stopped answering or its handle disappeared. Cancel polling,
     * publish DEGRADED, and start the coalesced restart path. The recovery
     * budget prevents a runtime whose status is permanently broken from
     * restarting forever; after the budget the UI offers an explicit retry.
     */
    private fun recoverAfterHandleProblem(
        code: String,
        message: String,
        expectedHandle: Long,
    ) {
        // A stale reply for a handle that a restart already replaced must not
        // touch the new runtime.
        if (handle != expectedHandle) return
        if (handle == 0L) return
        if (_health.value.phase == NodePhase.FAILED) return
        if (recoveryJob?.isActive == true) return
        pollJob?.cancel()
        _snapshot.value = null
        recoveries += 1
        if (!RecoveryPolicy.shouldRecover(recoveries)) {
            _health.update {
                it.copy(
                    phase = NodePhase.FAILED,
                    lastErrorCode = code,
                    lastErrorMessage = message,
                    nextRetryAtMillis = null,
                )
            }
            return
        }
        _health.update {
            it.copy(
                phase = NodePhase.DEGRADED,
                lastErrorCode = code,
                lastErrorMessage = message,
                restarts = restarts,
            )
        }
        scheduleRecovery(code, message)
    }

    /**
     * Manual sync. [force] is only set after the user explicitly confirmed
     * ignoring the scheduling policy for this one round; the policy gate is
     * temporarily opened and restored afterwards. Background paths never use it.
     */
    suspend fun syncNow(force: Boolean = false): JSONObject =
        syncMutex.withLock {
            withContext(Dispatchers.IO) {
                if (!force) {
                    // A non-forced "sync now" must not bypass the scheduling
                    // policy by accident; only the confirmed path uses syncNow.
                    return@withContext syncWithRecovery(force = false) {
                        native(HarmionNative.syncGated(it)).require()
                    }
                }
                applyPolicy(PolicyDecision.Allowed)
                try {
                    syncWithRecovery(force = true) {
                        native(HarmionNative.syncNow(it)).require()
                    }
                } finally {
                    applyPolicy(policy.evaluate())
                }
            }
        }

    /** Background sync that still obeys the host policy. */
    suspend fun syncGated(): JSONObject =
        syncMutex.withLock {
            withContext(Dispatchers.IO) {
                syncWithRecovery(force = false) {
                    native(HarmionNative.syncGated(it)).require()
                }
            }
        }

    /**
     * Runs one native call and retries once when the runtime lost its handle.
     * This is the common case after the process was killed or the native
     * registry was reset: the node directory is still valid, so a fresh start
     * can recover without user action.
     */
    private suspend fun syncWithRecovery(
        force: Boolean,
        call: (Long) -> JSONObject,
    ): JSONObject {
        var current = ensureHandle()
        if (force) applyPolicy(PolicyDecision.Allowed)
        return try {
            call(current)
        } catch (error: NativeFailure) {
            if (error.code != "unknown_handle" && error.code != "not_running") throw error
            // Do not clobber a handle a concurrent restart already installed.
            if (handle == current) handle = 0L
            current = if (handle == 0L) ensureHandle() else handle
            if (force) applyPolicy(PolicyDecision.Allowed)
            call(current)
        }
    }

    fun requestSync(trigger: String) {
        val current = handle
        if (current == 0L) return
        val reply = runCatching { native(HarmionNative.requestSync(current, trigger)) }.getOrNull()
        if (reply != null && !reply.ok && reply.code == "unknown_handle") {
            recoverAfterHandleProblem(reply.code, reply.message, current)
        }
    }

    fun applyPolicy(decision: PolicyDecision) {
        val previous = policyDecision
        policyDecision = decision
        val current = handle
        if (current == 0L) return
        // Re-sending an unchanged policy still makes the runtime request a
        // network-return pass; skip it so battery/capability callbacks do not
        // become an alternate sync trigger.
        if (decision == previous) return
        val reason =
            if (decision.permitted) {
                ""
            } else {
                JSONObject()
                    .put("code", decision.code ?: "policy")
                    .put("message", decision.message ?: "")
                    .toString()
            }
        val reply =
            runCatching {
                native(HarmionNative.setSyncPolicy(current, decision.permitted, reason))
            }.getOrNull()
        if (reply == null || !reply.ok) {
            // Retry the same decision next time instead of mistaking the failed
            // update for an already-applied gate.
            policyDecision = previous
            android.util.Log.w("Harmion", "sync policy update failed: ${reply?.message ?: "bridge"}")
        }
    }

    /** Re-evaluates the policy and applies it to a running runtime. */
    fun refreshPolicy() {
        applyPolicy(policy.evaluate())
    }

    fun settings(): SyncSettings = policyStore.load()

    fun saveSettings(settings: SyncSettings) {
        val previous = policyStore.load()
        policyStore.save(settings)
        refreshPolicy()
        // The runtime captures sync_seconds when it starts. Restart it when the
        // interval or automatic-sync switch changes so that re-enabling auto
        // sync actually installs the scheduler instead of waiting for an app
        // restart.
        if (previous.syncSeconds() == settings.syncSeconds()) return
        scope.launch {
            // Restart even if a previous settings restart already stopped the
            // runtime: startLocked() loads the latest settings.
            if (!restart()) {
                android.util.Log.w("Harmion", "node restart after sync settings change failed")
            }
        }
    }

    /** Raw status JSON used by the bound service; errors keep their code. */
    suspend fun statusJson(): JSONObject =
        withContext(Dispatchers.IO) {
            if (!isInitialized) {
                return@withContext JSONObject().put("ok", true).put("running", false)
                    .put("membership", "uninitialized")
            }
            val current = handle
            if (current == 0L) {
                return@withContext JSONObject().put("ok", true).put("running", false)
                    .put("membership", "stopped")
            }
            val reply =
                runCatching { native(HarmionNative.status(current)) }.getOrNull()
                    ?: return@withContext JSONObject()
                        .put("ok", false)
                        .put("running", false)
                        .put("membership", "unknown")
                        .put(
                            "error",
                            JSONObject()
                                .put("code", "bridge")
                                .put("message", "status call failed"),
                        )
            if (!reply.ok && reply.code == "unknown_handle") {
                recoverAfterHandleProblem(reply.code, reply.message, current)
            }
            reply.json
        }

    fun nodeConnection(): NodeConnection? =
        runCatching {
            val connection =
                native(HarmionNative.connection(nodeRoot.path)).require()
                    .getJSONObject("connection")
            nodeConnection(connection)
        }.getOrNull()

    /** Derives the OpenSSH public key and fingerprint for an Ed25519 seed. */
    suspend fun ownerPublicKey(seedHex: String): JSONObject =
        withContext(Dispatchers.IO) { native(HarmionNative.ownerPublicKey(seedHex)).require() }

    /** Signs an owner statement (hex) and returns an armored SSHSIG. */
    suspend fun ownerSign(seedHex: String, statementHex: String): JSONObject =
        withContext(Dispatchers.IO) {
            native(HarmionNative.ownerSign(seedHex, statementHex)).require()
        }

    /**
     * Enrolls the first owner key through the running node. Enrollment is
     * host-only and requires the runtime to own the directory lock.
     */
    suspend fun enrollOwner(publicKey: String, label: String): JSONObject {
        acquire()
        try {
            if (!ensureStarted()) throw NativeFailure("not_running", "node is not running")
            return withContext(Dispatchers.IO) {
                native(HarmionNative.ownerEnroll(handle, publicKey, label)).require()
            }
        } finally {
            release()
        }
    }

    fun adminClient(): HarmionAdminClient {
        val connection = nodeConnection() ?: throw NativeFailure("not_initialized", "node is not initialized")
        val invoke: (String, ByteArray, String, String) -> JSONObject = { operation, body, challengeHex, signature ->
            val current = handle
            if (current == 0L) throw HarmionException("not_running", "node is not running")
            try {
                native(HarmionNative.manage(current, operation, Hex.encode(body), challengeHex, signature))
                    .require()
                    .getJSONObject("response")
            } catch (error: NativeFailure) {
                throw HarmionException(
                    error.code,
                    error.message ?: "",
                    apiCode = error.apiCode,
                    httpStatus = error.httpStatus,
                )
            }
        }
        return HarmionAdminClient.connect(connection, invoke)
    }

    suspend fun shutdown() {
        retryJob?.cancel()
        retryJob = null
        recoveryJob?.cancel()
        recoveryJob = null
        scope.launch {
            runCatchingCancellable {
                syncMutex.withLock { startMutex.withLock { stopLocked() } }
            }
        }.join()
    }

    private suspend fun ensureHandle(): Long {
        if (handle != 0L) return handle
        if (!ensureStarted()) throw NativeFailure("not_running", "node is not running")
        return handle
    }

    private fun startPolling() {
        if (pollJob?.isActive == true) return
        pollJob =
            scope.launch {
                var lastSnapshot: RuntimeSnapshot? = null
                var unchangedPolls = 0
                while (isActive && handle != 0L) {
                    val snapshot = runCatchingCancellable { refreshStatus() }.getOrNull()
                    if (snapshot == lastSnapshot) {
                        unchangedPolls =
                            (unchangedPolls + 1).coerceAtMost(StatusPolling.IDLE_POLLS_BEFORE_MAX)
                    } else {
                        lastSnapshot = snapshot
                        unchangedPolls = 0
                    }
                    delay(StatusPolling.delayMillis(snapshot, _health.value.phase, unchangedPolls))
                }
            }
    }

    private fun startOptions(
        settings: SyncSettings,
        useIroh: Boolean,
        peerListen: String? = null,
        decision: PolicyDecision = PolicyDecision.Allowed,
    ): String =
        JSONObject()
            .apply {
                put("use_iroh", useIroh)
                put("public_lookup", useIroh)
                put("sync_seconds", settings.syncSeconds())
                put("worker_threads", 2)
                if (!decision.permitted) {
                    put("sync_blocked_code", decision.code ?: "policy")
                    decision.message?.let { put("sync_blocked_message", it) }
                }
                if (!useIroh) {
                    put("peer_listen", peerListen ?: "127.0.0.1:0")
                }
            }
            .toString()

    private fun localPeerAddress(): String {
        val connectivity = application.getSystemService(ConnectivityManager::class.java)
        val properties: LinkProperties? =
            connectivity.activeNetwork?.let(connectivity::getLinkProperties)
        val address =
            properties?.linkAddresses?.firstOrNull { it.address is Inet4Address }?.address
        return address?.hostAddress?.let { "$it:0" } ?: "127.0.0.1:0"
    }

    private companion object {
        const val IDLE_STOP_MILLIS = 30_000L
        const val WORKER_IDLE_STOP_MILLIS = 5_000L
    }
}
