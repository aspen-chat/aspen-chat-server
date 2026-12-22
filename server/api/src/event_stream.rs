//! WebSocket event stream at `/api/v1/events`.
//!
//! Browsers cannot attach headers to a WebSocket upgrade, so authentication happens in-band:
//! the client's first frame must be an [`ClientMessage::Identify`] carrying a session token,
//! sent within [`IDENTIFY_TIMEOUT`]. The server answers with [`ServerMessage::Ready`] and then
//! streams [`ServerMessage::Event`] frames, each tagged with its JetStream sequence number.
//! The events come from the server's shared feed (`app::event_feed`), which routes to each
//! connection only what its user is entitled to (`app::events`): their own subject and every
//! community they belong to, following their memberships as they change.
//!
//! A client that reconnects passes the last sequence it processed as `resumeAfter`. When that
//! position is still inside the stream's retention window the server replays exactly what was
//! missed and reports `resumed: true`; otherwise it replays the whole `MAX_EVENT_AGE` window
//! and reports `resumed: false`, which tells the client its cached state has a gap it must
//! repair from REST. `ready` also says what the replay could not vouch for: `replayComplete`
//! is false when the feed had to leave out events it could not judge (`app::event_feed`), and
//! `replayedSince` names where the window begins when it is shorter than `MAX_EVENT_AGE`, for
//! the client to compare with when it began reading its state, which it can because `ready`
//! carries this server's clock too (`serverTime`). The replay is written right after `ready`
//! and ends with a `caughtUp` frame, after which every `event` happened live.
//!
//! Besides events, the stream carries what happens and is never kept (`ephemeral` frames: who
//! is typing, `app::typing`, changes to the presence of those the client watches,
//! `app::presence_feed`, and notices every connection of the server gets at once, such as a
//! change to the installed plugins), which has no sequence and is not replayed; the client
//! says what its user is typing, and whose presence it shows, on the same connection, and its
//! closing ends both.
//!
//! When the server stops, every stream it holds is closed with [`GOING_AWAY_CLOSE_CODE`],
//! wherever it is, and the listener waits while they close ([`Stopping`], [`upgrade`]).
//!
//! Errors are written in the language `?locale=` names on the upgrade URL, which the client
//! sets from its own language setting as it would `Accept-Language` (which a browser does not
//! let it set on a WebSocket), or else the one the upgrade's `Accept-Language` negotiates
//! (`app::locale`).
//!
//! Every frame in both directions is JSON. The full protocol is described by
//! `event_schema.json` (root type [`EventStreamProtocol`]).

use crate::extract::Query;
use crate::rate_limit::{ClientIp, Connection};
use crate::t;
use aspen_app as app;
use aspen_app::context::GlobalServerContext;
use aspen_app::deployment_settings::{DeploymentSettings, WithIcon};
use aspen_app::event_feed::{
    Delivered, Delivery, FeedEvent, Refused, StreamEnd, StreamHold, Subscription,
};
use aspen_app::rate_limit::Decision;
use aspen_app::stream_admission::Identifying;
use aspen_app::two_factor::Caller;
use aspen_app::typing::{EphemeralEvent, Typist};
use aspen_app::user::UserPg;
use aspen_app::{ChannelId, UserId};
pub use aspen_wire::event_stream::{
    ACTIVITY_INTERVAL, ClientMessage, EventStreamErrorCode, EventStreamProtocol,
    GOING_AWAY_CLOSE_CODE, Payload, ServerMessage,
};
use axum::Extension;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::extract::{State, WebSocketUpgrade};
use axum::response::Response;
use bytes::Bytes;
use futures_util::SinkExt;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use std::borrow::Cow;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{debug, error, warn};

/// How long a freshly upgraded socket may stay silent before it is closed for not identifying.
const IDENTIFY_TIMEOUT: Duration = Duration::from_secs(10);
/// Cadence of server-initiated pings. Browsers answer pings automatically, so this both keeps
/// idle NAT and proxy mappings alive and detects peers that vanished without a close frame.
const PING_INTERVAL: Duration = Duration::from_secs(30);
/// Consecutive unanswered pings after which the peer is presumed gone.
const MAX_MISSED_PONGS: u32 = 2;

const READ_BUFFER_BYTES: usize = 4 * 1024;
/// Frames are written through once this much is buffered, and on every flush.
const WRITE_BUFFER_BYTES: usize = 16 * 1024;
/// The most a socket may buffer for writing before the write fails; a client that cannot
/// keep up is instead dropped by the feed when its queue fills.
const MAX_WRITE_BUFFER_BYTES: usize = 1024 * 1024;
/// The largest frame a client may send.
const MAX_CLIENT_MESSAGE_BYTES: usize = 64 * 1024;

/// The least time between two `viewing` lists a connection takes up. One sent sooner waits until
/// then, replaced by any sent after it, so the last list a client sends is always taken, and a
/// client changing lists faster costs its shard and its mana viewer nothing more.
const VIEWING_EVERY: Duration = Duration::from_secs(1);

