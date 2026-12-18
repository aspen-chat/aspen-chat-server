//! The signalling protocol between a client and a voice server, as JSON frames over a
//! WebSocket at the voice server's `/ws`. `voice_signal_schema.json`, written by the voice
//! server with `--gen-signal-schema`, describes every frame for the client's code generator.
//!
//! The flow: the client sends `identify` with its join token and receives `ready`: who is in
//! the call, what each sends, the most audio slots it receives, and a secret to resume with.
//! The server is the only side that offers. It then offers the client's peer connection
//! (`offer`), and the client answers (`answer`). Whatever the client wants changed is a request
//! (`send` a source, `watch` video, `restartIce`), which the server makes and offers. A
//! connection never has two offers outstanding, so neither side handles a collision.
//!
//! Every offer names what each of its media sections carries (`sections`): a source the client
//! sends, an audio slot, or another participant's video or a share's sound. A client receives an
//! audio slot for each other microphone up to a fixed number, which the server fills with whoever
//! is loudest and says whom each carries (`slots`) as it changes; and a section for each video it
//! watches. The desktop
//! shell's game capture helper holds a peer connection of its own (`ConnectionKind::Capture`),
//! negotiated the same way through the client.
//!
//! A client whose socket closes without `leave` stays in the call for `RESUME_GRACE`, its media
//! flowing, and takes its place back with `resume` and the secret `ready` gave.
//!
//! Files are offered to the call and sent between two participants over a WebRTC data channel
//! of their own, never through the server's media threads. An offer (`offerFile`) stands for the
//! time its sender chose; each participant who accepts it (`acceptFile`) starts one transfer, in
//! the mode they chose among those the sender and this server allow. The server answers both people with
//! `transferStarting`, carrying the ICE servers for that transfer (its STUN, and its TURN relay
//! with credentials for this transfer alone), passes the peer connection's offer, answer, and
//! candidates between them (`transferSignal`), and ends the transfer when either side ends it
//! (`endTransfer`) or leaves. A transfer outlives its offer; the offer only bounds when it may
//! be accepted.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// How long a participant whose socket closed without `leave` stays in the call, media
/// flowing, waiting to be resumed.
pub const RESUME_GRACE_SECONDS: u64 = 20;

/// What a participant sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MediaSource {
    /// The participant's voice.
    Microphone,
    /// A shared screen, window, or game, as video.
    Screen,
    /// The audio that goes with a shared screen or game.
    ScreenAudio,
    /// The participant's camera, as video.
    Camera,
}

impl MediaSource {
    /// The kind of media this source is sent as, which decides the kind of the section offered
    /// for it: what a participant may send, and what a mute pauses, is decided by source, so a
    /// source must mean what it says.
    pub fn kind(self) -> MediaKind {
        match self {
            MediaSource::Microphone | MediaSource::ScreenAudio => MediaKind::Audio,
            MediaSource::Screen | MediaSource::Camera => MediaKind::Video,
        }
    }
}

/// The kind of media, as WebRTC names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Audio,
    Video,
}

/// A video codec, as a section's `unplayable` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    Vp8,
    Vp9,
    H264,
    H265,
    Av1,
    /// One this build does not know: a newer voice server's, read by an older client.
    #[serde(other)]
    Other,
}

/// Which of a participant's peer connections a frame is about: the one every participant holds,
/// or the one the desktop shell's game capture helper holds for what it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionKind {
    Call,
    Capture,
}

/// What one media section of a peer connection carries, so a client can place each track it
/// receives and attach each it sends. Told with the offer that adds the section, never after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "carries",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SectionContent {
    /// The client sends this source on it.
    Sending {
        /// The source the client sends.
        source: MediaSource,
    },
    /// One of the call's audio slots, which carries whichever microphone `slots` names.
    AudioSlot {
        /// The slot's number, which `slots` frames name it by, from 0.
        slot: u8,
    },
    /// Another participant's video (`screen` or `camera`), or the client's own when it watches a
    /// share it sends from outside the browser.
    Video {
        /// The user id of the participant whose video it is.
        user: Uuid,
        /// Which of their videos it is: `screen` or `camera`.
        source: MediaSource,
    },
    /// The sound of a shared screen the client watches.
    ShareAudio {
        /// The user id of the participant sharing the screen.
        user: Uuid,
    },
}

