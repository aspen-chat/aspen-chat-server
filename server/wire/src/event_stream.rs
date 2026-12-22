//! The frames of the WebSocket event stream at `/api/v1/events`, in both directions, as the API
//! server writes and reads them and its clients read and write them. `event_schema.json` is
//! generated from [`EventStreamProtocol`]; the server's handler (`api::event_stream`) says how
//! the stream runs.

use crate::ephemeral::EphemeralEvent;
use crate::message_enum::server_event::ServerEvent;
use crate::{ChannelId, CommunityId, UserId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::time::Duration;

/// Frames the client may send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ClientMessage {
    /// Must be the first frame. Authenticates the connection and optionally asks to resume.
    #[serde(rename_all = "camelCase")]
    Identify {
        /// Session token from `POST /auth/login` or `POST /auth/token-refresh`.
        session_token: String,
        /// `sequence` of the last event this client processed on a previous connection. Omit on
        /// a first connection.
        #[serde(default)]
        resume_after: Option<u64>,
    },
    /// The user is using the app: send it while they interact with it (pointer, keyboard,
    /// touch, the window gaining focus), at most once every 60 seconds, and not while they
    /// don't. A connected user shows as away once `[presence] away_after_seconds` pass without
    /// one from any of their devices. Frames closer together than that are ignored.
    // The 60 seconds are `ACTIVITY_INTERVAL`.
    Activity,
    /// The user is in front of the app on this connection: it is shown and focused, and they
    /// used it just now. Send it as they use it, at most every 15 seconds while they go on, and
    /// on every `ready` while they are. The connection counts as attended for 60 seconds after
    /// the last, and while any of a user's connections is, no phone of theirs is woken, since
    /// what they are using tells them. Closer frames are ignored. Nothing answers it.
    // The seconds are `app::attention::ATTENDING_REFRESH` and `ATTENDED_FOR`.
    Attending,
    /// The user stopped being in front of the app on this connection: it went to the background
    /// or lost focus. A connection that closes says so on its own. Nothing answers it.
    StoppedAttending,
    /// The user is typing in a channel: send it when they start, again every 3 seconds while
    /// they go on, and not while they don't. Those who may view the channel are told by
    /// `ephemeral` frames, and show it for 8 seconds after the last. Taken only where the user
    /// may send messages; closer frames for one channel, and frames for more than a few
    /// channels at once, are ignored. Nothing answers it.
    // The seconds are `TYPING_REFRESH_SECONDS` and `TYPING_EXPIRY_SECONDS`.
    #[serde(rename_all = "camelCase")]
    Typing {
        /// The channel they are typing in.
        channel_id: ChannelId,
    },
    /// The user stopped typing in a channel: they sent the message, emptied the box, or left
    /// it. A connection that closes says so on its own for every channel it was typing in.
    #[serde(rename_all = "camelCase")]
    StoppedTyping {
        /// The channel they stopped typing in.
        channel_id: ChannelId,
    },
    /// The channels the client has open where it shows who is typing, a channel's mana, or how
    /// many are online in it, at most eight: it hears typing, mana, and `channelOnline` for
    /// these alone, so send it on every `ready` and whenever they change, an empty list when
    /// none is open. Each replaces the last. Nothing answers it directly.
    #[serde(rename_all = "camelCase")]
    Viewing {
        /// The channels open, at most eight; an empty list when none is.
        channel_ids: Vec<ChannelId>,
    },
    /// The users whose presence the client shows, at most 500, the most wanted first: it is
    /// told by `ephemeral` `presence` frames of each change to them, gathered for up to a
    /// second. Send it on every `ready` and whenever they
    /// change. Each replaces the last, and the server takes up at most one per window, saying
    /// so with an `ephemeral` `presenceWatching` frame. The users of a connection's first are
    /// told only of changes: read them whole with `GET /users/statuses` once `presenceWatching`
    /// answers it, so that whatever changes after the read is told. Users a later one adds are
    /// told as they are now, then of each change. A list the server was too busy to hear is
    /// never answered: send it again.
    // The 500 is `MAX_WATCHED_PRESENCE`, the second `PRESENCE_WINDOW_MILLIS`.
    #[serde(rename_all = "camelCase")]
    WatchPresence {
        /// The users, the most wanted first, at most 500; a longer list is cut to its first 500.
        user_ids: Vec<UserId>,
    },
}

