//! Who is in a voice channel's call, under the channel in the sidebar (`VoiceParticipants.tsx`):
//! each person's small picture, ringed in green while they speak, their name, and marks for on
//! hold, muted, deafened, sharing a screen, and muted for this user. Past
//! [`VOICE_LIST_LIMIT`], those who spoke most recently, and how many more there are. A press
//! shows the person's card; where this build has calls, a right click opens their call menu
//! (`menu`), as do the three dots at the end of someone else's row, shown while the pointer is
//! over it or the dots have the keyboard's focus.

use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::motion;
use crate::person_chip::name_in;
use crate::profile_card::{self, Place};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::user_muted;
use aspen_client_core::store::VoiceParticipantState;
use aspen_client_core::sync::Sync;
use aspen_client_core::voice_list::{VOICE_LIST_LIMIT, visible_participants};
use aspen_wire::{ChannelId, CommunityId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{Icon as KitIcon, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// The people in `channel`'s call, or `None` while nobody is in it.
pub fn list(
    sync: &Sync,
    channel: ChannelId,
    community: Option<CommunityId>,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    cx: &App,
) -> Option<AnyElement> {
    let (shown, more) = {
        let store = sync.store();
        let voice = store.channel_voice(channel);
        let shown: Vec<VoiceParticipantState> =
            visible_participants(&voice.participants, VOICE_LIST_LIMIT)
                .into_iter()
                .cloned()
                .collect();
        let more = voice.participants.len() - shown.len();
        (shown, more)
    };
    if shown.is_empty() {
        return None;
    }
    let tokens = cx.tokens();
    let rows: Vec<AnyElement> = shown
        .iter()
        .map(|participant| {
            row(
                sync,
                participant,
                community,
                #[cfg(calls)]
                calls,
                cx,
            )
        })
        .collect();
    Some(
        v_flex()
            .id(ElementId::Name(format!("voice-{}", channel.0).into()))
            .role(Role::List)
            .aria_label(tr::voice::participants_label())
            .mb_1()
            .ms(px(24.), cx)
            .gap_0p5()
            .children(rows)
            .when(more > 0, |list| {
                list.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(tokens.ink_faint)
                        .child(tr::voice::more_participants(more as u64)),
                )
            })
            .into_any_element(),
    )
}

/// The colour of the ring around who speaks: under forced colours the system's highlight, which
/// stands out from the lines drawn in its ink.
pub fn speaking_color(cx: &App) -> Rgba {
    match cx.forced_highlight() {
        Some(highlight) => highlight.into(),
        None => cx.tokens().online,
    }
}

/// How wide a speaking ring is, and the gap between it and the picture.
#[derive(Debug, Clone, Copy)]
pub enum Ring {
    /// A row of the sidebar's (`ring-2 ring-offset-1`).
    Row,
    /// A tile of the call screen's (`ring-4 ring-offset-2`).
    Tile,
}

impl Ring {
    pub(super) fn width_and_gap(self) -> (Pixels, Pixels) {
        match self {
            Ring::Row => (px(2.), px(1.)),
            Ring::Tile => (px(4.), px(2.)),
        }
    }
}

/// A person's picture, ringed while they speak, the ring fading in and out as they start and
/// stop (`transition-shadow`); the ring's room is kept while they do not, so nothing moves as it
/// comes and goes.
pub fn ringed(picture: AnyElement, speaking: bool, name: &str, ring: Ring, cx: &App) -> AnyElement {
    let color = speaking_color(cx);
    let (width, gap) = ring.width_and_gap();
    let label = speaking.then(|| tr::voice::speaking(name));
    motion::transitioned(
        "ring-fade",
        if speaking { 1. } else { 0. },
        motion::Token::Base,
        move |lit| {
            div()
                .id("ring")
                .flex_none()
                .rounded_full()
                .border(width)
                .p(gap)
                .border_color(Rgba {
                    a: color.a * lit,
                    ..color
                })
                .test_support()
                .when_some(label, |ring, label| {
                    ring.role(Role::Image).aria_label(label)
                })
                .child(picture)
                .into_any_element()
        },
    )
    .into_any_element()
}

/// A mark beside a person: `icon` in `color`, named `label`.
pub fn mark(icon: Icon, label: String, color: Rgba) -> AnyElement {
    div()
        .id(SharedString::from(label.clone()))
        .flex_none()
        .test_support()
        .role(Role::Image)
        .aria_label(label)
        .child(KitIcon::new(icon).size(px(14.)).text_color(color))
        .into_any_element()
}

fn row(
    sync: &Sync,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let user = participant.user;
    let name = name_in(user, community, sync);
    let (icon, me, blocked) = {
        let store = sync.store();
        (
            store.user(user).and_then(|held| held.icon),
            store.me().is_some_and(|me| me.id == user),
            store.silenced(user),
        )
    };
    let muted_for_me = !me && sync.preferences().device(&user_muted(user));
    let color = crate::manage::colors::name_color(sync, user, community, cx);
    let place = Place {
        community,
        channel: Some(participant.channel),
    };
    let card_sync = sync.clone();
    // The card opens at the end of the whole row, from the pointer and the keyboard alike, as the
    // web client anchors its `ProfilePopover` to the row with `placement="end"`. The row's bounds
    // are those it was last painted at.
    let placed = Rc::new(Cell::new(Bounds::default()));
    let anchor = placed.clone();
    let person = div()
        .id(ElementId::Name(format!("voice-person-{}", user.0).into()))
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .cursor_pointer()
        .tab_index(0)
        .hover(|style| style.text_color(tokens.ink))
        .focus_visible(|style| style.text_color(tokens.ink).underline())
        .test_support()
        .role(Role::Button)
        .aria_label(tr::profile::show(&name))
        .on_click(move |_, window, cx| {
            profile_card::open_beside_row(&card_sync, user, place, anchor.get(), window, cx)
        })
        .child(ringed(
            avatar(&name, icon, AvatarSize::Sm, sync, cx),
            participant.speaking,
            &name,
            Ring::Row,
            cx,
        ))
        .child(
            div()
                .min_w_0()
                .truncate()
                .when_some(color, |name, color| name.text_color(color))
                .child(name.clone()),
        );
    let group = SharedString::from(format!("voice-row-{}", user.0));
    let row = div()
        .id(ElementId::Name(group.clone()))
        .group(group.clone())
        .relative()
        .child(
            canvas(move |bounds, _, _| placed.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .flex_row_dir(cx)
        .items_center()
        .gap(px(6.))
        .px_2()
        .py_0p5()
        .text_sm()
        .text_color(tokens.ink_muted)
        .test_support()
        .role(Role::ListItem)
        .child(person)
        .when(participant.held, |row| {
            row.child(mark(
                Icon::PhonePause,
                tr::voice::held_mark(),
                tokens.ink_faint,
            ))
        })
        .when(participant.muted, |row| {
            row.child(mark(
                Icon::MicrophoneSlash,
                tr::voice::muted_mark(),
                tokens.ink_faint,
            ))
        })
        .when(participant.deafened, |row| {
            row.child(mark(
                Icon::HeadphonesSlash,
                tr::voice::deafened_mark(),
                tokens.ink_faint,
            ))
        })
        .when(participant.sharing_screen, |row| {
            row.child(mark(
                Icon::Monitor,
                tr::voice::sharing_mark(),
                tokens.accent,
            ))
        })
        .map(|row| {
            if blocked {
                row.child(mark(
                    Icon::Prohibit,
                    tr::blocking::blocked(),
                    tokens.ink_faint,
                ))
            } else if muted_for_me {
                row.child(mark(
                    Icon::SpeakerSlash,
                    tr::voice::muted_for_you_mark(),
                    tokens.danger,
                ))
            } else {
                row
            }
        });
    #[cfg(calls)]
    {
        use super::menu::{Dots, Participant, menu_button, with_participant_menu};
        let participant = Participant::of(sync, participant, community, name);
        let row = row.when(!me, |row| {
            row.child(menu_button(
                SharedString::from(format!("voice-dots-{}", user.0)),
                sync,
                calls,
                participant.clone(),
                Dots::OnHover(group),
            ))
        });
        with_participant_menu(row, sync, calls, participant).into_any_element()
    }
    #[cfg(not(calls))]
    {
        let _ = group;
        row.into_any_element()
    }
}