/// One media section of an offer.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// The section's `a=mid` in the SDP.
    pub mid: String,
    /// Whether the section carries audio or video.
    pub kind: MediaKind,
    #[serde(flatten)]
    pub content: SectionContent,
    /// Set on a video section whose video arrives in a codec the client's answers did not
    /// accept: the server sends none of it on, and the client says what is missing in its place.
    /// `null` while the video is sent on, before any has arrived, and on every other section.
    /// Absent from a voice server that predates it, which sends the video on regardless, where
    /// the client's WebRTC drops it unseen.
    #[serde(default)]
    pub unplayable: Option<VideoCodec>,
}

/// Which microphone one audio slot carries from now on; `None` leaves it silent.
#[crate::sent]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlotAssignment {
    /// The slot's number, as its section's `audioSlot` names it.
    pub slot: u8,
    /// The user id of the participant whose microphone it carries; `null` leaves it silent.
    pub user: Option<Uuid>,
}

/// One source a participant sends, as told to the others: only once its media has arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    /// What they send.
    pub source: MediaSource,
    /// Paused at the server: a muted microphone, or anything of a participant on hold.
    pub paused: bool,
}

/// What a participant may do in a call besides listen and watch: their channel permissions
/// Speak, Share screen, Use camera, and Transfer files. A join token carries them as they stood
/// when it was issued (`token::JoinClaims`), and the API server sends them again whenever they
/// change, which the client hears as `GrantsChanged`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Grants {
    /// Speak: they may send their microphone.
    pub speak: bool,
    /// Share screen: they may send a screen, window, or game, and its sound.
    pub share_screen: bool,
    /// Use camera: they may send their camera.
    pub camera: bool,
    /// Transfer files: they may offer files to the call.
    pub transfer_files: bool,
}

impl Grants {
    /// Whether they may send media from `source`.
    pub fn may_send(&self, source: MediaSource) -> bool {
        match source {
            MediaSource::Microphone => self.speak,
            MediaSource::Screen | MediaSource::ScreenAudio => self.share_screen,
            MediaSource::Camera => self.camera,
        }
    }
}

/// A video a client shows, and wants a section for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WatchedVideo {
    /// The user id of the participant whose video it is.
    pub user: Uuid,
    /// Which of their videos: `screen` or `camera`.
    pub source: MediaSource,
}

/// Someone in the call, as told to a newcomer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParticipantInfo {
    /// Their user id.
    pub user: Uuid,
    /// Whether their microphone is paused, by their choice or a moderator's mute.
    pub muted: bool,
    /// Whether they receive no audio.
    pub deafened: bool,
    /// On hold (`setState`'s `held`): nothing of theirs is sent, nor anything to them.
    #[serde(default)]
    pub held: bool,
    /// Whether they are speaking now.
    pub speaking: bool,
    /// What they send, each source once its media has arrived at the server.
    pub sources: Vec<SourceInfo>,
}

/// How a transfer travels, as the person receiving it chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TransferMode {
    /// Straight between the two devices when a hole-punched connection can be made, which lets
    /// each learn the other's address; through the relay otherwise, when this server relays.
    DirectPreferred,
    /// Through this server's relay alone, so neither side learns the other's address.
    RelayOnly,
}

/// Which end of a transfer a participant is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TransferRole {
    Sender,
    Receiver,
}

/// Why a transfer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TransferEnd {
    /// Every byte arrived.
    Completed,
    /// One side cancelled it.
    Cancelled,
    /// The connection could not be made or broke.
    Failed,
    /// The other side left the call. Only the server says this.
    Left,
    /// The sender may no longer offer files in the call (Transfer files). Only the server says
    /// this, to both sides.
    NotPermitted,
}

