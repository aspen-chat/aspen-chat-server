//! Aspen fork: TalkBack and Android's other accessibility services, through AccessKit's Android
//! adapter. GPUI builds the AccessKit tree; the adapter answers the system's questions about it
//! from the `GameActivity`'s surface view, as virtual views of that view.

use std::cell::RefCell;

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_android::{
    InjectingAdapter,
    jni::{JavaVM, objects::JObject},
};
use android_activity::AndroidApp;
use gpui::A11yCallbacks;

/// The adapter, once GPUI has asked for one.
#[derive(Default)]
pub(crate) struct Accessibility {
    adapter: RefCell<Option<InjectingAdapter>>,
}

struct Activation(Box<dyn Fn() -> Option<TreeUpdate> + Send>);

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        (self.0)()
    }
}

struct Actions(Box<dyn Fn(ActionRequest) + Send>);

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        (self.0)(request)
    }
}

impl Accessibility {
    /// Attaches the adapter to the activity's surface view. Android has no moment a screen reader
    /// disconnects, so GPUI's deactivation is never called: once a service has asked, the tree
    /// is kept up to date until the window closes.
    pub(crate) fn init(&self, app: &AndroidApp, callbacks: A11yCallbacks) {
        let A11yCallbacks {
            activation,
            action,
            deactivation: _,
        } = callbacks;
        // SAFETY: `android-activity` gives the process's `JavaVM`, which outlives every window.
        let vm = match unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) } {
            Ok(vm) => vm,
            Err(error) => {
                log::warn!("accessibility is unavailable: {error}");
                return;
            }
        };
        // The adapter takes the JNI environment from this thread whenever the tree changes, so
        // the thread stays attached; `android-activity` attached it already.
        let adapter = vm.attach_current_thread_permanently().and_then(|mut env| {
            // SAFETY: the activity reference is a global reference `android-activity` owns for as
            // long as `app` lives, and this borrows it without deleting it.
            let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
            let host = env
                .get_field(
                    &activity,
                    "mSurfaceView",
                    "Lcom/google/androidgamesdk/GameActivity$InputEnabledSurfaceView;",
                )?
                .l()?;
            Ok(InjectingAdapter::new(
                &mut env,
                &host,
                Activation(activation),
                Actions(action),
            ))
        });
        match adapter {
            Ok(adapter) => *self.adapter.borrow_mut() = Some(adapter),
            Err(error) => log::warn!("accessibility is unavailable: {error}"),
        }
    }

    pub(crate) fn update(&self, update: TreeUpdate) {
        if let Some(adapter) = self.adapter.borrow_mut().as_mut() {
            adapter.update_if_active(|| update);
        }
    }
}
