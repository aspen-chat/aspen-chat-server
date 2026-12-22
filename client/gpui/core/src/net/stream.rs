//! The event stream at `/api/v1/events`, as the TypeScript client's `EventStream` consumes it:
//! identifying with the session token, resuming from the last event handed on, dropping repeated
//! copies of an event, and reconnecting after spread, growing waits.

use super::{Runtime, backoff, server_delay};
use crate::i18n;
use aspen_wire::ephemeral::{EphemeralEvent, EphemeralEventKind};
use aspen_wire::event_stream::{
    ClientMessage, EventStreamErrorCode, GOING_AWAY_CLOSE_CODE, Payload, ServerMessage,
    ServerMessageKind,
};
use aspen_wire::message_enum::server_event::{ServerEvent, ServerEventKind};
use aspen_wire::{ChannelId, CommunityId, UserId};
use futures::StreamExt;
use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

/// The first reconnect waits up to this long, and each after it up to twice as long as the last.
pub const RECONNECT_BASE: Duration = Duration::from_secs(1);
/// The longest a reconnect waits, unless the deployment asks for longer.
pub const RECONNECT_CAP: Duration = Duration::from_secs(30);

/// How many recent event ids are remembered for dropping repeated copies.
const SEEN_EVENT_IDS: usize = 4096;

const UNAUTHORIZED: u16 = EventStreamErrorCode::Unauthorized.close_code();
const BANNED: u16 = EventStreamErrorCode::Banned.close_code();
const ENROLLMENT_REQUIRED: u16 = EventStreamErrorCode::TwoFactorEnrollmentRequired.close_code();
const VERIFICATION_REQUIRED: u16 = EventStreamErrorCode::EmailVerificationRequired.close_code();

/// How long to wait before reconnecting after `attempt` failed attempts in a row: anywhere in a
/// window of [`RECONNECT_BASE`], doubling with each attempt up to [`RECONNECT_CAP`]. Each wait
/// is spread over its whole window, so clients that lost their connections at one moment (a
/// server restarting, a network coming back) do not all come back at one moment, and keep
/// spreading out the longer the server cannot take them.
pub fn reconnect_delay(attempt: u32, random: f64) -> Duration {
    backoff(RECONNECT_BASE, RECONNECT_CAP, attempt, random)
}

/// The event stream's address for a deployment's origin, over the WebSocket scheme matching its
/// own.
pub fn event_stream_url(origin: &str) -> Option<url::Url> {
    let mut url = url::Url::parse(origin).ok()?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return None,
    };
    url.set_scheme(scheme).ok()?;
    url.set_path("/api/v1/events");
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

/// What arrives on a WebSocket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Text(String),
    /// The connection closed, with the close frame's code and reason, or 1006 and an empty
    /// reason when it ended without one.
    Closed {
        code: u16,
        reason: String,
    },
}

/// A WebSocket's sending half.
pub trait Outgoing {
    /// Whether the frame was handed to the socket.
    fn send(&self, text: String) -> bool;
    fn close(&self);
}

/// An open WebSocket: its sending half, and what arrives, ending with [`Incoming::Closed`].
pub struct Connected {
    pub outgoing: Rc<dyn Outgoing>,
    pub incoming: LocalBoxStream<'static, Incoming>,
}

/// Opens WebSockets: on a runtime of the shell's own natively, and through the browser's
/// `WebSocket` on the web. The future resolves once the socket is open, or with why it could not
/// be.
pub trait Connector {
    fn connect(&self, url: String) -> LocalBoxFuture<'static, Result<Connected, String>>;
}

