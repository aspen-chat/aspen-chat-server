//! Marking a channel unread by hand, from a message's actions or from the channel's menu
//! (`markUnread.ts`): both say how it went in a toast, as the menu that asked has closed.

use crate::failure::say_failure;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::{ChannelId, MessageId};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

/// Marks `channel` unread from `from` on, or from its newest message by someone else
/// ([`Sync::mark_unread`]), then says it was marked, or why not.
pub fn mark_unread(
    sync: &Sync,
    channel: ChannelId,
    from: Option<MessageId>,
    window: &mut Window,
    cx: &mut App,
) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            let marked = sync.mark_unread(channel, from).await;
            let _ = cx.update(|window, cx| match marked {
                Ok(()) => {
                    window.push_notification(Notification::new().message(tr::marked_unread()), cx)
                }
                Err(error) => say_failure(&sync, &error, window, cx),
            });
        })
        .detach();
}
