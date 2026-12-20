package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject

/** Rules that keep a body save from being repeated when the page is left. */
class SaveRulesTest {
    @Test
    fun `an autosaved body needs no second write when the page closes`() {
        val pageBody = FolioDocuments.normalizeBody("text")
        assertEquals("text\n", pageBody)
        // The old check compared the raw draft with the normalized page body, so a
        // page closed after its autosave wrote the same text a second time.
        assertNotEquals("text", pageBody)
        assertTrue(bodyEqualsPage("text", pageBody))
        assertTrue(bodyEqualsPage("text\n", pageBody))
        // The save path moves the draft onto the saved body, so the leave check
        // passes without another write.
        val draft = draftAfterSave(written = "text", current = "text", savedBody = pageBody)
        assertEquals(pageBody, draft)
        assertTrue(bodyEqualsPage(draft!!, pageBody))
    }

    @Test
    fun `text typed while the save was in flight stays in the draft`() {
        assertEquals("text!", draftAfterSave("text", "text!", "text\n"))
        assertFalse(bodyEqualsPage("text!", "text\n"))
    }

    @Test
    fun `a title or property write leaves the draft alone`() {
        assertEquals("draft", draftAfterSave(null, "draft", "body\n"))
    }

    @Test
    fun `an empty body compares as its one blank line`() {
        assertTrue(bodyEqualsPage("", "\n"))
        assertTrue(bodyEqualsPage("\n", "\n"))
        assertFalse(bodyEqualsPage("", ""))
    }

    @Test
    fun `a conflict or an in-flight write blocks opening another page`() {
        assertTrue(leaveBlocked(editing = true, finishing = false, externalChange = true))
        assertTrue(leaveBlocked(editing = true, finishing = true, externalChange = false))
        // With no editor open there is no draft to leave behind.
        assertFalse(leaveBlocked(editing = false, finishing = false, externalChange = true))
        assertFalse(leaveBlocked(editing = true, finishing = false, externalChange = false))
    }

    @Test
    fun `local write bodies are recognized per page and bounded`() {
        val writes = WriteLog(perPage = 2)
        writes.recordBody("a", "one\n")
        writes.recordBody("a", "two\n")
        assertTrue(writes.containsBody("a", "one\n"))
        assertTrue(writes.containsBody("a", "two\n"))
        assertFalse(writes.containsBody("b", "one\n"))
        writes.recordBody("a", "three\n")
        assertFalse(writes.containsBody("a", "one\n"))
        assertTrue(writes.containsBody("a", "three\n"))
        writes.clear("a")
        assertFalse(writes.containsBody("a", "three\n"))
    }

    @Test
    fun `local body versions are recognized per page and latest wins`() {
        val writes = WriteLog(perPage = 2)
        writes.recordVersion("a", "v1")
        writes.recordVersion("a", "v2")
        assertTrue(writes.containsVersion("a", "v1"))
        assertTrue(writes.containsVersion("a", "v2"))
        assertTrue(writes.isLatestVersion("a", "v2"))
        assertFalse(writes.isLatestVersion("a", "v1"))
        assertFalse(writes.containsVersion("b", "v2"))
        writes.recordVersion("a", "v3")
        assertFalse(writes.containsVersion("a", "v1"))
        assertTrue(writes.isLatestVersion("a", "v3"))
        writes.clear("a")
        assertFalse(writes.containsVersion("a", "v3"))
    }

    @Test
    fun `the write log is bounded across pages, oldest first`() {
        val writes = WriteLog(perPage = 2, maxBodies = 3, maxVersions = 3)
        writes.recordBody("a", "one\n")
        writes.recordBody("b", "two\n")
        writes.recordBody("c", "three\n")
        writes.recordBody("d", "four\n")
        assertFalse(writes.containsBody("a", "one\n"))
        assertTrue(writes.containsBody("b", "two\n"))
        assertTrue(writes.containsBody("d", "four\n"))
        writes.recordVersion("a", "v1")
        writes.recordVersion("b", "v2")
        writes.recordVersion("c", "v3")
        writes.recordVersion("d", "v4")
        assertFalse(writes.containsVersion("a", "v1"))
        assertTrue(writes.isLatestVersion("d", "v4"))
    }