/// What the stream tells its owner.
pub trait StreamHandler {
    /// One server event, live or replayed.
    fn event(&self, event: ServerEvent);
    /// An event let the user view or do something in `community` they could not before, as the
    /// deployment judged it for them. Told after the event that did it, and for a copy of an
    /// event already handed on, since the copy the deployment judges need not be the first.
    fn access_widened(&self, community: CommunityId);
    /// Something that happens and is never kept (who is typing): lost with the connection.
    fn ephemeral(&self, event: EphemeralEvent);
    /// The deployment accepted `identify`, on the first connection and every one after.
    fn ready(&self, ready: Ready);
    /// The replay the connection began with is all handed on, and what follows is live.
    fn caught_up(&self);
    /// The connection dropped or could not be made, once for each outage, while reconnecting.
    fn connection_lost(&self, reason: &str);
    /// The deployment could not resume from the last event handed on: what is held has a gap,
    /// and is read again from REST before what follows is trusted. Told just before `ready`.
    fn resync_required(&self);
    /// A frame or event this build should be able to read and cannot, dropped.
    fn invalid(&self, frame: &str, cause: &str);
    /// The deployment closed the stream because it requires a second factor the account lacks.
    /// Reconnecting goes on, and succeeds once it has one.
    fn enrollment_required(&self);
    /// The deployment closed the stream because it requires a verified email address the
    /// account lacks. Reconnecting goes on, and succeeds once it is verified.
    fn verification_required(&self);
}

/// The deployment's `ready`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    pub user_id: UserId,
    /// Whether the deployment replays everything since the last event this client handed on.
    pub resumed: bool,
    /// Whether the replay holds everything this connection may read of the window it covers;
    /// when not, what is held is read again from REST, resumed or not.
    pub replay_complete: bool,
    /// When the replayed window begins, by the deployment's clock, if it is shorter than the
    /// usual minute. What was read from REST before this may lack events.
    pub replayed_since: Option<chrono::DateTime<chrono::Utc>>,
    /// Whether a `caughtUp` ends the replay that follows; a deployment that does not say
    /// writes none, and what follows is live at once.
    pub catch_up_follows: bool,
    pub web_client_build: Option<String>,
    /// The deployment's clock as it wrote the frame; `None` from a deployment that does not
    /// say, whose clock is then taken to agree with the device's.
    pub server_time: Option<chrono::DateTime<chrono::Utc>>,
    /// The revision of the plugin catalogue the deployment runs; `None` from a deployment that
    /// does not say, whose catalogue is read again on every `ready`.
    pub plugin_catalogue: Option<String>,
    /// The device's clock as the frame arrived, in milliseconds since the epoch, which
    /// `ServerClock::note` takes the offset against.
    pub received_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Open,
    Reconnecting,
    Closed,
}

/// Supplies the session token for `identify`, before every connection: refreshed when
/// `force_refresh` says the deployment refused the last. `None` when there is no session, which
/// stops the stream.
pub type Authenticate = Rc<dyn Fn(bool) -> LocalBoxFuture<'static, Option<String>>>;

/// One deployment's event stream. [`EventStream::run`] connects and reconnects until there is no
/// session; dropping its future stops it, closing the socket.
pub struct EventStream {
    url: url::Url,
    connector: Rc<dyn Connector>,
    runtime: Rc<dyn Runtime>,
    authenticate: Authenticate,
    handler: Rc<dyn StreamHandler>,
    state: RefCell<State>,
    status: Cell<Status>,
}

#[derive(Default)]
struct State {
    outgoing: Option<Rc<dyn Outgoing>>,
    /// The last event handed on, to resume after.
    last_sequence: Option<u64>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    /// The deployment refused the token, so the next connection refreshes it.
    token_refused: bool,
    /// How long the deployment's last `error` frame asked to wait.
    retry_after: Option<Duration>,
}

/// Closes the socket held when the stream stops.
struct CloseOnDrop<'a>(&'a EventStream);

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(outgoing) = self.0.state.borrow_mut().outgoing.take() {
            outgoing.close();
        }
        self.0.status.set(Status::Closed);
    }
}

impl EventStream {
    pub fn new(
        url: url::Url,
        connector: Rc<dyn Connector>,
        runtime: Rc<dyn Runtime>,
        authenticate: Authenticate,
        handler: Rc<dyn StreamHandler>,
    ) -> Self {
        EventStream {
            url,
            connector,
            runtime,
            authenticate,
            handler,
            state: RefCell::default(),
            status: Cell::new(Status::Closed),
        }
    }

