package dev.collie.pack.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val LightColors = lightColorScheme(
    primary = Color(0xFF174A74),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFD2E4F8),
    onPrimaryContainer = Color(0xFF061E35),
    secondary = Color(0xFF2D6A4F),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFD6F0E3),
    onSecondaryContainer = Color(0xFF0A291C),
    tertiary = Color(0xFF7A5900),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFFFE09B),
    onTertiaryContainer = Color(0xFF271900),
    background = Color(0xFFF6F8FA),
    onBackground = Color(0xFF161B22),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF161B22),
    surfaceVariant = Color(0xFFE7ECF2),
    onSurfaceVariant = Color(0xFF424B57),
    error = Color(0xFFB3261E),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFF9DEDC),
    onErrorContainer = Color(0xFF410E0B),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFF8CC5F8),
    onPrimary = Color(0xFF072D4F),
    primaryContainer = Color(0xFF103F68),
    onPrimaryContainer = Color(0xFFD2E4F8),
    secondary = Color(0xFF8ED5B3),
    onSecondary = Color(0xFF0C3825),
    secondaryContainer = Color(0xFF1E513B),
    onSecondaryContainer = Color(0xFFD6F0E3),
    tertiary = Color(0xFFF3C35F),
    onTertiary = Color(0xFF412D00),
    tertiaryContainer = Color(0xFF5D4200),
    onTertiaryContainer = Color(0xFFFFE09B),
    background = Color(0xFF0F1419),
    onBackground = Color(0xFFE6EDF3),
    surface = Color(0xFF161C22),
    onSurface = Color(0xFFE6EDF3),
    surfaceVariant = Color(0xFF232C36),
    onSurfaceVariant = Color(0xFFB4C0CC),
    error = Color(0xFFF2B8B5),
    onError = Color(0xFF601410),
    errorContainer = Color(0xFF8C1D18),
    onErrorContainer = Color(0xFFF9DEDC),
)

@Composable
fun ColliePackTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    MaterialTheme(
        colorScheme = if (darkTheme) DarkColors else LightColors,
        content = content,
    )
}
