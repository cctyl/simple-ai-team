package com.aiteam.mobile.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * 飞书风格的色彩与字体令牌。
 *
 * 只用一个品牌色（#3370FF）+ 中性灰层级，靠留白、边框和字号拉开层次；
 * 状态色只用在真正需要被看见的地方（进行中 / 警告 / 失败 / 交付）。
 */
@Immutable
data class AppColors(
    val bg: Color,
    val surface: Color,
    val surfaceAlt: Color,
    val surfaceSunken: Color,
    val primary: Color,
    val primaryPressed: Color,
    val onPrimary: Color,
    val softBlue: Color,
    val text: Color,
    val textSecondary: Color,
    val textTertiary: Color,
    val border: Color,
    val divider: Color,
    val green: Color,
    val orange: Color,
    val red: Color,
    val bubbleUser: Color,
    val bubblePm: Color,
    val bubbleOther: Color,
    val avatarBlue: Color,
    val avatarGreen: Color,
    val avatarOrange: Color,
    val avatarGrey: Color,
    val codeBg: Color,
    val scrim: Color,
)

val LightColors = AppColors(
    bg = Color(0xFFF2F3F5),
    surface = Color(0xFFFFFFFF),
    surfaceAlt = Color(0xFFF7F8FA),
    surfaceSunken = Color(0xFFEFF0F2),
    primary = Color(0xFF3370FF),
    primaryPressed = Color(0xFF2B5FD9),
    onPrimary = Color(0xFFFFFFFF),
    softBlue = Color(0xFFE8F0FF),
    text = Color(0xFF1F2329),
    textSecondary = Color(0xFF646A73),
    textTertiary = Color(0xFF8F959E),
    border = Color(0xFFE5E6EB),
    divider = Color(0xFFEFF0F1),
    green = Color(0xFF2EA121),
    orange = Color(0xFFDE7802),
    red = Color(0xFFF54A45),
    bubbleUser = Color(0xFF3370FF),
    bubblePm = Color(0xFFFFFFFF),
    bubbleOther = Color(0xFFF7F8FA),
    avatarBlue = Color(0xFF3370FF),
    avatarGreen = Color(0xFF2EA121),
    avatarOrange = Color(0xFFDE7802),
    avatarGrey = Color(0xFF646A73),
    codeBg = Color(0xFFF2F3F5),
    scrim = Color(0x66000000),
)

val DarkColors = AppColors(
    bg = Color(0xFF17181A),
    surface = Color(0xFF1F2022),
    surfaceAlt = Color(0xFF242629),
    surfaceSunken = Color(0xFF2A2C30),
    primary = Color(0xFF4C84FF),
    primaryPressed = Color(0xFF6B9AFF),
    onPrimary = Color(0xFFFFFFFF),
    softBlue = Color(0xFF1E2A44),
    text = Color(0xFFE8EAED),
    textSecondary = Color(0xFFA5A9B0),
    textTertiary = Color(0xFF7C828A),
    border = Color(0xFF2E3033),
    divider = Color(0xFF26282B),
    green = Color(0xFF3DDC84),
    orange = Color(0xFFFFB020),
    red = Color(0xFFFF6B66),
    bubbleUser = Color(0xFF2F6BFF),
    bubblePm = Color(0xFF242629),
    bubbleOther = Color(0xFF2A2C30),
    avatarBlue = Color(0xFF4C84FF),
    avatarGreen = Color(0xFF3DDC84),
    avatarOrange = Color(0xFFFFB020),
    avatarGrey = Color(0xFFA5A9B0),
    codeBg = Color(0xFF17181A),
    scrim = Color(0x99000000),
)

val LocalAppColors = staticCompositionLocalOf { LightColors }

val AppTypography = Typography(
    displaySmall = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Bold,
        fontSize = 26.sp,
        letterSpacing = (-0.4).sp,
    ),
    titleLarge = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.SemiBold,
        fontSize = 20.sp,
        letterSpacing = (-0.2).sp,
    ),
    titleMedium = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.SemiBold,
        fontSize = 16.sp,
    ),
    titleSmall = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Medium,
        fontSize = 14.sp,
    ),
    bodyLarge = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Normal,
        fontSize = 15.sp,
        lineHeight = 22.sp,
    ),
    bodyMedium = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Normal,
        fontSize = 13.5.sp,
        lineHeight = 20.sp,
    ),
    bodySmall = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Normal,
        fontSize = 12.sp,
        lineHeight = 17.sp,
    ),
    labelLarge = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Medium,
        fontSize = 13.sp,
    ),
    labelMedium = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Medium,
        fontSize = 11.5.sp,
    ),
    labelSmall = TextStyle(
        fontFamily = FontFamily.Default,
        fontWeight = FontWeight.Medium,
        fontSize = 10.5.sp,
    ),
)

private val AppShapes = Shapes(
    extraSmall = androidx.compose.foundation.shape.RoundedCornerShape(8.dp),
    small = androidx.compose.foundation.shape.RoundedCornerShape(10.dp),
    medium = androidx.compose.foundation.shape.RoundedCornerShape(14.dp),
    large = androidx.compose.foundation.shape.RoundedCornerShape(20.dp),
    extraLarge = androidx.compose.foundation.shape.RoundedCornerShape(26.dp),
)

@Composable
fun AiTeamTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val colors = if (darkTheme) DarkColors else LightColors
    val scheme = if (darkTheme) {
        darkColorScheme(
            primary = colors.primary,
            onPrimary = colors.onPrimary,
            primaryContainer = colors.softBlue,
            onPrimaryContainer = colors.text,
            secondary = colors.textSecondary,
            background = colors.bg,
            onBackground = colors.text,
            surface = colors.surface,
            onSurface = colors.text,
            surfaceVariant = colors.surfaceAlt,
            onSurfaceVariant = colors.textSecondary,
            outline = colors.border,
            outlineVariant = colors.divider,
            error = colors.red,
        )
    } else {
        lightColorScheme(
            primary = colors.primary,
            onPrimary = colors.onPrimary,
            primaryContainer = colors.softBlue,
            onPrimaryContainer = colors.text,
            secondary = colors.textSecondary,
            background = colors.bg,
            onBackground = colors.text,
            surface = colors.surface,
            onSurface = colors.text,
            surfaceVariant = colors.surfaceAlt,
            onSurfaceVariant = colors.textSecondary,
            outline = colors.border,
            outlineVariant = colors.divider,
            error = colors.red,
        )
    }
    CompositionLocalProvider(LocalAppColors provides colors) {
        MaterialTheme(
            colorScheme = scheme,
            typography = AppTypography,
            shapes = AppShapes,
            content = content,
        )
    }
}

object AiTeamTheme {
    val colors: AppColors
        @Composable get() = LocalAppColors.current
}
