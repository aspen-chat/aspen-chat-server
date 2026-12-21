//! The players of the sounds and videos messages carry (`InlineAudio` and `InlineVideo` in
//! `Attachments.tsx`): their controls and the order they are kept in, over a desktop's player
//! (`native`, `aspen_client_media`'s) or the browser's own (`web`, an `<audio>` or `<video>`).
//!
//! A sound is drawn as its player from the first: its name, which saves it, a mute control and
//! a volume, a play control, its position, and the time played against its length. Drawing it
//! opens its player, which reads only the start of its file, for its length, until it is played.
//! A video is drawn by its poster until it is played, and then plays in the poster's room, its
//! controls along its foot, those its room holds ([`Fitted`]); a press on its picture plays or
//! pauses it. Its full-screen button, or a double click, has the same player fill the window
//! ([`full_screen_layer`], `calls::full_screen`), so it plays on as it goes there and back.
//!
//! Each player starts at the volume last chosen in any (`chosen`), for as long as the app runs. A
//! file the build cannot play, or that cannot be read, is offered as a file to save instead, as the
//! TypeScript client does when the browser cannot play it.
//!
//! A player belongs to the view that drew it, by the view's entity and the attachment: one that
//! scrolls out of the list plays on, as an element the browser keeps does, and goes with its
//! view. One that is neither playing nor drawn for [`IDLE_KEPT`] is let go, and at most
//! [`MOST_KEPT`] are kept, so a long scroll through sounds holds no file and no thread for each.
//! Players tell the app when they change, and while one plays the windows are drawn again each
//! [`TICK`] for its time. A video's pictures are drawn as each platform's `Picture` says.

#[cfg(native_media)]
mod native;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(native_media)]
use native::{File, sets_volume};
#[cfg(target_family = "wasm")]
use web::{File, sets_volume};

use crate::calls::full_screen::Filling;
use crate::files;
use crate::icons::{Icon, Weight};
use crate::media::Media;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::media::Shown;
use aspen_client_core::media::playing::{
    Control, Loudness, Times, Volume, scrub_steps, seconds_at, step_of,
};
use aspen_client_core::preferences::DeviceChoice;
use aspen_wire::AttachmentId;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _, POPUP_PRIORITY};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use web_time::Instant;

/// Whether this build plays sounds and videos in place: where it has a speaker for them.
/// Elsewhere a sound is a file to save, and a video opens in the system's browser.
pub const AVAILABLE: bool = aspen_client_webrtc::AVAILABLE;

/// How often the windows are drawn again while a player plays, for its time and position, as a
/// browser's `timeupdate` comes about four times a second.
const TICK: Duration = Duration::from_millis(250);

/// How long a player neither playing nor drawn is kept.
const IDLE_KEPT: Duration = Duration::from_secs(60);

/// The most players kept at once; past it, those neither playing nor drawn the longest are let
/// go.
const MOST_KEPT: usize = 32;

/// How long the controls of a video full screen stay once the pointer and the keyboard rest while
/// it plays.
const CONTROLS_REST: Duration = Duration::from_secs(3);

/// Over the dialogs and popups a video may be played among, and under its own buttons' tooltips.
const FULL_SCREEN_PRIORITY: usize = POPUP_PRIORITY + 1;

/// The floor of a sound player's width (`min-w-[min(24rem,100%)]`), in rems.
const SOUND_MIN_WIDTH: f32 = 24.;

/// Which player: of this attachment, drawn by this view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    owner: EntityId,
    attachment: AttachmentId,
}

/// The app's players, and the wakes they send when they change.
pub struct Players {
    slots: HashMap<Key, Slot>,
    /// The volume last chosen in any player, which each starts at (`chosenVolume`).
    chosen: f32,
    wake: Wake,
    full: Option<Full>,
}

/// The video filling a window.
struct Full {
    key: Key,
    /// What its controls are drawn with, as in its message.
    id: String,
    title: String,
    window: AnyWindowHandle,
    filling: Filling,
    /// When the pointer or the keyboard last stirred over it.
    stirred: Instant,
}

/// What a player tells the app through that it has changed, from any thread. Many told before the
/// app looks are one.
#[derive(Clone)]
struct Wake {
    tell: mpsc::UnboundedSender<()>,
    /// Whether one has been sent that has not been taken.
    waiting: Arc<AtomicBool>,
}

impl Wake {
    fn wake(&self) {
        if !self.waiting.swap(true, Ordering::AcqRel) {
            let _ = self.tell.unbounded_send(());
        }
    }
}

