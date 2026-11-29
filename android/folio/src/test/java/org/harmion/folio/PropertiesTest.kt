package org.harmion.folio

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PropertiesTest {
    private fun view(): JSONObject {
        val attributes =
            JSONArray()
                .put(JSONObject().put("namespace", "wiki").put("key", "title").put("value", "Page"))
                .put(JSONObject().put("namespace", "wiki").put("key", "updated_at").put("value", 42))
                .put(JSONObject().put("namespace", "wiki").put("key", "template").put("value", "daily"))
                .put(JSONObject().put("namespace", "wiki").put("key", "date").put("value", "2026-11-29"))
                .put(JSONObject().put("namespace", "user").put("key", "status").put("value", "読書中"))
                .put(JSONObject().put("namespace", "capture").put("key", "x").put("value", "y"))
        return JSONObject()
            .put(
                "content",
                JSONObject()
                    .put("id", "a".repeat(64))
                    .put("body", "")
                    .put("kinds", JSONArray().put("wiki"))
                    .put("attributes", attributes),
            )
            .put("edit_token", "b".repeat(64))
    }

    @Test
    fun `the parser keeps non-system attributes`() {
        val page = pageFrom(view())!!
        assertEquals("Page", page.title)
        assertEquals(42L, page.updatedAt)
        assertEquals(
            listOf("wiki.template", "wiki.date", "user.status", "capture.x"),
            page.attributes.map { it.id },
        )
        assertEquals("2026-11-29", page.attributes.first { it.id == "wiki.date" }.value)
    }

    @Test
    fun `only user and daily wiki attributes are visible`() {
        val page = pageFrom(view())!!
        assertEquals(
            listOf("wiki.template", "wiki.date", "user.status"),
            visibleProperties(page).map { it.id },
        )
    }

    @Test
    fun `user attributes are editable and wiki attributes are not`() {
        val page = pageFrom(view())!!
        assertTrue(page.attributes.first { it.id == "user.status" }.editable)
        assertFalse(page.attributes.first { it.id == "wiki.template" }.editable)
        assertFalse(page.attributes.first { it.id == "capture.x" }.editable)
    }
}
