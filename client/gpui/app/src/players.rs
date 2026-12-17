//! The players of the sounds and videos messages carry, on the desktops (`InlineAudio` and
//! `InlineVideo` in `Attachments.tsx`), over `aspen_client_media`.
//!
//! A sound is drawn as its player from the first: its name, which saves it, a mute control and
//! a volume, a play control, its position, and the time played against its length. Drawing it
//! opens its player, which reads only the start of its file, for its length, until it is played.
//! A video is drawn by its poster until it is played, and then plays in the poster's room, its
//! controls along its foot. Each player starts at the volume last chosen in any (`chosen`), for
//! as long as the app runs. A file the build cannot play, or that cannot be read, is offered as a
//! file to save instead, as the TypeScript client does when the browser cannot play it.
//!
//! A player belongs to the view that drew it, by the view's entity and the attachment: one that
//! scrolls out of the list plays on, as an element the browser keeps does, and goes with its
//! view. One that is neither playing nor drawn for [`IDLE_KEPT`] is let go, and at most
//! [`MOST_KEPT`] are kept, so a long scroll through sounds holds no file and no thread for each.
//! Players tell the app when they change, and while one plays the windows are drawn again each
//! [`TICK`] for its time, and a video's each frame for its pictures.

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
use aspen_client_media::frame::Picture;
use aspen_client_media::player::{OpenSpeaker, Options, PlayFailure, Player, State, Status};
use aspen_client_media::video::{Chain, VideoDecoders};
use aspen_wire::AttachmentId;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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
    wake: mpsc::UnboundedSender<()>,
    /// Whether a wake has been sent that has not been taken.
    waiting: Arc<AtomicBool>,
}

impl Global for Players {}

/// One player and what its controls hold.
struct Slot {
    owner: AnyWeakEntity,
    player: Player,
    volume: Volume,
    /// Where the position's thumb is while it is dragged; the player moves there when it is let
    /// go.
    scrubbing: Option<f64>,
    position: Entity<SliderState>,
    level: Entity<SliderState>,
    /// The steps the position slider was last given, which change when the length is known.
    steps: Option<u32>,
    /// The picture last drawn of a video, and its image.
    picture: Option<(Arc<Picture>, Arc<RenderImage>)>,
    /// The room its pictures are made for, in device pixels.
    room: (u32, u32),
    drawn: Instant,
    /// Where the file opens if this build turns out unable to decode it: a video, whose poster
    /// the reader pressed to play it.
    hand_off: Option<HandOff>,
    _events: [Subscription; 2],
}

/// A pressed video's address, opened in the system's browser if this build cannot decode it, and
/// the window it was pressed in.
struct HandOff {
    url: String,
    window: AnyWindowHandle,
}

