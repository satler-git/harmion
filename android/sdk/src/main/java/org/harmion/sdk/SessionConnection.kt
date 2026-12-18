package org.harmion.sdk

import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply

internal data class CheckedAuthorization(val connection: NodeConnection, val stored: StoredCredentials)

private const val EXPIRY_SKEW_MILLIS = 60 * 1000L

internal fun HarmionSession.ensureRunning() {
    if (handle.get() == HarmionSession.CLOSED_HANDLE || !node.ensureRunning()) {
        throw HarmionException("node_unavailable", "the Harmion node could not start")
    }
}

/** The runtime reports running slightly before discovery is published. */
internal suspend fun HarmionSession.awaitConnection(): NodeConnection {
    var last: HarmionException? = null
    repeat(6) {
        if (handle.get() == HarmionSession.CLOSED_HANDLE) {
            throw HarmionException("node_unavailable", "the Harmion session is closed")
        }
        try {
            return node.connectionInfo()
        } catch (error: HarmionException) {
            last = error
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
    val first = readyAuthorization(expected)
    currentCoroutineContext().ensureActive()
    return try {
        block(ensureHandle(first))
    } catch (error: HarmionException) {
        if (error.code != "http_401") throw error
        val second = refreshAfterFailure(first.stored.identity(), first.stored.accessToken)
        currentCoroutineContext().ensureActive()
        block(ensureHandle(second))
    }
}

internal fun HarmionSession.connect(auth: CheckedAuthorization): Long =
    nativeReply(
        HarmionNative.connectWithClient(
            auth.connection.discoveryJson(),
            auth.stored.accessToken,
            auth.stored.identity().clientId,
        ),
    ) { it.getLong("handle") }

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
        val stored = auth.stored
        val connection = auth.connection
        val origin = connection.oauthOrigin
            ?: throw HarmionException("not_authorized", "the node has no OAuth origin")
        val root = connection.oauthRoot
            ?: throw HarmionException("not_authorized", "the node has no OAuth trust root")
        val reply = nativeReply(
            HarmionNative.oauthRefresh(origin, root.toHex(), stored.clientId, stored.refreshToken),
        ) { it }
        val current = checkedAuthorization(stored.identity())
        if (current.stored != stored) return@withContext current
        val refreshed = stored.copy(
            accessToken = reply.getString("access_token"),
            refreshToken = reply.getString("refresh_token"),
            expiresAtMillis =
                System.currentTimeMillis() + reply.optLong("expires_in", 600L) * 1000L,
            scope = reply.optString("scope", stored.scope),
        )
        installCredentials(refreshed)
        current.copy(stored = checkedCredentials(stored.identity()))
    }
}

internal fun HarmionSession.installCredentials(stored: StoredCredentials) {
    store.save(stored)
    invalidate()
    credentials = stored
}

private fun HarmionSession.invalidate() {
    val previous = handle.getAndUpdate { if (it == HarmionSession.CLOSED_HANDLE) HarmionSession.CLOSED_HANDLE else 0L }
    if (previous > 0L) HarmionNative.close(previous)
    handleConnection = null
}
