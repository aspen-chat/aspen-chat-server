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
//!
//! Where one pane fills the window (a phone), the call is pages swiped between rather than a list
//! that scrolls (`calls::pages`): each shared screen a page of its own, and the people
//! [`TILES_PER_PAGE`] to a page, in a grid they fill, a camera cropped to its cell with the name
//! and marks over its foot. The call bar holds the files there, and on a phone or tablet
//! (`files::on_the_bar`).

use super::pages::{Pages, TILES_PER_PAGE};
use super::participants::{Ring, mark, ringed};
#[cfg(calls)]
use super::video::Picture;
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use crate::layout::in_grid;
use crate::motion;
use crate::person_chip::name_in;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::user_muted;
use aspen_client_core::store::VoiceParticipantState;
use aspen_client_core::sync::Sync;
use aspen_client_core::voice_list::{CALL_TILES_LIMIT, tiled_participants};
use aspen_wire::{ChannelId, CommunityId, UserId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(calls)]
use std::collections::HashMap;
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
    let paged = !crate::layout::medium_window(window);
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
                ringing_tile(sync, user, community, paged, cx),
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
                    paged,
                    window,
                    cx,
                ),
                _ => tile(
                    sync,
                    #[cfg(calls)]
                    calls,
                    participant,
                    community,
                    paged,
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
    // On one pane the call bar under the call leaves it, a DM's too (`PagedCall`).
    #[cfg(calls)]
    let leave_in_bar = bar.is_some() && (paged || !dm);
    #[cfg(calls)]
    let in_this_call = {
        let held = calls.read(cx);
        held.channel() == Some(channel) && super::live::connected(held.state().status)
    };
    #[cfg(calls)]
    let measured = super::links::Tiles::default();
    #[cfg(calls)]
    let mut links = if in_this_call {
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
    if paged {
        #[cfg(calls)]
        let screens = screen_pages(&video, calls, community, sync, window, cx);
        #[cfg(not(calls))]
        let screens: Vec<AnyElement> = Vec::new();
        let mut people = tiles.into_iter().chain(rung).peekable();
        let mut pages = screens;
        let first_people = pages.len();
        while people.peek().is_some() {
            let shown: Vec<AnyElement> = people.by_ref().take(TILES_PER_PAGE).collect();
            // The transfers under way are drawn over the first page of people, whose tiles are
            // measured for them.
            #[cfg(calls)]
            let grid = if pages.len() == first_people {
                let users = tiled.iter().copied().take(TILES_PER_PAGE).collect();
                div()
                    .relative()
                    .size_full()
                    .child(people_grid(
                        div().on_children_prepainted(measured.measure(users)),
                        shown,
                    ))
                    .children(links.take())
                    .into_any_element()
            } else {
                people_grid(div(), shown).into_any_element()
            };
            #[cfg(not(calls))]
            let grid = people_grid(div(), shown).into_any_element();
            pages.push(grid);
        }
        #[cfg(not(calls))]
        let _ = (first_people, tiled);
        let more = (more > 0).then(|| {
            div()
                .px_3()
                .text_center()
                .text_sm()
                .text_color(tokens.ink_muted)
                .child(tr::voice::more_participants(more as u64))
                .into_any_element()
        });
        let shown = if pages.is_empty() {
            nobody_here(cx)
        } else {
            Pages::new(pages, more).into_any_element()
        };
        let screen = v_flex()
            .id("voice-screen")
            .flex_1()
            .min_h_0()
            .bg(tokens.surface);
        #[cfg(calls)]
        let screen = {
            let screen = match full_screen_key {
                Some(listener) => screen.on_key_down(listener),
                None => screen,
            };
            let notices: Vec<AnyElement> = unplayable(&video, community, sync, cx)
                .into_iter()
                .collect();
            let action = actions(sync, calls, channel, &join, leave_in_bar, cx);
            screen
                .when(!notices.is_empty(), |screen| {
                    screen.child(v_flex().px_4().pt_4().gap_4().children(notices))
                })
                .child(shown)
                .children(action.map(|action| h_flex().justify_center().p_4().child(action)))
        };
        #[cfg(not(calls))]
        let screen = {
            let _ = dm;
            screen.child(shown)
        };
        return match bar {
            Some(bar) => v_flex()
                .flex_1()
                .min_h_0()
                .child(screen)
                .child(bar)
                .into_any_element(),
            None => screen.into_any_element(),
        };
    }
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
            nobody_here(cx)
        } else {
            let row = h_flex().flex_row_dir(cx);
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
                screen.children(if in_this_call && !super::files::on_the_bar(window) {
                    super::files::panel(sync, calls, true, cx)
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
            // Pages have no height of their own to take, so on one pane the call takes all it may.
            .map(|call| {
                if crate::layout::medium_window(window) {
                    call.max_h(relative(0.55))
                } else {
                    call.h(relative(0.55))
                }
            })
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

/// What the call shows while nobody is in it and nobody is rung.
fn nobody_here(cx: &App) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_color(cx.tokens().ink_muted)
        .child(tr::voice::nobody_here())
        .into_any_element()
}

/// A page of people, `row` laid out as a grid their tiles fill: one or two one above the other,
/// three or four two by two.
fn people_grid(row: Div, shown: Vec<AnyElement>) -> impl IntoElement {
    let (columns, rows) = match shown.len() {
        1 => (1, 1),
        2 => (1, 2),
        _ => (2, 2),
    };
    row.id("voice-tiles")
        .role(Role::List)
        .aria_label(tr::voice::participants_label())
        .grid()
        .grid_cols(columns)
        .grid_rows(rows)
        .gap(px(TILE_GAP))
        .size_full()
        .children(in_grid(shown, columns))
        .test_support()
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
            .icon(Icon::PhoneDisconnect.sized(18.))
            .label(tr::voice::leave_call_button())
            .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.leave(cx)))
    } else if super::may_join(sync, channel) {
        Button::new("voice-join")
            .primary()
            .large()
            .icon(Icon::Phone.sized(18.))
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
    own_camera: Option<Picture>,
    me: Option<UserId>,
    cameras: HashMap<UserId, Picture>,
    /// The screens shared, the user's own first (`None`), each with its picture once one has
    /// arrived.
    screens: Vec<(Option<UserId>, Option<Picture>)>,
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
    fn camera(&self, _user: UserId) -> Option<std::convert::Infallible> {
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
    fn large(&self) -> Option<&(Option<UserId>, Option<Picture>)> {
        let large = self.large?;
        self.screens.iter().find(|(user, _)| *user == large)
    }

    fn camera(&self, user: UserId) -> Option<Picture> {
        if self.me == Some(user) {
            return self.own_camera.clone();
        }
        self.cameras.get(&user).cloned()
    }
}

/// The shared screens: the focused one large, and every one as a thumbnail to focus it by while
/// there are several.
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
    let focused = video.large()?;
    let thumbnails = (video.screens.len() > 1).then(|| {
        let row = h_flex()
            .flex_row_dir(cx)
            .id("voice-screen-thumbnails")
            .gap_2();
        #[expect(
            clippy::disallowed_methods,
            reason = "a row of buttons, each a stop of its own"
        )]
        let row = row.overflow_x_scroll();
        row.children(video.screens.iter().map(|(user, shown)| {
            let calls = calls.clone();
            let user = *user;
            let selected = user == focused.0;
            let label = screen_label(user, community, sync);
            div()
                .id(ElementId::Name(
                    format!("voice-screen-pick-{}", screen_key(user)).into(),
                ))
                .role(Role::Button)
                .aria_label(label.clone())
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
                .child(
                    screen_picture(
                        video,
                        community,
                        sync,
                        shown,
                        user,
                        format!("voice-screen-thumbnail-{}", screen_key(user)),
                        window,
                    )
                    .test_support(),
                )
        }))
    });
    Some(
        v_flex()
            .id("voice-screens")
            .role(Role::Region)
            .aria_label(tr::voice::screens_label())
            .gap_2()
            .child(
                large_screen(video, calls, community, sync, focused, window, cx)
                    .w_full()
                    .max_h(window.viewport_size().height * FOCUSED_SHARE)
                    .aspect_ratio(16. / 9.),
            )
            .children(thumbnails)
            .into_any_element(),
    )
}

