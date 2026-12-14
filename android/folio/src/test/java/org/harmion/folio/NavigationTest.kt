package org.harmion.folio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking

class NavigationTest {

    @Test
    fun `opening from the list starts an empty history`() {
        assertEquals(emptyList<String>(), pushHistory(null, "a", listOf("old")))
    }

    @Test
    fun `opening another page pushes the current page`() {
        assertEquals(listOf("a"), pushHistory("a", "b", emptyList()))
        assertEquals(listOf("a", "b"), pushHistory("b", "c", listOf("a")))
    }

    @Test
    fun `opening the current page does not grow the history`() {
        assertEquals(listOf("a"), pushHistory("b", "b", listOf("a")))
    }

    @Test
    fun `back moves the current page to the forward stack`() {
        val step = stepHistory("c", listOf("a", "b"), emptyList(), back = true)!!
        assertEquals("b", step.target)
        assertEquals(listOf("a"), step.history)
        assertEquals(listOf("c"), step.forward)
    }

    @Test
    fun `forward returns to the page back left behind`() {
        val step = stepHistory("b", listOf("a"), listOf("c"), back = false)!!
        assertEquals("c", step.target)
        assertEquals(listOf("a", "b"), step.history)
        assertEquals(emptyList<String>(), step.forward)
    }

    @Test
    fun `a direction without a page does nothing`() {
        assertNull(stepHistory("a", emptyList(), emptyList(), back = true))
        assertNull(stepHistory("a", emptyList(), emptyList(), back = false))
    }

    @Test
    fun `a home tab root is not back navigable`() {
        val state = FolioViewModel.State(
            open = "a", origin = FolioViewModel.Origin.Home, editing = true,
        )
        assertTrue(isAtHomeRoot(state))
        assertFalse(state.canNavigateBack)
    }

    @Test
    fun `a picker root and a history entry are back navigable`() {
        assertTrue(
            FolioViewModel.State(open = "a", origin = FolioViewModel.Origin.Search)
                .canNavigateBack,
        )
        assertTrue(
            FolioViewModel.State(open = "a", origin = FolioViewModel.Origin.Home, history = listOf("b"))
                .canNavigateBack,
        )
    }

    private fun page(id: String) =
        Page(id = id, title = id, body = "$id\n", kinds = setOf("wiki"), updatedAt = 1L)

    @Test
    fun `returning to either picker keeps a single reusable blank tab`() {
        for (origin in listOf(FolioViewModel.Origin.Search, FolioViewModel.Origin.AllPages)) {
            val state = FolioViewModel.State(
                activeTab = 7L, origin = origin, open = "b",
                tabs = listOf(FolioViewModel.Tab(7, "b", emptyList())),
            )
            val picker = returnToTabOrigin(state)
            assertEquals(state.activeTab, picker.activeTab)
            assertEquals(listOf(FolioViewModel.Tab(7, null, emptyList())), picker.tabs)
            assertEquals(origin == FolioViewModel.Origin.Search, picker.search)
            assertEquals(origin == FolioViewModel.Origin.AllPages, picker.allPages)
        }
    }

    @Test
    fun `deleting the open page activates an existing home tab`() {
        val state = FolioViewModel.State(
            pages = listOf(page("a")),
            open = "a",
            activeTab = 1L,
            tabs = listOf(
                FolioViewModel.Tab(1, "a", emptyList()),
                FolioViewModel.Tab(2, null, emptyList(), home = true),
            ),
        )
        val next = afterDeletion(state, "a")
        assertEquals(2L, next.activeTab)
        assertNull(next.open)
    }

    @Test
    fun `a snapshot that deletes the open page activates an existing home tab`() = runBlocking {
        val local = listOf(page("a"))
        val flow = MutableStateFlow(
            FolioViewModel.State(
                pages = local,
                index = LinkIndex(local),
                open = "a",
                activeTab = 1L,
                editing = true,
                tabs = listOf(
                    FolioViewModel.Tab(1, "a", emptyList()),
                    FolioViewModel.Tab(2, null, emptyList(), home = true),
                ),
            ),
        )
        flow.mergePageSnapshot(emptyList(), LinkIndex(emptyList()), live = true) { LinkIndex(it) }
        assertEquals(2L, flow.value.activeTab)
        assertNull(flow.value.open)
    }

    @Test
    fun `live snapshot prunes deleted history from background tabs`() = runBlocking {
        val remaining = listOf(page("a"), page("c"))
        val flow = MutableStateFlow(FolioViewModel.State(
            tabs = listOf(FolioViewModel.Tab(1, "c", listOf("a", "b")), FolioViewModel.Tab(2, null, emptyList())),
            activeTab = 2L, search = true,
        ))
        flow.mergePageSnapshot(remaining, LinkIndex(remaining), live = true) { LinkIndex(it) }
        assertEquals(listOf("a"), flow.value.tabs.first().history)
        assertEquals(2L, flow.value.activeTab)
    }

    @Test
    fun `tab switch and typing while building merged index survive snapshot`() = runBlocking {
        val local = listOf(page("a"), page("b"))
        val remote = listOf(page("a").copy(title = "remote A"), page("b"), page("c"))
        val flow = MutableStateFlow(FolioViewModel.State(
            pages = local, index = LinkIndex(local), editing = true,
            tabs = listOf(FolioViewModel.Tab(1, "a", emptyList()), FolioViewModel.Tab(2, "b", emptyList())),
            activeTab = 1L, open = "a", savedBody = "a\n",
        ))
        flow.mergePageSnapshot(remote, LinkIndex(remote), live = true) { merged ->
            flow.value = flow.value.copy(activeTab = 2L, open = "b", savedBody = "b\n", draft = "new text")
            LinkIndex(merged)
        }
        assertEquals("b", flow.value.open)
        assertEquals(2L, flow.value.activeTab)
        assertEquals("new text", flow.value.draft)
        assertEquals(remote, flow.value.pages)
    }
}
