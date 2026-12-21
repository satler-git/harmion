package org.harmion.mote

import org.harmion.sdk.AuthorizationIdentity
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The composer must refuse a draft the encoded save request could not carry. */
class MoteDraftLimitTest {
    @Test
    fun `an ASCII draft under the byte cap is accepted`() {
        assertFalse(draftTooLong("hello"))
        assertFalse(draftTooLong("a".repeat(MAX_DRAFT_BYTES / 6)))
    }

    @Test
    fun `a draft over the byte cap is rejected even under the char cap`() {
        // Japanese text is three bytes per character, so this exceeds the byte
        // cap while staying under the character cap.
        val body = "あ".repeat(MAX_DRAFT_BYTES / 3 + 1)
        assertTrue(body.length <= MAX_DRAFT_CHARS)
        assertTrue(draftTooLong(body))
    }

    @Test
    fun `the encoded byte boundary is exact`() {
        // JSONObject.quote wraps the body in two quotes and escapes nothing here.
        assertFalse(draftTooLong("a".repeat(MAX_DRAFT_BYTES - 2)))
        assertTrue(draftTooLong("a".repeat(MAX_DRAFT_BYTES - 1)))
    }

    @Test
    fun `a four byte character counts by its encoded size`() {
        // An emoji is a surrogate pair and encodes to at least four UTF-8 bytes.
        val emoji = "😀"
        val perChar = org.json.JSONObject.quote(emoji).toByteArray(Charsets.UTF_8).size - 2
        assertTrue(perChar >= 4)
        val fits = (MAX_DRAFT_BYTES - 2) / perChar
        assertFalse(draftTooLong(emoji.repeat(fits)))
        assertTrue(draftTooLong(emoji.repeat(fits + 1)))
    }

    @Test
    fun `a draft over the character cap is rejected`() {
        assertTrue(draftTooLong("a".repeat(MAX_DRAFT_CHARS + 1)))
    }

    @Test
    fun `an unread draft is never flushed over its journal`() {
        val onDisk = CaptureDraft("saved")
        // The journal was never read (or failed to load): never overwrite it.
        assertFalse(draftFlushNeeded(available = false, CaptureDraft(""), onDisk))
        assertFalse(draftFlushNeeded(available = false, CaptureDraft(""), null))
        assertTrue(draftFlushNeeded(available = true, CaptureDraft("typed"), onDisk))
        assertFalse(draftFlushNeeded(available = true, onDisk, onDisk))
        // A queued create is part of every record, so a body on screen is always safe to flush.
        val queued = CaptureDraft(
            "typed",
            listOf(PendingCapture(AuthorizationIdentity("cluster", "node", "client"), """{"content_id":"content"}""")),
        )
        assertTrue(draftFlushNeeded(available = true, queued, onDisk))
    }
}
