//! A call's screen (`CallStage` in `VoiceScreen.tsx`), in place of a voice channel's history or
//! above a DM's messages: everyone in its call as tiles, up to [`CALL_TILES_LIMIT`] and then how
//! many more, each their picture ringed while they speak, their name, and their marks, then a
//! darkened tile for each person a DM's call still rings (`calls::rings`); and, where this build
//! has calls, Join while the user is not in it and may join it (Join voice), or a red Leave Call
//! while they are in it or joining. Leaving only leaves: nobody can end a call for everyone.
//!
//! While the user is in the call, its video shows too: the shared screens above the tiles, one
//! of them large and the rest as thumbnails to pick from, and each camera in its person's tile
//! in place of their avatar, those with one tiled first. The user's own camera is mirrored, as a
//! mirror shows them. The screens and cameras of people the user silenced (`Store::silenced`)
//! are not shown.

use super::participants::{mark, ringed};
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::person_chip::name_in;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::user_muted;
use aspen_client_core::store::VoiceParticipantState;
use aspen_client_core::sync::Sync;
use aspen_client_core::voice_list::{CALL_TILES_LIMIT, tiled_participants};
use aspen_wire::{ChannelId, CommunityId, UserId};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(calls)]
use std::collections::HashMap;
use std::sync::Arc;
#[cfg(calls)]
use voice_protocol::signal::MediaSource;

/// A tile's size, a camera's picture at 4:3.
const TILE: Size<Pixels> = size(px(200.), px(150.));

/// A shared screen shown large, at most this tall.
#[cfg(calls)]
const FOCUSED_HEIGHT: Pixels = px(480.);

/// A shared screen's thumbnail to pick it by.
#[cfg(calls)]
const THUMBNAIL: Size<Pixels> = size(px(160.), px(90.));

pub fn screen(
    sync: &Sync,
    channel: ChannelId,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    #[cfg(calls)]
    let video = Video::of(sync, calls, channel, cx);
    #[cfg(not(calls))]
    let video = Video;
    let (community, join, shown, more) = {
        let store = sync.store();
        let held = store.channel(channel);
        let community = held.and_then(|held| held.community);
        let name = held.map(|held| held.name.clone()).unwrap_or_default();
        let voice = store.channel_voice(channel);
        let shown: Vec<VoiceParticipantState> = tiled_participants(
            &voice.participants,
            |participant| video.camera(participant.user).is_some(),
            CALL_TILES_LIMIT,
        )
        .into_iter()
        .cloned()
        .collect();
        let more = voice.participants.len() - shown.len();
        // A DM's Join names no channel.
        let join = match held {
            Some(held) if aspen_client_core::notify_rules::is_dm(held) => tr::voice::join_call(),
            Some(_) | None => tr::voice::join(name),
        };
        (community, join, shown, more)
    };
    let rung: Vec<AnyElement> = super::rings::rung(sync, channel)
        .into_iter()
        .map(|user| ringing_tile(sync, user, community, cx))
        .collect();
    let tiles: Vec<AnyElement> = shown
        .iter()
        .map(|participant| {
            let camera = video.camera(participant.user);
            tile(sync, participant, community, camera, cx)
        })
        .collect();
    #[cfg(not(calls))]
    let _ = &join;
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
                screen
                    .children(actions(sync, calls, channel, &join, cx))
                    .children(screens(&video, calls, community, sync, cx))
            }
            #[cfg(not(calls))]
            {
                screen
            }
        })
        .child(if tiles.is_empty() && rung.is_empty() {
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
                .children(rung)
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

/// A DM's call above its messages (`DmCall.tsx`), while one is under way there or the user is in
/// it or joining it: the same screen a voice channel's call shows, no taller than a little over
/// half the pane, so the conversation stays in view. No one moderates it: its people hold no
/// community permission.
pub fn dm_call(
    sync: &Sync,
    channel: ChannelId,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    cx: &App,
) -> Option<AnyElement> {
    #[cfg(calls)]
    let here = calls.read(cx).channel() == Some(channel);
    #[cfg(not(calls))]
    let here = false;
    if !here && sync.store().channel_voice(channel).participants.is_empty() {
        return None;
    }
    let tokens = cx.tokens();
    Some(
        v_flex()
            .id("dm-call")
            .test_support()
            .role(Role::Region)
            .aria_label(tr::voice::dm_call_label())
            .flex_none()
            .max_h(relative(0.55))
            .min_h_0()
            .border_b_1()
            .border_color(tokens.line)
            .child(screen(
                sync,
                channel,
                #[cfg(calls)]
                calls,
                cx,
            ))
            .into_any_element(),
    )
}

/// Leave Call while the user is in this call or joining it, or `join` while they may join it;
/// nothing for someone without Join voice, whom the server would refuse.
#[cfg(calls)]
fn actions(
    sync: &Sync,
    calls: &Entity<super::live::Calls>,
    channel: ChannelId,
    join: &str,
    cx: &App,
) -> Option<AnyElement> {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use voice_client::state::CallStatus;
    let held = calls.read(cx);
    let here = held.channel() == Some(channel) && held.state().status != CallStatus::Failed;
    let calls = calls.clone();
    let button = if here {
        Button::new("voice-leave")
            .danger()
            .icon(Icon::PhoneDisconnect)
            .label(tr::voice::leave_call_button())
            .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.leave(cx)))
    } else if super::may_join(sync, channel) {
        Button::new("voice-join")
            .primary()
            .icon(Icon::Phone)
            .label(join.to_owned())
            .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.join(channel, cx)))
    } else {
        return None;
    };
    Some(h_flex().child(button).into_any_element())
}