    @Test
    fun `a restored write log keeps the newest body of each page`() {
        val source = WriteLog(perPage = 8)
        source.recordBody("a", "one\n")
        source.recordBody("a", "two\n")
        source.recordBody("a", "three\n")
        // A restore window narrower than the source drops the oldest per page.
        val restored = WriteLog(perPage = 2).apply { restore(source.snapshot()) }
        assertFalse(restored.containsBody("a", "one\n"))
        assertTrue(restored.containsBody("a", "two\n"))
        assertTrue(restored.isLatestBody("a", "three\n"))
    }

    @Test
    fun `a re-saved log trims by true age, not map order`() {
        val first = WriteLog(perPage = 8, maxBodies = 2)
        first.recordBody("a", "one\n")
        first.recordBody("b", "two\n")
        first.recordBody("a", "three\n")
        // The global bound dropped "a"'s oldest body, so "a" is the newest page.
        // A restore that trusted the map order would treat "a" as the oldest.
        val second = WriteLog(perPage = 8, maxBodies = 2).apply { restore(first.snapshot()) }
        assertTrue(second.containsBody("b", "two\n"))
        assertTrue(second.isLatestBody("a", "three\n"))
        second.recordBody("c", "four\n")
        assertFalse(second.containsBody("b", "two\n"))
        assertTrue(second.containsBody("a", "three\n"))
    }

    @Test
    fun `the persisted write log keeps its global age order`() {
        val source = WriteLog(perPage = 8)
        source.recordBody("a", "one\n")
        source.recordBody("b", "two\n")
        source.recordBody("a", "three\n")
        source.recordVersion("a", "v1")
        source.recordVersion("b", "v2")
        source.recordVersion("a", "v3")
        val snapshot = readWriteLog(writeLogJson(source.snapshot()))!!
        assertEquals(listOf("a", "b", "a"), snapshot.bodyOrder.map { it.pageId })
        assertEquals(listOf("a", "b", "a"), snapshot.versionOrder.map { it.pageId })
    }

    @Test
    fun `a legacy log without a persisted order still restores`() {
        val source = WriteLog(perPage = 8)
        source.recordBody("a", "one\n")
        source.recordBody("b", "two\n")
        val legacy =
            JSONObject(writeLogJson(source.snapshot())).apply {
                remove("bodyOrder")
                remove("versionOrder")
            }
        val restored = WriteLog(perPage = 8).apply { restore(readWriteLog(legacy.toString())!!) }
        assertTrue(restored.containsBody("a", "one\n"))
        assertTrue(restored.containsBody("b", "two\n"))
    }

    @Test
    fun `local writes survive a process restart through the persisted log`() {
        val writes = WriteLog(perPage = 2)
        writes.recordBody("a", "one\n")
        writes.recordVersion("a", "v1")
        val stored = writeLogJson(writes.snapshot())
        val restored = WriteLog(perPage = 2)
        restored.restore(readWriteLog(stored)!!)
        assertTrue(restored.containsBody("a", "one\n"))
        assertTrue(restored.containsVersion("a", "v1"))
    }

    @Test
    fun `returning reopens the subscription unless denied`() {
        assertTrue(reconnectOnReturn(FolioViewModel.Status.Ready))
        assertTrue(reconnectOnReturn(FolioViewModel.Status.Failed))
        assertTrue(reconnectOnReturn(FolioViewModel.Status.Connecting))
        // Leaving for the node approval screen cancels the session; returning
        // must resume the pending approval instead of spinning forever.
        assertTrue(reconnectOnReturn(FolioViewModel.Status.AwaitingApproval))
        // A denial must remain until the user retries explicitly.
        assertFalse(reconnectOnReturn(FolioViewModel.Status.Denied))
    }

