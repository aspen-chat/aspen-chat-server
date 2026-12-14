//! The colours names and role tags are drawn in (`nameColor.ts`): a role's hue, made legible on
//! the scheme being drawn ([`hue_colors`]), and nothing at all while this device has name
//! colours turned off ([`NAME_COLORS`]).

use crate::theme::{Look, Scheme};
use aspen_client_core::name_colors::{Rgb, hue_colors, name_hue_of};
use aspen_client_core::preferences::NAME_COLORS;
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::{App, Hsla};

/// `rgb` as GPUI draws it.
pub fn drawn(rgb: Rgb) -> Hsla {
    gpui_kit::rgb(rgb.packed()).into()
}

/// The colour of HSV hue `hue` on the scheme being drawn, whatever this device's name colours.
pub fn hue_color(hue: i16, cx: &App) -> Hsla {
    let colors = hue_colors(i32::from(hue));
    drawn(match cx.global::<Look>().scheme {
        Scheme::Light => colors.light,
        Scheme::Dark => colors.dark,
    })
}

/// The colour `user`'s name is drawn in where `community` is (`None` in a DM or anywhere else
/// outside a community), or `None` to draw it as the text around it is. A deployment role's
/// colour shows everywhere; a community role's only within its community.
pub fn name_color(
    sync: &Sync,
    user: UserId,
    community: Option<CommunityId>,
    cx: &App,
) -> Option<Hsla> {
    if !sync.preferences().device(&NAME_COLORS) {
        return None;
    }
    let store = sync.store();
    let person = store.user(user);
    let hue = match community {
        None => name_hue_of(person, &[], &[]),
        Some(community) => name_hue_of(
            person,
            &store.roles(community),
            store.member_roles(community, user).unwrap_or_default(),
        ),
    };
    hue.map(|hue| hue_color(hue, cx))
}

/// The colour a role of hue `hue` is drawn in, as in a tag of it, or `None` for none.
pub fn role_color(sync: &Sync, hue: Option<i16>, cx: &App) -> Option<Hsla> {
    let hue = hue.filter(|_| sync.preferences().device(&NAME_COLORS))?;
    Some(hue_color(hue, cx))
}
