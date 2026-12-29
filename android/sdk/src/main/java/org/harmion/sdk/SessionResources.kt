package org.harmion.sdk

import org.harmion.sdk.core.nativeReply

/**
 * One native client handle, subscription or cache handle owned by a session.
 *
 * The flow that opens the handle releases it when it finishes, and the session
 * also releases every handle still registered when [HarmionSession.close] runs.
 * Release is idempotent so a concurrent flow teardown and session close cannot
 * close, unsubscribe or cache-close the same native resource twice.
 */
internal class SessionResource(
    private val bridge: SessionBridge,
    private val onRelease: () -> Unit,
) {
    private val lock = Any()
    private var clientHandle = 0L
    private var subscriptionId = 0L
    private var cacheHandle = 0L
    private var released = false

    /** Attaches the connected client handle. Returns false when already released. */
    fun attachClient(handle: Long): Boolean {
        val rejected =
            synchronized(lock) {
                if (released) {
                    true
                } else {
                    clientHandle = handle
                    false
                }
            }
        if (rejected) runCatching { bridge.close(handle) }
        return !rejected
    }

    /** Attaches the subscription id returned by `subscribe`. */
    fun attachSubscription(id: Long): Boolean {
        val rejected =
            synchronized(lock) {
                if (released) {
                    true
                } else {
                    subscriptionId = id
                    false
                }
            }
        if (rejected) {
            val handle = synchronized(lock) { clientHandle }
            if (handle != 0L) runCatching { bridge.unsubscribe(handle, id) }
        }
        return !rejected
    }

    /** Attaches the cache handle returned by `cache_open`. */
    fun attachCache(handle: Long): Boolean {
        val rejected =
            synchronized(lock) {
                if (released) {
                    true
                } else {
                    cacheHandle = handle
                    false
                }
            }
        if (rejected) {
            val client = synchronized(lock) { clientHandle }
            runCatching { nativeReply(bridge.cacheClose(client, handle)) { it } }
        }
        return !rejected
    }

    /**
     * Releases the handles in the order the native side needs: unsubscribe the
     * live subscription, close the cache (passing the client when attached so
     * the cache can unsubscribe its wire subscription), then close the client.
     */
    fun release() {
        val handles =
            synchronized(lock) {
                if (released) return
                released = true
                Triple(clientHandle, subscriptionId, cacheHandle)
            }
        onRelease()
        val (client, subscription, cache) = handles
        if (subscription != 0L && client != 0L) {
            runCatching { bridge.unsubscribe(client, subscription) }
        }
        if (cache != 0L) {
            runCatching { nativeReply(bridge.cacheClose(client, cache)) { it } }
        }
        if (client != 0L) {
            runCatching { bridge.close(client) }
        }
    }
}
