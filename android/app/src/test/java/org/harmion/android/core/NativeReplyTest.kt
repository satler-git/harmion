package org.harmion.android.core

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeReplyTest {
    @Test
    fun readsSuccessfulReplies() {
        val reply = native("""{"ok":true,"handle":7}""")

        assertTrue(reply.ok)
        assertEquals("", reply.code)
        assertEquals(7L, reply.json.getLong("handle"))
        assertEquals(7L, reply.require().getLong("handle"))
    }

    @Test
    fun readsNativeErrors() {
        val reply =
            NativeReply(
                JSONObject(
                    """{"ok":false,"error":{"code":"io","message":"disk is full"}}""",
                ),
            )

        assertFalse(reply.ok)
        assertEquals("io", reply.code)
        assertEquals("disk is full", reply.message)
    }

    @Test
    fun requireThrowsTheNativeCode() {
        val reply =
            NativeReply(
                JSONObject(
                    """{"ok":false,"error":{"code":"unknown_handle","message":"gone"}}""",
                ),
            )

        val failure = runCatching { reply.require() }.exceptionOrNull()
        assertTrue(failure is NativeFailure)
        assertEquals("unknown_handle", (failure as NativeFailure).code)
        assertEquals("gone", failure.message)
    }

    @Test
    fun malformedRepliesBecomeBridgeFailures() {
        val failure = runCatching { native("not json") }.exceptionOrNull()

        assertTrue(failure is NativeFailure)
        assertEquals("bridge", (failure as NativeFailure).code)
        assertTrue(failure.message.orEmpty().startsWith("malformed native reply"))
    }

    @Test
    fun readsApiCodeAndHttpStatus() {
        val reply =
            NativeReply(
                JSONObject(
                    """{"ok":false,"error":{"code":"http_409","message":"HTTP 409 interpreter_mismatch","api_code":"interpreter_mismatch","http_status":409}}""",
                ),
            )

        assertFalse(reply.ok)
        assertEquals("interpreter_mismatch", reply.apiCode)
        assertEquals(409, reply.httpStatus)
        val failure = runCatching { reply.require() }.exceptionOrNull()
        assertTrue(failure is NativeFailure)
        assertEquals("http_409", (failure as NativeFailure).code)
        assertEquals("interpreter_mismatch", failure.apiCode)
        assertEquals(409, failure.httpStatus)
    }

    @Test
    fun missingApiFieldsStayNull() {
        val reply =
            NativeReply(
                JSONObject("""{"ok":false,"error":{"code":"http_403","message":"forbidden"}}"""),
            )

        assertEquals(null, reply.apiCode)
        assertEquals(null, reply.httpStatus)
    }
}
