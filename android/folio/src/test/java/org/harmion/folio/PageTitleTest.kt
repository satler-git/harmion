package org.harmion.folio

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PageTitleTest {
    @Test
    fun `title matching is NFKC and case insensitive`() {
        assertTrue(titlesMatch("Ｆｏｌｉｏ", "folio"))
        assertTrue(titlesMatch("  Folio  ", "folio"))
        assertFalse(titlesMatch("Folio", "Folio 2"))
    }
}
