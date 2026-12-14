package com.aiteam.mobile

import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import com.aiteam.mobile.ui.ChatScreen
import com.aiteam.mobile.ui.ConnectionSheet
import com.aiteam.mobile.ui.SessionsScreen
import com.aiteam.mobile.ui.theme.AiTeamTheme
import kotlinx.coroutines.delay

@Composable
fun AppRoot(vm: AppViewModel) {
    val colors = AiTeamTheme.colors
    var showConnection by remember { mutableStateOf(false) }

    // 深色模式下状态栏/导航栏图标要转白；系统切换夜间模式不一定重建 Activity，靠 SideEffect 跟随主题。
    val darkTheme = isSystemInDarkTheme()
    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            WindowCompat.getInsetsController(window, view).apply {
                isAppearanceLightStatusBars = !darkTheme
                isAppearanceLightNavigationBars = !darkTheme
            }
        }
    }

    val notice = vm.notice
    LaunchedEffect(notice) {
        if (notice == null) return@LaunchedEffect
        delay(2800)
        if (vm.notice == notice) vm.clearNotice()
    }

    BackHandler(enabled = vm.selectedTaskId != null) {
        vm.closeTask()
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.bg)
            .windowInsetsPadding(WindowInsets.systemBars),
    ) {
        if (vm.selectedTaskId != null) {
            ChatScreen(
                vm = vm,
                onBack = { vm.closeTask() },
            )
        } else {
            SessionsScreen(
                vm = vm,
                onOpenConnection = { showConnection = true },
            )
        }

        AnimatedVisibility(
            visible = notice != null,
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .padding(start = 20.dp, end = 20.dp, bottom = 88.dp),
            enter = fadeIn() + slideInVertically { it / 2 },
            exit = fadeOut() + slideOutVertically { it / 2 },
        ) {
            Surface(
                color = Color(0xFF1F2329),
                shape = RoundedCornerShape(12.dp),
                shadowElevation = 6.dp,
            ) {
                Text(
                    text = notice.orEmpty(),
                    color = Color.White,
                    fontSize = 12.5.sp,
                    fontWeight = FontWeight.Medium,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                )
            }
        }
    }

    if (showConnection) {
        ConnectionSheet(vm = vm) { showConnection = false }
    }
}