/// The least time between two `activity` frames that count; clients send them at most this
/// often.
pub const ACTIVITY_INTERVAL: Duration = Duration::from_secs(60);

/// Why the server is closing the connection. Mirrors the WebSocket close code sent alongside.
#[crate::open]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EventStreamErrorCode {
    /// The first frame was not a well-formed `identify` message. Close code 4400.
    BadRequest,
    /// The session token is missing, unknown, or expired, or its sign-in ended while the stream
    /// was open: signed out or revoked, which the `signInsEnded` event before this frame tells
    /// of, or expired. Close code 4401.
    Unauthorized,
    /// The server requires a second factor the account has not added yet; the session may only
    /// add one. Sent at `identify`, and to an open stream when the deployment starts requiring
    /// one. Close code 4403.
    TwoFactorEnrollmentRequired,
    /// The server requires a verified email address and the account's is not; the session may
    /// only verify, change, or resend it. Sent at `identify`, and to an open stream when the
    /// deployment starts requiring one. Close code 4428.
    EmailVerificationRequired,
    /// No `identify` frame arrived within the allowed time. Close code 4408.
    IdentifyTimeout,
    /// The account was banned from the deployment, which the `accountBanned` event before
    /// this frame tells of. Close code 4410.
    Banned,
    /// The account already holds as many event streams on this server as it may (`[limits]
    /// max_event_streams_per_user`). Close code 4429; the client keeps trying, and connects once
    /// one of its others closes.
    TooManyStreams,
    /// The client's network address already holds as many event streams on this server as it
    /// may before they identify (`[limits] max_event_streams_per_address`). Close code 4429.
    TooManyStreamsFromAddress,
    /// The server is taking on no more streams for now: so many connect at once that it serves
    /// those already connected first. Close code 1013. The client tries again no sooner than
    /// `retryAfterSeconds`, spreading its return over as long again.
    // See `app::stream_admission`.
    ServerBusy,
    /// The account opened streams faster than the event stream's limits per user allow
    /// (`[rate_limits]`). Close code 4429. The client tries again no sooner than
    /// `retryAfterSeconds`.
    RateLimited,
    /// The server failed while setting up or serving the stream. Close code 1011.
    Internal,
}

crate::wire_name_traits!(EventStreamErrorCode);

/// The WebSocket close code (1001, Going Away) every open stream is closed with when its server
/// stops, whether it has identified or not. No `error` frame comes before it. The client
/// reconnects as it does after a dropped connection, its return spread, and resumes, on this
/// server once it is back or on another.
///
/// 1012 (Service Restart) would promise a return the server cannot know of: one stopped for
/// good, or to have fewer servers, is not coming back.
pub const GOING_AWAY_CLOSE_CODE: u16 = 1001;

impl EventStreamErrorCode {
    /// The WebSocket close code the server closes with after an `error` frame of this code.
    pub const fn close_code(self) -> u16 {
        match self {
            EventStreamErrorCode::BadRequest => 4400,
            EventStreamErrorCode::Unauthorized => 4401,
            EventStreamErrorCode::TwoFactorEnrollmentRequired => 4403,
            EventStreamErrorCode::EmailVerificationRequired => 4428,
            EventStreamErrorCode::IdentifyTimeout => 4408,
            EventStreamErrorCode::Banned => 4410,
            EventStreamErrorCode::TooManyStreams
            | EventStreamErrorCode::TooManyStreamsFromAddress
            | EventStreamErrorCode::RateLimited => 4429,
            EventStreamErrorCode::ServerBusy => 1013,
            EventStreamErrorCode::Internal => 1011,
            // A failure this build cannot name is the server's.
            #[cfg(feature = "unknown_values")]
            EventStreamErrorCode::Unrecognized => 1011,
        }
    }
}