/// Frames arriving a little early still count, so a client's timer jitter never costs one.
const ACTIVITY_GRACE: Duration = Duration::from_secs(5);

/// How long a stream closed because its server is stopping waits for its client's answering
/// close before letting go of the socket. A client that has gone without a word never answers,
/// and one is always among a busy server's, so this, not `[connections] shutdown_seconds`, is
/// what a stop usually waits.
const GOING_AWAY_ANSWER_WAIT: Duration = Duration::from_secs(2);

/// Whether this server is stopping, which every event stream it holds follows from its upgrade
/// on: once told, each closes with [`GOING_AWAY_CLOSE_CODE`] wherever it is, identified or not,
/// and [`stop`](Self::stop) waits while they do. Clones share one state.
#[derive(Clone)]
pub struct Stopping(Arc<watch::Sender<bool>>);

impl Default for Stopping {
    fn default() -> Self {
        Stopping(Arc::new(watch::Sender::new(false)))
    }
}

impl Stopping {
    /// Tells every stream the server is stopping, and waits until each has closed and let go of
    /// its socket, for at most `within`. Whether every one did.
    pub async fn stop(&self, within: Duration) -> bool {
        self.0.send_replace(true);
        // Each stream holds a receiver until it has let go of its socket.
        tokio::time::timeout(within, self.0.closed()).await.is_ok()
    }
}

/// Upgrades to a WebSocket that runs `session` until it ends of its own accord, or until the
/// server stops (`stopping`), when `session` is dropped at whatever it awaits, as a task is,
/// and the socket closed with [`GOING_AWAY_CLOSE_CODE`]. The stream follows `stopping` from
/// here, before the upgrade completes, so a stop that comes meanwhile waits for it too.
pub fn upgrade(
    ws: WebSocketUpgrade,
    stopping: &Stopping,
    session: impl for<'a> FnOnce(&'a mut WebSocket) -> BoxFuture<'a, ()> + Send + 'static,
) -> Response {
    let mut stop = stopping.0.subscribe();
    ws.on_upgrade(move |mut socket| async move {
        let stopped = tokio::select! {
            () = session(&mut socket) => false,
            // The sender gone is the server gone.
            _ = stop.wait_for(|stopping| *stopping) => true,
        };
        if stopped {
            go_away(&mut socket).await;
        }
        // The socket goes before the receiver, so the server waits until its connection is
        // closed.
        drop(socket);
        drop(stop);
    })
}

/// Closes `socket` with [`GOING_AWAY_CLOSE_CODE`] and waits, for at most
/// [`GOING_AWAY_ANSWER_WAIT`], for the client's answering close, which completes the closing
/// handshake so the client reads the code before the connection ends.
async fn go_away(socket: &mut WebSocket) {
    let closing = async {
        socket
            .send(Message::Close(Some(CloseFrame {
                code: GOING_AWAY_CLOSE_CODE,
                reason: "".into(),
            })))
            .await?;
        // What the client sent before it read the close is passed over.
        while let Some(message) = socket.recv().await {
            if let Message::Close(_) = message? {
                break;
            }
        }
        Ok::<(), axum::Error>(())
    };
    match tokio::time::timeout(GOING_AWAY_ANSWER_WAIT, closing).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log_send_error(&e),
        Err(_) => debug!("an event stream's client did not answer its close"),
    }
}

/// The `error` frame's prose for `code`, in the stream's language.
fn detail(code: EventStreamErrorCode) -> Cow<'static, str> {
    match code {
        EventStreamErrorCode::BadRequest => t!("eventStreamIdentifyMalformed"),
        EventStreamErrorCode::Unauthorized => t!("invalidAuthToken"),
        EventStreamErrorCode::TwoFactorEnrollmentRequired => {
            t!("problemTwoFactorEnrollmentRequired")
        }
        EventStreamErrorCode::EmailVerificationRequired => {
            t!("problemEmailVerificationRequired")
        }
        EventStreamErrorCode::IdentifyTimeout => t!("eventStreamIdentifyTimeout"),
        EventStreamErrorCode::Banned => t!("eventStreamBanned"),
        EventStreamErrorCode::TooManyStreams => t!("eventStreamTooMany"),
        EventStreamErrorCode::TooManyStreamsFromAddress => t!("eventStreamTooManyFromAddress"),
        EventStreamErrorCode::ServerBusy => t!("eventStreamBusy"),
        EventStreamErrorCode::RateLimited => t!("eventStreamRateLimited"),
        EventStreamErrorCode::Internal => t!("eventStreamError"),
    }
}

/// The event stream's query parameters.
#[derive(Debug, Deserialize)]
pub struct EventStreamQuery {
    /// The languages to write errors in, as `Accept-Language` names them.
    locale: Option<String>,
}

