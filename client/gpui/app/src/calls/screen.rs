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
//! are not shown. Then the call's files under the tiles (`calls::files`), a line between the
//! tiles of two people a file moves between (`calls::links`), and, in a voice channel, why the
//! user's screen is not shared at the top. Each tile opens its person's call menu (`calls::menu`)
//! on a right click, and someone else's from three dots in its corner too.

use super::participants::{mark, ringed};
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::motion;
use crate::person_chip::name_in;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::user_muted;
use aspen_client_core::store::VoiceParticipantState;
use aspen_client_core::sync::Sync;
use aspen_client_core::voice_list::{CALL_TILES_LIMIT, tiled_participants};
use aspen_wire::{ChannelId, CommunityId, UserId};
#[cfg(calls)]
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(calls)]
use std::collections::HashMap;
use std::sync::Arc;
#[cfg(calls)]
use voice_protocol::signal::{MediaSource, VideoCodec};

/// A tile's size, where its person's picture shows.
const TILE: Size<Pixels> = size(px(200.), px(150.));

/// The space between tiles, in pixels.
const TILE_GAP: f32 = 12.;

/// How wide a tile showing its person's camera is: four tiles and the gaps between them
/// (`VoiceScreen.tsx`'s `col-span-4`), or the whole row where that does not fit.
#[cfg(calls)]
const CAMERA_TILE_WIDTH: f32 = 4. * 200. + 3. * TILE_GAP;

/// The most of the window's height a camera's picture takes (`ScreenTile`'s `70vh`).
#[cfg(calls)]
const CAMERA_HEIGHT: f32 = 0.7;

/// The most of the window's height a shared screen shown large takes, as the TypeScript
/// client's `max-h-[60vh]`; it is 16:9 within that.
#[cfg(calls)]
const FOCUSED_SHARE: f32 = 0.6;

/// A shared screen's thumbnail to pick it by.
#[cfg(calls)]
const THUMBNAIL: Size<Pixels> = size(px(160.), px(90.));

