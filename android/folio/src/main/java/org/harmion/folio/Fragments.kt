package org.harmion.folio

import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.Document

/**
 * The blocks a `#section` embed shows: the heading and its body up to the next
 * heading of the same or a higher level. `#A#B` selects a nested heading.
 *
 * Returns null when the heading path is missing or a block (`^`) reference is
 * requested, so the caller can show a placeholder instead of the whole page.
 */
fun blocksForFragment(document: Document, fragment: String?): List<DocBlock>? {
    if (fragment.isNullOrBlank()) return document.blocks
    if (fragment.startsWith("^")) return null
    val path = fragment.split('#').map { it.trim() }.filter { it.isNotEmpty() }
    if (path.isEmpty()) return document.blocks

    var start = 0
    var end = document.blocks.size
    var level = 0
    for (segment in path) {
        var found = -1
        for (index in start until end) {
            val heading = document.blocks[index] as? DocBlock.Heading ?: continue
            if (heading.level > level && heading.text.trim().equals(segment, ignoreCase = true)) {
                found = index
                break
            }
        }
        if (found < 0) return null
        val heading = document.blocks[found] as DocBlock.Heading
        start = found
        level = heading.level
        end = document.blocks.size
        for (index in found + 1 until document.blocks.size) {
            val next = document.blocks[index] as? DocBlock.Heading ?: continue
            if (next.level <= level) {
                end = index
                break
            }
        }
    }
    return document.blocks.subList(start, end)
}