    @Test
    fun `a cached basis is refreshed before sending a body write`() {
        val same = reconcileFreshBasis("base\n", "t1", "local\n", "base\n", "t2", ownBody = false)
        assertEquals(FreshBasisOutcome.Proceed, same.outcome)
        assertEquals("base\n", same.base)
        assertEquals("t2", same.token)

        // This device's earlier save advanced the body; move the basis instead
        // of treating its own update as another device's edit.
        val own = reconcileFreshBasis("base\n", "t1", "local\n", "own\n", "t2", ownBody = true)
        assertEquals(FreshBasisOutcome.Proceed, own.outcome)
        assertEquals("own\n", own.base)
        assertEquals("t2", own.token)

        // The node already has the text being saved.
        val stored = reconcileFreshBasis("base\n", "t1", "local\n", "local\n", "t2", ownBody = false)
        assertEquals(FreshBasisOutcome.AlreadyStored, stored.outcome)
        assertEquals("t2", stored.token)

        // A genuine remote body edit must surface as a conflict, never be
        // overwritten from the cached token.
        val remote = reconcileFreshBasis("base\n", "t1", "local\n", "remote\n", "t2", ownBody = false)
        assertEquals(FreshBasisOutcome.Conflict, remote.outcome)
        assertEquals("base\n", remote.base)
        assertEquals("t1", remote.token)

        // Title/property writes have no local body but still need the current
        // token, and must stop when a remote body change conflicts with the page.
        val titleSame = reconcileFreshBasis("base\n", "t1", null, "base\n", "t2", ownBody = false)
        assertEquals(FreshBasisOutcome.Proceed, titleSame.outcome)
        assertEquals("t2", titleSame.token)
        val titleOwn = reconcileFreshBasis("base\n", "t1", null, "own\n", "t2", ownBody = true)
        assertEquals(FreshBasisOutcome.Proceed, titleOwn.outcome)
        assertEquals("own\n", titleOwn.base)
        val titleRemote = reconcileFreshBasis("base\n", "t1", null, "remote\n", "t2", ownBody = false)
        assertEquals(FreshBasisOutcome.Conflict, titleRemote.outcome)
        assertEquals("t1", titleRemote.token)

        // Without a writable fresh token, do not silently reuse the cached one.
        val noToken = reconcileFreshBasis("base\n", "t1", "local\n", "base\n", "", ownBody = false)
        assertEquals(FreshBasisOutcome.Unwritable, noToken.outcome)
        val alreadyStored = reconcileFreshBasis("base\n", "t1", "base\n", "base\n", "", ownBody = false)
        assertEquals(FreshBasisOutcome.AlreadyStored, alreadyStored.outcome)
    }

    @Test
    fun `a draft carries a refreshed basis without losing its pending edit`() {
        val draft =
            Draft(
                pageId = "a",
                body = "new\n",
                token = "t1",
                base = "old\n",
                requestId = "req",
                seq = 4,
            )
        val refreshed = draft.withBasis("old\n", "t2")
        assertEquals("t2", refreshed.token)
        assertEquals(draft.body, refreshed.body)
        assertEquals(draft.base, refreshed.base)
        assertEquals(draft.requestId, refreshed.requestId)
        assertEquals(draft.seq, refreshed.seq)

        // An empty token cannot be paired with a new basis; it also must not
        // erase the usable token when the basis did not change.
        assertEquals(draft, draft.withBasis("new-base\n", ""))
        assertEquals("t1", draft.withBasis("old\n", "").token)
        assertEquals(draft, draft.withBasis("old\n", "t1"))
    }

    @Test
    fun `an unresolved body write is retried for unknown outcomes only`() {
        assertEquals(BodyWriteRecovery.NotCommitted, recoveryAfterWriteFailure("http_410"))
        assertEquals(BodyWriteRecovery.NotCommitted, recoveryAfterWriteFailure("token_expired"))
        assertEquals(BodyWriteRecovery.Blocked, recoveryAfterWriteFailure("http_409"))
        assertEquals(BodyWriteRecovery.Blocked, recoveryAfterWriteFailure("http_403"))
        assertEquals(BodyWriteRecovery.Unknown, recoveryAfterWriteFailure("transport"))
        assertEquals(BodyWriteRecovery.Unknown, recoveryAfterWriteFailure("timeout"))
        assertEquals(BodyWriteRecovery.Unknown, recoveryAfterWriteFailure(null))
    }
}