/// `channel`'s call, `bar` under it: the call bar, given where one pane shows at a time and the
/// sidebar holding it is not beside the call (`CallStage`'s narrow `CallBar`). A voice channel's
/// call given the bar leaves Leave Call to it (`leaveInBar`); a DM's keeps its own.
pub fn screen(
    sync: &Sync,
    channel: ChannelId,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    bar: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    #[cfg(calls)]
    let video = Video::of(sync, calls, channel, cx);
    #[cfg(not(calls))]
    let video = Video;
    let (community, join, shown, more, dm) = {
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
        let dm = held.is_some_and(aspen_client_core::notify_rules::is_dm);
        // A DM's Join names no channel.
        let join = if dm {
            tr::voice::join_call()
        } else {
            tr::voice::join(name)
        };
        (community, join, shown, more, dm)
    };
    let rung: Vec<AnyElement> = super::rings::rung(sync, channel)
        .into_iter()
        .map(|user| {
            motion::appear(
                SharedString::from(format!("voice-tile-appearing-{}", user.0)),
                motion::Appear::Grow,
                ringing_tile(sync, user, community, cx),
                cx,
            )
            .into_any_element()
        })
        .collect();
    // Each tile grows into place as its person joins (`motion-grow`), and keeps its place as
    // their camera comes and goes.
    let tiles: Vec<AnyElement> = shown
        .iter()
        .map(|participant| {
            let camera = video.camera(participant.user);
            let drawn = match camera {
                #[cfg(calls)]
                Some(camera) => camera_tile(
                    sync,
                    calls,
                    participant,
                    community,
                    camera,
                    window.viewport_size().height,
                    cx,
                ),
                _ => tile(
                    sync,
                    #[cfg(calls)]
                    calls,
                    participant,
                    community,
                    cx,
                ),
            };
            motion::appear(
                SharedString::from(format!("voice-tile-appearing-{}", participant.user.0)),
                motion::Appear::Grow,
                drawn,
                cx,
            )
            .into_any_element()
        })
        .collect();
    #[cfg(not(calls))]
    let _ = &join;
    #[cfg(calls)]
    let leave_in_bar = bar.is_some() && !dm;
    #[cfg(calls)]
    let in_this_call = {
        let held = calls.read(cx);
        held.channel() == Some(channel) && super::live::connected(held.state().status)
    };
    #[cfg(calls)]
    let measured = super::links::Tiles::default();
    #[cfg(calls)]
    let links = if in_this_call {
        super::links::overlay(sync, &calls.read(cx).files().links, &measured, cx)
    } else {
        None
    };
    let tiled: Vec<uuid::Uuid> = shown.iter().map(|participant| participant.user.0).collect();
    #[cfg(calls)]
    let full_screen_key = video.large().map(|(user, _)| {
        let calls = calls.clone();
        let large = super::live::Expanded::Screen(*user);
        move |event: &KeyDownEvent, _: &mut Window, cx: &mut App| {
            if super::full_screen::is_full_screen_key(event) {
                cx.stop_propagation();
                calls.update(cx, |calls, cx| calls.expand(Some(large), cx));
            }
        }
    });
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
                // F, wherever focus is on the screen, makes the large shared screen full screen.
                let screen = match full_screen_key {
                    Some(listener) => screen.on_key_down(listener),
                    None => screen,
                };
                // A share started from the voice channel's header fails under it; a DM's call
                // shares from the call bar alone, which says so itself.
                let share_problem = (in_this_call && !dm)
                    .then(|| super::bar::share_problem(calls, cx))
                    .flatten();
                screen
                    .children(share_problem)
                    .children(actions(sync, calls, channel, &join, leave_in_bar, cx))
                    .children(screens(&video, calls, community, sync, window, cx))
                    .children(unplayable(&video, community, sync, cx))
            }
            #[cfg(not(calls))]
            {
                let _ = (window, dm);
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
            let row = h_flex();
            #[cfg(calls)]
            let row = row.on_children_prepainted(measured.measure(tiled));
            #[cfg(not(calls))]
            let _ = tiled;
            div()
                .relative()
                .child(
                    row.id("voice-tiles")
                        .test_support()
                        .role(Role::List)
                        .aria_label(tr::voice::participants_label())
                        .flex_wrap()
                        .justify_center()
                        .gap(px(TILE_GAP))
                        .children(tiles)
                        .children(rung),
                )
                .map(|tiles| {
                    #[cfg(calls)]
                    {
                        tiles.children(links)
                    }
                    #[cfg(not(calls))]
                    {
                        tiles
                    }
                })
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
        .map(|screen| {
            #[cfg(calls)]
            {
                screen.children(if in_this_call {
                    super::files::panel(sync, calls, cx)
                } else {
                    None
                })
            }
            #[cfg(not(calls))]
            {
                screen
            }
        })
        .map(|screen| match bar {
            Some(bar) => v_flex()
                .flex_1()
                .min_h_0()
                .child(screen)
                .child(bar)
                .into_any_element(),
            None => screen.into_any_element(),
        })
}

/// A DM's call above its messages (`DmCall.tsx`), while one is under way there or the user is in
/// it or joining it: the same screen a voice channel's call shows, no taller than a little over
/// half the pane, so the conversation stays in view, with `bar` under it as [`screen`] says. No
/// one moderates it: its people hold no community permission.
pub fn dm_call(
    sync: &Sync,
    channel: ChannelId,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    bar: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    #[cfg(calls)]
    let here = calls.read(cx).channel() == Some(channel);
    #[cfg(not(calls))]
    let here = false;
    if !here && bar.is_none() && sync.store().channel_voice(channel).participants.is_empty() {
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
                bar,
                window,
                cx,
            ))
            .into_any_element(),
    )
}

