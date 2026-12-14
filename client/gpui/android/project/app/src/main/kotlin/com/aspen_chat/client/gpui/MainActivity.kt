package com.aspen_chat.client.gpui

import androidx.core.view.WindowCompat
import dev.hdvt.gpui.GpuiActivity

/** The app's one activity: GPUI's window, drawn by `libaspen_android.so`. */
class MainActivity : GpuiActivity() {
    /**
     * Draws the status and navigation bars' icons dark over a light scheme and light over a dark
     * one, since the app draws beneath the bars (`GpuiActivity` lays it out edge to edge) in the
     * scheme the reader chose, which need not be the system's. Called from `aspen_android` on its
     * own thread.
     */
    @Suppress("unused")
    fun setLightSystemBars(light: Boolean) {
        runOnUiThread {
            WindowCompat.getInsetsController(window, window.decorView).apply {
                isAppearanceLightStatusBars = light
                isAppearanceLightNavigationBars = light
            }
        }
    }
}
