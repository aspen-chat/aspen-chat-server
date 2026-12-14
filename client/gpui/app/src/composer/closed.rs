//! What stands in place of the box where the caller may not post: in the system account's DM,
//! that its notices are read and not answered; in a DM with someone the caller blocked, why, with
//! a way to unblock them; anywhere else, that they cannot send there.

use super::Composer;
use crate::blocking::set_blocked;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::RecordStore;
use aspen_wire::UserId;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex};
use gpui_kit::*;

impl Composer {
    pub(super) fn closed_note(&self, store: &RecordStore, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let name = |user: UserId| {
            store
                .user(user)
                .map_or_else(tr::unknown_user, |user| shown_name(user).to_owned())
        };
        let note = h_flex()
            .id("composer-closed")
            .flex_wrap()
            .items_center()
            .gap_3()
            .px_4()
            .py_4()
            .border_t_1()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_foreground);
        if let Some(system) = store.system_dm_peer(self.channel) {
            return note
                .child(tr::system::read_only(name(system)))
                .into_any_element();
        }
        let Some(blocked) = store.blocked_dm_peer(self.channel) else {
            return note.child(tr::cannot_send_here()).into_any_element();
        };
        let sync = self.sync.clone();
        note.child(
            div()
                .flex_1()
                .min_w_0()
                .child(tr::blocking::dm_blocked(name(blocked))),
        )
        .child(
            Button::new("unblock")
                .outline()
                .small()
                .label(tr::blocking::unblock())
                .on_click(move |_, window, cx| set_blocked(&sync, blocked, false, window, cx)),
        )
        .into_any_element()
    }
}