pub async fn event_stream(
    ws: WebSocketUpgrade,
    State(state): State<GlobalServerContext>,
    client: Option<Extension<ClientIp>>,
    connection: Option<Extension<Connection>>,
    Extension(stopping): Extension<Stopping>,
    Query(query): Query<EventStreamQuery>,
) -> Response {
    let ip = client.and_then(|Extension(ClientIp(ip))| ip);
    let connection = connection.map(|Extension(connection)| connection);
    // Counted from the upgrade until the stream identifies, so sockets that never do are bounded
    // too. A request with no address (none reaches here without one) is counted by user alone.
    let address = ip.map(|ip| {
        let key = state.rate_limiter.addresses().key(ip);
        state.event_feed.caps.hold_address(key)
    });
    let locale = query
        .locale
        .as_deref()
        .map_or_else(app::locale::current, app::locale::negotiate);
    // Client frames are small (`identify`, `activity`, `typing`), and events are written a few at a
    // time, so the buffers are a small fraction of tungstenite's defaults, which are sized for
    // bulk transfer and would otherwise dominate each connection's memory.
    let ws = ws
        .read_buffer_size(READ_BUFFER_BYTES)
        .write_buffer_size(WRITE_BUFFER_BYTES)
        .max_write_buffer_size(MAX_WRITE_BUFFER_BYTES)
        .max_message_size(MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(MAX_CLIENT_MESSAGE_BYTES);
    upgrade(ws, &stopping, move |socket| {
        Box::pin(app::locale::scope(locale, async move {
            let address = match address {
                Some(None) => {
                    count_connect("rejected");
                    reject(socket, EventStreamErrorCode::TooManyStreamsFromAddress).await;
                    return;
                }
                held => held.flatten(),
            };
            let unidentified = Unidentified {
                ip,
                address,
                connection,
            };
            handle_socket_conn(socket, state, unidentified).await;
        }))
    })
}

/// Where a stream comes from, and what it holds there until it identifies.
struct Unidentified {
    ip: Option<IpAddr>,
    /// Its place under `[limits] max_event_streams_per_address`.
    address: Option<StreamHold>,
    /// The connection it was upgraded from, which counts toward its address's share until then.
    connection: Option<Connection>,
}

impl Unidentified {
    /// The stream identified as `user`, and holds a place under their cap: it no longer counts
    /// toward its address's.
    fn identified(self, user: UserId) {
        let Unidentified {
            address,
            connection,
            ..
        } = self;
        drop(address);
        if let Some(connection) = connection {
            connection.0.signed_in(user);
        }
    }
}

struct Rejection {
    code: EventStreamErrorCode,
    retry_after: Option<Duration>,
}

impl From<EventStreamErrorCode> for Rejection {
    fn from(code: EventStreamErrorCode) -> Self {
        Rejection {
            code,
            retry_after: None,
        }
    }
}

impl From<app::Error> for Rejection {
    fn from(e: app::Error) -> Self {
        error!("event stream setup failed: {e}");
        EventStreamErrorCode::Internal.into()
    }
}

/// Why a stream the feed ended is closed.
fn ended(end: StreamEnd) -> EventStreamErrorCode {
    match end {
        StreamEnd::Banned => EventStreamErrorCode::Banned,
        StreamEnd::SignedOut => EventStreamErrorCode::Unauthorized,
    }
}

impl From<Refused> for Rejection {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Ended(end) => ended(end).into(),
            Refused::Failed(e) => e.into(),
        }
    }
}

/// Counts an identified stream as open for as long as it lives.
struct OpenStream;

impl OpenStream {
    fn new() -> Self {
        metrics::gauge!(aspen_metrics::api::EVENT_STREAMS).increment(1.0);
        aspen_app::fleet::note_event_stream(1);
        OpenStream
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        metrics::gauge!(aspen_metrics::api::EVENT_STREAMS).decrement(1.0);
        aspen_app::fleet::note_event_stream(-1);
    }
}

fn count_connect(outcome: &'static str) {
    metrics::counter!(aspen_metrics::api::EVENT_STREAM_CONNECTS, "outcome" => outcome).increment(1);
}

