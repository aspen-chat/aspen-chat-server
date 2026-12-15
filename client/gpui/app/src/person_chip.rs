//! A person named inside a line of the app's own text as a chip (`UserMention` with `chip` in
//! `Mention.tsx`): "@" and the name they go by where they are seen (their nickname in a
//! community), in their name's colour, which opens their card when pressed.

use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::Missing;
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::*;

use crate::theme::ActiveTokens as _;

/// The name `user` goes by where `community` is (`None` outside a community): their nickname
/// there, else their display name, else their username; "Unknown user" for someone the
/// deployment does not have. Someone not yet held is asked for, and named once they arrive.
pub fn name_in(user: UserId, community: Option<CommunityId>, sync: &Sync) -> String {
    let store = sync.store();
    if let Some(nickname) = community.and_then(|community| store.nickname(community, user)) {
        return nickname.to_owned();
    }
    match store.user(user) {
        Some(held) => shown_name(held).to_owned(),
        None => {
            if !store.missing(Missing::User(user)) {
                sync.ensure_user(user);
            }
            tr::unknown_user()
        }
    }
}

/// `user` as a chip, `id` unique among what its view draws.
pub fn person_chip(
    id: impl Into<ElementId>,
    user: UserId,
    community: Option<CommunityId>,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let name = name_in(user, community, sync);
    let color = crate::manage::colors::name_color(sync, user, community, cx);
    div()
        .id(id)
        .flex_none()
        .px_0p5()
        .rounded_sm()
        .cursor_pointer()
        .bg(tokens.accent_soft)
        .text_color(color.unwrap_or(tokens.accent_strong.into()))
        .font_weight(FontWeight::MEDIUM)
        .hover(|style| style.underline())
        .test_support()
        .role(Role::Button)
        .aria_label(tr::profile::show(&name))
        .tab_index(0)
        .on_click(move |_, window, cx| open_person_card(user, community, window, cx))
        .child(format!("@{name}"))
        .into_any_element()
}

/// Opens `user`'s profile card, as seen in `community`. The app draws no profile card yet, so
/// a press is only logged; whatever draws one opens it here, and every chip opens it.
pub fn open_person_card(user: UserId, community: Option<CommunityId>, _: &mut Window, _: &mut App) {
    log::debug!("the profile card of {user:?} in {community:?} was asked for");
}
