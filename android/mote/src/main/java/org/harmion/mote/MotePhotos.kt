package org.harmion.mote

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.ImageDecoder
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.Image
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.harmion.sdk.Requests
import java.io.File
import java.io.FileOutputStream

internal const val MAX_PHOTO = 10 * 1024 * 1024
internal class StagedPhoto(val id: String, val media: String, val bytes: ByteArray) {
    val name get() = "photo." + media.substringAfter('/')
}

internal class MotePhotos(private val context: Context) {
    /**
     * The cache file this instance put on the clipboard last time. Only that one
     * is retired on the next copy: another file in the directory may still be
     * read by a paste target or the system clipboard history.
     */
    private var lastClipboard: File? = null

    private fun file(id: String): File {
        require(id.matches(Regex("[0-9a-f]{64}")))
        return File(context.noBackupFilesDir, "mote-photo-$id")
    }

    fun stage(uri: Uri): String {
        require(uri.scheme == "content")
        val id = Requests.randomIdHex()
        val target = file(id)
        try {
            requireNotNull(context.contentResolver.openInputStream(uri)).use { input ->
                FileOutputStream(target).use { output ->
                    val buffer = ByteArray(8192)
                    var size = 0
                    while (true) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        size += count
                        require(size <= MAX_PHOTO)
                        output.write(buffer, 0, count)
                    }
                    output.fd.sync()
                }
            }
            load(id)
            return id
        } catch (error: Exception) {
            target.delete()
            throw error
        }
    }

    fun load(id: String): StagedPhoto {
        val bytes = file(id).readBytes()
        val info = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, info)
        require(info.outWidth > 0 && info.outHeight > 0)
        return StagedPhoto(id, requireNotNull(info.outMimeType), bytes)
    }

    fun remove(id: String) { file(id).delete() }

    /**
     * Put the original image on the clipboard as a content URI. Apps that paste read the
     * original bytes through the camera FileProvider instead of a re-encoded preview.
     */
    fun copyImage(bytes: ByteArray, media: String?): Boolean {
        val type = (media?.substringBefore(';') ?: sniffImageMedia(bytes))
            ?.lowercase() ?: return false
        val dir = File(context.cacheDir, "mote-clipboard").apply { mkdirs() }
        val file = File(dir, "image-" + Requests.randomIdHex() + "." + extensionOf(type))
        file.writeBytes(bytes)
        val uri = FileProvider.getUriForFile(context, context.packageName + ".camera", file)
        val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return false
        clipboard.setPrimaryClip(ClipData.newUri(context.contentResolver, "Mote", uri))
        // Retire only the previous copy this instance made; do not sweep the
        // directory, which can hold files a paste target still reads.
        val previous = lastClipboard
        lastClipboard = file
        if (previous != null && previous != file) previous.delete()
        return true
    }
}

private fun extensionOf(media: String): String = when (media) {
    "image/png" -> "png"
    "image/jpeg" -> "jpg"
    "image/gif" -> "gif"
    "image/webp" -> "webp"
    "image/heic", "image/heif" -> "heic"
    "image/avif" -> "avif"
    "image/bmp" -> "bmp"
    else -> "img"
}

private fun sniffImageMedia(bytes: ByteArray): String? {
    fun startsWith(vararg values: Int): Boolean =
        bytes.size >= values.size && values.indices.all { (bytes[it].toInt() and 0xff) == values[it] }

    fun ascii(offset: Int, length: Int): String =
        if (bytes.size >= offset + length) String(bytes, offset, length, Charsets.US_ASCII) else ""

    return when {
        startsWith(0x89, 0x50, 0x4e, 0x47) -> "image/png"
        startsWith(0xff, 0xd8, 0xff) -> "image/jpeg"
        startsWith(0x47, 0x49, 0x46, 0x38) -> "image/gif"
        ascii(0, 4) == "RIFF" && ascii(8, 4) == "WEBP" -> "image/webp"
        ascii(4, 4) == "ftyp" -> when (ascii(8, 4)) {
            "avif", "avis" -> "image/avif"
            "heic", "heix", "hevc", "hevx", "mif1", "msf1" -> "image/heic"
            else -> null
        }
        else -> null
    }
}

