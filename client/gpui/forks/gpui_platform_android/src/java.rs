//! JNI access to the activity from the `android_main` thread.
//!
//! Only framework classes and the public API of `GameActivity` are used, so the crate needs no
//! Kotlin of its own to talk to the system (clipboard, window insets).

use android_activity::AndroidApp;
use jni::{Env, JavaVM, errors::Error, objects::JObject};

/// Runs `body` with the JNI environment and the activity. A failure (including a Java exception,
/// which is cleared) is logged as `what` and reported as `None`.
pub(crate) fn with_activity<T>(
    app: &AndroidApp,
    what: &str,
    body: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> Result<T, Error>,
) -> Option<T> {
    let result = JavaVM::singleton().and_then(|vm| {
        vm.attach_current_thread(|env| -> Result<T, Error> {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            // Safety: the activity reference is a global reference owned by `android-activity`
            // that lives as long as `app`; `Cast` never deletes it.
            let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
            body(env, &activity)
        })
    });
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            log::warn!("{what} failed: {error}");
            None
        }
    }
}
