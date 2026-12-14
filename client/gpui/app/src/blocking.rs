//! Blocking and unblocking someone (`UserMenu.tsx`'s Block item). A block
//! asks first, saying what it does; an unblock does not. Either way the store follows the
//! deployment's answer and the event it publishes to the caller's other devices.

use crate::failure::say_failure;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::*;

/// Asks whether to block `user`, called `name`, and blocks them when the caller agrees.
pub fn confirm_block(sync: &Sync, user: UserId, name: &str, window: &mut Window, cx: &mut App) {
    let title = tr::blocking::block_title(name);
    let sync = sync.clone();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let sync = sync.clone();
        dialog
            .confirm()
            .title(title.clone())
            .description(tr::blocking::block_explained())
            .ok_text(tr::blocking::block())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(tr::cancel())
            .on_ok(move |_, window, cx| {
                set_blocked(&sync, user, true, window, cx);
                true
            })
    });
}

/// Blocks or unblocks `user`, saying so when the deployment refuses.
pub fn set_blocked(sync: &Sync, user: UserId, blocked: bool, window: &mut Window, cx: &mut App) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = sync.set_blocked(user, blocked).await {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
}
