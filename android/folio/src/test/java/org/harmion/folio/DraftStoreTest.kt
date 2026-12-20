package org.harmion.folio

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Drafts are per page; editing one page must not discard another page's draft. */
class DraftStoreTest {
    @get:Rule
    val temp = TemporaryFolder()

    @Test
    fun pendingCompositeRetainsOriginalBatchAcrossRestart() {
        val original = draft("host", "changed").copy(batch = PendingDocumentBatch("aabb", "child", "principal"), seq = 2)
        assertTrue(store().save(original))
        store().save(original.copy(batch = null, seq = 1))
        assertEquals(original, store().loadAll()["host"])
    }

    @Test
    fun pendingCompositeKeepsBasisVerificationMetadataAcrossRestart() {
        val batch =
            PendingDocumentBatch(
                encoded = "",
                target = "child",
                principal = "principal",
                hostBody = "host body\n",
                targetBase = "child base\n",
                childFields = listOf("""{"field":"body","text":"child body\n"}"""),
                attempted = false,
            )
        val original = draft("host", "changed").copy(batch = batch, seq = 2)
        assertTrue(store().save(original))
        assertEquals(batch, store().loadAll()["host"]?.batch)
    }

    private fun store() = DraftStore(File(temp.root, "drafts"), File(temp.root, "draft.json"))

    private fun draft(
        pageId: String,
        body: String,
        seq: Long = 1,
        requestId: String = "req-$pageId",
    ) = Draft(pageId = pageId, body = body, token = "token-$pageId", base = "base", requestId = requestId, seq = seq)

    @Test
    fun `attachment manifest survives restart and moving an aliased link to another draft`() {
        val ref = StagedImage("1".repeat(64), "2".repeat(64), "3".repeat(64))
        val pending = PendingImages(temp.root)
        pending.track(ref)
        val linked = "[[id:${ref.id}|図]]"
        val page = draft("another-page", linked).copy(images = pending.references(linked))
        store().save(page)
        val restored = store().loadAll().getValue(page.pageId)
        assertEquals(listOf(ref), restored.images)
        assertTrue(pending.unused(listOf(restored), null).isEmpty())
        assertEquals(listOf(ref), pending.references("![[id:${ref.id}]]"))
        assertEquals(listOf(ref), pending.unused(emptyList(), null))
        assertEquals(listOf(ref), pending.references(linked, restored.images))
    }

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
        // A store that has read its directory applies the seq guard.
        store.loadAll()
        store.save(draft("a", "new", seq = 2))
        store.save(draft("a", "old", seq = 1))

        assertEquals("new", store.loadAll()["a"]?.body)
    }

    @Test
    fun `a store that has not loaded never replaces an existing draft`() {
        store().apply { loadAll() }.save(draft("a", "disk", seq = 1))
        // A fresh store that has not read the directory must keep the on-disk
        // draft, even for a body with a higher seq.
        val unloaded = store()
        assertFalse(unloaded.save(draft("a", "memory", seq = 5)))
        assertEquals("disk", unloaded.loadAll()["a"]?.body)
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
