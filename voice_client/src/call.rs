//! One call from the client's side: everything the web client's `VoiceCall` decides, on the
//! voice server's signalling (`voice_protocol::signal`), where the server is the only offerer.
//!
//! Joining asks the API server for an offer (a token and the candidate voice servers), measures
//! the round trip to each candidate, and tries them nearest first: a signalling socket is
//! opened, the token presented, and if the server does not answer `ready` in time, or its media
//! never connects, the failure is reported to the API server and the next candidate is tried.
//! Once in, the server offers the peer connection; the engine answers each offer at once,
//! attaching the track of each source it sends and reading the track of each slot and video it
//! receives, and media on a new section flows once the answer is applied.
//!
//! A socket that drops is first taken back with `resume` on the same server, within the grace
//! the server keeps the participant for, media flowing meanwhile and the call still `Connected`,
//! as the web client's stays through its own resume; only when that fails, the grace run out or
//! the resume refused, is the call `Rejoining` and the channel joined again, after a random
//! pause of up to a second so the participants of a lost call do not all ask the API server at
//! once. A call ended for being idle, or by the user, is not rejoined.
//!
//! Everything runs on one task: commands from the engine's facade, frames from the sockets,
//! the peer connection's state changes, and the timers all arrive as events on one queue, so no
//! lock guards the call's state and every handler sees the whole of it.

use crate::answer::stereo_answer;
use crate::api::{Api, ApiError, Candidate, Credentials, JoinOffer};
use crate::files::Files;
use crate::outside::{CaptureOffer, Outside};
use crate::peer_connection::{
    Configuration, ConnectionState, DataChannel, DataChannelObserver, DataChannelState,
    DescriptionKind, Direction, IceCandidate, PeerConnection, PeerConnectionError,
    PeerConnectionFactory, PeerConnectionKind, PeerConnectionObserver, SessionDescription, TrackId,
    TransceiverId,
};
use crate::runtime::{Instant, sleep, spawn, timeout};
use crate::signalling::{Incoming, Signalling, signalling_url};
use crate::sounds::Sounds;
use crate::state::{
    AudioSlot, CallObserver, CallState, CallStatus, EndedReason, ErrorKind, LocalSource,
    Participant, Refusal, RemoteVideo, SessionEndReason, ShareAudio, SourceRefusal,
};
use crate::transfers::{self, Transfers};
use crate::transport::{Http, Socket, SocketFactory, TransportError};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;
use voice_protocol::signal::Grants;
use voice_protocol::signal::{
    ClientMessage, ConnectionKind, KickReason, MediaSource, ParticipantInfo, RESUME_GRACE_SECONDS,
    Section, SectionContent, ServerMessage, SlotAssignment, SourceInfo, TransferMode, WatchedVideo,
};
use voice_protocol::timing::CALL_TIMING;

/// The engine's waits, written once for this engine and the web client's in
/// `voice_protocol::timing`, which says what each is for.
pub const READY_TIMEOUT: Duration = Duration::from_millis(CALL_TIMING.ready_timeout_ms);
pub const PING_TIMEOUT: Duration = Duration::from_millis(CALL_TIMING.ping_timeout_ms);
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(CALL_TIMING.connect_timeout_ms);
pub const ICE_RESTART_INTERVAL: Duration =
    Duration::from_millis(CALL_TIMING.ice_restart_interval_ms);
pub const ICE_RECOVERY_LIMIT: Duration = Duration::from_millis(CALL_TIMING.ice_recovery_limit_ms);
pub const REJOIN_DELAY_MAX: Duration = Duration::from_millis(CALL_TIMING.rejoin_delay_max_ms);
pub const RESUME_DELAY_MAX: Duration = Duration::from_millis(CALL_TIMING.resume_delay_max_ms);
/// How long the server keeps a participant whose socket dropped, for `resume`.
pub const RESUME_GRACE: Duration = Duration::from_secs(RESUME_GRACE_SECONDS);
/// How long a sender outside the platform's WebRTC may take to answer an offer of the capture
/// connection, its capture's start included, before the share is given up.
pub const OUTSIDE_ANSWER_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the ranking of a set of voice servers by their answers to `GET /health` is kept, so
/// a join offering the same set within it is tried in that order with no pings.
pub const RANKING_KEPT: Duration = Duration::from_secs(5 * 60);

/// The platform's side of the network, of WebRTC, and of the files transfers read and write.
pub struct Platform {
    pub http: Arc<dyn Http>,
    pub sockets: Arc<dyn SocketFactory>,
    pub peer_connections: Arc<dyn PeerConnectionFactory>,
    pub files: Arc<dyn Files>,
}

pub struct Options {
    /// The deployment's `public_url`.
    pub api_url: String,
    pub credentials: Arc<dyn Credentials>,
    /// Whether plain `http:` voice servers at this machine's own addresses may be reached, as a
    /// development build allows; every other build reaches voice servers over HTTPS alone.
    pub loopback_plain_text: bool,
    /// Uniform in [0, 1); seeds the rejoin and resume pauses.
    pub random: Box<dyn Fn() -> f64 + Send>,
}

impl Options {
    /// Uniform in [0, 1) from the standard library's randomly keyed hasher, which is seeded from
    /// the operating system and needs no crate of its own: a pause spread by it is spread.
    pub fn system_random() -> f64 {
        use std::hash::{BuildHasher, RandomState};
        (RandomState::new().hash_one(0u8) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What the engine's facade asks of the call.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Joins a channel's call, leaving any current one first, with the microphone kept.
    Join {
        channel: Uuid,
    },
    Leave,
    SetMuted(bool),
    SetDeafened(bool),
    /// Puts the call on hold or takes it off (`setState`'s `held`), as the system does while a
    /// phone call has the audio: the server pauses everything the user sends and sends them
    /// nothing, and keeps their mute and deafen for when it ends.
    SetHeld(bool),
    /// Follows a moderator's mute of the user being made or lifted, as the API server's
    /// `voiceMute` events say; the voice server applies it to the call itself.
    SetServerMuted(bool),
    /// The microphone track to send: given before joining, once the engine wanted one
    /// (`CallObserver::microphone_wanted`), or to replace the one sent (a new input device);
    /// `None` closes it.
    SetMicrophone(Option<TrackId>),
    /// Sends a camera or a screen (its picture as `screen`, its sound as `screenAudio`) from a
    /// track the platform opened. A microphone given here is `SetMicrophone`. `external` sends
    /// it on the capture connection, a second peer connection the voice server offers for what
    /// is sent from outside the call's own (`ConnectionKind::Capture`): the phones' shares go
    /// there, since a share's sound is a second audio capture, and a WebRTC factory carries one
    /// audio capture for all its connections, so the share's sound has a factory and so a
    /// connection of its own.
    StartSource {
        source: MediaSource,
        track: TrackId,
        external: bool,
    },
    /// Sends `sources` from a sender outside the platform's WebRTC (`outside::OutsideSender`,
    /// the desktop's capture helper), which holds the capture connection itself: the engine
    /// hands it that connection's offers and sends the server its answers. `track` names what
    /// it sends in `state.sources`, which holds no platform track. The sender is stopped as the
    /// capture connection is let go; a sender that cannot answer ends the share whole.
    StartOutside {
        sources: Vec<MediaSource>,
        track: TrackId,
        sender: Outside,
    },
    StopSource(MediaSource),
    /// Sends `track` in place of the one `source` is sent from (a camera chosen anew), on the
    /// sender it already has, with no new offer; a source not sent stays unsent. A microphone
    /// given here is `SetMicrophone`.
    ReplaceSource {
        source: MediaSource,
        track: TrackId,
    },
    /// The videos to show, replacing what was watched before.
    SetWatched(Vec<WatchedVideo>),
    /// How loud `user`'s voice (`microphone`) or the sound of what they share (`screenAudio`) is
    /// to this user alone, 0 to 10, 1 as sent.
    SetUserVolume {
        user: Uuid,
        source: MediaSource,
        gain: f64,
    },
    /// Silences one person's voice or share sound for this user alone, keeping their volume.
    SetUserMuted {
        user: Uuid,
        source: MediaSource,
        muted: bool,
    },
    /// The API server's `voiceSessionEnded` event, which the app layer hands on.
    SessionEnded {
        session: Uuid,
        channel: Uuid,
        reason: SessionEndReason,
    },
    AcknowledgeEnd,
    ClearStateRefusal,
    ClearSourceRefusal,
    /// Offers the picked file `reference` names (`files::Files`) to the call under the id the
    /// page chose, as `name`, for `valid_for_seconds` (clamped to what the server allows),
    /// letting receivers connect directly when `allow_direct`.
    OfferFile {
        offer: Uuid,
        reference: String,
        name: String,
        allow_direct: bool,
        valid_for_seconds: u32,
    },
    /// Takes back one of the user's offers; transfers already started go on.
    WithdrawOffer(Uuid),
    /// Accepts an offer in the mode the user acknowledged, writing the file into the place
    /// `destination` names (`files::Files`), which they chose first.
    AcceptOffer {
        offer: Uuid,
        mode: TransferMode,
        destination: String,
    },
    /// Cancels one transfer, which ends at once on both sides.
    CancelTransfer {
        offer: Uuid,
        peer: Uuid,
    },
    /// Forgets a finished transfer.
    DismissTransfer {
        offer: Uuid,
        peer: Uuid,
    },
    ClearFileFailure,
    /// Leaves any call and ends the engine.
    Shutdown,
}

/// What went wrong with an attempt to join.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Failure {
    Offer(ApiError),
    Microphone,
    /// A voice server's own: its socket not opening, a fatal `error`, no `ready` in time, media
    /// that never connected. Reported, and the next candidate tried.
    Server(String),
    /// A candidate not reached over HTTPS, which is never tried nor blamed.
    Insecure(String),
    Refused(Refusal),
    Device(String),
}

impl Failure {
    fn kind(&self) -> ErrorKind {
        match self {
            Failure::Offer(_) => ErrorKind::Offer,
            Failure::Microphone => ErrorKind::Microphone,
            Failure::Server(_) | Failure::Insecure(_) => ErrorKind::Server,
            Failure::Refused(_) => ErrorKind::Refused,
            Failure::Device(_) => ErrorKind::Device,
        }
    }

    fn detail(&self) -> String {
        match self {
            Failure::Offer(e) => e.to_string(),
            Failure::Microphone => {
                "the call lets you speak and no microphone was given".to_string()
            }
            Failure::Server(detail) | Failure::Device(detail) => detail.clone(),
            Failure::Insecure(url) => format!("{url} is not reached over HTTPS"),
            Failure::Refused(refusal) => refusal.detail.clone(),
        }
    }

    fn retry_after_seconds(&self) -> Option<u64> {
        match self {
            Failure::Refused(refusal) => refusal.retry_after_seconds,
            _ => None,
        }
    }

