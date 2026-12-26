package org.harmion.folio

import org.harmion.folio.core.Alignment as CoreAlignment
import org.harmion.folio.core.Block as CoreBlock
import org.harmion.folio.core.BlockKind
import org.harmion.folio.core.Embed as CoreEmbed
import org.harmion.folio.core.ListMarker as CoreListMarker
import org.harmion.folio.core.EditorEdit as CoreEdit
import org.harmion.folio.core.OutlineItem as CoreOutlineItem
import org.harmion.folio.core.canMoveOutlineItem as coreCanMoveOutlineItem
import org.harmion.folio.core.foldRange as coreFoldRange
import org.harmion.folio.core.hiddenLineIndices as coreHiddenLineIndices
import org.harmion.folio.core.lineIndexOf as coreLineIndexOf
import org.harmion.folio.core.listControlForLine as coreListControlForLine
import org.harmion.folio.core.visibleListControls as coreVisibleListControls
import org.harmion.folio.core.moveOutlineItem as coreMoveOutlineItem
import org.harmion.folio.core.outlineHasChildren as coreOutlineHasChildren
import org.harmion.folio.core.outlineItemAt as coreOutlineItemAt
import org.harmion.folio.core.outlineSubtreeEnd as coreOutlineSubtreeEnd
import org.harmion.folio.core.retainFolds as coreRetainFolds
import org.harmion.folio.core.tapOnOutlineMarker as coreTapOnOutlineMarker
import org.harmion.folio.core.toggleFold as coreToggleFold
import org.harmion.folio.core.InlineKind as CoreInlineKind
import org.harmion.folio.core.backspaceOutdent as coreBackspaceOutdent
import org.harmion.folio.core.continueList as coreContinueList
import org.harmion.folio.core.indentSelection as coreIndentSelection
import org.harmion.folio.core.toggleBullet as coreToggleBullet
import org.harmion.folio.core.toggleQuote as coreToggleQuote
import org.harmion.folio.core.Link as CoreLink
import org.harmion.folio.core.parseLinks as coreParseLinks
import org.harmion.folio.core.InlineSpan as CoreInlineSpan
import org.harmion.folio.core.inlineSpans as coreInlineSpans
import org.harmion.folio.core.normalizeBody as coreNormalizeBody
import org.harmion.folio.core.parseDocument

/**
 * Bridge from the UniFFI document core to the renderer's model.
 *
 * Parsing lives in `harmion-folio-ffi` (wiki-core); this file only copies the
 * returned records into the UI model. It must not grow parsing rules.
 */
object FolioDocuments {
    fun parse(body: String): Document = parseDocument(body).let { document ->
        Document(document.blocks.map(::block))
    }

    fun normalizeBody(body: String): String = coreNormalizeBody(body)

    fun toggleBullet(text: String, start: Int, end: Int): EditResult =
        coreToggleBullet(text, start, end).toResult()

    fun toggleQuote(text: String, start: Int, end: Int): EditResult =
        coreToggleQuote(text, start, end).toResult()

    fun indentSelection(
        text: String,
        start: Int,
        end: Int,
        indent: Boolean,
        unit: String = "  ",
    ): EditResult = coreIndentSelection(text, start, end, indent, unit).toResult()

    fun backspaceOutdent(text: String, cursor: Int, unit: String = "  "): EditResult? =
        coreBackspaceOutdent(text, cursor, unit)?.toResult()

    fun continueList(
        old: String,
        newText: String,
        caret: Int,
        composing: Boolean,
        unit: String = "  ",
    ): EditResult? = coreContinueList(old, newText, caret, composing, unit)?.toResult()

    private fun CoreEdit.toResult() = EditResult(text, start, end)

    fun listControlForLine(
        text: String,
        lineStart: Int,
        foldedStarts: Set<Int>,
    ): org.harmion.folio.core.ListControl? =
        coreListControlForLine(text, lineStart, foldedStarts.toList())

    fun visibleListControls(
        text: String,
        activeLines: Set<Int>,
        foldedStarts: Set<Int>,
    ): List<org.harmion.folio.core.ListControl> =
        coreVisibleListControls(text, activeLines.toList(), foldedStarts.toList())

    fun parseLinks(text: String): List<Link> = coreParseLinks(text).map { Link(it.raw) }

    fun sourceLinks(text: String): List<SourceLink> =
        coreParseLinks(text).map { link ->
            SourceLink(start = link.start, end = link.end, target = link.target)
        }

    fun inlineSpans(text: String): List<InlineSpan> =
        coreInlineSpans(text).map { span ->
            InlineSpan(
                start = span.start,
                end = span.end,
                kind = when (span.kind) {
                    CoreInlineKind.TEXT -> InlineKind.TEXT
                    CoreInlineKind.CODE -> InlineKind.CODE
                    CoreInlineKind.WEB_LINK -> InlineKind.WEB_LINK
                    CoreInlineKind.LINK -> InlineKind.LINK
                    CoreInlineKind.MARKER -> InlineKind.MARKER
                    CoreInlineKind.HIDDEN -> InlineKind.HIDDEN
                },
                bold = span.bold,
                italic = span.italic,
                strike = span.strike,
                target = span.target,
                label = span.label,
            )
        }