/// Leave Call while the user is in this call or joining it, unless `leave_in_bar` leaves it to
/// the call bar under the call, or `join` while they may join it; nothing for someone without
/// Join voice, whom the server would refuse.
#[cfg(calls)]
fn actions(
    sync: &Sync,
    calls: &Entity<super::live::Calls>,
    channel: ChannelId,
    join: &str,
    leave_in_bar: bool,
    cx: &App,
) -> Option<AnyElement> {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use voice_client::state::CallStatus;
    let held = calls.read(cx);
    let underway = match held.state().status {
        CallStatus::Idle | CallStatus::Joining | CallStatus::Connected | CallStatus::Rejoining => {
            true
        }
        CallStatus::Failed => false,
    };
    let here = held.channel() == Some(channel) && underway;
    let calls = calls.clone();
    let button = if here {
        if leave_in_bar {
            return None;
        }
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
    /// The videos watched that the server sends none of, since this call's connection did not
    /// accept their codec (`RemoteVideo::unplayable`): whose, whether a screen, and the codec.
    unplayable: Vec<(UserId, Unplayable, VideoCodec)>,
}

/// Which of someone's videos the call cannot play.
#[cfg(calls)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unplayable {
    Camera,
    Screen,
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
            unplayable: Vec::new(),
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
            if let Some(codec) = shown.unplayable
                && !store.silenced(user)
            {
                let which = match shown.source {
                    MediaSource::Camera => Some(Unplayable::Camera),
                    MediaSource::Screen => Some(Unplayable::Screen),
                    // A video section carries a camera or a screen alone.
                    MediaSource::Microphone | MediaSource::ScreenAudio => None,
                };
                video
                    .unplayable
                    .extend(which.map(|which| (user, which, codec)));
            }
            if shown.source == MediaSource::Camera
                && !store.silenced(user)
                && let Some(picture) = calls.picture(shown.user, shown.source)
            {
                video.cameras.insert(user, picture);
            }
        }
        video
    }

    /// The screen shown large and its picture, while it is among those shared.
    fn large(&self) -> Option<&(Option<UserId>, Option<Arc<RenderImage>>)> {
        let large = self.large?;
        self.screens.iter().find(|(user, _)| *user == large)
    }

    fn camera(&self, user: UserId) -> Option<Arc<RenderImage>> {
        if self.me == Some(user) {
            return self.own_camera.clone();
        }
        self.cameras.get(&user).cloned()
    }
}

/// The shared screens: the focused one large, made full screen by its corner button or a double
/// click, and every one as a thumbnail to focus it by while there are several.
#[cfg(calls)]
fn screens(
    video: &Video,
    calls: &Entity<super::live::Calls>,
    community: Option<CommunityId>,
    sync: &Sync,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let tokens = cx.tokens();
    let window_height = window.viewport_size().height;
    let focused = video.large()?;
    let label = |user: Option<UserId>| match user {
        None => tr::voice::your_screen(),
        Some(user) => tr::voice::users_screen(name_in(user, community, sync)),
    };
    // A screen the call cannot play says so where its picture would be, rather than stay black;
    // the notice under the screens (`unplayable`) says why and what to do.
    let unplayable_codec = |user: Option<UserId>| {
        video.unplayable.iter().find_map(|&(owner, which, codec)| {
            (Some(owner) == user && which == Unplayable::Screen).then_some(codec)
        })
    };
    let picture =
        |picture: &Option<Arc<RenderImage>>, user: Option<UserId>, id: String, label: String| {
            let unplayable = unplayable_codec(user).zip(user).map(|(codec, user)| {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .text_center()
                    .text_sm()
                    .text_color(white())
                    .child(tr::voice::unplayable_screen(
                        name_in(user, community, sync),
                        codec_name(codec),
                    ))
            });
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
                .children(unplayable)
        };
    let key =
        |user: Option<UserId>| user.map_or_else(|| "own".to_owned(), |user| user.0.to_string());
    let thumbnails = (video.screens.len() > 1).then(|| {
        let row = h_flex().id("voice-screen-thumbnails").gap_2();
        #[expect(
            clippy::disallowed_methods,
            reason = "a row of buttons, each a stop of its own"
        )]
        let row = row.overflow_x_scroll();
        row.children(video.screens.iter().map(|(user, shown)| {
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
                // A stop of its own, where Enter and Space press it as a click does.
                .tab_index(0)
                .focus_visible(|style| style.border_color(tokens.ink))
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
                    user,
                    format!("voice-screen-thumbnail-{}", key(user)),
                    label(user),
                ))
        }))
    });
    let large = super::live::Expanded::Screen(focused.0);
    let expanding = calls.clone();
    Some(
        v_flex()
            .id("voice-screens")
            .role(Role::Region)
            .aria_label(tr::voice::screens_label())
            .gap_2()
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_h(window_height * FOCUSED_SHARE)
                    .aspect_ratio(16. / 9.)
                    .child(
                        picture(
                            &focused.1,
                            focused.0,
                            format!("voice-screen-{}", key(focused.0)),
                            label(focused.0),
                        )
                        // A stop of its own, which a click also focuses, so F reaches the voice
                        // screen (`screen`) from it.
                        .tab_index(0)
                        .aria_description(tr::voice::full_screen_hint())
                        .border_2()
                        .border_color(transparent_black())
                        .focus_visible(|style| style.border_color(tokens.ink))
                        .on_click(move |event, _, cx| {
                            if event.click_count() == 2 {
                                expanding.update(cx, |calls, cx| calls.expand(Some(large), cx));
                            }
                        }),
                    )
                    .child(corner(
                        [expand_button(
                            format!("voice-expand-screen-{}", key(focused.0)),
                            calls,
                            large,
                        )],
                        cx,
                    )),
            )
            .children(thumbnails)
            .into_any_element(),
    )
}