    /// Whether the voice servers offered failed to take the call, which another offer may
    /// change, rather than something no other offer would.
    fn is_servers(&self) -> bool {
        matches!(self, Failure::Server(_))
    }
}

/// What arrives on the call's queue besides commands.
pub(crate) enum Internal {
    Offered {
        generation: u64,
        result: Result<JoinOffer, ApiError>,
    },
    Ranked {
        generation: u64,
        candidates: Vec<Candidate>,
        /// Whether any answered, so the order says something worth keeping.
        measured: bool,
    },
    Opened {
        generation: u64,
        step: u64,
        result: Result<Arc<dyn Socket>, TransportError>,
    },
    ResumeOpened {
        generation: u64,
        step: u64,
        result: Result<Arc<dyn Socket>, TransportError>,
    },
    Frame {
        socket: u64,
        frame: ServerMessage,
    },
    SocketClosed {
        socket: u64,
    },
    ConnectionState {
        connection: u64,
        state: ConnectionState,
    },
    Timeout {
        generation: u64,
        step: u64,
        kind: Timer,
    },
    /// About the call's files (`transfers`), from the tasks they spawn and the platform's
    /// observers of their connections.
    Files(transfers::Event),
    /// The sender outside of id `sender` answered an offer of the capture connection, or could
    /// not.
    OutsideAnswered {
        sender: u64,
        revision: u64,
        sections: Vec<Section>,
        result: Result<String, String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Timer {
    /// `READY_TIMEOUT` after a socket was asked for.
    Ready,
    /// `CONNECT_TIMEOUT` after `ready`.
    Connect,
    /// The random pause before a rejoin.
    RejoinDelay,
    /// The offer's `offer_silence_seconds`, and up to `offer_silence_jitter` of it more, before
    /// the second offer of a rejoin whose server was found answering.
    OfferSilence,
    /// The random pause before trying `resume` again.
    ResumeRetry,
    /// `ICE_RESTART_INTERVAL` into a loss of the connection; `epoch` is the loss's, so a tick of
    /// a loss the connection has come back from is let go. Outlives the steps a resume moves
    /// through meanwhile, so it is judged by the epoch alone.
    Restart { epoch: u64 },
    /// As `Restart`, for a loss of the capture connection.
    CaptureRestart { epoch: u64 },
}

/// One signalling socket, numbered so frames from one the call has let go are told apart.
#[derive(Clone)]
pub(crate) struct Link {
    id: u64,
    signalling: Arc<Signalling>,
}

impl Link {
    /// A send that fails means the socket is closing, which `SocketClosed` tells of.
    pub(crate) async fn send(&self, frame: ClientMessage) {
        let _ = self.signalling.send(&frame).await;
    }

    fn close(&self) {
        self.signalling.close();
    }
}

/// The peer connection, numbered as `Link` is.
#[derive(Clone)]
struct Peer {
    id: u64,
    pc: Arc<dyn PeerConnection>,
}

/// The answer `peer` applies to an offer of `sections`: its platform's, with a share's sound
/// answered in stereo (`answer::stereo_answer`).
async fn answer_to(peer: &Peer, sections: &[Section]) -> Result<String, PeerConnectionError> {
    let share_sound: Vec<&str> = sections
        .iter()
        .filter(|s| matches!(s.content, SectionContent::ShareAudio { .. }))
        .map(|s| s.mid.as_str())
        .collect();
    let answer = peer.pc.create_answer().await?;
    stereo_answer(&answer, &share_sound)
        .map_err(|e| PeerConnectionError(format!("the answer could not be read: {e}")))
}

struct Forwarder {
    connection: u64,
    internal: mpsc::UnboundedSender<Internal>,
}

impl PeerConnectionObserver for Forwarder {
    fn connection_state_changed(&self, state: ConnectionState) {
        let _ = self.internal.send(Internal::ConnectionState {
            connection: self.connection,
            state,
        });
    }

    /// The call connection's candidates are never trickled: the voice server offers, and the
    /// answer carries them.
    fn ice_candidate(&self, _candidate: IceCandidate) {}

    /// The voice server opens no data channel on the call connection; one it did open is read by
    /// no one.
    fn data_channel_opened(&self, _channel: Arc<dyn DataChannel>) -> Arc<dyn DataChannelObserver> {
        Arc::new(Unread)
    }
}

/// Reads nothing of a data channel.
struct Unread;

impl DataChannelObserver for Unread {
    fn state_changed(&self, _state: DataChannelState) {}
    fn binary(&self, _data: Vec<u8>) {}
    fn text(&self, _text: String) {}
    fn buffered_amount_low(&self) {}
}

/// Why a channel is joined again without the user asking, and how far that has got.
#[derive(Clone, Copy, Debug)]
struct Rejoin {
    channel: Uuid,
    /// The server the call could not reach again, named in the offer asked for so the API
    /// server probes it: one that does not answer is offered no more, and one that does may be
    /// offered again, which a rejoin that cannot reach it waits out (`Timer::OfferSilence`) and
    /// asks once more.
    unreachable: Option<Uuid>,
    /// Whether that second offer has been asked for.
    retried: bool,
}

struct Trying {
    candidate: Candidate,
    link: Option<Link>,
}

/// A join or rejoin under way, from asking for the offer to the first connected candidate.
struct Attempt {
    rejoin: Option<Rejoin>,
    offer: Option<JoinOffer>,
    candidates: VecDeque<Candidate>,
    current: Option<Trying>,
    last_error: Option<Failure>,
    /// The last server tried that failed in a way of its own, which a second offer names.
    failed_on: Option<Uuid>,
    /// The offer, while it waits for the microphone the platform is opening
    /// (`CallObserver::microphone_wanted`).
    awaiting_microphone: Option<JoinOffer>,
}

struct Resuming {
    /// When the server's grace for the dropped socket runs out.
    deadline: Instant,
    link: Option<Link>,
    /// What was asked of the dropped socket meanwhile and must be asked again once the call is
    /// taken back: the user's state (`setState`), and the videos watched (`watch`). The call
    /// stays `Connected` through a resume, so each is sent as it is asked, to a socket that is
    /// gone; what the server kept (the hold, the silence) is not asked again.
    state_asked: bool,
    watch_asked: bool,
}

/// The call from `ready` on: a place on one server, its socket, and its peer connection.
struct Live {
    server: Candidate,
    link: Link,
    connection: Option<Peer>,
    /// The secret `resume` presents, made anew by each `ready`.
    secret: String,
    sections: Vec<Section>,
    transceivers: HashMap<String, TransceiverId>,
    /// The answer to the call connection's latest offer, by revision. The server restates an
    /// offer still outstanding after a resume, with the same revision, and the peer connection
    /// has already applied it: the same answer is sent again and nothing is negotiated anew.
    answered: Option<(u64, String)>,
    /// The track on the microphone's sender: `None` while the user shows muted or on hold.
    microphone_attached: Option<TrackId>,
    /// The volume last set on each receiver, so one is set only when it changes.
    volumes_applied: HashMap<TransceiverId, f64>,
    resuming: Option<Resuming>,
    /// Since when the connection has been `disconnected` or `failed` mid-call, while it is.
    lost: Option<Lost>,
    /// The last `silence` sent (its voices and shares), so an unchanged one is not sent again.
    /// A new place in a call silences no one; a resumed one keeps what was said before.
    silenced: (Vec<Uuid>, Vec<Uuid>),
    /// The capture connection, from the first external source asked for until the last is
    /// stopped: the server offers it once the first `send` with `external` reaches it, and takes
    /// it away with the last external source.
    capture: Option<Capture>,
}

/// The capture connection (`ConnectionKind::Capture`): a second peer connection carrying what
/// is sent from outside the call's own, every section of it one the client sends. The server
/// offers and the client answers, as for the call connection; nothing is received on it. It is
/// the platform's, or held by a sender outside the platform's WebRTC (`outside`).
#[derive(Default)]
struct Capture {
    /// Made for the first offer; `None` until it arrives, and always where `outside` holds it.
    connection: Option<Peer>,
    /// The sender outside the platform's WebRTC holding the connection, by the id the engine
    /// gave it, so an answer it gives once it has been let go is told apart.
    outside: Option<(u64, Outside)>,
    sections: Vec<Section>,
    transceivers: HashMap<String, TransceiverId>,
    /// The answer to its latest offer, by revision, for the same reason `Live::answered` is kept.
    answered: Option<(u64, String)>,
    lost: Option<Lost>,
}

/// A loss of the connection mid-call, asking for ICE restarts until it is back.
#[derive(Clone, Copy)]
struct Lost {
    since: Instant,
    epoch: u64,
}

impl Live {
    fn transceiver_of(&self, content: impl Fn(&SectionContent) -> bool) -> Option<TransceiverId> {
        self.sections
            .iter()
            .find(|section| content(&section.content))
            .and_then(|section| self.transceivers.get(&section.mid).copied())
    }

    fn sending_transceiver(&self, source: MediaSource) -> Option<TransceiverId> {
        self.transceiver_of(|content| *content == SectionContent::Sending { source })
    }

    /// The capture connection's transceiver sending `source`, with the connection it is on.
    fn capture_sender(&self, source: MediaSource) -> Option<(Peer, TransceiverId)> {
        let capture = self.capture.as_ref()?;
        let peer = capture.connection.clone()?;
        let section = capture
            .sections
            .iter()
            .find(|section| section.content == SectionContent::Sending { source })?;
        let transceiver = *capture.transceivers.get(&section.mid)?;
        Some((peer, transceiver))
    }

    /// Closes the capture connection and forgets it.
    fn close_capture(&mut self) {
        if let Some(capture) = self.capture.take() {
            capture.close();
        }
    }
}

impl Capture {
    /// Closes the connection, the platform's or the outside sender's.
    fn close(self) {
        if let Some(peer) = self.connection {
            peer.pc.close();
        }
        if let Some((_, outside)) = self.outside {
            outside.0.stop();
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Asked {
    muted: bool,
    deafened: bool,
    held: bool,
}

#[derive(Clone, Copy, Debug)]
struct Volume {
    gain: f64,
    muted: bool,
}

pub struct Call {
    platform: Platform,
    api: Arc<Api>,
    loopback_plain_text: bool,
    random: Box<dyn Fn() -> f64 + Send>,
    observer: Arc<dyn CallObserver>,
    internal: mpsc::UnboundedSender<Internal>,
    internal_rx: Option<mpsc::UnboundedReceiver<Internal>>,
    state: CallState,
    published: CallState,
    /// What the call's sounds are derived from, between one published snapshot and the next.
    sounds: Sounds,
    /// Counts up with every join, rejoin, leave, and end, so the result of work started before
    /// is let go.
    generation: u64,
    /// Counts up with every phase a timer could outlive, so a timer of a phase that is over is
    /// let go.
    step: u64,
    next_id: u64,
    /// The mute, deafen, and hold the user last asked for. In a call, `state.muted`,
    /// `state.deafened`, and `state.held` show the server's word, except that they show the
    /// user silenced the moment they ask to be: muting, deafening, and holding take effect at
    /// once (the microphone's track is taken off its sender here too, and the server never
    /// refuses them), while lifting them shows only once the server says it did, so a refused
    /// one never shows the user audible when they are not.
    asked: Asked,
    microphone: Option<TrackId>,
    volumes: HashMap<(Uuid, MediaSource), Volume>,
    attempt: Option<Attempt>,
    pending_rejoin: Option<Rejoin>,
    live: Option<Live>,
    /// The call's files, whose snapshot is `state.files`.
    transfers: Transfers,
    /// The latest ranking of each set of servers offered, by the set's sorted ids, kept for
    /// [`RANKING_KEPT`].
    rankings: HashMap<Vec<Uuid>, Ranking>,
}

/// Servers as they ranked nearest first, and when.
struct Ranking {
    at: Instant,
    order: Vec<Uuid>,
}

impl Call {
    pub fn new(platform: Platform, options: Options, observer: Arc<dyn CallObserver>) -> Self {
        let (internal, internal_rx) = mpsc::unbounded_channel();
        let api = Arc::new(Api::new(
            platform.http.clone(),
            &options.api_url,
            options.credentials,
        ));
        let transfers = Transfers::new(
            platform.files.clone(),
            platform.peer_connections.clone(),
            internal.clone(),
        );
        Self {
            platform,
            api,
            loopback_plain_text: options.loopback_plain_text,
            random: options.random,
            observer,
            internal,
            internal_rx: Some(internal_rx),
            state: CallState::default(),
            published: CallState::default(),
            sounds: Sounds::default(),
            generation: 0,
            step: 0,
            next_id: 0,
            asked: Asked::default(),
            microphone: None,
            volumes: HashMap::new(),
            attempt: None,
            pending_rejoin: None,
            live: None,
            transfers,
            rankings: HashMap::new(),
        }
    }

    /// Runs the call until `Shutdown` or the commands' sender is dropped, leaving any call then.
    pub async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut internal = self.internal_rx.take().expect("run is called once");
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Shutdown) | None => {
                        self.generation += 1;
                        self.teardown(false).await;
                        self.reset_to_idle();
                        self.publish();
                        return;
                    }
                    Some(command) => self.handle_command(command).await,
                },
                event = internal.recv() => match event {
                    Some(event) => self.handle_internal(event).await,
                    None => return,
                },
            }
            self.publish();
        }
    }

