//! Whether the device's one pointer is a finger, on every platform but the web, followed as
//! pointers come and go. GPUI's platform says which kinds of pointer are attached where it can
//! (Linux's Wayland seat or X11 devices, Android's input devices, a test's); where it says nothing,
//! the app asks the system itself: iOS's mice, as GameController tells of them; Windows' system
//! metrics, read again every two seconds since GPUI's Windows platform tells of no change; and
//! anything else has a fine pointer alone (macOS's).

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, Pointers, Task};
use std::cell::Cell;

thread_local! {
    /// What [`touch_only`] answers, which [`follow_pointer`] keeps; until then, what the platform
    /// is built for.
    static TOUCH_ONLY: Cell<bool> =
        const { Cell::new(cfg!(any(target_os = "ios", target_os = "android"))) };
}

/// Whether the device's one pointer is a finger (a coarse pointer and no fine one, the TypeScript
/// client's `touchOnly`): a phone's or a tablet's, whatever the window's size.
pub fn touch_only() -> bool {
    #[cfg(test)]
    if super::testing::TOUCH_ONLY.get() {
        return true;
    }
    TOUCH_ONLY.get()
}

fn finger_alone(pointers: Pointers) -> bool {
    pointers.coarse && !pointers.fine
}

fn attached(cx: &App) -> Pointers {
    cx.pointers().unwrap_or_else(system::pointers)
}

/// Keeps `pointers`' answer, and says whether it changed.
fn keep(pointers: Pointers) -> bool {
    let touch_only = finger_alone(pointers);
    let changed = TOUCH_ONLY.replace(touch_only) != touch_only;
    if changed {
        log::info!("touch-only is {touch_only}, the pointers attached being {pointers:?}");
    }
    changed
}

/// Answers for the pointers attached now, and draws every window again whenever the answer
/// changes, as when a tablet is given a keyboard with a touchpad, for as long as the task is held.
pub fn follow_pointer(cx: &App) -> Task<()> {
    let (changed, mut changes) = mpsc::unbounded();
    let platform = cx.on_pointers_change({
        let changed = changed.clone();
        // Refused only once the task is gone, when nothing is owed.
        move |_| drop(changed.unbounded_send(()))
    });
    let followed = (platform, system::follow(changed, cx));
    keep(attached(cx));
    cx.spawn(async move |cx| {
        let _followed = followed;
        while changes.next().await.is_some() {
            cx.update(|cx| {
                if keep(attached(cx)) {
                    cx.refresh_windows();
                }
            });
        }
    })
}

#[cfg(target_os = "windows")]
mod system {
    use super::*;
    use std::time::Duration;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, NID_EXTERNAL_TOUCH, NID_INTEGRATED_TOUCH, NID_READY, SM_DIGITIZER,
        SM_MOUSEPRESENT,
    };

    /// How often the metrics are read again: as long as a mouse plugged in may go unnoticed.
    const EVERY: Duration = Duration::from_secs(2);

    /// A mouse (or a touchpad, which Windows counts as one) is fine, and a touchscreen ready for
    /// fingers coarse.
    pub(super) fn pointers() -> Pointers {
        // SAFETY: GetSystemMetrics reads a value and has no preconditions.
        let (mouse, digitizer) = unsafe {
            (
                GetSystemMetrics(SM_MOUSEPRESENT),
                GetSystemMetrics(SM_DIGITIZER),
            )
        };
        let digitizer = digitizer as u32;
        Pointers {
            fine: mouse != 0,
            coarse: digitizer & NID_READY != 0
                && digitizer & (NID_INTEGRATED_TOUCH | NID_EXTERNAL_TOUCH) != 0,
        }
    }

    /// Tells `changed` of each change of the metrics, for as long as the task is held.
    pub(super) fn follow(changed: mpsc::UnboundedSender<()>, cx: &App) -> Task<()> {
        cx.spawn(async move |cx| {
            let mut last = pointers();
            loop {
                cx.background_executor().timer(EVERY).await;
                let now = pointers();
                if now != last && changed.unbounded_send(()).is_err() {
                    return;
                }
                last = now;
            }
        })
    }
}

#[cfg(target_os = "ios")]
mod system {
    use super::*;
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2_foundation::{NSArray, NSNotification, NSNotificationCenter, NSString};
    use std::ptr::NonNull;

    #[link(name = "GameController", kind = "framework")]
    unsafe extern "C" {
        static GCMouseDidConnectNotification: &'static NSString;
        static GCMouseDidDisconnectNotification: &'static NSString;
    }

    /// An iPhone's or iPad's screen is always there, and a mouse or trackpad joins it when one is
    /// connected (`GCMouse.mice`).
    pub(super) fn pointers() -> Pointers {
        let mice = AnyClass::get(c"GCMouse").map_or(0, |class| {
            // SAFETY: `mice` is GCMouse's class property, an array of mice.
            let mice: Retained<NSArray<AnyObject>> = unsafe { msg_send![class, mice] };
            mice.count()
        });
        Pointers {
            fine: mice > 0,
            coarse: true,
        }
    }

    /// Tells `changed` of each mouse connected or disconnected, until dropped.
    pub(super) fn follow(changed: mpsc::UnboundedSender<()>, _: &App) -> [Observing; 2] {
        // SAFETY: the names are GameController's constants.
        let (connected, disconnected) = unsafe {
            (
                GCMouseDidConnectNotification,
                GCMouseDidDisconnectNotification,
            )
        };
        [connected, disconnected].map(|name| {
            let changed = changed.clone();
            Observing::new(name, move || drop(changed.unbounded_send(())))
        })
    }

    /// An observer of a notification of the default centre, removed when this is dropped.
    pub(super) struct Observing {
        center: Retained<NSNotificationCenter>,
        observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    }

    impl Observing {
        fn new(name: &NSString, heard: impl Fn() + Send + Sync + 'static) -> Self {
            let center = NSNotificationCenter::defaultCenter();
            let block = RcBlock::new(move |_: NonNull<NSNotification>| heard());
            // SAFETY: the name is GameController's constant, and the block may run on any thread,
            // as `heard` may.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
            };
            Observing { center, observer }
        }
    }

    impl Drop for Observing {
        fn drop(&mut self) {
            // SAFETY: `observer` is what `addObserverForName…` answered on this centre.
            unsafe {
                self.center
                    .removeObserver(AsRef::<AnyObject>::as_ref(&*self.observer))
            };
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "ios")))]
mod system {
    use super::*;

    /// Android's platform says, once its activity has read the input devices; until then a phone
    /// is a touchscreen alone. Every other platform here points with a mouse or touchpad.
    pub(super) fn pointers() -> Pointers {
        let phone = cfg!(target_os = "android");
        Pointers {
            fine: !phone,
            coarse: phone,
        }
    }

    pub(super) fn follow(_: mpsc::UnboundedSender<()>, _: &App) {}
}
