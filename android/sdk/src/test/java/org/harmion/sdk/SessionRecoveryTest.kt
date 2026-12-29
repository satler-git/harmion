package org.harmion.sdk

import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class SessionRecoveryTest {
    private val cluster = "cluster"
    private val nodeId = "node"
    private val clientId = "client"
    private val identity = AuthorizationIdentity(cluster, nodeId, clientId)
    private val firstConnection =
        NodeConnection(
            endpoint = "127.0.0.1:1111",
            certificate = byteArrayOf(1, 2, 3),
            nodeId = nodeId,
            clusterId = cluster,
        )
    private val restartedConnection =
        NodeConnection(
            endpoint = "127.0.0.1:2222",
            certificate = byteArrayOf(4, 5, 6),
            nodeId = nodeId,
            clusterId = cluster,
        )

    private fun credentials(access: String = "old-access") =
        StoredCredentials(
            nodeId = nodeId,
            clusterId = cluster,
            clientId = clientId,
            accessToken = access,
            refreshToken = "refresh",
            expiresAtMillis = System.currentTimeMillis() + 3_600_000L,
            scope = "read",
        )

    private fun ok(body: String = ""): String =
        if (body.isEmpty()) """{"ok":true}""" else """{"ok":true,$body}"""

    @Test
    fun subscription401RefreshesAndContinuesWithoutReauthorize() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        bridge.subscriptionReplies.addAll(listOf(
            HarmionException("http_401", "expired"),
            ok(""""kind":"snapshot_end","contents":{}"""),
        ))
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        val event =
            withTimeout(2_000L) {
                session.observe(captureCondition(), identity).first()
            }
        assertTrue(event is SubscriptionEvent.SnapshotEnd)
        assertEquals(1, bridge.refreshCalls)
        assertEquals(listOf("old-access", "new-access"), bridge.connectedTokens)
        assertTrue(bridge.subscriptionCalls == 2)
        assertTrue(node.connectionInfoCalls > 1)
    }

    @Test
    fun subscription401RefreshFailureRequiresReauthorization() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        bridge.refreshFails = true
        bridge.subscriptionReplies += HarmionException("http_401", "expired")
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        try {
            withTimeout(2_000L) { session.observe(captureCondition(), identity).first() }
            fail("expected reauthorization")
        } catch (error: HarmionException) {
            assertEquals("reauthorize", error.code)
        }
        assertEquals(1, bridge.refreshCalls)
        assertEquals(listOf("old-access"), bridge.connectedTokens)
    }

    @Test
    fun connectionInfoIsCachedForConsecutiveCalls() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        val session = HarmionSession("/tmp/cache", node, store, bridge)

        assertTrue(session.isAuthorized())
        assertTrue(session.hasReadAllGrant())
        assertEquals(identity, session.authorizationIdentity())
        assertEquals(1, node.connectionInfoCalls)
        assertEquals(1, bridge.connectCalls.size)
    }

    @Test
    fun connectionErrorsInvalidateTheCachedConnectionAndPortChangesAreRefetched() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        val session = HarmionSession("/tmp/cache", node, store, bridge)

        assertTrue(session.isAuthorized())
        assertEquals(1, node.connectionInfoCalls)

        bridge.nextCallError = HarmionException("transport", "node restarted")
        try {
            session.hasReadAllGrant()
            fail("expected transport failure")
        } catch (error: HarmionException) {
            assertEquals("transport", error.code)
        }
        node.connection = restartedConnection

        assertTrue(session.hasReadAllGrant())
        assertEquals(2, node.connectionInfoCalls)
        assertTrue(bridge.connectCalls[0].contains(firstConnection.endpoint))
        assertTrue(bridge.connectCalls[1].contains(restartedConnection.endpoint))
        assertNotEquals(bridge.connectCalls[0], bridge.connectCalls[1])
    }

    @Test
    fun sessionCloseAndNotRunningStatusClearTheCachedConnection() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        val session = HarmionSession("/tmp/cache", node, store, bridge)

        assertTrue(session.isAuthorized())
        assertNotNull(session.cachedConnection())
        node.running = false
        session.status()
        assertNull(session.cachedConnection())

        node.running = true
        assertTrue(session.isAuthorized())
        assertNotNull(session.cachedConnection())
        session.close()
        assertNull(session.cachedConnection())
    }

    @Test
    fun cacheChunksDoNotRepeatDiscoveryOrReopenTheCache() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        repeat(34) { bridge.cacheReplies += ok(""""kind":"snapshot_chunk"""") }
        bridge.cacheReplies += ok(
            """"kind":"snapshot_end","contents":{"a":{"content":{"id":"a","body":"x","kinds":["capture"],"attributes":[]},"edit_token":"t","conflicts":[],"deletion_conflict":false}},"saved_at_micros":5""",
        )
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        val event =
            withTimeout(2_000L) {
                session.observeCached(captureCondition(), identity)
                    .first { it is CachedSubscriptionEvent.Snapshot && it.live }
            }
        assertTrue(event is CachedSubscriptionEvent.Snapshot)
        assertEquals(1, node.connectionInfoCalls)
        assertEquals(1, bridge.cacheOpenCalls)
        assertTrue("load count was ${store.loadCalls}", store.loadCalls <= 3)
    }

    @Test
    fun preloadedSnapshotReusesItsHandleWithoutAnotherCacheOpen() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        bridge.cacheReplies += ok(""""kind":"snapshot_end","contents":{},"saved_at_micros":9""")
        val view =
            JSONObject()
                .put("edit_token", "t")
                .put("conflicts", org.json.JSONArray())
                .put("deletion_conflict", false)
                .put(
                    "content",
                    JSONObject()
                        .put("id", "a")
                        .put("body", "cached")
                        .put("kinds", org.json.JSONArray(listOf("capture")))
                        .put("attributes", org.json.JSONArray()),
                )
        val preloaded =
            PreloadedSubscription(
                identity = identity,
                items = mapOf("a" to view),
                savedAtMicros = 11L,
                handle = 77L,
            )
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        val events =
            withTimeout(2_000L) {
                session.observeCached(captureCondition(), identity, preloaded).take(2).toList()
            }
        assertEquals(0, bridge.cacheOpenCalls)
        assertEquals(77L, bridge.subscribedCaches.single())
        val saved = events.first() as CachedSubscriptionEvent.Snapshot
        assertEquals("cached", saved.items.getValue("a").getJSONObject("content").getString("body"))
    }

    @Test
    fun cacheTransportErrorInvalidatesTheCachedConnection() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        bridge.cacheReplies += HarmionException("transport", "node restarted")
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        try {
            withTimeout(2_000L) {
                session.observeCached(captureCondition(), identity).first { it is CachedSubscriptionEvent.Snapshot && it.live }
            }
            fail("expected transport failure")
        } catch (error: HarmionException) {
            assertEquals("transport", error.code)
        }
        assertNull(session.cachedConnection())
        session.isAuthorized()
        assertTrue(node.connectionInfoCalls >= 2)
    }

    @Test
    fun cacheChangesPublishOnlyChangedAndRemovedIdsAndResetRestoresTheSnapshot() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        val a = """{"content":{"id":"a","body":"one","kinds":[],"attributes":[]},"edit_token":"t","conflicts":[],"deletion_conflict":false}"""
        val b = """{"content":{"id":"b","body":"two","kinds":[],"attributes":[]},"edit_token":"t","conflicts":[],"deletion_conflict":false}"""
        val c = """{"content":{"id":"c","body":"three","kinds":[],"attributes":[]},"edit_token":"t","conflicts":[],"deletion_conflict":false}"""
        val a2 = """{"content":{"id":"a","body":"one!","kinds":[],"attributes":[]},"edit_token":"t2","conflicts":[],"deletion_conflict":false}"""
        bridge.cacheReplies += ok(""""kind":"snapshot_end","contents":{"a":$a,"b":$b},"saved_at_micros":5""")
        bridge.cacheReplies += ok(
            """"kind":"changes","upserted":["a"],"removed":["b"],"contents":{"a":$a2},"saved_at_micros":6""",
        )
        bridge.cacheReplies += ok(""""kind":"reset_required"""")
        bridge.cacheReplies += ok(""""kind":"snapshot_end","contents":{"c":$c},"saved_at_micros":7""")
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        val events =
            withTimeout(2_000L) {
                session.observeCached(captureCondition(), identity).take(5).toList()
            }
        val cached = events[0] as CachedSubscriptionEvent.Snapshot
        assertTrue(!cached.live)
        val live = events[1] as CachedSubscriptionEvent.Snapshot
        assertEquals(setOf("a", "b"), live.items.keys)
        assertTrue(live.live)
        val changes = events[2] as CachedSubscriptionEvent.Changes
        assertEquals(listOf("a"), changes.changedIds)
        assertEquals(listOf("b"), changes.removedIds)
        assertEquals(setOf("a"), changes.items.keys)
        assertEquals("one!", changes.items.getValue("a").getJSONObject("content").getString("body"))
        assertEquals(6L, changes.savedAtMicros)
        assertEquals(CachedSubscriptionEvent.Refetching, events[3])
        val reset = events[4] as CachedSubscriptionEvent.Snapshot
        assertEquals(setOf("c"), reset.items.keys)
        assertTrue(reset.live)
    }

    @Test
    fun sessionCloseReleasesOpenSubscriptionHandle() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        bridge.subscriptionNextGate = CountDownLatch(1)
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        val collector =
            launch(Dispatchers.Default) {
                runCatching { session.observe(captureCondition(), identity).collect { } }
            }
        assertTrue(bridge.subscriptionNextEntered.await(2, TimeUnit.SECONDS))
        assertEquals(1, bridge.subscriptionCalls)

        session.close()

        assertEquals(listOf(1L), bridge.unsubscribed.toList())
        assertEquals(listOf(1L), bridge.closedHandles.toList())
        bridge.subscriptionNextGate?.countDown()
        collector.cancelAndJoin()
    }

    @Test
    fun sessionCloseReleasesOpenCacheHandle() = runBlocking {
        val store = FakeStore(credentials())
        val node = FakeNode(firstConnection)
        val bridge = FakeBridge()
        bridge.cacheNextGate = CountDownLatch(1)
        val session = HarmionSession("/tmp/cache", node, store, bridge)
        val collector =
            launch(Dispatchers.Default) {
                runCatching { session.observeCached(captureCondition(), identity).collect { } }
            }
        assertTrue(bridge.cacheNextEntered.await(2, TimeUnit.SECONDS))
        assertEquals(1, bridge.cacheOpenCalls)

        session.close()

        assertEquals(listOf(10L), bridge.closedCaches.toList())
        assertEquals(listOf(1L), bridge.closedHandles.toList())
        bridge.cacheNextGate?.countDown()
        collector.cancelAndJoin()
    }

    private fun captureCondition(): JSONObject =
        JSONObject().put("type", "kind").put("kind", "capture")

    private class FakeStore(private var stored: StoredCredentials?) : CredentialStore {
        var loadCalls = 0

        override fun load(): StoredCredentials? {
            loadCalls++
            return stored
        }

        override fun save(credentials: StoredCredentials) {
            stored = credentials
        }

        override fun clear() {
            stored = null
        }

        override fun loadPendingApproval(): PendingApproval? = null

        override fun savePendingApproval(pending: PendingApproval) = Unit

        override fun clearPendingApproval() = Unit
    }

    private class FakeNode(var connection: NodeConnection) : NodeControl {
        var running = true
        var connectionInfoCalls = 0

        override fun connectionInfo(): NodeConnection {
            connectionInfoCalls++
            return connection
        }

        override fun status(): NodeStatus =
            NodeStatus(
                running = running,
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

    private class FakeBridge : SessionBridge {
        var nextCallError: HarmionException? = null
        var refreshFails = false
        var refreshCalls = 0
        val connectedTokens = mutableListOf<String>()
        val connectCalls = mutableListOf<String>()
        val subscriptionReplies = ArrayDeque<Any>()
        var subscriptionCalls = 0
        val cacheReplies = ArrayDeque<Any>()
        var cacheOpenCalls = 0
        val subscribedCaches = mutableListOf<Long>()
        val unsubscribed = Collections.synchronizedList(mutableListOf<Long>())
        val closedHandles = Collections.synchronizedList(mutableListOf<Long>())
        val closedCaches = Collections.synchronizedList(mutableListOf<Long>())
        @Volatile var subscriptionNextGate: CountDownLatch? = null
        val subscriptionNextEntered = CountDownLatch(1)
        @Volatile var cacheNextGate: CountDownLatch? = null
        val cacheNextEntered = CountDownLatch(1)
        private var handles = 0L
        private var subscriptions = 0L

        override fun connectWithClient(connection: String, credential: String, clientId: String): String {
            connectedTokens += credential
            connectCalls += connection
            return """{"ok":true,"handle":${++handles}}"""
        }

        override fun close(handle: Long): String {
            closedHandles += handle
            return """{"ok":true}"""
        }

        override fun callRaw(handle: Long, operation: String, bodyHex: String): String {
            nextCallError?.let {
                nextCallError = null
                throw it
            }
            return """{"ok":true,"response":{"read":{"type":"all"},"write":{"type":"all"}}}"""
        }

        override fun tokenRefresh(connection: String, clientId: String, refreshToken: String): String {
            refreshCalls++
            if (refreshFails) {
                return """{"ok":false,"error":{"code":"oauth_invalid_grant","message":"refresh rejected"}}"""
            }
            return """{"ok":true,"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600}"""
        }

        override fun subscribe(handle: Long, condition: String): String {
            subscriptionCalls++
            return """{"ok":true,"subscription":${++subscriptions}}"""
        }

        override fun subscriptionNext(handle: Long, subscription: Long): String {
            subscriptionNextEntered.countDown()
            subscriptionNextGate?.await(2, TimeUnit.SECONDS)
            return reply(subscriptionReplies)
        }

        override fun unsubscribe(handle: Long, subscription: Long): String {
            unsubscribed += subscription
            return """{"ok":true}"""
        }

        override fun cacheOpen(directory: String, principal: String, condition: String): String {
            cacheOpenCalls++
            return """{"ok":true,"cache":10,"state":"ready","saved_at_micros":1,"items":{}}"""
        }

        override fun cacheSubscribe(handle: Long, cache: Long): String {
            subscribedCaches += cache
            return """{"ok":true,"resumed":false}"""
        }

        override fun cacheNext(handle: Long, cache: Long): String {
            cacheNextEntered.countDown()
            cacheNextGate?.await(2, TimeUnit.SECONDS)
            return reply(cacheReplies)
        }

        override fun cacheClose(handle: Long, cache: Long): String {
            closedCaches += cache
            return """{"ok":true}"""
        }

        private fun reply(queue: ArrayDeque<Any>): String {
            val next = queue.removeFirstOrNull()
            if (next == null) return """{"ok":true,"kind":"idle"}"""
            if (next is HarmionException) throw next
            return next.toString()
        }
    }
}