/// Where a player is, as its controls show it.
struct State {
    status: Status,
    /// How far into the file, in seconds.
    position: f64,
    /// How long the file plays, where known: from its start, or once it has ended.
    duration: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// Not playing, its file read yet or not.
    Paused,
    Playing,
    /// Played to its end.
    Ended,
    /// Its file cannot be read, or this build cannot play it.
    Failed,
}

impl Global for Players {}

/// One player and what its controls hold.
struct Slot {
    owner: AnyWeakEntity,
    file: File,
    volume: Volume,
    /// Where the position's thumb is while it is dragged; the player moves there when it is let
    /// go.
    scrubbing: Option<f64>,
    position: Entity<SliderState>,
    level: Entity<SliderState>,
    /// The focus of a video's full-screen button, which it has again once the video is back in its
    /// message.
    full_screen: FocusHandle,
    /// The steps the position slider was last given, which change when the length is known.
    steps: Option<u32>,
    drawn: Instant,
    _events: [Subscription; 2],
}

impl Players {
    fn install(cx: &mut App) {
        if cx.has_global::<Players>() {
            return;
        }
        let (tell, mut woken) = mpsc::unbounded();
        let waiting = Arc::new(AtomicBool::new(false));
        cx.set_global(Players {
            slots: HashMap::new(),
            chosen: 1.,
            wake: Wake {
                tell,
                waiting: waiting.clone(),
            },
            full: None,
        });
        cx.spawn(async move |cx| {
            loop {
                let playing = cx.update(|cx| cx.global::<Players>().any_playing());
                if playing {
                    let timer = cx.background_executor().timer(TICK);
                    let next = woken.next();
                    if let futures::future::Either::Left((None, _)) =
                        futures::future::select(next, timer).await
                    {
                        break;
                    }
                } else if woken.next().await.is_none() {
                    break;
                }
                waiting.store(false, Ordering::Release);
                cx.update(|cx| {
                    Players::sweep(cx);
                    #[cfg(native_media)]
                    Players::hand_off(cx);
                    cx.refresh_windows();
                });
            }
        })
        .detach();
    }

    fn any_playing(&self) -> bool {
        self.slots
            .values()
            .any(|slot| matches!(slot.file.state().status, Status::Playing))
    }

    /// Lets go of the players whose view is gone, those idle past [`IDLE_KEPT`], and the
    /// longest idle past [`MOST_KEPT`], closing their files.
    fn sweep(cx: &mut App) {
        let now = Instant::now();
        let players = cx.global_mut::<Players>();
        let mut gone: Vec<Key> = Vec::new();
        let mut idle: Vec<(Instant, Key)> = Vec::new();
        for (key, slot) in &players.slots {
            let playing = matches!(slot.file.state().status, Status::Playing);
            if slot.owner.upgrade().is_none() {
                gone.push(*key);
            } else if !playing {
                if now.saturating_duration_since(slot.drawn) > IDLE_KEPT {
                    gone.push(*key);
                } else {
                    idle.push((slot.drawn, *key));
                }
            }
        }
        let over = (players.slots.len() - gone.len()).saturating_sub(MOST_KEPT);
        idle.sort_by_key(|(drawn, _)| *drawn);
        gone.extend(idle.into_iter().take(over).map(|(_, key)| key));
        let gone: Vec<Slot> = gone
            .iter()
            .filter_map(|key| players.slots.remove(key))
            .collect();
        for slot in gone {
            slot.file.close(cx);
        }
    }

    /// Opens `key`'s player where it has none; the log says why one could not be made.
    fn open_once(key: Key, opening: &Opening, cx: &mut App) {
        Players::install(cx);
        if !cx.global::<Players>().slots.contains_key(&key) {
            match Players::open(key, opening, cx) {
                Ok(slot) => {
                    cx.global_mut::<Players>().slots.insert(key, slot);
                    Players::sweep(cx);
                }
                Err(reason) => log::error!("a file has no player: {reason}"),
            }
        }
    }

