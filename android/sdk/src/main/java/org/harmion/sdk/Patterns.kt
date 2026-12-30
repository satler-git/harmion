package org.harmion.sdk

/**
 * Interpreter v2 namespace pattern grammar.
 *
 * A pattern is either an individual hierarchical name (`wiki/outline`), a
 * namespace wildcard (`wiki/` followed by `*`), or the universal `*`.
 */
object Patterns {
    const val MAX_PATTERN_BYTES = 128
    const val MAX_PATTERNS = 64

    fun isWildcard(pattern: String): Boolean = pattern == "*" || pattern.endsWith("/*")

    fun wildcardPatterns(patterns: List<String>): List<String> = patterns.filter(::isWildcard)

    fun isValidSegment(segment: String): Boolean {
        if (segment.isEmpty()) return false
        val first = segment[0]
        if (first !in 'a'..'z' && first !in '0'..'9') return false
        return segment.all {
            it in 'a'..'z' || it in '0'..'9' || it == '.' || it == '_' || it == '-'
        }
    }

    fun isValidName(name: String): Boolean {
        if (name.isEmpty() || name.length > MAX_PATTERN_BYTES) return false
        val segments = name.split('/')
        if (segments.size < 2) return false
        return segments.all(::isValidSegment)
    }

    fun isValidPattern(pattern: String): Boolean {
        if (pattern.isEmpty() || pattern.length > MAX_PATTERN_BYTES) return false
        if (pattern == "*") return true
        if (pattern.endsWith("/*")) {
            val prefix = pattern.dropLast(2)
            if (prefix.isEmpty()) return false
            return prefix.split('/').all(::isValidSegment)
        }
        return isValidName(pattern)
    }

    fun validatePattern(pattern: String) {
        require(isValidPattern(pattern)) { "invalid Interpreter pattern: $pattern" }
    }

    fun validatePatterns(patterns: List<String>) {
        require(patterns.size <= MAX_PATTERNS) { "at most $MAX_PATTERNS Interpreter patterns" }
        val seen = mutableSetOf<String>()
        patterns.forEach { pattern ->
            validatePattern(pattern)
            require(seen.add(pattern)) { "duplicate Interpreter pattern: $pattern" }
        }
    }

    fun matches(pattern: String, name: String): Boolean {
        if (!isValidPattern(pattern) || !isValidName(name)) return false
        if (pattern == "*") return true
        if (pattern.endsWith("/*")) {
            val prefix = pattern.dropLast(2)
            return name.length > prefix.length &&
                name.startsWith(prefix) &&
                name[prefix.length] == '/'
        }
        return pattern == name
    }

    fun matches(patterns: List<String>, name: String): Boolean =
        patterns.any { matches(it, name) }
}
