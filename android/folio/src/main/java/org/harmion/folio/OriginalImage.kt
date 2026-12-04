package org.harmion.folio

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.harmion.folio.core.svgPreview
import java.io.ByteArrayOutputStream

internal val LocalOriginals = staticCompositionLocalOf<FolioViewModel?> { null }
private const val MAX_BYTES = 10 * 1024 * 1024

internal data class PickedImage(val name: String, val media: String, val bytes: ByteArray)

internal suspend fun readPickedImage(context: Context, uri: Uri): PickedImage = withContext(Dispatchers.IO) {
    val resolver = context.contentResolver
    val media = requireNotNull(resolver.getType(uri))
    require(media in setOf("image/png", "image/jpeg", "image/webp", "image/gif", "image/svg+xml"))
    val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
        if (it.moveToFirst()) it.getString(0) else null
    } ?: "image"
    val bytes = requireNotNull(resolver.openInputStream(uri)).use { input ->
        val buffer = ByteArray(32768)
        val output = ByteArrayOutputStream()
        while (true) {
            val count = input.read(buffer)
            if (count < 0) break
            require(output.size() + count <= MAX_BYTES) { "size_limit" }
            output.write(buffer, 0, count)
        }
        output.toByteArray()
    }
    PickedImage(name, media, bytes)
}

private fun bitmapPreview(bytes: ByteArray, media: String): Bitmap? {
    val data = if (media == "image/svg+xml") svgPreview(bytes) ?: return null else bytes
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val options = BitmapFactory.Options()
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 1600) sample *= 2
    options.inSampleSize = sample
    return BitmapFactory.decodeByteArray(data, 0, data.size, options)
}

@Composable
internal fun PendingImage(pageId: String, imageId: String, onRemove: (() -> Unit)?, fallback: @Composable () -> Unit) {
    val model = LocalOriginals.current
    val preview by produceState<Pair<String, Bitmap>?> (null, model, pageId, imageId) {
        val image = model?.pendingOriginal(pageId, imageId) ?: return@produceState
        val bitmap = withContext(Dispatchers.Default) { bitmapPreview(image.bytes, image.media) }
        value = bitmap?.let { image.name to it }
    }
    val pending = preview
    if (pending == null) fallback() else {
        CapFrame(title = pending.first, kind = stringResource(R.string.original_image), onRemove = onRemove) {
            Image(pending.second.asImageBitmap(), pending.first, Modifier.fillMaxWidth().heightIn(max = 480.dp))
        }
    }
}

@Composable
internal fun OriginalImage(page: Page, onRemove: (() -> Unit)?) {
    val model = LocalOriginals.current ?: return
    val meta = page.attributes.filter { it.namespace == "attachment" }.associate { it.key to it.value }
    val name = meta["name"].orEmpty()
    var retry by remember { mutableIntStateOf(0) }
    val result by produceState<Result<Bitmap>?>(null, page.id, meta["hash"], retry, model) {
        value = null
        var delayMs = 2000L
        while (true) {
            try {
                val bytes = model.readOriginal(page.id, meta["size"]?.toIntOrNull() ?: -1, meta["hash"].orEmpty())
                value = Result.success(withContext(Dispatchers.Default) {
                    requireNotNull(bitmapPreview(bytes, meta["media_type"].orEmpty()))
                })
                break
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                value = Result.failure(e)
                if ((e as? org.harmion.sdk.HarmionException)?.code !in setOf("http_404", "transport", "node_unavailable", "timeout")) break
                kotlinx.coroutines.delay(delayMs)
                delayMs = (delayMs * 2).coerceAtMost(60_000L)
            }
        }
    }
    CapFrame(title = name, kind = stringResource(R.string.original_image), onRemove = onRemove) {
        val bitmap = result?.getOrNull()
        if (bitmap != null) {
            Image(bitmap.asImageBitmap(), name, Modifier.fillMaxWidth().heightIn(max = 480.dp))
        } else if (result?.isFailure == true) {
            TextButton(onClick = { retry++ }) { Text(stringResource(R.string.original_retry)) }
        }
    }
}

@Composable
internal fun rememberImagePicker(pageId: String, cursor: () -> Int, insert: (String, Int) -> Unit): (() -> Unit)? {
    val model = LocalOriginals.current ?: return null
    val scope = rememberCoroutineScope()
    val context = androidx.compose.ui.platform.LocalContext.current
    var page by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<String?>(null) }
    var offset by androidx.compose.runtime.saveable.rememberSaveable { mutableIntStateOf(0) }
    val launcher = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null && page == pageId) scope.launch {
            try {
                val image = readPickedImage(context, uri)
                insert(model.stageOriginal(pageId, image), offset)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                val message = if (e.message == "size_limit") R.string.original_large else R.string.original_failed
                android.widget.Toast.makeText(context, message, android.widget.Toast.LENGTH_LONG).show()
            }
        }
    }
    return {
        page = pageId
        offset = cursor()
        launcher.launch(arrayOf("image/png", "image/jpeg", "image/webp", "image/gif", "image/svg+xml"))
    }
}

@Composable
internal fun ImageMenuItem(enabled: Boolean, pick: () -> Unit) {
    androidx.compose.material3.DropdownMenuItem(
        text = { Text(stringResource(R.string.original_insert)) }, enabled = enabled, onClick = pick,
    )
}
