package org.harmion.android.ui

internal enum class DiffKind { Context, Added, Removed }

internal data class DiffLine(
    val kind: DiffKind,
    val text: String,
    val oldLine: Int?,
    val newLine: Int?,
)

internal data class DiffResult(
    val lines: List<DiffLine>,
    val truncated: Boolean,
)

/**
 * Line diff for the compare screen. Common prefix and suffix are kept as
 * context; the changed middle uses an LCS table. Pathological inputs fall back
 * to "too large" rather than allocating an unbounded table on a phone.
 */
internal fun unifiedDiff(oldText: String, newText: String, maxCells: Long = 1_500_000L): DiffResult {
    val old = oldText.split('\n')
    val new = newText.split('\n')
    var prefix = 0
    while (prefix < old.size && prefix < new.size && old[prefix] == new[prefix]) prefix++
    var suffix = 0
    while (suffix < old.size - prefix &&
        suffix < new.size - prefix &&
        old[old.size - 1 - suffix] == new[new.size - 1 - suffix]
    ) {
        suffix++
    }
    val oldMiddle = old.subList(prefix, old.size - suffix)
    val newMiddle = new.subList(prefix, new.size - suffix)
    if (oldMiddle.isEmpty() && newMiddle.isEmpty()) {
        return DiffResult(contextLines(old, 0, prefix, 0, prefix) + contextLines(old, old.size - suffix, suffix, new.size - suffix, suffix), false)
    }
    if (oldMiddle.size.toLong() * newMiddle.size.toLong() > maxCells) {
        return DiffResult(emptyList(), truncated = true)
    }
    val table = Array(oldMiddle.size + 1) { IntArray(newMiddle.size + 1) }
    for (i in oldMiddle.indices.reversed()) {
        for (j in newMiddle.indices.reversed()) {
            table[i][j] =
                if (oldMiddle[i] == newMiddle[j]) {
                    table[i + 1][j + 1] + 1
                } else {
                    maxOf(table[i + 1][j], table[i][j + 1])
                }
        }
    }
    val lines = mutableListOf<DiffLine>()
    lines += contextLines(old, 0, prefix, 0, prefix)
    var i = 0
    var j = 0
    while (i < oldMiddle.size && j < newMiddle.size) {
        when {
            oldMiddle[i] == newMiddle[j] -> {
                lines += DiffLine(DiffKind.Context, oldMiddle[i], prefix + i + 1, prefix + j + 1)
                i++
                j++
            }
            table[i + 1][j] >= table[i][j + 1] -> {
                lines += DiffLine(DiffKind.Removed, oldMiddle[i], prefix + i + 1, null)
                i++
            }
            else -> {
                lines += DiffLine(DiffKind.Added, newMiddle[j], null, prefix + j + 1)
                j++
            }
        }
    }
    while (i < oldMiddle.size) {
        lines += DiffLine(DiffKind.Removed, oldMiddle[i], prefix + i + 1, null)
        i++
    }
    while (j < newMiddle.size) {
        lines += DiffLine(DiffKind.Added, newMiddle[j], null, prefix + j + 1)
        j++
    }
    lines += contextLines(old, old.size - suffix, suffix, new.size - suffix, suffix)
    return DiffResult(lines, truncated = false)
}

private fun contextLines(
    lines: List<String>,
    start: Int,
    count: Int,
    newStart: Int,
    newCount: Int,
): List<DiffLine> {
    if (count <= 0) return emptyList()
    return (0 until count).map { index ->
        DiffLine(DiffKind.Context, lines[start + index], start + index + 1, newStart + index + 1)
    }
}
