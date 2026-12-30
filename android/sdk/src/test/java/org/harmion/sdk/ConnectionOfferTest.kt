package org.harmion.sdk

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ConnectionOfferTest {
    private fun JSONArray.toList(): List<String> =
        (0 until length()).map { getString(it) }

    @Test
    fun offerIsVersionThreeWithPatternArraysAndEmptyProviders() {
        val offer =
            AuthorizationRequest(
                read = Filter.Kinds(listOf("wiki")),
                write = null,
            ).toOfferJson("harmion-mcp")

        assertEquals(3, offer.getInt("version"))
        assertEquals("harmion-mcp", offer.getString("name"))
        val grants = offer.getJSONObject("grants")
        assertEquals(0, grants.getJSONArray("provide_patterns").length())
        assertEquals(0, grants.getJSONArray("call_patterns").length())
        assertFalse(grants.has("call"))
        assertFalse(grants.has("provide"))
        assertFalse(grants.has("provide_names"))
        assertFalse(offer.has("provider_names"))
        assertEquals(0, offer.getJSONArray("providers").length())
        assertFalse(offer.getBoolean("provider_replace"))
    }

    @Test
    fun offerCarriesPatternGrantsProvidersAndReplaceFlag() {
        val manifest =
            JSONObject()
                .put("contract_version", 2)
                .put("name", "wiki/outline")
                .put("title", "Outline")
        val offer =
            AuthorizationRequest(
                read = Filter.Kinds(listOf("wiki")),
                write = null,
                providePatterns = listOf("wiki/*"),
                callPatterns = listOf("wiki/*", "mote/*"),
                providers = listOf(manifest),
                providerReplace = true,
            ).toOfferJson("wiki-server")

        val grants = offer.getJSONObject("grants")
        assertEquals(listOf("wiki/*"), grants.getJSONArray("provide_patterns").toList())
        assertEquals(listOf("wiki/*", "mote/*"), grants.getJSONArray("call_patterns").toList())
        assertFalse(grants.has("call"))
        assertFalse(grants.has("provide"))
        assertFalse(grants.has("provide_names"))
        assertEquals(1, offer.getJSONArray("providers").length())
        assertEquals("wiki/outline", offer.getJSONArray("providers").getJSONObject(0).getString("name"))
        assertTrue(offer.getBoolean("provider_replace"))
    }

    @Test
    fun providerManifestsMustMatchProvidePatterns() {
        val manifest = JSONObject().put("contract_version", 2).put("name", "wiki/outline")
        var failed = false
        try {
            AuthorizationRequest(
                read = Filter.All,
                write = null,
                providePatterns = listOf("other/*"),
                providers = listOf(manifest),
            )
        } catch (_: IllegalArgumentException) {
            failed = true
        }
        assertTrue(failed)
    }

    @Test
    fun requestWithoutAnyGrantIsRejected() {
        var failed = false
        try {
            AuthorizationRequest(read = null, write = null)
        } catch (_: IllegalArgumentException) {
            failed = true
        }
        assertTrue(failed)
    }

    @Test
    fun invalidPatternsAreRejected() {
        for (pattern in listOf("wiki", "Wiki/*", "wiki/a*", "wiki//a", "wiki/*/*")) {
            var failed = false
            try {
                AuthorizationRequest(
                    read = null,
                    write = null,
                    callPatterns = listOf(pattern),
                )
            } catch (_: IllegalArgumentException) {
                failed = true
            }
            assertTrue("expected $pattern to be rejected", failed)
        }
    }
}