async fn handle_socket_conn(
    socket: &mut WebSocket,
    state: GlobalServerContext,
    unidentified: Unidentified,
) {
    // Taken before `identify` checks the settings, so a change after that check is seen.
    let settings = state.settings.subscribe();
    let (session, identifying) = match identify(socket, &state, unidentified.ip).await {
        Ok(identified) => identified,
        Err(rejection) => {
            count_connect(if rejection.code == EventStreamErrorCode::ServerBusy {
                "busy"
            } else {
                "rejected"
            });
            reject(socket, rejection).await;
            return;
        }
    };
    let Some(_held) = state.event_feed.caps.hold_user(session.user.id) else {
        count_connect("rejected");
        reject(socket, EventStreamErrorCode::TooManyStreams).await;
        return;
    };
    unidentified.identified(session.user.id);
    let subscription = match app::event_feed::subscribe(
        &state,
        session.user.id,
        session.sign_in,
        session.resume_after,
    )
    .await
    {
        Ok(subscription) => subscription,
        Err(refused) => {
            reject(socket, Rejection::from(refused)).await;
            return;
        }
    };
    drop(identifying);
    count_connect(if subscription.resumed {
        "resumed"
    } else {
        "replayed"
    });
    let _open = OpenStream::new();
    let ready = ServerMessage::Ready {
        user_id: session.user.id,
        resumed: subscription.resumed,
        replay_complete: subscription.replay_complete,
        replayed_since: subscription.replayed_since,
        catch_up_follows: true,
        web_client_build: crate::web_client::build(&state.config).await,
        server_time: chrono::Utc::now(),
        plugin_catalogue: Some(app::plugin::registry::Plugins::catalogue_revision(
            &state.plugins.loaded(),
        )),
    };
    if let Err(e) = send_json(socket, &ready).await {
        log_send_error(&e);
        return;
    }
    let Identified {
        user,
        caller,
        expires,
        ..
    } = session;
    pump_events(
        socket,
        subscription,
        &state,
        &user,
        &caller,
        expires,
        settings,
    )
    .await;
}

struct Identified {
    user: UserPg,
    /// The session, as it stood when the stream was identified.
    caller: Caller,
    /// The sign-in the session belongs to.
    sign_in: app::event_feed::SignIn,
    /// When the sign-in expires, closing the stream; `None` for a bot's, which does not.
    expires: Option<tokio::time::Instant>,
    resume_after: Option<u64>,
}

/// Waits for the `identify` frame and authenticates it. Control frames that arrive first are
/// tolerated; any other data frame, a malformed body, or silence past the deadline rejects the
/// connection.
///
/// Answers the stream's place among those identifying (`app::stream_admission`), which its
/// caller holds until the stream is registered with the feed, the last of setting it up that
/// reads the database.
async fn identify(
    socket: &mut WebSocket,
    state: &GlobalServerContext,
    ip: Option<IpAddr>,
) -> Result<(Identified, Identifying), Rejection> {
    let deadline = tokio::time::Instant::now() + IDENTIFY_TIMEOUT;
    let text = loop {
        match tokio::time::timeout_at(deadline, socket.recv()).await {
            Err(_) => return Err(EventStreamErrorCode::IdentifyTimeout.into()),
            // The peer went away before identifying; there is nobody to reject.
            Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => {
                return Err(EventStreamErrorCode::BadRequest.into());
            }
            Ok(Some(Ok(Message::Text(text)))) => break text,
            Ok(Some(Ok(Message::Binary(_)))) => {
                return Err(EventStreamErrorCode::BadRequest.into());
            }
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
        }
    };
    let ClientMessage::Identify {
        session_token,
        resume_after,
    } = serde_json::from_str(text.as_str()).map_err(|e| {
        debug!("malformed identify frame: {e}");
        Rejection::from(EventStreamErrorCode::BadRequest)
    })?
    else {
        debug!("the first frame was not identify");
        return Err(EventStreamErrorCode::BadRequest.into());
    };
    let busy = Rejection {
        code: EventStreamErrorCode::ServerBusy,
        retry_after: Some(app::stream_admission::BUSY_RETRY_AFTER),
    };
    let identifying = state.stream_admission.admit().await.ok_or(busy)?;
    let (user, caller) = app::user::user_for_token(state, &session_token)
        .await?
        .ok_or(Rejection::from(EventStreamErrorCode::Unauthorized))?;
    if caller.enrollment_required(&state.settings()) {
        return Err(EventStreamErrorCode::TwoFactorEnrollmentRequired.into());
    }
    if caller.verification_required(&state.settings()) {
        return Err(EventStreamErrorCode::EmailVerificationRequired.into());
    }
    match crate::rate_limit::limit_event_stream(state, ip, user.id, user.bot).await {
        Decision::Allowed => {}
        Decision::Limited { retry_after } => {
            return Err(Rejection {
                code: EventStreamErrorCode::RateLimited,
                retry_after: Some(retry_after),
            });
        }
        Decision::Unavailable => {
            return Err(Rejection {
                code: EventStreamErrorCode::ServerBusy,
                retry_after: Some(app::stream_admission::BUSY_RETRY_AFTER),
            });
        }
    }
    let times = app::user::sign_in_times(state, &caller).await?;
    let expires = times.expires.map(|at| {
        let left = (at - chrono::Utc::now()).to_std().unwrap_or_default();
        tokio::time::Instant::now() + left
    });
    app::user_status::mark_user_online(state, &user);
    let identified = Identified {
        user,
        sign_in: app::event_feed::SignIn {
            id: caller.sign_in(),
            began: times.began,
        },
        caller,
        expires,
        resume_after,
    };
    Ok((identified, identifying))
}

