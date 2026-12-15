//! Opening a URL in the app the system chooses for it (`Intent.ACTION_VIEW`).

use android_activity::AndroidApp;
use jni::{
    jni_sig, jni_str,
    objects::{JObject, JValue},
};

use crate::java::with_activity;

/// Starts the activity that views `url`: the browser for a page, the mail app for `mailto:`. With
/// none installed (`ActivityNotFoundException`) the failure is logged and nothing opens.
pub(crate) fn open(app: &AndroidApp, url: &str) {
    with_activity(app, "opening a link", |env, activity| {
        let text = env.new_string(url)?;
        let uri = env
            .call_static_method(
                jni_str!("android/net/Uri"),
                jni_str!("parse"),
                jni_sig!((text: "java.lang.String") -> "android.net.Uri"),
                &[JValue::Object(&text)],
            )?
            .l()?;
        let action = env
            .get_static_field(
                jni_str!("android/content/Intent"),
                jni_str!("ACTION_VIEW"),
                jni_sig!("Ljava/lang/String;"),
            )?
            .l()?;
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!((action: "java.lang.String", uri: "android.net.Uri") -> void),
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        start(env, activity, &intent)
    });
}

fn start(
    env: &mut jni::Env<'_>,
    activity: &JObject<'_>,
    intent: &JObject<'_>,
) -> Result<(), jni::errors::Error> {
    env.call_method(
        activity,
        jni_str!("startActivity"),
        jni_sig!((intent: "android.content.Intent") -> void),
        &[JValue::Object(intent)],
    )?;
    Ok(())
}
