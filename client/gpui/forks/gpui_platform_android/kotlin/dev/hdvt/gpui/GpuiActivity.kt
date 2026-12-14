package dev.hdvt.gpui

import android.graphics.Color
import android.os.Build
import android.view.WindowManager
import androidx.core.view.WindowCompat
import com.google.androidgamesdk.GameActivity

/**
 * The activity a gpui_android app extends. It lays the window out edge to edge, so the native
 * surface covers the whole screen and the system bars, the display cutout and the keyboard are
 * reported as insets (`Window::insets()` in GPUI) that the app keeps its content out of.
 * Without this the surface would already exclude the bars and the insets would count twice.
 *
 * Add `crates/gpui_platform_android/kotlin` to the app module's Kotlin sources.
 */
@Suppress("DEPRECATION") // bar colors have no replacement before API 35
open class GpuiActivity : GameActivity() {
    override fun onSetUpWindow() {
        super.onSetUpWindow()
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.statusBarColor = Color.TRANSPARENT
        window.navigationBarColor = Color.TRANSPARENT
        if (Build.VERSION.SDK_INT >= 29) {
            // Keep the bars transparent in gesture and three-button navigation alike.
            window.isNavigationBarContrastEnforced = false
        }
        if (Build.VERSION.SDK_INT >= 28) {
            // Draw into the cutout in landscape too; the cutout inset says where it is.
            window.attributes.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
    }
}
