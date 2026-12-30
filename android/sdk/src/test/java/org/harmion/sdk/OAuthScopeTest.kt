package org.harmion.sdk

import java.util.Base64
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class OAuthScopeTest {
    private fun b64(text: String): String =
        Base64.getUrlEncoder().withoutPadding().encodeToString(text.toByteArray(Charsets.UTF_8))

    @Test
    fun parsesFiltersAndPatternGrants() {
        val scope =
            "read:kind:${b64("wiki")} write:all " +
                "call:${b64("wiki/*")} provide:${b64("ledger/balance")}"
        val grants = parseScope(scope)

        assertEquals(Filter.Kinds(listOf("wiki")), grants.read)
        assertEquals(Filter.All, grants.write)
        assertEquals(listOf("wiki/*"), grants.callPatterns)
        assertEquals(listOf("ledger/balance"), grants.providePatterns)
    }

    @Test
    fun wildcardPatternsAreAcceptedAndMissingFiltersStayNull() {
        val grants = parseScope("call:${b64("*")} provide:${b64("*")}")

        assertNull(grants.read)
        assertNull(grants.write)
        assertEquals(listOf("*"), grants.callPatterns)
        assertEquals(listOf("*"), grants.providePatterns)
    }

    @Test
    fun invalidScopeValuesAreRejected() {
        for (scope in listOf(
            "call:not-base64!",
            "unknown:thing",
            "call:${b64("bad*")}",
            "call:${b64("wiki/*")} call:${b64("wiki/*")}",
            "read:all read:kind:${b64("wiki")}",
        )) {
            var failed = false
            try {
                parseScope(scope)
            } catch (_: HarmionException) {
                failed = true
            }
            assertTrue("expected $scope to fail", failed)
        }
    }

    @Test
    fun authorizationExposesParsedGrants() {
        val authorization =
            Authorization(
                clientId = "client",
                accessToken = "access",
                refreshToken = "refresh",
                expiresInSeconds = 600,
                scope = "read:all call:${b64("wiki/*")}",
            )

        assertEquals(listOf("wiki/*"), authorization.grants?.callPatterns)
        assertEquals(Filter.All, authorization.grants?.read)
    }
}
