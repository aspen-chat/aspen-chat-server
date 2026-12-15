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
use super::video::Videos;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{
    DeviceChoice, OUTPUT_VOLUME, VIDEO_INPUT, effective_user_volume,
};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_webrtc::{Audio, CameraChoice, CameraError, ScreenChoice, ShareState};
use aspen_wire::{ChannelId, UserId};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;
use voice_client::peer_connection::TrackId;
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, CallStatus};
use voice_protocol::signal::{MediaSource, WatchedVideo};

/// Carries each snapshot from the engine's thread to the window's.
struct Forward(mpsc::UnboundedSender<CallState>);

impl CallObserver for Forward {
    fn state_changed(&self, state: &CallState) {
        let _ = self.0.unbounded_send(state.clone());
    }

    fn play_sound(&self, _cue: SoundCue) {}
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
    /// The capture failed before anything was picked, or WebRTC made no track.
    Failed,
    /// The voice server would not take it.
    Unsent,
}

pub struct Calls {
    sync: Sync,
    io: Io,
    engine: Option<CallEngine>,
    state: CallState,
    /// What the call bar says in place of a call when the engine could not start (the log says
    /// why), until the next join or a leave.
    unavailable: Option<String>,
    /// The gain each person in the call was last given, so a snapshot tells the engine only of
    /// those it has not heard of and a change of volume only of what changed.
    told: HashMap<Uuid, f64>,
    /// The voice channel whose screen shows, while one does.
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
    focused_screen: Option<Option<UserId>>,
    _snapshots: Option<Task<()>>,
    _answering: Option<Task<()>>,
    _frames: Option<Task<()>>,
    _shares: Option<Task<()>>,
}

impl Calls {
    pub fn new(sync: Sync, io: Io) -> Calls {
        Calls {
            sync,
            io,
            engine: None,
            state: CallState::default(),
            unavailable: None,
            told: HashMap::new(),
            stage: None,
            watched: Vec::new(),
            videos: None,
            camera_failure: None,
            share_failure: None,
            shares: None,
            share_serial: 0,
            focused_screen: None,
            _snapshots: None,
            _answering: None,
            _frames: None,
            _shares: None,
        }
    }

    pub fn state(&self) -> &CallState {
        &self.state
    }

    /// Why this build or machine cannot join calls, after a join found it could not.
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_deref()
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
        if self.channel() == Some(channel) && self.state.status != CallStatus::Failed {
            return;
        }
        self.unavailable = None;
        if self.engine.is_none()
            && let Err(reason) = self.start(cx)
        {
            log::warn!("the call engine could not start: {reason}");
            self.unavailable = Some(if aspen_client_webrtc::AVAILABLE {
                tr::voice::calls_failed_to_start()
            } else {
                tr::voice::calls_unavailable()
            });
            cx.notify();
            return;
        }
        if let Some(engine) = &self.engine {
            engine.join(channel);
        }
        cx.notify();
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.unavailable = None;
        if let Some(engine) = &self.engine {
            engine.leave();
        }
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

    /// Tells the engine of each person's volume again, after one of the volume preferences
    /// changed.
    pub fn volumes_changed(&mut self) {
        self.apply_volumes();
    }

    /// The voice channel whose screen shows now, if any; video is watched while it is the
    /// call's.
    pub fn show_stage(&mut self, channel: Option<ChannelId>, cx: &mut Context<Self>) {
        if self.stage != channel {
            self.stage = channel;
            self.follow_video(cx);
            cx.notify();
        }
    }

    /// Whether the call's videos show, and so are watched: the user is connected to the call
    /// whose screen shows.
    pub fn video_shown(&self) -> bool {
        self.state.status == CallStatus::Connected
            && self.stage.is_some()
            && self.stage == self.channel()
    }

    /// Whether the user's camera is sent, or asked to be.
    pub fn camera_on(&self) -> bool {
        self.sent(MediaSource::Camera).is_some()
    }

    pub fn camera_failure(&self) -> Option<CameraFailure> {
        if self.camera_on() {
            None
        } else if self.refused(MediaSource::Camera) {
            Some(CameraFailure::Unsent)
        } else {
            self.camera_failure
        }
    }

