package org.harmion.android.ui

import java.text.NumberFormat
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import org.harmion.android.core.NativeFailure
import org.harmion.android.core.SyncBlockCode
import org.harmion.sdk.HarmionException
import org.json.JSONArray
import org.json.JSONObject

// Harmion always renders clock times as 24-hour values. Explicit patterns keep
// the screens stable even when the system locale prefers AM/PM, and the locale
// only affects the surrounding labels.
private val dateTimeFormatter =
    DateTimeFormatter.ofPattern("yyyy/MM/dd HH:mm", Locale.JAPAN)
private val dateFormatter = DateTimeFormatter.ofPattern("yyyy/MM/dd", Locale.JAPAN)
private val clockFormatter = DateTimeFormatter.ofPattern("HH:mm", Locale.JAPAN)

internal fun shortId(value: String?): String {
    if (value.isNullOrEmpty()) return "—"
    return if (value.length <= 20) value else "${value.take(8)}…${value.takeLast(4)}"
}

internal fun formatBytes(bytes: Long): String {
    if (bytes < 1024) return "$bytes B"
    val units = listOf("KB", "MB", "GB", "TB")
    var value = bytes.toDouble() / 1024.0
    var index = 0
    while (value >= 1024 && index < units.lastIndex) {
        value /= 1024.0
        index++
    }
    return "${NumberFormat.getNumberInstance().apply { maximumFractionDigits = 1 }.format(value)} ${units[index]}"
}

/** "3分前" style relative time, with a 24-hour clock for recent values. */
internal fun formatMicros(micros: Long): String {
    val date = Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault())
    val elapsed = System.currentTimeMillis() - date.toInstant().toEpochMilli()
    return when {
        elapsed < 0 -> dateTimeFormatter.format(date)
        elapsed < 60_000 -> "たった今"
        elapsed < 3_600_000 -> "${elapsed / 60_000}分前"
        elapsed < 86_400_000 -> "${elapsed / 3_600_000}時間前"
        elapsed < 7 * 86_400_000 -> "${elapsed / 86_400_000}日前"
        else -> dateFormatter.format(date)
    }
}

/** Relative time plus an explicit 24-hour clock for at-a-glance accuracy. */
internal fun formatMicrosWithClock(micros: Long): String {
    val date = Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault())
    val elapsed = System.currentTimeMillis() - date.toInstant().toEpochMilli()
    return when {
        elapsed < 0 -> dateTimeFormatter.format(date)
        elapsed < 60_000 -> "たった今（${clockMicros(micros)}）"
        elapsed < 86_400_000 -> "${formatMicros(micros)}（${clockMicros(micros)}）"
        else -> dateTimeFormatter.format(date)
    }
}

internal fun absoluteMicros(micros: Long): String =
    dateTimeFormatter.format(
        Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault()),
    )

internal fun clockMicros(micros: Long): String =
    clockFormatter.format(
        Instant.ofEpochMilli(micros / 1000).atZone(ZoneId.systemDefault()),
    )

internal fun membershipLabel(value: String?): String =
    when (value) {
        "active" -> "active"
        "unconfirmed" -> "unconfirmed"
        "retired" -> "retired"
        "conflict" -> "conflict"
        else -> "—"
    }

internal fun memberStateLabel(value: String): String =
    when (value) {
        "active" -> "active"
        "retired" -> "retired"
        "pending" -> "pending"
        "unconfirmed" -> "unconfirmed"
        "conflict" -> "conflict"
        else -> value.ifBlank { "不明" }
    }

internal fun syncBlockedLabel(code: String?): String =
    when (code) {
        SyncBlockCode.AUTO_SYNC_DISABLED -> "自動同期が無効"
        SyncBlockCode.OFFLINE -> "ネットワーク待ち"
        SyncBlockCode.ROAMING -> "ローミング中は停止"
        SyncBlockCode.WIFI_ONLY -> "Wi-Fi待ち"
        SyncBlockCode.METERED -> "従量制回線のため停止"
        SyncBlockCode.CHARGING_ONLY -> "充電待ち"
        SyncBlockCode.LOW_BATTERY -> "バッテリー残量低下"
        SyncBlockCode.STORAGE -> "空き容量不足"
        SyncBlockCode.NETWORK -> "ネットワーク待ち"
        SyncBlockCode.POLICY -> "ポリシーにより停止"
        else -> "停止中"
    }

