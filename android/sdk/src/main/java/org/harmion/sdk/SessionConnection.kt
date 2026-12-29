package org.harmion.sdk

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply

internal data class CheckedAuthorization(val connection: NodeConnection, val stored: StoredCredentials)

private const val EXPIRY_SKEW_MILLIS = 60 * 1000L

/**
 * Process-wide refresh serialization per authorization identity.
 *
 * Separate [HarmionSession] instances can share one [TokenStore]. The node
 * rotates refresh tokens on every use, so two sessions refreshing concurrently
 * would consume the same token twice and lose one replacement. The mutex is
 * keyed by the non-secret identity (cluster, node, client), not per session.
 */
internal object RefreshCoordinator {
    private val mutexes = ConcurrentHashMap<AuthorizationIdentity, Mutex>()

    suspend fun <T> withLock(identity: AuthorizationIdentity, block: suspend () -> T): T =
        mutexes.computeIfAbsent(identity) { Mutex() }.withLock { block() }
}

internal fun HarmionSession.ensureRunning() {
    if (handle.get() == HarmionSession.CLOSED_HANDLE) {
        throw HarmionException("node_unavailable", "the Harmion node could not start")
    }
    val running =
        try {
            node.ensureRunning()
        } catch (error: HarmionException) {
            if (error.invalidatesConnectionCache()) clearConnectionCache()
            throw error
        }
    if (!running) {
        clearConnectionCache()
        throw HarmionException("node_unavailable", "the Harmion node could not start")
    }
}

/** The runtime reports running slightly before discovery is published. */
internal suspend fun HarmionSession.awaitConnection(): NodeConnection {
    if (handle.get() == HarmionSession.CLOSED_HANDLE) {
        throw HarmionException("node_unavailable", "the Harmion session is closed")
    }
    cachedConnection()?.let { return it }
    var last: HarmionException? = null
    repeat(6) {
        if (handle.get() == HarmionSession.CLOSED_HANDLE) {
            throw HarmionException("node_unavailable", "the Harmion session is closed")
        }
        try {
            val connection = node.connectionInfo()
            cacheConnection(connection)
            return cachedConnection() ?: connection
        } catch (error: HarmionException) {
            last = error
            clearConnectionCache()
            delay(600)
        }
    }
    throw HarmionException(
        "node_unavailable",
        last?.message ?: "node discovery is not ready",
        last,
    )
}

// All authorization/handle transitions below run on IO with sessionMutex held.
internal suspend fun HarmionSession.checkedAuthorization(
    expected: AuthorizationIdentity? = null,
): CheckedAuthorization {
    val connection = awaitConnection()
    val stored = checkedCredentials(expected)
    if (!stored.identity().matches(connection)) {
        throw HarmionException("not_authorized", "the authorization belongs to another node or cluster")
    }
    val active = credentials
    if (active != stored) {
        // Same identity with a different token: don't use a stale cached native handle.
        invalidate()
        credentials = stored
    }
    return CheckedAuthorization(connection, stored)
}

private fun HarmionSession.checkedCredentials(expected: AuthorizationIdentity?): StoredCredentials {
    val stored = store.load() ?: throw HarmionException("not_authorized", "call authorize() first")
    val identity = stored.identity()
    val active = credentials
    if ((expected != null && expected != identity) || (active != null && active.identity() != identity)) {
        throw HarmionException("not_authorized", "the authorization identity changed")
    }
    return stored
}

internal suspend fun HarmionSession.readyAuthorization(
    expected: AuthorizationIdentity?,
): CheckedAuthorization {
    val auth = checkedAuthorization(expected)
    return if (System.currentTimeMillis() >= auth.stored.expiresAtMillis - EXPIRY_SKEW_MILLIS) {
        refresh(auth)
    } else {
        auth
    }
}

internal suspend fun <T> HarmionSession.authed(
    expected: AuthorizationIdentity? = null,
    block: (Long) -> T,
): T = serialized { callAuthorized(expected, block) }

// Caller holds sessionMutex (including authorize's credential replacement).
internal suspend fun <T> HarmionSession.callAuthorized(
    expected: AuthorizationIdentity?,
    block: (Long) -> T,
): T {
    ensureRunning()
    return try {
        val first = readyAuthorization(expected)
        currentCoroutineContext().ensureActive()
        try {
            block(ensureHandle(first))
        } catch (error: HarmionException) {
            if (error.code != "http_401") throw error
            val second = refreshAfterFailure(first.stored.identity(), first.stored.accessToken)
            currentCoroutineContext().ensureActive()
            block(ensureHandle(second))
        }
    } catch (error: HarmionException) {
        if (error.invalidatesConnectionCache()) clearConnectionCache()
        throw error
    }
}

