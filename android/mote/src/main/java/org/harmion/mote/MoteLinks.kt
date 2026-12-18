package org.harmion.mote

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Body text with every HTTP(S) URL underlined, tappable and in the accent color. */
@Composable
internal fun LinkifiedText(
    text: String,
    style: TextStyle,
    modifier: Modifier = Modifier,
    color: Color = Color.Unspecified,
    maxLines: Int = Int.MAX_VALUE,
    overflow: TextOverflow = TextOverflow.Clip,
    highlightRanges: List<IntRange> = emptyList(),
    highlightStyle: SpanStyle? = null,
    onTextLayout: (TextLayoutResult) -> Unit = {},
) {
    val colors = MaterialTheme.colorScheme
    val linkStyle = remember(colors.primary) {
        SpanStyle(color = colors.primary, textDecoration = TextDecoration.Underline)
    }
    val annotated = remember(text, highlightRanges, highlightStyle, linkStyle) {
        buildAnnotatedString {
            append(text)
            if (highlightStyle != null) {
                for (range in highlightRanges) {
                    if (range.first >= 0 && range.last < text.length && range.first <= range.last) {
                        addStyle(highlightStyle, range.first, range.last + 1)
                    }
                }
            }
            for (match in findUrls(text)) {
                addStyle(linkStyle, match.start, match.end)
                addLink(
                    LinkAnnotation.Url(match.url, TextLinkStyles(style = linkStyle)),
                    match.start,
                    match.end,
                )
            }
        }
    }
    Text(
        text = annotated,
        modifier = modifier,
        color = color,
        style = style,
        maxLines = maxLines,
        overflow = overflow,
        onTextLayout = onTextLayout,
    )
}

/** Asks for the preview of [url] once and returns it if the fetch already succeeded. */
@Composable
internal fun rememberLinkPreview(
    url: String?,
    previews: Map<String, LinkPreviewState>,
    onRequest: (String) -> Unit,
): LinkPreview? {
    LaunchedEffect(url) {
        if (url != null) onRequest(url)
    }
    val state = url?.let(previews::get)
    return (state as? LinkPreviewState.Ready)?.preview
}

@Composable
internal fun LinkPreviewCard(
    preview: LinkPreview,
    modifier: Modifier = Modifier,
    large: Boolean = false,
    titleLines: Int = if (large) 3 else 1,
    descriptionLines: Int = if (large) 4 else 1,
    showHost: Boolean = false,
    trailing: (@Composable () -> Unit)? = null,
) {
    val colors = MaterialTheme.colorScheme
    val uriHandler = LocalUriHandler.current
    val title = preview.title?.takeIf { it.isNotBlank() } ?: hostOf(preview.url) ?: preview.url
    val open: () -> Unit = { runCatching { uriHandler.openUri(preview.url) } }
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(if (large) 16.dp else 12.dp),
        color = colors.surfaceContainer,
        border = BorderStroke(1.dp, colors.outlineVariant),
    ) {
        val content: @Composable () -> Unit = {
            if (large) {
                Column(Modifier.fillMaxWidth().clickable(onClick = open)) {
                    PreviewImage(
                        preview.imageFile,
                        Modifier.fillMaxWidth().height(180.dp),
                        ContentScale.Crop,
                    )
                    Column(
                        Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            title,
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.onSurface,
                            maxLines = titleLines,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (!preview.description.isNullOrBlank()) {
                            Text(
                                preview.description,
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.onSurfaceVariant,
                                maxLines = descriptionLines,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (showHost) {
                            Text(
                                hostOf(preview.url) ?: preview.url,
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            } else {
                Row(
                    Modifier.fillMaxWidth().clickable(onClick = open).padding(8.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    PreviewImage(preview.imageFile, Modifier.size(56.dp), ContentScale.Crop)
                    Column(
                        Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            title,
                            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.onSurface,
                            maxLines = titleLines,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (!preview.description.isNullOrBlank()) {
                            Text(
                                preview.description,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.onSurfaceVariant,
                                maxLines = descriptionLines,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (showHost) {
                            Text(
                                hostOf(preview.url) ?: preview.url,
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
        if (trailing == null) {
            Box { content() }
        } else {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { content() }
                trailing()
            }
        }
    }
}

@Composable
private fun PreviewImage(path: String?, modifier: Modifier, contentScale: ContentScale) {
    val bitmap by produceState<Bitmap?>(null, path) {
        value = withContext(Dispatchers.IO) { decodePreviewImage(path) }
    }
    val image = bitmap
    if (image != null) {
        Image(
            image.asImageBitmap(),
            contentDescription = null,
            modifier = modifier.clip(RoundedCornerShape(8.dp)),
            contentScale = contentScale,
        )
    }
}

private fun decodePreviewImage(path: String?): Bitmap? {
    if (path == null) return null
    val file = File(path)
    if (!file.isFile) return null
    return try {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        var sample = 1
        while (bounds.outWidth / sample > 512 || bounds.outHeight / sample > 512) sample *= 2
        BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })
    } catch (_: Exception) {
        null
    }
}