    fn publish(&mut self) {
        self.state.files = self.transfers.snapshot();
        self.state.revision = self.published.revision;
        if self.state != self.published {
            self.state.revision += 1;
            let before = std::mem::replace(&mut self.published, self.state.clone());
            self.observer.state_changed(&self.published);
            for cue in self.sounds.cues(&before, &self.published) {
                self.observer.play_sound(cue);
            }
        }
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn timer(&self, kind: Timer, after: Duration) {
        let internal = self.internal.clone();
        let (generation, step) = (self.generation, self.step);
        spawn(async move {
            sleep(after).await;
            let _ = internal.send(Internal::Timeout {
                generation,
                step,
                kind,
            });
        });
    }

    /// A random pause of at most `max`.
    fn pause(&self, max: Duration) -> Duration {
        max.mul_f64((self.random)())
    }

    /// Wraps a socket and reads it until it closes, each frame arriving on the queue.
    fn link(&mut self, socket: Arc<dyn Socket>) -> Link {
        let link = Link {
            id: self.id(),
            signalling: Arc::new(Signalling::new(socket)),
        };
        let (reader, internal, id) = (link.signalling.clone(), self.internal.clone(), link.id);
        spawn(async move {
            loop {
                match reader.receive().await {
                    Incoming::Frame(frame) => {
                        let _ = internal.send(Internal::Frame { socket: id, frame });
                    }
                    Incoming::Unknown { .. } => {}
                    Incoming::Closed => {
                        let _ = internal.send(Internal::SocketClosed { socket: id });
                        return;
                    }
                }
            }
        });
        link
    }

    fn open(&self, url: String, step: u64, resume: bool) {
        let (sockets, internal, generation) = (
            self.platform.sockets.clone(),
            self.internal.clone(),
            self.generation,
        );
        spawn(async move {
            let result = sockets.connect(url, None).await;
            let _ = internal.send(if resume {
                Internal::ResumeOpened {
                    generation,
                    step,
                    result,
                }
            } else {
                Internal::Opened {
                    generation,
                    step,
                    result,
                }
            });
        });
    }

    // --- Commands ---------------------------------------------------------------------------

    async fn handle_command(&mut self, command: Command) {
        match command {
            Command::Join { channel } => self.join(channel).await,
            Command::Leave => self.leave().await,
            Command::SetMuted(muted) => {
                self.ask(Asked {
                    muted,
                    ..self.asked
                })
                .await
            }
            Command::SetDeafened(deafened) => {
                self.ask(Asked {
                    deafened,
                    ..self.asked
                })
                .await
            }
            Command::SetHeld(held) => self.ask(Asked { held, ..self.asked }).await,
            Command::SetServerMuted(server_muted) => {
                if self.state.status != CallStatus::Idle {
                    self.state.server_muted = server_muted;
                }
            }
            Command::SetMicrophone(track) => self.set_microphone(track).await,
            Command::StartSource {
                source,
                track,
                external,
            } => self.start_source(source, track, external).await,
            Command::StartOutside {
                sources,
                track,
                sender,
            } => self.start_outside(sources, track, sender).await,
            Command::StopSource(source) => self.stop_source(source).await,
            Command::ReplaceSource { source, track } => self.replace_source(source, track).await,
            Command::SetWatched(video) => self.set_watched(video).await,
            Command::SetUserVolume { user, source, gain } => {
                self.volumes
                    .entry((user, source))
                    .or_insert(Volume {
                        gain: 1.0,
                        muted: false,
                    })
                    .gain = gain.clamp(0.0, 10.0);
                self.apply_volumes(user, source).await;
                self.update_silence().await;
            }
            Command::SetUserMuted {
                user,
                source,
                muted,
            } => {
                self.volumes
                    .entry((user, source))
                    .or_insert(Volume {
                        gain: 1.0,
                        muted: false,
                    })
                    .muted = muted;
                self.apply_volumes(user, source).await;
                self.update_silence().await;
            }
            Command::SessionEnded {
                session,
                channel,
                reason,
            } => self.session_ended(session, channel, reason).await,
            Command::AcknowledgeEnd => self.state.ended_reason = None,
            Command::ClearStateRefusal => self.state.state_refused = None,
            Command::ClearSourceRefusal => self.state.source_refused = None,
            Command::OfferFile {
                offer,
                reference,
                name,
                allow_direct,
                valid_for_seconds,
            } => {
                self.transfers
                    .offer(offer, reference, name, allow_direct, valid_for_seconds);
            }
            Command::WithdrawOffer(offer) => {
                let link = self.live_link();
                self.transfers.withdraw(link.as_ref(), offer).await;
            }
            Command::AcceptOffer {
                offer,
                mode,
                destination,
            } => {
                let link = self.live_link();
                self.transfers
                    .accept(link.as_ref(), offer, mode, destination);
            }
            Command::CancelTransfer { offer, peer } => {
                let link = self.live_link();
                self.transfers.cancel(link.as_ref(), offer, peer).await;
            }
            Command::DismissTransfer { offer, peer } => self.transfers.dismiss(offer, peer),
            Command::ClearFileFailure => self.transfers.clear_failure(),
            Command::Shutdown => {}
        }
    }

    /// The socket of the call's place, while the call has one; a file command outside a call
    /// has nowhere to go.
    fn live_link(&self) -> Option<Link> {
        self.live.as_ref().map(|live| live.link.clone())
    }

    async fn join(&mut self, channel: Uuid) {
        // Already in, or on the way into, this very call: nothing to do.
        if self.state.channel == Some(channel)
            && matches!(
                self.state.status,
                CallStatus::Joining | CallStatus::Connected | CallStatus::Rejoining
            )
        {
            return;
        }
        // Moving from one call to another keeps the microphone open for the next one.
        if self.state.channel.is_some() {
            self.teardown(true).await;
            if self.state.channel != Some(channel) {
                self.state.watching.clear();
            }
        }
        self.generation += 1;
        self.pending_rejoin = None;
        self.state.status = CallStatus::Joining;
        self.state.channel = Some(channel);
        self.state.error_kind = None;
        self.state.error = None;
        self.state.retry_after_seconds = None;
        self.state.ended_reason = None;
        self.state.state_refused = None;
        self.state.source_refused = None;
        self.start_attempt(channel, None);
    }

    async fn leave(&mut self) {
        if self.state.status == CallStatus::Idle {
            return;
        }
        self.generation += 1;
        self.teardown(false).await;
        self.reset_to_idle();
    }

    /// Ends the call without the user asking, telling them why when there is a reason.
    async fn end(&mut self, reason: Option<EndedReason>) {
        self.generation += 1;
        self.teardown(false).await;
        self.reset_to_idle();
        self.state.ended_reason = reason;
    }

    /// The state outside a call: nothing of one, the mute, deafen, and hold lifted.
    fn reset_to_idle(&mut self) {
        self.state = CallState {
            revision: self.state.revision,
            microphone: self.state.microphone.clone(),
            ..CallState::default()
        };
        self.asked = Asked::default();
    }

    /// Asks for `asked` as the user's mute, deafen, and hold. Outside a connected call it simply
    /// is the state; in one, whatever it silences shows at once and whatever it lifts waits for
    /// the voice server (`participantState`).
    async fn ask(&mut self, asked: Asked) {
        self.asked = asked;
        self.state.state_refused = None;
        if self.state.status != CallStatus::Connected {
            self.state.muted = asked.muted;
            self.state.deafened = asked.deafened;
            self.state.held = asked.held;
            return;
        }
        self.state.muted |= asked.muted;
        self.state.deafened |= asked.deafened;
        self.state.held |= asked.held;
        self.hold_microphone().await;
        self.send_state().await;
    }

    async fn send_state(&mut self) {
        if let Some(live) = &mut self.live {
            if let Some(resuming) = &mut live.resuming {
                resuming.state_asked = true;
            }
            let link = live.link.clone();
            link.send(ClientMessage::SetState {
                muted: self.asked.muted,
                deafened: self.asked.deafened,
                held: self.asked.held,
            })
            .await;
        }
    }

    /// The track the microphone's sender carries: the microphone, or nothing while the user
    /// shows muted or on hold, so nothing leaves the device whatever the server does with its
    /// pause. A camera or share sent while on hold is left on its sender, as the web client
    /// leaves its tracks live: the server pauses them, and the hold is a phone call's length.
    fn outgoing_microphone(&self) -> Option<TrackId> {
        if self.state.muted || self.state.held {
            None
        } else {
            self.microphone.clone()
        }
    }

    /// Keeps the microphone's sender carrying `outgoing_microphone`.
    async fn hold_microphone(&mut self) {
        let wanted = self.outgoing_microphone();
        let Some(live) = &mut self.live else {
            return;
        };
        let (Some(peer), Some(transceiver)) = (
            live.connection.clone(),
            live.sending_transceiver(MediaSource::Microphone),
        ) else {
            return;
        };
        if live.microphone_attached == wanted {
            return;
        }
        live.microphone_attached = wanted.clone();
        let _ = peer.pc.replace_track(transceiver, wanted).await;
    }

    async fn set_microphone(&mut self, track: Option<TrackId>) {
        self.microphone = track.clone();
        self.state.microphone = track.clone();
        let awaiting = self
            .attempt
            .as_mut()
            .and_then(|attempt| attempt.awaiting_microphone.take());
        if let Some(offer) = awaiting {
            match track {
                Some(_) => self.reach(offer).await,
                None => self.fail_attempt(Failure::Microphone).await,
            }
            return;
        }
        if self.live.is_none() {
            return;
        }
        let sending = self
            .state
            .sources
            .iter()
            .position(|source| source.source == MediaSource::Microphone);
        match (track, sending) {
            (Some(track), Some(at)) => {
                self.state.sources[at].track = track;
                self.hold_microphone().await;
            }
            (Some(track), None) => {
                if self.state.grants.speak {
                    self.request_source(MediaSource::Microphone, track, false)
                        .await;
                }
            }
            (None, Some(_)) => self.stop_source(MediaSource::Microphone).await,
            (None, None) => {}
        }
    }

    /// Asks the server for a section to send `source` on; the offer that brings it takes the
    /// track. An `external` source is sent on the capture connection, which the server offers
    /// once the first such `send` reaches it.
    async fn request_source(&mut self, source: MediaSource, track: TrackId, external: bool) {
        let Some(live) = &mut self.live else {
            return;
        };
        if external && live.capture.is_none() {
            live.capture = Some(Capture::default());
        }
        self.state.sources.push(LocalSource {
            source,
            track,
            live: false,
            external,
        });
        let link = live.link.clone();
        link.send(ClientMessage::Send { source, external }).await;
    }

    /// Why `source` cannot be sent now, if it cannot.
    fn unsendable(&self, source: MediaSource) -> Option<&'static str> {
        if self.state.status != CallStatus::Connected {
            Some("not in a call")
        } else if !self.state.grants.may_send(source) {
            Some("this call does not let you send it")
        } else if self.state.sources.iter().any(|s| s.source == source) {
            Some("already sending it")
        } else {
            None
        }
    }

    async fn start_source(&mut self, source: MediaSource, track: TrackId, external: bool) {
        if source == MediaSource::Microphone && !external {
            self.set_microphone(Some(track)).await;
            return;
        }
        let refused = self.unsendable(source);
        if let Some(detail) = refused {
            self.state.source_refused = Some(SourceRefusal {
                source,
                refusal: Refusal {
                    detail: detail.to_string(),
                    retry_after_seconds: None,
                },
            });
            return;
        }
        self.state.source_refused = None;
        self.request_source(source, track, external).await;
    }

    /// `Command::StartOutside`: `sources` are asked for on a capture connection `sender` holds.
    /// One that cannot be sent, or a capture connection already held for others, refuses the
    /// share (as `end_capture` does) and stops the sender, which is never offered anything.
    async fn start_outside(&mut self, sources: Vec<MediaSource>, track: TrackId, sender: Outside) {
        let refused = sources
            .iter()
            .find_map(|&source| self.unsendable(source))
            .or_else(|| {
                self.live
                    .as_ref()
                    .is_some_and(|live| live.capture.is_some())
                    .then_some("already sending from outside the call")
            });
        if let Some(detail) = refused {
            sender.0.stop();
            self.state.source_refused = Some(SourceRefusal {
                source: MediaSource::Screen,
                refusal: Refusal {
                    detail: detail.to_string(),
                    retry_after_seconds: None,
                },
            });
            return;
        }
        let id = self.id();
        let Some(live) = &mut self.live else {
            sender.0.stop();
            return;
        };
        live.capture = Some(Capture {
            outside: Some((id, sender)),
            ..Capture::default()
        });
        self.state.source_refused = None;
        for source in sources {
            self.request_source(source, track.clone(), true).await;
        }
    }