    fn open(key: Key, opening: &Opening, cx: &mut App) -> Result<Slot, String> {
        let players = cx.global::<Players>();
        let volume = Volume::starting(players.chosen);
        let wake = players.wake.clone();
        let file = File::open(opening, volume.gain(), wake, cx)?;
        if opening.room.is_some() {
            file.play();
        }
        let position = cx.new(|_| SliderState::new().min(0.).max(1.).step(1.));
        let level = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.05)
                .default_value(volume.shown_level())
        });
        let on_position = cx.subscribe(&position, move |_, event: &SliderEvent, cx| {
            let Some(slot) = cx.global_mut::<Players>().slots.get_mut(&key) else {
                return;
            };
            let state = slot.file.state();
            let (Some(duration), Some(steps)) = (state.duration, slot.steps) else {
                return;
            };
            match event {
                SliderEvent::Change(value) => {
                    slot.scrubbing = Some(seconds_at(value.start(), duration, steps));
                }
                SliderEvent::Release(value) => {
                    slot.file.seek(seconds_at(value.start(), duration, steps));
                    slot.scrubbing = None;
                }
            }
            cx.refresh_windows();
        });
        let on_level = cx.subscribe(&level, move |_, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let players = cx.global_mut::<Players>();
            let Some(slot) = players.slots.get_mut(&key) else {
                return;
            };
            slot.volume.set_level(value.start());
            slot.file.set_gain(slot.volume.gain());
            players.chosen = slot.volume.level;
            cx.refresh_windows();
        });
        Ok(Slot {
            owner: opening.owner.clone(),
            file,
            volume,
            scrubbing: None,
            position,
            level,
            full_screen: cx.focus_handle(),
            steps: None,
            drawn: Instant::now(),
            _events: [on_position, on_level],
        })
    }

    /// Plays or pauses `key`'s player, as its control says, starting over once it has ended.
    fn press_play(key: Key, cx: &mut App) {
        if let Some(slot) = cx.global_mut::<Players>().slots.get_mut(&key) {
            match slot.file.state().status {
                Status::Playing => slot.file.pause(),
                Status::Paused | Status::Ended | Status::Failed => {
                    slot.file.play();
                }
            }
        }
        cx.refresh_windows();
    }

    fn press_mute(key: Key, cx: &mut App) {
        let players = cx.global_mut::<Players>();
        let Some(slot) = players.slots.get_mut(&key) else {
            return;
        };
        if let Some(chosen) = slot.volume.toggle_mute() {
            players.chosen = chosen;
        }
        slot.file.set_gain(slot.volume.gain());
        cx.refresh_windows();
    }

    /// Has the video of `controls` fill the window, or takes it back to its message.
    fn press_full_screen(controls: &Controls, window: &mut Window, cx: &mut App) {
        if cx.global::<Players>().full.is_some() {
            Players::leave_full_screen(window, cx);
            return;
        }
        // Its button, wherever in the player it was asked for, so the keyboard comes back there.
        window.focus(&controls.full_screen, cx);
        let mut filling = Filling::default();
        filling.enter(window, cx);
        cx.global_mut::<Players>().full = Some(Full {
            key: controls.key,
            id: controls.id.clone(),
            title: controls.title.clone(),
            window: window.window_handle(),
            filling,
            stirred: Instant::now(),
        });
        cx.refresh_windows();
    }

    fn leave_full_screen(window: &mut Window, cx: &mut App) {
        if full_screen_shown(window, cx)
            && let Some(mut full) = cx.global_mut::<Players>().full.take()
        {
            full.filling.leave(window, cx);
            cx.refresh_windows();
        }
    }

    /// The pointer or the keyboard stirred over the video full screen, whose controls show.
    fn stir(cx: &mut App) {
        if let Some(full) = &mut cx.global_mut::<Players>().full {
            let rested = full.stirred.elapsed() >= CONTROLS_REST;
            full.stirred = Instant::now();
            if rested {
                cx.refresh_windows();
            }
        }
    }
}

/// Whether a video fills `window`.
pub fn full_screen_shown(window: &Window, cx: &App) -> bool {
    cx.try_global::<Players>()
        .and_then(|players| players.full.as_ref())
        .is_some_and(|full| full.window == window.window_handle())
}

