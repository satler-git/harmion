package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.sp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LivePreviewTest {
    private fun transformed(source: String, cursor: Int = source.length) =
        livePreview(TextFieldValue(source, selection = TextRange(cursor)))
            .filter(AnnotatedString(source))

    @Test
    fun `markers are hidden on an inactive line`() {
        assertEquals("Title\nbody", transformed("# Title\nbody").text.text)
    }

    @Test
    fun `the cursor line keeps its markers`() {
        val result = transformed("# Title\nbody", cursor = 2)
        assertEquals("# Title\nbody", result.text.text)
        assertTrue(result.text.spanStyles.any { it.item.fontSize == 24.sp })
    }

    @Test
    fun `emphasis code and links render their content`() {
        assertEquals(
            "a bold code label\nx",
            transformed("a **bold** `code` [[Title|label]]\nx").text.text,
        )
    }

    @Test
    fun `mapping follows the hidden markers`() {
        val result = transformed("# H\nx")
        assertEquals(0, result.offsetMapping.originalToTransformed(0))
        assertEquals(0, result.offsetMapping.originalToTransformed(2))
        assertEquals(2, result.offsetMapping.transformedToOriginal(0))
        assertEquals(2, result.offsetMapping.originalToTransformed(4))
        assertEquals(4, result.offsetMapping.transformedToOriginal(2))
    }
}