/// What the call cannot play of the videos it watches, in place of the pictures that never come:
/// whose each is and the codec it is sent as, and, where one is H.264 and the app can be given
/// OpenH264, the offer of it (`h264::Entry::in_call`).
#[cfg(calls)]
fn unplayable(
    video: &Video,
    community: Option<CommunityId>,
    sync: &Sync,
    cx: &App,
) -> Option<AnyElement> {
    if video.unplayable.is_empty() {
        return None;
    }
    let tokens = cx.tokens();
    let lines = video.unplayable.iter().map(|&(user, which, codec)| {
        let name = name_in(user, community, sync);
        let codec = codec_name(codec);
        let (text, key) = match which {
            Unplayable::Camera => (tr::voice::unplayable_camera(name, codec), "camera"),
            Unplayable::Screen => (tr::voice::unplayable_screen(name, codec), "screen"),
        };
        div()
            .id(ElementId::Name(
                format!("voice-unplayable-{key}-{}", user.0).into(),
            ))
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .text_sm()
            .child(text)
    });
    Some(
        v_flex()
            .id("voice-unplayable")
            .test_support()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_sunken)
            .children(lines)
            .children(h264_offer(video, cx))
            .into_any_element(),
    )
}

/// The offer of OpenH264 where the call cannot play an H.264 video, on the builds that look for
/// it: macOS plays H.264 through VideoToolbox.
#[cfg(calls)]
fn h264_offer(video: &Video, cx: &App) -> Option<impl IntoElement + use<>> {
    #[cfg(target_os = "linux")]
    return video
        .unplayable
        .iter()
        .any(|&(_, _, codec)| codec == VideoCodec::H264)
        .then(|| crate::h264::Entry::in_call(cx))
        .flatten();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (video, cx);
        None::<AnyElement>
    }
}

/// A codec as people who know video name it, which no language translates.
#[cfg(calls)]
fn codec_name(codec: VideoCodec) -> String {
    match codec {
        VideoCodec::Vp8 => "VP8".to_owned(),
        VideoCodec::Vp9 => "VP9".to_owned(),
        VideoCodec::H264 => "H.264".to_owned(),
        VideoCodec::H265 => "H.265".to_owned(),
        VideoCodec::Av1 => "AV1".to_owned(),
        VideoCodec::Other => tr::voice::unknown_codec(),
    }
}