/// What the root of a window draws over everything else in it: the video that fills it, with every
/// control along its foot, gone while it plays and nothing stirs. It goes back to its message when
/// the window leaves full screen by itself, and goes with its player.
pub fn full_screen_layer(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    if !full_screen_shown(window, cx) {
        return None;
    }
    let players = cx.global_mut::<Players>();
    let full = players.full.as_mut()?;
    let (key, stirred) = (full.key, full.stirred);
    let (id, title) = (full.id.clone(), full.title.clone());
    let left = full.filling.window_left(window);
    let there = players
        .slots
        .get(&key)
        .is_some_and(|slot| slot.owner.upgrade().is_some());
    let controls = there
        .then(|| Controls::read(key, id, title, window, cx))
        .flatten()
        .filter(|controls| !controls.failed());
    if left || controls.is_none() {
        window.defer(cx, Players::leave_full_screen);
    }
    let controls = controls?;
    let size = window.viewport_size();
    let picture = picture(key, (size.width.into(), size.height.into()), window, cx);
    let playing = matches!(controls.state.status, Status::Playing);
    let rested = playing && stirred.elapsed() >= CONTROLS_REST;
    // Over a window that is not the one in use the pointer is doing something else.
    if rested && window.is_window_active() {
        cx.hide_cursor_until_mouse_moves();
    }
    let fitted = Fitted::in_room(size.width, size.height, window.rem_size());
    let foot = controls.foot(fitted, true, cx);
    let full = cx.global::<Players>().full.as_ref()?;
    let overlay = full
        .filling
        .overlay(
            "video-full-screen",
            controls.title.clone(),
            Players::leave_full_screen,
        )?
        .test_support()
        .on_mouse_move(|_, _, cx| Players::stir(cx))
        // A finger moves no pointer.
        .capture_any_mouse_down(|_, _, cx| Players::stir(cx))
        .capture_key_down(|_, _, cx| Players::stir(cx))
        .children(picture.map(|picture| controls.pressed(picture)))
        // Kept for assistive technology and the keyboard, which bring it back.
        .child(foot.when(rested, |foot| foot.opacity(0.)));
    Some(
        deferred(overlay)
            .with_priority(FULL_SCREEN_PRIORITY)
            .into_any_element(),
    )
}

/// `key`'s picture as it is now, made for `room` in logical pixels and fitted to the whole of its
/// parent; `None` before its first.
fn picture(key: Key, room: (f32, f32), window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let scale = window.scale_factor();
    let room = (
        (room.0 * scale).round() as u32,
        (room.1 * scale).round() as u32,
    );
    let slot = cx.global_mut::<Players>().slots.get_mut(&key)?;
    slot.file.picture(room).draw(window, cx)
}

/// Which of a video's controls its room holds: always play, and then, as it has room, full screen,
/// the position, mute, the times, and the volume, as Chromium keeps those of a `<video>` too small
/// for all of them. What is left out is there full screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fitted {
    full_screen: bool,
    position: bool,
    /// Whether the position has a line of its own, beneath the rest, which are smaller.
    below: bool,
    mute: bool,
    times: bool,
    volume: bool,
}

impl Fitted {
    fn in_room(width: Pixels, height: Pixels, rem: Pixels) -> Fitted {
        let (width, height) = (width / rem, height / rem);
        // A button is 1.5 rems wide where they have a line of their own, and 2 beside the position;
        // the times take up to 7, and the volume 5.
        let whole = width >= 22.;
        Fitted {
            full_screen: width >= 3.75,
            position: whole || height >= 5.,
            below: !whole,
            mute: width >= 5.5,
            times: width >= 13.,
            volume: whole,
        }
    }
}

/// What a player is opened with.
#[derive(Clone)]
struct Opening {
    owner: AnyWeakEntity,
    url: String,
    #[cfg(native_media)]
    mime_type: String,
    /// The speaker its sound plays through.
    output: DeviceChoice,
    /// The room its pictures are drawn in, in device pixels; `None` for a sound. A video plays as
    /// soon as it opens, its poster having been pressed.
    room: Option<(u32, u32)>,
    /// The window it is drawn in.
    #[cfg(native_media)]
    window: AnyWindowHandle,
}

/// What a sound's or a video's player is drawn with.
pub struct Playing {
    /// The view the player belongs to.
    pub owner: AnyWeakEntity,
    pub file: Shown,
    /// The speaker the reader's voice chat plays through, which the player plays through too.
    pub output: DeviceChoice,
    /// The width the message's column gives it, in logical pixels.
    pub column: f32,
    /// What is drawn instead where the file cannot be played: the file to save.
    pub fallback: AnyElement,
}

impl Playing {
    /// Its player's key, while the view it belongs to is there.
    fn key(&self) -> Option<Key> {
        let owner = self.owner.upgrade()?;
        Some(Key {
            owner: owner.entity_id(),
            attachment: self.file.id,
        })
    }

    fn opening(&self, room: Option<(u32, u32)>, _window: &Window) -> Opening {
        Opening {
            #[cfg(native_media)]
            window: _window.window_handle(),
            owner: self.owner.clone(),
            url: self.file.download_url.clone(),
            #[cfg(native_media)]
            mime_type: self.file.mime_type.clone(),
            output: self.output.clone(),
            room,
        }
    }

    /// The attachment's id, which names the elements of its controls.
    fn id(&self) -> String {
        self.file.id.0.to_string()
    }

    /// What the player is called: its description, or else its file's name (`description ??
    /// fileName`).
    fn title(&self) -> String {
        self.file
            .description
            .clone()
            .unwrap_or_else(|| self.file.file_name.clone())
    }
}