    /// `Command::ReplaceSource`: the sender takes `track` at once where it has a section, and the
    /// next offer gives it `track` where it has none yet, as it would have given the one replaced.
    /// A sender that will not take it stops the source, refused with WebRTC's reason, as a `send`
    /// the voice server refuses does (`unsent`): the platform let the track replaced go, so
    /// nothing it could still carry is what the user chose.
    async fn replace_source(&mut self, source: MediaSource, track: TrackId) {
        if source == MediaSource::Microphone {
            self.set_microphone(Some(track)).await;
            return;
        }
        let Some(sending) = self.state.sources.iter_mut().find(|s| s.source == source) else {
            return;
        };
        sending.track = track.clone();
        let external = sending.external;
        let Some(live) = &self.live else {
            return;
        };
        let sender = if external {
            live.capture_sender(source)
        } else {
            live.connection
                .clone()
                .zip(live.sending_transceiver(source))
        };
        let Some((peer, transceiver)) = sender else {
            return;
        };
        if let Err(error) = peer.pc.replace_track(transceiver, Some(track)).await {
            let refusal = Refusal {
                detail: format!("WebRTC could not send it: {error}"),
                retry_after_seconds: None,
            };
            self.unsent(vec![source], refusal).await;
        }
    }

    /// Stops sending `source`: its sender carries nothing from now, and the server takes its
    /// section away in a later offer. The microphone stays held for the next time it may be
    /// sent. The last external source stopped takes the capture connection with it, as it does
    /// at the server.
    async fn stop_source(&mut self, source: MediaSource) {
        let Some(at) = self.state.sources.iter().position(|s| s.source == source) else {
            return;
        };
        let external = self.state.sources.remove(at).external;
        let Some(live) = &mut self.live else {
            return;
        };
        let link = live.link.clone();
        if external {
            if let Some((peer, transceiver)) = live.capture_sender(source) {
                let _ = peer.pc.replace_track(transceiver, None).await;
            }
        } else if let (Some(peer), Some(transceiver)) =
            (live.connection.clone(), live.sending_transceiver(source))
        {
            if source == MediaSource::Microphone {
                live.microphone_attached = None;
            }
            let _ = peer.pc.replace_track(transceiver, None).await;
        }
        link.send(ClientMessage::StopSending { source }).await;
        self.release_capture_if_idle();
    }

    /// Stops the share, its picture and its sound, wherever each is sent.
    async fn stop_share(&mut self) {
        self.stop_source(MediaSource::Screen).await;
        self.stop_source(MediaSource::ScreenAudio).await;
    }

    /// Stops `sources`, which cannot be sent, each as the user would stop it, and shows why as
    /// `source_refused`. The share stops whole where its picture, or its sound on the capture
    /// connection, is among them (`stops_share`), refused as the share's picture.
    async fn unsent(&mut self, sources: Vec<MediaSource>, refusal: Refusal) {
        let whole = sources
            .iter()
            .any(|&source| stops_share(&self.state.sources, source));
        for source in sources {
            self.stop_source(source).await;
            self.state.source_refused = Some(SourceRefusal {
                source,
                refusal: refusal.clone(),
            });
        }
        if whole {
            self.stop_share().await;
            self.state.source_refused = Some(SourceRefusal {
                source: MediaSource::Screen,
                refusal,
            });
        }
    }

    /// Closes the capture connection once no external source is sent or asked for.
    fn release_capture_if_idle(&mut self) {
        if self.state.sources.iter().any(|s| s.external) {
            return;
        }
        if let Some(live) = &mut self.live {
            live.close_capture();
        }
    }

    /// Ends what is sent on the capture connection, with `refusal` as the share's reason: the
    /// connection could not be made, negotiated, or kept. The server is told of each source still
    /// asked for.
    async fn end_capture(&mut self, refusal: Option<Refusal>) {
        let external: Vec<MediaSource> = self
            .state
            .sources
            .iter()
            .filter(|s| s.external)
            .map(|s| s.source)
            .collect();
        for source in external {
            self.stop_source(source).await;
        }
        if let Some(live) = &mut self.live {
            live.close_capture();
        }
        if let Some(refusal) = refusal {
            self.state.source_refused = Some(SourceRefusal {
                source: MediaSource::Screen,
                refusal,
            });
        }
    }

    /// Asks for `video`, the first `max_watched_video` of it: the server gives sections for no
    /// more and leaves the rest out, so asking for them would only mislead the state. Sent as soon
    /// as the call has its place (`ready`); kept for it before.
    async fn set_watched(&mut self, mut video: Vec<WatchedVideo>) {
        if let Some(live) = &mut self.live {
            if let Some(resuming) = &mut live.resuming {
                resuming.watch_asked = true;
            }
            video.truncate(self.state.max_watched_video as usize);
            self.state.watching = video.clone();
            let link = live.link.clone();
            link.send(ClientMessage::Watch { video }).await;
        } else {
            self.state.watching = video;
        }
    }

    fn effective_volume(&self, user: Uuid, source: MediaSource) -> f64 {
        self.volumes
            .get(&(user, source))
            .map_or(1.0, |volume| if volume.muted { 0.0 } else { volume.gain })
    }

    /// Sets the volume of every receiver carrying `user`'s `source` now: the slots they are
    /// in, or the sound of their share.
    async fn apply_volumes(&mut self, user: Uuid, source: MediaSource) {
        let mids: Vec<String> = match source {
            MediaSource::Microphone => self
                .state
                .slots
                .iter()
                .filter(|slot| slot.user == Some(user))
                .filter_map(|slot| self.slot_mid(slot.slot))
                .collect(),
            MediaSource::ScreenAudio => self
                .live
                .iter()
                .flat_map(|live| &live.sections)
                .filter(|section| section.content == SectionContent::ShareAudio { user })
                .map(|section| section.mid.clone())
                .collect(),
            MediaSource::Screen | MediaSource::Camera => Vec::new(),
        };
        for mid in mids {
            self.apply_volume(&mid, user, source).await;
        }
    }

    /// Tells the voice server whom this user plays at nothing (muted for me, or turned all the
    /// way down), when that changed: it then puts none of their voice in this user's audio slots
    /// and offers no sound of their share, so none plays even for the moment before a slot's
    /// volume follows its new occupant. The per-slot volume stays for the volume itself.
    async fn update_silence(&mut self) {
        let now = {
            let silenced = |source: MediaSource| -> Vec<Uuid> {
                let mut users: Vec<Uuid> = self
                    .state
                    .participants
                    .iter()
                    .map(|p| p.user)
                    .filter(|user| self.effective_volume(*user, source) == 0.0)
                    .collect();
                users.sort();
                users
            };
            (
                silenced(MediaSource::Microphone),
                silenced(MediaSource::ScreenAudio),
            )
        };
        let Some(live) = &mut self.live else {
            return;
        };
        if live.silenced == now {
            return;
        }
        live.silenced = now.clone();
        let link = live.link.clone();
        link.send(ClientMessage::Silence {
            voices: now.0,
            shares: now.1,
        })
        .await;
    }

    fn slot_mid(&self, slot: u8) -> Option<String> {
        self.live.as_ref().and_then(|live| {
            live.sections
                .iter()
                .find(|section| section.content == SectionContent::AudioSlot { slot })
                .map(|section| section.mid.clone())
        })
    }

    async fn apply_volume(&mut self, mid: &str, user: Uuid, source: MediaSource) {
        let volume = self.effective_volume(user, source);
        let Some(live) = &mut self.live else {
            return;
        };
        let (Some(peer), Some(&transceiver)) =
            (live.connection.clone(), live.transceivers.get(mid))
        else {
            return;
        };
        // A receiver plays at 1 until told otherwise.
        if live
            .volumes_applied
            .get(&transceiver)
            .copied()
            .unwrap_or(1.0)
            == volume
        {
            return;
        }
        live.volumes_applied.insert(transceiver, volume);
        let _ = peer.pc.set_receiver_volume(transceiver, volume).await;
    }

    /// The API server ended a call. Only the end of this call's own session counts: the end of
    /// another session of the channel, as of the dead one a rejoin has already left behind,
    /// changes nothing, so a rejoin is not rejoined again when the API server ends the session
    /// it replaced.
    async fn session_ended(&mut self, session: Uuid, channel: Uuid, reason: SessionEndReason) {
        if self.state.channel != Some(channel)
            || self.state.session != Some(session)
            || self.state.status == CallStatus::Idle
        {
            return;
        }
        match reason {
            SessionEndReason::ServerLost | SessionEndReason::ServerRemoved => {
                self.rejoin(None).await
            }
            SessionEndReason::Idle => self.end(Some(EndedReason::Idle)).await,
            SessionEndReason::Empty => {}
        }
    }

    // --- Joining ----------------------------------------------------------------------------

    fn start_attempt(&mut self, channel: Uuid, rejoin: Option<Rejoin>) {
        self.step += 1;
        let unreachable = rejoin.as_ref().and_then(|plan| plan.unreachable);
        self.attempt = Some(Attempt {
            rejoin,
            offer: None,
            candidates: VecDeque::new(),
            current: None,
            last_error: None,
            failed_on: None,
            awaiting_microphone: None,
        });
        let (api, internal, generation) =
            (self.api.clone(), self.internal.clone(), self.generation);
        spawn(async move {
            let result = api.join_offer(channel, unreachable).await;
            let _ = internal.send(Internal::Offered { generation, result });
        });
    }

    async fn offered(&mut self, result: Result<JoinOffer, ApiError>) {
        if self.attempt.is_none() {
            return;
        }
        let offer = match result {
            Ok(offer) => offer,
            Err(e) => return self.fail_attempt(Failure::Offer(e)).await,
        };
        self.state.grants = Grants {
            speak: offer.speak,
            share_screen: offer.share_screen,
            camera: offer.use_camera,
            transfer_files: offer.transfer_files,
        };
        self.state.server_muted = offer.server_muted;
        // Someone who may not speak joins to listen, and a microphone kept open from a call they
        // could speak in is let go; someone who may must have given one, or be about to, since
        // its absence is this device's, never a voice server's, so no server is tried or blamed
        // for it.
        if !offer.speak {
            self.microphone = None;
            self.state.microphone = None;
        } else if self.microphone.is_none() {
            if !self.observer.microphone_wanted() {
                return self.fail_attempt(Failure::Microphone).await;
            }
            if let Some(attempt) = &mut self.attempt {
                attempt.awaiting_microphone = Some(offer);
            }
            return;
        }
        self.reach(offer).await;
    }

    /// Tries the servers `offer` names, nearest first.
    async fn reach(&mut self, offer: JoinOffer) {
        // A server not reached over HTTPS is never tried, nor reported as failing: it is not at
        // fault.
        let mut reachable = Vec::new();
        let mut refused = None;
        for candidate in &offer.candidates {
            match signalling_url(&candidate.url, self.loopback_plain_text) {
                Ok(_) => reachable.push(candidate.clone()),
                Err(insecure) => {
                    refused.get_or_insert(insecure);
                }
            }
        }
        if reachable.is_empty()
            && let Some(insecure) = refused
        {
            return self.fail_attempt(Failure::Insecure(insecure.0)).await;
        }
        if let Some(attempt) = &mut self.attempt {
            attempt.offer = Some(offer);
        }
        if reachable.len() <= 1 {
            self.ranked(reachable).await;
            return;
        }
        if let Some(order) = self.kept_ranking(&reachable) {
            let mut kept = reachable;
            kept.sort_by_key(|candidate| order.iter().position(|id| *id == candidate.id));
            self.ranked(kept).await;
            return;
        }
        let (api, internal, generation) =
            (self.api.clone(), self.internal.clone(), self.generation);
        spawn(async move {
            let pings: Vec<_> = reachable
                .iter()
                .map(|candidate| {
                    let (api, url) = (api.clone(), candidate.url.clone());
                    spawn(async move { api.voice_server_health(&url, PING_TIMEOUT).await })
                })
                .collect();
            let mut ranked: Vec<(Option<Duration>, Candidate)> = Vec::new();
            for (ping, candidate) in pings.into_iter().zip(reachable) {
                ranked.push((ping.await.unwrap_or(None), candidate));
            }
            // Nearest first; those that did not answer last, in their offered order.
            ranked.sort_by_key(|(latency, _)| (latency.is_none(), *latency));
            let _ = internal.send(Internal::Ranked {
                generation,
                measured: ranked.iter().any(|(latency, _)| latency.is_some()),
                candidates: ranked.into_iter().map(|(_, c)| c).collect(),
            });
        });
    }

