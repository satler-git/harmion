package org.harmion.folio

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

/** The node stamps the timestamps; `wiki.updated_at` is only the old-node fallback. */
class PageTimeTest {
    private fun view(updatedAt: String?, attribute: Long?): JSONObject {
        val attributes = JSONArray()
        if (attribute != null) {
            attributes.put(
                JSONObject()
                    .put("namespace", "wiki")
                    .put("key", "updated_at")
                    .put("value", attribute),
            )
        }
        val view =
            JSONObject()
                .put(
                    "content",
                    JSONObject()
                        .put("id", "a".repeat(64))
                        .put("body", "")
                        .put("kinds", JSONArray().put("wiki"))
                        .put("attributes", attributes),
                )
                .put("edit_token", "b".repeat(64))
        if (updatedAt != null) view.put("updated_at", updatedAt)
        return view
    }

    @Test
    fun `the view timestamp wins over the wiki attribute`() {
        val page = pageFrom(view(updatedAt = "1700000000000000", attribute = 42L))!!
        assertEquals(1_700_000_000_000_000L, page.updatedAt)
    }

    @Test
    fun `an older node falls back to the wiki attribute`() {
        assertEquals(42L, pageFrom(view(updatedAt = null, attribute = 42L))!!.updatedAt)
        assertEquals(0L, pageFrom(view(updatedAt = null, attribute = null))!!.updatedAt)
    }
}