/// Frames the server sends.
#[crate::sent]
#[derive(Debug, Serialize, Deserialize, JsonSchema, strum::EnumDiscriminants)]
#[serde(tag = "type", rename_all = "camelCase")]
// Each frame's type, named as its `type` tag, so a reader tells a frame of a type a newer
// deployment added from one it cannot read.
#[strum_discriminants(
    name(ServerMessageKind),
    derive(Hash, strum::VariantArray, strum::IntoStaticStr, strum::EnumString),
    strum(serialize_all = "camelCase")
)]
pub enum ServerMessage<'a> {
    /// Acknowledges a successful `identify`. The replay follows, then `caughtUp`, then live
    /// events.
    #[serde(rename_all = "camelCase")]
    Ready {
        /// The signed-in user the stream is for.
        user_id: UserId,
        /// `true` when `resumeAfter` was honoured and every event since it will be replayed.
        /// `false` on a first connection, or when the requested position has already left the
        /// stream: the client must rebuild its cached state from REST.
        resumed: bool,
        /// Whether the replay holds everything this connection may read of the window it
        /// covers. `false` when the server had to leave out events it could not judge: those
        /// of a community from before a change of the user's roles there, or from before a
        /// change to who may view one of its channels that the server's model of it was read
        /// after. The client then rebuilds its cached state from REST, whether or not it
        /// resumed.
        replay_complete: bool,
        /// When the replayed window begins, if it is shorter than the usual minute: events
        /// retained here were let go of early (`event_retained_mib`), or the server started
        /// reading the stream less than a minute ago. A client that began reading its state
        /// from REST before this moment may have missed events between, and rebuilds it.
        /// `null` when the whole minute was available, or the connection resumed.
        replayed_since: Option<chrono::DateTime<chrono::Utc>>,
        /// Always `true`: the frames after this one are the replay, ended by a `caughtUp`
        /// frame. A server without this field writes no `caughtUp`, and its client treats the
        /// stream as live from `ready`.
        catch_up_follows: bool,
        /// The build of the web client this server serves, as that build names itself. A web
        /// client this deployment served that is of another build is out of date, and reloads:
        /// the files it would load later may be gone. `null` when the web client names none. A
        /// client served from elsewhere (the desktop and mobile apps, or a web client signed in
        /// here from another deployment) has nothing to compare it with.
        web_client_build: Option<String>,
        /// This API server's clock as the frame is written. A client keeps the difference
        /// from its own clock at receipt, and judges by it every time this deployment stamped
        /// (a ring's `until`, a token's expiry, `replayedSince`), so a device whose clock is
        /// wrong does not misjudge them.
        server_time: chrono::DateTime<chrono::Utc>,
        /// The revision of the plugin catalogue this server runs, as `GET /plugins` names it.
        /// A client holding a catalogue of another revision, or none, reads it again; a change
        /// while the connection is open is told by `pluginCatalogueChanged`. `null` from a
        /// deployment that does not name it, whose client reads the catalogue on every `ready`.
        plugin_catalogue: Option<String>,
    },
    /// One server event. `sequence` increases monotonically within a connection and is what
    /// the client hands back as `resumeAfter`.
    #[serde(rename_all = "camelCase")]
    Event {
        /// The event's position in the stream, increasing within a connection; hand back the
        /// last one processed as `resumeAfter`.
        sequence: u64,
        /// The same for every copy of an event: an event about a user goes to each community
        /// they share with the reader, and this is how the reader keeps one. `null` for an
        /// event published without one, which is told apart from others by `sequence` alone.
        event_id: Option<Cow<'a, str>>,
        /// The community in which this event lets the reader view or do something they could
        /// not before: they joined it, were given a role there, their permissions there grew,
        /// or a channel or category of it was shown to them. `null` for any other event. The
        /// client then asks again for whatever the deployment refused it, and reads the
        /// community again.
        widens_access: Option<CommunityId>,
        /// The event.
        #[schemars(with = "ServerEvent")]
        event: Payload<'a>,
    },
    /// The replay that followed `ready` is written, whether it held anything or not; every
    /// `event` after this one happened live. Sent once per connection.
    CaughtUp,
    /// Something that happens and is never kept: no sequence, never replayed on resuming, and
    /// lost with the connection. A client that loses its connection forgets what these told it.
    Ephemeral {
        /// What happened.
        #[schemars(with = "EphemeralEvent")]
        event: Payload<'a>,
    },
    /// Sent immediately before the server closes the connection because of a protocol or
    /// authentication failure. Never sent for an orderly shutdown.
    #[serde(rename_all = "camelCase")]
    Error {
        /// Why the connection closes, which the close code sent with it also says.
        code: EventStreamErrorCode,
        /// Localized explanation suitable for display.
        detail: Cow<'a, str>,
        /// For `serverBusy` and `rateLimited`, the least number of seconds to wait before
        /// connecting again; `null` for every other code.
        retry_after_seconds: Option<u64>,
    },
}

