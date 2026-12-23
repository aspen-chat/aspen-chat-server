package dev.hdvt.gpui

import android.graphics.Color
import android.hardware.input.InputManager
import android.os.Build
import android.os.Bundle
import android.view.InputDevice
import android.view.WindowManager
import androidx.activity.BackEventCompat
import androidx.activity.OnBackPressedCallback
import androidx.core.view.WindowCompat
import com.google.androidgamesdk.GameActivity

/**
 * The activity a gpui_android app extends. It lays the window out edge to edge, so the native
 * surface covers the whole screen and the system bars, the display cutout and the keyboard are
 * reported as insets (`Window::insets()` in GPUI) that the app keeps its content out of.
 * Without this the surface would already exclude the bars and the insets would count twice.
 *
 * Aspen fork: it also hands back (the button, the key, and the predictive back gesture with its
 * progress) to the app, which gives it to GPUI as a back gesture and calls [systemBack] when no
 * element claims it. Since the app is asked first, Android does not preview going home. And it
 * tells the app which kinds of pointer are attached, as it is created and on each change of the
 * input devices.
 *
 * Add `crates/gpui_platform_android/kotlin` to the app module's Kotlin sources.
 */
@Suppress("DEPRECATION") // bar colors have no replacement before API 35
open class GpuiActivity : GameActivity() {
    // Aspen fork: back goes to the app first (`back.rs` in the platform crate).
    private val back = object : OnBackPressedCallback(true) {
        override fun handleOnBackStarted(backEvent: BackEventCompat) =
            onBackNative(BACK_STARTED, backEvent.progress)

        override fun handleOnBackProgressed(backEvent: BackEventCompat) =
            onBackNative(BACK_PROGRESSED, backEvent.progress)

        override fun handleOnBackPressed() = onBackNative(BACK_COMMITTED, 1f)

        override fun handleOnBackCancelled() = onBackNative(BACK_CANCELLED, 0f)
    }

    // Aspen fork: which kinds of pointer are attached goes to the app (`pointers.rs` in the
    // platform crate), now and on each change of the input devices.
    private val devices = object : InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(deviceId: Int) = reportPointers()

        override fun onInputDeviceRemoved(deviceId: Int) = reportPointers()

        override fun onInputDeviceChanged(deviceId: Int) = reportPointers()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        onBackPressedDispatcher.addCallback(this, back)
        // With no handler, the listener runs on this thread, the UI thread.
        getSystemService(InputManager::class.java).registerInputDeviceListener(devices, null)
        reportPointers()
    }

    override fun onDestroy() {
        getSystemService(InputManager::class.java).unregisterInputDeviceListener(devices)
        super.onDestroy()
    }

    /**
     * Aspen fork: a touchscreen is a coarse pointer, and a mouse or touchpad a fine one. A pen
     * counts as neither, so a phone with one is still held in the hand.
     */
    private fun reportPointers() {
        var fine = false
        var coarse = false
        for (id in InputDevice.getDeviceIds()) {
            val device = InputDevice.getDevice(id) ?: continue
            if (device.isVirtual || (Build.VERSION.SDK_INT >= 27 && !device.isEnabled)) continue
            if (device.supportsSource(InputDevice.SOURCE_TOUCHSCREEN)) {
                coarse = true
            } else if (device.supportsSource(InputDevice.SOURCE_MOUSE) ||
                device.supportsSource(InputDevice.SOURCE_TOUCHPAD)
            ) {
                fine = true
            }
        }
        onPointersNative(fine, coarse)
    }

    private external fun onPointersNative(fine: Boolean, coarse: Boolean)

    /** Aspen fork: Android's own back, for a back no element claimed. Called from any thread. */
    fun systemBack() = runOnUiThread {
        back.isEnabled = false
        onBackPressedDispatcher.onBackPressed()
        back.isEnabled = true
    }

    private external fun onBackNative(phase: Int, progress: Float)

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

    private companion object {
        // The phases `back.rs` reads.
        const val BACK_STARTED = 0
        const val BACK_PROGRESSED = 1
        const val BACK_COMMITTED = 2
        const val BACK_CANCELLED = 3
    }
}
