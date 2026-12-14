//! System-bar, display-cutout and keyboard insets, from `GameActivity.getWindowInsets`.
//!
//! The activity must lay out edge to edge (see `kotlin/GpuiActivity.kt`), otherwise the surface
//! already excludes the bars and these insets would be applied twice.

use android_activity::AndroidApp;
use gpui::{Edges, Pixels, WindowInsets, px};
use jni::{jni_sig, jni_str, objects::JValue};

use crate::java::with_activity;

// `androidx.core.view.WindowInsetsCompat.Type` bits, which `GameActivity.getWindowInsets` takes.
const TYPE_STATUS_BARS: i32 = 1;
const TYPE_NAVIGATION_BARS: i32 = 1 << 1;
const TYPE_CAPTION_BAR: i32 = 1 << 2;
const TYPE_IME: i32 = 1 << 3;
const TYPE_DISPLAY_CUTOUT: i32 = 1 << 7;
const TYPE_SAFE_AREA: i32 =
    TYPE_STATUS_BARS | TYPE_NAVIGATION_BARS | TYPE_CAPTION_BAR | TYPE_DISPLAY_CUTOUT;

/// The current insets in logical pixels. Zero where the window has none (or before the first
/// layout); `None` when the activity cannot be asked.
pub(crate) fn query(app: &AndroidApp, scale: f32) -> Option<WindowInsets> {
    let dp = |value: i32| -> Pixels { px(value.max(0) as f32 / scale) };
    with_activity(app, "reading the window insets", |env, activity| {
        let mut read = |kind: i32| -> Result<Edges<Pixels>, jni::errors::Error> {
            let insets = env
                .call_method(
                    activity,
                    jni_str!("getWindowInsets"),
                    jni_sig!((jint) -> "androidx.core.graphics.Insets"),
                    &[JValue::Int(kind)],
                )?
                .l()?;
            if insets.is_null() {
                return Ok(Edges::default());
            }
            let mut side = |name: &jni::strings::JNIStr| -> Result<Pixels, jni::errors::Error> {
                Ok(dp(env.get_field(&insets, name, jni_sig!(jint))?.i()?))
            };
            Ok(Edges {
                left: side(jni_str!("left"))?,
                top: side(jni_str!("top"))?,
                right: side(jni_str!("right"))?,
                bottom: side(jni_str!("bottom"))?,
            })
        };
        Ok(WindowInsets {
            safe_area: read(TYPE_SAFE_AREA)?,
            ime: read(TYPE_IME)?,
            ..WindowInsets::default()
        })
    })
}