/// A person's tile: their avatar, ringed while they speak, and under it their name and marks;
/// where this build has calls, their call menu on a right click and, for someone else, from
/// three dots in its top end corner.
fn tile(
    sync: &Sync,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let user = participant.user;
    let name = name_in(user, community, sync);
    let icon = sync.store().user(user).and_then(|held| held.icon);
    let tile = v_flex()
        .id(ElementId::Name(format!("voice-tile-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .relative()
        .w(TILE.width)
        .h(TILE.height)
        .p_3()
        .gap_1()
        .rounded_lg()
        .bg(tokens.surface_sunken)
        .border_1()
        .border_color(tokens.line)
        .child(speaking_ring(participant.speaking, px(1.), px(-1.), cx))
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
            marks(sync, participant, name.clone(), cx)
                .text_sm()
                .into_any_element(),
        );
    #[cfg(calls)]
    {
        use super::menu::{Dots, Participant, menu_button, with_participant_menu};
        let participant = Participant::of(sync, participant, community, name);
        let tile = tile.when(!participant.me, |tile| {
            tile.child(
                div()
                    .absolute()
                    .top_1()
                    .inset_e(px(4.), cx)
                    .child(menu_button(
                        SharedString::from(format!("voice-tile-dots-{}", user.0)),
                        sync,
                        calls,
                        participant.clone(),
                        Dots::Plain,
                    )),
            )
        });
        with_participant_menu(tile, sync, calls, participant).into_any_element()
    }
    #[cfg(not(calls))]
    tile.into_any_element()
}

/// A person's tile while their camera shows: the picture in place of their avatar, at the
/// camera's own shape, as wide as [`camera_width`] says, ringed while they speak, with their name
/// and marks under it, and in its top end corner a button making it full screen, as a double
/// click does, after someone else's three dots for their call menu, which a right click also
/// opens (`ScreenTile`).
#[cfg(calls)]
fn camera_tile(
    sync: &Sync,
    calls: &Entity<super::live::Calls>,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    camera: Arc<RenderImage>,
    window_height: Pixels,
    cx: &App,
) -> AnyElement {
    use super::live::Expanded;
    let tokens = cx.tokens();
    let user = participant.user;
    let name = name_in(user, community, sync);
    let expanding = calls.clone();
    let menu_for = super::menu::Participant::of(sync, participant, community, name.clone());
    let dots = (!menu_for.me).then(|| {
        super::menu::menu_button(
            SharedString::from(format!("voice-tile-dots-{}", user.0)),
            sync,
            calls,
            menu_for.clone(),
            super::menu::Dots::OnPicture,
        )
    });
    let frame = camera.size(0);
    let picture = div()
        .id(ElementId::Name(format!("voice-frame-{}", user.0).into()))
        .relative()
        .w_full()
        .aspect_ratio(aspect(frame))
        .rounded_lg()
        .overflow_hidden()
        .bg(black())
        .border_2()
        .border_color(tokens.line)
        .on_click(move |event, _, cx| {
            if event.click_count() == 2 {
                expanding.update(cx, |calls, cx| {
                    calls.expand(Some(Expanded::Camera(user)), cx)
                });
            }
        })
        .child(
            div()
                .id(ElementId::Name(format!("voice-camera-{}", user.0).into()))
                .test_support()
                .role(Role::Image)
                .aria_label(tr::voice::users_camera(name.clone()))
                .when(participant.speaking, |picture| {
                    picture.aria_description(tr::voice::speaking(name.clone()))
                })
                .size_full()
                .child(img(camera).size_full().object_fit(ObjectFit::Cover)),
        )
        .child(corner(
            dots.into_iter().chain([expand_button(
                format!("voice-expand-camera-{}", user.0),
                calls,
                Expanded::Camera(user),
            )]),
            cx,
        ))
        // Over the picture, just inside the border, within which the picture clips what it holds.
        .child(speaking_ring(participant.speaking, px(2.), px(0.), cx));
    let tile = v_flex()
        .id(ElementId::Name(format!("voice-tile-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .w_full()
        .gap_1()
        .child(picture)
        .child(marks(sync, participant, name, cx).text_sm());
    super::menu::with_participant_menu(tile, sync, calls, menu_for)
        // At its width where the row has room, shrunk to the row's where it has not: a row
        // narrower than a tile's basis gives it a line of its own, which it then fills.
        .flex_basis(camera_width(frame, window_height))
        .flex_shrink(1.)
        .min_w_0()
        .into_any_element()
}

/// A frame's width over its height; 16:9, the shape a camera is asked for, for a frame with no
/// size yet.
#[cfg(calls)]
fn aspect(frame: Size<DevicePixels>) -> f32 {
    if frame.width.0 <= 0 || frame.height.0 <= 0 {
        return 16. / 9.;
    }
    frame.width.0 as f32 / frame.height.0 as f32
}

/// How wide a camera's tile is drawn for a picture of `frame`'s shape in a window
/// `window_height` tall: [`CAMERA_TILE_WIDTH`], or narrower where the picture would be taller
/// than [`CAMERA_HEIGHT`] of the window. The row narrows it further where it is narrower still.
#[cfg(calls)]
fn camera_width(frame: Size<DevicePixels>, window_height: Pixels) -> Pixels {
    px(CAMERA_TILE_WIDTH).min(window_height * CAMERA_HEIGHT * aspect(frame))
}

/// The ring a tile wears while its person speaks, `width` wide and `inset` within the tile's
/// outer edge (less than nothing to lie over its border); it fades in and out as they start and
/// stop (`transition-shadow`).
fn speaking_ring(speaking: bool, width: Pixels, inset: Pixels, cx: &App) -> AnyElement {
    let online = cx.tokens().online;
    motion::transitioned(
        "speaking-ring",
        if speaking { 1. } else { 0. },
        motion::Token::Base,
        move |lit| {
            div()
                .absolute()
                .top(inset)
                .bottom(inset)
                .left(inset)
                .right(inset)
                .rounded_lg()
                .border(width)
                .border_color(Rgba {
                    a: online.a * lit,
                    ..online
                })
                .into_any_element()
        },
    )
    .into_any_element()
}

/// Buttons in a picture's top end corner, each on a dark chip so it reads over any picture.
#[cfg(calls)]
fn corner(buttons: impl IntoIterator<Item = AnyElement>, cx: &App) -> impl IntoElement {
    div()
        .absolute()
        .top_2()
        .inset_e(px(8.), cx)
        .flex_row_dir(cx)
        .gap_1()
        .children(buttons.into_iter().map(|button| {
            div()
                .rounded_md()
                .bg(black().opacity(0.6))
                .text_color(white())
                .child(button)
        }))
}

/// The button over a picture that makes it full screen.
#[cfg(calls)]
fn expand_button(
    id: String,
    calls: &Entity<super::live::Calls>,
    expanded: super::live::Expanded,
) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use gpui_kit::component::{Icon as KitIcon, Sizable as _};
    let calls = calls.clone();
    Button::new(ElementId::Name(id.into()))
        .ghost()
        .small()
        .icon(KitIcon::new(Icon::CornersOut).small().text_color(white()))
        .accessibility_label(tr::voice::full_screen())
        .tooltip(tr::voice::full_screen())
        .on_click(move |_, _, cx| {
            calls.update(cx, |calls, cx| calls.expand(Some(expanded), cx));
        })
        .into_any_element()
}

/// A person's name and marks, the sidebar's: on hold, muted, deafened, sharing, and blocked or
/// else muted for this user.
fn marks(
    sync: &Sync,
    participant: &VoiceParticipantState,
    name: String,
    cx: &App,
) -> Stateful<Div> {
    let tokens = cx.tokens();
    let user = participant.user;
    let (me, blocked) = {
        let store = sync.store();
        (
            store.me().is_some_and(|me| me.id == user),
            store.silenced(user),
        )
    };
    let muted_for_me = !me && sync.preferences().device(&user_muted(user));
    h_flex()
        .id(ElementId::Name(format!("voice-marks-{}", user.0).into()))
        .gap_1()
        .items_center()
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
        })
}

/// How much a rung person's tile is darkened, as the TypeScript client's `brightness-75`: a
/// veil of black over it, which keeps its text at full opacity where fading it would not.
const RINGING_VEIL: f32 = 0.25;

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
        .relative()
        .child(avatar(&name, icon, AvatarSize::Lg, sync, cx))
        .child(div().max_w_full().truncate().text_sm().child(name))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_lg()
                .bg(black().opacity(RINGING_VEIL)),
        )
        .into_any_element()
}

