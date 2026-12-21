package org.harmion.mote

import java.io.IOException
import org.harmion.sdk.HarmionException
import org.harmion.sdk.NodeStatus

private const val UNKNOWN_CREATE = "Harmion での保存を確認できません。本文は端末に残っています。"
private const val UNKNOWN_MUTATION = "操作結果を確認できません。一覧で最新状態を確認してください。"

internal fun longFailure(error: Exception): String = when ((error as? HarmionException)?.code) {
    "long_authorization_changed" -> "作成時と認可先が異なるため操作していません。本文をコピーして退避できます。"
    "long_capture_changed", "http_404", "http_410" ->
        "Harmion の現在の本文や状態を確認できません。追記や完了は行わず、端末の本文と下書きを残しています。"
    "capture_too_large", "http_413" -> "本文がサイズ上限を超えています。下書きを短くするか退避してください。"
    "http_403" -> "この操作に必要な Harmion の権限がありません。"
    else -> if (error is IOException) "端末の long capture 記録を更新できません。下書きは画面に残しています。"
    else "Harmion での保存結果を確認できません。下書きは端末に残っています。"
}

internal fun NodeStatus.toSyncUi() = SyncUi(
    enabled = syncEnabled,
    permitted = syncPermitted,
    blockedCode = syncBlockedCode,
    blockedMessage = syncBlockedMessage,
    lastSuccessAtMicros = lastSuccessAtMicros,
    lastError = lastError,
    inFlight = syncInFlight.isNotEmpty(),
    retrying = syncRetrying,
)

internal fun connectionFailure(error: Exception): Pair<MoteConnection, String> {
    val code = (error as? HarmionException)?.code
    android.util.Log.w("Mote", "connection failure: ${code ?: error.javaClass.simpleName}")
    return when (code) {
        "not_authorized", "http_401", "oauth_invalid_grant", "reauthorize" ->
            MoteConnection.NeedsApproval to "Harmion の承認が必要です。"
        "denied", "approval_denied" -> MoteConnection.NeedsApproval to "接続は承認されませんでした。"
        "approval_timeout" -> MoteConnection.NeedsApproval to "承認の待ち時間が終了しました。"
        "approval_expired" -> MoteConnection.NeedsApproval to "承認要求の有効期限が切れました。"
        "completed" -> MoteConnection.NeedsApproval to "承認は完了しましたが、接続できませんでした。"
        "timeout" -> MoteConnection.Unavailable to "Harmion との通信がタイムアウトしました。"
        "expired" -> MoteConnection.Unavailable to "Harmion との通信の有効期限が切れました。"
        "node_untrusted" -> MoteConnection.Unavailable to "Harmion の署名が一致しません。"
        "node_unavailable" -> MoteConnection.Unavailable to "Harmion が利用できません。インストールと起動状態を確認してください。"
        "subscription_reset_limit" -> MoteConnection.Failed to "一覧を取得し直せませんでした。再接続してください。"
        else -> MoteConnection.Failed to "Harmion との接続を確認できません。再接続してください。"
    }
}

internal fun mutationFailure(error: Exception, create: Boolean): String = when {
    error is IOException -> "端末に保存できないため、Harmion には送信していません。"
    error is HarmionException -> when (error.code) {
        "capture_too_large" -> "short capture が長すぎます。本文を短くしてください。"
        "pending_authorization_changed" -> "送信時と認可先が異なるため再送していません。取り消して本文を書き直せます。"
        "capture_changed", "http_410", "http_404" -> "capture の最新状態を確認してから、やり直してください。"
        "capture_shared" -> "ほかの種類にも属する capture は Mote から削除できません。"
        "http_403" -> "この操作に必要な Harmion の権限がありません。"
        else -> if (create) UNKNOWN_CREATE else UNKNOWN_MUTATION
    }
    else -> if (create) UNKNOWN_CREATE else UNKNOWN_MUTATION
}

internal const val MAX_DRAFT_CHARS = 1024 * 1024

/**
 * A draft is embedded in the encoded save request, which [boundedRequest] caps
 * at [MAX_REQUEST_BYTES]. Cap the body's UTF-8 bytes below that so the composer
 * rejects text the node would refuse; the difference leaves room for the JSON
 * keys, token and string escaping around the body.
 */
internal const val MAX_DRAFT_BYTES = MAX_REQUEST_BYTES - 16 * 1024

/** Whether the composer must refuse [body]: too many characters or too many bytes. */
internal fun draftTooLong(body: String): Boolean {
    if (body.length > MAX_DRAFT_CHARS) return true
    // A UTF-8 character is at most 6 escaped bytes, so a shorter body cannot
    // exceed the byte cap; the encoding stays off the keystroke path for normal
    // text. The encoded length is measured, not the raw one, so it matches the
    // encoded request that boundedRequest checks.
    if (body.length <= MAX_DRAFT_BYTES / 6) return false
    return org.json.JSONObject.quote(body).toByteArray(Charsets.UTF_8).size > MAX_DRAFT_BYTES
}

/**
 * Whether [MoteViewModel.onCleared] must write the short draft. The draft has to
 * have been read from the journal first ([available]); otherwise the empty
 * in-memory draft would replace a journal that was never loaded. The queue of
 * unconfirmed creates is part of every record, so flushing the body never drops one.
 */
internal fun draftFlushNeeded(
    available: Boolean,
    draft: CaptureDraft,
    onDisk: CaptureDraft?,
): Boolean = available && draft != onDisk

internal const val SEARCH_DEBOUNCE_MS = 120L

/**
 * How long a projected row stands in for the node's echo. A write that the subscription
 * never reports must not keep the row wrong forever, and a slow echo re-applies the value.
 */
internal const val PREVIEW_TTL_MILLIS = 8_000L
internal val connectionErrorCodes = setOf("not_authorized", "http_401", "oauth_invalid_grant", "node_unavailable", "reauthorize")
