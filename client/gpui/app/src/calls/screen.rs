//! A voice channel's screen, in place of a history (`VoiceScreen.tsx`): everyone in its call as
//! tiles, up to [`CALL_TILES_LIMIT`] and then how many more, each their picture ringed while
//! they speak, their name, and their marks; and, where this build has calls, Join while the
//! user is not in it, or a red Leave Call while they are in it or joining. Leaving only leaves:
//! nobody can end a call for everyone.

use super::participants::{mark, ringed};
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::person_chip::name_in;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::store::VoiceParticipantState;
use aspen_client_core::sync::Sync;
use aspen_client_core::voice_list::{CALL_TILES_LIMIT, tiled_participants};
use aspen_wire::{ChannelId, CommunityId};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A tile's size: a camera's picture at 4:3 once cameras show.
const TILE: Size<Pixels> = size(px(200.), px(150.));

pub fn screen(
    sync: &Sync,
    channel: ChannelId,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let (community, name, shown, more) = {
        let store = sync.store();
        let held = store.channel(channel);
        let community = held.and_then(|held| held.community);
        let name = held.map(|held| held.name.clone()).unwrap_or_default();
        let voice = store.channel_voice(channel);
        // No camera is watched yet, so none is tiled first.
        let shown: Vec<VoiceParticipantState> =
            tiled_participants(&voice.participants, |_| false, CALL_TILES_LIMIT)
                .into_iter()
                .cloned()
                .collect();
        let more = voice.participants.len() - shown.len();
        (community, name, shown, more)
    };
    let tiles: Vec<AnyElement> = shown
        .iter()
        .map(|participant| tile(sync, participant, community, cx))
        .collect();
    #[cfg(not(calls))]
    let _ = &name;
    v_flex()
        .id("voice-screen")
        .flex_1()
        .min_h_0()
        .p_4()
        .gap_4()
        .bg(tokens.surface)
        .overflow_y_scroll()
        .map(|screen| {
            #[cfg(calls)]
            {
                screen.child(actions(calls, channel, &name, cx))
            }
            #[cfg(not(calls))]
            {
                screen
            }
        })
        .child(if tiles.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(tokens.ink_muted)
                .child(tr::voice::nobody_here())
                .into_any_element()
        } else {
            h_flex()
                .id("voice-tiles")
                .role(Role::List)
                .aria_label(tr::voice::participants_label())
                .flex_wrap()
                .justify_center()
                .gap_3()
                .children(tiles)
                .into_any_element()
        })
        .when(more > 0, |screen| {
            screen.child(
                div()
                    .text_center()
                    .text_sm()
                    .text_color(tokens.ink_faint)
                    .child(tr::voice::more_participants(more as u64)),
            )
        })
        .into_any_element()
}

/// Join, or Leave Call while the user is in this call or joining it.
#[cfg(calls)]
fn actions(
    calls: &Entity<super::live::Calls>,
    channel: ChannelId,
    name: &str,
    cx: &App,
) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use voice_client::state::CallStatus;
    let held = calls.read(cx);
    let here = held.channel() == Some(channel) && held.state().status != CallStatus::Failed;
    let calls = calls.clone();
    h_flex()
        .child(if here {
            Button::new("voice-leave")
                .danger()
                .icon(Icon::PhoneDisconnect)
                .label(tr::voice::leave_call_button())
                .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.leave(cx)))
        } else {
            Button::new("voice-join")
                .primary()
                .icon(Icon::Phone)
                .label(tr::voice::join(name))
                .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.join(channel, cx)))
        })
        .into_any_element()
}

fn tile(
    sync: &Sync,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let user = participant.user;
    let name = name_in(user, community, sync);
    let icon = sync.store().user(user).and_then(|held| held.icon);
    v_flex()
        .id(ElementId::Name(format!("voice-tile-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .w(TILE.width)
        .h(TILE.height)
        .p_3()
        .rounded_lg()
        .bg(tokens.surface_sunken)
        .border_1()
        .border_color(if participant.speaking {
            tokens.online
        } else {
            tokens.line
        })
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(ringed(
                    avatar(&name, icon, AvatarSize::Lg, sync, cx),
                    participant.speaking,
                    &name,
                    cx,
                )),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .text_sm()
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(participant.held, |line| {
                    line.child(mark(
                        Icon::PhonePause,
                        tr::voice::held_mark(),
                        tokens.ink_faint,
                    ))
                })
                .when(participant.muted, |line| {
                    line.child(mark(
                        Icon::MicrophoneSlash,
                        tr::voice::muted_mark(),
                        tokens.ink_faint,
                    ))
                })
                .when(participant.deafened, |line| {
                    line.child(mark(
                        Icon::HeadphonesSlash,
                        tr::voice::deafened_mark(),
                        tokens.ink_faint,
                    ))
                })
                .when(participant.sharing_screen, |line| {
                    line.child(mark(
                        Icon::Monitor,
                        tr::voice::sharing_mark(),
                        tokens.accent,
                    ))
                }),
        )
        .into_any_element()
}