    /// The order `candidates` ranked in within [`RANKING_KEPT`], when they were offered
    /// together.
    fn kept_ranking(&mut self, candidates: &[Candidate]) -> Option<Vec<Uuid>> {
        self.rankings
            .retain(|_, ranking| ranking.at.elapsed() < RANKING_KEPT);
        self.rankings
            .get(&set_of(candidates))
            .map(|ranking| ranking.order.clone())
    }

    /// Keeps the order `candidates` ranked in. A ranking none answered is not kept: the next
    /// join pings them again.
    fn keep_ranking(&mut self, candidates: &[Candidate], measured: bool) {
        if measured {
            self.rankings.insert(
                set_of(candidates),
                Ranking {
                    at: Instant::now(),
                    order: candidates.iter().map(|candidate| candidate.id).collect(),
                },
            );
        }
    }

    async fn ranked(&mut self, candidates: Vec<Candidate>) {
        let Some(attempt) = &mut self.attempt else {
            return;
        };
        attempt.candidates = candidates.into();
        self.next_candidate().await;
    }

    async fn next_candidate(&mut self) {
        loop {
            let Some(attempt) = &mut self.attempt else {
                return;
            };
            let Some(candidate) = attempt.candidates.pop_front() else {
                let failure = attempt
                    .last_error
                    .take()
                    .unwrap_or_else(|| Failure::Server("no voice server could be reached".into()));
                return self.fail_attempt(failure).await;
            };
            let Ok(url) = signalling_url(&candidate.url, self.loopback_plain_text) else {
                continue;
            };
            attempt.current = Some(Trying {
                candidate,
                link: None,
            });
            self.step += 1;
            let step = self.step;
            self.open(url, step, false);
            self.timer(Timer::Ready, READY_TIMEOUT);
            return;
        }
    }

    async fn opened(&mut self, result: Result<Arc<dyn Socket>, TransportError>) {
        let socket = match result {
            Ok(socket) => socket,
            Err(e) => {
                return self
                    .candidate_failed(Failure::Server(format!(
                        "the voice server did not accept the connection: {e}"
                    )))
                    .await;
            }
        };
        let token = self
            .attempt
            .as_ref()
            .and_then(|attempt| attempt.offer.as_ref())
            .map(|offer| offer.token.clone());
        let (Some(token), Some(trying)) = (
            token,
            self.attempt.as_ref().and_then(|a| a.current.as_ref()),
        ) else {
            socket.close();
            return;
        };
        if trying.link.is_some() {
            socket.close();
            return;
        }
        let link = self.link(socket);
        link.send(ClientMessage::Identify { token }).await;
        if let Some(trying) = self.attempt.as_mut().and_then(|a| a.current.as_mut()) {
            trying.link = Some(link);
        }
    }

    /// What the candidate being tried sent before `ready`.
    async fn identifying_frame(&mut self, frame: ServerMessage) {
        match frame {
            ServerMessage::Ready {
                session,
                user,
                participants,
                audio_slots,
                max_watched_video,
                resume,
                offers,
                links,
                transfers,
            } => {
                self.admitted(
                    session,
                    user,
                    participants,
                    (audio_slots, max_watched_video),
                    resume,
                )
                .await;
                self.transfers.reset(user, offers, links, transfers);
            }
            // Turned away for joining too fast is a refusal to wait out, not the server failing,
            // and another server would refuse it no differently.
            ServerMessage::Error {
                detail,
                fatal: true,
                retry_after_seconds: Some(seconds),
                ..
            } => {
                self.fail_attempt(Failure::Refused(Refusal {
                    detail,
                    retry_after_seconds: Some(seconds),
                }))
                .await
            }
            ServerMessage::Error {
                detail,
                fatal: true,
                ..
            } => self.candidate_failed(Failure::Server(detail)).await,
            _ => {}
        }
    }

    /// `ready` arrived: the client has its place in the call. Its peer connection is made for
    /// the server to offer, and it asks to send its microphone, which the first offer or the
    /// next carries a section for.
    async fn admitted(
        &mut self,
        session: Uuid,
        user: Uuid,
        participants: Vec<ParticipantInfo>,
        (audio_slots, max_watched_video): (u8, u32),
        secret: String,
    ) {
        let Some(trying) = self.attempt.as_mut().and_then(|a| a.current.take()) else {
            return;
        };
        let Some(link) = trying.link else {
            return;
        };
        self.step += 1;
        self.state.session = Some(session);
        self.state.user = Some(user);
        self.state.participants = participants.into_iter().map(participant).collect();
        self.state.audio_slots = audio_slots;
        self.state.max_watched_video = max_watched_video;
        self.live = Some(Live {
            server: trying.candidate,
            link,
            connection: None,
            secret,
            sections: Vec::new(),
            transceivers: HashMap::new(),
            answered: None,
            microphone_attached: None,
            volumes_applied: HashMap::new(),
            resuming: None,
            lost: None,
            silenced: (Vec::new(), Vec::new()),
            capture: None,
        });
        let id = self.id();
        let observer = Arc::new(Forwarder {
            connection: id,
            internal: self.internal.clone(),
        });
        match self
            .platform
            .peer_connections
            .create(PeerConnectionKind::Call, Configuration::default(), observer)
            .await
        {
            Ok(pc) => {
                if let Some(live) = &mut self.live {
                    live.connection = Some(Peer { id, pc });
                }
            }
            Err(e) => {
                return self
                    .fail_attempt(Failure::Device(format!(
                        "the peer connection could not be made: {e}"
                    )))
                    .await;
            }
        }
        if self.state.grants.speak
            && let Some(microphone) = self.microphone.clone()
        {
            self.request_source(MediaSource::Microphone, microphone, false)
                .await;
        }
        // What is watched is asked for with `ready`, not once connected, so a rejoined call's
        // first offer carries its videos; `ready` already names what each participant sends, and
        // no `sources` frame comes for a source that was live before.
        if !self.state.watching.is_empty() {
            let video = self.state.watching.clone();
            self.set_watched(video).await;
        }
        self.update_silence().await;
        self.timer(Timer::Connect, CONNECT_TIMEOUT);
    }

    /// The candidate being tried failed in a way that is its own: it is reported to the API
    /// server, whatever it set up is released (the microphone kept for the next), and the next
    /// candidate tried.
    async fn candidate_failed(&mut self, failure: Failure) {
        let Some(attempt) = &mut self.attempt else {
            return;
        };
        attempt.last_error = Some(failure);
        let mut server = None;
        if let Some(trying) = attempt.current.take() {
            if let Some(link) = trying.link {
                link.close();
            }
            server = Some(trying.candidate.id);
        }
        if server.is_none() {
            server = self.live.as_ref().map(|live| live.server.id);
        }
        attempt.failed_on = server.or(attempt.failed_on);
        self.release_live().await;
        if let Some(server) = server {
            let api = self.api.clone();
            spawn(async move {
                let _ = api.report_failure(server).await;
            });
        }
        self.next_candidate().await;
    }

    /// The attempt is over without a call. A rejoin that named the server it could not reach,
    /// and was offered servers it could not reach either (that one, found answering, say), asks
    /// for one more offer once the offer's `offer_silence_seconds` and up to
    /// `offer_silence_jitter` of it more have passed, naming the server it last failed on;
    /// everything else fails the call now.
    async fn fail_attempt(&mut self, failure: Failure) {
        let attempt = self.attempt.as_ref();
        let plan = attempt.and_then(|attempt| attempt.rejoin);
        let silence = attempt
            .and_then(|attempt| attempt.offer.as_ref())
            .and_then(|offer| offer.offer_silence_seconds)
            .unwrap_or(CALL_TIMING.default_offer_silence_seconds);
        let failed_on = attempt.and_then(|attempt| attempt.failed_on);
        if let Some(plan) = plan
            && plan.unreachable.is_some()
            && !plan.retried
            && failure.is_servers()
        {
            self.teardown(true).await;
            self.state.status = CallStatus::Rejoining;
            self.pending_rejoin = Some(Rejoin {
                retried: true,
                unreachable: failed_on.or(plan.unreachable),
                ..plan
            });
            let wait = Duration::from_secs(silence)
                .mul_f64(1.0 + CALL_TIMING.offer_silence_jitter * (self.random)());
            self.timer(Timer::OfferSilence, wait);
            return;
        }
        self.teardown(false).await;
        self.state.status = CallStatus::Failed;
        self.state.error_kind = Some(failure.kind());
        self.state.error = Some(failure.detail());
        self.state.retry_after_seconds = failure.retry_after_seconds();
    }

    /// The peer connection connected while joining: the call is on.
    async fn finish_join(&mut self) {
        self.step += 1;
        self.attempt = None;
        self.pending_rejoin = None;
        self.state.status = CallStatus::Connected;
        self.state.error = None;
        self.state.error_kind = None;
        self.state.retry_after_seconds = None;
        self.send_state().await;
    }

    /// Joins the channel again after a random pause of at most `REJOIN_DELAY_MAX`. `unreachable`
    /// is the server the call was on when it could not be reached again (every resume failed
    /// within the grace): the offer names it, so the API server probes it and, when it does not
    /// answer, ends its calls and offers servers that do; when it answers and is offered again,
    /// a rejoin that cannot reach it waits (`fail_attempt`) and asks once more before giving up.
    async fn rejoin(&mut self, unreachable: Option<Uuid>) {
        let Some(channel) = self.state.channel else {
            return;
        };
        if self.pending_rejoin.is_some() || self.attempt.is_some() {
            return;
        }
        self.teardown(true).await;
        self.generation += 1;
        self.state.status = CallStatus::Rejoining;
        self.pending_rejoin = Some(Rejoin {
            channel,
            unreachable,
            retried: false,
        });
        let pause = self.pause(REJOIN_DELAY_MAX);
        self.timer(Timer::RejoinDelay, pause);
    }

    /// Releases the call's place on its server and everything of it: `leave` is sent, the
    /// sockets closed, the peer connection closed, and what the client sent and received
    /// forgotten, so the platform releases those tracks. The microphone is `teardown`'s.
    async fn release_live(&mut self) {
        let Some(live) = self.live.take() else {
            return;
        };
        live.link.send(ClientMessage::Leave).await;
        live.link.close();
        if let Some(resuming) = &live.resuming
            && let Some(link) = &resuming.link
        {
            link.close();
        }
        if let Some(peer) = &live.connection {
            peer.pc.close();
        }
        if let Some(capture) = live.capture {
            capture.close();
        }
        self.transfers.close_all(&HashSet::new());
        self.state.session = None;
        self.state.user = None;
        self.state.participants.clear();
        self.state.sources.clear();
        self.state.audio_slots = 0;
        self.state.max_watched_video = 0;
        self.state.slots.clear();
        self.state.videos.clear();
        self.state.share_audio.clear();
    }

    /// Releases everything the call holds; every timer and spawned step of it is let go.
    /// `keep_microphone` leaves the microphone held for the next attempt or call.
    async fn teardown(&mut self, keep_microphone: bool) {
        self.step += 1;
        self.pending_rejoin = None;
        if let Some(trying) = self.attempt.take().and_then(|attempt| attempt.current)
            && let Some(link) = trying.link
        {
            link.close();
        }
        self.release_live().await;
        if !keep_microphone {
            self.microphone = None;
            self.state.microphone = None;
        }
    }

    // --- Events -----------------------------------------------------------------------------

    async fn handle_internal(&mut self, event: Internal) {
        match event {
            Internal::Offered { generation, result } => {
                if generation == self.generation {
                    self.offered(result).await;
                }
            }
            Internal::Ranked {
                generation,
                candidates,
                measured,
            } => {
                self.keep_ranking(&candidates, measured);
                if generation == self.generation {
                    self.ranked(candidates).await;
                }
            }
            Internal::Opened {
                generation,
                step,
                result,
            } => {
                if generation == self.generation && step == self.step {
                    self.opened(result).await;
                } else if let Ok(socket) = result {
                    socket.close();
                }
            }
            Internal::ResumeOpened {
                generation,
                step,
                result,
            } => {
                if generation == self.generation && step == self.step {
                    self.resume_opened(result).await;
                } else if let Ok(socket) = result {
                    socket.close();
                }
            }
            Internal::Frame { socket, frame } => self.frame(socket, frame).await,
            Internal::SocketClosed { socket } => self.socket_closed(socket).await,
            Internal::ConnectionState { connection, state } => {
                self.connection_state(connection, state).await
            }
            Internal::OutsideAnswered {
                sender,
                revision,
                sections,
                result,
            } => {
                self.outside_answered(sender, revision, sections, result)
                    .await
            }
            Internal::Timeout {
                generation,
                step,
                kind,
            } => {
                let current = matches!(kind, Timer::Restart { .. } | Timer::CaptureRestart { .. })
                    || step == self.step;
                if generation == self.generation && current {
                    self.timeout(kind).await;
                }
            }
            // Judged by the transfer or offer it is about, which a call since left no longer
            // has, rather than by generation and step.
            Internal::Files(event) => {
                let link = self.live_link();
                self.transfers.event(link.as_ref(), event).await;
            }
        }
    }