/** Stable per-peer sync failure codes emitted by the runtime. */
internal fun syncFailureLabel(code: String?): String =
    when (code) {
        "timeout" -> "応答がありません"
        "capacity" -> "相手が混雑しています"
        "transport_error" -> "接続できません"
        "invalid_response" -> "応答が不正です"
        "record_rejected" -> "更新が拒否されました"
        "peer_retired" -> "retired peer"
        "membership_conflict" -> "membership conflict"
        "unauthenticated" -> "認証に失敗しました"
        "identity_mismatch" -> "ノードIDが一致しません"
        "storage_error" -> "保存領域のエラー"
        "sync_error" -> "同期エラー"
        else -> "同期エラー"
    }

/** Runtime failures carry the peer ID first; the UI only needs the class. */
internal fun syncErrorLabel(raw: String?): String? {
    val text = raw?.trim().orEmpty()
    if (text.isEmpty()) return null
    val code = text.substringAfterLast(": ", missingDelimiterValue = "")
    return if (code.isEmpty()) text else syncFailureLabel(code)
}

/**
 * User-facing text for admin/App API failures. The SDK reports transport
 * status as `Http(403)`; showing that verbatim tells the user nothing.
 */
internal fun errorLabel(error: Throwable?): String {
    val apiCode =
        (error as? HarmionException)?.apiCode ?: (error as? NativeFailure)?.apiCode
    apiCodeLabel(apiCode)?.let { return it }
    val code = (error as? HarmionException)?.code ?: (error as? NativeFailure)?.code
    val status =
        (error as? HarmionException)?.httpStatus
            ?: (error as? NativeFailure)?.httpStatus
            ?: code?.takeIf { it.startsWith("http_") }?.removePrefix("http_")?.toIntOrNull()
    status?.let {
        return when (it) {
            400 -> "要求を処理できませんでした。もう一度お試しください。"
            401 -> "認証に失敗しました。ノードを開き直してください。"
            403 -> "この端末に必要な管理権限がありません。"
            404 -> "対象が見つかりません。画面を更新してください。"
            in 500..599 -> "ノードで一時的なエラーが発生しました。時間をおいて再試行してください。"
            else -> errorLabelFromMessage(error?.message)
        }
    }
    return errorLabelFromMessage(error?.message)
}

private fun errorLabelFromMessage(message: String?): String {
    val raw = message?.trim().orEmpty()
    if (raw.isEmpty()) return "不明なエラーが発生しました。"
    return when {
        raw.contains("Http(400)") -> "要求を処理できませんでした。もう一度お試しください。"
        raw.contains("Http(401)") -> "認証に失敗しました。ノードを開き直してください。"
        raw.contains("Http(403)") -> "この端末に必要な管理権限がありません。"
        raw.contains("Http(404)") -> "対象が見つかりません。画面を更新してください。"
        raw.startsWith("Http(5") -> "ノードで一時的なエラーが発生しました。時間をおいて再試行してください。"
        raw.contains("timeout", ignoreCase = true) -> "ノードの応答がありません。再試行してください。"
        raw.contains("not_running") -> "ノードが停止しています。少し待ってから再試行してください。"
        raw.contains("sync blocked by policy:") ->
            "同期を停止中: ${syncBlockedLabel(raw.substringAfter("sync blocked by policy:").trim())}"
        raw.contains("sync_blocked") -> "同期ポリシーにより停止しています。"
        raw.contains("OwnerRecoveryInvalid") || raw.contains("owner_recovery_invalid") ->
            "リカバリコードが違います。"
        raw.contains("OwnerAssertionRequired") || raw.contains("owner_assertion_required") ->
            "所有者の承認が必要です。"
        raw.contains("OwnerChallengeExpired") || raw.contains("owner_challenge_expired") ->
            "承認の有効期限が切れました。"
        raw.contains("cancelled", ignoreCase = true) -> "キャンセルしました。"
        else -> raw
    }
}

/** User-facing guidance for the Interpreter v2 App API error codes. */
internal fun apiCodeLabel(apiCode: String?): String? =
    when (apiCode) {
        "interpreter_mismatch" ->
            "対象の manifest_digest が現在の登録と一致しません。一覧を取り直してください。"
        "interpreter_not_approved" -> "承認対象は pending の Provider のみです。"
        "interpreter_name_conflict" ->
            "同名の承認済み Provider があります。置き換える場合は置換を指定してください。"
        "invocation_id_conflict" -> "同じ invocation_id の呼び出しが実行中です。"
        "interpreter_cancelled" -> "呼び出しはキャンセルされました。"
        "interpreter_buffer_exhausted" ->
            "ノード全体の応答バッファ上限に達しました。時間をおいて再試行してください。"
        "interpreter_input_too_large" -> "呼び出し入力または本文が上限を超えています。"
        "interpreter_capacity" ->
            "同時実行数または登録件数の上限に達しました。時間をおいて再試行してください。"
        "interpreter_invalid_response" -> "Provider 応答が契約に違反しています。"
        "interpreter_unavailable" -> "Provider が未接続または利用できません。"
        "interpreter_timeout" -> "呼び出しがタイムアウトしました。"
        "forbidden" ->
            "権限がありません（provide_patterns / call_patterns または Read<Filter> を確認してください）。"
        "not_found" -> "対象が見つからないか、可視範囲外です。"
        else -> null
    }

