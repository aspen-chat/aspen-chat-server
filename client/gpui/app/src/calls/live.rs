//! One account's call, as the views see it: the engine's latest snapshot, carried from the
//! engine's thread to the window's, and the commands the call bar, the voice screen, and a
//! person's menu give. The engine starts with the first join and lasts as long as the account's
//! screen; a build whose WebRTC cannot start says why where the call would show.

use super::engine::CallEngine;
use aspen_client_core::i18n::tr;
use aspen_client_core::preferences::{OUTPUT_VOLUME, effective_user_volume};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_webrtc::Audio;
use aspen_wire::{ChannelId, UserId};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;
use voice_client::sounds::SoundCue;
use voice_client::state::{CallObserver, CallState, CallStatus};
use voice_protocol::signal::MediaSource;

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
    _snapshots: Option<Task<()>>,
    _answering: Option<Task<()>>,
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
            _snapshots: None,
            _answering: None,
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
        self._answering = Some(cx.foreground_executor().spawn(answering));
        self._snapshots = Some(cx.spawn(async move |calls, cx| {
            while let Some(mut state) = received.next().await {
                // Only the latest matters when several wait.
                while let Ok(newer) = received.try_recv() {
                    state = newer;
                }
                if calls
                    .update(cx, |calls, cx| calls.observe(state, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        Ok(())
    }

    fn observe(&mut self, state: CallState, cx: &mut Context<Self>) {
        if let Some(engine) = &self.engine {
            engine.observe(&state);
        }
        let left = state.channel != self.state.channel || state.status == CallStatus::Idle;
        self.state = state;
        if left {
            self.told.clear();
        }
        self.apply_volumes();
        cx.notify();
    }

    /// Gives the engine the gain of each person in the call whose gain it does not have: their
    /// own volume times the call's own, or nothing while they are muted for this user or
    /// blocked.
    fn apply_volumes(&mut self) {
        let Some(engine) = &self.engine else {
            return;
        };
        let preferences = self.sync.preferences();
        let store = self.sync.store();
        let output = preferences.device(&OUTPUT_VOLUME);
        for participant in &self.state.participants {
            let user = UserId(participant.user);
            let gain = if store.blocked(user) {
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
