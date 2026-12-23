//! Aspen fork: the kinds of pointer attached. `GpuiActivity` reads them from the input devices as
//! it is created and again on each change `InputManager` tells it of, and hands them to
//! [`Java_dev_hdvt_gpui_GpuiActivity_onPointersNative`] on the UI thread, which keeps them and
//! wakes the event loop; the loop tells the app when they changed (`Platform::on_pointers_change`).

use std::sync::{Mutex, MutexGuard};

use android_activity::{AndroidApp, AndroidAppWaker};
use gpui::Pointers;
use jni::sys::{jboolean, jobject};

static POINTERS: Mutex<Option<Pointers>> = Mutex::new(None);
static WAKER: Mutex<Option<AndroidAppWaker>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Wakes `app`'s event loop for each report from now on.
pub(crate) fn wake(app: &AndroidApp) {
    *lock(&WAKER) = Some(app.create_waker());
}

/// The pointers last reported; `None` before the activity's first report.
pub(crate) fn current() -> Option<Pointers> {
    *lock(&POINTERS)
}

/// `GpuiActivity.onPointersNative(fine, coarse)`, called on the UI thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_hdvt_gpui_GpuiActivity_onPointersNative(
    _env: *mut jni::sys::JNIEnv,
    _activity: jobject,
    fine: jboolean,
    coarse: jboolean,
) {
    let pointers = Pointers { fine, coarse };
    if lock(&POINTERS).replace(pointers) == Some(pointers) {
        return;
    }
    log::info!("the pointers attached are {pointers:?}");
    if let Some(waker) = lock(&WAKER).as_ref() {
        waker.wake();
    }
}