/// An event as a frame carries it. The server writes the JSON it holds as it is (`Raw`); a client
/// reads it as a value (`Read`) to decode as a `ServerEvent` or an `EphemeralEvent`, so that an
/// event it cannot decode (of a kind a newer deployment added) is told apart from a frame it
/// cannot read. A `RawValue` cannot be read where it is, inside a frame tagged by `type`, which
/// serde reads whole before it knows the variant.
#[derive(Debug, Clone)]
pub enum Payload<'a> {
    Raw(&'a RawValue),
    Read(serde_json::Value),
}

impl Serialize for Payload<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Payload::Raw(raw) => raw.serialize(serializer),
            Payload::Read(value) => value.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Payload<'_> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_json::Value::deserialize(deserializer).map(Payload::Read)
    }
}

/// Root of `event_schema.json`: both directions of the WebSocket protocol. Never instantiated;
/// it exists so one schema document describes everything a client needs.
#[derive(JsonSchema)]
pub struct EventStreamProtocol {
    /// Every frame a client may send.
    pub client: ClientMessage,
    /// Every frame the server sends.
    pub server: ServerMessage<'static>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use strum::VariantArray as _;

    #[test]
    fn the_frames_the_server_writes_read_back() {
        let ready = r#"{"type":"ready","userId":"0190f0a0-0000-7000-8000-000000000001","resumed":false,"replayComplete":true,"replayedSince":null,"catchUpFollows":true,"webClientBuild":null,"serverTime":"2027-01-15T08:00:00Z"}"#;
        let ServerMessage::Ready {
            resumed: false,
            replay_complete: true,
            replayed_since: None,
            catch_up_follows: true,
            ..
        } = serde_json::from_str(ready).unwrap()
        else {
            panic!("not ready");
        };

        let event = r#"{"type":"event","sequence":7,"eventId":"a\"b","widensAccess":null,"event":{"serverEvent":"x"}}"#;
        let ServerMessage::Event {
            sequence: 7,
            event_id: Some(id),
            widens_access: None,
            event,
        } = serde_json::from_str(event).unwrap()
        else {
            panic!("not an event");
        };
        assert_eq!(id, "a\"b");
        let Payload::Read(event) = event else {
            panic!("a payload read is a value");
        };
        assert_eq!(event, serde_json::json!({ "serverEvent": "x" }));

        let error = r#"{"type":"error","code":"serverBusy","detail":"busy","retryAfterSeconds":3}"#;
        let ServerMessage::Error {
            code,
            retry_after_seconds: Some(3),
            ..
        } = serde_json::from_str(error).unwrap()
        else {
            panic!("not an error");
        };
        assert_eq!(code, EventStreamErrorCode::ServerBusy);
        assert_eq!(serde_json::to_value(code).unwrap(), "serverBusy");
        assert_eq!(code.close_code(), 1013);
    }

    /// The `const` of `tag` in each of a tagged enum's schemas.
    pub(crate) fn tags(schema: schemars::Schema, tag: &str) -> BTreeSet<String> {
        let schema = serde_json::to_value(schema).unwrap();
        schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| {
                variant["properties"][tag]["const"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn every_frame_kind_is_named_as_its_tag() {
        let kinds: BTreeSet<String> = ServerMessageKind::VARIANTS
            .iter()
            .map(|&kind| <&str>::from(kind).to_owned())
            .collect();
        assert_eq!(
            kinds,
            tags(schemars::schema_for!(ServerMessage<'static>), "type")
        );
        for &kind in ServerMessageKind::VARIANTS {
            assert_eq!(<&str>::from(kind).parse::<ServerMessageKind>(), Ok(kind));
        }
    }

    #[test]
    fn the_frames_a_client_writes_are_what_the_server_reads() {
        let identify = ClientMessage::Identify {
            session_token: "t".into(),
            resume_after: Some(9),
        };
        let written = serde_json::to_string(&identify).unwrap();
        assert_eq!(
            written,
            r#"{"type":"identify","sessionToken":"t","resumeAfter":9}"#
        );
        assert_eq!(
            serde_json::from_str::<ClientMessage>(&written).unwrap(),
            identify
        );
    }
}
