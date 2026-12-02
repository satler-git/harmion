package org.harmion.android.ui

import org.harmion.android.core.NativeFailure
import org.harmion.sdk.HarmionException
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.math.BigDecimal

/**
 * Parsed conflict views. The App API returns candidates for every field; only
 * fields that the node reports as conflicted (or that still have more than one
 * candidate) belong on the resolution screen.
 */
internal sealed interface ConflictField {
    val key: String
    val label: String
    val order: Int
        get() =
            when (this) {
                Body -> 0
                is Attribute -> 1
                is Kind -> 2
            }

    fun specJson(): JSONObject

    data object Body : ConflictField {
        override val key = "body"
        override val label = "本文"

        override fun specJson(): JSONObject = JSONObject().put("field", "body")
    }

    data class Attribute(
        val namespace: String,
        val keyName: String,
    ) : ConflictField {
        override val key = "attribute:${namespace.length}:$namespace:$keyName"
        override val label = if (namespace.isEmpty()) keyName else "$namespace/$keyName"

        override fun specJson(): JSONObject =
            JSONObject()
                .put("field", "attribute")
                .put("namespace", namespace)
                .put("key", keyName)
    }

    data class Kind(val name: String) : ConflictField {
        override val key = "kind:$name"
        override val label = "kind: $name"

        override fun specJson(): JSONObject = JSONObject().put("field", "kind").put("name", name)
    }
}

internal sealed interface CandidateValue {
    data class Body(val text: String) : CandidateValue

    /** [absent] is the node's unset value; a present null is `JSONObject.NULL`. */
    data class Attribute(
        val value: Any?,
        val absent: Boolean,
    ) : CandidateValue

    data class Kind(val member: Boolean) : CandidateValue
}

internal data class Candidate(
    val value: CandidateValue,
    val versions: List<String>,
) {
    val display: String
        get() =
            when (value) {
                is CandidateValue.Body -> value.text
                is CandidateValue.Attribute ->
                    if (value.absent) {
                        "未設定"
                    } else {
                        attributeText(value.value)
                    }
                is CandidateValue.Kind -> if (value.member) "所属する" else "所属しない"
            }

    val lines: Int
        get() = if (value is CandidateValue.Body) value.text.lineSequence().count() else 1
}

internal data class FieldGroup(
    val field: ConflictField,
    val candidates: List<Candidate>,
) {
    fun selectionSpec(index: Int): JSONObject? {
        val version = candidates.getOrNull(index)?.versions?.firstOrNull() ?: return null
        return field.specJson()
            .put("version", version)
            .put("replaces", JSONArray(candidates.flatMap { it.versions }))
    }
}

internal data class CurrentContent(
    val body: String,
    val attributes: Map<ConflictField.Attribute, Any?>,
    val kinds: Set<String>,
)

internal data class ConflictDetail(
    val contentId: String,
    val token: String,
    val current: CurrentContent,
    val groups: List<FieldGroup>,
    val deletionConflict: Boolean,
    val deleted: Boolean,
) {
    val hasOpenConflicts: Boolean
        get() = groups.isNotEmpty() || deletionConflict || deleted

    val bodyGroup: FieldGroup?
        get() = groups.firstOrNull { it.field == ConflictField.Body }

    fun isCurrent(field: ConflictField, candidate: Candidate): Boolean =
        when (field) {
            ConflictField.Body ->
                (candidate.value as? CandidateValue.Body)?.text == current.body
            is ConflictField.Attribute -> {
                val present = current.attributes.containsKey(field)
                when (val value = candidate.value) {
                    is CandidateValue.Attribute ->
                        if (value.absent) {
                            !present
                        } else {
                            present && jsonEquals(current.attributes[field], value.value)
                        }
                    else -> false
                }
            }
            is ConflictField.Kind -> {
                val value = candidate.value as? CandidateValue.Kind
                value != null && current.kinds.contains(field.name) == value.member
            }
        }

    companion object {
        fun parse(json: JSONObject): ConflictDetail {
            val view = json.getJSONObject("view")
            val content = view.getJSONObject("content")
            val contentId = content.getString("id")
            val token = view.getString("edit_token")
            val current =
                CurrentContent(
                    body = content.optString("body"),
                    attributes = parseCurrentAttributes(content.optJSONArray("attributes")),
                    kinds = parseKinds(content.optJSONArray("kinds")),
                )
            val conflicted = buildSet {
                val fields = view.optJSONArray("conflicts") ?: JSONArray()
                for (index in 0 until fields.length()) {
                    parseField(fields.optJSONObject(index) ?: continue)?.let { add(it.key) }
                }
            }
            val groups = mutableListOf<FieldGroup>()
            val groupsJson = json.optJSONArray("candidates") ?: JSONArray()
            for (index in 0 until groupsJson.length()) {
                val groupJson = groupsJson.optJSONObject(index) ?: continue
                val field = parseField(groupJson.optJSONObject("field") ?: continue) ?: continue
                val candidates = parseCandidates(groupJson.optJSONArray("candidates"))
                if (candidates.isEmpty()) continue
                if (field.key in conflicted || candidates.size > 1) {
                    groups += FieldGroup(field, candidates)
                }
            }
            return ConflictDetail(
                contentId = contentId,
                token = token,
                current = current,
                groups = groups.sortedWith(compareBy({ it.field.order }, { it.field.label })),
                deletionConflict = view.optBoolean("deletion_conflict"),
                deleted = json.optBoolean("deleted"),
            )
        }
    }
}