@Composable
internal fun PhotoMenu(open: Boolean, canLong: Boolean, onLong: () -> Unit, close: () -> Unit, mote: MoteViewModel = viewModel()) {
    val context = LocalContext.current
    val target = remember { File(context.cacheDir, "mote-camera/capture.jpg") }
    val cameraUri = remember { FileProvider.getUriForFile(context, context.packageName + ".camera", target) }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        if (ok) mote.setPhoto(cameraUri, cameraFile = target) else target.delete()
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) mote.setPhoto(uri)
    }
    BackHandler(open, close)
    // Anchored to the + so the menu floats over the composer instead of
    // reflowing the dock. The popup width follows the item labels.
    DropdownMenu(
        expanded = open,
        onDismissRequest = close,
        shape = MaterialTheme.shapes.large,
        containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 4.dp,
        shadowElevation = 4.dp,
    ) {
        DropdownMenuItem(text = { Text("写真を撮る") }, onClick = {
            close()
            target.parentFile?.mkdirs()
            target.delete()
            try { camera.launch(cameraUri) } catch (_: android.content.ActivityNotFoundException) { mote.cameraUnavailable() }
        })
        DropdownMenuItem(text = { Text("ライブラリから選ぶ") }, onClick = {
            close()
            picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
        })
        DropdownMenuItem(text = { Text("長文を書く") }, enabled = canLong, onClick = { close(); onLong() })
    }
}

@Composable
internal fun PhotoToggle(open: Boolean, enabled: Boolean, toggle: () -> Unit) {
    val angle by animateFloatAsState(if (open) 0f else -45f, label = "追加メニュー")
    IconButton(onClick = toggle, enabled = enabled) {
        MoteIcon(MoteGlyph.Close, if (open) "閉じる" else "追加", Modifier.size(24.dp).rotate(angle),
            MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
internal fun CapturePhoto(
    id: String,
    draft: Boolean,
    ready: Boolean,
    onClick: (() -> Unit)? = null,
    mote: MoteViewModel = viewModel(),
) {
    val bitmap by produceState<android.graphics.Bitmap?>(null, id, draft, ready) {
        value = withContext(Dispatchers.IO) {
            try {
                val bytes = if (draft) mote.photos.load(id).bytes else {
                    mote.readPhoto(id) ?: return@withContext null
                }
                val source = ImageDecoder.createSource(java.nio.ByteBuffer.wrap(bytes))
                ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                    val longest = maxOf(info.size.width, info.size.height)
                    decoder.setTargetSampleSize(((longest.toLong() + 639) / 640).toInt().coerceAtLeast(1))
                }
            } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
        }
    }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var copying by remember(id) { mutableStateOf(false) }
    val copyImage = {
        if (!copying) {
            copying = true
            scope.launch {
                val copied = withContext(Dispatchers.IO) {
                    try {
                        val staged = if (draft) mote.photos.load(id) else null
                        val bytes = staged?.bytes ?: mote.readPhoto(id) ?: return@withContext false
                        mote.photos.copyImage(bytes, staged?.media)
                    } catch (e: CancellationException) { throw e } catch (_: Exception) { false }
                }
                copying = false
                if (!copied) {
                    Toast.makeText(context, "画像をコピーできません", Toast.LENGTH_SHORT).show()
                } else if (Build.VERSION.SDK_INT < 33) {
                    Toast.makeText(context, "画像をコピーしました", Toast.LENGTH_SHORT).show()
                }
            }
        }
    }
    val image = bitmap
    if (image != null) Image(
        image.asImageBitmap(),
        "添付写真",
        Modifier.size(if (draft) 64.dp else 128.dp).combinedClickable(
            enabled = (draft || ready) && !copying,
            onClick = { onClick?.invoke() },
            onLongClickLabel = "画像をコピー",
            onLongClick = copyImage,
        ),
        contentScale = ContentScale.Fit,
    ) else Text("写真", style = MaterialTheme.typography.labelMedium)
}