/// What of the call's video this screen shows: nothing unless the user is in this call and
/// connected.
#[cfg(calls)]
struct Video {
    /// The user's own camera's picture.
    own_camera: Option<Arc<RenderImage>>,
    me: Option<UserId>,
    cameras: HashMap<UserId, Arc<RenderImage>>,
    /// The screens shared, the user's own first (`None`), each with its picture once one has
    /// arrived.
    screens: Vec<(Option<UserId>, Option<Arc<RenderImage>>)>,
    /// The screen shown large (`Calls::large_screen`).
    large: Option<Option<UserId>>,
}

#[cfg(not(calls))]
struct Video;

#[cfg(not(calls))]
impl Video {
    fn camera(&self, _user: UserId) -> Option<Arc<RenderImage>> {
        None
    }
}

#[cfg(calls)]
impl Video {
    fn of(sync: &Sync, calls: &Entity<super::live::Calls>, channel: ChannelId, cx: &App) -> Video {
        let calls = calls.read(cx);
        let mut video = Video {
            own_camera: None,
            me: None,
            cameras: HashMap::new(),
            screens: Vec::new(),
            large: None,
        };
        if !calls.video_shown() || calls.channel() != Some(channel) {
            return video;
        }
        let store = sync.store();
        video.me = store.me().map(|me| me.id);
        video.own_camera = calls.own_camera();
        video.screens = calls
            .screens_shown()
            .into_iter()
            .map(|user| {
                let picture = match user {
                    None => calls.own_screen(),
                    Some(user) => calls.picture(user.0, MediaSource::Screen),
                };
                (user, picture)
            })
            .collect();
        video.large = calls.large_screen();
        for shown in &calls.state().videos {
            let user = UserId(shown.user);
            if shown.source == MediaSource::Camera
                && !store.silenced(user)
                && let Some(picture) = calls.picture(shown.user, shown.source)
            {
                video.cameras.insert(user, picture);
            }
        }
        video
    }

    fn camera(&self, user: UserId) -> Option<Arc<RenderImage>> {
        if self.me == Some(user) {
            return self.own_camera.clone();
        }
        self.cameras.get(&user).cloned()
    }
}