internal data class ConflictSummary(
    val contentId: String,
    val preview: String,
    val fields: List<ConflictField>,
    val deletionConflict: Boolean,
) {
    val shortId: String
        get() = contentId.take(8)

    companion object {
        fun parse(json: JSONObject): ConflictSummary? {
            val content = json.optJSONObject("content") ?: return null
            val id = content.optString("id").takeIf { it.length == 64 } ?: return null
            val fields = mutableListOf<ConflictField>()
            val conflicts = json.optJSONArray("conflicts") ?: JSONArray()
            for (index in 0 until conflicts.length()) {
                parseField(conflicts.optJSONObject(index) ?: continue)?.let { fields += it }
            }
            return ConflictSummary(
                contentId = id,
                preview =
                    content.optString("body").lineSequence().map(String::trim)
                        .firstOrNull { it.isNotEmpty() }?.take(140) ?: "本文なし",
                fields = fields.distinctBy { it.key },
                deletionConflict = json.optBoolean("deletion_conflict"),
            )
        }
    }
}

internal fun parseField(json: JSONObject): ConflictField? =
    when (json.optString("type")) {
        "body" -> ConflictField.Body
        "attribute" ->
            ConflictField.Attribute(json.optString("namespace"), json.optString("key"))
        "kind" -> ConflictField.Kind(json.optString("name"))
        else -> null
    }

private fun parseCandidates(json: JSONArray?): List<Candidate> {
    if (json == null) return emptyList()
    return buildList {
        for (index in 0 until json.length()) {
            val candidate = json.optJSONObject(index) ?: continue
            val value = parseCandidateValue(candidate.optJSONObject("value")) ?: continue
            val versions = mutableListOf<String>()
            val array = candidate.optJSONArray("versions") ?: JSONArray()
            for (version in 0 until array.length()) {
                array.optString(version).takeIf { it.isNotEmpty() }?.let(versions::add)
            }
            if (versions.isNotEmpty()) add(Candidate(value, versions))
        }
    }
}

private fun parseCandidateValue(json: JSONObject?): CandidateValue? {
    if (json == null) return null
    return when (json.optString("type")) {
        "body" -> CandidateValue.Body(json.optString("value"))
        "attribute" ->
            CandidateValue.Attribute(
                value = if (json.has("value")) json.get("value") else JSONObject.NULL,
                absent = false,
            )
        "absent" -> CandidateValue.Attribute(value = null, absent = true)
        "kind" -> CandidateValue.Kind(json.optBoolean("value"))
        else -> null
    }
}

private fun parseCurrentAttributes(json: JSONArray?): Map<ConflictField.Attribute, Any?> {
    if (json == null) return emptyMap()
    return buildMap {
        for (index in 0 until json.length()) {
            val entry = json.optJSONObject(index) ?: continue
            val field =
                ConflictField.Attribute(
                    entry.optString("namespace"),
                    entry.optString("key"),
                )
            put(field, if (entry.has("value")) entry.get("value") else JSONObject.NULL)
        }
    }
}

private fun parseKinds(json: JSONArray?): Set<String> {
    if (json == null) return emptySet()
    return buildSet {
        for (index in 0 until json.length()) {
            json.optString(index).takeIf { it.isNotEmpty() }?.let(::add)
        }
    }
}

internal fun attributeText(value: Any?): String =
    when {
        value == null || value === JSONObject.NULL -> "null"
        value is String -> JSONObject.quote(value)
        value is JSONObject -> value.toString(2)
        value is JSONArray -> value.toString(2)
        else -> value.toString()
    }

internal fun jsonEquals(first: Any?, second: Any?): Boolean {
    if (first === JSONObject.NULL || second === JSONObject.NULL) {
        return first === second
    }
    if (first == null || second == null) return first == null && second == null
    if (first is JSONObject && second is JSONObject) {
        if (first.length() != second.length()) return false
        val keys = first.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            if (!second.has(key) || !jsonEquals(first.opt(key), second.opt(key))) return false
        }
        return true
    }
    if (first is JSONArray && second is JSONArray) {
        if (first.length() != second.length()) return false
        for (index in 0 until first.length()) {
            if (!jsonEquals(first.opt(index), second.opt(index))) return false
        }
        return true
    }
    if (first is Number && second is Number) {
        return runCatching {
            BigDecimal(first.toString()).compareTo(BigDecimal(second.toString())) == 0
        }.getOrDefault(first.toString() == second.toString())
    }
    return first == second
}

internal fun containsConflictMarkers(text: String): Boolean =
    text.lineSequence().any { line ->
        line.startsWith("<<<<<<<") || line.startsWith("=======") || line.startsWith(">>>>>>>")
    }

internal fun Throwable.conflictMessage(): String {
    val code = (this as? HarmionException)?.code ?: (this as? NativeFailure)?.code
    return when {
        this is java.io.IOException -> "ノードとの接続を確認できません。"
        this is JSONException -> "データを読み取れませんでした。"
        code == "http_410" || code == "token_expired" || code == "expired" ->
            "編集元の有効期限が切れました。再取得してください。"
        code == "invalid_request" || code == "http_400" ->
            "競合の解決内容を受け付けられませんでした。候補を確認してください。"
        code == "http_404" || code == "not_found" -> "対象のデータが見つかりません。"
        code == "http_403" || code == "forbidden" -> "この操作に必要な権限がありません。"
        code == "http_413" || code == "response_too_large" -> "データが大きすぎて表示できません。"
        code == "http_429" -> "取得が集中しています。しばらく待って再試行してください。"
        code == "not_running" || code == "not_initialized" -> "ノードが起動していません。"
        else -> "操作を完了できませんでした。"
    }
}
