//! The GPUI client's WebRTC for the call engine (`voice_client`): its `PeerConnectionFactory`,
//! `PeerConnection`, and `DataChannel` over Google's WebRTC, the library
//! `scripts/webrtc_build.py build --platform linux` builds from Google's source at the pinned
//! milestone, as the phones' layers implement them over the same library in Swift and Kotlin.
//! Media stays inside WebRTC: tracks are named to the engine by id, the microphone and speakers
//! are WebRTC's own audio device module (PulseAudio, which PipeWire serves too), and its audio
//! processing cancels the call's echo, as on the phones. Cameras are WebRTC's capture module
//! (V4L2), and a video track's frames reach the app through `WebRtc::watch`.
//!
//! WebRTC is reached through a C shim of our own (`shim/`), since the library is built against
//! Chromium's libc++, which no Rust binding can name. Where the library was not built, the crate
//! builds without it (`build.rs`) and `WebRtc::new` says so.
//!
//! In a browser the crate is the page's own WebRTC (`web`), which carries a call's sound and its
//! files, and no video yet.

#[cfg(all(webrtc_linked, target_os = "linux"))]
mod h264;
#[cfg(webrtc_linked)]
mod linked;
#[cfg(target_family = "wasm")]
mod web;

// `futures` serves `linked` alone, and Cargo cannot make a dependency hang on a cfg `build.rs`
// sets; named here, a build without the library does not report it unused.
#[cfg(not(any(webrtc_linked, target_family = "wasm")))]
use futures as _;

use std::sync::Arc;

/// Told the root mean square of what a tone factory would have played, from 0 to 1.
pub type PlayedLevel = Arc<dyn Fn(f64) + Send + Sync>;

/// Where a factory's audio comes from and goes.
#[derive(Clone)]
pub enum Audio {
    /// The system's microphone and speakers.
    System,
    /// A tone of `hz` as the microphone, and what would be played measured instead of played,
    /// told to `played` as its root mean square each tenth of a second, from 0 to 1, and the
    /// call's cues (`WebRtc::play`) likewise to `cues`: how a check proves sound crosses a call,
    /// or a cue is played, without a sound card or a person. The microphone's echo cancellation
    /// stays on; its noise suppression and gain control, which would fade and level a steady
    /// tone, are off.
    Tone {
        hz: f64,
        played: PlayedLevel,
        cues: PlayedLevel,
    },
    /// A tone's, with the microphone also hearing, at half their level, what the call and its
    /// cues would have played, as a microphone in the same room as the speakers hears them: how
    /// a check proves the echo canceller takes out of what is sent whatever this client plays.
    Room {
        hz: f64,
        played: PlayedLevel,
        cues: PlayedLevel,
    },
}

/// The OpenH264 Linux's calls encode and decode H.264 with: the app's handle on the library it
/// found or downloaded, read each time a connection offers its codecs, so H.264 is offered while
/// a library is there and not otherwise.
#[cfg(target_os = "linux")]
pub type H264Library = aspen_client_media::openh264::Current;

/// macOS's calls encode and decode H.264 through VideoToolbox, which needs no library. Its one
/// field is private, so callers make it with `default()`, as they do Linux's.
#[cfg(not(target_os = "linux"))]
#[derive(Clone, Debug, Default)]
pub struct H264Library(());

/// Which video codecs a factory's connections offer.
#[derive(Clone, Debug)]
pub enum VideoCodecs {
    /// WebRTC's own VP8, VP9, and AV1, then H.264: VideoToolbox's on macOS, and on Linux
    /// OpenH264's while the library holds one.
    All(H264Library),
    /// H.264 alone, so a peer is made to send it and be sent it: how a check proves H.264
    /// crosses a call where the voice server offers VP8 first.
    H264Alone(H264Library),
}

/// How a factory's speakers wake and sleep for the sounds it plays (`WebRtc::play`), as the
/// TypeScript client's speakers do (`speakers.ts`), which the app gives from the values both
/// clients share (`aspen_client_core::sounds`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Speaker {
    /// How much output a device that took none for a while (its first, a playout started anew,
    /// or one the system suspended) must take before a sound starts, so a device waking from
    /// sleep does not drop the sound's start.
    pub wake: std::time::Duration,
    /// How long a playout kept for the sounds alone runs on, in silence, after the last ends,
    /// so the device stays awake for the next.
    pub keep_awake: std::time::Duration,
    /// How long a sound may wait for its output to start; past it, it is dropped rather than
    /// heard late.
    pub start_limit: std::time::Duration,
    /// How long past its length a sound that has not ended (its output stalled) counts as ended,
    /// so it keeps neither its place nor the playout.
    pub end_grace: std::time::Duration,
}