    pub fn status(&self) -> Status {
        self.status.get()
    }

    /// The event to resume after on the next connection.
    pub fn last_sequence(&self) -> Option<u64> {
        self.state.borrow().last_sequence
    }

    /// Sends `frame` on a connection that has identified; whether it was sent.
    pub fn send(&self, frame: &ClientMessage) -> bool {
        if self.status.get() != Status::Open {
            return false;
        }
        let Some(outgoing) = self.state.borrow().outgoing.clone() else {
            return false;
        };
        let text = serde_json::to_string(frame).expect("a client frame serializes");
        outgoing.send(text)
    }

    pub fn send_activity(&self) -> bool {
        self.send(&ClientMessage::Activity)
    }

    pub fn send_attending(&self, attending: bool) -> bool {
        self.send(&if attending {
            ClientMessage::Attending
        } else {
            ClientMessage::StoppedAttending
        })
    }

    pub fn send_typing(&self, channel_id: ChannelId, typing: bool) -> bool {
        self.send(&if typing {
            ClientMessage::Typing { channel_id }
        } else {
            ClientMessage::StoppedTyping { channel_id }
        })
    }

    pub fn send_viewing(&self, channel_ids: Vec<ChannelId>) -> bool {
        self.send(&ClientMessage::Viewing { channel_ids })
    }

    pub fn send_watch_presence(&self, user_ids: Vec<UserId>) -> bool {
        self.send(&ClientMessage::WatchPresence { user_ids })
    }

    /// Connects, and reconnects after each drop, until there is no session.
    pub async fn run(&self) {
        let _closing = CloseOnDrop(self);
        self.status.set(Status::Connecting);
        let mut attempt = 0u32;
        let mut in_outage = false;
        loop {
            let reason = match self.connection(&mut attempt, &mut in_outage).await {
                Some(reason) => reason,
                None => {
                    self.handler.connection_lost("no session");
                    return;
                }
            };
            self.state.borrow_mut().outgoing = None;
            if !in_outage {
                in_outage = true;
                self.handler.connection_lost(&reason);
            }
            self.status.set(Status::Reconnecting);
            let random = self.runtime.random();
            let asked = self.state.borrow_mut().retry_after.take();
            let delay = reconnect_delay(attempt, random)
                .max(asked.map_or(Duration::ZERO, |wait| server_delay(wait, random)));
            attempt = attempt.saturating_add(1);
            self.runtime.sleep(delay).await;
        }
    }

    /// One connection, from asking for the token to its close. `None` when there is no session;
    /// otherwise why it ended.
    async fn connection(&self, attempt: &mut u32, in_outage: &mut bool) -> Option<String> {
        let force_refresh = self.state.borrow().token_refused;
        let token = (self.authenticate)(force_refresh).await?;
        self.state.borrow_mut().token_refused = false;
        let mut url = self.url.clone();
        let languages = i18n::shown().languages;
        if !languages.is_empty() {
            url.query_pairs_mut()
                .append_pair("locale", &languages.join(", "));
        }
        let Connected {
            outgoing,
            mut incoming,
        } = match self.connector.connect(url.into()).await {
            Ok(connected) => connected,
            Err(reason) => return Some(reason),
        };
        self.state.borrow_mut().outgoing = Some(Rc::clone(&outgoing));
        let identify = ClientMessage::Identify {
            session_token: token,
            resume_after: self.state.borrow().last_sequence,
        };
        outgoing.send(serde_json::to_string(&identify).expect("a client frame serializes"));
        while let Some(arrived) = incoming.next().await {
            match arrived {
                Incoming::Text(text) => self.dispatch(&text, attempt, in_outage),
                Incoming::Closed { code, reason } => return Some(self.closed(code, reason)),
            }
        }
        Some(self.closed(1006, String::new()))
    }

