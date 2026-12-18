package org.harmion.mote

import android.content.Context
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.nio.charset.Charset
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal data class UrlMatch(val start: Int, val end: Int, val url: String)

internal data class OgMeta(val title: String?, val description: String?, val imageUrl: String?)

internal data class LinkPreview(
    val url: String,
    val title: String?,
    val description: String?,
    val imageFile: String?,
)

internal sealed interface LinkPreviewState {
    data class Ready(val preview: LinkPreview) : LinkPreviewState
    data object Unavailable : LinkPreviewState
}

private const val PreviewCacheVersion = 1
private const val PreviewCacheTtlMillis = 7L * 24 * 60 * 60 * 1000
private const val MaxHtmlBytes = 512 * 1024
private const val MaxImageBytes = 4 * 1024 * 1024
private const val MaxCachedPreviews = 128
private const val MaxRedirects = 5

private val UrlPattern = Regex(
    "(?i)https?://[^\\s\\p{Z}\\u200B-\\u200D\\uFEFF<>\"'`、。，．；：！？…（）「」『』【】《》〉]+",
)
private val MetaTagRegex = Regex("""(?is)<meta\b(?:[^>"']|"[^"]*"|'[^']*')*>""")
private val AttributeRegex =
    Regex("""(?is)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))""")
private val TitleRegex = Regex("""(?is)<title\b[^>]*>(.*?)</title>""")
private val ContentTypeCharsetRegex = Regex("""(?i)charset\s*=\s*["']?([a-zA-Z0-9._-]+)""")
private val WhitespaceRegex = Regex("""[\s\p{Z}]+""")
private val NumericEntityRegex = Regex("""&#([xX][0-9a-fA-F]+|[0-9]+);""")
private val NamedEntityRegex = Regex("""&([a-zA-Z]+);""")
private val NamedEntities = mapOf(
    "amp" to "&", "lt" to "<", "gt" to ">", "quot" to "\"", "apos" to "'",
    "nbsp" to " ", "ndash" to "–", "mdash" to "—", "hellip" to "…",
    "lsquo" to "‘", "rsquo" to "’", "ldquo" to "“", "rdquo" to "”",
    "laquo" to "«", "raquo" to "»", "middot" to "·", "bull" to "•",
    "copy" to "©", "reg" to "®", "trade" to "™", "times" to "×", "divide" to "÷",
    "deg" to "°", "euro" to "€", "pound" to "£", "yen" to "¥", "cent" to "¢",
)

private const val TrailingPunctuation = ".,;:!?、。，．；：！？…”’"
private const val TrailingBrackets = "」』】）》〉"
private val BracketPairs = mapOf(
    ')' to '(', ']' to '[', '}' to '{',
    '）' to '（', '］' to '［', '｝' to '｛',
    '】' to '【', '》' to '《', '〉' to '〈', '」' to '「', '』' to '『',
)

/** Every HTTP(S) URL in [text], with the punctuation that ends a sentence left out. */
internal fun findUrls(text: String): List<UrlMatch> {
    val result = ArrayList<UrlMatch>()
    for (match in UrlPattern.findAll(text)) {
        val start = match.range.first
        var end = match.range.last + 1
        while (end > start) {
            val char = text[end - 1]
            if (char in TrailingPunctuation || char in TrailingBrackets) {
                end--
                continue
            }
            val open = BracketPairs[char]
            if (open != null) {
                val segment = text.substring(start, end)
                if (segment.count { it == char } > segment.count { it == open }) {
                    end--
                    continue
                }
            }
            break
        }
        val url = text.substring(start, end)
        if (isHttpUrl(url)) result.add(UrlMatch(start, end, url))
    }
    return result
}

internal fun firstUrl(text: String): String? = findUrls(text).firstOrNull()?.url

internal fun isHttpUrl(value: String): Boolean {
    val lower = value.lowercase()
    val rest = when {
        lower.startsWith("https://") -> value.substring(8)
        lower.startsWith("http://") -> value.substring(7)
        else -> return false
    }
    val authority = rest.substringBefore('/').substringBefore('?').substringBefore('#')
    if (authority.isEmpty() || authority.any { it.isWhitespace() }) return false
    val hostPart = authority.substringAfterLast('@')
    val host = if (hostPart.startsWith("[")) {
        hostPart.takeIf { ']' in it }?.substringBefore(']')?.removePrefix("[") ?: ""
    } else {
        hostPart.substringBefore(':')
    }
    return host.isNotBlank()
}

private fun isHttpsUrl(value: String): Boolean = isHttpUrl(value) && value.lowercase().startsWith("https://")

