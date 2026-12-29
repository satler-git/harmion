package org.harmion.sdk

import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionRefreshTest {
    private val cluster = "cluster"
    private val nodeId = "node"
    private val clientId = "client"
    private val identity = AuthorizationIdentity(cluster, nodeId, clientId)
    private val connection =
        NodeConnection(
            endpoint = "127.0.0.1:1111",
            certificate = byteArrayOf(1, 2, 3),
            nodeId = nodeId,
            clusterId = cluster,
        )

    private fun credentials() =
        StoredCredentials(
            nodeId = nodeId,
            clusterId = cluster,
            clientId = clientId,
            accessToken = "old-access",
            refreshToken = "refresh-1",
            expiresAtMillis = System.currentTimeMillis() + 3_600_000L,
            scope = "read",
        )

    @Test
    fun twoSessionsHitting401TogetherRefreshTheRotatedTokenOnce() = runBlocking {
        val store = SharedStore(credentials())
        val bridge = RefreshBridge()
        val sessionA = HarmionSession("/tmp/cache", FakeNode(connection), store, bridge)
        val sessionB = HarmionSession("/tmp/cache", FakeNode(connection), store, bridge)

        val (first, second) =
            withTimeout(5_000L) {
                coroutineScope {
                    val a = async(Dispatchers.Default) { sessionA.hasReadAllGrant() }
                    val b = async(Dispatchers.Default) { sessionB.hasReadAllGrant() }
                    a.await() to b.await()
                }
            }

        assertTrue(first)
        assertTrue(second)
        assertEquals(1, bridge.refreshCalls.get())
        assertEquals(listOf("refresh-1"), bridge.refreshTokens.toList())
        assertEquals(1, store.saveCalls)
        assertEquals("new-access", store.load()?.accessToken)
        assertEquals("new-refresh", store.load()?.refreshToken)
        assertEquals(2, bridge.connectedTokens.count { it == "old-access" })
        assertEquals(2, bridge.connectedTokens.count { it == "new-access" })
        sessionA.close()
        sessionB.close()
    }

    private class SharedStore(start: StoredCredentials?) : CredentialStore {
        private val lock = Any()
        private var stored = start
        var saveCalls = 0
            private set

        override fun load(): StoredCredentials? = synchronized(lock) { stored }

        override fun save(credentials: StoredCredentials) {
            synchronized(lock) {
                stored = credentials
                saveCalls++
            }
        }

        override fun clear() {
            synchronized(lock) { stored = null }
        }

        override fun loadPendingApproval(): PendingApproval? = null

        override fun savePendingApproval(pending: PendingApproval) = Unit

        override fun clearPendingApproval() = Unit
    }

    private class FakeNode(private val connection: NodeConnection) : NodeControl {
        override fun connectionInfo(): NodeConnection = connection

        override fun status(): NodeStatus =
            NodeStatus(
                running = true,
                clusterId = connection.clusterId,
                nodeId = connection.nodeId,
                membership = "member",
                peers = 0,
                syncEnabled = true,
                syncPermitted = true,
                syncBlockedCode = null,
                syncBlockedMessage = null,
                lastSuccessAtMicros = null,
                lastError = null,
            )

        override fun ensureRunning(): Boolean = true

        override fun releaseNode() = Unit

        override fun requestSync() = Unit

        override fun nodeSummary(): JSONObject = JSONObject()

        override fun registerCaller(connectionId: String, requestSecret: String): Boolean = true

        override fun beginApproval(connectionId: String, requestSecret: String): String = "token"

        override fun launchApproval(connectionId: String, token: String) = Unit

        override fun close() = Unit
    }

    private class RefreshBridge : SessionBridge {
        val refreshCalls = AtomicInteger()
        val refreshTokens = Collections.synchronizedList(mutableListOf<String>())
        val connectedTokens = Collections.synchronizedList(mutableListOf<String>())
        private val handles = AtomicLong()
        private val handleTokens = ConcurrentHashMap<Long, String>()
        private val unauthorized = CountDownLatch(2)

        override fun connectWithClient(connection: String, credential: String, clientId: String): String {
            val handle = handles.incrementAndGet()
            handleTokens[handle] = credential
            connectedTokens += credential
            return """{"ok":true,"handle":$handle}"""
        }

        override fun close(handle: Long): String = """{"ok":true}"""

        override fun callRaw(handle: Long, operation: String, bodyHex: String): String {
            if (handleTokens[handle] == "old-access") {
                unauthorized.countDown()
                throw HarmionException("http_401", "access token expired")
            }
            return """{"ok":true,"response":{"read":{"type":"all"},"write":{"type":"all"}}}"""
        }

        override fun tokenRefresh(connection: String, clientId: String, refreshToken: String): String {
            refreshCalls.incrementAndGet()
            refreshTokens += refreshToken
            // Hold the first refresh until both sessions have observed their
            // 401, so the race is deterministic rather than timing-dependent.
            if (!unauthorized.await(2, TimeUnit.SECONDS)) {
                return """{"ok":false,"error":{"code":"oauth_invalid_grant","message":"race setup failed"}}"""
            }
            return """{"ok":true,"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600}"""
        }

        override fun subscribe(handle: Long, condition: String): String =
            """{"ok":true,"subscription":1}"""

        override fun subscriptionNext(handle: Long, subscription: Long): String =
            """{"ok":true,"kind":"idle"}"""

        override fun unsubscribe(handle: Long, subscription: Long): String = """{"ok":true}"""

        override fun cacheOpen(directory: String, principal: String, condition: String): String =
            """{"ok":true,"cache":10,"state":"ready","saved_at_micros":1,"items":{}}"""

        override fun cacheSubscribe(handle: Long, cache: Long): String = """{"ok":true,"resumed":false}"""

        override fun cacheNext(handle: Long, cache: Long): String = """{"ok":true,"kind":"idle"}"""

        override fun cacheClose(handle: Long, cache: Long): String = """{"ok":true}"""
    }
}