/// Most frames written to the socket before it is flushed, so a burst goes out in few writes
/// without one connection holding the task for long.
const FLUSH_EVERY: usize = 64;

/// `event`'s frame, serialized by the first connection to write it and shared by the rest
/// (`FeedEvent::frame`): an `event` frame, saying when it `widens` the reader's access, or an
/// `ephemeral` one for what is never kept.
fn event_frame(event: &FeedEvent, widens: bool) -> Result<Message, axum::Error> {
    let bytes = event.frame(widens, |event, widens_access| {
        let frame = if event.is_ephemeral() {
            ServerMessage::Ephemeral {
                event: Payload::Raw(&event.payload),
            }
        } else {
            ServerMessage::Event {
                sequence: event.sequence,
                event_id: event.event_id.as_deref().map(Cow::Borrowed),
                widens_access,
                event: Payload::Raw(&event.payload),
            }
        };
        serde_json::to_string(&frame).map_err(axum::Error::new)
    })?;
    let text = axum::extract::ws::Utf8Bytes::try_from(bytes).map_err(axum::Error::new)?;
    Ok(Message::Text(text))
}

/// What writing a delivery did: how many frames, and whether one of them ends the connection.
struct Fed {
    written: usize,
    ends: Option<StreamEnd>,
    /// When one of the events told the user their email account changed, whether the last of
    /// them says it now holds an address it has not verified.
    email_unverified: Option<bool>,
}

/// Writes one delivery's frames without flushing.
async fn feed_delivery(socket: &mut WebSocket, delivery: Delivery) -> Result<Fed, axum::Error> {
    match delivery {
        Delivery::CatchUp(events) => {
            for delivered in &events {
                socket
                    .feed(event_frame(&delivered.event, delivered.widens)?)
                    .await?;
            }
            Ok(Fed {
                written: events.len(),
                ends: events.iter().find_map(|delivered| delivered.event.ends()),
                email_unverified: events
                    .iter()
                    .rev()
                    .find_map(|delivered| delivered.event.email_unverified()),
            })
        }
        Delivery::Live(Delivered { event, widens }) => {
            socket.feed(event_frame(&event, widens)?).await?;
            Ok(Fed {
                written: 1,
                ends: event.ends(),
                email_unverified: event.email_unverified(),
            })
        }
        Delivery::Ephemeral(event) => {
            socket.feed(event_frame(&event, false)?).await?;
            Ok(Fed {
                written: 1,
                ends: None,
                email_unverified: None,
            })
        }
        Delivery::CaughtUp => {
            socket.feed(json_frame(&ServerMessage::CaughtUp)?).await?;
            Ok(Fed {
                written: 1,
                ends: None,
                email_unverified: None,
            })
        }
        Delivery::Notice(payload) => {
            socket
                .feed(json_frame(&ServerMessage::Ephemeral {
                    event: Payload::Raw(&payload),
                })?)
                .await?;
            Ok(Fed {
                written: 1,
                ends: None,
                email_unverified: None,
            })
        }
    }
}

/// `message` as a text frame.
fn json_frame(message: &ServerMessage<'_>) -> Result<Message, axum::Error> {
    let text = serde_json::to_string(message).map_err(axum::Error::new)?;
    Ok(Message::Text(text.into()))
}

/// Whether `settings` require a verified email address and `user`'s, as it is now, is not. A
/// failure to read it is logged and keeps the stream open; the next request decides.
async fn owes_verified_email(
    state: &GlobalServerContext,
    user: aspen_app::UserId,
    settings: &DeploymentSettings,
) -> bool {
    if !settings.email_verification_required {
        return false;
    }
    match app::email::unverified(state, user).await {
        Ok(unverified) => unverified,
        Err(e) => {
            warn!(error = %e, "could not read whether an email address is verified");
            false
        }
    }
}