internal fun hostOf(url: String): String? {
    val fromUri = try {
        URI(url).host
    } catch (_: Exception) {
        null
    }
    if (!fromUri.isNullOrBlank()) return fromUri
    val authority = url.substringAfter("://").substringBefore('/').substringBefore('?').substringBefore('#')
        .substringAfterLast('@')
    val host = if (authority.startsWith("[")) {
        authority.substringBefore(']').removePrefix("[")
    } else {
        authority.substringBefore(':')
    }
    return host.takeIf { it.isNotBlank() }
}

internal fun decodeHtmlEntities(value: String): String {
    if ('&' !in value) return value
    var result = NumericEntityRegex.replace(value) { match ->
        val body = match.groupValues[1]
        val codePoint = try {
            if (body.startsWith('x') || body.startsWith('X')) body.substring(1).toInt(16) else body.toInt()
        } catch (_: NumberFormatException) {
            return@replace match.value
        }
        if (codePoint <= 0 || codePoint > 0x10ffff) return@replace match.value
        String(Character.toChars(codePoint))
    }
    result = NamedEntityRegex.replace(result) { match ->
        NamedEntities[match.groupValues[1].lowercase()] ?: match.value
    }
    return result
}

private fun cleanText(value: String?, limit: Int): String? {
    val collapsed = value?.replace(WhitespaceRegex, " ")?.trim().orEmpty()
    if (collapsed.isEmpty()) return null
    return if (collapsed.length <= limit) collapsed else collapsed.take(limit - 1).trimEnd() + "…"
}

private fun resolveUrl(baseUrl: String, reference: String): String? {
    val value = reference.trim()
    if (value.isEmpty()) return null
    return try {
        URI(baseUrl).resolve(value).toString()
    } catch (_: Exception) {
        try {
            URL(URL(baseUrl), value).toString()
        } catch (_: Exception) {
            null
        }
    }
}

private fun resolveImageUrl(baseUrl: String, reference: String): String? {
    val image = reference.trim()
    if (image.isEmpty()) return null
    val resolved = if (isHttpUrl(image)) image else resolveUrl(baseUrl, image) ?: return null
    return resolved.takeIf(::isHttpsUrl)
}

/** Open Graph and Twitter card metadata from an HTML document, with `<title>` as fallback. */
internal fun extractOgMeta(html: String, baseUrl: String): OgMeta? {
    val meta = HashMap<String, String>()
    for (tag in MetaTagRegex.findAll(html)) {
        var key: String? = null
        var content: String? = null
        for (attribute in AttributeRegex.findAll(tag.value)) {
            val name = attribute.groupValues[1].lowercase()
            val value = decodeHtmlEntities(attribute.groups[2]?.value ?: attribute.groups[3]?.value ?: attribute.groups[4]?.value ?: "")
            when (name) {
                "property", "name" -> if (key == null) key = value.trim().lowercase()
                "content" -> if (content == null) content = value
            }
        }
        if (key != null && content != null && content.isNotBlank() && key !in meta) meta[key] = content
    }
    val title = meta["og:title"] ?: meta["twitter:title"] ?: TitleRegex.find(html)?.groupValues?.get(1)?.let(::decodeHtmlEntities)
    val description = meta["og:description"] ?: meta["twitter:description"] ?: meta["description"]
    val image = listOfNotNull(
        meta["og:image"],
        meta["og:image:secure_url"],
        meta["twitter:image"],
        meta["twitter:image:src"],
    ).firstNotNullOfOrNull { resolveImageUrl(baseUrl, it) }
    val cleanTitle = cleanText(title, 200)
    val cleanDescription = cleanText(description, 500)
    if (cleanTitle == null && cleanDescription == null && image == null) return null
    return OgMeta(cleanTitle, cleanDescription, image)
}

internal fun charsetFor(contentType: String?, bytes: ByteArray): Charset {
    bomCharset(bytes)?.let { return it }
    val header = contentType?.let { ContentTypeCharsetRegex.find(it)?.groupValues?.get(1) }
    val sniffed = if (header == null) sniffMetaCharset(bytes) else null
    val name = header ?: sniffed ?: return Charsets.UTF_8
    return try {
        Charset.forName(name)
    } catch (_: Exception) {
        Charsets.UTF_8
    }
}

