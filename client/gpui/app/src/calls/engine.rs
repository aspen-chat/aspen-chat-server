//! One account's call engine: `voice_client::engine::Engine` on this platform's network, WebRTC,
//! and files, acting as the account's session, and the tracks it sends: the microphone, the
//! camera, and a shared screen, with a game's sound from the capture helper beside it. Each track
//! this opens is closed once the engine lets it go, the voice server refuses it, or the call is
//! left, so the system shows a device in use only while it is. The engine runs on a thread of its
//! own, or in a browser as a task of the page, and tells `observer` of each snapshot there;
//! everything here is called on the UI thread, where the account's `Client` lives.

use aspen_client_core::net::Client;
#[cfg(native_media)]
use aspen_client_core::sounds::{END_GRACE, KEEP_AWAKE, START_LIMIT, WAKE};
use aspen_client_io::Io;
use aspen_client_io::call::{CallCredentials, CallFiles, CallNetwork};
#[cfg(target_family = "wasm")]
use aspen_client_webrtc::Screen;
use aspen_client_webrtc::WebRtc;
#[cfg(native_media)]
use aspen_client_webrtc::{Audio, H264Library, Speaker, VideoCodecs};
#[cfg(native_media)]
use aspen_client_webrtc::{CameraChoice, CameraError, ScreenChoice, ScreenContent, ShareEvents};
use aspen_wire::ChannelId;
use futures::future::LocalBoxFuture;
use std::cell::RefCell;
use std::sync::Arc;
use voice_client::call::{Options, Platform};
use voice_client::engine::Engine;
#[cfg(native_media)]
use voice_client::outside::Outside;
use voice_client::peer_connection::{PeerConnectionFactory, TrackId};
use voice_client::state::{CallObserver, CallState};
use voice_protocol::signal::MediaSource;

/// How a factory's speakers wake and sleep for the sounds it plays, as the TypeScript client's
/// do: the values both clients share.
#[cfg(native_media)]
pub fn speaker() -> Speaker {
    Speaker {
        wake: WAKE,
        keep_awake: KEEP_AWAKE,
        start_limit: START_LIMIT,
        end_grace: END_GRACE,
    }
}

/// The video codecs a call offers: WebRTC's own and H.264, which on Linux follows the OpenH264
/// the install has (`h264`), offered while it has one.
#[cfg(native_media)]
pub fn video_codecs(cx: &gpui_kit::App) -> VideoCodecs {
    #[cfg(target_os = "linux")]
    let h264 = crate::h264::library(cx);
    #[cfg(not(target_os = "linux"))]
    let h264 = {
        let _ = cx;
        H264Library::default()
    };
    VideoCodecs::All(h264)
}

/// A random number from 0 to 1, for the engine's pauses.
#[cfg(not(target_family = "wasm"))]
fn random() -> f64 {
    Options::system_random()
}

#[cfg(target_family = "wasm")]
fn random() -> f64 {
    js_sys::Math::random()
}

pub struct CallEngine {
    engine: Engine,
    webrtc: Arc<WebRtc>,
    microphone: RefCell<Option<Opened>>,
    camera: RefCell<Option<Opened>>,
    /// The screen being shared, from when the portal's picker opens.
    screen: RefCell<Option<Opened>>,
}

/// A track this opened for the engine.
struct Opened {
    track: TrackId,
    /// Whether a snapshot has shown the engine holding it. Until one has, a snapshot without it
    /// is from before it was given, not the engine letting it go.
    held: bool,
    /// Whether a snapshot since it was asked for has shown no refusal of its source. Until one
    /// has, a refusal shown is of an earlier ask; each snapshot is observed in order, so the
    /// one that clears an earlier refusal is seen before any refusal of this ask.
    clear: bool,
    /// Whether it has been given to the engine: a screen is once the user picks what to share.
    given: bool,
}

/// A camera closed for another to be sent in its place.
pub struct Released {
    /// The closed one's `Opened::clear`.
    clear: bool,
}

/// What became of a track at a snapshot.
enum Fate {
    Kept,
    /// The engine let it go, or the voice server refused it: it is closed.
    Closed,
}

impl CallEngine {
    /// What calls through this engine can do: whatever its WebRTC can
    /// (`aspen_client_webrtc::CAPABILITIES`). A build whose WebRTC is missing still offers calls,
    /// so joining says they are not in this build.
    pub const CAPABILITIES: super::Capabilities = super::Capabilities {
        calls: true,
        screen_capture: aspen_client_webrtc::CAPABILITIES.screen_capture,
        audio_device_choice: aspen_client_webrtc::CAPABILITIES.audio_device_choice,
        input_volume: aspen_client_webrtc::CAPABILITIES.input_volume,
        video: aspen_client_webrtc::CAPABILITIES.video,
    };