/// A microphone, speaker, or camera the system lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Its place in the list, by which a microphone or speaker is chosen.
    pub index: u16,
    /// The system's name for it, for display.
    pub name: String,
    /// The system's id for it, which outlasts a change of its place in the list, and by which a
    /// camera is chosen.
    pub id: String,
}

/// Where a camera track's picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraChoice {
    /// The camera of this id (`WebRtc::cameras`) if it opens, else the first of the others that
    /// does.
    Device(Option<String>),
    /// A bar moving across a grey ramp, made rather than captured: how a check sends video where
    /// there is no camera, and knows a frame that arrives is new.
    Pattern,
}

/// Why no camera track was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraError {
    /// The system lists no camera.
    NoCamera,
    /// No camera would start, each named with why in WebRTC's words: in use by a program that
    /// holds it alone, or not readable by this user.
    Failed(String),
    /// The user or the system refused it to the page. A desktop's cameras ask no permission.
    #[cfg(target_family = "wasm")]
    Denied,
}

/// Where a shared screen's picture comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenChoice {
    /// A screen or window the user picks in the system's own picker, which the system draws and
    /// the app never sees: on Linux xdg-desktop-portal's ScreenCast, over PipeWire; on macOS
    /// ScreenCaptureKit's `SCContentSharingPicker`, from macOS 14 (`screen_picker_available`).
    System,
    /// The camera's pattern as a screen, started at once: for checks, which must never open a
    /// picker on the desktop they run on.
    Pattern,
    /// A screen or window the user picked in the app's own picker, as `shareable_sources` listed
    /// it.
    Source(SourceId),
}

/// Whether a source the app's own picker lists is a whole screen or one window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Screen,
    Window,
}

/// A screen or window `shareable_sources` listed, by the id the system knows it by (on macOS a
/// display's `CGDirectDisplayID` or a window's `CGWindowID`), which stands for it only while it
/// lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId {
    pub kind: SourceKind,
    pub id: i64,
}

/// A picture of `width` by `height` pixels, BGRA with straight alpha, rows `width * 4` bytes
/// apart: what GPUI draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// A screen or window the app's own picker offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shareable {
    pub id: SourceId,
    /// Its title, or a window's application's name where macOS withholds its title; empty for a
    /// screen, which the picker names by its place among the screens.
    pub name: String,
    /// What it shows now, fitted within 320 by 180 pixels.
    pub thumbnail: Picture,
    /// A window's application's icon, where it has one.
    pub icon: Option<Picture>,
}

/// What a shared screen's picture is, which decides what its encoder gives up when the
/// bandwidth runs short, as a browser track's `contentHint` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenContent {
    /// A screen or window of text and stills (a screencast): its resolution is kept and frames
    /// are dropped, so its text stays legible.
    Detail,
    /// Something that moves, a game or a video (`contentHint: "motion"`): its frame rate is kept
    /// and its resolution given up.
    Motion,
}

/// What became of a share, told from its capture thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareState {
    /// Its first frame arrived: the user picked what to share.
    Started,
    /// The user closed the picker without picking.
    Declined,
    /// It failed, or ended from outside the app (the system's own stop control, or the portal
    /// gone).
    Ended,
}

/// Told what becomes of a share.
pub type ShareEvents = Box<dyn Fn(ShareState) + Send + Sync>;

/// A frame of a watched video track.
pub struct VideoFrame<'a> {
    pub width: u32,
    pub height: u32,
    /// BGRA, `width * 4` bytes to a row, top row first, upright.
    pub bgra: &'a [u8],
    /// When it is to be shown (a received frame) or was captured (one sent), in microseconds of
    /// WebRTC's monotonic clock.
    pub timestamp_us: i64,
}

/// A sound `WebRtc::play` started, by which it is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Playing(pub(crate) std::num::NonZeroU64);

/// Told each frame of a watched track, on WebRTC's thread, one frame at a time.
pub type FrameSink = Box<dyn Fn(VideoFrame<'_>) + Send + Sync>;

#[cfg(webrtc_linked)]
pub use linked::{
    LibraryDecoders, VideoWatch, WebRtc, own_picker_available, screen_picker_available,
    shareable_sources,
};
#[cfg(target_family = "wasm")]
pub use web::{
    MicrophoneError, SoundsEnded, VideoWatch, WebRtc, media_devices, own_picker_available,
    screen_picker_available, shareable_sources,
};

/// Whether this build carries WebRTC.
pub const AVAILABLE: bool = cfg!(any(webrtc_linked, target_family = "wasm"));

/// Whether this build's WebRTC is Google's library, which captures screens. The browser's does not
/// for this app yet.
const LIBRARY: bool = cfg!(webrtc_linked);

/// What a call through this WebRTC can do that another call's may not (the TypeScript client's
/// `Call.hasScreenCapture`, `hasAudioDeviceChoice`, and `hasInputVolume`), which the app reads
/// rather than asking which platform it runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Video is sent and drawn: the user's camera, and the cameras and screens of others.
    pub video: bool,
    /// A screen can be captured: through the system's picker ([`screen_picker_available`] says
    /// whether this system has one).
    pub screen_capture: bool,
    /// The microphone and the speakers are chosen from the devices listed.
    pub audio_device_choice: bool,
    /// How loud the microphone is sent can be set (`WebRtc::set_input_volume`).
    pub input_volume: bool,
}

