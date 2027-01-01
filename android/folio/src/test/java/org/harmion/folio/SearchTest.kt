package org.harmion.folio

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SearchTest {
    private fun page(
        id: String,
        title: String,
        body: String,
        updated: Long = 0,
        contentType: String = "page",
        kinds: Set<String> = setOf("wiki"),
    ) = Page(
        id = id,
        title = title,
        body = body,
        kinds = kinds,
        updatedAt = updated,
        contentType = contentType,
    )

    @Test
    fun `an exact title suppresses the create action`() {
        val pages = listOf(page("a", "Memo", "x"), page("b", "Memo 2", "x"))
        assertFalse(searchNeedsCreate(pages, " Memo "))
        assertTrue(searchNeedsCreate(pages, " memo "))
        assertTrue(searchNeedsCreate(pages, "missing"))
    }

    @Test
    fun `non-page content does not suppress the create action`() {
        val snippet = page("s", "Memo", "x", contentType = "snippet")
        val settings = page(
            "set",
            "Memo",
            "x",
            kinds = setOf("harmion-settings"),
        )
        assertTrue(searchNeedsCreate(listOf(snippet, settings), "Memo"))
    }

    @Test
    fun `an empty query does not offer to create`() {
        assertFalse(searchNeedsCreate(listOf(page("a", "A", "x")), "  "))
    }

    @Test
    fun `search api items map to rows with title matches and body excerpts`() {
        val local = page("a", "Alpha note", "body")
        val item =
            JSONObject()
                .put("id", "a")
                .put(
                    "fields",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put(
                                    "field",
                                    JSONObject()
                                        .put("type", "attribute")
                                        .put("namespace", "wiki")
                                        .put("key", "aliases"),
                                )
                                .put("matched", true)
                                .put("excerpt", "alpha alias"),
                        )
                        .put(
                            JSONObject()
                                .put("field", JSONObject().put("type", "body"))
                                .put("matched", false)
                                .put("excerpt", "…alpha body…"),
                        ),
                )
        val hit = searchHits(listOf(item), LinkIndex(listOf(local))).single()
        assertEquals("a", hit.page.id)
        assertTrue(hit.titleMatch)
        assertEquals("…alpha body…", hit.excerpt)
        assertFalse(hit.empty)
    }

    @Test
    fun `a result missing from the subscription uses the search field title`() {
        val item =
            JSONObject()
                .put("id", "b")
                .put(
                    "fields",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put(
                                    "field",
                                    JSONObject()
                                        .put("type", "attribute")
                                        .put("namespace", "wiki")
                                        .put("key", "title"),
                                )
                                .put("matched", true)
                                .put("excerpt", "Remote"),
                        )
                        .put(
                            JSONObject()
                                .put("field", JSONObject().put("type", "body"))
                                .put("matched", false)
                                .put("excerpt", ""),
                        ),
                )
        val hit = searchHits(listOf(item), LinkIndex(emptyList())).single()
        assertEquals("Remote", hit.page.title)
        assertTrue(hit.titleMatch)
        assertTrue(hit.empty)
    }

    @Test
    fun `body excerpts are rendered without raw wiki or markdown syntax`() {
        val item =
            JSONObject()
                .put("id", "a")
                .put(
                    "fields",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("field", JSONObject().put("type", "body"))
                                .put("matched", true)
                                .put(
                                    "excerpt",
                                    "[[id:${"a".repeat(64)}|紅葉]] [表示](https://example.net) **強調**",
                                ),
                        ),
                )
        val hit = searchHits(listOf(item), LinkIndex(emptyList())).single()
        assertEquals("紅葉 表示 強調", hit.excerpt)
        assertFalse(hit.excerpt.contains("[["))
        assertFalse(hit.excerpt.contains("id:"))
        assertFalse(hit.excerpt.contains("]("))
        assertFalse(hit.excerpt.contains("**"))
        assertEquals(listOf(0 until 2), searchHighlight(hit.excerpt, "紅葉"))
    }

    @Test
    fun `highlight ranges are case-insensitive`() {
        assertEquals(listOf(5 until 10), searchHighlight("Page Alpha", "alpha"))
        assertEquals(listOf(0 until 2, 5 until 7), searchHighlight("ab x ab", "AB"))
        assertEquals(emptyList<IntRange>(), searchHighlight("abc", ""))
    }

}
