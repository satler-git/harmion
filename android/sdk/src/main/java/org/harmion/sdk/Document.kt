package org.harmion.sdk

import org.harmion.sdk.core.HarmionNative
import org.harmion.sdk.core.nativeReply
import org.json.JSONArray
import org.json.JSONObject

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

object Documents {
    /** Parse a wiki body with the shared Rust parser. */
    fun parse(body: String): Document = documentFromJson(HarmionNative.parseDocument(body))
}

internal fun documentFromJson(raw: String): Document =
    nativeReply(raw) { json ->
        try {
            val blocks =
                json.optJSONArray("blocks")
                    ?: throw HarmionException("parse_error", "document has no blocks")
            Document(List(blocks.length()) { blockFromJson(blocks.getJSONObject(it)) })
        } catch (error: HarmionException) {
            throw error
        } catch (error: Exception) {
            throw HarmionException("parse_error", "malformed document: ${error.message}", error)
        }
    }

private fun blockFromJson(json: JSONObject): Block {
    val range =
        BlockRange(
            start = json.getInt("start"),
            end = json.getInt("end"),
            startLine = json.getInt("startLine"),
            endLine = json.getInt("endLine"),
        )
    return when (val kind = json.getString("kind")) {
        "heading" -> Block.Heading(range, json.getInt("level"), json.getString("text"))
        "paragraph" -> Block.Paragraph(range, json.getString("text"))
        "quote" -> Block.Quote(range, json.getString("text"))
        "bullet" ->
            Block.Bullet(
                range = range,
                marker = markerFromJson(json.getJSONObject("marker")),
                indent = json.getInt("indent"),
                depth = json.getInt("depth"),
                text = json.getString("text"),
            )
        "code" ->
            Block.Code(
                range = range,
                info = json.getString("info"),
                language = json.getString("language"),
                text = json.getString("text"),
                closed = json.getBoolean("closed"),
            )
        "table" ->
            Block.Table(
                range = range,
                align = alignments(json),
                rows = tableRows(json.getJSONArray("rows")),
            )
        "embed" -> embedFromJson(range, json)
        else -> throw HarmionException("parse_error", "unknown block kind: $kind")
    }
}

private fun embedFromJson(range: BlockRange, json: JSONObject): Block =
    when (val kind = json.getString("embed")) {
        "page" ->
            Block.Embed.Page(
                range = range,
                raw = json.getString("raw"),
                id = json.stringOrNull("id"),
                title = json.stringOrNull("title"),
                fragment = json.stringOrNull("fragment"),
                label = json.stringOrNull("label"),
            )
        "fence" -> {
            val spec = json.getJSONObject("spec")
            Block.Embed.Fence(
                range = range,
                spec =
                    FenceSpec(
                        preset = spec.getString("preset"),
                        language = spec.getString("language"),
                        kinds = strings(spec.getJSONArray("kinds")),
                        id = spec.stringOrNull("id"),
                    ),
                body = json.getString("body"),
                closed = json.getBoolean("closed"),
            )
        }
        "query" -> Block.Embed.Query(range, json.getString("text"))
        "interpreter" ->
            Block.Embed.Interpreter(
                range = range,
                provider = json.getString("provider"),
                args = json.getString("args"),
            )
        else -> throw HarmionException("parse_error", "unknown embed kind: $kind")
    }

private fun markerFromJson(json: JSONObject): ListMarker =
    when (val type = json.getString("type")) {
        "bullet" -> ListMarker.Bullet(json.getString("char").firstOrNull() ?: '-')
        "ordered" ->
            ListMarker.Ordered(
                number = json.getLong("number"),
                delimiter = json.getString("delimiter").firstOrNull() ?: '.',
            )
        else -> throw HarmionException("parse_error", "unknown list marker: $type")
    }

private fun alignments(json: JSONObject): List<Alignment> {
    val array =
        json.optJSONArray("align")
            ?: throw HarmionException("parse_error", "table has no alignment")
    return List(array.length()) {
        when (val value = array.getString(it)) {
            "none" -> Alignment.NONE
            "left" -> Alignment.LEFT
            "center" -> Alignment.CENTER
            "right" -> Alignment.RIGHT
            else -> throw HarmionException("parse_error", "unknown alignment: $value")
        }
    }
}

private fun tableRows(array: JSONArray): List<TableRow> =
    List(array.length()) { index ->
        val row = array.getJSONObject(index)
        val cells = row.getJSONArray("cells")
        TableRow(
            line = row.getInt("line"),
            cells =
                List(cells.length()) { cellIndex ->
                    val cell = cells.getJSONObject(cellIndex)
                    TableCell(
                        text = cell.getString("text"),
                        start = cell.getInt("start"),
                        end = cell.getInt("end"),
                    )
                },
        )
    }

private fun strings(array: JSONArray): List<String> = List(array.length()) { array.getString(it) }

private fun JSONObject.stringOrNull(key: String): String? = if (isNull(key)) null else optString(key)
