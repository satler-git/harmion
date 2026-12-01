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
}
