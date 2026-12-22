@file:OptIn(androidx.compose.ui.text.ExperimentalTextApi::class)

package dev.collie.pack.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.collie.pack.R

private fun family(resource: Int) = FontFamily(
    listOf(400, 500, 600, 700).map { weight ->
        Font(resource, FontWeight(weight), variationSettings = FontVariation.Settings(FontVariation.weight(weight)))
    },
)

private val Sora = family(R.font.sora)
private val Manrope = family(R.font.manrope)

private fun TextStyle.heading() = copy(fontFamily = Sora, fontWeight = FontWeight.Medium)
private fun TextStyle.body(weight: FontWeight? = fontWeight) = copy(fontFamily = Manrope, fontWeight = weight)

private val PackTypography = Typography().run {
    Typography(
        displaySmall = displaySmall.heading(),
        headlineMedium = headlineMedium.heading(),
        headlineSmall = headlineSmall.heading(),
        titleLarge = titleLarge.heading(),
        titleMedium = titleMedium.heading(),
        titleSmall = titleSmall.body(FontWeight.SemiBold),
        bodyLarge = bodyLarge.body(),
        bodyMedium = bodyMedium.body(),
        bodySmall = bodySmall.body(),
        labelLarge = labelLarge.body(FontWeight.SemiBold),
        labelMedium = labelMedium.body(FontWeight.SemiBold),
        labelSmall = labelSmall.body(),
    )
}

private val PackShapes = Shapes(medium = RoundedCornerShape(16.dp), large = RoundedCornerShape(20.dp))

private fun PackPalette.scheme(dark: Boolean) = (if (dark) darkColorScheme() else lightColorScheme()).copy(
    primary = action,
    onPrimary = if (dark) bark else Color.White,
    primaryContainer = gold,
    onPrimaryContainer = bark,
    secondary = ok,
    onSecondary = if (dark) bark else mist,
    secondaryContainer = if (dark) forest else lichen,
    onSecondaryContainer = if (dark) mist else bark,
    tertiary = ok,
    onTertiary = if (dark) bark else mist,
    tertiaryContainer = soft,
    onTertiaryContainer = ink,
    background = paper,
    onBackground = ink,
    surface = paper,
    onSurface = ink,
    surfaceVariant = soft,
    onSurfaceVariant = muted,
    surfaceTint = Color.Transparent,
    surfaceContainerLowest = card,
    surfaceContainerLow = card,
    surfaceContainer = soft,
    surfaceContainerHigh = card,
    surfaceContainerHighest = soft,
    outline = if (dark) rule else muted,
    outlineVariant = rule,
    error = bad,
    onError = if (dark) bark else Color.White,
    errorContainer = soft,
    onErrorContainer = bad,
    inverseSurface = ink,
    inverseOnSurface = paper,
    inversePrimary = gold,
)

@Composable
fun ColliePackTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    MaterialTheme(
        colorScheme = if (darkTheme) DarkPalette.scheme(true) else LightPalette.scheme(false),
        typography = PackTypography,
        shapes = PackShapes,
        content = content,
    )
}