    fn identifying_link(&self) -> Option<u64> {
        self.attempt
            .as_ref()?
            .current
            .as_ref()?
            .link
            .as_ref()
            .map(|link| link.id)
    }

    fn resuming_link(&self) -> Option<u64> {
        self.live
            .as_ref()?
            .resuming
            .as_ref()?
            .link
            .as_ref()
            .map(|link| link.id)
    }

    async fn frame(&mut self, socket: u64, frame: ServerMessage) {
        if self.identifying_link() == Some(socket) {
            self.identifying_frame(frame).await;
        } else if self
            .live
            .as_ref()
            .is_some_and(|live| live.link.id == socket)
        {
            self.live_frame(frame).await;
        } else if self.resuming_link() == Some(socket) {
            self.resume_frame(frame).await;
        }
    }

    async fn socket_closed(&mut self, socket: u64) {
        let closed = Failure::Server("the voice server closed the connection".to_string());
        if self.identifying_link() == Some(socket) {
            self.candidate_failed(closed).await;
        } else if self
            .live
            .as_ref()
            .is_some_and(|live| live.link.id == socket)
        {
            if self.attempt.is_some() {
                self.candidate_failed(closed).await;
            } else if self
                .live
                .as_ref()
                .is_some_and(|live| live.resuming.is_none())
            {
                self.start_resume().await;
            }
        } else if self.resuming_link() == Some(socket) {
            self.resume_step_failed().await;
        }
    }

    async fn connection_state(&mut self, connection: u64, state: ConnectionState) {
        let Some(live) = &mut self.live else {
            return;
        };
        if live
            .capture
            .as_ref()
            .and_then(|capture| capture.connection.as_ref())
            .map(|peer| peer.id)
            == Some(connection)
        {
            return self.capture_connection_state(state).await;
        }
        if live.connection.as_ref().map(|peer| peer.id) != Some(connection) {
            return;
        }
        let joining = self.attempt.is_some();
        match state {
            ConnectionState::Connected => {
                live.lost = None;
                if joining {
                    self.finish_join().await;
                }
            }
            ConnectionState::Failed | ConnectionState::Disconnected => {
                if joining {
                    if state == ConnectionState::Failed {
                        self.candidate_failed(Failure::Server(
                            "media could not reach the voice server".to_string(),
                        ))
                        .await;
                    }
                    return;
                }
                // Lost mid-call: new ICE credentials are asked for every `ICE_RESTART_INTERVAL`
                // until it is back (`Timer::Restart`), at once when it failed, and after one
                // interval when it only disconnected, since a network that returns quickly
                // brings it back without one. A loss already being recovered goes on as it is.
                if live.lost.is_some() {
                    return;
                }
                let epoch = self.id();
                if let Some(live) = &mut self.live {
                    live.lost = Some(Lost {
                        since: Instant::now(),
                        epoch,
                    });
                }
                if state == ConnectionState::Failed {
                    self.restart_ice(ConnectionKind::Call).await;
                }
                self.timer(Timer::Restart { epoch }, ICE_RESTART_INTERVAL);
            }
            ConnectionState::New | ConnectionState::Connecting | ConnectionState::Closed => {}
        }
    }

    /// The capture connection's state: lost, new ICE credentials are asked for every
    /// `ICE_RESTART_INTERVAL` as for the call connection, and once lost for `ICE_RECOVERY_LIMIT`
    /// the share ends rather than the call, since the call connection carries on without it.
    async fn capture_connection_state(&mut self, state: ConnectionState) {
        let Some(capture) = self.live.as_mut().and_then(|live| live.capture.as_mut()) else {
            return;
        };
        match state {
            ConnectionState::Connected => capture.lost = None,
            ConnectionState::Failed | ConnectionState::Disconnected => {
                if capture.lost.is_some() {
                    return;
                }
                let epoch = self.id();
                if let Some(capture) = self.live.as_mut().and_then(|live| live.capture.as_mut()) {
                    capture.lost = Some(Lost {
                        since: Instant::now(),
                        epoch,
                    });
                }
                if state == ConnectionState::Failed {
                    self.restart_ice(ConnectionKind::Capture).await;
                }
                self.timer(Timer::CaptureRestart { epoch }, ICE_RESTART_INTERVAL);
            }
            ConnectionState::New | ConnectionState::Connecting | ConnectionState::Closed => {}
        }
    }

    /// `ICE_RESTART_INTERVAL` into the capture connection's loss `epoch`: lost for
    /// `ICE_RECOVERY_LIMIT` the share ends; before that another restart is asked for.
    async fn capture_restart_due(&mut self, epoch: u64) {
        let Some(lost) = self
            .live
            .as_ref()
            .and_then(|live| live.capture.as_ref())
            .and_then(|capture| capture.lost)
        else {
            return;
        };
        if lost.epoch != epoch {
            return;
        }
        if Instant::now().duration_since(lost.since) >= ICE_RECOVERY_LIMIT {
            self.end_capture(Some(Refusal {
                detail: "the share's connection to the voice server was lost".to_string(),
                retry_after_seconds: None,
            }))
            .await;
            return;
        }
        self.restart_ice(ConnectionKind::Capture).await;
        self.timer(Timer::CaptureRestart { epoch }, ICE_RESTART_INTERVAL);
    }

    /// Asks the server for new ICE credentials on `connection`, which its next offer carries.
    /// Asked of a socket that has dropped, it is lost with it; the next interval asks again on
    /// the resumed one.
    async fn restart_ice(&mut self, connection: ConnectionKind) {
        if let Some(live) = &self.live {
            let link = live.link.clone();
            link.send(ClientMessage::RestartIce { connection }).await;
        }
    }

    /// `ICE_RESTART_INTERVAL` into the loss `epoch`: once lost for `ICE_RECOVERY_LIMIT` the
    /// call is joined again rather than left silent; before that another restart is asked for.
    async fn restart_due(&mut self, epoch: u64) {
        let Some(lost) = self.live.as_ref().and_then(|live| live.lost) else {
            return;
        };
        if lost.epoch != epoch || self.attempt.is_some() {
            return;
        }
        if Instant::now().duration_since(lost.since) >= ICE_RECOVERY_LIMIT {
            self.rejoin(None).await;
            return;
        }
        self.restart_ice(ConnectionKind::Call).await;
        self.timer(Timer::Restart { epoch }, ICE_RESTART_INTERVAL);
    }

    async fn timeout(&mut self, kind: Timer) {
        match kind {
            Timer::Ready => {
                if self.attempt.is_some() {
                    self.candidate_failed(Failure::Server(
                        "the voice server did not answer in time".to_string(),
                    ))
                    .await;
                } else if self.live.as_ref().is_some_and(|l| l.resuming.is_some()) {
                    self.resume_step_failed().await;
                }
            }
            // Only while joining: the join's end moves the step on, so this never fires after.
            Timer::Connect => {
                if self.attempt.is_some() {
                    self.candidate_failed(Failure::Server(
                        "media could not reach the voice server in time".to_string(),
                    ))
                    .await;
                }
            }
            Timer::RejoinDelay | Timer::OfferSilence => {
                if let Some(plan) = self.pending_rejoin.take() {
                    self.start_attempt(plan.channel, Some(plan));
                }
            }
            Timer::ResumeRetry => self.attempt_resume(),
            Timer::Restart { epoch } => self.restart_due(epoch).await,
            Timer::CaptureRestart { epoch } => self.capture_restart_due(epoch).await,
        }
    }

    // --- In the call ------------------------------------------------------------------------

    async fn live_frame(&mut self, frame: ServerMessage) {
        match frame {
            ServerMessage::Offer {
                connection: ConnectionKind::Call,
                revision,
                sdp,
                sections,
            } => self.apply_offer(revision, sdp, sections).await,
            ServerMessage::Sections {
                connection: ConnectionKind::Call,
                sections,
            } => {
                let Some(peer) = self.live.as_ref().and_then(|live| live.connection.clone()) else {
                    return;
                };
                self.sections_applied(sections, &peer).await;
            }
            ServerMessage::Offer {
                connection: ConnectionKind::Capture,
                revision,
                sdp,
                sections,
            } => self.apply_capture_offer(revision, sdp, sections).await,
            ServerMessage::Sections {
                connection: ConnectionKind::Capture,
                sections,
            } => self.capture_sections_applied(sections),
            ServerMessage::Sending { source } => {
                if let Some(sending) = self.state.sources.iter_mut().find(|s| s.source == source) {
                    sending.live = true;
                }
            }
            ServerMessage::Sources { user, sources } => {
                if self.state.user == Some(user) {
                    self.own_sources_told(sources);
                } else if let Some(participant) = self.participant(user) {
                    participant.sources = sources;
                }
            }
            ServerMessage::Slots { assignments } => self.assign_slots(assignments).await,
            ServerMessage::ParticipantJoined {
                user,
                muted,
                deafened,
            } => {
                // A user joining again from another socket replaces their participant, whose
                // sources the server tells as gone.
                self.state.participants.retain(|p| p.user != user);
                self.state.participants.push(Participant {
                    user,
                    muted,
                    deafened,
                    held: false,
                    speaking: false,
                    sources: Vec::new(),
                });
                // Someone already silenced (muted for me before) is silenced from their first
                // word.
                self.update_silence().await;
            }
            ServerMessage::ParticipantLeft { user } => {
                self.state.participants.retain(|p| p.user != user);
                self.update_silence().await;
            }
            ServerMessage::ParticipantState {
                user,
                muted,
                deafened,
                held,
            } => {
                if self.state.user == Some(user) {
                    // The server's word on this client's own state, a moderator's mute
                    // included. One answering an earlier request never shows the user less
                    // silenced than they have since asked to be.
                    self.state.muted = muted || self.asked.muted;
                    self.state.deafened = deafened || self.asked.deafened;
                    self.state.held = held || self.asked.held;
                    self.hold_microphone().await;
                } else if let Some(participant) = self.participant(user) {
                    participant.muted = muted;
                    participant.deafened = deafened;
                    participant.held = held;
                }
            }
            ServerMessage::Speaking { user, speaking } => {
                if let Some(participant) = self.participant(user) {
                    participant.speaking = speaking;
                }
            }
            ServerMessage::Kicked { reason } => self.kicked(reason).await,
            ServerMessage::GrantsChanged { grants } => self.grants_changed(grants).await,
            ServerMessage::Error {
                detail,
                fatal: true,
                ..
            } => {
                self.generation += 1;
                let channel = self.state.channel;
                self.teardown(false).await;
                self.reset_to_idle();
                self.state.channel = channel;
                self.state.status = CallStatus::Failed;
                self.state.error_kind = Some(ErrorKind::Server);
                self.state.error = Some(detail);
            }
            ServerMessage::Error {
                detail,
                fatal: false,
                retry_after_seconds,
                refused,
                source,
            } => {
                self.refused(refused.as_deref(), source, detail, retry_after_seconds)
                    .await
            }
            frame @ (ServerMessage::FileOffered { .. }
            | ServerMessage::FileWithdrawn { .. }
            | ServerMessage::TransferStarting { .. }
            | ServerMessage::TransferSignal { .. }
            | ServerMessage::TransferEnded { .. }
            | ServerMessage::TransferLinkChanged { .. }) => {
                let Some(link) = self.live_link() else {
                    return;
                };
                self.transfers.frame(&link, frame).await;
            }
            // A `ready` on an open socket answers nothing.
            ServerMessage::Ready { .. } => {}
        }
    }

    fn participant(&mut self, user: Uuid) -> Option<&mut Participant> {
        self.state.participants.iter_mut().find(|p| p.user == user)
    }