    private fun block(block: CoreBlock): Block {
        val range = BlockRange(block.start, block.end, block.startLine, block.endLine)
        return when (val kind = block.kind) {
            is BlockKind.Heading -> Block.Heading(range, kind.level, kind.text)
            is BlockKind.Paragraph -> Block.Paragraph(range, kind.text)
            is BlockKind.Quote -> Block.Quote(range, kind.text)
            is BlockKind.Bullet ->
                Block.Bullet(
                    range = range,
                    marker = marker(kind.marker),
                    indent = kind.indent,
                    depth = kind.depth,
                    text = kind.text,
                )
            is BlockKind.Code ->
                Block.Code(
                    range = range,
                    info = kind.info,
                    language = kind.language,
                    text = kind.text,
                    closed = kind.closed,
                )
            is BlockKind.Table ->
                Block.Table(
                    range = range,
                    align = kind.align.map(::alignment),
                    rows = kind.rows.map(::row),
                )
            is BlockKind.Embed -> embed(range, kind.embed)
        }
    }

    private fun embed(range: BlockRange, embed: CoreEmbed): Block.Embed =
        when (embed) {
            is CoreEmbed.Page ->
                Block.Embed.Page(range, embed.raw, embed.id, embed.title, embed.fragment, embed.label)
            is CoreEmbed.Fence ->
                Block.Embed.Fence(
                    range = range,
                    spec =
                        FenceSpec(
                            preset = embed.spec.preset,
                            language = embed.spec.language,
                            kinds = embed.spec.kinds,
                            id = embed.spec.id,
                        ),
                    body = embed.body,
                    closed = embed.closed,
                )
            is CoreEmbed.Query -> Block.Embed.Query(range, embed.text, embed.terms)
            is CoreEmbed.Interpreter -> Block.Embed.Interpreter(range, embed.provider, embed.args)
        }

    private fun marker(marker: CoreListMarker): ListMarker =
        when (marker) {
            is CoreListMarker.Bullet -> ListMarker.Bullet(marker.marker.firstOrNull() ?: '-')
            is CoreListMarker.Ordered ->
                ListMarker.Ordered(marker.number, marker.delimiter.firstOrNull() ?: '.')
        }

    private fun alignment(alignment: CoreAlignment): Alignment =
        when (alignment) {
            CoreAlignment.NONE -> Alignment.NONE
            CoreAlignment.LEFT -> Alignment.LEFT
            CoreAlignment.CENTER -> Alignment.CENTER
            CoreAlignment.RIGHT -> Alignment.RIGHT
        }

    private fun row(row: org.harmion.folio.core.TableRow): TableRow =
        TableRow(
            line = row.line,
            cells = row.cells.map { TableCell(it.text, it.start, it.end) },
        )

fun outlineItemAt(text: String, offset: Int): OutlineItem? =
    coreOutlineItemAt(text, offset)?.toLocal()

fun outlineHasChildren(text: String, item: OutlineItem): Boolean =
    coreOutlineHasChildren(text, item.toCore())

fun outlineSubtreeEnd(text: String, item: OutlineItem): Int =
    coreOutlineSubtreeEnd(text, item.toCore())

fun foldRange(text: String, item: OutlineItem): IntRange? =
    coreFoldRange(text, item.toCore())?.let { it.start..it.end }

fun hiddenLineIndices(text: String, foldedStarts: Set<Int>): Set<Int> =
    coreHiddenLineIndices(text, foldedStarts.toList()).toSet()

fun toggleFold(text: String, foldedStarts: Set<Int>, lineStart: Int): Set<Int> =
    coreToggleFold(text, foldedStarts.toList(), lineStart).toSet()

fun retainFolds(text: String, foldedStarts: Set<Int>): Set<Int> =
    coreRetainFolds(text, foldedStarts.toList()).toSet()

fun moveOutlineItem(text: String, start: Int, end: Int, up: Boolean): EditResult? =
    coreMoveOutlineItem(text, start, end, up)?.toResult()

fun canMoveOutlineItem(text: String, start: Int, up: Boolean): Boolean =
    coreCanMoveOutlineItem(text, start, up)

fun tapOnOutlineMarker(text: String, offset: Int): OutlineItem? =
    coreTapOnOutlineMarker(text, offset)?.toLocal()

fun lineIndexOf(text: String, offset: Int): Int = coreLineIndexOf(text, offset)

private fun CoreOutlineItem.toLocal() =
    OutlineItem(
        start = start,
        end = end,
        indent = indent,
        markerStart = markerStart,
        contentStart = contentStart,
        ordered = ordered,
    )

private fun OutlineItem.toCore() =
    CoreOutlineItem(
        start = start,
        end = end,
        indent = indent,
        markerStart = markerStart,
        contentStart = contentStart,
        ordered = ordered,
    )
}
