//! Blocking and unblocking someone (`UserMenu.tsx`'s Block item). A block
//! asks first, saying what it does; an unblock does not. Either way the store follows the
//! deployment's answer and the event it publishes to the caller's other devices.
//!
//! And what stands for a blocked person's message wherever it is shown outside its own place in a
//! conversation. Whose words are hidden is `RecordStore::silenced`'s to say, everywhere they would
//! be drawn, spoken, or copied; a moderator reading a report still reads them.

use crate::confirm::Confirm;
use crate::failure::say_failure;
use crate::manage::Send;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use futures::FutureExt as _;
use gpui_kit::*;
use std::rc::Rc;

/// Stands for a message by someone the reader blocked, where a list, a link, or a search shows it.
pub fn hidden_message(cx: &App) -> Div {
    div()
        .italic()
        .text_color(cx.tokens().ink_faint)
        .child(tr::blocking::blocked_messages(1))
}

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
