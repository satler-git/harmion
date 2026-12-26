package org.harmion.folio

import org.harmion.folio.core.CollectionTerm

/**
 * One parsed wiki body, in the same shape the desktop GUI uses.
 *
 * Offsets are UTF-16 code units, matching [String] indices, and blocks cover
 * whole lines. Table cells keep the absolute span of their trimmed text so an
 * editor can replace one cell without rewriting the table.
 */
data class Document(val blocks: List<Block>)

data class BlockRange(val start: Int, val end: Int, val startLine: Int, val endLine: Int)

sealed interface Block {
    val range: BlockRange

    data class Heading(
        override val range: BlockRange,
        val level: Int,
        val text: String,
    ) : Block

    data class Paragraph(
        override val range: BlockRange,
        val text: String,
    ) : Block

    data class Quote(
        override val range: BlockRange,
        val text: String,
    ) : Block

    data class Bullet(
        override val range: BlockRange,
        val marker: ListMarker,
        val indent: Int,
        val depth: Int,
        val text: String,
    ) : Block

    data class Code(
        override val range: BlockRange,
        val info: String,
        val language: String,
        val text: String,
        val closed: Boolean,
    ) : Block

    data class Table(
        override val range: BlockRange,
        val align: List<Alignment>,
        val rows: List<TableRow>,
    ) : Block

    sealed interface Embed : Block {
        data class Page(
            override val range: BlockRange,
            val raw: String,
            val id: String?,
            val title: String?,
            val fragment: String?,
            val label: String?,
        ) : Embed

        data class Fence(
            override val range: BlockRange,
            val spec: FenceSpec,
            val body: String,
            val closed: Boolean,
        ) : Embed

        data class Query(
            override val range: BlockRange,
            val text: String,
            val terms: List<CollectionTerm>?,
        ) : Embed

        data class Interpreter(
            override val range: BlockRange,
            val provider: String,
            val args: String,
        ) : Embed
    }
}

sealed interface ListMarker {
    data class Bullet(val char: Char) : ListMarker

    data class Ordered(val number: Long, val delimiter: Char) : ListMarker
}

enum class Alignment { NONE, LEFT, CENTER, RIGHT }

data class FenceSpec(
    val preset: String,
    val language: String,
    val kinds: List<String>,
    val id: String?,
)

data class TableRow(val line: Int, val cells: List<TableCell>)

data class TableCell(val text: String, val start: Int, val end: Int)
typealias TableAlignment = Alignment

/** One inline span of a text run. Markers are syntax; Hidden is link syntax. */
enum class InlineKind { TEXT, CODE, LINK, MARKER, HIDDEN, WEB_LINK }

data class InlineSpan(
    val start: Int,
    val end: Int,
    val kind: InlineKind,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val strike: Boolean = false,
    val target: String? = null,
    val label: String? = null,
)

/** Text plus selection returned by a core editor operation. */
data class EditResult(val text: String, val start: Int, val end: Int)
