//! The colours names and role tags are drawn in (`nameColor.ts`): a role's hue, made legible on
//! the scheme being drawn ([`hue_colors`]), and nothing at all while this device has name
//! colours turned off ([`NAME_COLORS`]).

use crate::theme::{Look, Scheme};
use aspen_client_core::i18n::tr;
use aspen_client_core::name_colors::{Rgb, hue_colors, name_hue_of};
use aspen_client_core::preferences::NAME_COLORS;
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::*;

/// The hue a role is offered when it is first given a colour: a blue.
pub const FIRST_HUE: i16 = 210;

/// `rgb` as GPUI draws it.
pub fn drawn(rgb: Rgb) -> Hsla {
    gpui_kit::rgb(rgb.packed()).into()
}

/// The colour of HSV hue `hue` on the scheme being drawn, whatever this device's name colours:
/// under forced colours, the ink all text is drawn in.
pub fn hue_color(hue: i16, cx: &App) -> Hsla {
    let look = cx.global::<Look>();
    if let Some(forced) = look.forced {
        return forced.ink.into();
    }
    let colors = hue_colors(i32::from(hue));
    drawn(match look.scheme {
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

/// A role's colour (`HuePicker`): whether it has one, and while it does, the hue on `slider` and
/// `sample`, the role's name, drawn in it on each scheme's raised surface, as names are drawn.
/// Checking the box chooses [`FIRST_HUE`] and unchecking it none, each handed to `choose`, which
/// also sets the slider; a hue moved on the slider reaches the owner through the slider's events.
#[allow(clippy::too_many_arguments)]
pub fn hue_picker(
    id: &'static str,
    hue: Option<i16>,
    slider: &Entity<SliderState>,
    sample: String,
    hint: String,
    editable: bool,
    choose: impl Fn(Option<i16>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let look = cx.global::<Look>();
    let previews = hue.map(|hue| {
        let colors = hue_colors(i32::from(hue));
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::roles::hue_label()),
                    )
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(hue.to_string()),
                    ),
            )
            .child(
                Slider::new(slider)
                    .accessibility_label(tr::roles::hue_label())
                    .disabled(!editable),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .children(
                        [(Scheme::Light, colors.light), (Scheme::Dark, colors.dark)].map(
                            |(scheme, rgb)| {
                                let tokens = look.choices.palette.tokens(scheme, look.contrast);
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(tokens.line)
                                    .bg(tokens.surface_raised)
                                    .text_color(drawn(rgb))
                                    .child(sample.clone())
                            },
                        ),
                    ),
            )
    });
    v_flex()
        .gap_2()
        .child(
            Checkbox::new(id)
                .label(tr::roles::color_label())
                .checked(hue.is_some())
                .disabled(!editable)
                .on_click(move |checked: &bool, window, cx| {
                    choose(checked.then_some(FIRST_HUE), window, cx)
                }),
        )
        .child(crate::manage::hint(hint, cx))
        .children(previews)
}
