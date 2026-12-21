//! What a browser's calls have of their own: the microphone, which asks the user as it opens, so
//! it opens only once the call says they may speak (`CallObserver::microphone_wanted`), and
//! closes as soon as no call holds it, since the browser shows it in use until then; the camera
//! and a shared screen, which ask the user too; the devices, which the browser lists and tells
//! the changes of (`crate::web_devices`); and the call's sounds and rings, which Web Audio plays
//! (`crate::sounds`), as the browser cancels the echo of everything the page plays.

use super::*;
use crate::calls::engine::Released;
use crate::sounds::{media_output, notification_output, start_loop};
use crate::web_devices::{Permission, WebDevices, camera_of, microphone_of, speaker_of};
use aspen_client_webrtc::{CameraError, MicrophoneError, Screen, ScreenError};
use send_wrapper::SendWrapper;
use voice_client::sounds::SoundCue;

/// Carries each snapshot to the window, in the engine's order with its asks for a microphone,
/// and plays the call's sounds as it gives them.
struct Forward {
    told: mpsc::UnboundedSender<Told>,
    sync: SendWrapper<Sync>,
}

impl CallObserver for Forward {
    fn state_changed(&self, state: &CallState) {
        let _ = self
            .told
            .unbounded_send(Told::State(Box::new(state.clone())));
    }

    fn play_sound(&self, cue: SoundCue) {
        super::super::sounds::play(&media_output(&self.sync), cue);
    }

    /// The window opens it, or says it could not (`Calls::microphone_opened`).
    fn microphone_wanted(&self) -> bool {
        self.told.unbounded_send(Told::MicrophoneWanted).is_ok()
    }
}

/// The engine's observer.
pub(super) fn observer(
    told: mpsc::UnboundedSender<Told>,
    _: Arc<WebRtc>,
    sync: &Sync,
) -> Arc<dyn CallObserver> {
    Arc::new(Forward {
        told,
        sync: SendWrapper::new(sync.clone()),
    })
}

/// What a browser's calls keep beside the rest.
#[derive(Default)]
pub(super) struct Own {
    /// The devices the browser lists, from the first list of them shown.
    listing: Option<(Entity<WebDevices>, Subscription)>,
    /// Told apart from any opening before it: the microphone it opens is sent only while no
    /// later one was asked for and none of what ends it came between.
    opening: u64,
    /// Why the microphone last asked for did not open, until dismissed or asked for again.
    refusal: Option<MicrophoneError>,
    /// As `opening`, of the camera.
    opening_camera: u64,
    /// As `opening`, of the screen.
    opening_screen: u64,
    /// Whether the browser's picker of what to share is open.
    picking_screen: bool,
    _routing: Option<Task<()>>,
}

/// Why a microphone is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opening {
    /// The call has none.
    Wanted,
    /// The user chose another while one is sent, which goes on being sent if this fails.
    Replacing,
}

/// Whether the user's own picture from `track`, a camera, is shown as a mirror would: every one's
/// but the back camera of a phone.
pub(super) fn mirrors(webrtc: &WebRtc, track: &TrackId) -> bool {
    webrtc.faces_user(track)
}

/// [`Calls::devices`] is current for as long as the calls are, once this has been asked for: the
/// browser tells of each change, and nothing polls it.
#[must_use = "the devices are kept current only while the watch is held"]
pub struct DeviceWatch;

impl Calls {
    pub fn watch_devices(&mut self, cx: &mut Context<Self>) -> DeviceWatch {
        if self.own.listing.is_none() {
            let listing = cx.new(WebDevices::new);
            let following = cx.observe(&listing, |calls, listing, cx| {
                let devices = listing.read(cx).shown();
                if calls.devices != devices {
                    calls.devices = devices;
                    cx.notify();
                }
            });
            self.own.listing = Some((listing, following));
        }
        DeviceWatch
    }

    /// Asks the user for `permission`, and lists the devices it names.
    pub fn allow_devices(&mut self, permission: Permission, cx: &mut Context<Self>) {
        if let Some((listing, _)) = &self.own.listing {
            listing.update(cx, |listing, cx| listing.ask(permission, cx));
        }
    }

