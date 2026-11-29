package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Test

class EmbedPreviewTest {
    @Test
    fun `blank bodies have no preview`() {
        assertEquals("", embedPreview("  \n\n\t"))
    }

    @Test
    fun `the first lines are trimmed and joined`() {
        assertEquals("a b", embedPreview("\n a \n\n b \n c"))
    }

    @Test
    fun `long text is clipped at the limit`() {
        assertEquals("x".repeat(120) + "…", embedPreview("x".repeat(200)))
    }
}
