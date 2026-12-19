//! One account's call, as the views see it: the engine's latest snapshot, carried from the
//! engine's thread to the window's, and the commands the call bar, the voice screen, and a
//! person's menu give. The engine starts with the first join and lasts as long as the account's
//! screen; a build whose WebRTC cannot start says why where the call would show.
//!
//! Video is watched only while the joined call's screen shows (`show_stage`), as the TypeScript
//! client's `showVideo` does: then the engine is asked for every screen and camera the others
//! send (it takes the first `max_watched_video`), and the pictures of those it gives, of the
//! user's camera (mirrored, as a mirror shows them), and of their share are held for the screen
//! to draw (`video::Videos`).

use super::engine::CallEngine;
use super::files::HeldFile;
use super::source_picker::{self, Offered, Picker};
use super::video::{Bound, Videos, Wanted};
use crate::sounds::{Looping, Sound};
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    AUDIO_INPUT, AUDIO_OUTPUT, DeviceChoice, INPUT_VOLUME, OUTPUT_VOLUME, VIDEO_INPUT,
    effective_stream_volume, effective_user_volume,
};
use aspen_client_core::sync::{CallEvent, Sync};
use aspen_client_io::Io;
use aspen_client_webrtc::{
    Audio, CameraChoice, CameraError, Device, ScreenChoice, ScreenContent, ShareState, Shareable,
    SourceId, WebRtc,
};
use aspen_wire::voice::VoiceSessionEndReason;
use aspen_wire::{ChannelId, UserId};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;
use voice_client::peer_connection::TrackId;
use voice_client::state::{
    CallObserver, CallState, CallStatus, EndedReason, FilesState, SessionEndReason,
};
use voice_protocol::signal::{MediaKind, MediaSource, TransferMode, WatchedVideo};

#[cfg(native_media)]
mod native;
#[cfg(native_media)]
use native as platform;
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
use web as platform;

pub use platform::DeviceWatch;
#[cfg(native_media)]
pub use platform::GameSound;

/// What the engine tells, in the order it does.
enum Told {
    State(Box<CallState>),
    /// Someone who may speak is in the call, or joining it, with no microphone open
    /// (`CallObserver::microphone_wanted`).
    #[cfg(target_family = "wasm")]
    MicrophoneWanted,
}

/// A picture of the call made full screen (`ScreenTile`'s `expandable`): someone's camera, or a
/// shared screen, `None` for the user's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expanded {
    Camera(UserId),
    Screen(Option<UserId>),
}

/// Where this app's calls take their sound from and play it: the system's microphone and
/// speakers unless set, or a tone measured instead of played, which the drivers set so a call
/// they drive neither opens the machine's microphone nor plays aloud.
#[derive(Clone)]
pub struct CallAudio(pub Audio);

impl Global for CallAudio {}

/// The camera this app's calls send in place of the one the user chose, which the drivers set
/// to the pattern.
#[derive(Clone)]
pub struct CallCamera(pub CameraChoice);

impl Global for CallCamera {}

/// What this app's calls share in place of the portal's picker, which the drivers set to the
/// pattern.
#[derive(Clone)]
pub struct CallScreen(pub ScreenChoice);

impl Global for CallScreen {}

/// The screens and windows the app's own picker lists in place of the machine's, which the
/// drivers set to force that picker where the system would open its own, and to keep it from
/// capturing the machine's screens or asking its permission; the source picked is shared as the
/// pattern.
#[derive(Clone)]
pub struct CallSources(pub Vec<Shareable>);

impl Global for CallSources {}

/// The devices this app's calls list in place of the system's, which the drivers set so the lists
/// they open hold devices of their own, never the machine's, and change while open as they
/// change these.
#[derive(Clone)]
pub struct CallDevices(pub Arc<std::sync::Mutex<Devices>>);

impl Global for CallDevices {}

/// The devices the system lists, as last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Devices {
    pub microphones: Vec<Device>,
    pub speakers: Vec<Device>,
    pub cameras: Vec<Device>,
    /// Whether the browser names the microphones and speakers, which are listed only then;
    /// `None` until it has answered.
    #[cfg(target_family = "wasm")]
    pub access: Option<crate::web_devices::Access>,
}

/// The device preferences as last given to WebRTC.
#[derive(Clone, PartialEq)]
struct Applied {
    input: DeviceChoice,
    output: DeviceChoice,
    input_volume: f64,
    camera: DeviceChoice,
}

/// The device of `devices` that `choice` means, by `DeviceChoice::resolve`; `None` for the
/// system's default, a device that is gone, and a name that more than one device has, since
/// a device known only by its name cannot be told from another of that name.
pub fn chosen<'a>(choice: &DeviceChoice, devices: &'a [Device]) -> Option<&'a Device> {
    let id = choice.resolve(
        devices
            .iter()
            .map(|device| (device.id.as_str(), device.name.as_str())),
    )?;
    let mut matching = devices.iter().filter(|device| device.id == id);
    let device = matching.next()?;
    matching.next().is_none().then_some(device)
}

/// Why the camera is not sent, until dismissed or tried again (`CameraProblem` in the
/// TypeScript client). A desktop asks no permission of its cameras, so none is denied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraFailure {
    /// The system lists no camera.
    None,
    /// None of the cameras opened.
    Failed,
    /// The voice server would not take it.
    Unsent,
}

/// Why the screen is not shared, until dismissed or tried again. Declining in the portal's
/// picker is the user's choice and no failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareFailure {
    /// The desktop offers no way to share a screen: no picker of its own (no portal answers for
    /// its ScreenCast) and none of the app's (`source_picker::choose`).
    Unsupported,
    /// The capture failed before anything was picked, or WebRTC made no track.
    Failed,
    /// The voice server would not take it.
    Unsent,
}

/// What the share control offers while the user is not sharing (`ShareControl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareOffer {
    /// The screen alone: there is no capture helper, it could not list, or it can capture
    /// nothing to go with a share.
    Screen,
    /// Nothing yet, while the capture helper says what it can capture: sharing the screen alone
    /// meanwhile would leave out what the menu adds.
    Listing,
    /// A menu of the screen or a game (`game::open`).
    #[cfg(native_media)]
    Menu,
}

