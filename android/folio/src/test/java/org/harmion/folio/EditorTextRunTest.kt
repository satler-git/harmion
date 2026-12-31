package org.harmion.folio

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class EditorTextRunTest {

    private fun transformed(
        source: String,
        selection: TextRange = TextRange(source.length),
        focused: Boolean = true,
        foldedStarts: Set<Int> = emptySet(),
    ): TransformedText =
        livePreview(
            TextFieldValue(source, selection),
            focused = focused,
            foldedStarts = foldedStarts,
        ).filter(AnnotatedString(source))

    /**
     * Reproduces the stale-layout precondition: the old layout is from the
     * unfocused text (task markers shortened), while a focused selection over
     * ten task lines makes the new transformed text longer. The following
     * item's fold marker then maps past the old layout length.
     */
    @Test
    fun `a stale layout is rejected when focus reveals task markers`() {
        val activeLines =
            (0 until 10).joinToString("") { index -> "- [ ] active$index\n" }
        val source = activeLines + "- [ ] parent\n  - [ ] child\n"
        val selection = TextRange(0, activeLines.length - 2)
        val value = TextFieldValue(source, selection)
        val old = transformed(source, selection, focused = false)
        val current = transformed(source, selection, focused = true)

        assertTrue(current.text.length > old.text.length)
        val control =
            visibleListControls(source, activeLines(value), emptySet())
                .first { it.hasChildren && it.lineStart == activeLines.length }

        val legacyVisual =
            current.offsetMapping
                .originalToTransformed(control.markerStart)
                .coerceIn(0, current.text.length)
        assertTrue(legacyVisual > old.text.length)

        assertNull(currentLayoutTextFor(old.text.text, current))
        val safeVisual = layoutOffsetFor(current.offsetMapping, control.markerStart, old.text.length)
        assertTrue(safeVisual in 0..old.text.length)
    }

    @Test
    fun `layout offsets stay inside the layout text even for a broken mapping`() {
        val source = "# Heading\n- [ ] parent\n  - child\n"
        val value = TextFieldValue(source, TextRange(0))
        val current = livePreview(value, focused = true).filter(AnnotatedString(source))
        assertEquals(current.text.text, currentLayoutTextFor(current.text.text, current))
        val control =
            visibleListControls(source, activeLines(value), emptySet())
                .first { it.hasChildren }
        val visual = layoutOffsetFor(current.offsetMapping, control.markerStart, current.text.length)
        assertTrue(visual in 0..current.text.length)

        val huge =
            object : OffsetMapping {
                override fun originalToTransformed(offset: Int): Int = 10_000
                override fun transformedToOriginal(offset: Int): Int = 10_000
            }
        val negative =
            object : OffsetMapping {
                override fun originalToTransformed(offset: Int): Int = -10
                override fun transformedToOriginal(offset: Int): Int = -10
            }

        assertEquals(5, layoutOffsetFor(huge, 0, 5))
        assertEquals(0, layoutOffsetFor(negative, 0, 5))
        assertEquals(0, layoutOffsetFor(huge, 0, 0))
        assertEquals(5, sourceOffsetFor(huge, 0, 5))
        assertEquals(0, sourceOffsetFor(negative, 0, 5))
        assertEquals(0, sourceOffsetFor(huge, 0, 0))
    }

    @Test
    fun `every preview state keeps control and cursor offsets inside the layout`() {
        val corpus =
            listOf(
                "# Heading\n\n- [ ] task\n  - child\n- second\n",
                "> quote\n> more\n\n- parent\n  - child\n  - [x] done\n\n```kotlin\nval x = 1\n```\n",
                "~~~js\nlet a = 1\n~~~\n\n- parent\n  - child\n\n1. one\n2. two\n",
                "- [ ] top\n  - nested\n    - deep\n- [X] done\n",
            )

        for (source in corpus) {
            val lineStarts =
                buildList {
                    var at = 0
                    while (at <= source.length) {
                        add(at)
                        val next = source.indexOf('\n', at)
                        if (next < 0) break
                        at = next + 1
                    }
                }
            val parentStarts =
                visibleListControls(source, emptySet(), emptySet())
                    .filter { it.hasChildren }
                    .map { it.lineStart }
                    .distinct()
                    .take(2)
            val foldVariants =
                listOf(emptySet<Int>()) +
                    parentStarts.map { setOf(it) } +
                    listOf(setOf(lineStarts.first()), setOf(lineStarts.last()))
            val selections =
                listOf(
                    TextRange(0),
                    TextRange(source.length / 3, (source.length * 2) / 3),
                    TextRange(source.length),
                )

            for (selection in selections) {
                for (focused in listOf(false, true)) {
                    for (foldedStarts in foldVariants) {
                        val value = TextFieldValue(source, selection)
                        val current = transformed(source, selection, focused, foldedStarts)
                        val layoutLength = current.text.text.length
                        val active = if (focused) activeLines(value) else emptySet()

                        val cursor =
                            layoutOffsetFor(
                                current.offsetMapping,
                                selection.min.coerceIn(0, source.length),
                                layoutLength,
                            )
                        assertTrue(
                            "cursor $cursor outside 0..$layoutLength for $source",
                            cursor in 0..layoutLength,
                        )

                        for (control in visibleListControls(source, active, foldedStarts)) {
                            val mapped = current.offsetMapping.originalToTransformed(control.markerStart)
                            assertTrue(
                                "mapped $mapped outside 0..$layoutLength for $source",
                                mapped in 0..layoutLength,
                            )
                            val visual =
                                layoutOffsetFor(current.offsetMapping, control.markerStart, layoutLength)
                            assertTrue(
                                "visual $visual outside 0..$layoutLength for $source",
                                visual in 0..layoutLength,
                            )
                        }
                    }
                }
            }
        }
    }
}
