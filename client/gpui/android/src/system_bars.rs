//! The system bars' icons, kept legible over the scheme the app is drawn in.

use aspen_gpui::theme::{Look, Scheme};
use gpui_kit::App;
use jni::{JavaVM, jni_sig, jni_str, objects::JObject, objects::JValue};

/// Sets the bars' icons for the scheme drawn now, and again whenever it changes.
pub(crate) fn follow_scheme(app: gpui_android::AndroidApp, cx: &mut App) {
    let mut drawn = None;
    let mut update = move |cx: &mut App| {
        let Some(look) = cx.try_global::<Look>() else {
            return;
        };
        let light = match look.scheme {
            Scheme::Light => true,
            Scheme::Dark => false,
        };
        if drawn != Some(light) {
            drawn = Some(light);
            set_light_system_bars(&app, light);
        }
    };
    update(cx);
    cx.observe_global::<Look>(update).detach();
}

/// Calls `MainActivity.setLightSystemBars`.
fn set_light_system_bars(app: &gpui_android::AndroidApp, light: bool) {
    let result = JavaVM::singleton().and_then(|vm| {
        vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            // SAFETY: the activity reference is a global reference `android-activity` owns for as
            // long as `app` lives; `Cast` never deletes it.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            env.call_method(
                &activity,
                jni_str!("setLightSystemBars"),
                jni_sig!((jboolean) -> void),
                &[JValue::Bool(light)],
            )?;
            Ok(())
        })
    });
    if let Err(error) = result {
        log::warn!("setting the system bars' icons failed: {error}");
    }
}
