package org.harmion.android.ui

import android.graphics.Bitmap
import android.graphics.Color
import android.util.Base64
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.util.zip.GZIPInputStream
import java.util.zip.GZIPOutputStream

/**
 * The peer transfer code format shared with the desktop tools:
 * `harmion-peer:v1:z:<base64url(gzip(PeerRegistration JSON))>`.
 *
 * A code only carries public discovery data. Joining still requires the cluster's
 * membership approval; scanning never grants trust or access by itself.
 */
object PeerCode {
    private const val PREFIX = "harmion-peer:v1:"
    private const val GZIP_PREFIX = "harmion-peer:v1:z:"

    private const val FLAGS = Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP
    private const val MAX_TEXT_BYTES = 2 * 1024 * 1024
    private const val MAX_DECODED_BYTES = 1024 * 1024

    fun encode(registrationJson: ByteArray): String {
        val output = ByteArrayOutputStream()
        GZIPOutputStream(output).use { it.write(registrationJson) }
        return GZIP_PREFIX + Base64.encodeToString(output.toByteArray(), FLAGS)
    }

    fun decode(text: String): ByteArray? {
        val trimmed = text.trim()
        if (trimmed.length > MAX_TEXT_BYTES) return null
        return runCatching {
            when {
                trimmed.startsWith(GZIP_PREFIX) ->
                    gunzip(Base64.decode(trimmed.removePrefix(GZIP_PREFIX), FLAGS))
                trimmed.startsWith(PREFIX) ->
                    Base64.decode(trimmed.removePrefix(PREFIX), FLAGS)
                else -> null
            }
        }.getOrNull()
    }

    private fun gunzip(bytes: ByteArray): ByteArray =
        GZIPInputStream(ByteArrayInputStream(bytes)).use { input ->
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(8 * 1024)
            var total = 0
            while (true) {
                val read = input.read(buffer)
                if (read < 0) break
                total += read
                if (total > MAX_DECODED_BYTES) {
                    throw IllegalArgumentException("peer code expands beyond the limit")
                }
                output.write(buffer, 0, read)
            }
            output.toByteArray()
        }
}

object QrCode {
    /**
     * QR version 40 with low error correction holds 2953 bytes; leave a margin
     * for the mode/encoding overhead. Anything longer makes `QRCodeWriter` throw
     * `WriterException` on the main thread, so it is rejected up front (AA-4).
     */
    private const val MAX_QR_BYTES = 2900

    /** Renders a QR code, or null when the text is too long to encode. */
    fun render(text: String, size: Int = 768): Bitmap? {
        if (text.toByteArray(Charsets.UTF_8).size > MAX_QR_BYTES) return null
        return runCatching {
            val matrix = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, size, size)
            val pixels = IntArray(size * size)
            for (y in 0 until size) {
                for (x in 0 until size) {
                    pixels[y * size + x] = if (matrix[x, y]) Color.BLACK else Color.WHITE
                }
            }
            Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888)
        }.getOrNull()
    }
}