/// A player's controls as one frame draws them.
struct Controls {
    key: Key,
    /// The attachment's id, which names the controls' elements.
    id: String,
    title: String,
    state: State,
    /// The position shown: where the reader holds the thumb, or else where the player is.
    shown: f64,
    steps: Option<u32>,
    volume: Volume,
    position: Entity<SliderState>,
    level: Entity<SliderState>,
    full_screen: FocusHandle,
}

impl Controls {
    /// Reads `key`'s player for a frame, moving its sliders to it; `None` where it has no
    /// player. `id` is its attachment's, and `title` what it is called.
    fn read(
        key: Key,
        id: String,
        title: String,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Rc<Controls>> {
        let slot = cx.global_mut::<Players>().slots.get_mut(&key)?;
        slot.drawn = Instant::now();
        let state = slot.file.state();
        let shown = slot.scrubbing.unwrap_or(state.position);
        let steps = scrub_steps(state.duration);
        let steps_changed = slot.steps != steps;
        slot.steps = steps;
        let controls = Controls {
            key,
            id,
            title,
            state,
            shown,
            steps,
            volume: slot.volume,
            position: slot.position.clone(),
            level: slot.level.clone(),
            full_screen: slot.full_screen.clone(),
        };
        controls.follow(steps_changed, window, cx);
        Some(Rc::new(controls))
    }

    fn failed(&self) -> bool {
        matches!(self.state.status, Status::Failed)
    }

    /// Moves the sliders to what the player and the reader's volume say.
    fn follow(&self, steps_changed: bool, window: &mut Window, cx: &mut App) {
        let steps = self.steps.unwrap_or(0);
        let at = self
            .state
            .duration
            .map_or(0., |duration| step_of(self.shown, duration, steps));
        self.position.update(cx, |slider, cx| {
            if steps_changed {
                slider.set_max(steps.max(1) as f32, window, cx);
            }
            let held = slider.value().start();
            // Within a quarter of a step the thumb stays, so it follows the sound without
            // asking for a frame each time the window is drawn; it always reaches either end.
            if (held - at).abs() >= 0.25 || (at == 0.) != (held == 0.) {
                slider.set_value(at, window, cx);
            }
        });
        let level = self.volume.shown_level();
        self.level.update(cx, |slider, cx| {
            if (slider.value().start() - level).abs() > f32::EPSILON {
                slider.set_value(level, window, cx);
            }
        });
    }

    /// Play, pause, or replay, as the player stands.
    fn play_button(&self, cx: &App) -> Button {
        let control = Control::of(
            matches!(self.state.status, Status::Playing),
            matches!(self.state.status, Status::Ended),
        );
        let title = &self.title;
        let (icon, label) = match control {
            Control::Play => (Icon::Play.weight(Weight::Fill), tr::audio::play(title)),
            Control::Pause => (Icon::Pause.weight(Weight::Fill), tr::audio::pause(title)),
            // The arrow turns back against the direction of reading.
            Control::Replay => (
                if LayoutDirection::global(cx).is_rtl() {
                    Icon::ArrowClockwise.weight(Weight::Bold)
                } else {
                    Icon::ArrowCounterClockwise.weight(Weight::Bold)
                },
                tr::audio::replay(title),
            ),
        };
        let key = self.key;
        Button::new(SharedString::from(format!("play-{}", self.id)))
            .icon(icon.sized(16.))
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(move |_, _, cx| Players::press_play(key, cx))
    }

    fn mute_button(&self) -> Button {
        let label = if self.volume.silent() {
            tr::audio::unmute_title(&self.title)
        } else {
            tr::audio::mute_title(&self.title)
        };
        let icon = match self.volume.loudness() {
            Loudness::Silent => Icon::SpeakerSlash,
            Loudness::Low => Icon::SpeakerLow,
            Loudness::High => Icon::SpeakerHigh,
        };
        let key = self.key;
        Button::new(SharedString::from(format!("mute-{}", self.id)))
            .ghost()
            .compact()
            .icon(icon.sized(16.))
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(move |_, _, cx| Players::press_mute(key, cx))
    }

    /// The volume, its bar in `bar` where given, and the theme's otherwise; `None` where it is the
    /// device's alone to set.
    fn volume_slider(&self, bar: Option<Hsla>) -> Option<impl IntoElement> {
        if !sets_volume() {
            return None;
        }
        let percent = (self.volume.shown_level() * 100.).round() as u32;
        Some(
            div().w(rems(5.)).flex_none().child(
                Slider::new(&self.level)
                    .when_some(bar, |slider, bar| slider.bg(bar))
                    .accessibility_label(tr::audio::volume(&self.title))
                    .accessibility_value_text(i18n::percent(percent)),
            ),
        )
    }

    /// The position, which cannot be moved until the length is known (`steps`); its bar in
    /// `bar` where given, and the theme's otherwise.
    fn position_slider(&self, bar: Option<Hsla>) -> impl IntoElement {
        let times = Times::of(self.shown, self.state.duration);
        let read_out = match &times.total {
            Some(total) => tr::audio::position(&times.elapsed, total),
            None => times.elapsed.clone(),
        };
        // The thumb's centre travels to the track's ends, so half of it overhangs each; the
        // margin keeps that half clear of what is beside it.
        div().mx_2().min_w_0().flex_1().child(
            Slider::new(&self.position)
                .when_some(bar, |slider, bar| slider.bg(bar))
                .disabled(self.steps.is_none())
                .accessibility_label(tr::audio::seek(&self.title))
                .accessibility_value_text(read_out),
        )
    }

    /// Has the video fill the window, or, where it does (`full`), takes it back to its message.
    fn full_screen_button(self: &Rc<Self>, full: bool) -> Button {
        let (icon, label) = if full {
            (Icon::CornersIn, tr::voice::exit_full_screen())
        } else {
            (Icon::CornersOut, tr::voice::full_screen())
        };
        let controls = self.clone();
        Button::new(SharedString::from(format!("full-screen-{}", self.id)))
            .ghost()
            .compact()
            .icon(icon)
            .accessibility_label(label.clone())
            .tooltip(label)
            // Full screen the overlay holds the focus that is given back to this one.
            .when(!full, |button| button.track_focus(&self.full_screen))
            .on_click(move |_, window, cx| Players::press_full_screen(&controls, window, cx))
    }

    /// The controls along a video's foot, white over the picture's scrim as the theme's colours
    /// are not: those `fitted` holds, the video filling the window or not (`full`).
    fn foot(self: &Rc<Self>, fitted: Fitted, full: bool, cx: &App) -> Div {
        let white = gpui_kit::white();
        let position = fitted
            .position
            .then(|| self.position_slider(Some(white)).into_any_element());
        let (beside, below) = if fitted.below {
            (None, position)
        } else {
            (position, None)
        };
        let button = |button: Button| {
            button
                .text_color(white)
                .when(fitted.below, |button| button.small())
        };
        let row = h_flex()
            .flex_row_dir(cx)
            .gap_1()
            .items_center()
            .child(button(self.play_button(cx).ghost().compact()))
            .child(match beside {
                Some(position) => position,
                None => div().flex_1().into_any_element(),
            })
            .when(fitted.times, |row| row.child(self.times()))
            .when(fitted.mute, |row| row.child(button(self.mute_button())))
            .when(fitted.volume, |row| {
                row.children(self.volume_slider(Some(white)))
            })
            .when(fitted.full_screen, |row| {
                row.child(button(self.full_screen_button(full)))
            });
        v_flex()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .px(rems(if fitted.below { 0.25 } else { 0.5 }))
            .py_1()
            .bg(gpui_kit::black().opacity(0.6))
            .text_color(white)
            // A press beside its controls is not one on the picture.
            .block_mouse_except_scroll()
            .child(row)
            .children(below.map(|position| h_flex().child(position)))
    }

    /// `picture`, which a press plays or pauses and a double click has fill the window, as a
    /// browser's `<video>` does. Its controls say the same to assistive technology.
    fn pressed(self: &Rc<Self>, picture: AnyElement) -> impl IntoElement + use<> {
        let controls = self.clone();
        div()
            .id(SharedString::from(format!("picture-{}", self.id)))
            .aria_hidden(true)
            .size_full()
            .child(picture)
            .on_click(move |event, window, cx| {
                Players::press_play(controls.key, cx);
                if event.click_count() == 2 {
                    cx.stop_propagation();
                    Players::press_full_screen(&controls, window, cx);
                }
            })
    }

    /// The time played against the length, which the position's slider reads out.
    fn times(&self) -> Div {
        div()
            .flex_none()
            .text_xs()
            .child(Times::of(self.shown, self.state.duration).shown())
    }
}

/// A sound's player (`InlineAudio`): its name, which saves it, a mute control and a volume;
/// then play, the position, and the time played against its length.
#[derive(IntoElement)]
pub struct SoundPlayer(Playing);

impl SoundPlayer {
    pub fn new(playing: Playing) -> Self {
        SoundPlayer(playing)
    }
}

impl RenderOnce for SoundPlayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let playing = self.0;
        let Some(key) = playing.key() else {
            return playing.fallback;
        };
        Players::install(cx);
        let opening = playing.opening(None, window);
        Players::open_once(key, &opening, cx);
        let (id, title) = (playing.id(), playing.title());
        let Some(controls) = Controls::read(key, id, title, window, cx) else {
            return playing.fallback;
        };
        if controls.failed() {
            return playing.fallback;
        }
        let theme = cx.theme();
        let tokens = cx.tokens();
        let file = &playing.file;
        let io = Media::global(cx).io().clone();
        let (url, name) = (file.download_url.clone(), file.file_name.clone());
        let name_link = Button::new(SharedString::from(format!("name-{}", controls.id)))
            .ghost()
            .compact()
            .min_w_0()
            .flex_shrink(1.)
            .icon(Icon::Paperclip.sized(14.))
            .label(file.file_name.clone())
            .tooltip(file.file_name.clone())
            .text_color(theme.link)
            .on_click(move |_, window, cx| {
                files::save_from(&io, url.clone(), name.clone(), window, cx)
            });
        frame(window.rem_size() * SOUND_MIN_WIDTH, playing.column, cx)
            .id(SharedString::from(format!("sound-{}", controls.id)))
            .role(Role::Group)
            .aria_label(controls.title.clone())
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1()
                    .child(name_link)
                    .child(div().flex_1())
                    .child(
                        controls
                            .mute_button()
                            .size(px(24.))
                            .text_color(tokens.ink_muted),
                    )
                    .children(controls.volume_slider(None)),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_2()
                    .items_center()
                    .child(
                        controls
                            .play_button(cx)
                            .primary()
                            .size(rems(2.))
                            .rounded(px(999.)),
                    )
                    .child(controls.position_slider(None))
                    .child(controls.times().text_color(tokens.ink_muted)),
            )
            .test_support()
            .into_any_element()
    }
}

