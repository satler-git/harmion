package org.harmion.folio

import kotlinx.coroutines.runBlocking
import org.harmion.sdk.DayStart
import org.harmion.sdk.FOLIO_DAILY_TEMPLATE
import org.harmion.sdk.FOLIO_HOME_SORT
import org.harmion.sdk.HARMION_DAY_START
import org.harmion.sdk.HARMION_SETTINGS_KIND
import org.harmion.sdk.HARMION_TIMEZONE
import org.harmion.sdk.HarmionException
import org.harmion.sdk.SaveResult
import org.harmion.folio.core.CollectionTerm
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HarmionSettingsFolioTest {
    private fun settingsView(
        id: String,
        updatedAt: Long,
        attributes: List<Pair<String, String>>,
        kinds: List<String> = listOf(HARMION_SETTINGS_KIND),
        token: String = "token-$id",
    ): JSONObject {
        val jsonAttributes = JSONArray()
        for ((fullKey, value) in attributes) {
            val dot = fullKey.indexOf('.')
            jsonAttributes.put(
                JSONObject()
                    .put("namespace", fullKey.substring(0, dot))
                    .put("key", fullKey.substring(dot + 1))
                    .put("value", value),
            )
        }
        val jsonKinds = JSONArray()
        for (kind in kinds) jsonKinds.put(kind)
        return JSONObject()
            .put(
                "content",
                JSONObject()
                    .put("id", id)
                    .put("body", "")
                    .put("kinds", jsonKinds)
                    .put("attributes", jsonAttributes),
            )
            .put("edit_token", token)
            .put("updated_at", updatedAt.toString())
    }

    private fun savedResult() =
        SaveResult(
            updateId = "u",
            editToken = "t",
            createdAt = null,
            updatedAt = null,
            conflicts = JSONArray(),
            deletionConflict = false,
            view = null,
        )

    private fun conflictedResult() =
        SaveResult(
            updateId = "u",
            editToken = "t",
            createdAt = null,
            updatedAt = null,
            conflicts =
                JSONArray().put(
                    JSONObject()
                        .put("type", "attribute")
                        .put("namespace", "harmion")
                        .put("key", "day-start"),
                ),
            deletionConflict = false,
            view = null,
        )

    private data class EditCall(
        val id: String,
        val token: String,
        val fields: List<SettingsField>,
    )

    private data class CreateCall(
        val kinds: List<String>,
        val title: String,
        val body: String,
        val fields: List<SettingsField>,
    )

    private inner class FakeSettingsGateway(
        private val reads: List<List<JSONObject>>,
        private val editResult: (Int, EditCall) -> SaveResult,
    ) : SettingsGateway {
        private val pendingReads = ArrayDeque(reads)
        val readCalls = mutableListOf<List<JSONObject>>()
        val editCalls = mutableListOf<EditCall>()
        val createCalls = mutableListOf<CreateCall>()

        override suspend fun read(): List<JSONObject> {
            val next = pendingReads.removeFirst()
            readCalls += next
            return next
        }

        override suspend fun create(
            kinds: List<String>,
            title: String,
            body: String,
            fields: List<SettingsField>,
        ): SaveResult {
            createCalls += CreateCall(kinds, title, body, fields)
            return savedResult()
        }

        override suspend fun edit(
            id: String,
            token: String,
            fields: List<SettingsField>,
        ): SaveResult {
            val call = EditCall(id, token, fields)
            editCalls += call
            return editResult(editCalls.size - 1, call)
        }
    }

    @Test
    fun `settings resolve merges keys across harmion settings contents`() {
        val views =
            listOf(
                settingsView(
                    "id-older",
                    100,
                    listOf(HARMION_TIMEZONE to "UTC", FOLIO_DAILY_TEMPLATE to "old-daily"),
                ),
                settingsView(
                    "id-b",
                    200,
                    listOf(HARMION_TIMEZONE to "Asia/Tokyo", FOLIO_HOME_SORT to "linked"),
                ),
                settingsView(
                    "id-a",
                    200,
                    listOf(
                        HARMION_TIMEZONE to "America/Los_Angeles",
                        FOLIO_DAILY_TEMPLATE to "a-daily",
                    ),
                ),
                settingsView(
                    "legacy",
                    999,
                    listOf(HARMION_TIMEZONE to "UTC", FOLIO_DAILY_TEMPLATE to "legacy"),
                    kinds = listOf("wiki", HARMION_SETTINGS_KIND),
                ),
                settingsView(
                    "folio-settings",
                    999,
                    listOf(HARMION_TIMEZONE to "UTC"),
                    kinds = listOf("folio-settings"),
                ),
            )

        val resolved = resolveSettingsFromViews(views)

        assertEquals("America/Los_Angeles", resolved.timezone)
        assertEquals("a-daily", resolved.folioDailyTemplate)
        assertEquals("linked", resolved.folioHomeSort)
        assertNull(resolved.folioNewPageTemplate)
        assertNull(settingsCandidateFrom(views[3]))
        assertNull(settingsCandidateFrom(views[4]))
    }

    @Test
    fun `settings resolve falls back per key when a value is invalid`() {
        val resolved =
            resolveSettingsFromViews(
                listOf(
                    settingsView(
                        "high",
                        300,
                        listOf(HARMION_DAY_START to "12:00", FOLIO_DAILY_TEMPLATE to "high-daily"),
                    ),
                    settingsView(
                        "low",
                        100,
                        listOf(HARMION_DAY_START to "04:30", HARMION_TIMEZONE to "UTC"),
                    ),
                ),
            )

        assertEquals(DayStart(4, 30), resolved.dayStart)
        assertEquals("high-daily", resolved.folioDailyTemplate)
        assertEquals("UTC", resolved.timezone)
    }

    @Test
    fun `settings create request uses only the harmion settings kind`() {
        val request =
            JSONObject(
                settingsCreateRequest(
                    id = "a".repeat(64),
                    kinds = listOf(HARMION_SETTINGS_KIND),
                    title = HARMION_SETTINGS_TITLE,
                    body = "",
                    fields = listOf(SettingsField("folio", "daily-template", "tpl")),
                    requestId = "r".repeat(32),
                ),
            )
        val command = request.getJSONObject("command")
        assertEquals("create", command.getString("type"))
        val fields = command.getJSONArray("fields")
        val kinds = mutableListOf<String>()
        var title: String? = null
        var body: String? = null
        var target: String? = null
        for (index in 0 until fields.length()) {
            val field = fields.getJSONObject(index)
            when (field.getString("field")) {
                "kind" -> kinds += field.getString("name")
                "body" -> body = field.getString("text")
                "attribute" -> {
                    val namespace = field.getString("namespace")
                    val key = field.getString("key")
                    if (namespace == "wiki" && key == "title") {
                        title = field.getString("value")
                    }
                    if (namespace == "folio" && key == "daily-template") {
                        target = field.getString("value")
                    }
                }
            }
        }
        assertEquals(listOf(HARMION_SETTINGS_KIND), kinds)
        assertFalse(kinds.contains("wiki"))
        assertEquals("", body)
        assertTrue(title!!.isNotBlank())
        assertEquals("tpl", target)
    }

    @Test
    fun `saving without settings content creates a harmion settings content`() =
        runBlocking {
            val gateway = FakeSettingsGateway(reads = listOf(emptyList()), editResult = { _, _ -> savedResult() })

            val result = writeSettingsKey(gateway, FOLIO_DAILY_TEMPLATE, "tpl")

            assertTrue(result is SettingsWriteResult.Saved)
            val call = gateway.createCalls.single()
            assertEquals(listOf(HARMION_SETTINGS_KIND), call.kinds)
            assertTrue(call.title.isNotBlank())
            assertEquals("", call.body)
            assertEquals(listOf(SettingsField("folio", "daily-template", "tpl")), call.fields)
            assertTrue(gateway.editCalls.isEmpty())
        }

    @Test
    fun `clearing a key without any settings content is a no-op`() = runBlocking {
        val gateway = FakeSettingsGateway(reads = listOf(emptyList()), editResult = { _, _ -> savedResult() })

        val result = writeSettingsKey(gateway, FOLIO_DAILY_TEMPLATE, null)

        assertEquals(SettingsWriteResult.Unchanged, result)
        assertTrue(gateway.createCalls.isEmpty())
        assertTrue(gateway.editCalls.isEmpty())
    }

    @Test
    fun `a conflicted settings edit rereads and reapplies only the changed key`() = runBlocking {
        val first =
            settingsView(
                "id-a",
                100,
                listOf(HARMION_TIMEZONE to "UTC", FOLIO_DAILY_TEMPLATE to "old"),
                token = "t1",
            )
        val latest =
            settingsView(
                "id-b",
                200,
                listOf(HARMION_TIMEZONE to "Asia/Tokyo", FOLIO_DAILY_TEMPLATE to "old2"),
                token = "t2",
            )
        val gateway =
            FakeSettingsGateway(
                reads = listOf(listOf(first), listOf(latest)),
                editResult = { index, _ -> if (index == 0) conflictedResult() else savedResult() },
            )

        val result = writeSettingsKey(gateway, FOLIO_DAILY_TEMPLATE, "new")

        assertTrue(result is SettingsWriteResult.Saved)
        assertEquals(2, gateway.readCalls.size)
        assertEquals(2, gateway.editCalls.size)
        assertEquals("id-a", gateway.editCalls[0].id)
        assertEquals("t1", gateway.editCalls[0].token)
        assertEquals(
            listOf(SettingsField("folio", "daily-template", "new")),
            gateway.editCalls[0].fields,
        )
        assertEquals("id-b", gateway.editCalls[1].id)
        assertEquals("t2", gateway.editCalls[1].token)
        assertEquals(
            listOf(SettingsField("folio", "daily-template", "new")),
            gateway.editCalls[1].fields,
        )
    }

    @Test
    fun `a http 409 settings edit rereads and retries with the latest token`() = runBlocking {
        val first = settingsView("id-a", 100, listOf(), token = "t1")
        val latest = settingsView("id-b", 200, listOf(), token = "t2")
        val gateway =
            FakeSettingsGateway(
                reads = listOf(listOf(first), listOf(latest)),
                editResult = { index, _ ->
                    if (index == 0) throw HarmionException("http_409", "conflict")
                    savedResult()
                },
            )

        val result = writeSettingsKey(gateway, HARMION_DAY_START, "04:30")

        assertTrue(result is SettingsWriteResult.Saved)
        assertEquals(2, gateway.readCalls.size)
        assertEquals(2, gateway.editCalls.size)
        assertEquals("id-b", gateway.editCalls[1].id)
        assertEquals("t2", gateway.editCalls[1].token)
        assertEquals(
            listOf(SettingsField("harmion", "day-start", "04:30")),
            gateway.editCalls[1].fields,
        )
    }

    @Test
    fun `clearing an existing settings key edits only that key`() = runBlocking {
        val view =
            settingsView("id-a", 100, listOf(FOLIO_DAILY_TEMPLATE to "old"), token = "t1")
        val gateway = FakeSettingsGateway(reads = listOf(listOf(view)), editResult = { _, _ -> savedResult() })

        val result = writeSettingsKey(gateway, FOLIO_DAILY_TEMPLATE, null)

        assertTrue(result is SettingsWriteResult.Saved)
        assertEquals(
            listOf(SettingsField("folio", "daily-template", null)),
            gateway.editCalls.single().fields,
        )
    }

    @Test
    fun `settings edit request unsets a null value`() {
        val request =
            JSONObject(
                settingsEditRequest(
                    id = "a".repeat(64),
                    token = "t",
                    fields = listOf(SettingsField("harmion", "timezone", null)),
                    requestId = "r".repeat(32),
                ),
            )
        val field = request.getJSONObject("command").getJSONArray("fields").getJSONObject(0)

        assertEquals("attribute", field.getString("field"))
        assertEquals("harmion", field.getString("namespace"))
        assertEquals("timezone", field.getString("key"))
        assertTrue(field.getBoolean("absent"))
        assertFalse(field.has("value"))
    }

    @Test
    fun `settings content never joins normal page lists link indexes search or collections`() {
        val settings =
            Page(
                id = "settings",
                title = "Settings",
                body = "",
                kinds = setOf(HARMION_SETTINGS_KIND),
                updatedAt = 0,
                attributes = listOf(PageAttribute("wiki", "period", "daily")),
            )
        val ordinary = Page("page", "Ordinary", "", setOf("wiki"), 12)
        val pages = listOf(settings, ordinary)

        assertEquals(
            listOf("page"),
            orderedPages(pages, AllPagesSort.Updated, LinkIndex(pages)).map { it.id },
        )
        assertTrue(linkCandidates(pages, "Set").isEmpty())
        assertTrue(searchNeedsCreate(pages, "Settings"))
        val index = LinkIndex(pages)
        assertNull(index.resolve("Settings"))
        assertTrue(index.candidates("Settings").isEmpty())
        assertTrue(index.pagesWithTitle("Settings").isEmpty())
        val collection =
            selectCollectionPages(
                listOf(CollectionTerm.StringEquals("wiki", "period", "daily")),
                pages,
                emptySet(),
            )
        assertTrue(collection.pages.isEmpty())
        assertEquals(0, collection.hidden)
    }
}