/// Why an offer stopped standing. Transfers it started go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OfferEnd {
    /// Its sender withdrew it.
    Withdrawn,
    /// The time its sender gave it ran out.
    Expired,
    /// Its sender left the call.
    Left,
    /// Its sender may no longer offer files in the call.
    NotPermitted,
}

/// A file offered to the others in the call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileOffer {
    /// The offer's id, as its sender chose it in `offerFile`.
    pub id: Uuid,
    /// The user id of the participant offering it.
    pub from: Uuid,
    /// The file's name, trimmed: 1 to 255 printable characters.
    pub name: String,
    /// In bytes, as the sender stated it.
    pub size: u64,
    /// Whether the sender lets people who accept connect to them directly.
    pub allow_direct: bool,
    /// How much longer the offer may be accepted, counted from when this frame was sent, so
    /// that clocks need not agree.
    pub expires_in_ms: u64,
}

/// A transfer under way in the call, as everyone in it is told: who sends to whom, and nothing
/// of what or how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferLink {
    /// The user id of the participant sending.
    pub sender: Uuid,
    /// The user id of the participant receiving.
    pub receiver: Uuid,
}

/// Whether this server relays transfers, and how fast. A server that says nothing of it relays
/// nothing.
#[crate::sent]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferPolicy {
    /// Every relayed transfer on this server together is held to this many megabits a second;
    /// `null` when this server does not relay transfers, which leaves direct transfers alone.
    pub relay_mbps: Option<u32>,
}

/// One ICE server for a transfer's peer connection, as `RTCIceServer` takes it.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IceServer {
    /// The server's `stun:` or `turn:` URLs.
    pub urls: Vec<String>,
    /// The TURN relay's username for this transfer alone; `null` for a STUN server.
    pub username: Option<String>,
    /// The TURN relay's password for this transfer alone; `null` for a STUN server.
    pub credential: Option<String>,
}

