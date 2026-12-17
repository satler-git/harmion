package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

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
    fun `returning reopens the subscription unless approval is pending or denied`() {
        assertTrue(reconnectOnReturn(FolioViewModel.Status.Ready))
        assertTrue(reconnectOnReturn(FolioViewModel.Status.Failed))
        assertTrue(reconnectOnReturn(FolioViewModel.Status.Connecting))
        // Reopening while an approval is in flight would start a second request;
        // a denial must remain until the user retries explicitly.
        assertFalse(reconnectOnReturn(FolioViewModel.Status.AwaitingApproval))
        assertFalse(reconnectOnReturn(FolioViewModel.Status.Denied))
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
