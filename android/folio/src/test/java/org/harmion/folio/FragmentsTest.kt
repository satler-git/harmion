package org.harmion.folio

import org.harmion.sdk.Block as DocBlock
import org.harmion.sdk.BlockRange
import org.harmion.sdk.Document
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class FragmentsTest {

    private var offset = 0

    private fun range(): BlockRange {
        val start = offset
        offset += 1
        return BlockRange(start, offset, 1, 1)
    }

    private fun heading(level: Int, text: String) = DocBlock.Heading(range(), level, text)

    private fun paragraph(text: String) = DocBlock.Paragraph(range(), text)

    private val document =
        Document(
            listOf(
                heading(1, "A"),
                paragraph("a0"),
                heading(2, "A1"),
                paragraph("a1"),
                heading(2, "A2"),
                paragraph("a2"),
                heading(1, "B"),
                paragraph("b0"),
            ),
        )

    private fun text(block: DocBlock): String =
        when (block) {
            is DocBlock.Heading -> block.text
            is DocBlock.Paragraph -> block.text
            else -> ""
        }

    @Test
    fun `a heading fragment keeps its section`() {
        val blocks = blocksForFragment(document, "A")!!
        assertEquals(listOf("A", "a0", "A1", "a1", "A2", "a2"), blocks.map(::text))
    }

    @Test
    fun `a nested path selects the nested section`() {
        val blocks = blocksForFragment(document, "A#A1")!!
        assertEquals(listOf("A1", "a1"), blocks.map(::text))
    }

    @Test
    fun `a missing heading or a block reference is null`() {
        assertNull(blocksForFragment(document, "missing"))
        assertNull(blocksForFragment(document, "A#A1#deeper"))
        assertNull(blocksForFragment(document, "^block"))
    }

    @Test
    fun `no fragment keeps the whole document`() {
        assertEquals(8, blocksForFragment(document, null)?.size)
        assertEquals(8, blocksForFragment(document, "")?.size)
    }

    @Test
    fun `headings match case-insensitively and with surrounding spaces`() {
        assertEquals(6, blocksForFragment(document, "  a  ")?.size)
    }
}
