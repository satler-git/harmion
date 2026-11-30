package org.harmion.sdk

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test

class SubscriptionCacheTest {
    @Test
    fun scopeIncludesEveryPrincipalPart() {
        val first = AuthorizationIdentity("cluster", "node", "app").scopeJson()
        val second = AuthorizationIdentity("cluster", "node", "other").scopeJson()
        assertEquals("cluster", JSONObject(first).getString("cluster_id"))
        assertEquals("node", JSONObject(first).getString("node_id"))
        assertEquals("app", JSONObject(first).getString("client_id"))
        assertNotEquals(first, second)
    }

    @Test
    fun contentsKeepOnlyContentViews() {
        val view = JSONObject().put("content", JSONObject().put("id", "a"))
        val contents = jsonContents(
            JSONObject()
                .put("a", view)
                .put("not-a-view", "value"),
        )
        assertEquals(setOf("a"), contents.keys)
        assertEquals(view, contents.getValue("a"))
    }

    @Test
    fun anEmptySnapshotIsDistinctFromUnavailable() {
        val empty = CachedSubscriptionEvent.Snapshot(emptyMap(), 1L, live = false)
        assertEquals(emptyMap<String, JSONObject>(), empty.items)
        assertEquals(false, empty.live)
        assertEquals("Unavailable", CachedSubscriptionEvent.Unavailable.toString())
    }
}
