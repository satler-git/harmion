package org.harmion.mote

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter

internal fun previewOf(body: String): String {
    val singleLine = body.trim().replace('\n', ' ').replace('\r', ' ')
    if (singleLine.length <= 72) return singleLine.ifBlank { "（本文なし）" }
    return singleLine.take(if (singleLine[72].isLowSurrogate()) 71 else 72) + "…"
}

internal fun archiveLabel(capture: Capture) = if (capture.archived) "Inbox に戻す" else "アーカイブ"
internal fun pinLabel(capture: Capture) = if (capture.pinned) "ピン留め解除" else "ピン留め"
internal val shortTime = DateTimeFormatter.ofPattern("HH:mm")
internal val detailTime = DateTimeFormatter.ofPattern("yyyy/MM/dd  HH:mm")

internal fun Long.atZone(zone: ZoneId): ZonedDateTime =
    Instant.ofEpochSecond(Math.floorDiv(this, 1_000_000L), Math.floorMod(this, 1_000_000L) * 1_000L).atZone(zone)

internal fun copyCapture(context: Context, text: String) {
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("Mote", text))
    if (android.os.Build.VERSION.SDK_INT < 33) android.widget.Toast.makeText(context, "コピーしました", android.widget.Toast.LENGTH_SHORT).show()
}

internal fun shareCapture(context: Context, text: String) {
    val payload = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
    context.startActivity(Intent.createChooser(payload, null))
}