/// Delivers the event feed to the socket until either side ends it, for `caller`'s session of
/// `user_row`. `settings` is this server's copy of the deployment's settings: when the
/// deployment starts requiring a second factor the session's account lacked when it identified,
/// or a verified email address, the stream closes, and the client's next `identify` decides
/// afresh, so one that added a factor meanwhile reconnects. Whether the address is verified is
/// read again when the settings change, and taken from each `emailAccountChanged` of the user,
/// since they may change their address while the stream is open. The stream closes as
/// unauthorized at `expires`, when the sign-in it belongs to runs out.
async fn pump_events(
    socket: &mut WebSocket,
    mut subscription: Subscription,
    state: &GlobalServerContext,
    user_row: &UserPg,
    caller: &Caller,
    expires: Option<tokio::time::Instant>,
    mut settings: watch::Receiver<Arc<WithIcon>>,
) {
    let user = user_row.id;
    let bot = user_row.bot;
    let mut ping_interval =
        tokio::time::interval_at(tokio::time::Instant::now() + PING_INTERVAL, PING_INTERVAL);
    let mut unanswered_pings: u32 = 0;
    let mut last_activity: Option<tokio::time::Instant> = None;
    // Dropped with the connection, which says the user stopped wherever they were typing.
    let typist = Typist::spawn(state.clone(), user);
    // Dropped with the connection, which ends its attention.
    let attention = app::attention::Attention::spawn(state.clone(), user);
    // Dropped with the connection, which ends its watch.
    let mut presence = state.presence_feed.watch(user);
    // Dropped with the connection, which ends its task.
    let (viewer, mut mana_levels) = app::mana::live::Viewer::spawn(state.clone(), user);
    // Dropped with the connection, which ends its watch.
    let mut online = state.channel_online.watch(state, user);
    let mut viewing_taken: Option<tokio::time::Instant> = None;
    let mut viewing_waiting: Option<Vec<ChannelId>> = None;
    loop {
        tokio::select! {
            () = async {
                match (&viewing_waiting, viewing_taken) {
                    (Some(_), Some(at)) => tokio::time::sleep_until(at + VIEWING_EVERY).await,
                    _ => std::future::pending().await,
                }
            } => {
                if let Some(channel_ids) = viewing_waiting.take() {
                    viewing_taken = Some(tokio::time::Instant::now());
                    take_viewing(&viewer, &online, &subscription, channel_ids);
                }
            },
            Some(level) = mana_levels.recv() => {
                if let Err(e) = send_presence(socket, &level).await {
                    log_send_error(&e);
                    return;
                }
            },
            Some(count) = online.next() => {
                if let Err(e) = send_presence(socket, &count).await {
                    log_send_error(&e);
                    return;
                }
            },
            delivery = subscription.deliveries.recv() => {
                // The feed let go of this connection: it fell a whole queue behind, or the feed
                // missed events. Either way the client resumes from what it last processed.
                let Some(delivery) = delivery else {
                    debug!("the event feed dropped a connection");
                    return;
                };
                let Fed { mut written, mut ends, mut email_unverified } = match feed_delivery(socket, delivery).await {
                    Ok(fed) => fed,
                    Err(e) => {
                        log_send_error(&e);
                        return;
                    }
                };
                while written < FLUSH_EVERY && ends.is_none() {
                    let Ok(delivery) = subscription.deliveries.try_recv() else {
                        break;
                    };
                    match feed_delivery(socket, delivery).await {
                        Ok(more) => {
                            written += more.written;
                            ends = more.ends;
                            email_unverified = more.email_unverified.or(email_unverified);
                        }
                        Err(e) => {
                            log_send_error(&e);
                            return;
                        }
                    }
                }
                if let Err(e) = socket.flush().await {
                    log_send_error(&e);
                    return;
                }
                metrics::counter!(aspen_metrics::api::EVENTS_DELIVERED).increment(written as u64);
                if let Some(end) = ends {
                    reject(socket, ended(end)).await;
                    return;
                }
                let required = settings.borrow().settings.email_verification_required;
                if required && email_unverified == Some(true) {
                    reject(socket, EventStreamErrorCode::EmailVerificationRequired).await;
                    return;
                }
            },
            Some(told) = presence.next() => {
                if let Err(e) = send_presence(socket, &told).await {
                    log_send_error(&e);
                    return;
                }
            },
            () = async {
                match expires {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                reject(socket, EventStreamErrorCode::Unauthorized).await;
                return;
            },
            changed = settings.changed() => {
                // The server is stopping when its copy of the settings is gone.
                if changed.is_err() {
                    return;
                }
                let settings = settings.borrow_and_update().settings.clone();
                if caller.enrollment_required(&settings) {
                    reject(socket, EventStreamErrorCode::TwoFactorEnrollmentRequired).await;
                    return;
                }
                if owes_verified_email(state, user, &settings).await {
                    reject(socket, EventStreamErrorCode::EmailVerificationRequired).await;
                    return;
                }
            },
            _ = ping_interval.tick() => {
                if unanswered_pings >= MAX_MISSED_PONGS {
                    debug!("event stream peer stopped answering pings, closing");
                    return;
                }
                unanswered_pings += 1;
                // The connection is the user's presence: the key is refreshed as long as it is up.
                app::user_status::mark_user_online_id(state, user, bot);
                if let Err(e) = socket.send(Message::Ping(Bytes::new())).await {
                    log_send_error(&e);
                    return;
                }
            },
            // Drive the read side of the socket too. After `identify` the client sends only
            // `activity`, attention, typing, and watching frames, but the WebSocket protocol's control frames (Close, Ping, Pong)
            // arrive on this same channel. Tungstenite only reacts to them while the stream is
            // being polled, so without this arm a client-initiated close frame would sit unread
            // indefinitely and pongs would never be counted.
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => {
                        // Explicitly send our half of the close handshake; `send` is what
                        // actually flushes the queued acknowledgement. Best-effort, the peer
                        // may already have aborted TCP.
                        let _ = socket.send(Message::Close(None)).await;
                        return;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        unanswered_pings = 0;
                    }
                    Some(Ok(Message::Text(text))) => match serde_json::from_str(text.as_str()) {
                        Ok(ClientMessage::Activity) => {
                            let now = tokio::time::Instant::now();
                            let due = last_activity.is_none_or(|last| {
                                now.duration_since(last) + ACTIVITY_GRACE >= ACTIVITY_INTERVAL
                            });
                            if due {
                                last_activity = Some(now);
                                app::user_status::mark_active(state, user);
                            }
                        }
                        Ok(ClientMessage::Attending) => attention.attending(),
                        Ok(ClientMessage::StoppedAttending) => attention.stopped(),
                        Ok(ClientMessage::Typing { channel_id }) => typist.typing(channel_id),
                        Ok(ClientMessage::StoppedTyping { channel_id }) => {
                            typist.stopped(channel_id);
                        }
                        Ok(ClientMessage::Viewing { mut channel_ids }) => {
                            channel_ids.truncate(app::event_feed::MAX_VIEWING);
                            let now = tokio::time::Instant::now();
                            if viewing_taken.is_none_or(|at| now.duration_since(at) >= VIEWING_EVERY) {
                                viewing_taken = Some(now);
                                viewing_waiting = None;
                                take_viewing(&viewer, &online, &subscription, channel_ids);
                            } else {
                                viewing_waiting = Some(channel_ids);
                            }
                        }
                        Ok(ClientMessage::WatchPresence { user_ids }) => presence.set(user_ids),
                        // Anything else (a second `identify`, an unknown frame) is dropped
                        // rather than tearing the connection down.
                        Ok(ClientMessage::Identify { .. }) | Err(_) => {}
                    },
                    Some(Ok(_)) => {
                        // Pings are auto-pong'd by tungstenite at the protocol layer; binary
                        // frames are not part of this stream's contract.
                    }
                    Some(Err(e)) => {
                        if crate::disconnect::is_disconnect(&e) {
                            debug!("event stream peer disconnected: {e}");
                        } else {
                            error!("websocket recv error on event stream {e}");
                        }
                        return;
                    }
                }
            },
        }
    }
}

