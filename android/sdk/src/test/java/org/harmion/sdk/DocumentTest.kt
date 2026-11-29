package org.harmion.sdk

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Parses the fixture shared with `crates/client-ffi/src/document.rs`, so a
 * change to the Rust wire shape or this parser fails one of the two suites.
 */
class DocumentTest {

    private fun contract(): JSONObject {
        val stream =
            javaClass.classLoader.getResourceAsStream("document-contract.json")
                ?: throw IllegalStateException("missing document-contract.json")
        return JSONObject(stream.bufferedReader().use { it.readText() })
    }

    private fun document(): Document =
        documentFromJson(contract().getJSONObject("expected").toString())

    @Test
    fun `parses the shared contract fixture`() {
        val blocks = document().blocks
        assertEquals(11, blocks.size)

        val heading = blocks[0] as Block.Heading
        assertEquals(BlockRange(0, 4, 1, 1), heading.range)
        assertEquals(1, heading.level)
        assertEquals("あ", heading.text)

        val paragraph = blocks[1] as Block.Paragraph
        assertEquals("😀", paragraph.text)

        val quote = blocks[2] as Block.Quote
        assertEquals("q", quote.text)

        val bullet = blocks[3] as Block.Bullet
        assertEquals(ListMarker.Bullet('-'), bullet.marker)
        assertEquals(0, bullet.indent)
        assertEquals(0, bullet.depth)
        assertEquals("b", bullet.text)

        val ordered = blocks[4] as Block.Bullet
        assertEquals(ListMarker.Ordered(1, '.'), ordered.marker)
        assertEquals("o", ordered.text)

        val code = blocks[5] as Block.Code
        assertEquals("rust", code.info)
        assertEquals("rust", code.language)
        assertEquals("x", code.text)
        assertTrue(code.closed)
    }

    @Test
    fun `parses the table with an empty cell`() {
        val table = document().blocks[6] as Block.Table
        assertEquals(listOf(Alignment.NONE, Alignment.NONE), table.align)
        assertEquals(2, table.rows.size)
        assertEquals("a", table.rows[0].cells[0].text)
        assertEquals("😀", table.rows[0].cells[1].text)
        val empty = table.rows[1].cells[0]
        assertEquals("", empty.text)
        assertEquals(empty.start, empty.end)
        assertEquals("2", table.rows[1].cells[1].text)
    }

    @Test
    fun `parses the embed variants`() {
        val blocks = document().blocks

        val fence = blocks[7] as Block.Embed.Fence
        assertEquals("hledger", fence.spec.preset)
        assertEquals("ledger", fence.spec.language)
        assertEquals(listOf("ledger"), fence.spec.kinds)
        assertNull(fence.spec.id)
        assertEquals("x", fence.body)

        val page = blocks[8] as Block.Embed.Page
        assertEquals("id:abc|L", page.raw)
        assertEquals("abc", page.id)
        assertEquals("L", page.label)
        assertNull(page.title)

        val query = blocks[9] as Block.Embed.Query
        assertEquals("q", query.text)

        val interpreter = blocks[10] as Block.Embed.Interpreter
        assertEquals("p/q", interpreter.provider)
        assertEquals("x", interpreter.args)
    }

    @Test
    fun `a failed reply throws`() {
        val error =
            capture {
                documentFromJson(
                    """{"ok":false,"error":{"code":"parse_error","message":"bad"}}"""
                )
            }
        assertEquals("parse_error", error.code)
    }

    @Test
    fun `a reply without blocks throws`() {
        val error = capture { documentFromJson("""{"ok":true}""") }
        assertEquals("parse_error", error.code)
    }

    private fun capture(block: () -> Unit): HarmionException {
        val error =
            try {
                block()
                null
            } catch (caught: HarmionException) {
                caught
            }
        assertNotNull(error)
        return error!!
    }
}