/// A sound's player as it is drawn under a spoiler's cover: its look and room, and nothing to
/// press or hear, and nothing of its file read until it is revealed.
#[derive(IntoElement)]
pub struct StillSound {
    file_name: String,
    column: f32,
}

impl StillSound {
    pub fn new(file: &Shown, column: f32) -> Self {
        StillSound {
            file_name: file.file_name.clone(),
            column,
        }
    }
}

impl RenderOnce for StillSound {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        frame(window.rem_size() * SOUND_MIN_WIDTH, self.column, cx)
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1()
                    .text_sm()
                    .child(gpui_kit::component::Icon::new(Icon::Paperclip).size(rems(0.875)))
                    .child(div().truncate().child(self.file_name)),
            )
            .child(h_flex().h(rems(2.)))
    }
}

/// A sound player's box: as wide as it needs from [`SOUND_MIN_WIDTH`], or the column where that
/// is narrower, up to the column.
fn frame(min_width: Pixels, column: f32, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .min_w(min_width.min(px(column)))
        .max_w_full()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(cx.tokens().surface_sunken)
        .px_4()
        .py_3()
}

/// A video's player (`InlineVideo`): its poster until it is pressed, and then the video in the
/// poster's room, its controls along its foot, drawn whether or not the pointer is over it.
#[derive(IntoElement)]
pub struct VideoPlayer {
    playing: Playing,
    /// The poster's room, in logical pixels (`kept_room`).
    room: (f32, f32),
    /// The poster, where it has been read.
    poster: Option<Arc<RenderImage>>,
}

