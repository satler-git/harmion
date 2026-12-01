package org.harmion.folio

import org.harmion.folio.core.excerpt as coreExcerpt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Exercises the UniFFI document core on the host JVM. */
class FolioDocumentsTest {
    @Test
    fun `the core parses the shared block model`() {
        val document = FolioDocuments.parse("# 見出し\n\n> a\n> b\n\n```rust\nx\n```\n")
        assertEquals(3, document.blocks.size)
        assertEquals("見出し", (document.blocks[0] as Block.Heading).text)
        assertEquals("a\nb", (document.blocks[1] as Block.Quote).text)
        assertEquals("rust", (document.blocks[2] as Block.Code).language)
    }

    @Test
    fun `normalization is the core rule`() {
        assertEquals("text\n", FolioDocuments.normalizeBody("text"))
        assertEquals("\n", FolioDocuments.normalizeBody(""))
    }

    @Test
    fun `japanese table cells are replaced from utf16 spans`() {
        val body = "| あ | い |\n|---|---|\n| う | え |\n"
        val table = FolioDocuments.parse(body).blocks.filterIsInstance<Block.Table>().single()
        val edited = table.rows.map { row -> row.cells.map { it.text + "!" } }

        assertEquals(
            "| あ! | い! |\n|---|---|\n| う! | え! |\n",
            replaceTableCells(body, table, edited),
        )
    }

    @Test
    fun `a japanese multi line fence is removed as a whole`() {
        val body =
            buildString {
                append("a\n")
                append("!```hledger\n")
                repeat(10) { append("日本語の行").append(it).append('\n') }
                append("```\n")
            }
        val fence =
            FolioDocuments.parse(body).blocks.filterIsInstance<Block.Embed.Fence>().single()
        val range = embedRemovalRange(body, fence.range.start, fence.range.end - fence.range.start)!!

        assertEquals("a\n", body.removeRange(range.first, range.last + 1))
    }

    @Test
    fun `highlight offsets survive normalization length changes`() {
        assertEquals(listOf(3 until 4), searchHighlight("abc㈱", "株"))
        assertEquals(listOf(0 until 3), searchHighlight("ＡＢＣ", "abc"))
    }

    @Test
    fun `the excerpt does not cut a character normalization rewrote`() {
        assertEquals("…㈱", coreExcerpt("abc㈱", "株", 0))

        val body = "Ａ".repeat(120) + "needle" + "㈱".repeat(120)
        val page = Page(id = "a", title = "note", body = body, kinds = emptySet(), updatedAt = 0)
        val hit = searchPages(listOf(page), "needle").single()
        assertTrue(hit.excerpt.contains("needle"))
        assertTrue(hit.excerpt.contains("Ａ"))
        assertTrue(hit.excerpt.contains("㈱"))
    }
}
