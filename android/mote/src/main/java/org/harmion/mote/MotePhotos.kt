package org.harmion.mote

import android.content.Context
import android.graphics.ImageDecoder
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.Image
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
import kotlinx.coroutines.withContext
import org.harmion.sdk.Requests
import java.io.File
import java.io.FileOutputStream

internal const val MAX_PHOTO = 10 * 1024 * 1024
internal class StagedPhoto(val id: String, val media: String, val bytes: ByteArray) {
    val name get() = "photo." + media.substringAfter('/')
}

internal class MotePhotos(private val context: Context) {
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
internal fun CapturePhoto(id: String, draft: Boolean, ready: Boolean, mote: MoteViewModel = viewModel()) {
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
    val image = bitmap
    if (image != null) Image(image.asImageBitmap(), "添付写真", Modifier.size(if (draft) 64.dp else 128.dp), contentScale = ContentScale.Fit)
    else Text("写真", style = MaterialTheme.typography.labelMedium)
}