    /// What the close with `code` asks of the next connection, which follows every close; why
    /// the connection ended, for [`StreamHandler::connection_lost`].
    fn closed(&self, code: u16, reason: String) -> String {
        match code {
            UNAUTHORIZED | BANNED => self.state.borrow_mut().token_refused = true,
            ENROLLMENT_REQUIRED => self.handler.enrollment_required(),
            VERIFICATION_REQUIRED => self.handler.verification_required(),
            // The deployment's server is stopping. The session stands: the stream comes back
            // after the spread wait a dropped connection takes, so a whole deployment's clients
            // do not return at once, and resumes on whichever server takes it.
            GOING_AWAY_CLOSE_CODE => {}
            // A drop, the deployment's other refusals, whose `error` frame said how long to
            // wait, and a code a newer deployment closes with are reconnected after as they
            // come.
            _ => {}
        }
        if reason.is_empty() {
            format!("connection closed ({code})")
        } else {
            reason
        }
    }

    fn dispatch(&self, text: &str, attempt: &mut u32, in_outage: &mut bool) {
        let frame: ServerMessage<'static> = match serde_json::from_str(text) {
            Ok(frame) => frame,
            Err(error) => {
                // A frame of a type a newer deployment added is passed over, and an older
                // deployment's `ready` read as it writes it; any other frame this build cannot
                // read is reported.
                match serde_json::from_str::<serde_json::Value>(text) {
                    Err(_) => self.handler.invalid(text, "the frame is not JSON"),
                    Ok(value)
                        if kind_of::<ServerMessageKind>(&value, "type")
                            == Some(ServerMessageKind::Ready) =>
                    {
                        match serde_json::from_value::<ReadyFrame>(value) {
                            Ok(older) => self.ready(older, attempt, in_outage),
                            Err(_) => self.handler.invalid(text, &error.to_string()),
                        }
                    }
                    Ok(value) if known_kind::<ServerMessageKind>(&value, "type") => {
                        self.handler.invalid(text, &error.to_string());
                    }
                    Ok(_) => log::debug!("passing over a frame of a type this build lacks"),
                }
                return;
            }
        };
        match frame {
            ServerMessage::Ready {
                user_id,
                resumed,
                replay_complete,
                replayed_since,
                catch_up_follows,
                web_client_build,
                server_time,
                plugin_catalogue,
            } => self.ready(
                ReadyFrame {
                    user_id,
                    resumed,
                    replay_complete,
                    replayed_since,
                    catch_up_follows,
                    web_client_build,
                    server_time: Some(server_time),
                    plugin_catalogue,
                },
                attempt,
                in_outage,
            ),
            ServerMessage::CaughtUp => self.handler.caught_up(),
            ServerMessage::Event {
                sequence,
                event_id,
                widens_access,
                event,
            } => {
                self.state.borrow_mut().last_sequence = Some(sequence);
                let repeated = event_id.is_some_and(|id| !self.remember(id.into_owned()));
                if !repeated && let Some(event) = self.server_event(event) {
                    self.handler.event(event);
                }
                if let Some(community) = widens_access {
                    self.handler.access_widened(community);
                }
            }
            ServerMessage::Ephemeral { event } => {
                let value = payload_value(event);
                if !known_kind::<EphemeralEventKind>(&value, "type") {
                    log::debug!("passing over an ephemeral event of a kind this build lacks");
                    return;
                }
                match serde_json::from_value(value.clone()) {
                    Ok(event) => self.handler.ephemeral(event),
                    Err(error) => self.handler.invalid(&value.to_string(), &error.to_string()),
                }
            }
            ServerMessage::Error {
                code,
                detail: _,
                retry_after_seconds,
            } => {
                // The deployment closes right after this, and the close drives what follows.
                let mut state = self.state.borrow_mut();
                if matches!(
                    code,
                    EventStreamErrorCode::Unauthorized | EventStreamErrorCode::Banned
                ) {
                    state.token_refused = true;
                }
                if let Some(seconds) = retry_after_seconds {
                    state.retry_after = Some(Duration::from_secs(seconds));
                }
            }
        }
    }

    fn ready(&self, frame: ReadyFrame, attempt: &mut u32, in_outage: &mut bool) {
        let ReadyFrame {
            user_id,
            resumed,
            replay_complete,
            replayed_since,
            catch_up_follows,
            web_client_build,
            server_time,
            plugin_catalogue,
        } = frame;
        let received_at_ms = self.runtime.now_ms();
        self.status.set(Status::Open);
        *attempt = 0;
        if std::mem::take(in_outage) {
            log::info!(
                "event stream back, {}",
                if resumed { "resumed" } else { "not resumed" }
            );
        }
        let had_position = self.state.borrow().last_sequence.is_some();
        if had_position && !resumed {
            self.state.borrow_mut().last_sequence = None;
            self.handler.resync_required();
        }
        self.handler.ready(Ready {
            user_id,
            resumed,
            replay_complete,
            replayed_since,
            catch_up_follows,
            web_client_build,
            server_time,
            plugin_catalogue,
            received_at_ms,
        });
    }

    /// Whether `id` is new, remembering it among the last [`SEEN_EVENT_IDS`].
    fn remember(&self, id: String) -> bool {
        let mut state = self.state.borrow_mut();
        if !state.seen.insert(id.clone()) {
            return false;
        }
        state.seen_order.push_back(id);
        if state.seen_order.len() > SEEN_EVENT_IDS
            && let Some(oldest) = state.seen_order.pop_front()
        {
            state.seen.remove(&oldest);
        }
        true
    }

    /// The event, or `None` when it is of a kind this build lacks (passed over) or cannot be read
    /// (reported).
    fn server_event(&self, payload: Payload<'_>) -> Option<ServerEvent> {
        let value = payload_value(payload);
        if !known_kind::<ServerEventKind>(&value, "serverEvent") {
            log::debug!("passing over an event of a kind this build lacks");
            return None;
        }
        match serde_json::from_value(value.clone()) {
            Ok(event) => Some(event),
            // An event about a record also names what became of it.
            Err(_)
                if value["type"]
                    .as_str()
                    .is_some_and(|change| !RECORD_CHANGES.contains(&change)) =>
            {
                log::debug!("passing over a change to a record of a kind this build lacks");
                None
            }
            Err(error) => {
                self.handler.invalid(&value.to_string(), &error.to_string());
                None
            }
        }
    }
}

