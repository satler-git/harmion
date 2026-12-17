package org.harmion.folio

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

/** Folio's palette. Dark only: the reading surface is the product. */
object FolioColors {
    val Surface = Color(0xFF101014)
    val Surface1 = Color(0xFF1A1A20)
    val Surface2 = Color(0xFF232330)
    val Surface3 = Color(0xFF2C2C3A)
    val OnSurface = Color(0xFFE8E6EC)
    val OnSurfaceVariant = Color(0xFFB9B5C6)
    val Primary = Color(0xFFD3BBFF)
    val OnPrimary = Color(0xFF2E1A57)
    val PrimaryContainer = Color(0xFF4C3B78)
    val OnPrimaryContainer = Color(0xFFE9DDFF)
    val Outline = Color(0xFF8E8A9B)
    /** Unresolved title links in the link panel: muted gray, with the row title used as its label. */
    val MissingLink = Color(0xFF6A6577)

    /**
     * Unresolved title links in body text. Close to [BodyText] so the contrast
     * against the surrounding prose stays low; the dashed underline marks them.
     */
    val MissingLinkBody = Color(0xFF9D9BA4)
    val OutlineVariant = Color(0xFF3A3746)
    val Hairline = Color(0x14FFFFFF)
    val BodyText = Color(0xFFDAD7E2)
    val CodeText = Color(0xFFCFCBDA)
    val CodeKeyword = Color(0xFFC7A6FF)
    val CodeString = Color(0xFFA8D8A0)
    val CodeComment = Color(0xFF7F7A8E)
    val CodeNumber = Color(0xFFE5B567)
    val CodeType = Color(0xFF7DCFFF)
    val CodeFunction = Color(0xFF82AAFF)
    val CodeKey = Color(0xFF7DCFFF)
}

private val scheme = darkColorScheme(
    primary = FolioColors.Primary,
    onPrimary = FolioColors.OnPrimary,
    primaryContainer = FolioColors.PrimaryContainer,
    onPrimaryContainer = FolioColors.OnPrimaryContainer,
    background = FolioColors.Surface,
    onBackground = FolioColors.OnSurface,
    surface = FolioColors.Surface,
    onSurface = FolioColors.OnSurface,
    surfaceVariant = FolioColors.Surface2,
    onSurfaceVariant = FolioColors.OnSurfaceVariant,
    outline = FolioColors.Outline,
    outlineVariant = FolioColors.OutlineVariant,
)

private val typography = Typography(
    headlineLarge = TextStyle(fontSize = 30.sp, lineHeight = 38.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.3).sp),
    titleLarge = TextStyle(fontSize = 24.sp, lineHeight = 32.sp, fontWeight = FontWeight.Bold),
    titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 15.sp, lineHeight = 28.sp),
    bodyMedium = TextStyle(fontSize = 13.sp, lineHeight = 21.sp),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp),
    labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 14.sp),
)

@Composable
fun FolioTheme(content: @Composable () -> Unit) {
    @Suppress("UNUSED_VARIABLE")
    val dark = isSystemInDarkTheme()
    MaterialTheme(colorScheme = scheme, typography = typography, content = content)
}