private fun bomCharset(bytes: ByteArray): Charset? = when {
    bytes.size >= 3 && bytes[0] == 0xEF.toByte() && bytes[1] == 0xBB.toByte() && bytes[2] == 0xBF.toByte() ->
        Charsets.UTF_8
    bytes.size >= 2 && bytes[0] == 0xFF.toByte() && bytes[1] == 0xFE.toByte() -> Charsets.UTF_16LE
    bytes.size >= 2 && bytes[0] == 0xFE.toByte() && bytes[1] == 0xFF.toByte() -> Charsets.UTF_16BE
    else -> null
}

private fun sniffMetaCharset(bytes: ByteArray): String? {
    val head = String(bytes, 0, minOf(bytes.size, 2048), Charsets.ISO_8859_1)
    for (tag in MetaTagRegex.findAll(head)) {
        var charset: String? = null
        var httpEquiv: String? = null
        var content: String? = null
        for (attribute in AttributeRegex.findAll(tag.value)) {
            val name = attribute.groupValues[1].lowercase()
            val value = attribute.groups[2]?.value ?: attribute.groups[3]?.value ?: attribute.groups[4]?.value ?: ""
            when (name) {
                "charset" -> if (charset == null) charset = value.trim()
                "http-equiv" -> if (httpEquiv == null) httpEquiv = value.trim()
                "content" -> if (content == null) content = value
            }
        }
        if (!charset.isNullOrBlank()) return charset
        val isContentType = httpEquiv.equals("content-type", ignoreCase = true) ||
            (httpEquiv == null && content != null && content.trimStart().startsWith("text/html", ignoreCase = true))
        if (isContentType) {
            val fromContent = content?.let { ContentTypeCharsetRegex.find(it)?.groupValues?.get(1) }
            if (!fromContent.isNullOrBlank()) return fromContent
        }
    }
    return null
}

private fun readLimited(input: InputStream, maxBytes: Int): ByteArray {
    val output = ByteArrayOutputStream()
    val buffer = ByteArray(8192)
    var total = 0
    input.use { stream ->
        while (total < maxBytes) {
            val count = stream.read(buffer, 0, minOf(buffer.size, maxBytes - total))
            if (count < 0) break
            output.write(buffer, 0, count)
            total += count
        }
    }
    return output.toByteArray()
}

private fun openConnection(url: String, accept: String): HttpURLConnection? {
    var current = url
    repeat(MaxRedirects + 1) {
        if (!isHttpsUrl(current)) return null
        val connection = try {
            (URL(current).openConnection() as HttpURLConnection).apply {
                connectTimeout = TimeUnit.SECONDS.toMillis(5).toInt()
                readTimeout = TimeUnit.SECONDS.toMillis(6).toInt()
                instanceFollowRedirects = false
                requestMethod = "GET"
                setRequestProperty("Accept", accept)
                setRequestProperty("Accept-Encoding", "identity")
                setRequestProperty("User-Agent", "Mote/0.2 (Harmion link preview)")
            }
        } catch (_: Exception) {
            return null
        }
        val code = try {
            connection.responseCode
        } catch (_: Exception) {
            connection.disconnect()
            return null
        }
        if (code in 300..399) {
            val location = connection.getHeaderField("Location")
            connection.disconnect()
            current = resolveUrl(current, location ?: "") ?: return null
            return@repeat
        }
        return connection
    }
    return null
}

private fun fetchOgMeta(url: String): OgMeta? {
    val connection = openConnection(url, "text/html,application/xhtml+xml") ?: return null
    return try {
        if (connection.responseCode != HttpURLConnection.HTTP_OK) return null
        val contentType = connection.contentType
        if (contentType != null && !contentType.contains("html", ignoreCase = true)) return null
        val bytes = readLimited(connection.inputStream, MaxHtmlBytes)
        val html = String(bytes, charsetFor(contentType, bytes))
        val finalUrl = connection.url?.toString() ?: url
        extractOgMeta(html, finalUrl)
    } catch (_: Exception) {
        null
    } finally {
        connection.disconnect()
    }
}

private fun fetchImage(url: String): ByteArray? {
    val connection = openConnection(url, "image/*") ?: return null
    return try {
        if (connection.responseCode != HttpURLConnection.HTTP_OK) return null
        val contentType = connection.contentType
        if (contentType != null && !contentType.startsWith("image/", ignoreCase = true)) return null
        val bytes = readLimited(connection.inputStream, MaxImageBytes)
        if (bytes.isEmpty()) null else bytes
    } catch (_: Exception) {
        null
    } finally {
        connection.disconnect()
    }
}

private fun previewKey(url: String): String =
    MessageDigest.getInstance("SHA-256").digest(url.toByteArray(Charsets.UTF_8)).joinToString("") {
        (it.toInt() and 0xff).toString(16).padStart(2, '0')
    }

