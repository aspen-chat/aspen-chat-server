//! The engine as the iOS and Android layers hold it: one object whose methods are the call's
//! commands, and whose observer reads each snapshot of the call's state. The call runs on a
//! tokio current-thread runtime on a thread of its own, where the platform's `Http`, `Socket`,
//! and `PeerConnection` implementations are called from; in a browser, which has one thread, it
//! runs as a task of the page instead. The methods here only queue commands, so they may be
//! called from any thread and never block.

use crate::call::{Call, Command, Options, Platform};
use crate::outside::Outside;
use crate::peer_connection::TrackId;
use crate::sounds::SoundCue;
use crate::state::{CallObserver, CallState, SessionEndReason};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use uuid::Uuid;
use voice_protocol::signal::{MediaSource, TransferMode, WatchedVideo};

/// Keeps the latest snapshot for `Engine::state` and passes each on to the platform's observer.
struct Keeping {
    latest: Arc<Mutex<CallState>>,
    observer: Arc<dyn CallObserver>,
}

impl CallObserver for Keeping {
    fn state_changed(&self, state: &CallState) {
        *self.latest.lock().expect("state lock") = state.clone();
        self.observer.state_changed(state);
    }

    fn play_sound(&self, cue: SoundCue) {
        self.observer.play_sound(cue);
    }

    fn microphone_wanted(&self) -> bool {
        self.observer.microphone_wanted()
    }
}

pub struct Engine {
    commands: mpsc::UnboundedSender<Command>,
    latest: Arc<Mutex<CallState>>,
    #[cfg(not(target_family = "wasm"))]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    /// Starts the engine's thread, or in a browser its task. `observer` is called there with
    /// every change.
    pub fn start(platform: Platform, options: Options, observer: Arc<dyn CallObserver>) -> Self {
        let latest = Arc::new(Mutex::new(CallState::default()));
        let keeping = Arc::new(Keeping {
            latest: latest.clone(),
            observer,
        });
        let (commands, receiver) = mpsc::unbounded_channel();
        let call = Call::new(platform, options, keeping);
        #[cfg(target_family = "wasm")]
        wasm_bindgen_futures::spawn_local(call.run(receiver));
        #[cfg(not(target_family = "wasm"))]
        let thread = std::thread::Builder::new()
            .name("aspen-call".to_string())
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("the call's runtime builds")
                    .block_on(call.run(receiver));
            })
            .expect("the call's thread starts");
        Self {
            commands,
            latest,
            #[cfg(not(target_family = "wasm"))]
            thread: Some(thread),
        }
    }

    /// The latest snapshot, kept just before the observer is given it.
    pub fn state(&self) -> CallState {
        self.latest.lock().expect("state lock").clone()
    }

    fn send(&self, command: Command) {
        // Refused only once the thread has ended, when there is no call to command.
        let _ = self.commands.send(command);
    }

    pub fn join(&self, channel: Uuid) {
        self.send(Command::Join { channel });
    }

    pub fn leave(&self) {
        self.send(Command::Leave);
    }

    pub fn set_muted(&self, muted: bool) {
        self.send(Command::SetMuted(muted));
    }

    pub fn set_deafened(&self, deafened: bool) {
        self.send(Command::SetDeafened(deafened));
    }

    pub fn set_held(&self, held: bool) {
        self.send(Command::SetHeld(held));
    }

    pub fn set_server_muted(&self, server_muted: bool) {
        self.send(Command::SetServerMuted(server_muted));
    }

    pub fn set_microphone(&self, track: Option<TrackId>) {
        self.send(Command::SetMicrophone(track));
    }

    /// Sends `source` on the call connection.
    pub fn start_source(&self, source: MediaSource, track: TrackId) {
        self.send(Command::StartSource {
            source,
            track,
            external: false,
        });
    }

    /// Sends `source` on the capture connection (`Command::StartSource`'s `external`).
    pub fn start_external_source(&self, source: MediaSource, track: TrackId) {
        self.send(Command::StartSource {
            source,
            track,
            external: true,
        });
    }

    /// Sends `sources` from `sender`, which holds the capture connection itself
    /// (`Command::StartOutside`).
    pub fn start_outside(&self, sources: Vec<MediaSource>, track: TrackId, sender: Outside) {
        self.send(Command::StartOutside {
            sources,
            track,
            sender,
        });
    }

    pub fn stop_source(&self, source: MediaSource) {
        self.send(Command::StopSource(source));
    }

    /// Sends `track` as `source` in place of the track it is sent from, with no new offer
    /// (`Command::ReplaceSource`).
    pub fn replace_source(&self, source: MediaSource, track: TrackId) {
        self.send(Command::ReplaceSource { source, track });
    }

    pub fn set_watched(&self, video: Vec<WatchedVideo>) {
        self.send(Command::SetWatched(video));
    }

    pub fn set_user_volume(&self, user: Uuid, source: MediaSource, gain: f64) {
        self.send(Command::SetUserVolume { user, source, gain });
    }

    pub fn set_user_muted(&self, user: Uuid, source: MediaSource, muted: bool) {
        self.send(Command::SetUserMuted {
            user,
            source,
            muted,
        });
    }

    pub fn session_ended(&self, session: Uuid, channel: Uuid, reason: SessionEndReason) {
        self.send(Command::SessionEnded {
            session,
            channel,
            reason,
        });
    }

    pub fn acknowledge_end(&self) {
        self.send(Command::AcknowledgeEnd);
    }

    pub fn clear_state_refusal(&self) {
        self.send(Command::ClearStateRefusal);
    }

    pub fn clear_source_refusal(&self) {
        self.send(Command::ClearSourceRefusal);
    }

    /// Offers the picked file `reference` names to the call under `offer`, an id the page chose,
    /// as `name`, for `valid_for_seconds`, letting receivers connect directly when
    /// `allow_direct`. The file is opened for its size first; a file that cannot be opened is
    /// `state.files.failure`.
    pub fn offer_file(
        &self,
        offer: Uuid,
        reference: String,
        name: String,
        allow_direct: bool,
        valid_for_seconds: u32,
    ) {
        self.send(Command::OfferFile {
            offer,
            reference,
            name,
            allow_direct,
            valid_for_seconds,
        });
    }

    pub fn withdraw_offer(&self, offer: Uuid) {
        self.send(Command::WithdrawOffer(offer));
    }

    /// Accepts `offer` in `mode`, writing the file into the place `destination` names, which the
    /// user chose first; a place that cannot be opened is `state.files.failure`.
    pub fn accept_offer(&self, offer: Uuid, mode: TransferMode, destination: String) {
        self.send(Command::AcceptOffer {
            offer,
            mode,
            destination,
        });
    }

    pub fn cancel_transfer(&self, offer: Uuid, peer: Uuid) {
        self.send(Command::CancelTransfer { offer, peer });
    }

    pub fn dismiss_transfer(&self, offer: Uuid, peer: Uuid) {
        self.send(Command::DismissTransfer { offer, peer });
    }

    pub fn clear_file_failure(&self) {
        self.send(Command::ClearFileFailure);
    }
}

/// Leaves any call and stops the thread, waiting for it; a browser's task ends after this
/// returns.
impl Drop for Engine {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        #[cfg(not(target_family = "wasm"))]
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