    /// A request the server would not honour, named by the type of the frame that asked it.
    async fn refused(
        &mut self,
        request: Option<&str>,
        source: Option<MediaSource>,
        detail: String,
        retry_after: Option<u64>,
    ) {
        let refusal = Refusal {
            detail,
            retry_after_seconds: retry_after,
        };
        match request {
            // Only lifting a mute, deafen, or hold is ever refused: the user stays as they are
            // shown.
            Some("setState") => {
                self.asked = Asked {
                    muted: self.state.muted,
                    deafened: self.state.deafened,
                    held: self.state.held,
                };
                self.state.state_refused = Some(refusal);
            }
            // The source named, which the server would not take or, its capture connection
            // failed, has stopped; or, with none named, every source waiting (`refused_sources`).
            // Each stops as the user would stop it (`unsent`), so one the server took after all
            // stops there too, and the capture connection goes with the last external source.
            Some("send") => {
                let stopped = refused_sources(&self.state.sources, source);
                self.unsent(stopped, refusal).await;
            }
            // An offer or acceptance the server would not take, which the page shows as the
            // file's failure.
            Some(request @ ("offerFile" | "acceptFile")) => {
                self.transfers.refused(request, &refusal.detail);
            }
            _ => {}
        }
    }

    async fn kicked(&mut self, reason: KickReason) {
        match reason {
            // The server is going down, or the call goes on elsewhere: the join offer names
            // the server to go to. A connection that failed at the server (an offer unanswered,
            // media that never came) is rejoined the same way.
            KickReason::ServerStopping | KickReason::ConnectionFailed => self.rejoin(None).await,
            KickReason::Kicked => self.end(Some(EndedReason::Kicked)).await,
            KickReason::AccessLost => self.end(Some(EndedReason::AccessLost)).await,
            // Another of the user's own clients took the call over, or the sign-in it joined
            // with ended, which signs this client out too: neither needs a notice.
            KickReason::Replaced | KickReason::SignedOut => self.end(None).await,
        }
    }

    /// What the client may now do in the call, once the permissions behind it change: what it
    /// may no longer send stops (the server has already stopped it), and a microphone it may now
    /// send starts.
    async fn grants_changed(&mut self, grants: Grants) {
        self.state.grants = grants;
        if !grants.share_screen {
            self.stop_source(MediaSource::Screen).await;
            self.stop_source(MediaSource::ScreenAudio).await;
        }
        if !grants.camera {
            self.stop_source(MediaSource::Camera).await;
        }
        let sending_microphone = self
            .state
            .sources
            .iter()
            .any(|s| s.source == MediaSource::Microphone);
        if !grants.speak {
            if sending_microphone {
                self.stop_source(MediaSource::Microphone).await;
            }
            self.microphone = None;
            self.state.microphone = None;
        } else if !sending_microphone && self.state.status == CallStatus::Connected {
            if let Some(microphone) = self.microphone.clone() {
                self.request_source(MediaSource::Microphone, microphone, false)
                    .await;
                self.send_state().await;
            } else {
                self.observer.microphone_wanted();
            }
        }
    }

    /// Answers the server's offer, as the web client's `VoiceCall` does: each section the client
    /// sends is set `sendonly` with its track before the answer is made, so the answer carries
    /// them; the answer is applied; the encodings of a screen or camera sent are bounded, which
    /// the applied answer makes the sender's; the answer is sent; and only then are the sections
    /// taken as the connection's, so what the state shows is what media flows on. Offers arrive
    /// one at a time, since the server waits for each answer before its next.
    async fn apply_offer(&mut self, revision: u64, sdp: String, sections: Vec<Section>) {
        let Some(live) = &self.live else {
            return;
        };
        if let Some((answered, answer)) = &live.answered
            && *answered == revision
        {
            let (link, answer) = (live.link.clone(), answer.clone());
            link.send(ClientMessage::Answer {
                connection: ConnectionKind::Call,
                revision,
                sdp: answer,
            })
            .await;
            return;
        }
        let Some(peer) = live.connection.clone() else {
            return;
        };
        let outgoing: HashMap<MediaSource, Option<TrackId>> = self
            .state
            .sources
            .iter()
            .filter(|s| !s.external)
            .map(|s| (s.source, Some(s.track.clone())))
            .chain([(MediaSource::Microphone, self.outgoing_microphone())])
            .collect();
        let result: Result<String, PeerConnectionError> = async {
            let mut encodings = Vec::new();
            peer.pc
                .set_remote_description(SessionDescription {
                    kind: DescriptionKind::Offer,
                    sdp,
                })
                .await?;
            for section in &sections {
                let Some(transceiver) = peer.pc.transceiver_by_mid(&section.mid) else {
                    return Err(PeerConnectionError(format!(
                        "the offer's section {} has no transceiver",
                        section.mid
                    )));
                };
                if let SectionContent::Sending { source } = &section.content {
                    // The server receives on a section it offers for what this client sends.
                    peer.pc
                        .set_direction(transceiver, Direction::SendOnly)
                        .await?;
                    let track = outgoing.get(source).cloned().flatten();
                    peer.pc.replace_track(transceiver, track).await?;
                    if let Some(encoding) = encoding_of(*source) {
                        encodings.push((transceiver, encoding));
                    }
                }
            }
            let answer = answer_to(&peer, &sections).await?;
            peer.pc
                .set_local_description(SessionDescription {
                    kind: DescriptionKind::Answer,
                    sdp: answer.clone(),
                })
                .await?;
            for (transceiver, encoding) in encodings {
                encode(&peer, transceiver, encoding).await?;
            }
            Ok(answer)
        }
        .await;
        match result {
            Ok(answer) => {
                let Some(live) = &mut self.live else {
                    return;
                };
                live.answered = Some((revision, answer.clone()));
                live.microphone_attached =
                    outgoing.get(&MediaSource::Microphone).cloned().flatten();
                let link = live.link.clone();
                link.send(ClientMessage::Answer {
                    connection: ConnectionKind::Call,
                    revision,
                    sdp: answer,
                })
                .await;
                self.sections_applied(sections, &peer).await;
            }
            Err(e) => {
                let detail = format!("the offer could not be applied: {e}");
                if self.attempt.is_some() {
                    self.fail_attempt(Failure::Device(detail)).await;
                } else {
                    self.rejoin(None).await;
                }
            }
        }
    }

    /// Takes `sections` as what the connection carries, from this offer alone: a mid keeps no
    /// meaning from one offer to the next, since the server reuses a section for other content (a
    /// slot moved to another mid, a video section given to another person), so every section's
    /// content and the track of each received one are read anew here, after the answer, which is
    /// when the platform's receiver carries what the section now says. A source whose section the
    /// server took away (its grant gone) is forgotten. Each received track arrives at the platform
    /// in its stream (`{user}-camera` for a camera and the slot of its owner's voice while it is
    /// watched, `slot-N` for any other slot, `{user}-share` for a screen and its sound), which the
    /// peer connection tells it of itself; nothing of that passes here.
    async fn sections_applied(&mut self, sections: Vec<Section>, peer: &Peer) {
        let Some(live) = &mut self.live else {
            return;
        };
        let had: Vec<MediaSource> = live
            .sections
            .iter()
            .filter_map(|s| match s.content {
                SectionContent::Sending { source } => Some(source),
                _ => None,
            })
            .collect();
        live.transceivers = sections
            .iter()
            .filter_map(|s| Some((s.mid.clone(), peer.pc.transceiver_by_mid(&s.mid)?)))
            .collect();
        live.sections = sections.clone();
        let mut videos = Vec::new();
        let mut share_audio = Vec::new();
        let mut volumes = Vec::new();
        for section in &sections {
            let Some(&transceiver) = live.transceivers.get(&section.mid) else {
                continue;
            };
            match &section.content {
                SectionContent::Sending { .. } => {}
                SectionContent::AudioSlot { slot } => {
                    let at = usize::from(*slot);
                    while self.state.slots.len() <= at {
                        let slot = self.state.slots.len() as u8;
                        self.state.slots.push(AudioSlot {
                            slot,
                            user: None,
                            track: None,
                        });
                    }
                    self.state.slots[at].track = peer.pc.receiver_track(transceiver);
                    if let Some(user) = self.state.slots[at].user {
                        volumes.push((section.mid.clone(), user, MediaSource::Microphone));
                    }
                }
                SectionContent::Video { user, source } => {
                    if let Some(track) = peer.pc.receiver_track(transceiver) {
                        videos.push(RemoteVideo {
                            user: *user,
                            source: *source,
                            track,
                            unplayable: section.unplayable,
                        });
                    }
                }
                SectionContent::ShareAudio { user } => {
                    if let Some(track) = peer.pc.receiver_track(transceiver) {
                        share_audio.push(ShareAudio { user: *user, track });
                    }
                    volumes.push((section.mid.clone(), *user, MediaSource::ScreenAudio));
                }
            }
        }
        self.state.videos = videos;
        self.state.share_audio = share_audio;
        for source in had {
            let still = sections
                .iter()
                .any(|s| s.content == SectionContent::Sending { source });
            if !still {
                self.state.sources.retain(|s| s.source != source);
            }
        }
        for (mid, user, source) in volumes {
            self.apply_volume(&mid, user, source).await;
        }
    }

    /// Answers an offer of the capture connection, which carries the external sources alone: the
    /// connection is made for the first offer, from the platform's factory for `Capture`, whose
    /// audio capture is the share's; each section is set `sendonly` with its source's track and
    /// bounded as on the call connection; and the answer goes back named for the connection. A
    /// connection that cannot be made, or an offer that cannot be applied, ends the share and
    /// says so as the share's refusal; the call goes on.
    async fn apply_capture_offer(&mut self, revision: u64, sdp: String, sections: Vec<Section>) {
        let Some(live) = &self.live else {
            return;
        };
        let Some(capture) = &live.capture else {
            return;
        };
        if let Some((answered, answer)) = &capture.answered
            && *answered == revision
        {
            let (link, answer) = (live.link.clone(), answer.clone());
            link.send(ClientMessage::Answer {
                connection: ConnectionKind::Capture,
                revision,
                sdp: answer,
            })
            .await;
            return;
        }
        if let Some((sender, outside)) = &capture.outside {
            self.ask_outside(*sender, outside.clone(), revision, sdp, sections);
            return;
        }
        let peer = match capture.connection.clone() {
            Some(peer) => peer,
            None => {
                let id = self.id();
                let observer = Arc::new(Forwarder {
                    connection: id,
                    internal: self.internal.clone(),
                });
                match self
                    .platform
                    .peer_connections
                    .create(
                        PeerConnectionKind::Capture,
                        Configuration::default(),
                        observer,
                    )
                    .await
                {
                    Ok(pc) => {
                        let peer = Peer { id, pc };
                        if let Some(capture) =
                            self.live.as_mut().and_then(|live| live.capture.as_mut())
                        {
                            capture.connection = Some(peer.clone());
                        } else {
                            peer.pc.close();
                            return;
                        }
                        peer
                    }
                    Err(e) => {
                        return self
                            .end_capture(Some(Refusal {
                                detail: format!(
                                    "the share's peer connection could not be made: {e}"
                                ),
                                retry_after_seconds: None,
                            }))
                            .await;
                    }
                }
            }
        };
        let outgoing: HashMap<MediaSource, TrackId> = self
            .state
            .sources
            .iter()
            .filter(|s| s.external)
            .map(|s| (s.source, s.track.clone()))
            .collect();
        let result: Result<String, PeerConnectionError> = async {
            let mut encodings = Vec::new();
            peer.pc
                .set_remote_description(SessionDescription {
                    kind: DescriptionKind::Offer,
                    sdp,
                })
                .await?;
            for section in &sections {
                let Some(transceiver) = peer.pc.transceiver_by_mid(&section.mid) else {
                    return Err(PeerConnectionError(format!(
                        "the offer's section {} has no transceiver",
                        section.mid
                    )));
                };
                if let SectionContent::Sending { source } = &section.content {
                    peer.pc
                        .set_direction(transceiver, Direction::SendOnly)
                        .await?;
                    peer.pc
                        .replace_track(transceiver, outgoing.get(source).cloned())
                        .await?;
                    if let Some(encoding) = encoding_of(*source) {
                        encodings.push((transceiver, encoding));
                    }
                }
            }
            let answer = answer_to(&peer, &sections).await?;
            peer.pc
                .set_local_description(SessionDescription {
                    kind: DescriptionKind::Answer,
                    sdp: answer.clone(),
                })
                .await?;
            for (transceiver, encoding) in encodings {
                encode(&peer, transceiver, encoding).await?;
            }
            Ok(answer)
        }
        .await;
        match result {
            Ok(answer) => {
                let Some(live) = &mut self.live else {
                    return;
                };
                let Some(capture) = &mut live.capture else {
                    return;
                };
                capture.answered = Some((revision, answer.clone()));
                let link = live.link.clone();
                link.send(ClientMessage::Answer {
                    connection: ConnectionKind::Capture,
                    revision,
                    sdp: answer,
                })
                .await;
                self.capture_sections_applied(sections);
            }
            Err(e) => {
                self.end_capture(Some(Refusal {
                    detail: format!("the share's offer could not be applied: {e}"),
                    retry_after_seconds: None,
                }))
                .await;
            }
        }
    }

