//! What a desktop's calls have of their own: Google's WebRTC, whose audio device module opens the
//! microphone, lists the devices by polling, and plays the call's sounds and rings; and the
//! capture helper, which adds a game's sound to a share.

use super::*;
use crate::sounds::{CallSpeaker, loop_on, notification_output, start_loop};
use aspen_client_webrtc::Audio;
use futures::channel::oneshot;
use voice_client::outside::Outside;
use voice_client::sounds::SoundCue;

/// Carries each snapshot from the engine's thread to the window's, and plays the call's sounds
/// on the engine's thread as it gives them.
struct Forward {
    told: mpsc::UnboundedSender<Told>,
    webrtc: Arc<WebRtc>,
}

impl CallObserver for Forward {
    fn state_changed(&self, state: &CallState) {
        let _ = self
            .told
            .unbounded_send(Told::State(Box::new(state.clone())));
    }

    fn play_sound(&self, cue: SoundCue) {
        super::super::sounds::play(&self.webrtc, cue);
    }
}

/// The engine's observer.
pub(super) fn observer(
    told: mpsc::UnboundedSender<Told>,
    webrtc: Arc<WebRtc>,
    _: &Sync,
) -> Arc<dyn CallObserver> {
    Arc::new(Forward { told, webrtc })
}

/// What a desktop's calls keep beside the rest.
#[derive(Default)]
pub(super) struct Own {
    /// The game's share asked for, until it starts or comes to nothing.
    game: Option<GameShare>,
    /// Tells the window, by the share's serial, that the capture helper's capture of its sound
    /// ended without being asked to, from the helper's thread.
    capture_ends: Option<mpsc::UnboundedSender<u64>>,
    _capture_ends: Option<Task<()>>,
}

/// An application's sound for a game's share, as the capture helper listed it.
#[derive(Clone, Debug, PartialEq)]
pub struct GameSound {
    /// The helper's sound kind that captures one application.
    pub kind: String,
    /// The application's settings as the listing gave them.
    pub settings: serde_json::Value,
}

/// A game's share asked for (`Calls::start_game_share`), until it starts or comes to nothing.
struct GameShare {
    serial: u64,
    sound: Option<GameSound>,
    /// Told once the share started, or why the capture helper could not start its sound;
    /// dropped when the share comes to nothing else (the picker declined, or a failure the call
    /// bar shows).
    told: oneshot::Sender<Result<(), String>>,
}

impl Devices {
    /// What the system lists now, or `listed` where a driver set it (`CallDevices`). PulseAudio is
    /// asked for its microphones and speakers, so this can take some milliseconds.
    fn read(webrtc: &WebRtc, listed: Option<&CallDevices>) -> Devices {
        if let Some(listed) = listed {
            return listed
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
        }
        Devices {
            microphones: webrtc.devices(true),
            speakers: webrtc.devices(false),
            cameras: webrtc.cameras(),
        }
    }
}

/// How often a [`DeviceWatch`] reads the devices again: nothing tells of a device coming or
/// going (WebRTC's audio device module on Linux has no such callback), so a change shows within
/// this.
const DEVICE_POLL: std::time::Duration = std::time::Duration::from_secs(2);

/// Keeps [`Calls::devices`] current for as long as it is held, as a list of them shows
/// (`Calls::watch_devices`).
#[must_use = "the devices are kept current only while the watch is held"]
pub struct DeviceWatch {
    _polling: Task<()>,
}

/// The camera to open: the one `CallCamera` names, else the one the user chose, else the first
/// that opens.
fn camera_choice(sync: &Sync, engine: &CallEngine, cx: &App) -> CameraChoice {
    cx.try_global::<CallCamera>().map_or_else(
        || {
            let choice = sync.preferences().device(&VIDEO_INPUT);
            let cameras = engine.webrtc().cameras();
            CameraChoice::Device(chosen(&choice, &cameras).map(|camera| camera.id.clone()))
        },
        |camera| camera.0.clone(),
    )
}

/// Whether the user's own picture from `track`, a camera, is shown as a mirror would: a desktop's
/// cameras all face whoever uses them.
pub(super) fn mirrors(_: &WebRtc, _: &TrackId) -> bool {
    true
}

impl Calls {
    /// Turns the camera on: the one `CallCamera` names, else the one the user chose, else the
    /// first that opens.
    pub fn start_camera(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        self.camera_failure = None;
        let choice = camera_choice(&self.sync, engine, cx);
        let opened = engine.start_camera(&choice, self.refused(MediaSource::Camera));
        self.camera_opened(opened, cx);
    }

    /// Moves the camera sent to the one chosen now, on its sender with no new offer
    /// (`CallEngine::swap_camera`); a camera that cannot open turns the camera off, saying why.
    pub(super) fn swap_camera(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        self.camera_failure = None;
        let choice = camera_choice(&self.sync, engine, cx);
        let opened = engine.swap_camera(&choice);
        self.camera_opened(opened, cx);
    }

    /// No camera is ever still opening.
    pub(super) fn forget_camera(&mut self) {}

