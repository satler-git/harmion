package org.harmion.sdk

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The save receipt is the one place a write returns its next basis. */
class SaveResultTest {
    @Test
    fun batchEncoderUsesTheCanonicalBytesOverJni() {
        val requests = listOf(1 to "A", 2 to "B").map { (n, text) ->
            Requests.create("0$n".repeat(32), listOf(Requests.body(text)), "09".repeat(32))
        }
        val raw = org.harmion.sdk.core.HarmionNative.encodeBatch(org.json.JSONArray(requests).toString())
        val encoded = org.harmion.sdk.core.nativeReply(raw) { it.getString("hex") }
        val header = "4842530000000001" + "09".repeat(32) + "00000002"
        val payload = listOf(1 to "41", 2 to "42").joinToString("") { (n, value) ->
            "0000003000000001" + "0$n".repeat(32) + "0000000001000000000001" + value
        }
        assertEquals(header + payload, encoded)
    }

    private val token = "ab".repeat(32)

    private fun receipt(view: JSONObject?): JSONObject =
        JSONObject()
            .put("update_id", "cd".repeat(32))
            .put("saved", true)
            .put("edit_token", token)
            .put("created_at", "-5")
            .put("updated_at", "1700000000000000")
            .put(
                "conflicts",
                org.json.JSONArray()
                    .put(JSONObject().put("type", "body")),
            )
            .put("deletion_conflict", true)
            .put("view", view)

    @Test
    fun `reads the next basis and timestamps from the receipt`() {
        val result = saveResultFrom(receipt(null))
        assertEquals("cd".repeat(32), result.updateId)
        assertEquals(token, result.editToken)
        assertEquals(-5L, result.createdAt)
        assertEquals(1_700_000_000_000_000L, result.updatedAt)
        assertEquals(1, result.conflicts?.length())
        assertTrue(result.deletionConflict)
        assertTrue(result.conflicted)
        assertNull(result.view)
    }

    @Test
    fun `the view keeps the same token as the receipt`() {
        val view =
            JSONObject()
                .put("content", JSONObject().put("id", "aa"))
                .put("edit_token", token)
        val result = saveResultFrom(receipt(view))
        // Every read view carries the token; the receipt repeats it for a null view.
        assertEquals(token, result.editToken)
        assertEquals(token, result.view?.getString("edit_token"))
        assertEquals("aa", result.view?.getJSONObject("content")?.getString("id"))
    }

    @Test
    fun `missing timestamps on an older node stay null`() {
        val older =
            JSONObject()
                .put("update_id", "cd".repeat(32))
                .put("saved", true)
                .put("edit_token", token)
                .put("conflicts", org.json.JSONArray())
                .put("deletion_conflict", false)
        val result = saveResultFrom(older)
        assertNull(result.createdAt)
        assertNull(result.updatedAt)
        assertFalse(result.conflicted)
    }

    @Test(expected = HarmionException::class)
    fun `rejects a receipt without an update id`() {
        saveResultFrom(JSONObject().put("saved", true))
    }
}
