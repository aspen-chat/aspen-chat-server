//! A person named inside a line of the app's own text as a chip (`UserMention` with `chip` in
//! `Mention.tsx`): "@" and the name they go by where they are seen (their nickname in a
//! community), in their name's colour, which opens their card when pressed and their menu when
//! right-clicked.

use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::*;

use crate::named_menu::NamedContextMenu as _;
use crate::profile_card::{self, Place};
use crate::theme::ActiveTokens as _;
use crate::waiting;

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

/// Whether the record of `user` is still on its way: neither held nor refused. What names them
/// shows a skeleton meanwhile, and "unknown" only once the server says so (`useUserLoading`).
pub fn on_the_way(user: UserId, store: &RecordStore) -> bool {
    store.user(user).is_none() && !store.missing(Missing::User(user))
}

/// What stands where a person's name will, while they are [`on_the_way`] (`PersonName`).
pub fn name_on_the_way(id: impl Into<ElementId>) -> AnyElement {
    waiting::loading(id)
        .flex_none()
        .child(waiting::skeleton().h(px(14.)).w(px(96.)))
        .into_any_element()
}

/// `user` as a chip, `id` unique among what its view draws, named as they are seen at `place`,
/// where their card opens too.
pub fn person_chip(
    id: impl Into<ElementId>,
    user: UserId,
    place: Place,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let community = place.community;
    let name = name_in(user, community, sync);
    if on_the_way(user, &sync.store()) {
        return name_on_the_way(id);
    }
    let color = crate::manage::colors::name_color(sync, user, community, cx);
    let menu = crate::person_menu::label(sync, user, place);
    let (sync, menu_sync) = (sync.clone(), sync.clone());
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
        .on_click(move |event, window, cx| {
            profile_card::open(
                &sync,
                user,
                place,
                profile_card::at_click(event),
                window,
                cx,
            )
        })
        .child(format!("@{name}"))
        .named_context_menu(menu, move |popup, window, cx| {
            crate::person_menu::menu(popup, &menu_sync, user, place, window, cx)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::on_the_way;
    use aspen_client_core::store::{Missing, RecordStore};
    use aspen_wire::UserId;
    use std::rc::Rc;

    #[test]
    fn a_person_is_on_the_way_until_the_server_says_there_is_none() {
        let mut store = RecordStore::new(Rc::new(|| 0));
        let user = UserId(uuid::Uuid::nil());
        assert!(on_the_way(user, &store));
        store.mark_missing(Missing::User(user));
        assert!(!on_the_way(user, &store));
    }
}
