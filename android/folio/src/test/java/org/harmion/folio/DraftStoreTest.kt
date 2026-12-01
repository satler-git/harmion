package org.harmion.folio

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Drafts are per page; editing one page must not discard another page's draft. */
class DraftStoreTest {
    @get:Rule
    val temp = TemporaryFolder()

    private fun store() = DraftStore(File(temp.root, "drafts"), File(temp.root, "draft.json"))

    private fun draft(
        pageId: String,
        body: String,
        seq: Long = 1,
        requestId: String = "req-$pageId",
    ) = Draft(pageId = pageId, body = body, token = "token-$pageId", base = "base", requestId = requestId, seq = seq)

    @Test
    fun `drafts for two pages coexist`() {
        val store = store()
        store.save(draft("a", "A"))
        store.save(draft("b", "B"))

        val loaded = store.loadAll()
        assertEquals(setOf("a", "b"), loaded.keys)
        assertEquals("A", loaded["a"]?.body)
        assertEquals("B", loaded["b"]?.body)
    }

    @Test
    fun `clearing one page keeps the other draft`() {
        val store = store()
        store.save(draft("a", "A"))
        store.save(draft("b", "B"))

        store.clear("a")

        assertNull(store.loadAll()["a"])
        assertEquals("B", store.loadAll()["b"]?.body)
    }

    @Test
    fun `an older write cannot replace a newer body`() {
        val store = store()
        store.save(draft("a", "new", seq = 2))
        store.save(draft("a", "old", seq = 1))

        assertEquals("new", store.loadAll()["a"]?.body)
    }

    @Test
    fun `clearing an older save keeps a newer draft`() {
        val store = store()
        store.save(draft("a", "new", seq = 2))

        store.clear("a", seq = 1)

        assertEquals("new", store.loadAll()["a"]?.body)
    }

    @Test
    fun `request id and base survive a round trip`() {
        val store = store()
        store.save(draft("a", "A", seq = 1, requestId = "request-1"))

        val loaded = store.loadAll().getValue("a")
        assertEquals("request-1", loaded.requestId)
        assertEquals("base", loaded.base)
        assertEquals(1L, loaded.seq)
    }

    @Test
    fun `the old single draft file is read and replaced per page`() {
        val legacy = File(temp.root, "draft.json")
        legacy.writeText(
            """{"pageId":"a","body":"legacy","token":"token-a","base":"base","requestId":"req-a","seq":0}""",
        )
        val store = store()

        assertEquals("legacy", store.loadAll()["a"]?.body)

        store.save(draft("a", "next", seq = 1, requestId = "req-a"))
        assertTrue(!legacy.exists())
        assertEquals("next", store.loadAll()["a"]?.body)
    }
}
