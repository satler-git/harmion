package org.harmion.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class DocumentTest {

    private val sample =
        """
        {"ok":true,"blocks":[
        {"kind":"heading","start":0,"end":4,"startLine":1,"endLine":1,"level":1,"text":"あ"},
        {"kind":"paragraph","start":5,"end":8,"startLine":3,"endLine":3,"text":"😀"},
        {"kind":"bullet","start":9,"end":12,"startLine":4,"endLine":4,
         "marker":{"type":"ordered","number":2,"delimiter":"."},"indent":2,"depth":1,"text":"b"},
        {"kind":"code","start":13,"end":20,"startLine":5,"endLine":7,
         "info":"rust","language":"rust","text":"fn x() {}","closed":true},
        {"kind":"table","start":21,"end":30,"startLine":8,"endLine":10,
         "align":["left","right"],
         "rows":[{"line":8,"cells":[{"text":"あ","start":23,"end":24},{"text":"😀","start":25,"end":27}]}]},
        {"kind":"embed","start":31,"end":40,"startLine":11,"endLine":11,
         "embed":"page","raw":"id:abc|Title","id":"abc","title":null,"fragment":null,"label":"Title"},
        {"kind":"embed","start":41,"end":50,"startLine":12,"endLine":12,
         "embed":"fence","spec":{"preset":"hledger","language":"ledger","kinds":["ledger"],"id":null},
         "body":"","closed":true},
        {"kind":"embed","start":51,"end":60,"startLine":13,"endLine":13,
         "embed":"query","text":"kind=capture"},
        {"kind":"embed","start":61,"end":70,"startLine":14,"endLine":14,
         "embed":"interpreter","provider":"ledger/balance","args":"query(x: 1)"}
        ]}
        """.trimIndent()

    @Test
    fun `parses every block kind`() {
        val document = documentFromJson(sample)
        assertEquals(9, document.blocks.size)

        val heading = document.blocks[0] as Block.Heading
        assertEquals(0, heading.range.start)
        assertEquals(4, heading.range.end)
        assertEquals(1, heading.level)
        assertEquals("あ", heading.text)

        val paragraph = document.blocks[1] as Block.Paragraph
        assertEquals("😀", paragraph.text)
        assertEquals(3, paragraph.range.startLine)

        val bullet = document.blocks[2] as Block.Bullet
        assertEquals(ListMarker.Ordered(2, '.'), bullet.marker)
        assertEquals(2, bullet.indent)
        assertEquals(1, bullet.depth)

        val code = document.blocks[3] as Block.Code
        assertEquals("rust", code.language)
        assertEquals("fn x() {}", code.text)
        assertEquals(true, code.closed)
    }

    @Test
    fun `parses tables and embeds`() {
        val document = documentFromJson(sample)

        val table = document.blocks[4] as Block.Table
        assertEquals(listOf(Alignment.LEFT, Alignment.RIGHT), table.align)
        assertEquals(1, table.rows.size)
        assertEquals(8, table.rows[0].line)
        assertEquals("あ", table.rows[0].cells[0].text)
        assertEquals(23, table.rows[0].cells[0].start)
        assertEquals(24, table.rows[0].cells[0].end)
        assertEquals("😀", table.rows[0].cells[1].text)

        val page = document.blocks[5] as Block.Embed.Page
        assertEquals("abc", page.id)
        assertEquals("Title", page.label)
        assertNull(page.title)

        val fence = document.blocks[6] as Block.Embed.Fence
        assertEquals("hledger", fence.spec.preset)
        assertEquals(listOf("ledger"), fence.spec.kinds)
        assertNull(fence.spec.id)

        val query = document.blocks[7] as Block.Embed.Query
        assertEquals("kind=capture", query.text)

        val interpreter = document.blocks[8] as Block.Embed.Interpreter
        assertEquals("ledger/balance", interpreter.provider)
        assertEquals("query(x: 1)", interpreter.args)
    }

    @Test
    fun `a failed reply throws`() {
        val error =
            try {
                documentFromJson("""{"ok":false,"error":{"code":"parse_error","message":"bad"}}""")
                null
            } catch (caught: HarmionException) {
                caught
            }
        assertNotNull(error)
        assertEquals("parse_error", error!!.code)
    }
}
