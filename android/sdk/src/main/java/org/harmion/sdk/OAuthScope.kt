package org.harmion.sdk

import java.nio.charset.CodingErrorAction
import java.util.Base64
import org.json.JSONArray
import org.json.JSONObject

/** Interpreter v2 grant specification (read/write filters plus pattern sets). */
data class GrantSpec(
    val read: Filter? = null,
    val write: Filter? = null,
    val providePatterns: List<String> = emptyList(),
    val callPatterns: List<String> = emptyList(),
) {
    fun toJson(): JSONObject =
        JSONObject().apply {
            read?.let { put("read", it.toJson()) }
            write?.let { put("write", it.toJson()) }
            put("provide_patterns", JSONArray(providePatterns))
            put("call_patterns", JSONArray(callPatterns))
        }

    companion object {
        /**
         * Parse the node's OAuth `scope` string.
         *
         * Filters are `read:all`, `write:all`, `read:kind:<b64url>` and
         * `write:kind:<b64url>`. Interpreter v2 patterns are
         * `call:<b64url(pattern)>` and `provide:<b64url(pattern)>`.
         */
        fun parseScope(scope: String): GrantSpec {
            var readAll = false
            var writeAll = false
            val readKinds = mutableListOf<String>()
            val writeKinds = mutableListOf<String>()
            val callPatterns = mutableListOf<String>()
            val providePatterns = mutableListOf<String>()
            for (grant in scope.split(WHITESPACE).filter { it.isNotEmpty() }) {
                when {
                    grant == "read:all" -> readAll = true
                    grant == "write:all" -> writeAll = true
                    grant.startsWith("read:kind:") ->
                        readKinds += decodeScopeKind(grant.removePrefix("read:kind:"))
                    grant.startsWith("write:kind:") ->
                        writeKinds += decodeScopeKind(grant.removePrefix("write:kind:"))
                    grant.startsWith("call:") ->
                        callPatterns += decodeScopePattern(grant.removePrefix("call:"))
                    grant.startsWith("provide:") ->
                        providePatterns += decodeScopePattern(grant.removePrefix("provide:"))
                    else -> throw HarmionException("invalid_scope", "unknown OAuth scope grant: $grant")
                }
            }
            validateScopePatterns(callPatterns)
            validateScopePatterns(providePatterns)
            return GrantSpec(
                read = scopeFilter(readAll, readKinds),
                write = scopeFilter(writeAll, writeKinds),
                providePatterns = providePatterns,
                callPatterns = callPatterns,
            )
        }
    }
}

/** Top-level alias for [GrantSpec.parseScope]. */
fun parseScope(scope: String): GrantSpec = GrantSpec.parseScope(scope)

private val WHITESPACE = Regex("\\s+")
private const val MAX_KIND_BYTES = 256

private fun scopeFilter(all: Boolean, kinds: List<String>): Filter? {
    if (all) {
        if (kinds.isNotEmpty()) {
            throw HarmionException("invalid_scope", "scope mixes all and kinds")
        }
        return Filter.All
    }
    if (kinds.isEmpty()) return null
    return Filter.Kinds(kinds.distinct())
}

private fun validateScopePatterns(patterns: List<String>) {
    try {
        Patterns.validatePatterns(patterns)
    } catch (error: IllegalArgumentException) {
        throw HarmionException("invalid_scope", error.message ?: "invalid OAuth scope pattern", error)
    }
}

private fun decodeScopeText(encoded: String): String {
    val bytes =
        try {
            Base64.getUrlDecoder().decode(encoded)
        } catch (_: IllegalArgumentException) {
            throw HarmionException("invalid_scope", "invalid base64url OAuth scope value")
        }
    return try {
        Charsets.UTF_8
            .newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(java.nio.ByteBuffer.wrap(bytes))
            .toString()
    } catch (_: java.nio.charset.CharacterCodingException) {
        throw HarmionException("invalid_scope", "OAuth scope value is not UTF-8")
    }
}

private fun decodeScopeKind(encoded: String): String {
    val kind = decodeScopeText(encoded)
    if (kind.isEmpty() || kind.toByteArray(Charsets.UTF_8).size > MAX_KIND_BYTES) {
        throw HarmionException("invalid_scope", "invalid OAuth scope kind")
    }
    return kind
}

private fun decodeScopePattern(encoded: String): String {
    val pattern = decodeScopeText(encoded)
    if (!Patterns.isValidPattern(pattern)) {
        throw HarmionException("invalid_scope", "invalid OAuth scope pattern: $pattern")
    }
    return pattern
}
