package org.harmion.folio

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PageTitleTest {
    @Test
    fun `title matching is exact`() {
        assertFalse(titlesMatch("Ｆｏｌｉｏ", "folio"))
        assertFalse(titlesMatch("Folio", "folio"))
        assertFalse(titlesMatch("  Folio  ", "Folio"))
        assertTrue(titlesMatch("Folio", "Folio"))
        assertFalse(titlesMatch("Folio", "Folio 2"))
    }
}
