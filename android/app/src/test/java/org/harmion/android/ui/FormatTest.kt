package org.harmion.android.ui

import org.harmion.sdk.HarmionException
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FormatTest {
    private fun JSONArray.toList(): List<String> = (0 until length()).map { getString(it) }

    private fun Char.isUnsafe(): Boolean =
        isISOControl() ||
            this in '\u202A'..'\u202E' ||
            this in '\u2066'..'\u2069' ||
            this in '\u200E'..'\u200F' ||
            this == '\u061C'

    @Test
    fun emptyPatternsAreDisplayedAsNoPermission() {
        val grants =
            JSONObject()
                .put("read", JSONObject().put("type", "all"))
                .put("provide_patterns", JSONArray())
                .put("call_patterns", JSONArray())

        val lines = grantSummary(grants)
        assertTrue(lines.any { it.contains("provide_patterns") && it.contains(NO_PERMISSION) })
        assertTrue(lines.any { it.contains("call_patterns") && it.contains(NO_PERMISSION) })
    }

    @Test
    fun wildcardPatternsShowDelegationSemantics() {
        val grants =
            JSONObject()
                .put("read", JSONObject().put("type", "kinds").put("kinds", JSONArray(listOf("wiki"))))
                .put("provide_patterns", JSONArray(listOf("wiki/*")))
                .put("call_patterns", JSONArray(listOf("*", "mote/threads")))

        val text = grantSummary(grants).joinToString("\n")
        assertTrue(text.contains(PROVIDE_WILDCARD_DELEGATION))
        assertTrue(text.contains(CALL_WILDCARD_DELEGATION))
        assertTrue(text.contains("mote/threads"))
    }

    @Test
    fun exactPatternsDoNotClaimWildcardDelegation() {
        val grants =
            JSONObject()
                .put("provide_patterns", JSONArray(listOf("wiki/outline")))
                .put("call_patterns", JSONArray(listOf("wiki/outline")))

        val text = grantSummary(grants).joinToString("\n")
        assertFalse(text.contains(PROVIDE_WILDCARD_DELEGATION))
        assertFalse(text.contains(CALL_WILDCARD_DELEGATION))
        assertTrue(text.contains("wiki/outline"))
    }

    @Test
    fun grantSpecDropsLegacyBooleanGrantsAndKeepsPatterns() {
        val existing =
            JSONObject()
                .put("read", JSONObject().put("type", "all"))
                .put("call", true)
                .put("provide", true)
                .put("provide_names", JSONArray(listOf("wiki/outline")))
                .put("provide_patterns", JSONArray(listOf("wiki/*")))
                .put("call_patterns", JSONArray(listOf("wiki/*")))

        val sanitized = sanitizeGrants(existing)
        assertFalse(sanitized.has("call"))
        assertFalse(sanitized.has("provide"))
        assertFalse(sanitized.has("provide_names"))
        assertEquals(listOf("wiki/*"), sanitized.getJSONArray("provide_patterns").toList())
        assertEquals(listOf("wiki/*"), sanitized.getJSONArray("call_patterns").toList())

        val updated =
            grantSpecJson(
                existing,
                providePatterns = listOf("wiki/*", "ledger/balance"),
                callPatterns = listOf("*"),
            )
        assertEquals(
            listOf("wiki/*", "ledger/balance"),
            updated.getJSONArray("provide_patterns").toList(),
        )
        assertEquals(listOf("*"), updated.getJSONArray("call_patterns").toList())
        assertFalse(updated.has("provide"))
    }

    @Test
    fun patternTextParsingTrimsDeduplicatesAndIgnoresEmptyEntries() {
        assertEquals(
            listOf("wiki/*", "mote/threads"),
            parsePatternText(" wiki/* , mote/threads\nwiki/* ,, "),
        )
    }

    @Test
    fun apiCodeLabelsCoverV2InterpreterFailures() {
        for ((code, needle) in listOf(
            "interpreter_mismatch" to "manifest_digest",
            "interpreter_not_approved" to "pending",
            "invocation_id_conflict" to "invocation_id",
            "interpreter_cancelled" to "キャンセル",
            "interpreter_buffer_exhausted" to "バッファ",
            "interpreter_invalid_response" to "契約",
        )) {
            val label = apiCodeLabel(code)
            assertTrue("$code missing label", label != null)
            assertTrue("$code: $label", label!!.contains(needle))
        }
    }

    @Test
    fun errorLabelUsesApiCodeBeforeGenericHttpStatus() {
        val error =
            HarmionException(
                "http_409",
                "HTTP 409 interpreter_mismatch",
                apiCode = "interpreter_mismatch",
                httpStatus = 409,
            )
        val label = errorLabel(error)
        assertTrue(label.contains("manifest_digest"))
    }

    @Test
    fun kindsAndPatternsAreSanitizedForDisplay() {
        val grants =
            JSONObject()
                .put(
                    "read",
                    JSONObject()
                        .put("type", "kinds")
                        .put(
                            "kinds",
                            JSONArray(
                                listOf(
                                    "wiki\u001b[31m",
                                    "line\nbreak",
                                    "bidi\u202Eevil",
                                    "c1\u0085end",
                                ),
                            ),
                        ),
                )
                .put(
                    "provide_patterns",
                    JSONArray(listOf("wiki/*\u001b", "bad\npattern", "\u2066mote/x\u2069")),
                )
                .put("call_patterns", JSONArray(listOf("wiki/call\u0007")))

        val lines = grantSummary(grants)
        assertTrue(lines.none { line -> line.any { it.isUnsafe() } })
        val text = lines.joinToString("|")
        assertTrue(text, text.contains("wiki[31m"))
        assertTrue(text.contains("linebreak"))
        assertTrue(text.contains("bidievil"))
        assertTrue(text.contains("c1end"))
        assertTrue(text.contains("wiki/*"))
        assertTrue(text.contains("badpattern"))
        assertTrue(text.contains("mote/x"))
        assertTrue(text.contains("wiki/call"))
    }

    @Test
    fun formatPatternListRemovesControlAndBidiCharacters() {
        val formatted =
            formatPatternList(
                listOf("wiki/*\u001b", "bad\npattern", "\u202Eevil\u2066"),
                CALL_WILDCARD_DELEGATION,
            )
        assertFalse(formatted.any { it.isUnsafe() })
        assertTrue(formatted.contains("wiki/*"))
        assertTrue(formatted.contains("badpattern"))
        assertTrue(formatted.contains("evil"))
    }
}
