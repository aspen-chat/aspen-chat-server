//! Who else is typing in a channel, just above its message box (`TypingIndicator`): their names
//! for up to three people and "several people" for more, beside three dots lit in turn. The line
//! is kept whether or not anyone is typing, so the conversation never moves when someone starts
//! or stops. It is no live region: a screen reader announcing every start and stop would talk
//! over the conversation itself.

use crate::foot::TYPING_LINE;
use crate::message_text::BODY;
use aspen_client_core::composer::typing::{SentencePart, sentence};
use aspen_client_core::i18n::{self, Direction};
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::RecordStore;
use aspen_wire::{ChannelId, CommunityId};
use gpui_kit::component::{ActiveTheme, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

/// One turn of the dots, and how far apart they light (`typing-dot`).
const DOTS_TURN: Duration = Duration::from_millis(1200);
const DOT_DELAY: f32 = 240. / 1200.;

/// The line of who is typing in `channel`, named as `community` names them.
pub fn line(
    store: &RecordStore,
    channel: ChannelId,
    community: Option<CommunityId>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let typers = store.typers(channel);
    let parts = sentence(typers.len());
    let line = h_flex()
        .id("typing")
        .h(TYPING_LINE)
        .px_4()
        .items_center()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .text_size(BODY)
        .line_height(TYPING_LINE)
        .text_color(theme.muted_foreground);
    if parts.is_empty() {
        return line.test_support().into_any_element();
    }
    let parts: Vec<(SentencePart, Option<String>)> = parts
        .into_iter()
        .map(|part| {
            let name = match &part {
                SentencePart::Name(at) => typers.get(*at).and_then(|user| {
                    let found = store.user(*user)?;
                    Some(
                        community
                            .and_then(|community| store.nickname(community, *user))
                            .unwrap_or_else(|| shown_name(found))
                            .to_owned(),
                    )
                }),
                SentencePart::Words(_) => None,
            };
            (part, name)
        })
        .collect();
    // Read whole by a screen reader that comes to it, with a name still on its way left out.
    let said: String = parts
        .iter()
        .map(|(part, name)| match part {
            SentencePart::Name(_) => name.as_deref().unwrap_or_default(),
            SentencePart::Words(words) => words.as_str(),
        })
        .collect();
    // When the line runs out of room the names are shortened, never the words between them, so
    // it always says what is happening.
    let pieces = parts.into_iter().map(|(part, name)| match part {
        SentencePart::Name(_) => match name {
            Some(name) => div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(name)
                .into_any_element(),
            // Their record is on its way.
            None => div()
                .flex_none()
                .h(rems(0.75))
                .w(rems(3.))
                .rounded_sm()
                .bg(theme.border)
                .into_any_element(),
        },
        SentencePart::Words(words) => div()
            .flex_none()
            .whitespace_nowrap()
            .child(words)
            .into_any_element(),
    });
    line.role(Role::Label)
        .aria_label(said)
        .child(
            h_flex()
                .min_w_0()
                .items_center()
                .child(dots(cx))
                .children(pieces),
        )
        .test_support()
        .into_any_element()
}

/// Three dots in the accent's colour, lit one after another from the start of the line. They
/// only fade, so they run with motion reduced too.
fn dots(cx: &App) -> impl IntoElement {
    let accent = cx.theme().primary;
    let right_to_left = i18n::shown().direction == Direction::RightToLeft;
    h_flex()
        .flex_none()
        .mr_2()
        .gap(rems(0.15))
        .when(right_to_left, |dots| dots.flex_row_reverse())
        .children((0..3usize).map(move |dot| {
            div()
                .size(rems(0.32))
                .rounded_full()
                .bg(accent)
                .with_animation(
                    ("typing-dot", dot),
                    Animation::new(DOTS_TURN).repeat(),
                    move |dot_element, turn| {
                        dot_element.opacity(lit((turn - dot as f32 * DOT_DELAY).rem_euclid(1.)))
                    },
                )
        }))
}

/// How lit a dot is `turn` of the way through its own turn: dim, rising to full a fifth of the
/// way through, and dim again from nearly halfway (`aspen-dot-light`).
fn lit(turn: f32) -> f32 {
    const DIM: f32 = 0.3;
    if turn < 0.2 {
        DIM + (1. - DIM) * turn / 0.2
    } else if turn < 0.45 {
        1. - (1. - DIM) * (turn - 0.2) / 0.25
    } else {
        DIM
    }
}