internal class LinkPreviewCache(context: Context) {
    private val directory = File(context.cacheDir, "mote-link-previews")
    private val lock = Any()

    fun preview(url: String): LinkPreview? {
        if (!isHttpsUrl(url)) return null
        load(url)?.let { return it }
        val meta = fetchOgMeta(url) ?: return null
        val imageBytes = meta.imageUrl?.let(::fetchImage)
        return synchronized(lock) {
            val key = previewKey(url)
            val imageFile = imageBytes?.let { writeImage(key, it) }
            if (meta.title == null && meta.description == null && imageFile == null) return null
            val preview = LinkPreview(url, meta.title, meta.description, imageFile?.absolutePath)
            store(url, preview)
            preview
        }
    }

    private fun load(url: String): LinkPreview? = synchronized(lock) {
        val key = previewKey(url)
        val metadata = File(directory, "$key.json")
        if (!metadata.isFile) return null
        return try {
            val json = JSONObject(metadata.readText())
            if (json.optInt("version") != PreviewCacheVersion) return null
            val fetchedAt = json.optLong("fetched_at")
            val age = System.currentTimeMillis() - fetchedAt
            if (fetchedAt <= 0 || age < 0 || age > PreviewCacheTtlMillis) return null
            val imageFile = File(directory, "$key.img").takeIf { json.optString("image").isNotBlank() && it.isFile }
            val title = json.optString("title").takeIf { it.isNotBlank() }
            val description = json.optString("description").takeIf { it.isNotBlank() }
            if (title == null && description == null && imageFile == null) return null
            LinkPreview(url, title, description, imageFile?.absolutePath)
        } catch (_: Exception) {
            null
        }
    }

    private fun store(url: String, preview: LinkPreview) {
        directory.mkdirs()
        val key = previewKey(url)
        val json = JSONObject()
            .put("version", PreviewCacheVersion)
            .put("url", preview.url)
            .put("fetched_at", System.currentTimeMillis())
            .put("title", preview.title ?: "")
            .put("description", preview.description ?: "")
            .put("image", preview.imageFile?.let { File(it).name } ?: "")
        val target = File(directory, "$key.json")
        val temporary = File(directory, "$key.json.tmp")
        temporary.writeText(json.toString())
        if (!temporary.renameTo(target)) {
            temporary.delete()
            target.writeText(json.toString())
        }
        prune()
    }

    private fun writeImage(key: String, bytes: ByteArray): File? {
        directory.mkdirs()
        val target = File(directory, "$key.img")
        val temporary = File(directory, "$key.img.tmp")
        return try {
            temporary.writeBytes(bytes)
            if (!temporary.renameTo(target)) {
                temporary.delete()
                target.writeBytes(bytes)
            }
            target
        } catch (_: Exception) {
            temporary.delete()
            null
        }
    }

    private fun prune() {
        val all = directory.listFiles() ?: return
        all.filter { it.name.endsWith(".tmp") }.forEach { it.delete() }
        val files = all.filter { it.name.endsWith(".json") }
        if (files.size <= MaxCachedPreviews) return
        files.sortedBy { it.lastModified() }.take(files.size - MaxCachedPreviews).forEach { metadata ->
            val key = metadata.name.removeSuffix(".json")
            metadata.delete()
            File(directory, "$key.img").delete()
        }
    }
}

internal class LinkPreviews(context: Context) {
    private val cache = LinkPreviewCache(context.applicationContext)
    private val requested = HashSet<String>()
    private val permits = Semaphore(4)
    private val _state = MutableStateFlow<Map<String, LinkPreviewState>>(emptyMap())
    val state: StateFlow<Map<String, LinkPreviewState>> = _state

    fun ensure(url: String, scope: CoroutineScope) {
        synchronized(requested) {
            if (url in requested || _state.value.containsKey(url)) return
            requested.add(url)
        }
        if (!isHttpsUrl(url)) {
            _state.update { it + (url to LinkPreviewState.Unavailable) }
            return
        }
        scope.launch {
            val preview = try {
                permits.withPermit {
                    withContext(Dispatchers.IO) {
                        try {
                            cache.preview(url)
                        } catch (error: CancellationException) {
                            throw error
                        } catch (_: Exception) {
                            null
                        }
                    }
                }
            } catch (error: CancellationException) {
                synchronized(requested) { requested.remove(url) }
                throw error
            }
            _state.update { it + (url to (preview?.let(LinkPreviewState::Ready) ?: LinkPreviewState.Unavailable)) }
        }
    }
}
