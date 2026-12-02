package org.harmion.android.ui

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ConflictModelsTest {
    private fun hex(char: Char) = char.toString().repeat(64)

    private fun inspectJson(): JSONObject =
        JSONObject(
            """
            {
              "view": {
                "content": {
                  "id": "${hex('a')}",
                  "body": "left",
                  "attributes": [
                    {"namespace": "wiki", "key": "title", "value": "T"},
                    {"namespace": "wiki", "key": "empty", "value": ""}
                  ],
                  "kinds": ["note"]
                },
                "edit_token": "${hex('b')}",
                "conflicts": [
                  {"type": "body"},
                  {"type": "attribute", "namespace": "wiki", "key": "title"},
                  {"type": "kind", "name": "note"}
                ],
                "deletion_conflict": false
              },
              "candidates": [
                {
                  "field": {"type": "body"},
                  "candidates": [
                    {"value": {"type": "body", "value": "left"}, "versions": ["${hex('1')}"]},
                    {"value": {"type": "body", "value": "right"}, "versions": ["${hex('2')}"]}
                  ]
                },
                {
                  "field": {"type": "attribute", "namespace": "wiki", "key": "title"},
                  "candidates": [
                    {"value": {"type": "attribute", "value": "T"}, "versions": ["${hex('3')}"]},
                    {"value": {"type": "absent"}, "versions": ["${hex('4')}"]}
                  ]
                },
                {
                  "field": {"type": "kind", "name": "note"},
                  "candidates": [
                    {"value": {"type": "kind", "value": true}, "versions": ["${hex('5')}"]},
                    {"value": {"type": "kind", "value": false}, "versions": ["${hex('6')}"]}
                  ]
                },
                {
                  "field": {"type": "attribute", "namespace": "wiki", "key": "unconflicted"},
                  "candidates": [
                    {"value": {"type": "attribute", "value": "x"}, "versions": ["${hex('7')}"]}
                  ]
                }
              ],
              "deleted": false
            }
            """.trimIndent(),
        )

    @Test
    fun parsesOnlyConflictedFieldsAndMarksCurrentValues() {
        val detail = ConflictDetail.parse(inspectJson())

        assertEquals(3, detail.groups.size)
        assertEquals(ConflictField.Body, detail.groups[0].field)
        assertEquals("wiki/title", detail.groups[1].field.label)
        assertEquals("kind: note", detail.groups[2].field.label)

        val body = detail.groups[0]
        assertTrue(detail.isCurrent(body.field, body.candidates[0]))
        assertFalse(detail.isCurrent(body.field, body.candidates[1]))

        val title = detail.groups[1]
        assertTrue(detail.isCurrent(title.field, title.candidates[0]))
        assertFalse(detail.isCurrent(title.field, title.candidates[1]))
        assertEquals("未設定", title.candidates[1].display)

        val kind = detail.groups[2]
        assertTrue(detail.isCurrent(kind.field, kind.candidates[0]))
        assertFalse(detail.isCurrent(kind.field, kind.candidates[1]))
    }

    @Test
    fun serializesCandidateSelectionsAsFlatNativeFieldSpecs() {
        val detail = ConflictDetail.parse(inspectJson())
        val selections = detail.groups.map { checkNotNull(it.selectionSpec(1)) }
        assertEquals(listOf("body", "attribute", "kind"), selections.map { it.getString("field") })
        assertEquals("wiki", selections[1].getString("namespace"))
        assertEquals("title", selections[1].getString("key"))
        assertEquals("note", selections[2].getString("name"))
        assertEquals(hex('2'), selections[0].getString("version"))
        assertEquals(hex('1'), selections[0].getJSONArray("replaces").getString(0))
        assertEquals(hex('2'), selections[0].getJSONArray("replaces").getString(1))
    }

    @Test
    fun keepsNullAndEmptyStringDistinctFromAbsent() {
        assertEquals("null", attributeText(org.json.JSONObject.NULL))
        assertEquals("\"\"", attributeText(""))
        assertEquals("\"text\"", attributeText("text"))
        assertTrue(jsonEquals(1, 1.0))
        assertFalse(jsonEquals(null, org.json.JSONObject.NULL))
    }

    @Test
    fun parsesSummaryFields() {
        val summary =
            ConflictSummary.parse(
                JSONObject(
                    """
                    {
                      "content": {"id": "${hex('c')}", "body": "first line\nsecond"},
                      "conflicts": [
                        {"type": "body"},
                        {"type": "attribute", "namespace": "wiki", "key": "title"}
                      ],
                      "deletion_conflict": true
                    }
                    """.trimIndent(),
                ),
            )

        assertEquals(hex('c'), summary?.contentId)
        assertEquals("first line", summary?.preview)
        assertEquals(listOf("本文", "wiki/title"), summary?.fields?.map { it.label })
        assertTrue(summary?.deletionConflict == true)
    }

    @Test
    fun detectsConflictMarkers() {
        assertTrue(containsConflictMarkers("a\n<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs"))
        assertFalse(containsConflictMarkers("a\nb"))
    }
}
