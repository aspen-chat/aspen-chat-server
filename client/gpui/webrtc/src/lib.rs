//! The desktop's WebRTC for the call engine (`voice_client`): its `PeerConnectionFactory`,
//! `PeerConnection`, and `DataChannel` over Google's WebRTC, the library
//! `scripts/webrtc_build.py build --platform linux` builds from Google's source at the pinned
//! milestone, as the phones' layers implement them over the same library in Swift and Kotlin.
//! Media stays inside WebRTC: tracks are named to the engine by id, the microphone and speakers
//! are WebRTC's own audio device module (PulseAudio, which PipeWire serves too), and its audio
//! processing cancels the call's echo, as on the phones.
//!
//! WebRTC is reached through a C shim of our own (`shim/`), since the library is built against
//! Chromium's libc++, which no Rust binding can name. Where the library was not built, the crate
//! builds without it (`build.rs`) and `WebRtc::new` says so. On wasm32 the crate is empty: the web
//! build's WebRTC is the browser's.

#![cfg(not(target_arch = "wasm32"))]

#[cfg(webrtc_linked)]
mod linked;

use std::sync::Arc;

/// Told the root mean square of what a tone factory would have played, from 0 to 1.
pub type PlayedLevel = Arc<dyn Fn(f64) + Send + Sync>;

/// Where a factory's audio comes from and goes.
#[derive(Clone)]
pub enum Audio {
    /// The system's microphone and speakers.
    System,
    /// A tone of `hz` as the microphone, and what would be played measured instead of played,
    /// told to `played` as its root mean square each tenth of a second, from 0 to 1: how a check
    /// proves sound crosses a call without a sound card or a person. The microphone's echo
    /// cancellation stays on; its noise suppression and gain control, which would fade and level
    /// a steady tone, are off.
    Tone { hz: f64, played: PlayedLevel },
}

/// A microphone or speaker the audio device module lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// Its place in the module's list, by which it is chosen.
    pub index: u16,
    /// The system's name for it, for display.
    pub name: String,
    /// The system's id for it, which outlasts a change of its place in the list.
    pub id: String,
}

#[cfg(webrtc_linked)]
pub use linked::WebRtc;

/// Whether this build carries WebRTC.
pub const AVAILABLE: bool = cfg!(webrtc_linked);

#[cfg(not(webrtc_linked))]
mod unlinked {
    use super::{Audio, AudioDevice};
    use async_trait::async_trait;
    use std::sync::Arc;
    use voice_client::peer_connection::{
        Configuration, PeerConnection, PeerConnectionError, PeerConnectionFactory,
        PeerConnectionKind, PeerConnectionObserver, TrackId,
    };

    /// This build has no WebRTC: `new` refuses, so nothing else is ever called.
    pub enum WebRtc {}

    impl WebRtc {
        pub fn new(_audio: Audio) -> Result<Arc<Self>, String> {
            Err("this build of Aspen was made without WebRTC, so it cannot join calls".into())
        }

        pub fn open_microphone(&self) -> Option<TrackId> {
            match *self {}
        }

        pub fn close_track(&self, _track: &TrackId) {
            match *self {}
        }

        pub fn devices(&self, _recording: bool) -> Vec<AudioDevice> {
            match *self {}
        }

        pub fn use_device(&self, _recording: bool, _index: Option<u16>) -> bool {
            match *self {}
        }
    }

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

#[cfg(not(webrtc_linked))]
pub use unlinked::WebRtc;
