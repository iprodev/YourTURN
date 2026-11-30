package dev.iprodev.yourturn.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import dev.iprodev.yourturn.R

/** Same semantic colors as the desktop app. */
@Immutable
data class Palette(
    val dark: Boolean,
    val bg: Color,
    val surface: Color,
    val surfaceAlt: Color,
    val border: Color,
    val text: Color,
    val muted: Color,
    val accent: Color,
    val accentSoft: Color,
    val onAccent: Color,
    val success: Color,
    val warning: Color,
    val danger: Color,
)

val Brand = Color(0xFF276BFC)

val LightPalette = Palette(
    dark = false,
    bg = Color(0xFFF4F6FB),
    surface = Color.White,
    surfaceAlt = Color(0xFFEEF2F8),
    border = Color(0xFFE1E6EF),
    text = Color(0xFF0F172A),
    muted = Color(0xFF647085),
    accent = Brand,
    accentSoft = Color(0xFFE8F0FF),
    onAccent = Color.White,
    success = Color(0xFF16A34A),
    warning = Color(0xFFD97706),
    danger = Color(0xFFDC2626),
)

val DarkPalette = Palette(
    dark = true,
    bg = Color(0xFF0B101C),
    surface = Color(0xFF131A2A),
    surfaceAlt = Color(0xFF1B2438),
    border = Color(0xFF242F47),
    text = Color(0xFFE6EBF5),
    muted = Color(0xFF8996AF),
    accent = Color(0xFF407CFF),
    accentSoft = Color(0xFF192A52),
    onAccent = Color.White,
    success = Color(0xFF22C55E),
    warning = Color(0xFFF59E0B),
    danger = Color(0xFFEF4444),
)

val LocalPalette = staticCompositionLocalOf { LightPalette }

val Inter = FontFamily(
    Font(R.font.inter_regular, FontWeight.Normal),
    Font(R.font.inter_semibold, FontWeight.SemiBold),
)

private fun Typography.withFont(family: FontFamily): Typography {
    fun TextStyle.f() = copy(fontFamily = family)
    return copy(
        displayLarge = displayLarge.f(), displayMedium = displayMedium.f(), displaySmall = displaySmall.f(),
        headlineLarge = headlineLarge.f(), headlineMedium = headlineMedium.f(), headlineSmall = headlineSmall.f(),
        titleLarge = titleLarge.f(), titleMedium = titleMedium.f(), titleSmall = titleSmall.f(),
        bodyLarge = bodyLarge.f(), bodyMedium = bodyMedium.f(), bodySmall = bodySmall.f(),
        labelLarge = labelLarge.f(), labelMedium = labelMedium.f(), labelSmall = labelSmall.f(),
    )
}

@Composable
fun YourTurnTheme(content: @Composable () -> Unit) {
    val p = if (isSystemInDarkTheme()) DarkPalette else LightPalette
    val scheme = if (p.dark) {
        darkColorScheme(
            primary = p.accent, onPrimary = p.onAccent, background = p.bg, surface = p.surface,
            onSurface = p.text, onBackground = p.text, surfaceVariant = p.surfaceAlt, outline = p.border,
            error = p.danger,
        )
    } else {
        lightColorScheme(
            primary = p.accent, onPrimary = p.onAccent, background = p.bg, surface = p.surface,
            onSurface = p.text, onBackground = p.text, surfaceVariant = p.surfaceAlt, outline = p.border,
            error = p.danger,
        )
    }
    CompositionLocalProvider(LocalPalette provides p) {
        MaterialTheme(colorScheme = scheme, typography = Typography().withFont(Inter), content = content)
    }
}
