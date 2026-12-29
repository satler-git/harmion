package org.harmion.folio

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject

/**
 * A subscription snapshot describes the node, not this editor. These cases pin
 * down which body changes are a remote edit and which are the echo of a local
 * save, both of which reach the app through the same flow.
 */
class SyncReconcileTest {

    private fun page(
        id: String,
        body: String,
        updatedAt: Long,
        token: String,
        version: String? = null,
    ) =
        Page(
            id = id,
            title = id,
            body = body,
            kinds = setOf("wiki"),
            updatedAt = updatedAt,
            token = token,
            bodyUpdateId = version,
        )

    private fun State(
        local: Page,
        savedBody: String = local.body,
        draft: String = local.body,
        externalChange: Boolean = false,
    ) = FolioViewModel.State(
        pages = listOf(local),
        index = LinkIndex(listOf(local)),
        editing = true,
        open = local.id,
        savedBody = savedBody,
        draft = draft,
        editToken = local.token,
        externalChange = externalChange,
        activeTab = 1L,
        tabs = listOf(FolioViewModel.Tab(1L, local.id, emptyList())),
        live = true,
    )

    private suspend fun merge(
        state: FolioViewModel.State,
        incoming: List<Page>,
        ownBodies: List<String> = emptyList(),
        ownVersions: List<String> = emptyList(),
        log: WriteLog = WriteLog(),
    ): FolioViewModel.State {
        val flow = MutableStateFlow(state)
        ownBodies.forEach { log.recordBody(state.open!!, it) }
        ownVersions.forEach { log.recordVersion(state.open!!, it) }
        flow.mergePageSnapshot(
            incoming,
            live = true,
            writeLog = log,
        ) { LinkIndex(it) }
        return flow.value
    }

    @Test
    fun `the echo of the body being saved is an acknowledgement, not a conflict`() = runBlocking {
        val local = page("a", "one\n", updatedAt = 1, token = "t1")
        val state = State(local, savedBody = "one\n", draft = "two\n")
        val incoming = listOf(page("a", "two\n", updatedAt = 2, token = "t2"))

        val merged = merge(state, incoming)

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("t2", merged.editToken)
        assertEquals("two\n", merged.draft)
    }

    @Test
    fun `a snapshot that proves the draft is saved clears a stale conflict banner`() = runBlocking {
        val local = page("a", "base\n", updatedAt = 1, token = "t1")
        val state = State(local, savedBody = "base\n", draft = "two\n", externalChange = true)
        val incoming = listOf(page("a", "two\n", updatedAt = 2, token = "t2"))

        val merged = merge(state, incoming)

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("two\n", merged.draft)
    }

    @Test
    fun `an intermediate own echo advances the basis under newer local text`() = runBlocking {
        val local = page("a", "one\n", updatedAt = 1, token = "t1")
        val state = State(local, savedBody = "one\n", draft = "three\n")
        val echo = listOf(page("a", "two\n", updatedAt = 2, token = "t2"))

        val merged = merge(state, echo, ownBodies = listOf("two\n"))

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("t2", merged.editToken)
        assertEquals("two\n", merged.index.page("a")?.body)
        assertEquals("three\n", merged.draft)
    }

    @Test
    fun `an older save echo never replaces newer local text or its token`() = runBlocking {
        val local = page("a", "two\n", updatedAt = 2, token = "t2")
        val state = State(local, savedBody = "two\n", draft = "two\n")
        val stale = listOf(page("a", "one\n", updatedAt = 1, token = "t1"))

        val merged = merge(state, stale, ownBodies = listOf("one\n"))

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("two\n", merged.index.page("a")?.body)
        assertEquals("t2", merged.editToken)
        assertEquals("two\n", merged.draft)
    }

    @Test
    fun `an older snapshot cannot rewind the token of the open page`() = runBlocking {
        val local = page("a", "same\n", updatedAt = 5, token = "t5")
        val state = State(local)
        val stale = listOf(page("a", "same\n", updatedAt = 4, token = "t4"))

        val merged = merge(state, stale)

        assertEquals("t5", merged.editToken)
        assertEquals("same\n", merged.index.page("a")?.body)
    }

    @Test
    fun `a genuinely remote body becomes a conflict and keeps the local draft`() = runBlocking {
        val local = page("a", "base\n", updatedAt = 1, token = "t1")
        val state = State(local, savedBody = "base\n", draft = "local edit\n")
        val remote = listOf(page("a", "remote\n", updatedAt = 2, token = "t2"))

        val merged = merge(state, remote)

        assertTrue(merged.externalChange)
        assertEquals("local edit\n", merged.draft)
        assertEquals("remote\n", merged.index.page("a")?.body)
        // The local draft still names its own basis until the user reloads or
        // overwrites; the resolution paths take a fresh token explicitly.
        assertEquals("t1", merged.editToken)
    }

    @Test
    fun `an own body version advances the basis under newer text`() = runBlocking {
        val local = page("a", "one\n", 1, "t1", version = "v1")
        val state = State(local, savedBody = "one\n", draft = "three\n")
        val echo = listOf(page("a", "two\n", 2, "t2", version = "v2"))

        val merged = merge(state, echo, ownVersions = listOf("v2"))

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("t2", merged.editToken)
        assertEquals("two\n", merged.index.page("a")?.body)
        assertEquals("v2", merged.index.page("a")?.bodyUpdateId)
        assertEquals("three\n", merged.draft)
    }