/// Hands a `viewing` list, cut to `event_feed::MAX_VIEWING`, to the connection's shard, mana
/// viewer, and online count watch.
fn take_viewing(
    viewer: &app::mana::live::Viewer,
    online: &app::channel_presence::live::OnlineWatch,
    subscription: &Subscription,
    channel_ids: Vec<ChannelId>,
) {
    viewer.viewing(channel_ids.clone());
    online.viewing(channel_ids.clone());
    subscription.viewing(channel_ids);
}

/// Writes an ephemeral frame the connection was told of directly: the presence router's
/// (`presence`, `presenceWatching`), a channel's mana as the connection starts to view it, and
/// the online counts of the channels it views.
async fn send_presence(socket: &mut WebSocket, told: &EphemeralEvent) -> Result<(), axum::Error> {
    let event = serde_json::value::to_raw_value(told).map_err(axum::Error::new)?;
    send_json(
        socket,
        &ServerMessage::Ephemeral {
            event: Payload::Raw(&event),
        },
    )
    .await
}

async fn send_json(socket: &mut WebSocket, message: &ServerMessage<'_>) -> Result<(), axum::Error> {
    socket.send(json_frame(message)?).await
}

/// Tells the peer why it is being dropped, then closes with the matching close code. Both
/// sends are best-effort; the peer may already be gone.
async fn reject(socket: &mut WebSocket, rejection: impl Into<Rejection>) {
    let Rejection { code, retry_after } = rejection.into();
    let _ = send_json(
        socket,
        &ServerMessage::Error {
            code,
            detail: detail(code),
            // Rounded up, so a client waiting this long finds the limit allows it.
            retry_after_seconds: retry_after.map(|wait| wait.as_millis().div_ceil(1000) as u64),
        },
    )
    .await;
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: code.close_code(),
            reason: code.to_string().into(),
        })))
        .await;
}

