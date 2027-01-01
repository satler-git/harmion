package org.harmion.mote

import java.time.Instant
import java.time.LocalDate
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.DayStart
import org.harmion.sdk.HARMION_DAY_START
import org.harmion.sdk.HARMION_SETTINGS_KIND
import org.harmion.sdk.HARMION_TIMEZONE
import org.harmion.sdk.HarmionException
import org.harmion.sdk.ResolvedSettings
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MoteSettingsTest {
    private fun settingsView(
        id: String,
        updatedAt: Long,
        attributes: List<Pair<String, String>>,
        kinds: List<String> = listOf(HARMION_SETTINGS_KIND),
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
            .put("updated_at", updatedAt.toString())
    }

    private fun micros(instant: String): Long = Instant.parse(instant).toEpochMilli() * 1_000L

    @Test
    fun `settings resolve merges keys and ignores legacy kinds`() {
        val resolved =
            resolveSettingsFromViews(
                listOf(
                    settingsView(
                        "older",
                        100,
                        listOf(HARMION_TIMEZONE to "UTC", HARMION_DAY_START to "01:00"),
                    ),
                    settingsView(
                        "newer-b",
                        200,
                        listOf(HARMION_TIMEZONE to "Asia/Tokyo"),
                    ),
                    settingsView(
                        "newer-a",
                        200,
                        listOf(
                            HARMION_TIMEZONE to "America/Los_Angeles",
                            HARMION_DAY_START to "04:00",
                        ),
                    ),
                    settingsView(
                        "legacy",
                        999,
                        listOf(HARMION_TIMEZONE to "UTC"),
                        kinds = listOf("wiki", HARMION_SETTINGS_KIND),
                    ),
                ),
            )
        assertEquals("America/Los_Angeles", resolved.timezone)
        assertEquals(DayStart(4, 0), resolved.dayStart)
        assertNull(resolved.folioDailyTemplate)
        assertNull(settingsCandidateFrom(settingsView("wiki-only", 1, emptyList(), kinds = listOf("wiki"))))
    }

    @Test
    fun `logical today follows the configured timezone and day start`() {
        val tokyo = ResolvedSettings(timezone = "Asia/Tokyo", dayStart = DayStart(4, 0))
        assertEquals(
            LocalDate.of(2027, 1, 1),
            logicalToday(micros("2027-01-01T18:30:00Z"), tokyo),
        )
        assertEquals(
            LocalDate.of(2027, 1, 2),
            logicalToday(micros("2027-01-01T19:00:00Z"), tokyo),
        )

        val losAngeles =
            ResolvedSettings(timezone = "America/Los_Angeles", dayStart = DayStart(4, 0))
        assertEquals(
            LocalDate.of(2024, 1, 1),
            logicalToday(micros("2024-01-02T11:30:00Z"), losAngeles),
        )
        assertEquals(
            LocalDate.of(2024, 1, 2),
            logicalToday(micros("2024-01-02T12:00:00Z"), losAngeles),
        )

        val utc = ResolvedSettings(timezone = "UTC", dayStart = DayStart(4, 0))
        assertEquals(
            LocalDate.of(2024, 1, 1),
            logicalToday(micros("2024-01-02T03:30:00Z"), utc),
        )
        assertEquals(
            LocalDate.of(2024, 1, 2),
            logicalToday(micros("2024-01-02T04:00:00Z"), utc),
        )
    }

    @Test
    fun `missing settings content falls back to device local midnight defaults`() = runBlocking {
        val resolved = readMoteSettings { emptyList() }
        assertEquals(ResolvedSettings(), resolved)
        assertNull(resolved.timezone)
        assertNull(resolved.dayStart)
        assertEquals(DayStart.MIDNIGHT, resolved.dayStartOrMidnight())
    }

    @Test
    fun `a forbidden settings read falls back to defaults without failing the transfer`() =
        runBlocking {
            val resolved =
                readMoteSettings {
                    throw HarmionException("http_403", "permission denied", httpStatus = 403)
                }
            assertEquals(ResolvedSettings(), resolved)
        }

    @Test
    fun `settings query selects only the harmion settings kind`() {
        assertEquals(HARMION_SETTINGS_KIND, settingsCondition().getString("kind"))
    }

    @Test
    fun `mote asks to read harmion settings without adding write access`() {
        assertEquals(listOf("capture", "attachment", "harmion-settings"), MOTE_READ_KINDS)
        assertEquals(listOf("capture", "attachment", "capture-copy"), MOTE_WRITE_KINDS)
    }
}