    /// Starts an engine acting as `client`'s session, with `audio` as its microphone and
    /// speakers, offering WebRTC's own video codecs and no OpenH264's. The future answers the engine's asks for the session token, and must run on
    /// this thread for as long as the engine does; it ends once the engine has.
    #[cfg(native_media)]
    pub fn start(
        io: &Io,
        client: &Client,
        audio: Audio,
        observer: Arc<dyn CallObserver>,
    ) -> Result<(CallEngine, LocalBoxFuture<'static, ()>), String> {
        let webrtc = WebRtc::new(audio, speaker(), VideoCodecs::All(H264Library::default()))?;
        CallEngine::start_with(io, client, webrtc, observer)
    }

    /// Starts an engine as `start` does, on a WebRTC made already, which the account's device
    /// lists and choices use too.
    pub fn start_with(
        io: &Io,
        client: &Client,
        webrtc: Arc<WebRtc>,
        observer: Arc<dyn CallObserver>,
    ) -> Result<(CallEngine, LocalBoxFuture<'static, ()>), String> {
        let connections = webrtc.clone();
        CallEngine::start_through(io, client, webrtc, connections, observer)
    }

    /// Starts an engine as `start_with` does, making its connections through `connections`
    /// rather than `webrtc` itself: a driver's wrapper around `webrtc`, which reads what the app
    /// never shows, such as a receiver's statistics.
    #[cfg(feature = "automation")]
    pub fn start_observed(
        io: &Io,
        client: &Client,
        webrtc: Arc<WebRtc>,
        connections: Arc<dyn PeerConnectionFactory>,
        observer: Arc<dyn CallObserver>,
    ) -> Result<(CallEngine, LocalBoxFuture<'static, ()>), String> {
        CallEngine::start_through(io, client, webrtc, connections, observer)
    }