/// A closed connection is the normal end of a stream and is not worth an error log.
fn log_send_error(e: &axum::Error) {
    if crate::disconnect::is_disconnect(e) {
        debug!("event stream peer disconnected: {e}");
    } else {
        error!("websocket error on event stream {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::{ClientMessage, Payload, ServerMessage};
    use serde_json::value::RawValue;
    use std::borrow::Cow;

    #[test]
    fn identify_parses_with_and_without_resume() {
        let first: ClientMessage =
            serde_json::from_str(r#"{"type":"identify","sessionToken":"abc"}"#).unwrap();
        let ClientMessage::Identify {
            session_token,
            resume_after,
        } = first
        else {
            panic!("expected identify");
        };
        assert_eq!(session_token, "abc");
        assert_eq!(resume_after, None);

        let again: ClientMessage =
            serde_json::from_str(r#"{"type":"identify","sessionToken":"abc","resumeAfter":41}"#)
                .unwrap();
        let ClientMessage::Identify { resume_after, .. } = again else {
            panic!("expected identify");
        };
        assert_eq!(resume_after, Some(41));
    }

    #[test]
    fn event_frames_carry_the_event_verbatim() {
        let payload = r#"{"serverEvent":"message","type":"delete","id":"x"}"#;
        let event = RawValue::from_string(payload.into()).unwrap();
        let frame = ServerMessage::Event {
            sequence: 7,
            event_id: Some(Cow::Borrowed("e")),
            widens_access: None,
            event: Payload::Raw(&event),
        };
        assert_eq!(
            serde_json::to_string(&frame).unwrap(),
            format!(
                r#"{{"type":"event","sequence":7,"eventId":"e","widensAccess":null,"event":{payload}}}"#
            )
        );
        let frame = ServerMessage::Event {
            sequence: 8,
            event_id: None,
            widens_access: None,
            event: Payload::Raw(&event),
        };
        let written = serde_json::to_string(&frame).unwrap();
        assert!(written.contains(r#""eventId":null"#));
        assert!(written.contains(r#""widensAccess":null"#));
    }

    #[test]
    fn activity_parses() {
        let frame: ClientMessage = serde_json::from_str(r#"{"type":"activity"}"#).unwrap();
        assert!(matches!(frame, ClientMessage::Activity));
    }

    #[test]
    fn attention_parses() {
        let frame: ClientMessage = serde_json::from_str(r#"{"type":"attending"}"#).unwrap();
        assert!(matches!(frame, ClientMessage::Attending));
        let frame: ClientMessage = serde_json::from_str(r#"{"type":"stoppedAttending"}"#).unwrap();
        assert!(matches!(frame, ClientMessage::StoppedAttending));
    }

    #[test]
    fn typing_parses() {
        let channel = "0199b6a1-0000-7000-8000-000000000001";
        let frame: ClientMessage =
            serde_json::from_str(&format!(r#"{{"type":"typing","channelId":"{channel}"}}"#))
                .unwrap();
        assert!(
            matches!(frame, ClientMessage::Typing { channel_id } if channel_id.0.to_string() == channel)
        );
        let frame: ClientMessage = serde_json::from_str(&format!(
            r#"{{"type":"stoppedTyping","channelId":"{channel}"}}"#
        ))
        .unwrap();
        assert!(matches!(frame, ClientMessage::StoppedTyping { .. }));
    }

    #[test]
    fn ready_says_what_the_replay_vouches_for_and_caught_up_ends_it() {
        let user = aspen_app::UserId::new();
        let since = chrono::DateTime::parse_from_rfc3339("2026-10-29T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let ready = ServerMessage::Ready {
            user_id: user,
            resumed: false,
            replay_complete: true,
            replayed_since: None,
            catch_up_follows: true,
            web_client_build: None,
            server_time: since,
            plugin_catalogue: Some("0f".into()),
        };
        assert_eq!(
            serde_json::to_string(&ready).unwrap(),
            format!(
                r#"{{"type":"ready","userId":"{}","resumed":false,"replayComplete":true,"replayedSince":null,"catchUpFollows":true,"webClientBuild":null,"serverTime":"2026-10-29T12:00:00Z","pluginCatalogue":"0f"}}"#,
                user.0
            )
        );
        let short = ServerMessage::Ready {
            user_id: user,
            resumed: false,
            replay_complete: false,
            replayed_since: Some(since),
            catch_up_follows: true,
            web_client_build: None,
            server_time: since + chrono::Duration::milliseconds(61_250),
            plugin_catalogue: None,
        };
        let json: serde_json::Value = serde_json::to_value(&short).unwrap();
        assert_eq!(json["replayComplete"], false);
        assert_eq!(json["replayedSince"], "2026-10-29T12:00:00Z");
        assert_eq!(json["serverTime"], "2026-10-29T12:01:01.250Z");
        assert_eq!(
            serde_json::to_string(&ServerMessage::CaughtUp).unwrap(),
            r#"{"type":"caughtUp"}"#
        );
    }

    #[test]
    fn ephemeral_frames_carry_no_sequence() {
        let payload = r#"{"type":"typing","channelId":"c","userId":"u","typing":true}"#;
        let event = RawValue::from_string(payload.into()).unwrap();
        let frame = ServerMessage::Ephemeral {
            event: Payload::Raw(&event),
        };
        assert_eq!(
            serde_json::to_string(&frame).unwrap(),
            format!(r#"{{"type":"ephemeral","event":{payload}}}"#)
        );
    }

    #[test]
    fn unknown_message_types_are_rejected() {
        assert!(serde_json::from_str::<ClientMessage>(r#"{"type":"hello"}"#).is_err());
        assert!(serde_json::from_str::<ClientMessage>(r#"{"sessionToken":"abc"}"#).is_err());
    }
}
