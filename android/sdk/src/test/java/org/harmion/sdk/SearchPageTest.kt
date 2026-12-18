package org.harmion.sdk

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SearchPageTest {
    @Test
    fun jsonNullNextIsTerminal() {
        assertNull(pageCursor(JSONObject("""{"next":null}""")))
        assertNull(pageCursor(JSONObject("""{"next":""}""")))
        assertNull(pageCursor(JSONObject("{}")))
    }

    @Test
    fun opaqueCursorIsPreserved() {
        val cursor = "ab".repeat(32)
        assertEquals(cursor, pageCursor(JSONObject().put("next", cursor)))
    }
}
