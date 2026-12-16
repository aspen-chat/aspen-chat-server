//! Blocking and unblocking someone (`UserMenu.tsx`'s Block item). A block
//! asks first, saying what it does; an unblock does not. Either way the store follows the
//! deployment's answer and the event it publishes to the caller's other devices.

use crate::confirm::Confirm;
use crate::failure::say_failure;
use crate::manage::Send;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use futures::FutureExt as _;
use gpui_kit::*;
use std::rc::Rc;

/// Asks whether to block `user`, called `name`, and blocks them when the caller agrees.
pub fn confirm_block(sync: &Sync, user: UserId, name: &str, window: &mut Window, cx: &mut App) {
    let work: Send<()> = Rc::new(move |sync: Sync, ()| {
        async move { sync.set_blocked(user, true).await }.boxed_local()
    });
    let confirm = Confirm::new(
        sync,
        tr::blocking::block_explained().into(),
        tr::blocking::block().into(),
        None,
        work,
    );
    crate::confirm::open(tr::blocking::block_title(name).into(), confirm, window, cx);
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