    /// Reads the system's devices again, as a list of them opens; nothing where WebRTC cannot
    /// start.
    pub fn list_devices(&mut self, cx: &mut Context<Self>) {
        let webrtc = match self.webrtc(cx) {
            Ok(webrtc) => webrtc,
            Err(reason) => {
                log::warn!("no devices are listed, as WebRTC could not start: {reason}");
                return;
            }
        };
        self.devices = Devices::read(&webrtc, cx.try_global::<CallDevices>());
        cx.notify();
    }

    /// Reads the system's devices now and then every [`DEVICE_POLL`] for as long as the watch
    /// is held, off the main thread, telling observers only of a change; nothing more where
    /// WebRTC cannot start.
    pub fn watch_devices(&mut self, cx: &mut Context<Self>) -> DeviceWatch {
        self.list_devices(cx);
        let webrtc = self.webrtc.clone();
        let listed = cx.try_global::<CallDevices>().cloned();
        DeviceWatch {
            _polling: cx.spawn(async move |calls, cx| {
                let Some(webrtc) = webrtc else {
                    return;
                };
                loop {
                    cx.background_executor().timer(DEVICE_POLL).await;
                    let (reading, listed) = (webrtc.clone(), listed.clone());
                    let read = cx
                        .background_spawn(async move { Devices::read(&reading, listed.as_ref()) })
                        .await;
                    let updated = calls.update(cx, |calls, cx| {
                        if calls.devices != read {
                            calls.devices = read;
                            cx.notify();
                        }
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }),
        }
    }

    /// Starts `sound` over and over: through the call's WebRTC when it plays `under_call`, and
    /// else through the speaker notification sounds play through.
    pub(super) fn ring(
        &mut self,
        sound: Sound,
        under_call: bool,
        cx: &mut Context<Self>,
    ) -> Option<Looping> {
        if !under_call {
            return start_loop(sound, &notification_output(&self.sync), cx);
        }
        match self.webrtc(cx) {
            Ok(webrtc) => loop_on(&webrtc, sound),
            Err(reason) => {
                log::warn!("the {sound:?} cannot be played: {reason}");
                None
            }
        }
    }

    /// Tells the app's sounds of this account's call while the user is in it, and the speaker
    /// it plays to, so a sound for that speaker plays through the call and its echo canceller
    /// hears it (`crate::sounds`).
    pub(super) fn follow_speaker(&self, cx: &mut App) {
        let in_call = self.engine.is_some()
            && match self.state.status {
                CallStatus::Joining | CallStatus::Connected | CallStatus::Rejoining => true,
                CallStatus::Idle | CallStatus::Failed => false,
            };
        let Some(webrtc) = &self.webrtc else {
            return;
        };
        let held = &mut cx.default_global::<CallSpeaker>().0;
        if in_call {
            let output = self
                .applied
                .as_ref()
                .map_or(DeviceChoice::Default, |applied| applied.output.clone());
            *held = Some((Arc::downgrade(webrtc), output));
        } else if held
            .as_ref()
            .is_some_and(|(held, _)| std::ptr::eq(held.as_ptr(), Arc::as_ptr(webrtc)))
        {
            *held = None;
        }
    }

    /// The account's WebRTC, made now if it is not yet, with the devices chosen.
    pub(super) fn webrtc(&mut self, cx: &mut Context<Self>) -> Result<Arc<WebRtc>, String> {
        if let Some(webrtc) = &self.webrtc {
            return Ok(webrtc.clone());
        }
        let audio = cx
            .try_global::<CallAudio>()
            .map_or(Audio::System, |audio| audio.0.clone());
        let webrtc = WebRtc::new(
            audio,
            super::super::engine::speaker(),
            super::super::engine::video_codecs(cx),
        )?;
        self.webrtc = Some(webrtc.clone());
        self.apply_devices(cx);
        Ok(webrtc)
    }

    /// Gives WebRTC the microphone, the speaker, and the input volume of `wanted` that differ
    /// from `before`.
    pub(super) fn give_devices(
        &mut self,
        webrtc: &Arc<WebRtc>,
        before: Option<&Applied>,
        wanted: &Applied,
        _: &mut Context<Self>,
    ) {
        for (recording, choice, was) in [
            (true, &wanted.input, before.map(|before| &before.input)),
            (false, &wanted.output, before.map(|before| &before.output)),
        ] {
            if was != Some(choice) {
                let devices = webrtc.devices(recording);
                let index = chosen(choice, &devices).map(|device| device.index);
                if !webrtc.use_device(recording, index) {
                    log::warn!("the audio device module refused device {index:?}");
                }
            }
        }
        if before.map(|before| before.input_volume) != Some(wanted.input_volume) {
            webrtc.set_input_volume(wanted.input_volume);
        }
    }

    /// The microphone's track is made before joining, and opens no device (`CallEngine::join`),
    /// so there is nothing to follow.
    pub(super) fn follow_microphone(&mut self) {}

    pub(super) fn forget_microphone(&mut self) {}

    pub(super) fn microphone_failed(&self) -> bool {
        false
    }

    /// Why the user's microphone did not open and what they can do of it, where more is known than
    /// the engine says: never here, where it opens as the call sends it.
    pub fn microphone_refusal(&self) -> Option<String> {
        None
    }

    pub(super) fn dismiss_microphone(&mut self) {}

    /// Follows the capture helper's ends for as long as the engine lasts.
    pub(super) fn follow_captures(&mut self, cx: &mut Context<Self>) {
        let (capture_ends, mut ended) = mpsc::unbounded();
        self.own.capture_ends = Some(capture_ends);
        self.own._capture_ends = Some(cx.spawn(async move |calls, cx| {
            while let Some(serial) = ended.next().await {
                if calls
                    .update(cx, |calls, cx| calls.capture_ended(serial, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// The share asked for came to nothing, or another takes its place: a game's answer is
    /// dropped with it.
    pub(super) fn forget_game(&mut self) {
        self.own.game = None;
    }

    /// Shares a game as the Linux desktop does (`GameCaptureDialog`'s button): the picture is
    /// picked as `start_share`'s is, marked as motion so that it keeps its frame rate, and
    /// `sound`, the application's the capture helper sends, goes beside it. The answer is told
    /// once the share started, or with the helper's reason when it could not start the sound (the
    /// share then stopped whole); it is dropped unanswered when the share comes to nothing
    /// otherwise, the picker declined or a failure the call bar shows.
    pub fn start_game_share(
        &mut self,
        sound: Option<GameSound>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (told, answer) = oneshot::channel();
        if !self.sharing()
            && let Some(serial) = self.share(ScreenContent::Motion, window, cx)
        {
            self.own.game = Some(GameShare {
                serial,
                sound,
                told,
            });
        }
        answer
    }

    /// Asks the capture helper what it can capture, once a call is joined, for the share
    /// control to offer a game when it can (`ShareControl`'s listing); without a helper the
    /// screen alone is offered at once.
    pub(super) fn list_games(&mut self, cx: &mut Context<Self>) {
        let helper = super::super::capture::helper(cx);
        if !helper.available() {
            self.games = Games::Asked(ShareOffer::Screen);
            return;
        }
        self.games = Games::Asked(ShareOffer::Listing);
        cx.spawn(async move |calls, cx| {
            let offer = match helper.kinds().await {
                Ok(catalogue) if catalogue.offers_games(cfg!(debug_assertions)) => ShareOffer::Menu,
                Ok(_) => ShareOffer::Screen,
                Err(error) => {
                    log::error!("the capture helper could not say what it can capture: {error}");
                    ShareOffer::Screen
                }
            };
            let _ = calls.update(cx, |calls, cx| {
                // A call left meanwhile asks again in the next.
                if calls.games == Games::Asked(ShareOffer::Listing) {
                    calls.games = Games::Asked(offer);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Sends the sound of the game's share `serial` beside its picture, `track`, just picked,
    /// or tells the dialog it started when it has none.
    pub(super) fn send_game_sound(&mut self, serial: u64, track: &TrackId, cx: &mut Context<Self>) {
        let Some(game) = self.own.game.take_if(|game| game.serial == serial) else {
            return;
        };
        let Some(sound) = game.sound else {
            let _ = game.told.send(Ok(()));
            return;
        };
        let (Some(engine), Some(ends)) = (&self.engine, &self.own.capture_ends) else {
            return;
        };
        let ends = ends.clone();
        let sender = super::super::capture::Sound::new(
            super::super::capture::helper(cx),
            sound.kind,
            &sound.settings,
            game.told,
            Arc::new(move || {
                let _ = ends.unbounded_send(serial);
            }),
        );
        engine.share_sound(track, Outside(Arc::new(sender)));
    }

    /// The capture helper's capture of the share `serial`'s sound ended without being asked
    /// to (the helper exited): the share stops whole, as the user's stop does.
    fn capture_ended(&mut self, serial: u64, cx: &mut Context<Self>) {
        if serial == self.share_serial {
            self.stop_share(cx);
        }
    }
}

/// Whether the system's picker shares screens or windows (`ScreenChoice::System`). On Linux that
/// is xdg-desktop-portal's ScreenCast: a desktop where no portal answers, or whose portal has no
/// ScreenCast or offers it nothing to share, has no way to share a screen. On macOS it is
/// ScreenCaptureKit's picker, which macOS has from 14.
#[cfg(target_os = "linux")]
pub(super) async fn picker_shares_screens() -> bool {
    use ashpd::desktop::screencast::{Screencast, SourceType};
    let types = match Screencast::new().await {
        Ok(portal) => portal.available_source_types().await,
        Err(error) => Err(error),
    };
    match types {
        Ok(types) => types.intersects(SourceType::Monitor | SourceType::Window),
        Err(error) => {
            log::info!("the desktop portal shares no screens: {error}");
            false
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) async fn picker_shares_screens() -> bool {
    aspen_client_webrtc::screen_picker_available()
}