/// Each shared screen as a page of its own, as large as the page lets it be.
#[cfg(calls)]
fn screen_pages(
    video: &Video,
    calls: &Entity<super::live::Calls>,
    community: Option<CommunityId>,
    sync: &Sync,
    window: &Window,
    cx: &App,
) -> Vec<AnyElement> {
    video
        .screens
        .iter()
        .map(|shown| {
            large_screen(video, calls, community, sync, shown, window, cx)
                .size_full()
                .into_any_element()
        })
        .collect()
}

/// How a shared screen is named: the user's own, or whose it is.
#[cfg(calls)]
fn screen_label(user: Option<UserId>, community: Option<CommunityId>, sync: &Sync) -> String {
    match user {
        None => tr::voice::your_screen(),
        Some(user) => tr::voice::users_screen(name_in(user, community, sync)),
    }
}

/// What names a shared screen among elements' ids.
#[cfg(calls)]
fn screen_key(user: Option<UserId>) -> String {
    user.map_or_else(|| "own".to_owned(), |user| user.0.to_string())
}

/// A shared screen's picture, whole within its frame, for the caller to end with
/// `test_support`. A screen the call cannot play says so where its picture would be, rather than
/// stay black; the notice under the screens (`unplayable`) says why and what to do.
#[cfg(calls)]
fn screen_picture(
    video: &Video,
    community: Option<CommunityId>,
    sync: &Sync,
    picture: &Option<Picture>,
    user: Option<UserId>,
    id: String,
    window: &Window,
) -> Stateful<Div> {
    let unplayable_codec = video.unplayable.iter().find_map(|&(owner, which, codec)| {
        (Some(owner) == user && which == Unplayable::Screen).then_some(codec)
    });
    let unplayable = unplayable_codec.zip(user).map(|(codec, user)| {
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
        .role(Role::Image)
        .aria_label(screen_label(user, community, sync))
        .size_full()
        .rounded_lg()
        .overflow_hidden()
        .bg(black())
        .children(
            picture
                .clone()
                .map(|picture| picture.filling(ObjectFit::Contain, inner_radius(window))),
        )
        .children(unplayable)
}

/// A shared screen shown large, `shown` among the video's screens, made full screen by its
/// corner button or a double click; the caller sizes it.
#[cfg(calls)]
fn large_screen(
    video: &Video,
    calls: &Entity<super::live::Calls>,
    community: Option<CommunityId>,
    sync: &Sync,
    shown: &(Option<UserId>, Option<Picture>),
    window: &Window,
    cx: &App,
) -> Div {
    let tokens = cx.tokens();
    let (user, picture) = shown;
    let large = super::live::Expanded::Screen(*user);
    let expanding = calls.clone();
    div()
        .relative()
        .child(
            screen_picture(
                video,
                community,
                sync,
                picture,
                *user,
                format!("voice-screen-{}", screen_key(*user)),
                window,
            )
            // A stop of its own, which a click also focuses, so F reaches the voice screen
            // (`screen`) from it.
            .tab_index(0)
            .aria_description(tr::voice::full_screen_hint())
            .border_2()
            .border_color(transparent_black())
            .focus_visible(|style| style.border_color(tokens.ink))
            .on_click(move |event, _, cx| {
                if event.click_count() == 2 {
                    expanding.update(cx, |calls, cx| calls.expand(Some(large), cx));
                }
            })
            .test_support(),
        )
        .child(corner(
            [expand_button(
                format!("voice-expand-screen-{}", screen_key(*user)),
                calls,
                large,
            )],
            cx,
        ))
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
/// three dots in its top end corner. It `fills` a cell of a page, or is [`TILE`]'s size.
fn tile(
    sync: &Sync,
    #[cfg(calls)] calls: &Entity<super::live::Calls>,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    fills: bool,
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
        .map(|tile| sized(tile, fills))
        .p_3()
        .gap_1()
        .rounded_lg()
        .bg(tokens.surface_raised)
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .child(ringed(
                    avatar(&name, icon, AvatarSize::Lg, sync, cx),
                    participant.speaking,
                    &name,
                    Ring::Tile,
                    cx,
                ))
                .child(marks(sync, participant, name.clone(), false, cx)),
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
/// opens (`ScreenTile`). One that `fills` a cell of a page is the picture alone, cropped to the
/// cell, with the name and marks over its foot.
#[cfg(calls)]
#[expect(
    clippy::too_many_arguments,
    reason = "a tile drawn from the call, the store, and the window"
)]
fn camera_tile(
    sync: &Sync,
    calls: &Entity<super::live::Calls>,
    participant: &VoiceParticipantState,
    community: Option<CommunityId>,
    camera: Picture,
    fills: bool,
    window: &Window,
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
    let frame = camera.size();
    let picture = div()
        .id(ElementId::Name(format!("voice-frame-{}", user.0).into()))
        .relative()
        .w_full()
        .map(|picture| {
            if fills {
                picture.h_full()
            } else {
                picture.aspect_ratio(aspect(frame))
            }
        })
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
                .child(camera.filling(ObjectFit::Cover, inner_radius(window))),
        )
        .child(corner(
            dots.into_iter().chain([expand_button(
                format!("voice-expand-camera-{}", user.0),
                calls,
                Expanded::Camera(user),
            )]),
            cx,
        ))
        .when(fills, |picture| {
            picture.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .px_2()
                    .py_1()
                    .bg(black().opacity(0.6))
                    .text_color(white())
                    .text_sm()
                    .child(marks(sync, participant, name.clone(), true, cx)),
            )
        });
    // The ring lies outside the picture, which clips what it holds, as `ring-4 ring-offset-2`'s
    // shadow lies outside the TypeScript client's.
    let picture = div()
        .relative()
        .w_full()
        .when(fills, |ringed| ringed.flex_1().min_h_0())
        .child(picture)
        .child(speaking_ring(participant.speaking, user, window, cx));
    let tile = v_flex()
        .id(ElementId::Name(format!("voice-tile-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .w_full()
        .gap_1()
        .child(picture)
        .when(!fills, |tile| {
            tile.child(marks(sync, participant, name, false, cx))
        });
    if fills {
        return super::menu::with_participant_menu(
            tile.size_full().min_h_0(),
            sync,
            calls,
            menu_for,
        )
        .into_any_element();
    }
    super::menu::with_participant_menu(tile, sync, calls, menu_for)
        // At its width where the row has room, shrunk to the row's where it has not: a row
        // narrower than a tile's basis gives it a line of its own, which it then fills.
        .flex_basis(camera_width(frame, window.viewport_size().height))
        .flex_shrink(1.)
        .min_w_0()
        .into_any_element()
}

/// The radius of a picture's corners within the 2 pixel border of a frame `rounded_lg`.
#[cfg(calls)]
fn inner_radius(window: &Window) -> Pixels {
    rems(0.5).to_pixels(window.rem_size()) - px(2.)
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

/// `tile` filling a cell of a page, or [`TILE`]'s size.
fn sized<E: Styled>(tile: E, fills: bool) -> E {
    if fills {
        tile.size_full().min_h_0().justify_center()
    } else {
        tile.w(TILE.width).h(TILE.height)
    }
}

/// The ring a camera's picture wears while `user` speaks, a tile's ([`Ring::Tile`]) around the
/// outside of its frame, rounded to match; it fades in and out as they start and stop
/// (`transition-shadow`).
#[cfg(calls)]
fn speaking_ring(speaking: bool, user: UserId, window: &Window, cx: &App) -> AnyElement {
    let color = super::participants::speaking_color(cx);
    let (width, gap) = Ring::Tile.width_and_gap();
    let outset = -(width + gap);
    let radius = rems(0.5).to_pixels(window.rem_size()) + width + gap;
    motion::transitioned(
        SharedString::from(format!("voice-camera-ring-{}", user.0)),
        if speaking { 1. } else { 0. },
        motion::Token::Base,
        move |lit| {
            div()
                .id(ElementId::Name(
                    format!("voice-camera-ring-{}", user.0).into(),
                ))
                .test_support()
                .absolute()
                .top(outset)
                .bottom(outset)
                .left(outset)
                .right(outset)
                .rounded(radius)
                .border(width)
                .border_color(Rgba {
                    a: color.a * lit,
                    ..color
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
    use crate::layout::IconButton as _;
    use gpui_kit::component::Icon as KitIcon;
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    let calls = calls.clone();
    Button::new(ElementId::Name(id.into()))
        .ghost()
        .around(KitIcon::new(Icon::CornersOut).text_color(white()), 18., 6.)
        .accessibility_label(tr::voice::full_screen())
        .tooltip(tr::voice::full_screen())
        .on_click(move |_, _, cx| {
            calls.update(cx, |calls, cx| calls.expand(Some(expanded), cx));
        })
        .into_any_element()
}

/// A person's name and marks, the sidebar's: on hold, muted, deafened, sharing, and blocked or
/// else muted for this user. Under a tile's avatar or picture, the name is centred with the marks
/// on a line under it (`ParticipantTile`'s `Identity` and marks); `over_picture`, they follow it on
/// one line, all but muted for this user in white, as the name is there.
fn marks(
    sync: &Sync,
    participant: &VoiceParticipantState,
    name: String,
    over_picture: bool,
    cx: &App,
) -> Stateful<Div> {
    let tokens = cx.tokens();
    let (faint, sharing) = if over_picture {
        (white().into(), white().into())
    } else {
        (tokens.ink_faint, tokens.accent)
    };
    let user = participant.user;
    let (me, blocked) = {
        let store = sync.store();
        (
            store.me().is_some_and(|me| me.id == user),
            store.silenced(user),
        )
    };
    let muted_for_me = !me && sync.preferences().device(&user_muted(user));
    let name = div().min_w_0().truncate().child(name);
    let (beside, above) = if over_picture {
        (Some(name.flex_1()), None)
    } else {
        (None, Some(name.max_w_full()))
    };
    let line = h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .children(beside)
        .when(participant.held, |line| {
            line.child(mark(Icon::PhonePause, tr::voice::held_mark(), faint))
        })
        .when(participant.muted, |line| {
            line.child(mark(Icon::MicrophoneSlash, tr::voice::muted_mark(), faint))
        })
        .when(participant.deafened, |line| {
            line.child(mark(
                Icon::HeadphonesSlash,
                tr::voice::deafened_mark(),
                faint,
            ))
        })
        .when(participant.sharing_screen, |line| {
            line.child(mark(Icon::Monitor, tr::voice::sharing_mark(), sharing))
        })
        .map(|line| {
            if blocked {
                line.child(mark(Icon::Prohibit, tr::blocking::blocked(), faint))
            } else if muted_for_me {
                line.child(mark(
                    Icon::SpeakerSlash,
                    tr::voice::muted_for_you_mark(),
                    tokens.danger,
                ))
            } else {
                line
            }
        });
    let id = ElementId::Name(format!("voice-marks-{}", user.0).into());
    match above {
        None => line.id(id),
        Some(name) => v_flex()
            .id(id)
            .w_full()
            .items_center()
            .gap_1()
            .child(name)
            .child(line),
    }
}

/// How much a rung person's tile is darkened, as the TypeScript client's `brightness-75`: a
/// veil of black over it, which keeps its text at full opacity where fading it would not.
const RINGING_VEIL: f32 = 0.25;

/// A person a DM's call rings who has not joined: their picture and name, darkened, said to be
/// ringing; it `fills` a cell of a page, as [`tile`] does.
fn ringing_tile(
    sync: &Sync,
    user: UserId,
    community: Option<CommunityId>,
    fills: bool,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let name = name_in(user, community, sync);
    let icon = sync.store().user(user).and_then(|held| held.icon);
    v_flex()
        .id(ElementId::Name(format!("voice-ringing-{}", user.0).into()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .aria_description(tr::voice::ringing())
        .map(|tile| sized(tile, fills))
        .p_3()
        .gap_1()
        .items_center()
        .justify_center()
        .rounded_lg()
        .bg(tokens.surface_raised)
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