    fn start_through(
        io: &Io,
        client: &Client,
        webrtc: Arc<WebRtc>,
        connections: Arc<dyn PeerConnectionFactory>,
        observer: Arc<dyn CallObserver>,
    ) -> Result<(CallEngine, LocalBoxFuture<'static, ()>), String> {
        let network = CallNetwork::new(io)?;
        let (credentials, answering) = CallCredentials::new(client.clone());
        let engine = Engine::start(
            Platform {
                http: network.clone(),
                sockets: network,
                peer_connections: connections,
                files: CallFiles::new(io),
            },
            Options {
                api_url: client.base_url().to_owned(),
                credentials,
                loopback_plain_text: client.loopback_plain_text(),
                random: Box::new(random),
            },
            observer,
        );
        Ok((
            CallEngine {
                engine,
                webrtc,
                microphone: RefCell::new(None),
                camera: RefCell::new(None),
                screen: RefCell::new(None),
            },
            answering,
        ))
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Joins `channel`'s call, leaving any other. A browser's microphone asks the user as it
    /// opens, so it is opened only once the engine wants one (`give_microphone`).
    #[cfg(target_family = "wasm")]
    pub fn join(&self, channel: ChannelId) {
        self.engine.join(channel.0);
    }

    /// Sends `track`, a microphone just opened, in place of any sent before, which closes.
    #[cfg(target_family = "wasm")]
    pub fn give_microphone(&self, track: TrackId) {
        let before = self.microphone.borrow_mut().replace(Opened {
            track: track.clone(),
            held: false,
            clear: true,
            given: true,
        });
        self.engine.set_microphone(Some(track));
        if let Some(before) = before {
            self.webrtc.close_track(&before.track);
        }
    }

    #[cfg(target_family = "wasm")]
    pub fn has_microphone(&self) -> bool {
        self.microphone.borrow().is_some()
    }

    /// Closes the microphone, if one is open.
    #[cfg(target_family = "wasm")]
    pub fn close_microphone(&self) {
        if let Some(microphone) = self.microphone.borrow_mut().take() {
            self.engine.set_microphone(None);
            self.webrtc.close_track(&microphone.track);
        }
    }

    /// Joins `channel`'s call, leaving any other, with the microphone's track made first if it
    /// is not already, as the engine must hold one before it reads whether the user may speak.
    /// Making the track opens no device: WebRTC opens the microphone only while a call sends it
    /// (`WebRtc::recording`), so joining to listen never does, and the engine lets the track go
    /// once the offer says the user may not speak. A track that cannot be made is no microphone,
    /// and the engine says so if the channel lets the user speak.
    #[cfg(native_media)]
    pub fn join(&self, channel: ChannelId) {
        let mut microphone = self.microphone.borrow_mut();
        if microphone.is_none() {
            let track = self.webrtc.open_microphone();
            self.engine.set_microphone(track.clone());
            *microphone = track.map(|track| Opened {
                track,
                held: false,
                clear: true,
                given: true,
            });
        }
        self.engine.join(channel.0);
    }

    /// Leaves the call, and closes every track opened for it.
    pub fn leave(&self) {
        self.engine.leave();
        self.engine.set_microphone(None);
        for opened in [&self.microphone, &self.camera, &self.screen] {
            if let Some(opened) = opened.borrow_mut().take() {
                self.webrtc.close_track(&opened.track);
            }
        }
    }

    /// Opens a camera, `choice`, and sends it as `give_camera` does, unless one is open already.
    #[cfg(native_media)]
    pub fn start_camera(&self, choice: &CameraChoice, refused: bool) -> Result<(), CameraError> {
        if self.camera.borrow().is_none() {
            self.give_camera(self.webrtc.open_camera(choice)?, refused);
        }
        Ok(())
    }

    /// Sends `track`, a camera just opened, where none is open. `refused` is whether the latest
    /// snapshot observed shows the voice server's refusal of an earlier camera, which this
    /// clears.
    pub fn give_camera(&self, track: TrackId, refused: bool) {
        if refused {
            self.engine.clear_source_refusal();
        }
        self.engine.start_source(MediaSource::Camera, track.clone());
        *self.camera.borrow_mut() = Some(Opened {
            track,
            held: false,
            clear: !refused,
            given: true,
        });
    }

    /// Sends the camera `choice` in place of the one open (`release_camera`); one that cannot open
    /// stops the camera, as it would have stopped had the user turned it off. Nothing changes
    /// while no camera is open.
    #[cfg(native_media)]
    pub fn swap_camera(&self, choice: &CameraChoice) -> Result<(), CameraError> {
        let Some(released) = self.release_camera() else {
            return Ok(());
        };
        let opened = self.webrtc.open_camera(choice);
        match opened {
            Ok(track) => {
                self.replace_camera(released, track);
                Ok(())
            }
            Err(error) => {
                self.stop_camera();
                Err(error)
            }
        }
    }

    /// Closes the camera open while the call goes on sending it, for another to take its place
    /// (`replace_camera`) on its sender with no new offer (`voice.ts`'s `#swapCamera`), since a
    /// camera may be open once at a time; `None` where none is open.
    pub fn release_camera(&self) -> Option<Released> {
        let open = self.camera.borrow_mut().take()?;
        self.webrtc.close_track(&open.track);
        Some(Released { clear: open.clear })
    }

    /// Sends `track`, a camera just opened, in place of the one released.
    pub fn replace_camera(&self, released: Released, track: TrackId) {
        self.engine
            .replace_source(MediaSource::Camera, track.clone());
        *self.camera.borrow_mut() = Some(Opened {
            track,
            held: false,
            clear: released.clear,
            given: true,
        });
    }

    /// Stops sending a camera, and closes it if it is open.
    pub fn stop_camera(&self) {
        self.engine.stop_source(MediaSource::Camera);
        if let Some(camera) = self.camera.borrow_mut().take() {
            self.webrtc.close_track(&camera.track);
        }
    }

    /// The camera track open, sent or about to be.
    pub fn camera(&self) -> Option<TrackId> {
        Some(self.camera.borrow().as_ref()?.track.clone())
    }

    /// Sends `screen`, just picked, its sound beside it where it has one, where none is shared.
    /// `refused` is as `give_camera`'s.
    #[cfg(target_family = "wasm")]
    pub fn give_screen(&self, screen: Screen, refused: bool) {
        if refused {
            self.engine.clear_source_refusal();
        }
        self.engine
            .start_source(MediaSource::Screen, screen.picture.clone());
        if let Some(sound) = screen.sound {
            self.engine.start_source(MediaSource::ScreenAudio, sound);
        }
        *self.screen.borrow_mut() = Some(Opened {
            track: screen.picture,
            held: false,
            clear: !refused,
            given: true,
        });
    }

    /// Opens the portal's picker (or the pattern, `choice`) for a screen to share, its picture
    /// encoded as `content`, unless a share is under way; `events` hears what becomes of it,
    /// which the caller answers with `picked` or `stop_share`. False when WebRTC made no track.
    /// `refused` is as `start_camera`'s.
    #[cfg(native_media)]
    pub fn start_share(
        &self,
        choice: ScreenChoice,
        content: ScreenContent,
        events: ShareEvents,
        refused: bool,
    ) -> bool {
        let mut screen = self.screen.borrow_mut();
        if screen.is_some() {
            return true;
        }
        let Some(track) = self.webrtc.open_screen(choice, content, events) else {
            return false;
        };
        if refused {
            self.engine.clear_source_refusal();
        }
        *screen = Some(Opened {
            track,
            held: false,
            clear: !refused,
            given: false,
        });
        true
    }

    /// The user picked what to share in `track`'s picker: it is sent.
    #[cfg(native_media)]
    pub fn picked(&self, track: &TrackId) {
        if let Some(screen) = self.screen.borrow_mut().as_mut()
            && screen.track == *track
            && !screen.given
        {
            screen.given = true;
            self.engine.start_source(MediaSource::Screen, track.clone());
        }
    }

    /// Sends `sender`'s sound beside `track`, the share picked, as its sound (`screenAudio`) on
    /// a capture connection `sender` holds, the picture going on the call's own connection.
    /// A share no longer picked or held stops `sender` instead, unoffered.
    #[cfg(native_media)]
    pub fn share_sound(&self, track: &TrackId, sender: Outside) {
        if !self.given(track) {
            sender.0.stop();
            return;
        }
        self.engine.start_outside(
            vec![MediaSource::ScreenAudio],
            TrackId(format!("{}-sound", track.0)),
            sender,
        );
    }

    /// Sends `sources`, a share captured outside the platform's WebRTC by `sender`, which holds
    /// the capture connection (`voice_client::outside`): the capture helper's game picture with
    /// its sound. It is given to the engine at once, there being no picker, under a track of its
    /// own name that WebRTC never opens, which `stop_share` and the engine's snapshots know it
    /// by. False, with `sender` stopped, where a share is under way. `refused` is as
    /// `start_camera`'s.
    #[cfg(native_media)]
    pub fn share_outside(&self, sources: Vec<MediaSource>, sender: Outside, refused: bool) -> bool {
        static SHARES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut screen = self.screen.borrow_mut();
        if screen.is_some() {
            sender.0.stop();
            return false;
        }
        let track = TrackId(format!(
            "outside-share-{}",
            SHARES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        if refused {
            self.engine.clear_source_refusal();
        }
        *screen = Some(Opened {
            track: track.clone(),
            held: false,
            clear: !refused,
            given: true,
        });
        drop(screen);
        self.engine.start_outside(sources, track, sender);
        true
    }

    /// `track`'s share ended before it was sent (the picker declined, or the capture failed) or
    /// after (the system's own stop control), or the user stopped it (`None`): its picture and
    /// its sound both stop.
    pub fn stop_share(&self, track: Option<&TrackId>) {
        let mut screen = self.screen.borrow_mut();
        if track.is_some_and(|track| screen.as_ref().is_none_or(|held| held.track != *track)) {
            return;
        }
        if let Some(held) = screen.take() {
            if held.given {
                self.engine.stop_source(MediaSource::Screen);
                self.engine.stop_source(MediaSource::ScreenAudio);
            }
            self.webrtc.close_track(&held.track);
        }
    }

    /// Whether `track`, the screen shared, has been picked and given to the engine.
    pub fn given(&self, track: &TrackId) -> bool {
        self.screen
            .borrow()
            .as_ref()
            .is_some_and(|screen| screen.track == *track && screen.given)
    }

    /// The screen track open, from when the picker opens.
    pub fn screen(&self) -> Option<TrackId> {
        Some(self.screen.borrow().as_ref()?.track.clone())
    }

    /// Follows a snapshot of the engine's, each in order: a microphone it has let go of, since
    /// the call joined does not let the user speak, is closed, as is a camera or a screen it
    /// stopped sending or the voice server refused.
    pub fn observe(&self, state: &CallState) {
        self.follow(
            &self.microphone,
            state,
            |track| state.microphone.as_ref() == Some(track),
            None,
        );
        for (opened, source) in [
            (&self.camera, MediaSource::Camera),
            (&self.screen, MediaSource::Screen),
        ] {
            self.follow(
                opened,
                state,
                |track| {
                    state
                        .sources
                        .iter()
                        .any(|sent| sent.source == source && sent.track == *track)
                },
                Some(source),
            );
        }
    }

    fn follow(
        &self,
        opened: &RefCell<Option<Opened>>,
        state: &CallState,
        holds: impl Fn(&TrackId) -> bool,
        source: Option<MediaSource>,
    ) {
        let mut opened = opened.borrow_mut();
        let Some(held) = opened.as_mut() else {
            return;
        };
        let refused = source.is_some_and(|source| {
            state
                .source_refused
                .as_ref()
                .is_some_and(|refusal| refusal.source == source)
        });
        let fate = if holds(&held.track) {
            held.held = true;
            Fate::Kept
        } else if held.held || (held.given && held.clear && refused) {
            Fate::Closed
        } else {
            Fate::Kept
        };
        if !refused {
            held.clear = true;
        }
        if let Fate::Closed = fate
            && let Some(closed) = opened.take()
        {
            self.webrtc.close_track(&closed.track);
        }
    }

    pub fn webrtc(&self) -> &Arc<WebRtc> {
        &self.webrtc
    }
}