    /// Opens the microphone chosen and gives it to the call, closing it again where the call no
    /// longer wants it by the time the user has allowed it.
    pub(super) fn open_microphone(&mut self, opening: Opening, cx: &mut Context<Self>) {
        let Some(webrtc) = self.webrtc.clone() else {
            return;
        };
        self.own.refusal = None;
        self.own.opening += 1;
        let serial = self.own.opening;
        let choice = self.sync.preferences().device(&AUDIO_INPUT);
        // Not held: a task let go of while the browser asks the user would leave what they then
        // allow open, with nothing to close it.
        cx.spawn(async move |calls, cx| {
            let id = microphone_of(&choice).await;
            let opened = webrtc.open_microphone(id.as_deref()).await;
            let track = opened.as_ref().ok().cloned();
            let taken = calls.update(cx, |calls, cx| {
                calls.own.opening == serial && calls.microphone_opened(opening, &choice, opened, cx)
            });
            if !matches!(taken, Ok(true))
                && let Some(track) = track
            {
                webrtc.close_track(&track);
            }
        })
        .detach();
    }

    /// Gives the call the microphone `opened`, or tells it there is none; whether it took one.
    fn microphone_opened(
        &mut self,
        opening: Opening,
        choice: &DeviceChoice,
        opened: Result<TrackId, MicrophoneError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(engine) = &self.engine else {
            return false;
        };
        match opened {
            Ok(track) => {
                engine.give_microphone(track);
                // A browser may name its devices, and so let one be chosen, only while it
                // captures.
                if let Some((listing, _)) = &self.own.listing {
                    listing.update(cx, |listing, cx| listing.read_again(cx));
                }
                self.route(cx);
                if self.sync.preferences().device(&AUDIO_INPUT) != *choice {
                    self.open_microphone(Opening::Replacing, cx);
                }
                true
            }
            Err(reason) => {
                log::warn!("the microphone did not open ({opening:?}): {reason:?}");
                if opening == Opening::Wanted {
                    engine.engine().set_microphone(None);
                    self.own.refusal = Some(reason);
                    cx.notify();
                }
                false
            }
        }
    }

    /// Closes the microphone, and lets go of one still opening, once the call has ended or does
    /// not let the user speak. A join or a rejoin keeps it, as moving to another call does.
    pub(super) fn follow_microphone(&mut self) {
        let keeps = match self.state.status {
            CallStatus::Joining | CallStatus::Rejoining => true,
            CallStatus::Connected => self.state.grants.speak,
            CallStatus::Idle | CallStatus::Failed => false,
        };
        if !keeps {
            self.forget_microphone();
            if let Some(engine) = &self.engine {
                engine.close_microphone();
            }
        }
    }

    /// Lets go of a microphone still opening, which is closed as soon as it has.
    pub(super) fn forget_microphone(&mut self) {
        self.own.opening += 1;
    }