impl Players {
    fn install(cx: &mut App) {
        if cx.has_global::<Players>() {
            return;
        }
        let (wake, mut woken) = mpsc::unbounded();
        let waiting = Arc::new(AtomicBool::new(false));
        cx.set_global(Players {
            slots: HashMap::new(),
            chosen: 1.,
            wake,
            waiting: waiting.clone(),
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
            .any(|slot| matches!(slot.player.state().status, Status::Playing))
    }

    /// Lets go of the players whose view is gone, those idle past [`IDLE_KEPT`], and the
    /// longest idle past [`MOST_KEPT`], giving their pictures back.
    fn sweep(cx: &mut App) {
        let now = Instant::now();
        let players = cx.global_mut::<Players>();
        let mut gone: Vec<Key> = Vec::new();
        let mut idle: Vec<(Instant, Key)> = Vec::new();
        for (key, slot) in &players.slots {
            let playing = matches!(slot.player.state().status, Status::Playing);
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
        let pictures: Vec<Arc<RenderImage>> = gone
            .iter()
            .filter_map(|key| players.slots.remove(key))
            .filter_map(|slot| slot.picture.map(|(_, image)| image))
            .collect();
        for picture in pictures {
            cx.drop_image(picture, None);
        }
    }

    /// Opens in the system's browser each pressed video this build cannot decode (H.264 where
    /// it has no decoder of it), as the press asked for it to play. An H.264 video that opens there
    /// for want of a library the reader can download says where Settings offers it, in the
    /// window it was pressed in.
    fn hand_off(cx: &mut App) {
        let handed: Vec<(HandOff, bool)> = cx
            .global_mut::<Players>()
            .slots
            .values_mut()
            .filter_map(|slot| {
                let h264 = match slot.player.state().status {
                    Status::Failed(PlayFailure::NoDecoder { codec, .. }) => {
                        codec == aspen_client_media::video::codecs::CODEC_ID_H264
                    }
                    Status::Failed(PlayFailure::Unplayable(_)) => false,
                    Status::Failed(PlayFailure::Read(_))
                    | Status::Opening
                    | Status::Playing
                    | Status::Paused
                    | Status::Ended => return None,
                };
                Some((slot.hand_off.take()?, h264))
            })
            .collect();
        for (HandOff { url, window }, h264) in handed {
            cx.open_url(&url);
            #[cfg(target_os = "linux")]
            if h264 && crate::h264::missing(cx) {
                let _ = window.update(cx, |_, window, cx| crate::h264::handed_off(window, cx));
            }
            #[cfg(not(target_os = "linux"))]
            let _ = (window, h264);
        }
    }

    /// Opens `key`'s player where it has none.
    fn open_once(key: Key, opening: &Opening, cx: &mut App) {
        Players::install(cx);
        if !cx.global::<Players>().slots.contains_key(&key) {
            let slot = Players::open(key, opening, cx);
            cx.global_mut::<Players>().slots.insert(key, slot);
            Players::sweep(cx);
        }
    }

    /// The picture `key`'s player shows now, made an image when it changes, drawn in `room`
    /// (device pixels); and the image it replaced, for the caller to give back.
    fn picture(
        key: Key,
        room: (u32, u32),
        cx: &mut App,
    ) -> (Option<Arc<RenderImage>>, Option<Arc<RenderImage>>) {
        let Some(slot) = cx.global_mut::<Players>().slots.get_mut(&key) else {
            return (None, None);
        };
        if slot.room != room {
            slot.player.set_room(room.0, room.1);
            slot.room = room;
        }
        let mut replaced = None;
        if let Some(picture) = slot.player.picture(Instant::now())
            && slot
                .picture
                .as_ref()
                .is_none_or(|(shown, _)| !Arc::ptr_eq(shown, &picture))
            && let Some(buffer) =
                image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra.clone())
        {
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
            replaced = slot
                .picture
                .replace((picture, image))
                .map(|(_, image)| image);
        }
        (
            slot.picture.as_ref().map(|(_, image)| image.clone()),
            replaced,
        )
    }

    fn open(key: Key, opening: &Opening, cx: &mut App) -> Slot {
        let players = cx.global::<Players>();
        let volume = Volume::starting(players.chosen);
        let (wake, waiting) = (players.wake.clone(), players.waiting.clone());
        let notify = Arc::new(move || {
            if !waiting.swap(true, Ordering::AcqRel) {
                let _ = wake.unbounded_send(());
            }
        });
        let player = Player::open(Options {
            fetch: Arc::new(Media::global(cx).io().clone()),
            url: opening.url.clone(),
            content_type: Some(opening.mime_type.clone()),
            speaker: opening.speaker.clone(),
            decoders: decoders(cx),
            notify,
            room: opening.room,
            gain: volume.gain(),
        });
        if opening.play {
            player.play();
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
            let state = slot.player.state();
            let (Some(duration), Some(steps)) = (state.duration, slot.steps) else {
                return;
            };
            match event {
                SliderEvent::Change(value) => {
                    slot.scrubbing = Some(seconds_at(value.start(), duration, steps));
                }
                SliderEvent::Release(value) => {
                    slot.player.seek(seconds_at(value.start(), duration, steps));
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
            slot.player.set_gain(slot.volume.gain());
            players.chosen = slot.volume.level;
            cx.refresh_windows();
        });
        Slot {
            owner: opening.owner.clone(),
            player,
            volume,
            scrubbing: None,
            position,
            level,
            steps: None,
            picture: None,
            hand_off: opening.play.then(|| HandOff {
                url: opening.url.clone(),
                window: opening.window,
            }),
            room: opening.room,
            drawn: Instant::now(),
            _events: [on_position, on_level],
        }
    }

    /// Plays or pauses `key`'s player, as its control says, starting over once it has ended.
    fn press_play(key: Key, cx: &mut App) {
        if let Some(slot) = cx.global_mut::<Players>().slots.get_mut(&key) {
            match slot.player.state().status {
                Status::Playing => slot.player.pause(),
                Status::Opening | Status::Paused | Status::Ended | Status::Failed(_) => {
                    slot.player.play();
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
        slot.player.set_gain(slot.volume.gain());
        cx.refresh_windows();
    }
}

/// What a player is opened with.
#[derive(Clone)]
struct Opening {
    owner: AnyWeakEntity,
    url: String,
    mime_type: String,
    speaker: Option<OpenSpeaker>,
    /// The room its pictures are drawn in, in device pixels.
    room: (u32, u32),
    /// Whether it plays as soon as it opens: a video, opened by pressing its poster.
    play: bool,
    /// The window it is drawn in.
    window: AnyWindowHandle,
}

/// The video decoders this build has: the WebRTC library's VP8, VP9, and AV1 where it links it,
/// on Linux OpenH264's H.264 where a library is there (`h264`), and on macOS VideoToolbox's
/// H.264 and HEVC.
fn decoders(cx: &App) -> Arc<dyn VideoDecoders> {
    let mut decoders: Vec<Arc<dyn VideoDecoders>> =
        vec![Arc::new(aspen_client_webrtc::LibraryDecoders)];
    #[cfg(target_os = "linux")]
    decoders.extend(crate::h264::decoders(cx));
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
    #[cfg(target_os = "macos")]
    decoders.push(Arc::new(aspen_client_media::videotoolbox::VideoToolbox));
    Arc::new(Chain(decoders))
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

    fn opening(&self, room: (u32, u32), play: bool, window: &Window, cx: &App) -> Opening {
        Opening {
            window: window.window_handle(),
            owner: self.owner.clone(),
            url: self.file.download_url.clone(),
            mime_type: self.file.mime_type.clone(),
            speaker: Some(crate::sounds::media_speaker(&self.output, cx)),
            room,
            play,
        }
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
}

impl Controls {
    /// Reads `key`'s player for a frame, moving its sliders to it; `None` where it has no
    /// player.
    fn read(key: Key, playing: &Playing, window: &mut Window, cx: &mut App) -> Option<Controls> {
        let slot = cx.global_mut::<Players>().slots.get_mut(&key)?;
        slot.drawn = Instant::now();
        let state = slot.player.state();
        let shown = slot.scrubbing.unwrap_or(state.position);
        let steps = scrub_steps(state.duration);
        let steps_changed = slot.steps != steps;
        slot.steps = steps;
        let controls = Controls {
            key,
            id: playing.file.id.0.to_string(),
            title: playing.title(),
            state,
            shown,
            steps,
            volume: slot.volume,
            position: slot.position.clone(),
            level: slot.level.clone(),
        };
        controls.follow(steps_changed, window, cx);
        Some(controls)
    }

    fn failed(&self) -> bool {
        matches!(self.state.status, Status::Failed(_))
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
            .icon(icon)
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
            .icon(icon)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(move |_, _, cx| Players::press_mute(key, cx))
    }

    /// The volume, its bar in `bar` where given, and the theme's otherwise.
    fn volume_slider(&self, bar: Option<Hsla>) -> impl IntoElement {
        let percent = (self.volume.shown_level() * 100.).round() as u32;
        div().w(rems(5.)).flex_none().child(
            Slider::new(&self.level)
                .when_some(bar, |slider, bar| slider.bg(bar))
                .accessibility_label(tr::audio::volume(&self.title))
                .accessibility_value_text(i18n::percent(percent)),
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
        let opening = playing.opening((0, 0), false, window, cx);
        Players::open_once(key, &opening, cx);
        let Some(controls) = Controls::read(key, &playing, window, cx) else {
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
            .icon(Icon::Paperclip)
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
                    .child(controls.mute_button().text_color(tokens.ink_muted))
                    .child(controls.volume_slider(None)),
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
        let Some(controls) = Controls::read(key, &playing, window, cx) else {
            let opening = playing.opening(device_room, true, window, cx);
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
        let (shown, old) = Players::picture(key, device_room, cx);
        if let Some(old) = old {
            cx.drop_image(old, Some(window));
        }
        if matches!(controls.state.status, Status::Playing) {
            window.request_animation_frame();
        }
        let white = gpui_kit::white();
        let foot = h_flex()
            .flex_row_dir(cx)
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .gap_1()
            .px_2()
            .py_1()
            .items_center()
            .bg(gpui_kit::black().opacity(0.6))
            .text_color(white)
            .child(controls.play_button(cx).ghost().compact().text_color(white))
            // White over the picture's scrim, as the theme's colours are not.
            .child(controls.position_slider(Some(white)))
            .child(controls.times())
            .child(controls.mute_button().text_color(white))
            .child(controls.volume_slider(Some(white)));
        crate::attachments::poster_face(cx)
            .id(SharedString::from(format!("video-{}", controls.id)))
            .role(Role::Group)
            .aria_label(controls.title.clone())
            .w(px(width))
            .h(px(height))
            .bg(gpui_kit::black())
            .child(still(shown.or(poster), cx))
            .child(foot)
            .test_support()
            .into_any_element()
    }
}
