package org.harmion.sdk

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AdminClientTest {
    private val connection =
        NodeConnection(
            endpoint = "127.0.0.1:1",
            certificate = byteArrayOf(1),
            nodeId = "node",
            clusterId = "cluster",
        )

    private class Capture {
        var operation: String = ""
        var body: JSONObject = JSONObject()
    }

    private fun admin(capture: Capture): HarmionAdminClient =
        HarmionAdminClient.connect(connection) { operation, body, _, _ ->
            capture.operation = operation
            capture.body =
                if (body.isEmpty()) JSONObject() else JSONObject(String(body, Charsets.UTF_8))
            JSONObject().put("ok", true)
        }

    @Test
    fun connectApprovalCarriesReplaceAndExpectedManifestDigests() {
        val capture = Capture()
        val digest = "ab".repeat(32)

        admin(capture).decideConnection(
            connectionId = "c1",
            allow = true,
            replace = true,
            expiresAt = "1234",
            expectedManifestDigests = mapOf("wiki/outline" to digest),
        )

        assertEquals("connect-approve", capture.operation)
        assertEquals("c1", capture.body.getString("connection_id"))
        assertTrue(capture.body.getBoolean("allow"))
        assertTrue(capture.body.getBoolean("replace"))
        assertEquals("1234", capture.body.getString("expires_at"))
        assertEquals(
            digest,
            capture.body.getJSONObject("expected_manifest_digests").getString("wiki/outline"),
        )
    }

    @Test
    fun connectApprovalOmitsExpectedDigestsWhenNotReplacing() {
        val capture = Capture()

        admin(capture).decideConnection("c1", allow = false)

        assertFalse(capture.body.getBoolean("allow"))
        assertFalse(capture.body.has("expected_manifest_digests"))
        assertFalse(capture.body.has("expires_at"))
    }

    @Test
    fun interpreterApproveAlwaysSendsExpectedManifestDigest() {
        val capture = Capture()
        val provider = "aa".repeat(32)
        val digest = "bb".repeat(32)

        admin(capture).interpreterApprove(provider, digest, replace = true)

        assertEquals("interpreter-approve", capture.operation)
        assertEquals(provider, capture.body.getString("provider_id"))
        assertEquals(digest, capture.body.getString("expected_manifest_digest"))
        assertTrue(capture.body.getBoolean("replace"))
    }

    @Test
    fun interpreterApproveRejectsMissingOrMalformedDigest() {
        for (digest in listOf("", "short", "AB".repeat(32))) {
            var failed = false
            try {
                AdminRequests.interpreterApprove("aa".repeat(32), digest)
            } catch (_: IllegalArgumentException) {
                failed = true
            }
            assertTrue("expected $digest to be rejected", failed)
        }
    }

    @Test
    fun interpreterRevokeSendsProviderId() {
        val capture = Capture()
        val provider = "cc".repeat(32)

        admin(capture).interpreterRevoke(provider)

        assertEquals("interpreter-revoke", capture.operation)
        assertEquals(provider, capture.body.getString("provider_id"))
    }

    @Test
    fun interpreterListUsesTheManagementListOperation() {
        val capture = Capture()

        admin(capture).interpreterList()

        assertEquals("interpreter-list", capture.operation)
        assertEquals(0, capture.body.length())
    }

    @Test
    fun changeGrantsCarriesPatternsAndRevocation() {
        val capture = Capture()
        val grants =
            JSONObject()
                .put("read", JSONObject().put("type", "all"))
                .put("provide_patterns", org.json.JSONArray(listOf("wiki/*")))
                .put("call_patterns", org.json.JSONArray())

        admin(capture).changeGrants("app-1", grants, revoked = true, expiresAt = "99")

        assertEquals("change-grants", capture.operation)
        assertEquals("app-1", capture.body.getString("app_id"))
        assertTrue(capture.body.getBoolean("revoked"))
        assertEquals("99", capture.body.getString("expires_at"))
        assertEquals(
            "wiki/*",
            capture.body.getJSONObject("grants").getJSONArray("provide_patterns").getString(0),
        )
    }
}