#[cfg(all(test, calls))]
mod tests {
    use super::{CAMERA_TILE_WIDTH, camera_width};
    use gpui_kit::{DevicePixels, Pixels, px, size};

    fn width(frame: (i32, i32), window_height: f32) -> Pixels {
        camera_width(
            size(DevicePixels(frame.0), DevicePixels(frame.1)),
            px(window_height),
        )
    }

    fn assert_near(drawn: Pixels, wanted: f32) {
        assert!(
            (drawn - px(wanted)).abs() < px(0.01),
            "{drawn:?}, not {wanted}"
        );
    }

    /// A camera's tile is four tiles wide where its picture is no taller than 70% of the
    /// window, and narrower, at the camera's own shape, where it would be.
    #[test]
    fn a_camera_tile_is_four_tiles_wide_unless_too_tall() {
        assert_near(width((1920, 1080), 1000.), CAMERA_TILE_WIDTH);
        // 70% of 600 is 420 tall, which a 16:9 picture reaches 746⅔ wide.
        assert_near(width((1920, 1080), 600.), 420. * 16. / 9.);
        // A camera held upright, 9:16: 70% of 1000 is 700 tall, 393¾ wide.
        assert_near(width((1080, 1920), 1000.), 700. * 9. / 16.);
        // A frame with no size yet is taken as 16:9.
        assert_eq!(width((0, 0), 600.), width((1920, 1080), 600.));
    }
}