/// Frames a client sends.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    JsonSchema,
    strum::IntoStaticStr,
    strum::VariantNames,
)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[strum(serialize_all = "camelCase")]
pub enum ClientMessage {
    /// Must be the first frame, or `resume`: the join token from the API server.
    Identify {
        /// The join token the API server's join offer gave.
        token: String,
    },
    /// In place of `identify`, within `RESUME_GRACE_SECONDS` of the socket closing: takes back
    /// the participant the secret was given to (`ready`'s `resume`). The server answers with
    /// `ready`, a new secret in it, and each connection's outstanding offer again, or its
    /// sections (`sections`) where none is outstanding.
    Resume {
        /// The secret the last `ready` gave.
        secret: String,
    },
    /// The answer to the offer of `revision` on `connection`.
    Answer {
        /// The connection the offer was for.
        connection: ConnectionKind,
        /// The `revision` of the offer answered.
        revision: u64,
        /// The answer's SDP.
        sdp: String,
    },
    /// Asks to send `source`: the server offers a section for it, which the client answers with
    /// its track. `external` sends it from the game capture helper's connection.
    Send {
        /// The source to send.
        source: MediaSource,
        /// Whether it is sent on the capture connection rather than the call's; false when
        /// absent.
        #[serde(default)]
        external: bool,
    },
    /// Stops sending `source`; the others are told by `sources` when it was live.
    StopSending {
        /// The source to stop sending.
        source: MediaSource,
    },
    /// The video the client shows, replacing what it watched before: the server offers a
    /// section for each (and for a screen's sound), and takes away those no longer named.
    /// The client's own share is named for its preview.
    Watch {
        /// Every video the client shows, at most `ready`'s `maxWatchedVideo` of them taken.
        video: Vec<WatchedVideo>,
    },
    /// Whose voice, and whose share's sound, the client has silenced (blocked, or set to
    /// nothing), replacing what it said before: the server puts no one in `voices` in the
    /// client's audio slots and offers no share sound of anyone in `shares`, so nothing of theirs
    /// reaches it, not even for a moment as a slot changes hands. Each list is cut to the call's
    /// most participants.
    Silence {
        /// The user ids of the participants whose voice is silenced; none when absent.
        #[serde(default)]
        voices: Vec<Uuid>,
        /// The user ids of the participants whose share's sound is silenced; none when absent.
        #[serde(default)]
        shares: Vec<Uuid>,
    },
    /// Stops or resumes one section the client receives, with no renegotiation: video off
    /// screen, someone muted for this client alone.
    SetReceiving {
        /// The section's `a=mid`, as `sections` names it.
        mid: String,
        /// Whether the server sends it media.
        receiving: bool,
    },
    /// Asks for an ICE restart, as after a change of network: the next offer carries new ICE
    /// credentials.
    RestartIce {
        /// The connection to restart.
        connection: ConnectionKind,
    },
    /// Muting pauses the microphone at the server; deafening stops the audio slots and the
    /// shares' sound sent to the client, not video. A moderator's mute stands over this one:
    /// unmuting leaves the microphone paused while it does, and the `participantState` that
    /// answers says so. Holding, as a phone does while a phone call has its audio, pauses
    /// everything the participant sends and stops everything sent to them, video included,
    /// beside their mute and deafen, which stay as they are for when the hold ends.
    SetState {
        /// Whether the microphone is paused.
        muted: bool,
        /// Whether the client receives no audio.
        deafened: bool,
        /// Whether the call is on hold; false when absent.
        #[serde(default)]
        held: bool,
    },
    /// Offers a file to everyone else in the call, under an id the client chose, for
    /// `valid_for_seconds`. Takes the join token's Transfer files grant.
    OfferFile {
        /// The offer's id, chosen by the client.
        offer: Uuid,
        /// The file's name: 1 to 255 printable characters once trimmed.
        name: String,
        /// The file's size in bytes.
        size: u64,
        /// Whether people who accept may connect to the sender directly; required where the
        /// server does not relay transfers.
        allow_direct: bool,
        /// How long the offer may be accepted, in seconds: 10 to 3600.
        valid_for_seconds: u32,
    },
    /// Takes back one of the client's own offers. Transfers it started go on.
    WithdrawFile {
        /// The offer to withdraw.
        offer: Uuid,
    },
    /// Accepts an offer that still stands, starting a transfer from its sender to the client.
    AcceptFile {
        /// The offer to accept.
        offer: Uuid,
        /// How the transfer travels, among those the offer and the server allow.
        mode: TransferMode,
    },
    /// Part of the transfer's peer connection (its offer, answer, or a candidate), for the
    /// other side; the server passes it on unread.
    TransferSignal {
        /// The offer the transfer came of.
        offer: Uuid,
        /// The user id of the transfer's other side.
        peer: Uuid,
        /// The signal, as the peer connection gave it.
        signal: Value,
    },
    /// Ends one transfer, telling the other side why: `completed`, `cancelled`, or `failed`.
    EndTransfer {
        /// The offer the transfer came of.
        offer: Uuid,
        /// The user id of the transfer's other side.
        peer: Uuid,
        /// Why it ended.
        reason: TransferEnd,
    },
    /// Leaves the call at once, with no grace to `resume` in.
    Leave,
}

