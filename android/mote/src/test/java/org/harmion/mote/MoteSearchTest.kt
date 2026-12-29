package org.harmion.mote

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MoteSearchTest {
    private fun JSONArray.objects(): List<JSONObject> = (0 until length()).map { getJSONObject(it) }

    @Test
    fun inboxConditionExcludesArchivedAndSnoozed() {
        val condition = captureSearchCondition(ArchiveView.Inbox, pinnedOnly = false, nowMicros = 1_234L)
        assertEquals("and", condition.getString("type"))
        val terms = condition.getJSONArray("conditions").objects()
        assertEquals(3, terms.size)
        assertEquals("kind", terms[0].getString("type"))
        assertEquals("capture", terms[0].getString("kind"))

        val notArchived = terms[1]
        assertEquals("not", notArchived.getString("type"))
        val archived = notArchived.getJSONObject("condition")
        assertEquals("archived", archived.getString("key"))
        assertTrue(archived.getJSONObject("predicate").getBoolean("value"))

        val notSnoozed = terms[2]
        assertEquals("not", notSnoozed.getString("type"))
        val snoozed = notSnoozed.getJSONObject("condition")
        assertEquals("snoozed_until_micros", snoozed.getString("key"))
        val predicate = snoozed.getJSONObject("predicate")
        assertEquals("compare", predicate.getString("type"))
        assertEquals("greater", predicate.getString("operator"))
        assertEquals(1_234L, predicate.getLong("value"))
    }

    @Test
    fun snoozedConditionRequiresFutureDeadlineAndCanFilterPinned() {
        val condition = captureSearchCondition(ArchiveView.Snoozed, pinnedOnly = true, nowMicros = 99L)
        val terms = condition.getJSONArray("conditions").objects()
        assertEquals(4, terms.size)
        assertEquals("not", terms[1].getString("type"))
        assertEquals("snoozed_until_micros", terms[2].getString("key"))
        assertEquals("greater", terms[2].getJSONObject("predicate").getString("operator"))
        assertEquals("pinned", terms[3].getString("key"))
        assertTrue(terms[3].getJSONObject("predicate").getBoolean("value"))
    }

    @Test
    fun archivedConditionMatchesArchivedOnly() {
        val condition = captureSearchCondition(ArchiveView.Archived, pinnedOnly = false, nowMicros = 99L)
        val terms = condition.getJSONArray("conditions").objects()
        assertEquals(2, terms.size)
        assertEquals("archived", terms[1].getString("key"))
        assertFalse(terms[1].has("condition"))
    }

    @Test
    fun parseSearchHitsUsesBodyExcerptAndPreservesRankOrder() {
        val items = listOf(
            JSONObject(
                """{"id":"aaa","fields":[{"field":{"type":"body"},"matched":true,"excerpt":"first match"}]}""",
            ),
            JSONObject(
                """{"id":"bbb","fields":[{"field":{"type":"attribute","namespace":"wiki","key":"title"},"matched":true,"excerpt":"title"},{"field":{"type":"body"},"matched":false,"excerpt":null}]}""",
            ),
            JSONObject("""{"fields":[]}"""),
        )
        val hits = parseSearchHits(items)
        assertEquals(listOf("aaa", "bbb"), hits.map { it.id })
        assertEquals("first match", hits[0].excerpt)
        assertTrue(hits[0].matched)
        assertEquals("", hits[1].excerpt)
        assertFalse(hits[1].matched)
    }

    @Test
    fun highlightRangesFindTermsCaseInsensitivelyAndMerge() {
        assertEquals(listOf(0 until 2, 5 until 7), searchHighlightRanges("ab x ab", "AB"))
        assertEquals(listOf(3 until 5), searchHighlightRanges("今日は同期する", "同期"))
        assertEquals(listOf(0 until 3), searchHighlightRanges("abcd", "ab bc"))
        assertEquals(emptyList<IntRange>(), searchHighlightRanges("abc", "  "))
    }

    @Test
    fun transient429IsRetryableRatherThanTooBroad() {
        assertEquals(SearchFailure.Failed, searchFailureFor("http_429"))
        assertEquals(SearchFailure.Failed, searchFailureFor("http_503"))
        assertEquals(SearchFailure.TooBroad, searchFailureFor("search_too_many"))
    }

    @Test
    fun nextSnoozeDeadlineIgnoresExpiredDeadlines() {
        fun capture(id: String, until: Long?) = Capture(
            id = id, body = "", createdAtMicros = null, archived = false, pinned = false,
            token = "t", snoozedUntilMicros = until,
        )
        val captures = listOf(
            capture("a", 2_500L),
            capture("b", 1_500L),
            capture("c", 500L),
            capture("d", null),
        )
        assertEquals(1_500L, nextSnoozeDeadline(captures, nowMicros = 1_000L))
        assertEquals(2_500L, nextSnoozeDeadline(captures.take(2), nowMicros = 2_000L))
    }

    @Test
    fun repeatedIdsAcrossSearchPagesKeepOnlyTheFirstRankedHit() {
        val hits = mutableListOf<CaptureSearchHit>()
        val seen = mutableSetOf<String>()
        mergeSearchHits(
            hits,
            seen,
            listOf(
                CaptureSearchHit("a", "first-a", true),
                CaptureSearchHit("b", "first-b", true),
            ),
        )
        mergeSearchHits(
            hits,
            seen,
            listOf(
                CaptureSearchHit("b", "second-b", false),
                CaptureSearchHit("c", "first-c", true),
            ),
        )
        assertEquals(listOf("a", "b", "c"), hits.map { it.id })
        assertEquals("first-b", hits[1].excerpt)
        assertEquals(hits, distinctSearchHits(hits + CaptureSearchHit("a", "duplicate-a", false)))
    }
}
