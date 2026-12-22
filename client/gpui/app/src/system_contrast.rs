//! The system's contrast preference, which Contrast: System follows (`theme::Choices::contrast`),
//! as the web client follows `prefers-contrast: more`. Each platform's `read` tells the contrast
//! asked for, the current one first and then each change, until told to stop. Linux reads the XDG
//! desktop portal's `org.freedesktop.appearance` `contrast`; macOS reads Accessibility's Increase
//! contrast (`NSWorkspace`'s `accessibilityDisplayShouldIncreaseContrast`) on each change of the
//! display options, the one notification that also tells of Reduce motion, which is read again on
//! it; and the web build asks the browser, which says what its system asks for
//! (`prefers-contrast`). Windows and the rest read nothing yet (GPUI reports no contrast setting),
//! so System draws Standard there.

use crate::theme::{self, Contrast, Look};
use gpui_kit::*;

/// The contrast the system asks for; Standard until it says otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemContrast(pub Contrast);

impl Global for SystemContrast {}

/// Follows the system's contrast for as long as the task is held, drawing `window` again in it
/// whenever it changes.
pub fn follow<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Task<()> {
    cx.spawn_in(window, async move |_, cx| {
        platform::read(|contrast| {
            cx.update(|window, cx| {
                // gpui-kit reads macOS's Reduce motion only when asked, and this is what tells of
                // its change.
                #[cfg(target_os = "macos")]
                gpui_kit::base::apply_system_reduce_motion(cx);
                if cx.try_global::<SystemContrast>().map(|system| system.0) == Some(contrast) {
                    return;
                }
                cx.set_global(SystemContrast(contrast));
                let choices = cx.global::<Look>().choices;
                theme::apply(choices, window.appearance(), cx);
            })
            .is_ok()
        })
        .await
    })
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ashpd::desktop::settings::{Contrast as Asked, Settings};
    use futures::StreamExt as _;

    /// Tells `told` the portal's contrast, then each change, while it answers true. A desktop
    /// with no portal, or one that refuses the read, asks for nothing, which is no failure the
    /// reader can act on: it is logged once and read as Standard.
    pub async fn read(mut told: impl FnMut(Contrast) -> bool) {
        if let Err(error) = watch(&mut told).await {
            log::info!("the desktop portal says no contrast preference: {error}");
            told(Contrast::Standard);
        }
    }

    async fn watch(told: &mut impl FnMut(Contrast) -> bool) -> ashpd::Result<()> {
        let settings = Settings::new().await?;
        let changes = settings.receive_contrast_changed().await?;
        if !told(drawn(settings.contrast().await?)) {
            return Ok(());
        }
        let mut changes = std::pin::pin!(changes);
        while let Some(asked) = changes.next().await {
            if !told(drawn(asked)) {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn drawn(asked: Asked) -> Contrast {
        match asked {
            Asked::NoPreference => Contrast::Standard,
            Asked::High => Contrast::More,
        }
    }
}

#[cfg(target_family = "wasm")]
mod platform {
    use super::*;
    use crate::web_page::MediaQuery;
    use futures::StreamExt as _;

    pub async fn read(mut told: impl FnMut(Contrast) -> bool) {
        let Some(more) = MediaQuery::new("(prefers-contrast: more)") else {
            return;
        };
        let mut changes = more.changes();
        while told(if more.matches() {
            Contrast::More
        } else {
            Contrast::Standard
        }) && changes.next().await.is_some()
        {}
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use block2::RcBlock;
    use futures::StreamExt as _;
    use futures::channel::mpsc;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
    use objc2_app_kit::{NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification};
    use objc2_foundation::{NSNotification, NSNotificationCenter};
    use std::ptr::NonNull;

    /// Tells `told` the contrast Accessibility's display options ask for, then again on each
    /// change of them, while it answers true.
    pub async fn read(mut told: impl FnMut(Contrast) -> bool) {
        let workspace = NSWorkspace::sharedWorkspace();
        let (changed, mut changes) = mpsc::unbounded();
        let _observing = Observing::display_options(workspace.notificationCenter(), move || {
            // Never refused: the observer is dropped before the receiver.
            let _ = changed.unbounded_send(());
        });
        while told(drawn(
            workspace.accessibilityDisplayShouldIncreaseContrast(),
        )) && changes.next().await.is_some()
        {}
    }

    pub(super) fn drawn(increase_contrast: bool) -> Contrast {
        if increase_contrast {
            Contrast::More
        } else {
            Contrast::Standard
        }
    }

    /// An observer of the workspace's display options, removed when this is dropped.
    pub(super) struct Observing {
        center: Retained<NSNotificationCenter>,
        observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    }

    impl Observing {
        /// Calls `changed` on each change of the display options `center` (the shared
        /// workspace's) posts, on the thread that posts it.
        pub(super) fn display_options(
            center: Retained<NSNotificationCenter>,
            changed: impl Fn() + Send + Sync + 'static,
        ) -> Self {
            let block = RcBlock::new(move |_: NonNull<NSNotification>| changed());
            // SAFETY: the name is AppKit's constant, and the block may run on any thread, as
            // `changed` may.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                    None,
                    None,
                    &block,
                )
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

#[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
mod platform {
    use super::*;

    pub async fn read(_told: impl FnMut(Contrast) -> bool) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::platform::drawn;
    use crate::theme::Contrast;
    use ashpd::desktop::settings::Contrast as Asked;

    #[test]
    fn the_portals_high_contrast_draws_more() {
        assert_eq!(drawn(Asked::High), Contrast::More);
        assert_eq!(drawn(Asked::NoPreference), Contrast::Standard);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::platform::{Observing, drawn};
    use crate::theme::Contrast;
    use objc2_app_kit::NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification;
    use objc2_foundation::NSNotificationCenter;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[test]
    fn increase_contrast_draws_more() {
        assert_eq!(drawn(true), Contrast::More);
        assert_eq!(drawn(false), Contrast::Standard);
    }

    /// The observer hears the display options' notification, and nothing once it is dropped.
    /// Posted to a centre of the test's own, so nothing else hears it.
    #[test]
    fn the_display_options_notification_is_heard_until_dropped() {
        let center = NSNotificationCenter::new();
        let heard = Arc::new(AtomicUsize::new(0));
        let observing = Observing::display_options(center.clone(), {
            let heard = heard.clone();
            move || {
                heard.fetch_add(1, SeqCst);
            }
        });
        let post = || {
            // SAFETY: AppKit's constant name, posted with no object.
            unsafe {
                center.postNotificationName_object(
                    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
                    None,
                )
            };
        };
        post();
        assert_eq!(heard.load(SeqCst), 1, "heard while observing");
        drop(observing);
        post();
        assert_eq!(
            heard.load(SeqCst),
            1,
            "heard after the observer was removed"
        );
    }
}