    /// Turns the camera on: the one the user chose, else the first that opens, which asks them
    /// where they have not allowed it.
    pub fn start_camera(&mut self, cx: &mut Context<Self>) {
        if self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.camera().is_none())
            && !self.camera_on()
        {
            self.open_camera(None, cx);
        }
    }

    /// Moves the camera sent to the one chosen now, on its sender with no new offer; a camera
    /// that cannot open turns the camera off, saying why.
    pub(super) fn swap_camera(&mut self, cx: &mut Context<Self>) {
        let released = self.engine.as_ref().and_then(CallEngine::release_camera);
        if released.is_some() {
            self.open_camera(released, cx);
        }
    }

    /// Opens the camera chosen and sends it, in place of the one `released`.
    fn open_camera(&mut self, released: Option<Released>, cx: &mut Context<Self>) {
        let Some(webrtc) = self.webrtc.clone() else {
            return;
        };
        self.camera_failure = None;
        self.own.opening_camera += 1;
        let serial = self.own.opening_camera;
        let choice = self.sync.preferences().device(&VIDEO_INPUT);
        // Not held, as the microphone's is not.
        cx.spawn(async move |calls, cx| {
            let id = camera_of(&choice).await;
            let opened = webrtc.open_camera(id.as_deref()).await;
            let track = opened.as_ref().ok().cloned();
            let taken = calls.update(cx, |calls, cx| {
                calls.own.opening_camera == serial
                    && calls.camera_answered(released, &choice, opened, cx)
            });
            let Some(track) = track else {
                return;
            };
            if !matches!(taken, Ok(true)) {
                return webrtc.close_track(&track);
            }
            // A camera that goes, unplugged or taken by the system, is turned off.
            if webrtc.ended(&track).await.is_ok() {
                let _ = calls.update(cx, |calls, cx| {
                    let sent = calls.engine.as_ref().and_then(CallEngine::camera);
                    if sent.as_ref() == Some(&track) {
                        calls.stop_camera(cx);
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Sends the camera `opened`, or turns the camera off; whether it took one.
    fn camera_answered(
        &mut self,
        released: Option<Released>,
        choice: &DeviceChoice,
        opened: Result<TrackId, CameraError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let refused = self.refused(MediaSource::Camera);
        let Some(engine) = &self.engine else {
            return false;
        };
        let opened = match (opened, released) {
            (Ok(track), Some(released)) => {
                engine.replace_camera(released, track);
                Ok(())
            }
            (Ok(_), None) if !connected(self.state.status) || !self.state.grants.camera => {
                return false;
            }
            (Ok(track), None) => {
                engine.give_camera(track, refused);
                Ok(())
            }
            (Err(error), released) => {
                if released.is_some() {
                    engine.stop_camera();
                }
                Err(error)
            }
        };
        let took = opened.is_ok();
        if took && let Some((listing, _)) = &self.own.listing {
            listing.update(cx, |listing, cx| listing.read_again(cx));
        }
        self.camera_opened(opened, cx);
        if took && self.sync.preferences().device(&VIDEO_INPUT) != *choice {
            self.swap_camera(cx);
        }
        took
    }

    /// Lets go of a camera still opening, which is closed as soon as it has.
    pub(super) fn forget_camera(&mut self) {
        self.own.opening_camera += 1;
    }

    /// Whether the call would send a microphone that could not be opened.
    pub(super) fn microphone_failed(&self) -> bool {
        self.own.refusal.is_some() && self.state.grants.speak
    }

    /// Why the user's microphone did not open and what they can do of it; `None` when it did.
    /// What the browser says of any other failure is in the log, being in no language of the app's.
    pub fn microphone_refusal(&self) -> Option<String> {
        Some(match self.own.refusal.as_ref()? {
            MicrophoneError::Denied => tr::settings::microphone_denied(),
            MicrophoneError::Absent => tr::settings::no_microphone(),
            MicrophoneError::Failed(_) => tr::voice::microphone_unsent(),
        })
    }

    pub(super) fn dismiss_microphone(&mut self) {
        self.own.refusal = None;
    }

    /// Starts `sound` over and over: to the speaker the call plays to when it plays
    /// `under_call`, and else to the one notification sounds play to.
    pub(super) fn ring(
        &mut self,
        sound: Sound,
        under_call: bool,
        _: &mut Context<Self>,
    ) -> Option<Looping> {
        let output = if under_call {
            media_output(&self.sync)
        } else {
            notification_output(&self.sync)
        };
        start_loop(sound, &output)
    }

    /// The browser cancels the echo of whatever the page plays, through whichever speaker, so
    /// the app's sounds need not know of the call.
    pub(super) fn follow_speaker(&self, _: &mut App) {}

    /// The account's WebRTC, made now if it is not yet, with the devices chosen.
    pub(super) fn webrtc(&mut self, cx: &mut Context<Self>) -> Result<Arc<WebRtc>, String> {
        if let Some(webrtc) = &self.webrtc {
            return Ok(webrtc.clone());
        }
        let webrtc = WebRtc::new(Box::new(crate::sounds::ended));
        self.webrtc = Some(webrtc.clone());
        self.apply_devices(cx);
        Ok(webrtc)
    }

    /// Gives WebRTC the microphone, the speaker, and the input volume of `wanted` that differ
    /// from `before`; the microphone only while one is open, as the next opened is the one
    /// chosen then.
    pub(super) fn give_devices(
        &mut self,
        webrtc: &Arc<WebRtc>,
        before: Option<&Applied>,
        wanted: &Applied,
        cx: &mut Context<Self>,
    ) {
        if before.map(|before| before.input_volume) != Some(wanted.input_volume) {
            webrtc.set_input_volume(wanted.input_volume);
        }
        if before.map(|before| &before.output) != Some(&wanted.output) {
            self.route(cx);
        }
        let sends = self.engine.as_ref().is_some_and(CallEngine::has_microphone);
        if sends && before.map(|before| &before.input) != Some(&wanted.input) {
            self.open_microphone(Opening::Replacing, cx);
        }
    }

    /// Plays the call to the speaker chosen, found among those the browser lists now.
    fn route(&mut self, cx: &mut Context<Self>) {
        let Some(webrtc) = self.webrtc.clone() else {
            return;
        };
        let choice = self.sync.preferences().device(&AUDIO_OUTPUT);
        self.own._routing = Some(cx.spawn(async move |_, _| {
            webrtc.use_speaker(speaker_of(&choice).await);
        }));
    }

    /// A browser captures no game.
    pub(super) fn list_games(&mut self, _: &mut Context<Self>) {
        self.games = Games::Asked(ShareOffer::Screen);
    }

    /// Nothing tells of a share but the future it is opened by (`start_share`).
    pub(super) fn follow_shares(&mut self, _: &mut Context<Self>) {}

    /// Has the browser ask the user what to share, and sends it, its sound too where they share
    /// that, until they stop it here or with the browser's own control. One they decline is let go
    /// unsaid. Called in the press that asks for it, without which a browser refuses.
    pub fn start_share(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(webrtc) = self.webrtc.clone() else {
            return;
        };
        if self.sharing() != Sharing::No || !self.may_share() {
            return;
        }
        self.share_failure = None;
        self.own.opening_screen += 1;
        self.own.picking_screen = true;
        let serial = self.own.opening_screen;
        let picking = webrtc.open_screen();
        // Not held, as the microphone's is not.
        cx.spawn(async move |calls, cx| {
            let picked = picking.await;
            let screen = picked.as_ref().ok().cloned();
            let taken = calls.update(cx, |calls, cx| {
                calls.own.opening_screen == serial && calls.screen_picked(picked, cx)
            });
            let Some(screen) = screen else {
                return;
            };
            if !matches!(taken, Ok(true)) {
                return webrtc.close_track(&screen.picture);
            }
            if webrtc.ended(&screen.picture).await.is_ok() {
                let _ = calls.update(cx, |calls, cx| {
                    if calls.engine.as_ref().and_then(CallEngine::screen) == Some(screen.picture) {
                        calls.stop_share(cx);
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn choosing_share(&self) -> bool {
        self.own.picking_screen
    }

    /// Whether the call takes a share now.
    fn may_share(&self) -> bool {
        connected(self.state.status) && self.state.grants.share_screen
    }

    /// Sends the screen `picked`, or says why there is none; whether it took one.
    fn screen_picked(
        &mut self,
        picked: Result<Screen, ScreenError>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.own.picking_screen = false;
        let refused = self.refused(MediaSource::Screen);
        let taken = match picked {
            Ok(screen) => match &self.engine {
                Some(engine) if self.may_share() => {
                    engine.give_screen(screen, refused);
                    true
                }
                Some(_) | None => false,
            },
            Err(ScreenError::Declined) => false,
            Err(ScreenError::Unsupported) => {
                self.share_failure = Some(ShareFailure::Unsupported);
                false
            }
            Err(ScreenError::Failed(error)) => {
                log::error!("the screen could not be shared: {error}");
                self.share_failure = Some(ShareFailure::Failed);
                false
            }
        };
        self.follow_video(cx);
        cx.notify();
        taken
    }

    /// Lets go of a screen still being picked, which is closed as soon as it is.
    pub(super) fn forget_share(&mut self) {
        self.own.opening_screen += 1;
        self.own.picking_screen = false;
    }
}

/// Whether a share is offered: not in the browsers of phones, which capture no screen.
pub(super) fn may_capture_screens() -> bool {
    aspen_client_webrtc::screen_capture_available()
}
