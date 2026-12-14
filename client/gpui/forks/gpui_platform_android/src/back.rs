//! Aspen fork: back, from the back key, the navigation bar's button, or the predictive back
//! gesture.
//!
//! With predictive back (from Android 13 given the manifest's opt-in, and by default for an app
//! targeting Android 16 on 16), back goes to the activity's `OnBackPressedDispatcher`, whose
//! default finishes the activity, and the app sees no back key of its own. `GpuiActivity` registers a
//! callback there that hands each step of back to [`Java_dev_hdvt_gpui_GpuiActivity_onBackNative`]
//! on the UI thread, which queues it for the event loop and wakes it. The loop gives each step to
//! the window as GPUI's back gesture, and when no element claims a back that is committed, asks
//! the activity for Android's own back (`GpuiActivity.systemBack`).
//!
//! From Android 13 an app that sets `android:enableOnBackInvokedCallback="true"` gets every back
//! through that callback, and the key may still reach the native input queue (the soft
//! keyboard's connection forwards it), so the queue's back keys are dropped there. Before 13 the
//! key reaches only the native queue, as a committed back with no gesture before it.

use std::sync::{Mutex, MutexGuard};

use android_activity::{AndroidApp, AndroidAppWaker};
use jni::{
    jni_sig, jni_str,
    sys::{jfloat, jint, jobject},
};

/// The first Android version that sends the back key to `GpuiActivity`'s callback, given
/// `android:enableOnBackInvokedCallback="true"` in the manifest.
const CALLBACK_SDK: i32 = 33;

/// Whether a back key in the native input queue is a back of its own, rather than one the
/// callback also receives.
pub(crate) fn key_is_back(app: &AndroidApp) -> bool {
    app.config().sdk_version() < CALLBACK_SDK
}

/// A step of back, as `GpuiActivity` numbers them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    /// A gesture began, `progress` from 0 to 1 toward going back.
    Started(f32),
    Progressed(f32),
    /// The gesture ended, or the key or button was pressed: go back.
    Committed,
    /// The gesture ended without going back.
    Cancelled,
}

impl Step {
    /// `GpuiActivity`'s `BACK_*` constants.
    fn of(phase: jint, progress: jfloat) -> Option<Self> {
        match phase {
            0 => Some(Self::Started(progress)),
            1 => Some(Self::Progressed(progress)),
            2 => Some(Self::Committed),
            3 => Some(Self::Cancelled),
            _ => None,
        }
    }
}

static STEPS: Mutex<Vec<Step>> = Mutex::new(Vec::new());
static WAKER: Mutex<Option<AndroidAppWaker>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Wakes `app`'s event loop for each step queued from now on.
pub(crate) fn wake(app: &AndroidApp) {
    *lock(&WAKER) = Some(app.create_waker());
}

/// The steps queued since the last call, oldest first.
pub(crate) fn take() -> Vec<Step> {
    std::mem::take(&mut *lock(&STEPS))
}

/// Android's own back, for a back no element claimed: finishing the activity, or whatever else
/// the system does for its task.
pub(crate) fn system_back(app: &AndroidApp) {
    crate::java::with_activity(app, "system back", |env, activity| {
        env.call_method(activity, jni_str!("systemBack"), jni_sig!(() -> void), &[])
            .map(|_| ())
    });
}

/// `GpuiActivity.onBackNative(phase, progress)`, called on the UI thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_hdvt_gpui_GpuiActivity_onBackNative(
    _env: *mut jni::sys::JNIEnv,
    _activity: jobject,
    phase: jint,
    progress: jfloat,
) {
    let Some(step) = Step::of(phase, progress) else {
        log::warn!("unknown back phase {phase}");
        return;
    };
    lock(&STEPS).push(step);
    if let Some(waker) = lock(&WAKER).as_ref() {
        waker.wake();
    }
}