/// This build's [`Capabilities`]: every one where it carries the library, whose shim does each on
/// every platform it is built for; all but capturing a screen in a browser; and none in a build
/// without either.
pub const CAPABILITIES: Capabilities = Capabilities {
    video: AVAILABLE,
    screen_capture: LIBRARY,
    audio_device_choice: AVAILABLE,
    input_volume: AVAILABLE,
};

#[cfg(not(any(webrtc_linked, target_family = "wasm")))]
mod unlinked {
    use super::{
        Audio, CameraChoice, CameraError, Device, FrameSink, Playing, ScreenChoice, ScreenContent,
        ShareEvents, Speaker, VideoCodecs,
    };
    use async_trait::async_trait;
    use std::sync::Arc;
    use voice_client::peer_connection::{
        Configuration, PeerConnection, PeerConnectionError, PeerConnectionFactory,
        PeerConnectionKind, PeerConnectionObserver, TrackId,
    };

    /// This build has no WebRTC: `new` refuses, so nothing else is ever called.
    pub enum WebRtc {}

    /// Never made: no `WebRtc` exists to watch with.
    pub enum VideoWatch {}

    impl WebRtc {
        pub fn new(
            _audio: Audio,
            _speaker: Speaker,
            _video: VideoCodecs,
        ) -> Result<Arc<Self>, String> {
            Err("this build of Aspen was made without WebRTC, so it cannot join calls".into())
        }

        pub fn open_microphone(&self) -> Option<TrackId> {
            match *self {}
        }

        pub fn close_track(&self, _track: &TrackId) {
            match *self {}
        }

        pub fn devices(&self, _recording: bool) -> Vec<Device> {
            match *self {}
        }

        pub fn cameras(&self) -> Vec<Device> {
            match *self {}
        }

        pub fn open_camera(&self, _choice: &CameraChoice) -> Result<TrackId, CameraError> {
            match *self {}
        }

        pub fn watch(
            &self,
            _track: &TrackId,
            _mirror: bool,
            _bound: Option<(u32, u32)>,
            _sink: FrameSink,
        ) -> Option<VideoWatch> {
            match *self {}
        }

        pub fn open_screen(
            &self,
            _choice: ScreenChoice,
            _content: ScreenContent,
            _events: ShareEvents,
        ) -> Option<TrackId> {
            match *self {}
        }

        pub fn use_device(&self, _recording: bool, _index: Option<u16>) -> bool {
            match *self {}
        }

        pub fn recording(&self) -> bool {
            match *self {}
        }

        pub fn play(&self, _sound: u32, _samples: &[i16], _looped: bool) -> Option<Playing> {
            match *self {}
        }

        pub fn stop_playing(&self, _playing: Playing) {
            match *self {}
        }

        pub fn set_input_volume(&self, _gain: f64) {
            match *self {}
        }

        pub fn media_speaker(&self) -> aspen_client_media::player::OpenSpeaker {
            match *self {}
        }
    }

    /// This build shares no screen.
    pub fn screen_picker_available() -> bool {
        false
    }

    /// This build shares no screen.
    pub fn own_picker_available() -> bool {
        false
    }

    /// This build lists nothing to share.
    pub fn shareable_sources() -> Option<Vec<super::Shareable>> {
        None
    }

    /// This build has the library's decoders of none of the codecs.
    pub use aspen_client_media::video::NoVideo as LibraryDecoders;

    #[async_trait]
    impl PeerConnectionFactory for WebRtc {
        async fn create(
            &self,
            _kind: PeerConnectionKind,
            _configuration: Configuration,
            _observer: Arc<dyn PeerConnectionObserver>,
        ) -> Result<Arc<dyn PeerConnection>, PeerConnectionError> {
            match *self {}
        }
    }
}

#[cfg(not(any(webrtc_linked, target_family = "wasm")))]
pub use unlinked::{
    LibraryDecoders, VideoWatch, WebRtc, own_picker_available, screen_picker_available,
    shareable_sources,
};
