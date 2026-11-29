package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Test

class CodeBlockTest {
    @Test
    fun `copy body removes backtick fences and language`() {
        assertEquals(
            "let x = 1\nlet y = 2",
            codeFenceBody("```rust\nlet x = 1\nlet y = 2\n```"),
        )
    }

    @Test
    fun `copy body accepts tilde fences`() {
        assertEquals("plain", codeFenceBody("~~~\nplain\n~~~"))
    }

    @Test
    fun `copy body ignores a trailing newline after the closing fence`() {
        assertEquals("let x = 1", codeFenceBody("```rust\nlet x = 1\n```\n"))
    }

    @Test
    fun `copy body leaves ordinary text alone`() {
        assertEquals("one\ntwo", codeFenceBody("one\ntwo"))
    }
}