impl ClientMessage {
    /// Every frame type's name, its `type` on the wire. `strum` names them, and a test holds
    /// its names to the ones `serde` gives.
    pub const KINDS: &'static [&'static str] = <Self as strum::VariantNames>::VARIANTS;

    /// This frame's type, as on the wire.
    pub fn kind(&self) -> &'static str {
        self.into()
    }

    /// The source this frame asks to send, which a refusal of it names
    /// (`ServerMessage::Error::source`); `None` for every frame but `send`.
    pub fn asks_to_send(&self) -> Option<MediaSource> {
        match self {
            ClientMessage::Send { source, .. } => Some(*source),
            ClientMessage::Identify { .. }
            | ClientMessage::Resume { .. }
            | ClientMessage::Answer { .. }
            | ClientMessage::StopSending { .. }
            | ClientMessage::Watch { .. }
            | ClientMessage::Silence { .. }
            | ClientMessage::SetReceiving { .. }
            | ClientMessage::RestartIce { .. }
            | ClientMessage::SetState { .. }
            | ClientMessage::OfferFile { .. }
            | ClientMessage::WithdrawFile { .. }
            | ClientMessage::AcceptFile { .. }
            | ClientMessage::TransferSignal { .. }
            | ClientMessage::EndTransfer { .. }
            | ClientMessage::Leave => None,
        }
    }
}

