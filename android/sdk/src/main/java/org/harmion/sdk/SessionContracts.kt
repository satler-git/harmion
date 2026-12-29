package org.harmion.sdk

import org.harmion.sdk.core.HarmionNative
import org.json.JSONObject

/** Control-plane operations a session needs from the bound node service. */
internal interface NodeControl : AutoCloseable {
    fun connectionInfo(): NodeConnection

    fun status(): NodeStatus

    fun ensureRunning(): Boolean

    fun releaseNode()

    fun requestSync()

    fun nodeSummary(): JSONObject

    fun registerCaller(connectionId: String, requestSecret: String): Boolean

    fun beginApproval(connectionId: String, requestSecret: String): String

    fun launchApproval(connectionId: String, token: String)
}

/** Secret storage used by a session. The production implementation is [TokenStore]. */
internal interface CredentialStore {
    fun load(): StoredCredentials?

    fun save(credentials: StoredCredentials)

    fun clear()

    fun loadPendingApproval(): PendingApproval?

    fun savePendingApproval(pending: PendingApproval)

    fun clearPendingApproval()
}

/**
 * Raw native bridge calls used by the session's authorization and subscription
 * state machine. Tests inject a fake to drive 401/refresh and cache events
 * without Android or JNI.
 */
internal interface SessionBridge {
    fun connectWithClient(connection: String, credential: String, clientId: String): String

    fun close(handle: Long): String

    fun callRaw(handle: Long, operation: String, bodyHex: String): String

    fun tokenRefresh(connection: String, clientId: String, refreshToken: String): String

    fun subscribe(handle: Long, condition: String): String

    fun subscriptionNext(handle: Long, subscription: Long): String

    fun unsubscribe(handle: Long, subscription: Long): String

    fun cacheOpen(directory: String, principal: String, condition: String): String

    fun cacheSubscribe(handle: Long, cache: Long): String

    fun cacheNext(handle: Long, cache: Long): String

    fun cacheClose(handle: Long, cache: Long): String
}

internal object NativeSessionBridge : SessionBridge {
    override fun connectWithClient(connection: String, credential: String, clientId: String): String =
        HarmionNative.connectWithClient(connection, credential, clientId)

    override fun close(handle: Long): String = HarmionNative.close(handle)

    override fun callRaw(handle: Long, operation: String, bodyHex: String): String =
        HarmionNative.callRaw(handle, operation, bodyHex)

    override fun tokenRefresh(connection: String, clientId: String, refreshToken: String): String =
        HarmionNative.tokenRefresh(connection, clientId, refreshToken)

    override fun subscribe(handle: Long, condition: String): String =
        HarmionNative.subscribe(handle, condition)

    override fun subscriptionNext(handle: Long, subscription: Long): String =
        HarmionNative.subscriptionNext(handle, subscription)

    override fun unsubscribe(handle: Long, subscription: Long): String =
        HarmionNative.unsubscribe(handle, subscription)

    override fun cacheOpen(directory: String, principal: String, condition: String): String =
        HarmionNative.cacheOpen(directory, principal, condition)

    override fun cacheSubscribe(handle: Long, cache: Long): String =
        HarmionNative.cacheSubscribe(handle, cache)

    override fun cacheNext(handle: Long, cache: Long): String =
        HarmionNative.cacheNext(handle, cache)

    override fun cacheClose(handle: Long, cache: Long): String =
        HarmionNative.cacheClose(handle, cache)
}