/// What the share control offers of `offer` on a call that can do what `capabilities` say:
/// nothing where it would share the screen alone and the call cannot capture one, as
/// `ShareControl` offers nothing without `hasScreenCapture`; a game's menu and the wait for the
/// helper's listing stay offered.
fn offered(offer: ShareOffer, capabilities: super::Capabilities) -> Option<ShareOffer> {
    match offer {
        ShareOffer::Screen => capabilities.screen_capture.then_some(offer),
        ShareOffer::Listing => Some(offer),
        #[cfg(native_media)]
        ShareOffer::Menu => Some(offer),
    }
}

/// What the call has heard of the capture helper's listing for its share control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Games {
    /// Not asked in this call yet.
    Unasked,
    Asked(ShareOffer),
}

/// Why the user's own sources are not sent, as the call bar says under its buttons, each until
/// dismissed or the source is sent again. The bar destructures it whole, so a source added here
/// is one it must say something of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsent {
    /// The voice server would not take the microphone, which the engine then stopped sending.
    pub microphone: bool,
    pub camera: Option<CameraFailure>,
    pub share: Option<ShareFailure>,
}

impl Unsent {
    /// From the engine's `state`, and why the camera and the screen last failed to open here
    /// (`camera`, `share`), which a source sent since outlives.
    pub fn of(
        state: &CallState,
        camera: Option<CameraFailure>,
        share: Option<ShareFailure>,
    ) -> Unsent {
        let sent = |source: MediaSource| state.sources.iter().any(|sent| sent.source == source);
        let refused = |source: MediaSource| {
            state
                .source_refused
                .as_ref()
                .is_some_and(|refusal| refusal.source == source)
        };
        let unsent = |source: MediaSource| !sent(source) && refused(source);
        // What failed here stands until the source is sent; the server's refusal over it.
        fn failure<F>(sent: bool, unsent: bool, opened: Option<F>, refused: F) -> Option<F> {
            if sent {
                None
            } else if unsent {
                Some(refused)
            } else {
                opened
            }
        }
        Unsent {
            microphone: unsent(MediaSource::Microphone),
            camera: failure(
                sent(MediaSource::Camera),
                unsent(MediaSource::Camera),
                camera,
                CameraFailure::Unsent,
            ),
            share: failure(
                sent(MediaSource::Screen),
                unsent(MediaSource::Screen),
                share,
                ShareFailure::Unsent,
            ),
        }
    }
}

/// One of the user's sources a line under the call bar can say is not sent, each dismissed on
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsentSource {
    Microphone,
    Camera,
    Screen,
}

impl UnsentSource {
    fn media(self) -> MediaSource {
        match self {
            UnsentSource::Microphone => MediaSource::Microphone,
            UnsentSource::Camera => MediaSource::Camera,
            UnsentSource::Screen => MediaSource::Screen,
        }
    }
}

/// Dismisses why `source` is not sent and nothing else: its failure to open here (`camera`,
/// `share`), and the voice server's refusal in `state` when that is of `source`, which the
/// caller clears from the engine when this answers true. The engine holds one refusal at a
/// time, so another source's stays.
fn dismiss(
    source: UnsentSource,
    camera: &mut Option<CameraFailure>,
    share: &mut Option<ShareFailure>,
    state: &CallState,
) -> bool {
    match source {
        UnsentSource::Microphone => {}
        UnsentSource::Camera => *camera = None,
        UnsentSource::Screen => *share = None,
    }
    state
        .source_refused
        .as_ref()
        .is_some_and(|refusal| refusal.source == source.media())
}