/// Frames a voice server sends.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServerMessage {
    /// The reply to `identify` and to `resume`.
    Ready {
        /// The call's id, as the API server's `VoiceSession.id`.
        session: Uuid,
        /// The client's own user id.
        user: Uuid,
        /// Everyone else in the call.
        participants: Vec<ParticipantInfo>,
        /// The most audio slots the client's offers carry: one from the start, and one more for
        /// each other microphone in the call, up to this, never fewer than before.
        audio_slots: u8,
        /// The most videos a `watch` is given sections for; those past it are left out.
        max_watched_video: u32,
        /// The secret to `resume` with, made anew with each `ready`.
        resume: String,
        /// The offers standing in the call.
        #[serde(default)]
        offers: Vec<FileOffer>,
        /// Every transfer under way in the call, one entry each.
        #[serde(default)]
        links: Vec<TransferLink>,
        /// Whether this server relays transfers, and how fast.
        #[serde(default)]
        transfers: TransferPolicy,
    },
    /// An offer for one of the client's connections, which it answers with `answer`;
    /// `sections` names what every section of it carries.
    Offer {
        /// The connection offered.
        connection: ConnectionKind,
        /// The offer's number on its connection, which the `answer` names.
        revision: u64,
        /// The offer's SDP.
        sdp: String,
        /// Every section of the offer, in order.
        sections: Vec<Section>,
    },
    /// What every section of a connection carries, where no offer is outstanding to say so:
    /// after a `resume`, and whenever a section's `unplayable` changes (once the offer
    /// outstanding then is answered). The client takes it in place of what it was told before.
    Sections {
        /// The connection described.
        connection: ConnectionKind,
        /// Every section of the connection, in order.
        sections: Vec<Section>,
    },
    /// A source the client asked to send carries media at the server, and is sent on.
    Sending {
        /// The source now sent on.
        source: MediaSource,
    },
    /// What a participant sends now, whenever it changes.
    Sources {
        /// The participant's user id.
        user: Uuid,
        /// Everything they send now.
        sources: Vec<SourceInfo>,
    },
    /// Whom the client's audio slots carry from now on, those that changed.
    Slots {
        /// One for each slot that changed.
        assignments: Vec<SlotAssignment>,
    },
    /// Someone joined the call.
    ParticipantJoined {
        /// Their user id.
        user: Uuid,
        /// Whether their microphone is paused.
        muted: bool,
        /// Whether they receive no audio.
        deafened: bool,
    },
    /// Someone left the call.
    ParticipantLeft {
        /// Their user id.
        user: Uuid,
    },
    /// A participant's mute, deafen, or hold changed, the client's own included.
    ParticipantState {
        /// Their user id.
        user: Uuid,
        /// Whether their microphone is paused, by their choice or a moderator's mute.
        muted: bool,
        /// Whether they receive no audio.
        deafened: bool,
        /// Whether their call is on hold; false when absent.
        #[serde(default)]
        held: bool,
    },
    /// Someone started or stopped speaking.
    Speaking {
        /// Their user id.
        user: Uuid,
        /// Whether they are speaking now.
        speaking: bool,
    },
    /// The server closed the client's place in the call.
    Kicked {
        /// Why.
        reason: KickReason,
    },
    /// A file offered to the call, the client's own included.
    FileOffered {
        /// The offer.
        offer: FileOffer,
    },
    /// An offer no longer stands.
    FileWithdrawn {
        /// The offer's id.
        offer: Uuid,
        /// Why it no longer stands.
        reason: OfferEnd,
    },
    /// A transfer begins between the client and `peer`: the sender opens a peer connection
    /// with these ICE servers (only the relay's in `relayOnly`) and a data channel, and the
    /// receiver answers.
    TransferStarting {
        /// The offer the transfer comes of.
        offer: Uuid,
        /// The user id of the transfer's other side.
        peer: Uuid,
        /// Which end the client is.
        role: TransferRole,
        /// How the transfer travels, as its receiver chose.
        mode: TransferMode,
        /// The file's name and size as offered, which the transfer keeps however long it
        /// outlives the offer.
        name: String,
        /// The file's size in bytes, as offered.
        size: u64,
        /// The ICE servers for the transfer's peer connection.
        ice_servers: Vec<IceServer>,
    },
    /// Part of `peer`'s side of the transfer's peer connection.
    TransferSignal {
        /// The offer the transfer came of.
        offer: Uuid,
        /// The user id of the transfer's other side.
        peer: Uuid,
        /// The signal, as the other side's peer connection gave it.
        signal: Value,
    },
    /// The transfer between the client and `peer` ended; the client closes it at once.
    TransferEnded {
        /// The offer the transfer came of.
        offer: Uuid,
        /// The user id of the transfer's other side.
        peer: Uuid,
        /// Why it ended.
        reason: TransferEnd,
    },
    /// To everyone in the call: a transfer between two participants began (`active`) or ended.
    /// Sent once for each transfer, so two between the same people are two starts and two ends.
    TransferLinkChanged {
        /// Who sends to whom.
        link: TransferLink,
        /// Whether the transfer began (`true`) or ended.
        active: bool,
    },
    /// What the client may now do in the call, which changed since it joined or since the
    /// last of these. Its sources no longer allowed are already stopped, and its file offers
    /// withdrawn when it may no longer transfer files; it stops sending them.
    GrantsChanged {
        /// What the client may now do.
        grants: Grants,
    },
    /// A request could not be honoured; the connection stays open unless `fatal`.
    Error {
        /// What went wrong, in English.
        detail: String,
        /// Whether the server closes the connection after this.
        fatal: bool,
        /// Set when the request was refused for coming too fast: how many seconds until the
        /// same request would be taken; `null` for every other refusal.
        retry_after_seconds: Option<u64>,
        /// The `type` of the client frame this answers, when it answers one: a client tells
        /// by it which of its requests was refused (a `setState` unmuting, for instance, so it
        /// goes on showing itself muted). `null` when it answers none.
        refused: Option<String>,
        /// The source a refused `send` asked for, which the client stops alone, whether it still
        /// waits to be sent or is sent already (the capture connection failing refuses each
        /// source sent on it). `null` for a refusal of any other request, and of a `send` the
        /// server could not read. Absent from a voice server that predates it: a client then
        /// takes a refused `send` to stop every source still waiting to be sent.
        #[serde(default)]
        source: Option<MediaSource>,
    },
}

/// Why a server closed a client's place in the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum KickReason {
    /// A moderator removed the user.
    Kicked,
    /// The same user connected again from elsewhere.
    Replaced,
    /// The server is closing the call: it is shutting down, or the call goes on on another
    /// server. The client rejoins, and its join offer names the server to go to.
    ServerStopping,
    /// The user may no longer be in the call: they lost access to its channel, or left or were
    /// removed from where it is.
    AccessLost,
    /// The client's peer connection failed at the server: an offer went unanswered, an answer
    /// could not be applied, or it never connected. The client rejoins.
    ConnectionFailed,
    /// The sign-in the user joined with ended: they signed out there, or ended it from another
    /// device, changed their password, or (for a bot) had its token replaced.
    SignedOut,
}

