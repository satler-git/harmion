package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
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

class EmbeddedEditTest {
    @Test
    fun `depth one and two are editable`() {
        assertTrue(canEditEmbeddedPage(0, "token", null))
        assertTrue(canEditEmbeddedPage(1, "token", null))
    }

    @Test
    fun `depth three read-only fragment and missing token are not editable`() {
        assertFalse(canEditEmbeddedPage(2, "token", null))
        assertFalse(canEditEmbeddedPage(0, "token", "section"))
        assertFalse(canEditEmbeddedPage(0, "", null))
    }
}