internal const val NO_PERMISSION = "権限なし（不可）"
internal const val PROVIDE_WILDCARD_DELEGATION =
    "この名前空間に将来追加・更新される Provider を追加承認なしで提供可能にする"
internal const val CALL_WILDCARD_DELEGATION =
    "この名前空間に将来追加される Provider を含め、各 Provider の登録元アプリが持つ `Read<Filter>` の範囲から算出された出力の受け取りを許可する"
internal const val APPROVE_TOMBSTONE_NOTICE =
    "過去に revoke された名前の再許可: 承認すると名前の tombstone が解除され、この Provider が approved になります"

/**
 * Removes terminal control sequences, line breaks and bidi overrides from
 * server/app-supplied text before it is shown. The string is trimmed and
 * bounded so an untrusted name cannot cover the rest of the screen.
 */
internal fun sanitizeUntrusted(raw: String): String {
    val cleaned =
        raw.filterNot { char ->
            char.isISOControl() ||
                char == '\u2028' ||
                char == '\u2029' ||
                char in '\u202A'..'\u202E' ||
                char in '\u2066'..'\u2069' ||
                char in '\u200E'..'\u200F' ||
                char == '\u061C'
        }.trim()
    return if (cleaned.length > 120) "${cleaned.take(120)}…" else cleaned
}

internal fun isWildcardPattern(pattern: String): Boolean =
    pattern == "*" || pattern.endsWith("/*")

internal fun formatPatternList(patterns: List<String>, delegation: String): String {
    if (patterns.isEmpty()) return NO_PERMISSION
    val cleaned = patterns.map(::sanitizeUntrusted)
    val joined = cleaned.joinToString(", ")
    val wildcards = cleaned.filter(::isWildcardPattern)
    return if (wildcards.isEmpty()) {
        joined
    } else {
        "$joined（ワイルドカード ${wildcards.joinToString(", ")} は委譲: $delegation）"
    }
}

internal fun stringArray(array: JSONArray?): List<String> =
    array?.let { values ->
        (0 until values.length()).mapNotNull { index ->
            values.optString(index).takeIf { it.isNotEmpty() }
        }
    } ?: emptyList()

internal fun grantSummary(grants: JSONObject?): List<String> {
    if (grants == null) return emptyList()
    val summary = mutableListOf<String>()
    grants.optJSONObject("read")?.let { summary += "データの読み取り (${filterLabel(it)})" }
    grants.optJSONObject("write")?.let { summary += "データの書き込み (${filterLabel(it)})" }
    val provide = stringArray(grants.optJSONArray("provide_patterns"))
    val call = stringArray(grants.optJSONArray("call_patterns"))
    summary += "Interpreterの提供 (provide_patterns): ${formatPatternList(provide, PROVIDE_WILDCARD_DELEGATION)}"
    summary += "Interpreterの呼び出し (call_patterns): ${formatPatternList(call, CALL_WILDCARD_DELEGATION)}"
    return summary
}

/** Builds a v2 GrantSpec body, dropping the retired `call` / `provide` fields. */
internal fun grantSpecJson(
    existing: JSONObject?,
    providePatterns: List<String>,
    callPatterns: List<String>,
): JSONObject {
    val out = JSONObject()
    existing?.optJSONObject("read")?.let { out.put("read", it) }
    existing?.optJSONObject("write")?.let { out.put("write", it) }
    out.put("provide_patterns", JSONArray(providePatterns))
    out.put("call_patterns", JSONArray(callPatterns))
    return out
}

internal fun sanitizeGrants(grants: JSONObject?): JSONObject =
    grantSpecJson(
        grants,
        stringArray(grants?.optJSONArray("provide_patterns")),
        stringArray(grants?.optJSONArray("call_patterns")),
    )

internal fun parsePatternText(text: String): List<String> =
    text.split(',', '\n', '\r', ' ', '\t')
        .map { it.trim() }
        .filter { it.isNotEmpty() }
        .distinct()

private fun filterLabel(filter: JSONObject): String =
    when (filter.optString("type")) {
        "all" -> "すべて"
        "kinds" ->
            filter.optJSONArray("kinds")?.let { array ->
                (0 until array.length()).joinToString(", ") {
                    sanitizeUntrusted(array.getString(it))
                }
            } ?: "指定した種類"
        else -> "不明"
    }