/// What an event about a record says became of it, in its `type` (`message_gen`'s `Create`,
/// `Update`, and `Delete` events).
const RECORD_CHANGES: &[&str] = &["create", "update", "delete"];

/// What a `ready` frame says, from whichever deployment wrote it. Read from the frame itself only
/// when it is not `aspen_wire`'s whole, as a deployment from before its later fields writes it:
/// each field it leaves out takes the meaning its absence has, as the TypeScript client's
/// `EventStream` reads it. Such a deployment replays the whole minute it holds, leaves nothing out
/// of it, writes no `caughtUp`, and does not say its clock.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadyFrame {
    user_id: UserId,
    resumed: bool,
    #[serde(default = "replayed_whole")]
    replay_complete: bool,
    #[serde(default)]
    replayed_since: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    catch_up_follows: bool,
    #[serde(default)]
    web_client_build: Option<String>,
    #[serde(default)]
    server_time: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    plugin_catalogue: Option<String>,
}

fn replayed_whole() -> bool {
    true
}

fn payload_value(payload: Payload<'_>) -> serde_json::Value {
    match payload {
        Payload::Read(value) => value,
        Payload::Raw(raw) => serde_json::from_str(raw.get()).expect("a RawValue holds JSON"),
    }
}

/// The kind `value`'s `field` names, or `None` when it names none `K` lists, as with a kind a
/// newer deployment added.
fn kind_of<K: FromStr>(value: &serde_json::Value, field: &str) -> Option<K> {
    value
        .get(field)
        .and_then(|kind| kind.as_str())
        .and_then(|kind| K::from_str(kind).ok())
}

/// Whether `value`'s `field` names a kind `K` lists: a kind a newer deployment added does not.
fn known_kind<K: FromStr>(value: &serde_json::Value, field: &str) -> bool {
    kind_of::<K>(value, field).is_some()
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