    /// Hands an offer of the capture connection to the sender outside holding it, whose answer,
    /// or failure, comes back as `Internal::OutsideAnswered`. The sender may take as long as
    /// starting its capture takes, so the call goes on meanwhile; one that never answers is
    /// given up after `OUTSIDE_ANSWER_TIMEOUT`.
    fn ask_outside(
        &self,
        sender: u64,
        outside: Outside,
        revision: u64,
        sdp: String,
        sections: Vec<Section>,
    ) {
        let internal = self.internal.clone();
        spawn(async move {
            let offer = CaptureOffer {
                revision,
                sdp,
                sections: sections.clone(),
            };
            let result = timeout(OUTSIDE_ANSWER_TIMEOUT, outside.0.answer(offer))
                .await
                .unwrap_or_else(|_| Err("the capture did not answer in time".to_string()));
            let _ = internal.send(Internal::OutsideAnswered {
                sender,
                revision,
                sections,
                result,
            });
        });
    }

    /// The sender outside answered an offer of the capture connection: the answer goes to the
    /// server as the connection's, or, where it could not answer, the share ends whole, as the
    /// web client's `#applyCaptureOffer` ends it. Nothing is refused: what the sender said is
    /// its own to show. An answer from a sender since let go is dropped.
    async fn outside_answered(
        &mut self,
        sender: u64,
        revision: u64,
        sections: Vec<Section>,
        result: Result<String, String>,
    ) {
        let Some(live) = &mut self.live else {
            return;
        };
        let Some(capture) = &mut live.capture else {
            return;
        };
        if capture.outside.as_ref().map(|(id, _)| *id) != Some(sender) {
            return;
        }
        match result {
            Ok(answer) => {
                capture.answered = Some((revision, answer.clone()));
                let link = live.link.clone();
                link.send(ClientMessage::Answer {
                    connection: ConnectionKind::Capture,
                    revision,
                    sdp: answer,
                })
                .await;
                self.capture_sections_applied(sections);
            }
            Err(_) => self.stop_share().await,
        }
    }

    /// Takes `sections` as what the capture connection carries, read whole from this offer as
    /// `sections_applied` reads the call connection's. An external source whose section is gone
    /// is forgotten, and the connection let go once none is left.
    fn capture_sections_applied(&mut self, sections: Vec<Section>) {
        let Some(live) = &mut self.live else {
            return;
        };
        let Some(capture) = &mut live.capture else {
            return;
        };
        if capture.connection.is_none() && capture.outside.is_none() {
            return;
        }
        let had: Vec<MediaSource> = capture
            .sections
            .iter()
            .filter_map(|s| match s.content {
                SectionContent::Sending { source } => Some(source),
                _ => None,
            })
            .collect();
        capture.transceivers = match &capture.connection {
            Some(peer) => sections
                .iter()
                .filter_map(|s| Some((s.mid.clone(), peer.pc.transceiver_by_mid(&s.mid)?)))
                .collect(),
            None => HashMap::new(),
        };
        capture.sections = sections.clone();
        for source in had {
            let still = sections
                .iter()
                .any(|s| s.content == SectionContent::Sending { source });
            if !still {
                self.state
                    .sources
                    .retain(|s| !(s.external && s.source == source));
            }
        }
        self.release_capture_if_idle();
    }

    /// The server's word on what this client sends, which it tells everyone, this client
    /// included: a source that was live and is no longer named was stopped at the server (its
    /// capture connection failed there), and is forgotten here, the connection with it when none
    /// of its sources is left. A source not yet live is not named either way, and is left to its
    /// offer.
    fn own_sources_told(&mut self, sources: Vec<SourceInfo>) {
        self.state
            .sources
            .retain(|s| !s.live || sources.iter().any(|told| told.source == s.source));
        self.release_capture_if_idle();
    }

    /// Whom each slot carries from now on. A slot the offers have not yet given a section is
    /// told of first, so its entry exists, with no track, until the offer adds its section.
    async fn assign_slots(&mut self, assignments: Vec<SlotAssignment>) {
        for assignment in &assignments {
            let at = usize::from(assignment.slot);
            while self.state.slots.len() <= at {
                let slot = self.state.slots.len() as u8;
                self.state.slots.push(AudioSlot {
                    slot,
                    user: None,
                    track: None,
                });
            }
            self.state.slots[at].user = assignment.user;
        }
        for assignment in assignments {
            if let (Some(user), Some(mid)) = (assignment.user, self.slot_mid(assignment.slot)) {
                self.apply_volume(&mid, user, MediaSource::Microphone).await;
            }
        }
    }

    // --- Resuming ---------------------------------------------------------------------------

    /// The socket dropped without `leave`: the participant stays in the call for `RESUME_GRACE`,
    /// media flowing, and is taken back with `resume` on a new socket to the same server. The
    /// call stays `Connected` meanwhile, as the web client's does, so nothing is said of a drop
    /// the resume repairs; it is `Rejoining`, and said lost, only once the grace has run out or
    /// the server refused the resume.
    async fn start_resume(&mut self) {
        let Some(live) = &mut self.live else {
            return;
        };
        live.resuming = Some(Resuming {
            deadline: Instant::now() + RESUME_GRACE,
            link: None,
            state_asked: false,
            watch_asked: false,
        });
        self.attempt_resume();
    }

    fn attempt_resume(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        let Ok(url) = signalling_url(&live.server.url, self.loopback_plain_text) else {
            return;
        };
        self.step += 1;
        self.open(url, self.step, true);
        self.timer(Timer::Ready, READY_TIMEOUT);
    }

    async fn resume_opened(&mut self, result: Result<Arc<dyn Socket>, TransportError>) {
        let socket = match result {
            Ok(socket) => socket,
            Err(_) => return self.resume_step_failed().await,
        };
        let Some(secret) = self
            .live
            .as_ref()
            .filter(|live| live.resuming.is_some())
            .map(|live| live.secret.clone())
        else {
            socket.close();
            return;
        };
        let link = self.link(socket);
        link.send(ClientMessage::Resume { secret }).await;
        if let Some(resuming) = self.live.as_mut().and_then(|live| live.resuming.as_mut()) {
            resuming.link = Some(link);
        }
    }

    async fn resume_frame(&mut self, frame: ServerMessage) {
        match frame {
            ServerMessage::Ready {
                session,
                user,
                participants,
                audio_slots,
                max_watched_video,
                resume,
                offers,
                links,
                transfers,
            } => {
                let Some(live) = &mut self.live else {
                    return;
                };
                let Some(resuming) = live.resuming.take() else {
                    return;
                };
                let Some(link) = resuming.link else {
                    return;
                };
                self.step += 1;
                let old = std::mem::replace(&mut live.link, link);
                old.close();
                live.secret = resume;
                self.state.session = Some(session);
                self.state.user = Some(user);
                self.state.participants = participants.into_iter().map(participant).collect();
                self.state.audio_slots = audio_slots;
                self.state.max_watched_video = max_watched_video;
                self.transfers.reset(user, offers, links, transfers);
                self.update_silence().await;
                // What was asked of the dropped socket is asked again; the rest the server kept.
                if resuming.state_asked {
                    self.send_state().await;
                }
                if resuming.watch_asked {
                    let video = self.state.watching.clone();
                    self.set_watched(video).await;
                }
            }
            // The server would not take the participant back: the grace ran out, or the secret
            // was used. It is alive, so the channel is joined again at once.
            ServerMessage::Error { fatal: true, .. } => {
                if let Some(live) = &mut self.live
                    && let Some(resuming) = live.resuming.take()
                    && let Some(link) = resuming.link
                {
                    link.close();
                }
                self.rejoin(None).await;
            }
            _ => {}
        }
    }

    /// A resume did not reach the server. It is tried again after a random pause while the next
    /// try can still finish within the grace; past that the channel is joined again, naming the
    /// server as one the call could not reach.
    async fn resume_step_failed(&mut self) {
        let Some(live) = &mut self.live else {
            return;
        };
        let Some(resuming) = &mut live.resuming else {
            return;
        };
        if let Some(link) = resuming.link.take() {
            link.close();
        }
        let deadline = resuming.deadline;
        let server = live.server.id;
        self.step += 1;
        let pause = self.pause(RESUME_DELAY_MAX);
        if Instant::now() + pause + READY_TIMEOUT <= deadline {
            self.timer(Timer::ResumeRetry, pause);
        } else {
            self.rejoin(Some(server)).await;
        }
    }
}

/// How a sent video is bounded: a shared screen as one layer allowed up to 25 Mbps at 60 frames
/// a second, a ceiling the connection's bandwidth estimate brings down, and a camera up to 4 Mbps
/// at 30, which a 1080p camera fills well. Sound is left to the encoder.
fn encoding_of(source: MediaSource) -> Option<(u32, f64)> {
    match source {
        MediaSource::Screen => Some((25_000_000, 60.0)),
        MediaSource::Camera => Some((4_000_000, 30.0)),
        MediaSource::Microphone | MediaSource::ScreenAudio => None,
    }
}

/// Bounds what the sender's encoder may spend, as `encoding` says, when it is not so already.
/// A sender with no encoding yet is left alone: the applied answer gives it one.
async fn encode(
    peer: &Peer,
    transceiver: TransceiverId,
    (max_bitrate, max_framerate): (u32, f64),
) -> Result<(), PeerConnectionError> {
    let mut parameters = peer.pc.sender_parameters(transceiver).await?;
    let Some(first) = parameters.encodings.first_mut() else {
        return Ok(());
    };
    if first.max_bitrate == Some(max_bitrate) && first.max_framerate == Some(max_framerate) {
        return Ok(());
    }
    first.max_bitrate = Some(max_bitrate);
    first.max_framerate = Some(max_framerate);
    peer.pc.set_sender_parameters(transceiver, parameters).await
}

fn participant(info: ParticipantInfo) -> Participant {
    Participant {
        user: info.user,
        muted: info.muted,
        deafened: info.deafened,
        held: info.held,
        speaking: info.speaking,
        sources: info.sources,
    }
}

/// The ids of `candidates`, sorted, which name the set in whichever order it was offered.
fn set_of(candidates: &[Candidate]) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = candidates.iter().map(|candidate| candidate.id).collect();
    ids.sort_unstable();
    ids
}

/// Whether refusing `source` stops the share whole, as `voice.ts`'s `#sendRefused` decides: its
/// picture does, and so does its sound where it is an external source, whose capture connection
/// failing refuses it; a share's sound sent on the call's own connection stops alone.
fn stops_share(asked: &[LocalSource], source: MediaSource) -> bool {
    match source {
        MediaSource::Screen => true,
        MediaSource::ScreenAudio => asked.iter().any(|s| s.source == source && s.external),
        MediaSource::Microphone | MediaSource::Camera => false,
    }
}

/// The sources of `asked` a refused `send` stops, in the order asked: the one it names, waiting
/// or live, if it is asked for; with none named (a voice server that predates naming it), every
/// source still waiting, since which was refused cannot be told. `spec/send_refusal_vectors.json`
/// holds this to the web client's `refusedSources`.
pub fn refused_sources(asked: &[LocalSource], named: Option<MediaSource>) -> Vec<MediaSource> {
    asked
        .iter()
        .filter(|sent| match named {
            Some(named) => sent.source == named,
            None => !sent.live,
        })
        .map(|sent| sent.source)
        .collect()
}