    @Test
    fun `a version this client never wrote is a remote conflict`() = runBlocking {
        val local = page("a", "base\n", 1, "t1", version = "v1")
        val state = State(local, savedBody = "base\n", draft = "local edit\n")
        val remote = listOf(page("a", "remote\n", 2, "t2", version = "v9"))

        val merged = merge(state, remote)

        assertTrue(merged.externalChange)
        assertEquals("local edit\n", merged.draft)
        assertEquals("remote\n", merged.index.page("a")?.body)
        assertEquals("t1", merged.editToken)
    }

    @Test
    fun `the same body version does not become a conflict and adopts the token`() = runBlocking {
        val local = page("a", "same\n", 1, "t1", version = "v1")
        val state = State(local)
        val incoming = listOf(page("a", "same\n", 2, "t9", version = "v1"))

        val merged = merge(state, incoming)

        assertFalse(merged.externalChange)
        assertEquals("same\n", merged.savedBody)
        assertEquals("t9", merged.editToken)
    }

    @Test
    fun `an older own body version does not rewind the newer basis`() = runBlocking {
        val local = page("a", "two\n", 2, "t2", version = "v2")
        val state = State(local)
        val echo = listOf(page("a", "one\n", 1, "t1", version = "v1"))

        val merged = merge(state, echo, ownVersions = listOf("v1", "v2"))

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("two\n", merged.index.page("a")?.body)
        assertEquals("t2", merged.editToken)
    }

    @Test
    fun `a restored write log recognizes this device's save after a restart`() = runBlocking {
        val local = page("a", "old\n", 1, "t1", version = "v1")
        val state = State(local, savedBody = "old\n", draft = "old\n")
        val incoming = listOf(page("a", "new\n", 2, "t2", version = "v2"))
        val previous = WriteLog()
        previous.recordVersion("a", "v2")
        val restored = WriteLog()
        restored.restore(readWriteLog(writeLogJson(previous.snapshot()))!!)

        val merged = merge(state, incoming, log = restored)

        assertFalse(merged.externalChange)
        assertEquals("new\n", merged.savedBody)
        assertEquals("t2", merged.editToken)
    }

    @Test
    fun `a lost receipt echo learns its body version`() = runBlocking {
        val local = page("a", "one\n", 1, "t1", version = "v1")
        val state = State(local, savedBody = "one\n", draft = "three\n")
        val echo = listOf(page("a", "two\n", 2, "t2", version = "v2"))

        val merged = merge(state, echo, ownBodies = listOf("two\n"))

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("t2", merged.editToken)
        assertEquals("two\n", merged.index.page("a")?.body)
        assertEquals("three\n", merged.draft)
    }

    @Test
    fun `a page view carries the selected body version`() {
        val view =
            JSONObject()
                .put("content", JSONObject().put("id", "a").put("body", "text\n"))
                .put("body_update_id", "v1")
        assertEquals("v1", pageFrom(view)?.bodyUpdateId)
    }

    @Test
    fun `an older unknown version does not become a remote conflict`() = runBlocking {
        val local = page("a", "two\n", 5, "t5", version = "v2")
        val state = State(local)
        val stale = listOf(page("a", "one\n", 4, "t1", version = "v1"))

        val merged = merge(state, stale)

        assertFalse(merged.externalChange)
        assertEquals("two\n", merged.savedBody)
        assertEquals("two\n", merged.index.page("a")?.body)
        assertEquals("t5", merged.editToken)
    }

    @Test
    fun `keeping a local body builds the merged link index once`() = runBlocking {
        val local = page("a", "same\n", 5, "t5", version = "v1")
        val state = State(local)
        val incoming = listOf(page("a", "same\n", 2, "t9", version = "v1"))
        val flow = MutableStateFlow(state)
        var builds = 0

        flow.mergePageSnapshot(incoming, live = true, writeLog = WriteLog()) { pages ->
            builds += 1
            LinkIndex(pages)
        }
        val merged = flow.value

        assertEquals(1, builds)
        assertEquals("t9", merged.editToken)
        assertEquals("t9", merged.index.page("a")?.token)
        assertEquals(5L, merged.index.page("a")?.updatedAt)
    }

    @Test
    fun `a cached snapshot never marks the session live or ready`() = runBlocking {
        val saved = page("a", "cached\n", 1, "t1")
        val flow =
            MutableStateFlow(
                FolioViewModel.State(
                    status = FolioViewModel.Status.Connecting,
                    cached = true,
                ),
            )

        flow.mergePageSnapshot(listOf(saved), live = false) { LinkIndex(it) }
        val cached = flow.value

        assertFalse(cached.live)
        assertEquals(FolioViewModel.Status.Connecting, cached.status)
        assertTrue(cached.cached)
        assertTrue(shouldPublishCachedSnapshot(live = false, stateLive = false, preloaded = false))
        assertFalse(shouldPublishCachedSnapshot(live = false, stateLive = false, preloaded = true))
        assertFalse(shouldPublishCachedSnapshot(live = false, stateLive = true, preloaded = false))
        assertTrue(shouldPublishCachedSnapshot(live = true, stateLive = true, preloaded = true))

        flow.mergePageSnapshot(listOf(saved), live = true) { LinkIndex(it) }
        val live = flow.value

        assertTrue(live.live)
        assertEquals(FolioViewModel.Status.Ready, live.status)
        assertFalse(live.cached)
    }
}
