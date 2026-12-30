package org.harmion.android.ui

import org.harmion.sdk.AdminRequests
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InterpreterAdminTest {
    private val digestA = "11".repeat(32)
    private val digestB = "22".repeat(32)

    private fun String.hasUnsafeChar(): Boolean =
        any { char ->
            char.isISOControl() ||
                char in '\u202A'..'\u202E' ||
                char in '\u2066'..'\u2069' ||
                char in '\u200E'..'\u200F' ||
                char == '\u061C'
        }

    private fun provider(
        id: String,
        name: String,
        status: String,
        ownerName: String? = "wiki",
        ownerId: String = "aa".repeat(32),
        digest: String = digestA,
        tombstone: Boolean = false,
    ): JSONObject =
        JSONObject()
            .put("provider_id", id)
            .put("owner_app_id", ownerId)
            .put("owner_app_name", ownerName ?: JSONObject.NULL)
            .put("name", name)
            .put("status", status)
            .put("title", "Title $name")
            .put("description", "Description")
            .put("reads", JSONArray(listOf("wiki")))
            .put("manifest_digest", digest)
            .put("connected", status == "approved")
            .put("max_concurrency", 8)
            .put("contract_version", 2)
            .put("tombstone", tombstone)

    @Test
    fun ownerNameFallsBackToShortOwnerAppId() {
        val ownerId = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        val named = provider("01", "wiki/a", "approved", ownerName = "wiki-server", ownerId = ownerId)
        val anonymous = provider("02", "wiki/b", "approved", ownerName = null, ownerId = ownerId)

        assertEquals("wiki-server", ownerDisplay(named))
        assertEquals(shortId(ownerId), ownerDisplay(anonymous))

        val view = parseInterpreterList(JSONObject().put("providers", JSONArray(listOf(anonymous)))).providers.single()
        assertEquals(shortId(ownerId), view.ownerDisplay)
        val summary = providerSummaryLines(view).joinToString("\n")
        assertTrue(summary.contains("owner: ${shortId(ownerId)} (owner_app_id: $ownerId)"))
        assertTrue(summary.contains("manifest_digest: $digestA"))
    }

    @Test
    fun interpreterListShowsAllFiveStatesAndTombstones() {
        val list =
            JSONObject()
                .put(
                    "providers",
                    JSONArray(
                        listOf(
                            provider("01", "wiki/a", "pending"),
                            provider("02", "wiki/b", "approved", digest = digestB),
                            provider("03", "wiki/c", "superseded", ownerName = null),
                            provider("04", "wiki/d", "unregistered", ownerName = null),
                            provider("05", "wiki/e", "revoked", ownerName = null, tombstone = true),
                        ),
                    ),
                )
                .put("tombstones", JSONArray(listOf("wiki/e")))

        val model = parseInterpreterList(list)
        assertEquals(5, model.providers.size)
        for (state in INTERPRETER_STATES) {
            assertEquals("state $state", 1, model.counts[state])
        }
        assertEquals(listOf("wiki/e"), model.tombstones)
        val summary = interpreterListSummary(model).joinToString("\n")
        assertTrue(summary.contains("states: pending=1 approved=1 superseded=1 unregistered=1 revoked=1"))
        assertTrue(summary.contains("tombstones: wiki/e"))
        val revoked = model.providers.last()
        assertTrue(revoked.tombstone)
        assertTrue(providerSummaryLines(revoked).joinToString("\n").contains("tombstone: true"))
        assertTrue(providerSummaryLines(revoked).joinToString("\n").contains("manifest_digest: $digestA"))
    }

    @Test
    fun expectedManifestDigestsOnlyCoverApprovedReplacementTargets() {
        val list =
            JSONObject()
                .put(
                    "providers",
                    JSONArray(
                        listOf(
                            JSONObject().put("name", "wiki/a").put("status", "approved").put("manifest_digest", "digest-a"),
                            JSONObject().put("name", "wiki/b").put("status", "pending").put("manifest_digest", "digest-b"),
                            JSONObject().put("name", "wiki/c").put("status", "approved").put("manifest_digest", "digest-c"),
                        ),
                    ),
                )

        val expected =
            expectedManifestDigests(listOf("wiki/a", "wiki/b", "wiki/missing"), list)
        assertEquals(mapOf("wiki/a" to "digest-a"), expected)
    }

    @Test
    fun connectionApprovalPlanCarriesReplacementDigestsAndProviders() {
        val connection =
            JSONObject()
                .put("connection_id", "c1")
                .put("name", "wiki-server")
                .put(
                    "grants",
                    JSONObject()
                        .put("read", JSONObject().put("type", "all"))
                        .put("provide_patterns", JSONArray(listOf("wiki/*")))
                        .put("call_patterns", JSONArray()),
                )
                .put(
                    "providers",
                    JSONArray(
                        listOf(
                            JSONObject()
                                .put("contract_version", 2)
                                .put("name", "wiki/outline")
                                .put("title", "Outline")
                                .put("reads", JSONArray(listOf("wiki"))),
                        ),
                    ),
                )
                .put("provider_replace", true)
        val list =
            JSONObject()
                .put(
                    "providers",
                    JSONArray(
                        listOf(
                            provider("01", "wiki/outline", "approved", digest = digestB),
                            provider("02", "wiki/old", "revoked", tombstone = true),
                        ),
                    ),
                )
                .put("tombstones", JSONArray(listOf("wiki/old")))

        val plan = connectionApprovalPlan(connection, list)
        assertEquals(listOf("wiki/outline"), plan.providerNames)
        assertTrue(plan.replace)
        assertEquals(mapOf("wiki/outline" to digestB), plan.expectedManifestDigests)
        assertTrue(plan.tombstonedNames.contains("wiki/old"))

        val lines = connectionProviderLines(connection).joinToString("\n")
        assertTrue(lines.contains("Provider: wiki/outline — Outline"))
        assertTrue(lines.contains("reads: wiki"))
        val grantsText = grantSummary(connection.getJSONObject("grants")).joinToString("\n")
        assertTrue(grantsText.contains("provide_patterns"))
        assertTrue(grantsText.contains("call_patterns"))
        assertFalse(grantsText.contains(CALL_WILDCARD_DELEGATION))
        assertFalse(grantsText.contains("provide_names"))
    }

    @Test
    fun approvalAndRevokeSummariesNameTombstoneEffects() {
        val approve =
            interpreterApproveSummary("p1", "wiki/a", digestA, replace = true, tombstoned = true)
        assertTrue(approve.contains("expected_manifest_digest=$digestA"))
        assertTrue(approve.contains("replace=true"))
        assertTrue(approve.contains(APPROVE_TOMBSTONE_NOTICE))
        val revoke = interpreterRevokeSummary("p1", "wiki/a")
        assertTrue(revoke.contains("tombstone"))
        assertTrue(revoke.contains("pending"))
    }

    @Test
    fun adminRequestBuildersSendRequiredPatternFields() {
        val approve = AdminRequests.interpreterApprove("aa".repeat(32), digestA, replace = false)
        assertEquals(digestA, approve.getString("expected_manifest_digest"))
        assertEquals("aa".repeat(32), approve.getString("provider_id"))
        assertFalse(approve.getBoolean("replace"))

        val revoke = AdminRequests.interpreterRevoke("aa".repeat(32))
        assertEquals("aa".repeat(32), revoke.getString("provider_id"))

        val connection =
            AdminRequests.connectionApproval(
                connectionId = "c1",
                allow = true,
                replace = true,
                expectedManifestDigests = mapOf("wiki/a" to digestA),
            )
        assertEquals(digestA, connection.getJSONObject("expected_manifest_digests").getString("wiki/a"))
    }

    @Test
    fun providerFieldsAreSanitizedForDisplay() {
        val raw =
            provider("01", "wiki/\u202Ename", "approved", ownerName = "owner\u001bname")
                .put("title", "Title\u001b[31m\nline")
                .put("description", "Desc\u2066bidi\u2069")
                .put("reads", JSONArray(listOf("wiki\u0007", "mote\u202E")))

        val model =
            parseInterpreterList(JSONObject().put("providers", JSONArray(listOf(raw))))
        val view = model.providers.single()
        assertFalse(view.name.hasUnsafeChar())
        assertFalse(view.title.hasUnsafeChar())
        assertFalse(view.description.hasUnsafeChar())
        assertFalse(view.ownerDisplay.hasUnsafeChar())
        assertTrue(view.reads.none { it.hasUnsafeChar() })
        assertTrue(view.name.contains("wiki/name"))
        assertTrue(view.title.contains("Title"))
        assertTrue(view.description.contains("Descbidi"))
        assertTrue(providerSummaryLines(view).none { it.hasUnsafeChar() })
        assertFalse(ownerDisplay(raw).hasUnsafeChar())
    }

    @Test
    fun connectionProviderLinesSanitizeManifestFields() {
        val connection =
            JSONObject()
                .put(
                    "providers",
                    JSONArray(
                        listOf(
                            JSONObject()
                                .put("name", "wiki/\u001boutline")
                                .put("title", "Out\u202Eline\nX")
                                .put("reads", JSONArray(listOf("wiki\u0007", "mote\u2066"))),
                        ),
                    ),
                )

        val lines = connectionProviderLines(connection)
        assertTrue(lines.none { it.hasUnsafeChar() })
        val text = lines.joinToString("|")
        assertTrue(text.contains("wiki/outline"))
        assertTrue(text.contains("OutlineX"))
        assertTrue(text.contains("wiki, mote"))
    }

    @Test
    fun pendingConnectionPlanFlagsActiveTombstoneName() {
        val connection =
            JSONObject()
                .put("providers", JSONArray(listOf(JSONObject().put("name", "wiki/old"))))
        val list =
            JSONObject()
                .put("providers", JSONArray())
                .put("tombstones", JSONArray(listOf("wiki/old")))

        val plan = connectionApprovalPlan(connection, list)
        assertTrue(plan.providerNames.any { it in plan.tombstonedNames })
    }

    @Test
    fun pendingApprovalRequiresVerifiedGrantAndInterpreterList() {
        assertEquals(PendingConnectionRoute.APPROVAL_ACTIVITY, pendingConnectionRoute(true))
        assertEquals(PendingConnectionRoute.UNVERIFIED, pendingConnectionRoute(false))
        assertTrue(canApprovePendingConnection(interpreterListLoaded = true, hasVerifiedGrant = true))
        assertFalse(canApprovePendingConnection(interpreterListLoaded = false, hasVerifiedGrant = true))
        assertFalse(canApprovePendingConnection(interpreterListLoaded = true, hasVerifiedGrant = false))
    }
}
