//! GPUI on Android.
//!
//! The app is a `GameActivity` (the Java half comes from `androidx.games:games-activity`) whose
//! native side is Rust: [`android_activity`] owns the activity glue and the main looper, this
//! crate turns it into a GPUI [`Platform`]:
//!
//! - **Event loop**: [`Platform::run`] drives `AndroidApp::poll_events` on the `android_main`
//!   thread. Foreground tasks, touch input, lifecycle commands and frames are all handled there;
//!   other threads wake the looper through `AndroidAppWaker`. The loop blocks when there is
//!   nothing to do, there are no timers at rest.
//! - **Rendering**: `gpui_renderer_wgpu` on the `ANativeWindow` (Vulkan first, GLES as a fallback, the
//!   selection lives in `gpui_renderer_wgpu::WgpuContext`). The surface is dropped on `TerminateWindow`
//!   and recreated on `InitWindow` while the device, pipelines and glyph atlas survive.
//! - **Input**: raw `MotionEvent`s become `PlatformInput::Touch`; GPUI's portable recognizers turn
//!   them into taps, scrolls and flings. The back key feeds `Window::set_back_handler`.
//! - **Text**: `gpui_renderer_wgpu::CosmicTextSystem` over the fonts in `/system/fonts`.
//! - **Text input**: a field that registers a GPUI input handler (`Window::handle_input`, usually
//!   through `EntityInputHandler`) gets the soft keyboard when it gains focus and loses it when
//!   focus leaves. Commits, composition, autocorrect, delete-around-cursor and selection moves
//!   of the IME (`GameTextInput`) arrive as `replace_text_in_range`,
//!   `replace_and_mark_text_in_range`, `unmark_text` and `set_selected_text_range`; the field's
//!   own changes (call `Window::notify_text_input_changed` / `notify_text_selection_changed`)
//!   are mirrored back to the IME. `InputHandler::text_input_configuration` picks autocorrect,
//!   capitalization and the enter key (`TextInputAction::Enter` is a multi-line field). The
//!   action key (done, go, search, ...) becomes an `enter` keystroke, next and previous become
//!   `tab` and `shift-tab`. A tap on a field should also call `Window::request_virtual_keyboard`
//!   (it reopens a keyboard the user dismissed while the field kept focus). Hardware keys are
//!   ordinary `KeyDown`/`KeyUp` events; printable ones reach the field as text. See `ime`.
//! - **Insets**: the surface is the whole screen (the activity is edge to edge, see
//!   `kotlin/GpuiActivity.kt`); `Window::insets()` reports the system bars and display cutout as
//!   `safe_area` and the keyboard as `ime`, in logical pixels, and the window refreshes when they
//!   change. Pad the root view with `insets.effective()` (or use `Window::fully_visible_bounds`).
//!   The keyboard inset jumps to its final value, it is not animated.
//! - **Clipboard**: `App::read_from_clipboard` / `write_to_clipboard` go to the system
//!   `ClipboardManager` (text only) over JNI. Android 10+ only lets the focused app read it.
//! - **Back** (Aspen fork): the back key, the navigation bar's button, and the predictive back
//!   gesture are `PlatformInput::BackGesture` at the window's center, the gesture with its
//!   progress (`GpuiActivity` forwards each step, `back.rs`); an element that listens with
//!   `on_back_gesture` claims it (act on `BackGesturePhase::Committed`). When no element claims
//!   it, Android's own back (finishing the activity) applies.
//! - **Pointers** (Aspen fork): `Platform::pointers` says whether a mouse or touchpad (fine) and
//!   a touchscreen (coarse) are attached, as `GpuiActivity` reads them from the input devices,
//!   and the app hears of each change (`pointers.rs`).
//! - **Lifecycle**: the surface is dropped when the window goes away (background, rotation on
//!   some devices) and recreated when it returns, the GPU device and glyph atlas survive.
//!   Rotation and size changes resize the viewport; `configChanges` in the manifest keeps the
//!   activity alive across them.
//!
//! An app's entry point:
//!
//! ```ignore
//! #[unsafe(no_mangle)]
//! fn android_main(app: gpui_android::AndroidApp) {
//!     gpui_android::init(app);
//!     gpui_platform::application().run(|cx| { /* open_window(...) */ });
//! }
//! ```

// Aspen fork: TalkBack.
#[cfg(target_os = "android")]
mod a11y;
// Aspen fork: back from the key, the button, and the predictive back gesture.
#[cfg(target_os = "android")]
mod back;
// Aspen fork: links open in the app the system chooses.
#[cfg(target_os = "android")]
mod browse;
#[cfg(target_os = "android")]
mod callback_slot;
#[cfg(target_os = "android")]
mod clipboard;
#[cfg(target_os = "android")]
mod dispatcher;
#[cfg(target_os = "android")]
mod display;
#[cfg(target_os = "android")]
mod ime;
#[cfg(any(target_os = "android", test))]
mod ime_diff;
#[cfg(test)]
mod ime_diff_tests;
#[cfg(target_os = "android")]
mod insets;
#[cfg(target_os = "android")]
mod java;
#[cfg(target_os = "android")]
mod keys;
#[cfg(target_os = "android")]
mod platform;
// Aspen fork: which kinds of pointer are attached.
#[cfg(target_os = "android")]
mod pointers;
// Aspen fork: GPUI 0.3.0's priority queue, which it compiles only for desktop and the web. It is
// kept whole, so what of it only GPUI's other dispatchers use (`spin_send`) goes unused here.
#[cfg(any(target_os = "android", test))]
#[allow(dead_code)]
mod queue;
#[cfg(target_os = "android")]
mod raw_window;
#[cfg(target_os = "android")]
mod touch;
#[cfg(target_os = "android")]
mod window;

#[cfg(target_os = "android")]
pub use android_activity::AndroidApp;
#[cfg(target_os = "android")]
pub use platform::{AndroidPlatform, current_platform, init};