/// Whether the call is joined with its media flowing, the one status in which the user may send,
/// watch, and be offered what the call carries; joining, rejoining, a failure, and no call are
/// not.
pub fn connected(status: CallStatus) -> bool {
    match status {
        CallStatus::Connected => true,
        CallStatus::Idle | CallStatus::Joining | CallStatus::Rejoining | CallStatus::Failed => {
            false
        }
    }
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

/// Every account's calls at every deployment it uses, in every window: the user is in one call
/// at a time, so joining one leaves whichever other they are in (`accounts.md`).
#[derive(Default)]
struct Held(Vec<WeakEntity<Calls>>);

impl Global for Held {}

pub struct Calls {
    sync: Sync,
    io: Io,
    /// The account's WebRTC, made by the first join or the first listing of devices, and the
    /// engine's from then on.
    webrtc: Option<Arc<WebRtc>>,
    devices: Devices,
    applied: Option<Applied>,
    engine: Option<CallEngine>,
    state: CallState,
    /// The channel a join was asked for when the engine could not start, and what the call bar
    /// says in place of its call (the log says why), until the next join or a leave.
    unavailable: Option<(ChannelId, String)>,
    /// The gain each person's voice and share's sound in the call was last given, so a snapshot
    /// tells the engine only of those it has not heard of and a change of volume only of what
    /// changed.
    told: HashMap<(Uuid, MediaSource), f64>,
    /// The files received in the call, or being so, that wait for the user to save them, by the
    /// offer each came of: in a browser that cannot be told a place before a file arrives.
    held_files: HashMap<Uuid, HeldFile>,
    /// The channel whose call shows, a voice channel's screen or a DM's pane, while one does.
    stage: Option<ChannelId>,
    /// The videos the engine was last asked to watch.
    watched: Vec<WatchedVideo>,
    videos: Option<Videos>,
    camera_failure: Option<CameraFailure>,
    share_failure: Option<ShareFailure>,
    /// Tells the window what became of a share, by its serial, from its capture thread, which
    /// may tell before `WebRtc::open_screen` has returned its track.
    shares: Option<mpsc::UnboundedSender<(u64, ShareState)>>,
    /// The serial of the latest share asked for.
    share_serial: u64,
    games: Games,
    own: platform::Own,
    focused_screen: Option<Option<UserId>>,
    /// The picture asked to be full screen ([`Calls::expanded`] says whether it still shows).
    expanded: Option<Expanded>,
    /// Whether the dialog saying why the call ended has been shown for the end the engine
    /// holds (`ended::show`).
    end_shown: bool,
    /// The ringtone and the dial tone while each is wanted, `None` when it could not start: the
    /// ringtone through the speaker notification sounds play through, as the TypeScript
    /// client's `IncomingCall` plays it, and the dial tone through the call's.
    looping: HashMap<Sound, Option<Looping>>,
    _snapshots: Option<Task<()>>,
    _answering: Option<Task<()>>,
    _frames: Option<Task<()>>,
    _shares: Option<Task<()>>,
    /// Redraws the offers' countdowns while any stands (`follow_offers`).
    ticking: Option<Task<()>>,
    _call_events: Task<()>,
}

/// Why a call ended, as the engine reads it. A reason this build does not know changes nothing,
/// as the TypeScript client's `onSessionEnded` has it: the voice server's own close of the call
/// ends it.
fn end_reason(reason: VoiceSessionEndReason) -> SessionEndReason {
    match reason {
        VoiceSessionEndReason::Empty | VoiceSessionEndReason::Unrecognized => {
            SessionEndReason::Empty
        }
        VoiceSessionEndReason::ServerLost => SessionEndReason::ServerLost,
        VoiceSessionEndReason::Idle => SessionEndReason::Idle,
        VoiceSessionEndReason::ServerRemoved => SessionEndReason::ServerRemoved,
    }
}

impl Calls {
    /// The account's calls, told by `sync` of what the stream says of the user's call
    /// (`Sync::on_call_event`).
    pub fn new(sync: Sync, io: Io, cx: &mut Context<Self>) -> Calls {
        let held = cx.entity().downgrade();
        let all = &mut cx.default_global::<Held>().0;
        all.retain(|calls| calls.upgrade().is_some());
        all.push(held);
        let (events, mut heard) = mpsc::unbounded();
        sync.on_call_event(Rc::new(move |event| {
            let _ = events.unbounded_send(event);
        }));
        let call_events = cx.spawn(async move |calls, cx| {
            while let Some(event) = heard.next().await {
                if calls
                    .update(cx, |calls, _| calls.call_event(event))
                    .is_err()
                {
                    break;
                }
            }
        });
        Calls {
            sync,
            io,
            webrtc: None,
            devices: Devices::default(),
            applied: None,
            engine: None,
            state: CallState::default(),
            unavailable: None,
            told: HashMap::new(),
            held_files: HashMap::new(),
            stage: None,
            watched: Vec::new(),
            videos: None,
            camera_failure: None,
            share_failure: None,
            shares: None,
            share_serial: 0,
            games: Games::Unasked,
            own: platform::Own::default(),
            focused_screen: None,
            expanded: None,
            end_shown: false,
            looping: HashMap::new(),
            _snapshots: None,
            _answering: None,
            _frames: None,
            _shares: None,
            ticking: None,
            _call_events: call_events,
        }
    }

    /// Hands the engine what the stream says of the user's call: a call's end, which it acts on
    /// when it is its own, and a moderator's mute of the user in the call's community. Before
    /// the first join there is no engine, and no call to tell.
    fn call_event(&self, event: CallEvent) {
        let Some(engine) = &self.engine else {
            return;
        };
        match event {
            CallEvent::SessionEnded {
                session,
                channel,
                reason,
            } => engine
                .engine()
                .session_ended(session.0, channel.0, end_reason(reason)),
            CallEvent::ServerMuted { community, muted } => {
                let ours = self.state.channel.and_then(|channel| {
                    self.sync
                        .store()
                        .channel(ChannelId(channel))
                        .and_then(|held| held.community)
                });
                if ours == Some(community) {
                    engine.engine().set_server_muted(muted);
                }
            }
        }
    }

    pub fn state(&self) -> &CallState {
        &self.state
    }

    pub(super) fn io(&self) -> &Io {
        &self.io
    }

    /// The deployment's sync these calls are of.
    pub fn sync(&self) -> &Sync {
        &self.sync
    }

    /// Why this build or machine cannot join calls, after a join found it could not.
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_ref().map(|(_, reason)| reason.as_str())
    }

    /// The channel whose call the call bar is of: the call's, or the one a join that could not
    /// start was asked for.
    pub fn place(&self) -> Option<ChannelId> {
        self.channel()
            .or_else(|| self.unavailable.as_ref().map(|(channel, _)| *channel))
    }

    /// The channel of the call the user is in, joining, or failed to join.
    pub fn channel(&self) -> Option<ChannelId> {
        match self.state.status {
            CallStatus::Idle => None,
            CallStatus::Joining
            | CallStatus::Connected
            | CallStatus::Rejoining
            | CallStatus::Failed => self.state.channel.map(ChannelId),
        }
    }

    /// Joins `channel`'s call, unless the user is already in it or joining it.
    pub fn join(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let underway = match self.state.status {
            CallStatus::Idle
            | CallStatus::Joining
            | CallStatus::Connected
            | CallStatus::Rejoining => true,
            CallStatus::Failed => false,
        };
        if self.channel() == Some(channel) && underway {
            return;
        }
        self.unavailable = None;
        if self.engine.is_none()
            && let Err(reason) = self.start(cx)
        {
            log::warn!("the call engine could not start: {reason}");
            self.unavailable = Some((
                channel,
                if aspen_client_webrtc::AVAILABLE {
                    tr::voice::calls_failed_to_start()
                } else {
                    tr::voice::calls_unavailable()
                },
            ));
            cx.notify();
            return;
        }
        if let Some(engine) = &self.engine {
            engine.join(channel);
            let joined = cx.entity_id();
            // Once this update is over, so no calls are updated inside another's update.
            cx.defer(move |cx| {
                let others: Vec<Entity<Calls>> = cx
                    .default_global::<Held>()
                    .0
                    .iter()
                    .filter_map(WeakEntity::upgrade)
                    .filter(|calls| calls.entity_id() != joined)
                    .collect();
                for calls in others {
                    if calls.read(cx).channel().is_some() {
                        calls.update(cx, |calls, cx| calls.leave(cx));
                    }
                }
            });
        }
        cx.notify();
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.unavailable = None;
        if let Some(engine) = &self.engine {
            engine.leave();
        }
        self.forget_microphone();
        cx.notify();
    }

    pub fn set_muted(&self, muted: bool) {
        if let Some(engine) = &self.engine {
            engine.engine().set_muted(muted);
        }
    }

    pub fn set_deafened(&self, deafened: bool) {
        if let Some(engine) = &self.engine {
            engine.engine().set_deafened(deafened);
        }
    }

    /// Why the call ended without the user asking, the first time it is asked after the end;
    /// `None` again until another end.
    pub fn take_unshown_end(&mut self) -> Option<EndedReason> {
        let reason = self.state.ended_reason?;
        (!std::mem::replace(&mut self.end_shown, true)).then_some(reason)
    }

    /// The user has read why the call ended without them asking (`CallState::ended_reason`).
    pub fn acknowledge_end(&self) {
        if let Some(engine) = &self.engine {
            engine.engine().acknowledge_end();
        }
    }

    pub fn clear_state_refusal(&self) {
        if let Some(engine) = &self.engine {
            engine.engine().clear_state_refusal();
        }
    }

    /// Whether the user may offer files to the call they are connected to (Transfer files).
    pub fn can_transfer(&self) -> bool {
        connected(self.state.status) && self.state.grants.transfer_files
    }

    /// The call's files: offers, this device's transfers, everyone's links, and a file command
    /// that failed.
    pub fn files(&self) -> &FilesState {
        &self.state.files
    }

    /// Offers the file at `path`, or in a browser the one of that reference, to the call as
    /// `name`, standing `valid_for_seconds`, letting
    /// receivers connect directly when `allow_direct`. The engine opens it for its size first,
    /// and says so in `files().failure` when it cannot.
    pub fn offer_file(
        &self,
        path: String,
        name: String,
        allow_direct: bool,
        valid_for_seconds: u32,
    ) {
        if let Some(engine) = &self.engine {
            engine
                .engine()
                .offer_file(Uuid::now_v7(), path, name, allow_direct, valid_for_seconds);
        }
    }

    pub fn withdraw_offer(&self, offer: Uuid) {
        if let Some(engine) = &self.engine {
            engine.engine().withdraw_offer(offer);
        }
    }

    /// Accepts `offer` in `mode`, writing the file to `path`, or in a browser the place of that
    /// reference, which the user chose.
    /// Receives `offer` into the place the engine knows as `place`; `held` is the file itself
    /// where the user saves it once it has arrived.
    pub fn accept_offer(
        &mut self,
        offer: Uuid,
        mode: TransferMode,
        place: String,
        held: Option<HeldFile>,
    ) {
        match held {
            Some(held) => self.held_files.insert(offer, held),
            None => self.held_files.remove(&offer),
        };
        if let Some(engine) = &self.engine {
            engine.engine().accept_offer(offer, mode, place);
        }
    }

    pub fn cancel_transfer(&self, offer: Uuid, peer: Uuid) {
        if let Some(engine) = &self.engine {
            engine.engine().cancel_transfer(offer, peer);
        }
    }

    /// Whether the file received from `offer` waits to be saved ([`Calls::save_file`]).
    pub fn holds_file(&self, offer: Uuid) -> bool {
        self.held_files.contains_key(&offer)
    }

    /// Saves the file received from `offer`, which stays held until its transfer is dismissed.
    pub fn save_file(&self, offer: Uuid) {
        if let Some(Err(failure)) = self.held_files.get(&offer).map(HeldFile::save) {
            log::warn!("the file received could not be saved: {failure:?}");
        }
    }

    pub fn dismiss_transfer(&mut self, offer: Uuid, peer: Uuid) {
        self.held_files.remove(&offer);
        if let Some(engine) = &self.engine {
            engine.engine().dismiss_transfer(offer, peer);
        }
    }

    pub fn clear_file_failure(&self) {
        if let Some(engine) = &self.engine {
            engine.engine().clear_file_failure();
        }
    }

    /// Redraws every second while an offer stands, so its countdown moves; an offer's end is
    /// the engine's, which takes it down then.
    fn follow_offers(&mut self, cx: &mut Context<Self>) {
        let standing = !self.state.files.offers.is_empty();
        if standing == self.ticking.is_some() {
            return;
        }
        self.ticking = standing.then(|| {
            cx.spawn(async move |calls, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    if calls.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
    }

    /// Follows the preferences and blocks again, after one may have changed: each person's
    /// volumes, whose videos are watched, and the devices and input volume, each told to WebRTC
    /// only when it changed. A camera on moves to the one chosen now.
    pub fn preferences_changed(&mut self, cx: &mut Context<Self>) {
        self.apply_volumes();
        self.follow_video(cx);
        let camera_changed = self.apply_devices(cx);
        self.follow_speaker(cx);
        if camera_changed {
            let camera = self
                .engine
                .as_ref()
                .is_some_and(|engine| engine.camera().is_some());
            if camera {
                self.swap_camera(cx);
            }
        }
    }

    /// The devices the system lists, kept current while a [`DeviceWatch`] is held.
    pub fn devices(&self) -> &Devices {
        &self.devices
    }

    /// Plays the ringtone while `ringtone` and the dial tone while `dial_tone` (`calls::rings`),
    /// starting or stopping each only when its answer changes.
    pub fn loop_rings(&mut self, ringtone: bool, dial_tone: bool, cx: &mut Context<Self>) {
        // The dial tone plays under the user's own call, through it.
        for (sound, wanted, under_call) in [
            (Sound::Ringtone, ringtone, false),
            (Sound::DialTone, dial_tone, true),
        ] {
            match (wanted, self.looping.contains_key(&sound)) {
                (true, false) => {
                    let looping = self.ring(sound, under_call, cx);
                    self.looping.insert(sound, looping);
                }
                (false, true) => {
                    if let Some(Some(looping)) = self.looping.remove(&sound) {
                        looping.stop();
                    }
                }
                (true, true) | (false, false) => {}
            }
        }
    }

    /// Gives WebRTC the microphone, the speaker, and the input volume chosen, those that
    /// changed since it was last given them; whether the camera chosen changed.
    fn apply_devices(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(webrtc) = self.webrtc.clone() else {
            return false;
        };
        let wanted = {
            let preferences = self.sync.preferences();
            Applied {
                input: preferences.device(&AUDIO_INPUT),
                output: preferences.device(&AUDIO_OUTPUT),
                input_volume: preferences.device(&INPUT_VOLUME),
                camera: preferences.device(&VIDEO_INPUT),
            }
        };
        let before = self.applied.replace(wanted.clone());
        if before.as_ref() == Some(&wanted) {
            return false;
        }
        self.give_devices(&webrtc, before.as_ref(), &wanted, cx);
        before.is_some_and(|before| before.camera != wanted.camera)
    }

    /// The channel whose call shows now (a voice channel's screen, or a DM's above its
    /// messages), if any; video is watched while it is the call's.
    pub fn show_stage(&mut self, channel: Option<ChannelId>, cx: &mut Context<Self>) {
        if self.stage != channel {
            self.stage = channel;
            self.follow_video(cx);
            cx.notify();
        }
    }

    /// Whether the call's videos show, and so are watched: the user is connected to the call
    /// whose screen shows, in a build that draws them.
    pub fn video_shown(&self) -> bool {
        super::CAPABILITIES.video
            && connected(self.state.status)
            && self.stage.is_some()
            && self.stage == self.channel()
    }

    /// Whether the user's camera is sent, or asked to be.
    pub fn camera_on(&self) -> bool {
        self.sent(MediaSource::Camera).is_some()
    }

    pub fn camera_failure(&self) -> Option<CameraFailure> {
        self.unsent().camera
    }

    /// Why each of the user's sources is not sent.
    pub fn unsent(&self) -> Unsent {
        let unsent = Unsent::of(&self.state, self.camera_failure, self.share_failure);
        Unsent {
            microphone: unsent.microphone || self.microphone_failed(),
            ..unsent
        }
    }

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
    fn swap_camera(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        self.camera_failure = None;
        let choice = camera_choice(&self.sync, engine, cx);
        let opened = engine.swap_camera(&choice);
        self.camera_opened(opened, cx);
    }

    fn camera_opened(&mut self, opened: Result<(), CameraError>, cx: &mut Context<Self>) {
        if let Err(error) = opened {
            log::warn!("the camera did not open: {error:?}");
            self.camera_failure = Some(match error {
                CameraError::NoCamera => CameraFailure::None,
                CameraError::Failed(_) => CameraFailure::Failed,
            });
        }
        self.follow_video(cx);
        cx.notify();
    }

    pub fn stop_camera(&mut self, cx: &mut Context<Self>) {
        if let Some(engine) = &self.engine {
            engine.stop_camera();
        }
        self.follow_video(cx);
        cx.notify();
    }

    /// Dismisses why `source` is not sent, leaving what is said of the others.
    pub fn dismiss_unsent(&mut self, source: UnsentSource, cx: &mut Context<Self>) {
        let refused = dismiss(
            source,
            &mut self.camera_failure,
            &mut self.share_failure,
            &self.state,
        );
        if source == UnsentSource::Microphone {
            self.dismiss_microphone();
        }
        if refused && let Some(engine) = &self.engine {
            engine.engine().clear_source_refusal();
        }
        cx.notify();
    }

    /// Whether the user's screen is shared, or its picker is open.
    pub fn sharing(&self) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|engine| engine.screen().is_some())
    }

    /// Whether the user's screen is sent, or asked to be, once they picked it.
    pub fn sharing_sent(&self) -> bool {
        self.sent(MediaSource::Screen).is_some()
    }

    pub fn focus_screen(&mut self, screen: Option<UserId>, cx: &mut Context<Self>) {
        self.focused_screen = Some(screen);
        self.follow_video(cx);
        cx.notify();
    }

    pub fn share_failure(&self) -> Option<ShareFailure> {
        self.unsent().share
    }

    /// Opens a picker for a screen to share over `window` (or shares what `CallScreen` names); it
    /// is sent once the user picks. The picker is the system's where it has one, else the app's
    /// own (`source_picker`), and a desktop with neither is told so
    /// (`ShareFailure::Unsupported`) rather than shown a capture that fails.
    pub fn start_share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share(ScreenContent::Detail, window, cx);
    }

    /// Asks for a share of `content`; the serial it is known by, or `None` when there is no
    /// call to share into.
    fn share(
        &mut self,
        content: ScreenContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if self.engine.is_none() || self.shares.is_none() {
            return None;
        }
        self.share_failure = None;
        self.forget_game();
        self.share_serial += 1;
        let serial = self.share_serial;
        if let Some(CallScreen(choice)) = cx.try_global::<CallScreen>().cloned() {
            self.open_share(serial, choice, content, cx);
            cx.notify();
            return Some(serial);
        }
        let forced = cx
            .try_global::<CallSources>()
            .map(|sources| sources.0.clone());
        cx.spawn_in(window, async move |calls, cx| {
            let offered = match forced {
                Some(_) => Offered {
                    system: false,
                    own: true,
                },
                None => Offered {
                    system: platform::picker_shares_screens().await,
                    own: aspen_client_webrtc::own_picker_available(),
                },
            };
            let picker = source_picker::choose(offered);
            let forcing = forced.is_some();
            // Listing takes a picture of each screen, which takes a moment.
            let sources = match (picker, forced) {
                (Picker::Own, Some(forced)) => Some(forced),
                (Picker::Own, None) => {
                    cx.background_spawn(async { aspen_client_webrtc::shareable_sources() })
                        .await
                }
                (Picker::System | Picker::Unsupported, _) => None,
            };
            let _ = calls.update_in(cx, |calls, window, cx| {
                // Another share asked for since, or the call left, decides instead.
                if calls.share_serial != serial || !connected(calls.state.status) {
                    return;
                }
                match (picker, sources) {
                    (Picker::System, _) => {
                        calls.open_share(serial, ScreenChoice::System, content, cx)
                    }
                    (Picker::Own, Some(sources)) => {
                        calls.pick_source(serial, sources, forcing, content, window, cx)
                    }
                    (Picker::Own, None) => {
                        calls.share_failure = Some(ShareFailure::Failed);
                        calls.forget_game();
                        cx.notify();
                    }
                    (Picker::Unsupported, _) => {
                        calls.share_failure = Some(ShareFailure::Unsupported);
                        calls.forget_game();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
        Some(serial)
    }

    /// Opens the app's own picker over `window` with `sources` for the share `serial`; what is
    /// picked is shared, or the pattern where the sources are the drivers' (`forced`).
    fn pick_source(
        &mut self,
        serial: u64,
        sources: Vec<Shareable>,
        forced: bool,
        content: ScreenContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let calls = cx.entity().downgrade();
        source_picker::open(
            sources,
            Box::new(move |picked, cx| {
                let _ = calls.update(cx, |calls, cx| {
                    calls.picked(serial, picked, forced, content, cx)
                });
            }),
            window,
            cx,
        );
    }

    /// Takes the app's own picker's answer for the share `serial`: shares the source picked, or,
    /// where nothing was, lets the share go unsaid, as a declined system picker does.
    fn picked(
        &mut self,
        serial: u64,
        picked: Option<SourceId>,
        forced: bool,
        content: ScreenContent,
        cx: &mut Context<Self>,
    ) {
        if self.share_serial != serial || !connected(self.state.status) {
            return;
        }
        match picked {
            Some(_) if forced => self.open_share(serial, ScreenChoice::Pattern, content, cx),
            Some(source) => self.open_share(serial, ScreenChoice::Source(source), content, cx),
            None => {
                self.forget_game();
                cx.notify();
            }
        }
    }

    /// Opens the capture of the share `serial` asked for, its picture encoded as `content`.
    fn open_share(
        &mut self,
        serial: u64,
        choice: ScreenChoice,
        content: ScreenContent,
        cx: &mut Context<Self>,
    ) {
        let (Some(engine), Some(shares)) = (&self.engine, &self.shares) else {
            return;
        };
        let shares = shares.clone();
        let opened = engine.start_share(
            choice,
            content,
            Box::new(move |state| {
                let _ = shares.unbounded_send((serial, state));
            }),
            self.refused(MediaSource::Screen),
        );
        if !opened {
            self.share_failure = Some(ShareFailure::Failed);
            self.forget_game();
        }
        cx.notify();
    }

    /// What the share control offers while the user is not sharing; `None` for no control
    /// ([`offered`]).
    pub fn share_offer(&self) -> Option<ShareOffer> {
        offered(
            match self.games {
                Games::Unasked => ShareOffer::Listing,
                Games::Asked(offer) => offer,
            },
            super::CAPABILITIES,
        )
    }

    pub fn stop_share(&mut self, cx: &mut Context<Self>) {
        if let Some(engine) = &self.engine {
            engine.stop_share(None);
        }
        self.follow_video(cx);
        cx.notify();
    }

    /// The newest picture of the user's own camera, mirrored, while video shows.
    pub fn own_camera(&self) -> Option<Arc<RenderImage>> {
        let track = self.engine.as_ref()?.camera()?;
        self.videos.as_ref()?.image(&track)
    }

    /// The newest picture of the user's own share, while video shows.
    pub fn own_screen(&self) -> Option<Arc<RenderImage>> {
        let track = self.sent(MediaSource::Screen)?;
        self.videos.as_ref()?.image(&track)
    }

    /// The newest picture of `user`'s `source`, while it is watched and video shows.
    pub fn picture(&self, user: Uuid, source: MediaSource) -> Option<Arc<RenderImage>> {
        let video = self
            .state
            .videos
            .iter()
            .find(|video| video.user == user && video.source == source)?;
        self.videos.as_ref()?.image(&video.track)
    }

    /// The track of `source` the engine sends, or is asked to.
    fn sent(&self, source: MediaSource) -> Option<TrackId> {
        self.state
            .sources
            .iter()
            .find(|sent| sent.source == source)
            .map(|sent| sent.track.clone())
    }

    fn refused(&self, source: MediaSource) -> bool {
        self.state
            .source_refused
            .as_ref()
            .is_some_and(|refusal| refusal.source == source)
    }

    /// Asks the engine for the videos to watch when that changed, and holds the pictures of
    /// those shown: while video shows, every screen and camera the others send, in the
    /// participants' order, but none of someone silenced (`Store::silenced`), whose video is not
    /// shown and so not received; otherwise none. Outside a call the engine keeps nothing to
    /// watch, so nothing is asked.
    fn follow_video(&mut self, cx: &mut App) {
        let shown = self.video_shown();
        let Some(engine) = &self.engine else {
            return;
        };
        if connected(self.state.status) {
            let store = self.sync.store();
            let watched: Vec<WatchedVideo> = if shown {
                self.state
                    .participants
                    .iter()
                    .filter(|participant| !store.silenced(UserId(participant.user)))
                    .flat_map(|participant| {
                        participant
                            .sources
                            .iter()
                            .filter(|sent| sent.source.kind() == MediaKind::Video)
                            .map(|sent| WatchedVideo {
                                user: participant.user,
                                source: sent.source,
                            })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            drop(store);
            if watched != self.watched {
                engine.engine().set_watched(watched.clone());
                self.watched = watched;
            }
        } else {
            self.watched.clear();
        }
        let mut wanted: Vec<Wanted> = Vec::new();
        if shown {
            let large = self.large_screen();
            let screen = |user: Option<UserId>| {
                if large == Some(user) {
                    Bound::Whole
                } else {
                    Bound::Thumbnail
                }
            };
            wanted.extend(engine.camera().map(|track| Wanted {
                track,
                mirror: true,
                bound: Bound::Camera,
            }));
            wanted.extend(
                self.state
                    .sources
                    .iter()
                    .filter(|sent| sent.source == MediaSource::Screen)
                    .map(|sent| Wanted {
                        track: sent.track.clone(),
                        mirror: false,
                        bound: screen(None),
                    }),
            );
            wanted.extend(self.state.videos.iter().filter_map(|video| {
                let bound = match video.source {
                    MediaSource::Camera => Bound::Camera,
                    MediaSource::Screen => screen(Some(UserId(video.user))),
                    MediaSource::Microphone | MediaSource::ScreenAudio => return None,
                };
                Some(Wanted {
                    track: video.track.clone(),
                    mirror: false,
                    bound,
                })
            }));
        }
        let (Some(engine), Some(videos)) = (&self.engine, &mut self.videos) else {
            return;
        };
        videos.follow(engine.webrtc(), &wanted, cx);
    }

    /// The shared screens shown while video shows: the user's own first (`None`), while it is
    /// sent, then the others' in the order the engine gives their videos, but none of someone
    /// silenced.
    pub fn screens_shown(&self) -> Vec<Option<UserId>> {
        if !self.video_shown() {
            return Vec::new();
        }
        let store = self.sync.store();
        self.sharing_sent()
            .then_some(None)
            .into_iter()
            .chain(
                self.state
                    .videos
                    .iter()
                    .filter(|video| {
                        video.source == MediaSource::Screen && !store.silenced(UserId(video.user))
                    })
                    .map(|video| Some(UserId(video.user))),
            )
            .collect()
    }

    /// Makes `expanded` full screen, or none.
    pub fn expand(&mut self, expanded: Option<Expanded>, cx: &mut Context<Self>) {
        if self.expanded != expanded {
            self.expanded = expanded;
            cx.notify();
        }
    }

    /// The picture asked to be full screen, whether or not it is still shown
    /// (`full_screen::FullScreen::follow` forgets one that is not).
    pub fn asked_expanded(&self) -> Option<Expanded> {
        self.expanded
    }

    /// The picture made full screen, while it is still shown: a camera still sent, by someone
    /// not silenced, or a screen among those shown.
    pub fn expanded(&self) -> Option<Expanded> {
        let expanded = self.expanded?;
        let shown = self.video_shown()
            && match expanded {
                Expanded::Camera(user) => {
                    let store = self.sync.store();
                    if store.me().is_some_and(|me| me.id == user) {
                        self.camera_on()
                    } else {
                        !store.silenced(user)
                            && self.state.videos.iter().any(|video| {
                                video.user == user.0 && video.source == MediaSource::Camera
                            })
                    }
                }
                Expanded::Screen(user) => self.screens_shown().contains(&user),
            };
        shown.then_some(expanded)
    }

    /// The newest picture of what is full screen, once one has arrived.
    pub fn expanded_picture(&self) -> Option<Arc<RenderImage>> {
        let me = self.sync.store().me().map(|me| me.id);
        match self.expanded()? {
            Expanded::Camera(user) if Some(user) == me => self.own_camera(),
            Expanded::Camera(user) => self.picture(user.0, MediaSource::Camera),
            Expanded::Screen(None) => self.own_screen(),
            Expanded::Screen(Some(user)) => self.picture(user.0, MediaSource::Screen),
        }
    }

    /// The shared screen shown large: the one the user focused while it is shown, else the
    /// first; `None` while none is shown.
    pub fn large_screen(&self) -> Option<Option<UserId>> {
        let shown = self.screens_shown();
        self.focused_screen
            .filter(|focused| shown.contains(focused))
            .or_else(|| shown.first().copied())
    }

    fn start(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let (told, mut received) = mpsc::unbounded::<Told>();
        let webrtc = self.webrtc(cx)?;
        let (engine, answering) = CallEngine::start_with(
            &self.io,
            self.sync.client(),
            webrtc.clone(),
            platform::observer(told, webrtc, &self.sync),
        )?;
        self.engine = Some(engine);
        let (videos, mut woken) = Videos::new();
        self.videos = Some(videos);
        let (shares, mut told) = mpsc::unbounded();
        self.shares = Some(shares);
        self.follow_captures(cx);
        self._answering = Some(cx.foreground_executor().spawn(answering));
        self._snapshots = Some(cx.spawn(async move |calls, cx| {
            while let Some(first) = received.next().await {
                let mut told = vec![first];
                while let Ok(newer) = received.try_recv() {
                    told.push(newer);
                }
                if calls.update(cx, |calls, cx| calls.hear(told, cx)).is_err() {
                    break;
                }
            }
        }));
        self._frames = Some(cx.spawn(async move |calls, cx| {
            while woken.next().await.is_some() {
                let taken = calls.update(cx, |calls, cx| {
                    if calls
                        .videos
                        .as_mut()
                        .is_some_and(|videos| videos.take_frames(cx))
                    {
                        cx.notify();
                    }
                });
                if taken.is_err() {
                    break;
                }
            }
        }));
        self._shares = Some(cx.spawn(async move |calls, cx| {
            while let Some((serial, state)) = told.next().await {
                if calls
                    .update(cx, |calls, cx| calls.share_changed(serial, state, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        Ok(())
    }

    /// The share of `serial` started, was declined, or ended; nothing when a later share has
    /// been asked for since.
    fn share_changed(&mut self, serial: u64, state: ShareState, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        let Some(track) = engine.screen().filter(|_| serial == self.share_serial) else {
            return;
        };
        match state {
            ShareState::Started => engine.picked(&track),
            ShareState::Declined => {
                engine.stop_share(Some(&track));
                self.forget_game();
            }
            ShareState::Ended => {
                if !engine.given(&track) {
                    self.share_failure = Some(ShareFailure::Failed);
                }
                engine.stop_share(Some(&track));
                self.forget_game();
            }
        }
        if state == ShareState::Started {
            self.send_game_sound(serial, &track, cx);
        }
        self.follow_video(cx);
        cx.notify();
    }

    /// Takes in what the engine told since the last, in order.
    fn hear(&mut self, told: Vec<Told>, cx: &mut Context<Self>) {
        let mut states = Vec::new();
        for told in told {
            match told {
                Told::State(state) => states.push(*state),
                #[cfg(target_family = "wasm")]
                Told::MicrophoneWanted => {
                    self.observe(std::mem::take(&mut states), cx);
                    self.open_microphone(web::Opening::Wanted, cx);
                }
            }
        }
        self.observe(states, cx);
    }

    /// Follows the snapshots that arrived since the last, in order; the latest is shown.
    fn observe(&mut self, states: Vec<CallState>, cx: &mut Context<Self>) {
        let Some(state) = states.last().cloned() else {
            return;
        };
        if let Some(engine) = &self.engine {
            for state in &states {
                engine.observe(state);
            }
        }
        let ended = match state.status {
            CallStatus::Idle => true,
            CallStatus::Joining
            | CallStatus::Connected
            | CallStatus::Rejoining
            | CallStatus::Failed => false,
        };
        let left = state.channel != self.state.channel || ended;
        if state.ended_reason.is_none() {
            self.end_shown = false;
        }
        self.state = state;
        if left {
            self.told.clear();
            self.held_files.clear();
            self.camera_failure = None;
            self.share_failure = None;
            self.focused_screen = None;
            self.forget_game();
            self.games = Games::Unasked;
        }
        if connected(self.state.status) && self.games == Games::Unasked {
            self.list_games(cx);
        }
        self.follow_microphone();
        self.apply_volumes();
        self.follow_video(cx);
        self.follow_speaker(cx);
        self.follow_offers(cx);
        cx.notify();
    }

    /// Gives the engine the gains of each person in the call that it does not have, their voice's
    /// and their share's sound's: each its own volume times the call's own, or nothing while it
    /// is muted for this user or they are silenced (blocked here or on another deployment the
    /// user uses).
    fn apply_volumes(&mut self) {
        let Some(engine) = &self.engine else {
            return;
        };
        let preferences = self.sync.preferences();
        let store = self.sync.store();
        let output = preferences.device(&OUTPUT_VOLUME);
        for participant in &self.state.participants {
            let user = UserId(participant.user);
            let silenced = store.silenced(user);
            for (source, volume) in [
                (
                    MediaSource::Microphone,
                    effective_user_volume(&preferences, user),
                ),
                (
                    MediaSource::ScreenAudio,
                    effective_stream_volume(&preferences, user),
                ),
            ] {
                let gain = if silenced { 0. } else { volume * output };
                if self.told.get(&(participant.user, source)) != Some(&gain) {
                    self.told.insert((participant.user, source), gain);
                    engine
                        .engine()
                        .set_user_volume(participant.user, source, gain);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CameraFailure, ShareFailure, ShareOffer, Unsent, UnsentSource, dismiss, offered};
    use crate::calls::Capabilities;
    use voice_client::peer_connection::TrackId;
    use voice_client::state::{CallState, LocalSource, Refusal, SourceRefusal};
    use voice_protocol::signal::MediaSource;

    fn refused(source: MediaSource) -> Option<SourceRefusal> {
        Some(SourceRefusal {
            source,
            refusal: Refusal {
                detail: "too many send frames".into(),
                retry_after_seconds: None,
            },
        })
    }

    fn sending(source: MediaSource) -> LocalSource {
        LocalSource {
            source,
            track: TrackId(format!("{source:?}")),
            live: false,
            external: false,
        }
    }

    /// The voice server refusing a source says so until the source is sent again, whatever
    /// failed here before; each refusal is of its own source alone.
    #[test]
    fn a_refused_source_is_unsent_until_it_is_sent_again() {
        let microphone = CallState {
            source_refused: refused(MediaSource::Microphone),
            ..CallState::default()
        };
        assert_eq!(
            Unsent::of(&microphone, None, None),
            Unsent {
                microphone: true,
                camera: None,
                share: None,
            }
        );
        let sent_again = CallState {
            sources: vec![sending(MediaSource::Microphone)],
            ..microphone.clone()
        };
        assert!(!Unsent::of(&sent_again, None, None).microphone);

        let camera = CallState {
            source_refused: refused(MediaSource::Camera),
            ..CallState::default()
        };
        assert_eq!(
            Unsent::of(
                &camera,
                Some(CameraFailure::Failed),
                Some(ShareFailure::Failed)
            ),
            Unsent {
                microphone: false,
                camera: Some(CameraFailure::Unsent),
                share: Some(ShareFailure::Failed),
            }
        );
        let camera_on = CallState {
            sources: vec![sending(MediaSource::Camera)],
            ..camera
        };
        assert_eq!(
            Unsent::of(&camera_on, Some(CameraFailure::Failed), None).camera,
            None
        );
    }

    /// Dismisses `source` as the call bar's line for it does, clearing the engine's refusal
    /// where it is told to, and says what the bar shows then.
    fn dismissed(
        source: UnsentSource,
        state: &mut CallState,
        camera: &mut Option<CameraFailure>,
        share: &mut Option<ShareFailure>,
    ) -> Unsent {
        if dismiss(source, camera, share, state) {
            state.source_refused = None;
        }
        Unsent::of(state, *camera, *share)
    }

    /// Each line under the call bar dismisses its own source's problem alone, whether it failed
    /// here or the voice server refused it.
    #[test]
    fn dismissing_one_unsent_source_leaves_the_others() {
        let mut state = CallState {
            source_refused: refused(MediaSource::Microphone),
            ..CallState::default()
        };
        let (mut camera, mut share) = (Some(CameraFailure::Failed), Some(ShareFailure::Failed));
        assert_eq!(
            dismissed(UnsentSource::Camera, &mut state, &mut camera, &mut share),
            Unsent {
                microphone: true,
                camera: None,
                share: Some(ShareFailure::Failed),
            }
        );
        assert_eq!(
            dismissed(
                UnsentSource::Microphone,
                &mut state,
                &mut camera,
                &mut share
            ),
            Unsent {
                microphone: false,
                camera: None,
                share: Some(ShareFailure::Failed),
            }
        );

        // The server's refusal of the camera outlives dismissing the screen's failure, and goes
        // with the camera's own line.
        let mut state = CallState {
            source_refused: refused(MediaSource::Camera),
            ..CallState::default()
        };
        let (mut camera, mut share) = (None, Some(ShareFailure::Unsupported));
        assert_eq!(
            dismissed(UnsentSource::Screen, &mut state, &mut camera, &mut share),
            Unsent {
                microphone: false,
                camera: Some(CameraFailure::Unsent),
                share: None,
            }
        );
        assert_eq!(
            dismissed(UnsentSource::Camera, &mut state, &mut camera, &mut share),
            Unsent {
                microphone: false,
                camera: None,
                share: None,
            }
        );
    }

    /// The screen alone is offered only where the call can capture one; a game's menu and the
    /// wait for the helper's listing are offered either way.
    #[test]
    fn the_screen_alone_is_offered_only_where_the_call_captures_one() {
        let capturing = Capabilities {
            calls: true,
            screen_capture: true,
            audio_device_choice: true,
            input_volume: true,
            video: true,
        };
        let not = Capabilities {
            screen_capture: false,
            ..capturing
        };
        for offer in [ShareOffer::Screen, ShareOffer::Listing, ShareOffer::Menu] {
            assert_eq!(offered(offer, capturing), Some(offer));
        }
        assert_eq!(offered(ShareOffer::Screen, not), None);
        assert_eq!(offered(ShareOffer::Listing, not), Some(ShareOffer::Listing));
        assert_eq!(offered(ShareOffer::Menu, not), Some(ShareOffer::Menu));
    }
}