impl VideoPlayer {
    pub fn new(playing: Playing, room: (f32, f32), poster: Option<Arc<RenderImage>>) -> Self {
        VideoPlayer {
            playing,
            room,
            poster,
        }
    }
}

impl RenderOnce for VideoPlayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let VideoPlayer {
            playing,
            room: (width, height),
            poster,
        } = self;
        let Some(key) = playing.key() else {
            return playing.fallback;
        };
        Players::install(cx);
        let scale = window.scale_factor();
        let device_room = (
            (width * scale).round() as u32,
            (height * scale).round() as u32,
        );
        let still = |image: Option<Arc<RenderImage>>, cx: &App| match image {
            Some(image) => img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div().size_full().bg(cx.theme().muted).into_any_element(),
        };
        let face = crate::attachments::poster_face(cx)
            .w(px(width))
            .h(px(height))
            .bg(gpui_kit::black());
        if full_screen_shown(window, cx)
            && let Some(full) = &cx.global::<Players>().full
            && full.key == key
        {
            return face.into_any_element();
        }
        let (id, title) = (playing.id(), playing.title());
        let Some(controls) = Controls::read(key, id, title, window, cx) else {
            let opening = playing.opening(Some(device_room), window);
            return Button::new(SharedString::from(format!("play-{}", playing.file.id.0)))
                .text()
                .w(px(width))
                .h(px(height))
                .rounded(px(6.))
                .accessibility_label(tr::play_video(playing.title()))
                .child(
                    crate::attachments::poster_face(cx)
                        .child(still(poster, cx))
                        .child(crate::attachments::play_mark()),
                )
                .on_click(move |_, _, cx| {
                    Players::open_once(key, &opening, cx);
                    cx.refresh_windows();
                })
                .into_any_element();
        };
        if controls.failed() {
            return playing.fallback;
        }
        let picture =
            picture(key, (width, height), window, cx).unwrap_or_else(|| still(poster, cx));
        let fitted = Fitted::in_room(px(width), px(height), window.rem_size());
        face.id(SharedString::from(format!("video-{}", controls.id)))
            .role(Role::Group)
            .aria_label(controls.title.clone())
            .child(controls.pressed(picture))
            .child(controls.foot(fitted, false, cx))
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Controls, Fitted, Key, State, Status};
    use crate::theme::{self, Choices};
    use aspen_client_core::i18n::tr;
    use aspen_client_core::media::playing::Volume;
    use gpui_kit::component::slider::SliderState;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Pixels, Point, Render,
        Role, Size, Styled as _, TestAppContext, Window, WindowAppearance, div, px, size,
    };
    use std::rc::Rc;

    /// A video's controls on a picture of `room`.
    struct Foot {
        controls: Rc<Controls>,
        room: Size<Pixels>,
    }

    impl Render for Foot {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let fitted = Fitted::in_room(self.room.width, self.room.height, window.rem_size());
            div()
                .relative()
                .w(self.room.width)
                .h(self.room.height)
                .child(self.controls.foot(fitted, false, cx))
        }
    }

    /// What a person operates of the controls drawn on a video of `room`, each by its name and
    /// where it is.
    fn drawn(room: Size<Pixels>, cx: &mut TestAppContext) -> Vec<(String, Bounds<Pixels>)> {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let attachment = serde_json::from_str("\"abababab-abab-7bab-8bab-000000000001\"");
            let controls = Controls {
                key: Key {
                    owner: cx.entity_id(),
                    attachment: attachment.unwrap(),
                },
                id: "clip".into(),
                title: "clip".into(),
                state: State {
                    status: Status::Playing,
                    position: 61.,
                    duration: Some(754.),
                },
                shown: 61.,
                steps: Some(754),
                volume: Volume::starting(1.),
                position: cx.new(|_| SliderState::new()),
                level: cx.new(|_| SliderState::new()),
                full_screen: cx.focus_handle(),
            };
            Foot {
                controls: Rc::new(controls),
                room,
            }
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            [Role::Button, Role::Slider]
                .into_iter()
                .flat_map(|role| window.find_all_by_role(role))
                .map(|control| (control.label().unwrap_or("").to_owned(), control.bounds()))
                .collect()
        })
    }

    #[gpui_kit::test]
    fn a_videos_controls_lie_on_it_however_narrow_it_is(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::apply(Choices::default(), WindowAppearance::Light, cx);
        });
        let mut rooms: Vec<_> = (64..=640)
            .step_by(8)
            .map(|width| size(px(width as f32), px(320.)))
            .collect();
        rooms.extend([size(px(64.), px(36.)), size(px(320.), px(40.))]);
        for room in rooms {
            let controls = drawn(room, cx);
            let names: Vec<_> = controls.iter().map(|(name, _)| name.as_str()).collect();
            assert!(
                names.contains(&&*tr::audio::pause("clip")),
                "{room:?}: {names:?}"
            );
            assert!(
                names.contains(&&*tr::voice::full_screen()),
                "{room:?}: {names:?}"
            );
            let picture = Bounds::new(Point::default(), room);
            for (at, (name, bounds)) in controls.iter().enumerate() {
                assert!(
                    bounds.intersect(&picture) == *bounds,
                    "{name} lies at {bounds:?}, off a video of {room:?}"
                );
                for (other, its) in &controls[at + 1..] {
                    assert!(
                        !bounds.intersects(its),
                        "{name} at {bounds:?} lies over {other} at {its:?} in {room:?}"
                    );
                }
            }
        }
        let whole = drawn(size(px(640.), px(360.)), cx);
        assert_eq!(whole.len(), 5, "{whole:?}");
    }
}