/// The shared screens: the focused one large, and every one as a thumbnail to focus it by
/// while there are several.
#[cfg(calls)]
fn screens(
    video: &Video,
    calls: &Entity<super::live::Calls>,
    community: Option<CommunityId>,
    sync: &Sync,
    cx: &App,
) -> Option<AnyElement> {
    let tokens = cx.tokens();
    let focused = video
        .screens
        .iter()
        .find(|(user, _)| Some(*user) == video.large)?;
    let label = |user: Option<UserId>| match user {
        None => tr::voice::your_screen(),
        Some(user) => tr::voice::users_screen(name_in(user, community, sync)),
    };
    let picture = |picture: &Option<Arc<RenderImage>>, id: String, label: String| {
        div()
            .id(ElementId::Name(id.into()))
            .test_support()
            .role(Role::Image)
            .aria_label(label)
            .size_full()
            .rounded_lg()
            .overflow_hidden()
            .bg(black())
            .children(
                picture
                    .clone()
                    .map(|picture| img(picture).size_full().object_fit(ObjectFit::Contain)),
            )
    };
    let key =
        |user: Option<UserId>| user.map_or_else(|| "own".to_owned(), |user| user.0.to_string());
    let thumbnails = (video.screens.len() > 1).then(|| {
        h_flex()
            .id("voice-screen-thumbnails")
            .gap_2()
            .overflow_x_scroll()
            .children(video.screens.iter().map(|(user, shown)| {
                let calls = calls.clone();
                let user = *user;
                let selected = user == focused.0;
                div()
                    .id(ElementId::Name(
                        format!("voice-screen-pick-{}", key(user)).into(),
                    ))
                    .role(Role::Button)
                    .aria_label(label(user))
                    .aria_selected(selected)
                    .flex_none()
                    .w(THUMBNAIL.width)
                    .h(THUMBNAIL.height)
                    .rounded_lg()
                    .border_2()
                    .border_color(if selected { tokens.accent } else { tokens.line })
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        calls.update(cx, |calls, cx| calls.focus_screen(user, cx));
                    })
                    .child(picture(
                        shown,
                        format!("voice-screen-thumbnail-{}", key(user)),
                        label(user),
                    ))
            }))
    });
    Some(
        v_flex()
            .id("voice-screens")
            .role(Role::Region)
            .aria_label(tr::voice::screens_label())
            .gap_2()
            .child(div().w_full().h(FOCUSED_HEIGHT).child(picture(
                &focused.1,
                format!("voice-screen-{}", key(focused.0)),
                label(focused.0),
            )))
            .children(thumbnails)
            .into_any_element(),
    )
}

/// A person's tile: their camera's picture, filling the tile, while it shows, else their
/// avatar, ringed while they speak; and under it their name and marks, the sidebar's: on hold,
/// muted, deafened, sharing, and blocked or else muted for this user.
fn tile(
    sync: &Sync,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    camera: Option<Arc<RenderImage>>,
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
            store.blocked(user),
        )
    };
    let muted_for_me = !me && sync.preferences().device(&user_muted(user));
    let picture = match camera {
        Some(camera) => div()
            .id(ElementId::Name(format!("voice-camera-{}", user.0).into()))
            .test_support()
            .role(Role::Image)
            .aria_label(tr::voice::users_camera(name.clone()))
            .flex_1()
            .min_h_0()
            .rounded_md()
            .overflow_hidden()
            .child(img(camera).size_full().object_fit(ObjectFit::Cover))
            .into_any_element(),
        None => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(ringed(
                avatar(&name, icon, AvatarSize::Lg, sync, cx),
                participant.speaking,
                &name,
                cx,
            ))
            .into_any_element(),
    };
    v_flex()
        .id(ElementId::Name(format!("voice-tile-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .w(TILE.width)
        .h(TILE.height)
        .p_3()
        .gap_1()
        .rounded_lg()
        .bg(tokens.surface_sunken)
        .border_1()
        .border_color(if participant.speaking {
            tokens.online
        } else {
            tokens.line
        })
        .child(picture)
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
                })
                .map(|line| {
                    if blocked {
                        line.child(mark(
                            Icon::Prohibit,
                            tr::blocking::blocked(),
                            tokens.ink_faint,
                        ))
                    } else if muted_for_me {
                        line.child(mark(
                            Icon::SpeakerSlash,
                            tr::voice::muted_for_you_mark(),
                            tokens.danger,
                        ))
                    } else {
                        line
                    }
                }),
        )
        .into_any_element()
}

/// A person a DM's call rings who has not joined: their picture and name, darkened, said to be
/// ringing.
fn ringing_tile(sync: &Sync, user: UserId, community: Option<CommunityId>, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let name = name_in(user, community, sync);
    let icon = sync.store().user(user).and_then(|held| held.icon);
    v_flex()
        .id(ElementId::Name(format!("voice-ringing-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .aria_description(tr::voice::ringing())
        .w(TILE.width)
        .h(TILE.height)
        .p_3()
        .gap_1()
        .items_center()
        .justify_center()
        .rounded_lg()
        .bg(tokens.surface_sunken)
        .border_1()
        .border_color(tokens.line)
        .opacity(0.6)
        .child(avatar(&name, icon, AvatarSize::Lg, sync, cx))
        .child(div().max_w_full().truncate().text_sm().child(name))
        .into_any_element()
}
