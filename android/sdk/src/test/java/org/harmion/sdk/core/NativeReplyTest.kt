package org.harmion.sdk.core

import org.harmion.sdk.HarmionException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NativeReplyTest {
    private fun failure(raw: String): HarmionException {
        val error = runCatching { nativeReply(raw) { it } }.exceptionOrNull()
        assertTrue(error is HarmionException)
        return error as HarmionException
    }

    @Test
    fun parsesApiCodeAndHttpStatusWhileKeepingHttpCode() {
        val error =
            failure(
                """{"ok":false,"error":{"code":"http_409","message":"HTTP 409 interpreter_mismatch","api_code":"interpreter_mismatch","http_status":409}}""",
            )

        assertEquals("http_409", error.code)
        assertEquals("interpreter_mismatch", error.apiCode)
        assertEquals(409, error.httpStatus)
    }

    @Test
    fun keepsExistingHttpCompatibilityWithoutApiFields() {
        val error =
            failure(
                """{"ok":false,"error":{"code":"http_403","message":"forbidden"}}""",
            )

        assertEquals("http_403", error.code)
        assertNull(error.apiCode)
        assertNull(error.httpStatus)
    }

    @Test
    fun parsesEveryV2InterpreterErrorCode() {
        for (code in listOf(
            "interpreter_mismatch",
            "interpreter_not_approved",
            "interpreter_name_conflict",
            "invocation_id_conflict",
            "interpreter_cancelled",
            "interpreter_buffer_exhausted",
            "interpreter_invalid_response",
        )) {
            val error =
                failure(
                    """{"ok":false,"error":{"code":"http_409","message":"$code","api_code":"$code","http_status":409}}""",
                )
            assertEquals(code, error.apiCode)
            assertEquals(409, error.httpStatus)
            assertEquals("http_409", error.code)
        }
    }
}