internal fun HarmionSession.connect(auth: CheckedAuthorization): Long =
    try {
        nativeReply(
            bridge.connectWithClient(
                auth.connection.discoveryJson(),
                auth.stored.accessToken,
                auth.stored.identity().clientId,
            ),
        ) { it.getLong("handle") }
    } catch (error: HarmionException) {
        if (error.invalidatesConnectionCache()) clearConnectionCache()
        throw error
    }

private fun HarmionSession.ensureHandle(auth: CheckedAuthorization): Long {
    if (handleConnection != auth.connection) invalidate()
    val existing = handle.get()
    if (existing == HarmionSession.CLOSED_HANDLE) {
        throw HarmionException("node_unavailable", "the Harmion session is closed")
    }
    if (existing != 0L) return existing
    val opened = connect(auth)
    if (!handle.compareAndSet(0L, opened)) {
        HarmionNative.close(opened)
        throw HarmionException("node_unavailable", "the Harmion session is closed")
    }
    handleConnection = auth.connection
    return opened
}

/** Reuse the winner's credentials when a subscription raced another refresh. */
internal suspend fun HarmionSession.refreshAfterFailure(
    expected: AuthorizationIdentity,
    failedAccess: String,
): CheckedAuthorization {
    val auth = checkedAuthorization(expected)
    if (auth.stored.accessToken != failedAccess) return auth
    invalidate()
    return refresh(auth)
}

private suspend fun HarmionSession.refresh(auth: CheckedAuthorization): CheckedAuthorization {
    currentCoroutineContext().ensureActive()
    // The server rotates the refresh token. Don't lose its replacement to cancellation.
    return withContext(NonCancellable) {
        val identity = auth.stored.identity()
        RefreshCoordinator.withLock(identity) {
            // Always reload before refreshing: another session sharing the
            // TokenStore may already have rotated the refresh token.
            val latest = checkedCredentials(identity)
            if (latest.accessToken != auth.stored.accessToken) {
                adoptCredentials(latest)
                return@withLock CheckedAuthorization(auth.connection, latest)
            }
            clearConnectionCache()
            val connection = auth.connection
            val reply = nativeReply(
                bridge.tokenRefresh(
                    connection.discoveryJson(),
                    latest.clientId,
                    latest.refreshToken,
                ),
            ) { it }
            // A concurrent authorize() or another writer may have replaced the
            // credentials while the refresh call was in flight. Adopt the newer
            // value instead of overwriting it with this older response.
            val current = checkedCredentials(identity)
            if (current != latest) {
                adoptCredentials(current)
                return@withLock CheckedAuthorization(connection, current)
            }
            val refreshed = latest.copy(
                accessToken = reply.getString("access_token"),
                refreshToken = reply.getString("refresh_token"),
                expiresAtMillis =
                    System.currentTimeMillis() + reply.optLong("expires_in", 600L) * 1000L,
                scope = reply.optString("scope", latest.scope),
            )
            installCredentials(refreshed)
            CheckedAuthorization(connection, checkedCredentials(identity))
        }
    }
}

private fun HarmionSession.adoptCredentials(stored: StoredCredentials) {
    invalidate()
    clearConnectionCache()
    credentials = stored
}

internal fun HarmionSession.installCredentials(stored: StoredCredentials) {
    store.save(stored)
    invalidate()
    clearConnectionCache()
    credentials = stored
}

private fun HarmionSession.invalidate() {
    val previous = handle.getAndUpdate { if (it == HarmionSession.CLOSED_HANDLE) HarmionSession.CLOSED_HANDLE else 0L }
    if (previous > 0L) bridge.close(previous)
    handleConnection = null
}

internal fun HarmionException.invalidatesConnectionCache(): Boolean =
    code.startsWith("http_5") || code in CONNECTION_CACHE_INVALIDATING_CODES

private val CONNECTION_CACHE_INVALIDATING_CODES = setOf(
    "transport",
    "io",
    "timeout",
    "node_unavailable",
    "node_untrusted",
    "not_authorized",
    "invalid_connection",
    "invalid_discovery",
    "http_401",
    "http_503",
    "oauth_invalid_grant",
    "reauthorize",
    "bridge",
)
