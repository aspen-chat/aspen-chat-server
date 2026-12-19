//! The system's notifications, which tell the user of messages and plugin notices (the home's
//! `telling`): whether this build shows them, and showing one, which opens what it tells of when
//! clicked. On the desktops each is GPUI's system notification, posted through the window's
//! notification list (`NotificationDelivery::System`), which holds the one handler of their
//! clicks; on the web, the browser's `Notification`, which the browser must allow; the phones
//! show none, since push wakes them.

use aspen_client_core::preferences::DESKTOP_NOTIFICATIONS;
use aspen_client_core::sync::Sync;
use gpui_kit::*;
use std::rc::Rc;

/// What clicking a notification does, once the window is in front.
pub(crate) type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a notification shows, and what clicking it does.
pub(crate) struct Told {
    pub title: String,
    pub body: String,
    /// Names what it tells of: a notification of a tag already shown replaces it.
    pub tag: String,
    pub open: Open,
}

/// Whether the system may show this build's notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Allowed {
    Yes,
    /// The browser has not asked the user yet; only a browser asks.
    #[cfg_attr(not(target_family = "wasm"), expect(dead_code))]
    NotAsked,
    Denied,
    /// The browser has no notifications, or this build shows none.
    Unsupported,
}

/// Whether this build offers the system's notifications: the phones', woken by push, do not.
pub(crate) const OFFERED: bool = !cfg!(any(target_os = "android", target_os = "ios"));

/// Whether notifications are on (`DESKTOP_NOTIFICATIONS`), allowed, and this build's to show.
pub(crate) fn shows(sync: &Sync) -> bool {
    sync.preferences().device(&DESKTOP_NOTIFICATIONS) && allowed() == Allowed::Yes
}

pub(crate) use platform::{allowed, show};

#[cfg(calls)]
pub(crate) use platform::withdraw;

#[cfg(target_family = "wasm")]
pub(crate) use platform::ask;

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod platform {
    use super::{Allowed, Told};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::notification::Notification;
    use gpui_kit::*;

    pub(crate) fn allowed() -> Allowed {
        Allowed::Yes
    }

    /// Posts `told` to the system's notifications; clicking it shows the window, hidden or not,
    /// brings it to the front, and opens what it tells of.
    pub(crate) fn show(told: Told, window: &mut Window, cx: &mut App) {
        let Told {
            title,
            body,
            tag,
            open,
        } = told;
        window.push_notification(
            Notification::new()
                .id1::<Told>(SharedString::from(tag))
                .title(title)
                .message(body)
                .system()
                .on_click(move |_, window, cx| {
                    crate::background::reveal(window, cx);
                    open(window, cx);
                }),
            cx,
        );
    }

    /// Takes back the notification of `tag`, shown or not: what it told of is over.
    #[cfg(calls)]
    pub(crate) fn withdraw(tag: &str, window: &mut Window, cx: &mut App) {
        window.remove_notification1::<Told>(SharedString::from(tag.to_owned()), cx);
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod platform {
    use super::{Allowed, Told};
    use gpui_kit::*;

    pub(crate) fn allowed() -> Allowed {
        Allowed::Unsupported
    }

    pub(crate) fn show(_: Told, _: &mut Window, _: &mut App) {}
}

#[cfg(target_family = "wasm")]
mod platform {
    use super::{Allowed, Told};
    use futures::StreamExt as _;
    use futures::channel::mpsc;
    use gpui_kit::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::prelude::*;
    use web_sys::{Notification, NotificationOptions, NotificationPermission};

    /// Whether the browser has notifications at all.
    fn supported() -> bool {
        web_sys::window().is_some_and(|window| {
            js_sys::Reflect::has(&window, &JsValue::from_str("Notification")).unwrap_or(false)
        })
    }

    pub(crate) fn allowed() -> Allowed {
        if !supported() {
            return Allowed::Unsupported;
        }
        match Notification::permission() {
            NotificationPermission::Granted => Allowed::Yes,
            NotificationPermission::Denied => Allowed::Denied,
            NotificationPermission::Default => Allowed::NotAsked,
            // A permission this build does not know shows nothing.
            _ => Allowed::Unsupported,
        }
    }

    /// Asks the browser to allow notifications, as the user turning them on does, and tells
    /// `answered` what it says.
    pub(crate) fn ask(answered: impl FnOnce(Allowed, &mut App) + 'static, cx: &mut App) {
        let asking = match Notification::request_permission() {
            Ok(asking) => asking,
            Err(error) => {
                log::warn!("the browser would not ask to allow notifications: {error:?}");
                answered(allowed(), cx);
                return;
            }
        };
        cx.spawn(async move |cx| {
            let _ = wasm_bindgen_futures::JsFuture::from(asking).await;
            cx.update(|cx| answered(allowed(), cx));
        })
        .detach();
    }

    type Opening = (AnyWindowHandle, super::Open);

    /// Carries a click on a notification from the browser to the window it opens in.
    struct Clicks(mpsc::UnboundedSender<Opening>);

    impl Global for Clicks {}

    fn clicks(cx: &mut App) -> mpsc::UnboundedSender<Opening> {
        if let Some(clicks) = cx.try_global::<Clicks>() {
            return clicks.0.clone();
        }
        let (sender, mut clicked) = mpsc::unbounded::<Opening>();
        cx.spawn(async move |cx| {
            while let Some((window, open)) = clicked.next().await {
                let _ = cx.update_window(window, |_, window, cx| open(window, cx));
            }
        })
        .detach();
        cx.set_global(Clicks(sender.clone()));
        sender
    }

    thread_local! {
        /// The notifications shown and neither clicked nor closed, by their tags.
        static SHOWN: RefCell<HashMap<String, Notification>> = RefCell::default();
    }

    /// Takes back the notification of `tag`, shown or not: what it told of is over.
    pub(crate) fn withdraw(tag: &str, _: &mut Window, _: &mut App) {
        if let Some(shown) = SHOWN.with_borrow_mut(|shown| shown.remove(tag)) {
            shown.close();
        }
    }

    /// Shows `told` as the browser's notification; clicking it focuses the page and opens what
    /// it tells of.
    pub(crate) fn show(told: Told, window: &mut Window, cx: &mut App) {
        let Told {
            title,
            body,
            tag,
            open,
        } = told;
        let options = NotificationOptions::new();
        options.set_body(&body);
        options.set_tag(&tag);
        let notification = match Notification::new_with_options(&title, &options) {
            Ok(notification) => notification,
            Err(error) => {
                log::warn!("the browser would not show a notification: {error:?}");
                return;
            }
        };
        let (clicks, handle) = (clicks(cx), window.window_handle());
        let shown = notification.clone();
        // Freed once clicked; one never clicked is kept for as long as the page is.
        let on_click = Closure::once_into_js(move || {
            if let Some(page) = web_sys::window() {
                let _ = page.focus();
            }
            shown.close();
            let _ = clicks.unbounded_send((handle, open));
        });
        notification.set_onclick(Some(on_click.unchecked_ref()));
        // Clicked or not, every one closes in the end, and tells of it once.
        let (closed, over) = (notification.clone(), tag.clone());
        let on_close = Closure::once_into_js(move || {
            SHOWN.with_borrow_mut(|shown| {
                // One shown since under the same tag took its place.
                if shown.get(&over) == Some(&closed) {
                    shown.remove(&over);
                }
            });
        });
        notification.set_onclose(Some(on_close.unchecked_ref()));
        SHOWN.with_borrow_mut(|shown| shown.insert(tag, notification));
    }
}