/// The whole protocol, the root of `voice_signal_schema.json`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSignalProtocol {
    /// Every frame a client sends.
    pub client_message: ClientMessage,
    /// Every frame a voice server sends.
    pub server_message: ServerMessage,
}

impl VoiceSignalProtocol {
    /// `voice_signal_schema.json` as the voice server writes it and the API server serves it,
    /// carrying the call engines' waits (`timing::CALL_TIMING`) under `timing::SCHEMA_KEY`.
    pub fn schema_document() -> serde_json::Result<String> {
        let mut schema = serde_json::to_value(schemars::schema_for!(VoiceSignalProtocol))?;
        if let Value::Object(root) = &mut schema {
            root.insert(
                crate::timing::SCHEMA_KEY.to_string(),
                serde_json::to_value(crate::timing::CALL_TIMING)?,
            );
        }
        serde_json::to_string_pretty(&schema)
    }
}

#[cfg(test)]
mod schema_document {
    use super::VoiceSignalProtocol;

    /// The document carries the call engines' waits, which the web client's are generated from.
    #[test]
    fn carries_the_call_timing() {
        let document: serde_json::Value =
            serde_json::from_str(&VoiceSignalProtocol::schema_document().unwrap()).unwrap();
        assert_eq!(
            document[crate::timing::SCHEMA_KEY],
            serde_json::to_value(crate::timing::CALL_TIMING).unwrap()
        );
        assert_eq!(document[crate::timing::SCHEMA_KEY]["readyTimeoutMs"], 6_000);
    }
}

#[cfg(test)]
mod client_message_kinds {
    use super::ClientMessage;

    /// `KINDS` is exactly the `type` values the schema allows.
    #[test]
    fn kinds_are_the_wire_types() {
        let schema = serde_json::to_value(schemars::schema_for!(ClientMessage)).unwrap();
        let mut wire: Vec<String> = schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| {
                variant["properties"]["type"]["const"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        wire.sort();
        let mut kinds: Vec<String> = ClientMessage::KINDS.iter().map(|k| k.to_string()).collect();
        kinds.sort();
        assert_eq!(wire, kinds);
    }
}

#[cfg(test)]
mod refusals {
    use super::{ClientMessage, MediaSource, ServerMessage, VoiceSignalProtocol};

    /// An `error` from a voice server that predates `source` reads as naming none, so nothing a
    /// client reads may require it, and the schema does not.
    #[test]
    fn a_refusal_without_its_source_reads_as_naming_none() {
        let older = r#"{"type":"error","detail":"no","fatal":false,"retryAfterSeconds":null,"refused":"send"}"#;
        let ServerMessage::Error {
            refused, source, ..
        } = serde_json::from_str(older).unwrap()
        else {
            panic!("an error");
        };
        assert_eq!((refused.as_deref(), source), (Some("send"), None));
        let document: serde_json::Value =
            serde_json::from_str(&VoiceSignalProtocol::schema_document().unwrap()).unwrap();
        let error = document["$defs"]["ServerMessage"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|variant| variant["properties"]["type"]["const"] == "error")
            .expect("the error frame");
        assert!(error["properties"]["source"].is_object());
        assert!(
            !error["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|name| name == "source")
        );
        assert!(
            error["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|name| name == "refused"),
            "a field every server writes is required"
        );
    }

    #[test]
    fn only_send_asks_to_send() {
        let send = ClientMessage::Send {
            source: MediaSource::Camera,
            external: false,
        };
        assert_eq!(send.asks_to_send(), Some(MediaSource::Camera));
        let stop = ClientMessage::StopSending {
            source: MediaSource::Camera,
        };
        assert_eq!(stop.asks_to_send(), None);
    }
}