    /// Turns the camera on: the one `CallCamera` names, else the one the user chose, else the
    /// first that opens.
    pub fn start_camera(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        self.camera_failure = None;
        let choice = cx.try_global::<CallCamera>().map_or_else(
            || {
                let chosen = self.sync.preferences().device(&VIDEO_INPUT);
                let cameras = engine.webrtc().cameras();
                let id = match chosen {
                    DeviceChoice::Default => None,
                    named @ DeviceChoice::Named { .. } => named
                        .resolve(
                            cameras
                                .iter()
                                .map(|camera| (camera.id.as_str(), camera.name.as_str())),
                        )
                        .map(str::to_owned),
                };
                CameraChoice::Device(id)
            },
            |camera| camera.0.clone(),
        );
        if let Err(error) = engine.start_camera(&choice, self.refused(MediaSource::Camera)) {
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

    /// Dismisses why the camera or the screen is not sent.
    pub fn clear_source_failure(&mut self, cx: &mut Context<Self>) {
        self.camera_failure = None;
        self.share_failure = None;
        if let Some(engine) = &self.engine {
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

    /// The shared screen the user focused: someone's, or their own (`None`). One no longer
    /// shared leaves the first shown.
    pub fn focused_screen(&self) -> Option<Option<UserId>> {
        self.focused_screen
    }

    pub fn focus_screen(&mut self, screen: Option<UserId>, cx: &mut Context<Self>) {
        self.focused_screen = Some(screen);
        cx.notify();
    }

    pub fn share_failure(&self) -> Option<ShareFailure> {
        if self.sent(MediaSource::Screen).is_some() {
            None
        } else if self.refused(MediaSource::Screen) {
            Some(ShareFailure::Unsent)
        } else {
            self.share_failure
        }
    }

    /// Opens the portal's picker (or what `CallScreen` names) for a screen to share; it is sent
    /// once the user picks.
    pub fn start_share(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(shares)) = (&self.engine, &self.shares) else {
            return;
        };
        self.share_failure = None;
        let choice = cx
            .try_global::<CallScreen>()
            .map_or(ScreenChoice::Portal, |screen| screen.0);
        self.share_serial += 1;
        let (serial, shares) = (self.share_serial, shares.clone());
        let opened = engine.start_share(
            choice,
            Box::new(move |state| {
                let _ = shares.unbounded_send((serial, state));
            }),
            self.refused(MediaSource::Screen),
        );
        if !opened {
            self.share_failure = Some(ShareFailure::Failed);
        }
        cx.notify();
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
    /// participants' order; otherwise none. Outside a call the engine keeps nothing to watch,
    /// so nothing is asked.
    fn follow_video(&mut self, cx: &mut App) {
        let shown = self.video_shown();
        let (Some(engine), Some(videos)) = (&self.engine, &mut self.videos) else {
            return;
        };
        if self.state.status == CallStatus::Connected {
            let watched: Vec<WatchedVideo> = if shown {
                self.state
                    .participants
                    .iter()
                    .flat_map(|participant| {
                        participant.sources.iter().filter_map(|sent| {
                            matches!(sent.source, MediaSource::Screen | MediaSource::Camera).then(
                                || WatchedVideo {
                                    user: participant.user,
                                    source: sent.source,
                                },
                            )
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            if watched != self.watched {
                engine.engine().set_watched(watched.clone());
                self.watched = watched;
            }
        } else {
            self.watched.clear();
        }
        let mut wanted: Vec<(TrackId, bool)> = Vec::new();
        if shown {
            wanted.extend(engine.camera().map(|track| (track, true)));
            wanted.extend(
                self.state
                    .sources
                    .iter()
                    .filter(|sent| sent.source == MediaSource::Screen)
                    .map(|sent| (sent.track.clone(), false)),
            );
            wanted.extend(
                self.state
                    .videos
                    .iter()
                    .map(|video| (video.track.clone(), false)),
            );
        }
        videos.follow(engine.webrtc(), &wanted, cx);
    }

    fn start(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let (snapshots, mut received) = mpsc::unbounded::<CallState>();
        let audio = cx
            .try_global::<CallAudio>()
            .map_or(Audio::System, |audio| audio.0.clone());
        let (engine, answering) = CallEngine::start(
            &self.io,
            self.sync.client(),
            audio,
            Arc::new(Forward(snapshots)),
        )?;
        self.engine = Some(engine);
        let (videos, mut woken) = Videos::new();
        self.videos = Some(videos);
        let (shares, mut told) = mpsc::unbounded();
        self.shares = Some(shares);
        self._answering = Some(cx.foreground_executor().spawn(answering));
        self._snapshots = Some(cx.spawn(async move |calls, cx| {
            while let Some(state) = received.next().await {
                let mut states = vec![state];
                while let Ok(newer) = received.try_recv() {
                    states.push(newer);
                }
                if calls
                    .update(cx, |calls, cx| calls.observe(states, cx))
                    .is_err()
                {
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
            ShareState::Declined => engine.stop_share(Some(&track)),
            ShareState::Ended => {
                if !engine.given(&track) {
                    self.share_failure = Some(ShareFailure::Failed);
                }
                engine.stop_share(Some(&track));
            }
        }
        self.follow_video(cx);
        cx.notify();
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
        let left = state.channel != self.state.channel || state.status == CallStatus::Idle;
        self.state = state;
        if left {
            self.told.clear();
            self.camera_failure = None;
            self.share_failure = None;
            self.focused_screen = None;
        }
        self.apply_volumes();
        self.follow_video(cx);
        cx.notify();
    }

    /// Gives the engine the gain of each person in the call whose gain it does not have: their
    /// own volume times the call's own, or nothing while they are muted for this user or
    /// silenced (blocked here or on another deployment the user uses).
    fn apply_volumes(&mut self) {
        let Some(engine) = &self.engine else {
            return;
        };
        let preferences = self.sync.preferences();
        let store = self.sync.store();
        let output = preferences.device(&OUTPUT_VOLUME);
        for participant in &self.state.participants {
            let user = UserId(participant.user);
            let gain = if store.silenced(user) {
                0.
            } else {
                effective_user_volume(&preferences, user) * output
            };
            if self.told.get(&participant.user) != Some(&gain) {
                self.told.insert(participant.user, gain);
                engine
                    .engine()
                    .set_user_volume(participant.user, MediaSource::Microphone, gain);
            }
        }
    }
}
