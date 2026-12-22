use super::*;
use crate::mana::ChannelMana;
use crate::net::stream::Incoming;
use crate::net::{
    ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, Request, Response, Session,
    SessionStore, UnrecordedSession,
};
use crate::store::{HeldPlace, Missing};
use crate::testing::{
    Connection, Script, Scripted, ScriptedTransport, Solved, TestRuntime, json, path, problem,
    record, record_json,
};
use aspen_client_api::{HeldMessageId, Included};
use aspen_wire::event_stream::ClientMessage;
use aspen_wire::message_enum::Community;
use aspen_wire::message_enum::server_event::CommunityEvent;
use aspen_wire::user::PresenceOverride;
use futures::executor::LocalPool;
use futures::task::LocalSpawnExt;
use serde_json::{Value, json};
use std::cell::Cell;

const ORIGIN: &str = "https://chat.example.org";
/// 2027-01-15T08:00:00Z, which every `ready` here names as the server's time too.
const NOW: i64 = 1_800_000_000_000;
const SERVER_TIME: &str = "2027-01-15T08:00:00Z";
const ME: &str = "11111111-1111-7111-8111-000000000001";
const AUTHOR: &str = "11111111-1111-7111-8111-000000000002";
const CHANNEL: &str = "aaaaaaaa-aaaa-7aaa-8aaa-000000000001";
const COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-000000000009";

/// What the views were told, in order.
#[derive(Default)]
struct Heard {
    statuses: RefCell<Vec<Status>>,
    arrived: RefCell<Vec<(MessageId, bool)>>,
    topics: RefCell<Vec<Topic>>,
}

impl SyncListener for Heard {
    fn changed(&self, topics: &[Topic]) {
        self.topics.borrow_mut().extend_from_slice(topics);
    }

    fn status(&self, status: Status) {
        self.statuses.borrow_mut().push(status);
    }

    fn arrived(&self, message: &Message, notifies: bool) {
        self.arrived.borrow_mut().push((message.id, notifies));
    }
}

struct Harness {
    sync: Sync,
    pool: LocalPool,
    script: Rc<Script>,
    runtime: Rc<TestRuntime>,
    heard: Rc<Heard>,
    connector: Rc<Scripted>,
}

impl Harness {
    fn run(&mut self) {
        self.pool.run_until_stalled();
    }

    /// How many requests went to `path`.
    fn asked(&self, path: &str) -> usize {
        self.script
            .paths()
            .iter()
            .filter(|sent| *sent == path)
            .count()
    }

    /// The requests that went to `path`, in the order answered.
    fn requests(&self, to: &str) -> Vec<Request> {
        self.script
            .sent
            .borrow()
            .iter()
            .filter(|request| path(request) == to)
            .cloned()
            .collect()
    }

    /// What this client told the stream on its latest connection, past identifying itself.
    fn told(&self) -> Vec<ClientMessage> {
        told(&self.connector)
    }

    /// Forgets what the latest connection was told so far.
    fn forget_told(&self) {
        forget_told(&self.connector);
    }

    /// Advances the device's clock by `ms`, then ends the waits `wait` long and lets what they
    /// held run.
    fn pass(&mut self, ms: i64, wait: Duration) {
        self.runtime.now.set(self.runtime.now.get() + ms);
        assert!(self.runtime.end_waits(wait) > 0, "nothing waited {wait:?}");
        self.run();
    }

    /// Lets the change an event just told of be committed, which ends the wait of whatever is
    /// read because of the event.
    fn commit(&mut self) {
        self.pass(500, COMMIT_ALLOWANCE);
    }
}

/// What a client told the stream on its latest connection through `connector`, past
/// identifying itself.
fn told(connector: &Scripted) -> Vec<ClientMessage> {
    let connections = connector.sent.borrow();
    let Some(latest) = connections.last() else {
        return Vec::new();
    };
    latest
        .0
        .borrow()
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .filter(|told| !matches!(told, ClientMessage::Identify { .. }))
        .collect()
}

/// Forgets what the latest connection through `connector` was told so far.
fn forget_told(connector: &Scripted) {
    if let Some(latest) = connector.sent.borrow().last() {
        latest.0.borrow_mut().clear();
    }
}

/// A sync signed in as `ME` whose requests `respond` answers first, falling back on a
/// deployment where the caller has nothing, and whose stream connections hear `connections`.
/// Waits never end, so a retry or a reconnect is noted and goes no further.
fn harness(
    respond: impl Fn(&Request) -> Option<Response> + 'static,
    connections: Vec<Connection>,
) -> Harness {
    let script = Script::new(move |request| respond(request).unwrap_or_else(|| empty(request)));
    let runtime = TestRuntime::new(NOW, 1.0);
    runtime.waits_end.set(false);
    let sessions = MemorySessionStore::default();
    sessions.save(&Session {
        user_id: serde_json::from_value(json!(ME)).unwrap(),
        refresh_token: "refresh".into(),
        session_token: "token".into(),
        session_token_expires: "2030-01-01T00:00:00Z".into(),
        two_factor_enrollment_required: false,
        email_verification_required: false,
        server: None,
    });
    let client = Client::new(ClientOptions {
        base_url: ORIGIN.into(),
        loopback_plain_text: false,
        transport: Rc::new(ScriptedTransport(Rc::clone(&script))),
        runtime: Rc::clone(&runtime) as Rc<dyn Runtime>,
        sessions: Box::new(sessions),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(Solved(None)),
    })
    .unwrap();
    let pool = LocalPool::new();
    let spawner = pool.spawner();
    let spawn: Spawn = Rc::new(move |work| spawner.spawn_local(work).unwrap());
    let connector = Scripted::new(connections);
    let sync = Sync::new(
        client,
        Rc::clone(&runtime) as Rc<dyn Runtime>,
        Rc::clone(&connector) as Rc<dyn crate::net::stream::Connector>,
        spawn,
        Rc::new(crate::net::MemoryStorage::default()),
    )
    .unwrap();
    let heard = Rc::new(Heard::default());
    sync.listen(Rc::clone(&heard) as Rc<dyn SyncListener>);
    Harness {
        sync,
        pool,
        script,
        runtime,
        heard,
        connector,
    }
}

/// A sync gone live on a connection that heard `frames` after its replay, and stays open.
fn live(
    respond: impl Fn(&Request) -> Option<Response> + 'static,
    frames: Vec<Incoming>,
) -> Harness {
    let mut heard = vec![ready(true, None), caught_up()];
    heard.extend(frames);
    let mut h = harness(respond, vec![Connection::open(heard)]);
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live, "{:?}", h.sync.last_error());
    h
}

/// A deployment where the caller belongs to nothing, follows nothing, holds nothing back, sees
/// no one's presence, and blocks no one, with the built-in limits; it has no admin read to give, and no plugins, and
/// takes no part in federation.
fn empty(request: &Request) -> Response {
    match path(request).as_str() {
        "/api/v1/deployment" => json(
            200,
            json!({
                "displayName": "Gardeners", "icon": null, "webClientUrl": ORIGIN,
                "limits": aspen_wire::limits::LIMITS,
            }),
        ),
        "/api/v1/users/@me" => json(200, record_json("user", json!({ "id": ME }))),
        "/api/v1/users/@me/communities" | "/api/v1/users/@me/blocks" => {
            json(200, json!({ "data": [], "included": {} }))
        }
        "/api/v1/users/@me/dms" => json(
            200,
            json!({ "data": [], "included": {}, "nextCursor": null }),
        ),
        "/api/v1/users/@me/thread-follows" | "/api/v1/users/statuses" => {
            json(200, json!({ "data": [] }))
        }
        "/api/v1/users/@me/preferences" => json(200, json!({ "values": {}, "updatedAt": null })),
        "/api/v1/auth/methods" => methods(None),
        _ => problem(404, "notFound"),
    }
}

/// What `GET /auth/methods` says, naming the deployment `domain` among deployments.
fn methods(domain: Option<&str>) -> Response {
    json(
        200,
        json!({
            "federationDomain": domain, "identityProviders": [], "passkeys": null,
            "protocol": { "version": 1, "minimum": 1 }, "push": null,
            "registrationInviteRequired": false,
            "software": { "name": "aspen", "version": "1" }, "twoFactorRequired": false,
        }),
    )
}

/// A `ready` for a first connection, its replay whole unless `complete` is false, begun at
/// `replayed_since` when that is given.
fn ready(complete: bool, replayed_since: Option<&str>) -> Incoming {
    Incoming::Text(
        json!({
            "type": "ready", "userId": ME, "resumed": false, "replayComplete": complete,
            "replayedSince": replayed_since, "catchUpFollows": true, "webClientBuild": null,
            "serverTime": SERVER_TIME,
        })
        .to_string(),
    )
}

fn caught_up() -> Incoming {
    Incoming::Text(json!({ "type": "caughtUp" }).to_string())
}

fn event(sequence: u64, event: impl serde::Serialize) -> Incoming {
    Incoming::Text(
        json!({
            "type": "event", "sequence": sequence, "eventId": format!("e{sequence}"),
            "widensAccess": null, "event": event,
        })
        .to_string(),
    )
}

/// The caller's name changed: an update event names what changed alone.
fn renamed() -> Value {
    json!({ "serverEvent": "user", "type": "update", "id": ME, "name": "renamed" })
}

fn community_created() -> ServerEvent {
    ServerEvent::Community(CommunityEvent::Create(record::<Community>(
        "community",
        json!({ "id": COMMUNITY, "name": "Arrived" }),
    )))
}

fn message_record(id: &str, timestamp: &str) -> Value {
    record_json(
        "message",
        json!({ "id": id, "channelId": CHANNEL, "author": AUTHOR, "timestamp": timestamp }),
    )
}

fn message_created(id: &str, timestamp: &str) -> ServerEvent {
    ServerEvent::Message(MessageEvent::Create(
        serde_json::from_value(message_record(id, timestamp)).unwrap(),
    ))
}

fn community_id() -> CommunityId {
    serde_json::from_value(json!(COMMUNITY)).unwrap()
}

fn channel_id() -> ChannelId {
    serde_json::from_value(json!(CHANNEL)).unwrap()
}

#[test]
fn a_bootstrap_installs_what_it_read_then_the_replay_takes_it_live() {
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![ready(true, None), caught_up()])],
    );
    h.sync.start();
    h.run();
    // The stream connects beside the bootstrap and has caught up by the time it is installed.
    assert_eq!(
        *h.heard.statuses.borrow(),
        vec![Status::Bootstrapping, Status::Live]
    );
    assert_eq!(h.connector.sent.borrow().len(), 1);
    assert_eq!(
        h.sync.store().me().map(|me| me.id.0.to_string()),
        Some(ME.to_owned())
    );
    for read in [
        "/api/v1/users/@me",
        "/api/v1/users/@me/communities",
        "/api/v1/users/@me/dms",
        "/api/v1/users/@me/admin",
        "/api/v1/users/@me/blocks",
        "/api/v1/users/@me/thread-follows",
        "/api/v1/deployment",
        "/api/v1/auth/methods",
    ] {
        assert_eq!(h.asked(read), 1, "{read}");
    }
}

#[test]
fn an_older_deployments_ready_goes_live_with_no_caught_up_and_no_clock() {
    // A deployment from before `replayComplete`, `catchUpFollows`, and `serverTime` writes no
    // `caughtUp`: waiting for one would never go live.
    let older = json!({ "type": "ready", "userId": ME, "resumed": false }).to_string();
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![Incoming::Text(older)])],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    assert_eq!(h.asked("/api/v1/users/@me"), 1);
    assert!(h.sync.client().clock().heard());
}

#[test]
fn a_ready_that_promises_a_caught_up_is_not_live_until_it_comes() {
    let mut h = harness(|_| None, vec![Connection::open(vec![ready(true, None)])]);
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Connecting);
}

/// Two changes of the caller's name: what a replay tells on its way to what the store holds.
fn replaying() -> Vec<Incoming> {
    let earlier =
        json!({ "serverEvent": "user", "type": "update", "id": ME, "name": "since changed" });
    vec![ready(true, None), event(1, earlier), event(2, renamed())]
}

#[test]
fn a_replay_under_way_shows_nothing_of_what_it_tells() {
    let name = |h: &Harness| {
        h.sync
            .store()
            .me()
            .map(|me| crate::identity::username(me).to_owned())
    };
    let mut held = harness(|_| None, vec![Connection::open(Vec::new())]);
    held.sync.start();
    held.run();
    let before = name(&held);
    assert!(before.is_some());

    let mut h = harness(|_| None, vec![Connection::open(replaying())]);
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Connecting);
    assert_eq!(name(&h), before);

    let mut frames = replaying();
    frames.push(caught_up());
    let mut h = harness(|_| None, vec![Connection::open(frames)]);
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    assert_eq!(name(&h).as_deref(), Some("renamed"));
}

#[test]
fn what_a_replay_told_before_its_connection_was_lost_is_applied() {
    // The next connection resumes after these events, so nothing tells of them again.
    let mut h = harness(|_| None, vec![Connection::ending(replaying())]);
    h.sync.start();
    h.run();
    assert_ne!(h.sync.status(), Status::Live);
    assert_eq!(
        h.sync.store().me().map(crate::identity::username),
        Some("renamed")
    );
}

#[test]
fn a_replay_that_may_lack_events_reads_again_and_holds_what_arrives_meanwhile() {
    // The connection is made while the first read is in flight, and the rename arrives before
    // the second read's answer, which was read before it: applied at once, or released between
    // the two reads, the read's older name would be laid over it.
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![
            ready(false, None),
            event(1, renamed()),
            event(2, community_created()),
            caught_up(),
        ])],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.asked("/api/v1/users/@me"), 2);
    assert_eq!(
        h.sync.store().me().map(crate::identity::username),
        Some("renamed")
    );
    assert!(h.sync.store().community(community_id()).is_some());
    assert_eq!(h.sync.status(), Status::Live);
    // The second read is part of the bootstrap, which nothing was shown from before it.
    assert_eq!(
        *h.heard.statuses.borrow(),
        vec![Status::Bootstrapping, Status::Live]
    );
}

#[test]
fn a_first_bootstrap_takes_the_profile_and_sign_in_ways_read_just_before_and_a_resync_reads_them() {
    let first = |since: Duration| {
        let mut h = harness(
            |_| None,
            vec![
                Connection::ending(vec![ready(true, None), caught_up()]),
                Connection::open(vec![ready(false, None), caught_up()]),
            ],
        );
        // As the sign-in screen reads them.
        let client = h.sync.client().clone();
        assert!(h.pool.run_until(client.deployment_profile()).is_ok());
        assert!(h.pool.run_until(client.auth_methods()).is_ok());
        h.runtime
            .now
            .set(h.runtime.now.get() + since.as_millis() as i64);
        h.sync.start();
        h.run();
        assert_eq!(h.sync.status(), Status::Reconnecting);
        let asked = (
            h.asked("/api/v1/deployment"),
            h.asked("/api/v1/auth/methods"),
        );
        (h, asked)
    };
    let (_, asked) = first(SIGN_IN_ANSWER_AGE - Duration::from_millis(1));
    assert_eq!(asked, (1, 1));
    let (mut h, asked) = first(SIGN_IN_ANSWER_AGE);
    assert_eq!(asked, (2, 2));
    // The connection made again could not replay all it missed: everything is read again.
    for wait in h.runtime.waiting() {
        h.runtime.end_waits(wait);
    }
    h.run();
    assert!(h.heard.statuses.borrow().contains(&Status::Resyncing));
    assert_eq!(h.sync.status(), Status::Live);
    assert_eq!(h.asked("/api/v1/deployment"), 3);
    assert_eq!(h.asked("/api/v1/auth/methods"), 3);
}

#[test]
fn a_replay_begun_after_the_bootstrap_reads_again_and_one_begun_before_does_not() {
    let reads = |replayed_since: &str| {
        let mut h = harness(
            |_| None,
            vec![Connection::open(vec![
                ready(true, Some(replayed_since)),
                caught_up(),
            ])],
        );
        h.sync.start();
        h.run();
        assert_eq!(h.sync.status(), Status::Live);
        h.asked("/api/v1/users/@me")
    };
    // The bootstrap began at `SERVER_TIME`. The clock's slack takes a replay begun up to five
    // seconds before it as begun after it, since the offset that places it is late.
    assert_eq!(reads("2027-01-15T07:59:30Z"), 1);
    assert_eq!(reads("2027-01-15T07:59:56Z"), 2);
    assert_eq!(reads("2027-01-15T08:00:10Z"), 2);
}

#[test]
fn a_bootstrap_refused_while_busy_retries_no_sooner_than_asked() {
    let mut h = harness(
        |request| {
            (path(request) == "/api/v1/users/@me").then(|| {
                let mut busy = problem(503, "serverBusy");
                busy.headers.push(("retry-after".into(), "30".into()));
                busy
            })
        },
        // Open, so that the stream's own reconnect waits are not among those slept.
        vec![Connection::open(vec![])],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Failed);
    assert_eq!(
        h.sync
            .last_error()
            .and_then(|error| error.problem().map(|problem| problem.status)),
        Some(503)
    );
    // Twice the thirty seconds asked at the far end of the spread (`random` is 1), which is
    // longer than the first reconnect wait.
    assert_eq!(*h.runtime.slept.borrow(), vec![Duration::from_secs(60)]);
}

#[test]
fn a_bootstrap_refused_for_a_reason_that_will_not_pass_waits_for_the_person() {
    let mut h = harness(
        |request| (path(request) == "/api/v1/users/@me").then(|| problem(403, "forbidden")),
        // Open, so that the stream's own reconnect waits are not among those slept.
        vec![Connection::open(vec![])],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Failed);
    assert!(h.runtime.slept.borrow().is_empty());
    // The stream was connected beside the bootstrap, and nothing it tells could be applied over
    // what failed to be read.
    assert_eq!(h.connector.sent.borrow().len(), 1);
    assert_eq!(h.sync.0.stream.status(), crate::net::stream::Status::Closed);
}

#[test]
fn only_messages_from_after_the_bootstrap_are_told_of_as_arrivals() {
    const OLD: &str = "01900000-0000-7000-8000-000000000001";
    const NEW: &str = "01900000-0000-7000-8000-000000000002";
    // They arrive while the bootstrap reads, beside which the stream connects.
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![
            ready(true, None),
            caught_up(),
            event(1, message_created(OLD, "2027-01-15T07:00:00Z")),
            event(2, message_created(NEW, "2027-01-15T08:00:01Z")),
        ])],
    );
    h.sync.start();
    h.run();
    let told: Vec<String> = h
        .heard
        .arrived
        .borrow()
        .iter()
        .map(|(id, _)| id.0.to_string())
        .collect();
    assert_eq!(told, vec![NEW.to_owned()]);
}

/// A deployment answering each read of the channel's messages with the messages `page` names
/// for its anchor (`before`, `after`, or `around`, with the id given; `None` for the latest),
/// and `ends` as its `moreBefore` and `moreAfter`, or neither where `ends` is `None`, as a
/// deployment that does not say answers.
fn paged(
    page: impl Fn(Option<(&str, &str)>) -> Vec<usize> + 'static,
    ends: Option<(bool, bool)>,
) -> impl Fn(&Request) -> Option<Response> + 'static {
    let messages = format!("/api/v1/channels/{CHANNEL}/messages");
    move |request| {
        if path(request) != messages {
            return None;
        }
        let url = url::Url::parse(&request.url).unwrap();
        let anchor = url
            .query_pairs()
            .find(|(name, _)| ["before", "after", "around"].contains(&name.as_ref()))
            .map(|(name, value)| (name.into_owned(), value.into_owned()));
        let data: Vec<Value> = page(anchor.as_ref().map(|(n, v)| (n.as_str(), v.as_str())))
            .into_iter()
            .map(|n| message_record(&message_at(n), "2027-01-15T07:00:00Z"))
            .collect();
        let mut read = json!({ "data": data, "included": {} });
        if let Some((before, after)) = ends {
            read["moreBefore"] = json!(before);
            read["moreAfter"] = json!(after);
        }
        Some(json(200, read))
    }
}

fn window_ends(h: &Harness) -> (bool, bool) {
    let store = h.sync.store();
    let window = store.messages(channel_id()).expect("a window");
    (window.has_older, window.at_latest)
}

#[test]
fn a_window_read_ends_where_the_deployment_says() {
    // A full page that reaches the channel's first message has nothing before it.
    let full = HISTORY_PAGE_SIZE as usize;
    let mut h = live(
        paged(move |_| (1..=full).collect(), Some((false, false))),
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    assert_eq!(window_ends(&h), (false, true));

    // A short page around a message may still have more on either side.
    let mut h = live(paged(|_| vec![9, 10, 11], Some((true, true))), vec![]);
    let around = nth_message(10);
    assert!(
        h.pool
            .run_until(h.sync.load_around(channel_id(), around))
            .is_ok()
    );
    assert_eq!(window_ends(&h), (true, false));
}

#[test]
fn a_window_read_from_a_deployment_that_does_not_say_its_ends_goes_by_its_length() {
    let full = MESSAGE_PAGE_SIZE as usize;
    let mut h = live(paged(move |_| (1..=full).collect(), None), vec![]);
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    assert_eq!(window_ends(&h), (true, true), "a full page means more");

    let mut h = live(paged(|_| (1..=3).collect(), None), vec![]);
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    assert_eq!(window_ends(&h), (false, true), "a short page is the first");

    // Around a message, each side is judged by what came back on it.
    let radius = MESSAGE_AROUND_RADIUS as usize;
    let anchor = 1000;
    let around = |older: usize, newer: usize| {
        paged(
            move |read| match read {
                Some(("around", _)) => (anchor - older..=anchor + newer).collect(),
                Some(("before", _)) => (anchor - older - 5..anchor - older).collect(),
                Some(("after", _)) => (anchor + newer + 1..=anchor + newer + 3).collect(),
                _ => Vec::new(),
            },
            None,
        )
    };
    let mut h = live(around(2, 2), vec![]);
    let load = h.sync.load_around(channel_id(), nth_message(anchor));
    assert!(h.pool.run_until(load).is_ok());
    assert_eq!(window_ends(&h), (false, true), "short sides are the ends");

    // Full sides have more; then a short page newer reaches the latest, and a short page older
    // the first.
    let mut h = live(around(radius, radius), vec![]);
    let load = h.sync.load_around(channel_id(), nth_message(anchor));
    assert!(h.pool.run_until(load).is_ok());
    assert_eq!(window_ends(&h), (true, false), "full sides have more");
    assert!(h.pool.run_until(h.sync.load_newer(channel_id())).is_ok());
    assert_eq!(
        window_ends(&h),
        (true, true),
        "a short page newer is the latest"
    );
    assert!(
        h.pool
            .run_until(h.sync.load_older(channel_id(), None))
            .is_ok()
    );
    assert_eq!(
        window_ends(&h),
        (false, true),
        "a short page older is the first"
    );
}

/// A page read before the stream's first connection is answered as the last minute is replayed,
/// which reaches further back than the window does: the window stays what was read, oldest first,
/// and what is before it is still there to read.
#[test]
fn a_replay_reaching_before_the_window_leaves_the_page_being_read_in_order() {
    let replayed = Rc::new(RefCell::new(None::<Sync>));
    let replaying = Rc::clone(&replayed);
    let mut h = live(
        paged(
            move |read| match read {
                Some(("before", _)) => {
                    if let Some(sync) = replaying.take() {
                        for n in 41..=200 {
                            sync.on_event(message_created(&message_at(n), "2027-01-15T07:00:00Z"));
                        }
                    }
                    (101..=150).collect()
                }
                _ => (151..=200).collect(),
            },
            Some((true, false)),
        ),
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    *replayed.borrow_mut() = Some(h.sync.clone());
    assert!(
        h.pool
            .run_until(h.sync.load_older(channel_id(), None))
            .is_ok()
    );
    assert!(replayed.borrow().is_none(), "the replay came meanwhile");
    let ids = h.sync.store().messages(channel_id()).unwrap().ids.clone();
    let expected: Vec<MessageId> = (101..=200).map(nth_message).collect();
    assert_eq!(ids, expected);
    assert_eq!(window_ends(&h), (true, true));
}

/// Answers reads of the channel's messages as one holding the first `newest` does, which says
/// nothing of what lies past a page.
fn history(newest: Rc<Cell<usize>>) -> impl Fn(&Request) -> Option<Response> + 'static {
    paged(
        move |read| {
            let newest = newest.get();
            let at = |id: &str| id[id.len() - 12..].parse::<usize>().unwrap();
            let radius = MESSAGE_AROUND_RADIUS as usize;
            let (first, last) = match read {
                Some(("around", id)) => (at(id) - radius, at(id) + radius),
                Some(("before", id)) => (at(id) - HISTORY_PAGE_SIZE as usize, at(id) - 1),
                _ => (newest + 1 - MESSAGE_PAGE_SIZE as usize, newest),
            };
            (first..=last.min(newest)).collect()
        },
        None,
    )
}

fn window_ids(h: &Harness) -> Option<Vec<MessageId>> {
    let store = h.sync.store();
    store
        .messages(channel_id())
        .map(|window| window.ids.clone())
}

fn nth_messages(numbers: std::ops::RangeInclusive<usize>) -> Option<Vec<MessageId>> {
    Some(numbers.map(nth_message).collect())
}

#[test]
fn a_bootstrap_brings_the_window_of_a_view_that_keeps_its_place() {
    let newest = Rc::new(Cell::new(200));
    let mut h = live(history(Rc::clone(&newest)), vec![]);
    let watched = Watched::default();
    h.sync.keep_place(channel_id(), &watched);
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    assert_eq!(window_ids(&h), nth_messages(151..=200));

    // Near the latest, or not yet laid out, a view goes on at the latest.
    for newer in [None, Some(24)] {
        watched.set(newer.map(|newer| nth_message(newest.get() - newer)));
        newest.set(newest.get() + 10);
        h.sync.resync();
        h.run();
        assert_eq!(
            window_ids(&h),
            nth_messages(newest.get() - 49..=newest.get())
        );
        assert_eq!(window_ends(&h), (true, true));
    }

    // Further back it stays where its reader is, though the window reached the latest.
    for seen in [newest.get() - 25, newest.get() - 45] {
        watched.set(Some(nth_message(seen)));
        h.sync.resync();
        h.run();
        assert_eq!(window_ids(&h), nth_messages(seen - 25..=seen + 25));
    }
    assert_eq!(window_ends(&h), (true, false));

    // A window no view shows is let go.
    drop(watched);
    h.sync.resync();
    h.run();
    assert_eq!(window_ids(&h), None);
    assert_eq!(h.sync.status(), Status::Live);
}

#[test]
fn a_window_that_cannot_be_read_with_a_bootstrap_is_left_to_its_view() {
    let refused = Rc::new(Cell::new(false));
    let refusing = Rc::clone(&refused);
    let answer = history(Rc::new(Cell::new(200)));
    let mut h = live(
        move |request| {
            let messages = format!("/api/v1/channels/{CHANNEL}/messages");
            if refusing.get() && path(request) == messages {
                return Some(problem(403, "forbidden"));
            }
            answer(request)
        },
        vec![],
    );
    let watched = Watched::default();
    h.sync.keep_place(channel_id(), &watched);
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    refused.set(true);
    h.sync.resync();
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    assert_eq!(window_ids(&h), None);
}

fn window_reads(h: &Harness) -> usize {
    h.asked(&format!("/api/v1/channels/{CHANNEL}/messages"))
}

#[test]
fn a_place_expected_while_the_bootstrap_reads_is_read_with_it_and_opened_with_no_read() {
    let mut h = harness(
        history(Rc::new(Cell::new(200))),
        vec![Connection::open(vec![ready(true, None), caught_up()])],
    );
    h.sync.start();
    h.sync.expect_place(channel_id());
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    // No view asked for it: the bootstrap read it.
    assert_eq!(window_reads(&h), 1);
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 1);
    assert_eq!(window_ids(&h), nth_messages(151..=200));
    // Nothing is expected once the bootstrap is installed: the view reads for itself.
    h.sync
        .expect_place(serde_json::from_value(json!(channel_at(2))).unwrap());
    assert!(h.sync.0.state.borrow().expected_places.is_none());
}

#[test]
fn a_bootstrap_reads_the_windows_of_no_more_places_than_expected_places_max() {
    let mut h = harness(|_| None, vec![Connection::open(vec![])]);
    h.sync.start();
    for n in 1..=EXPECTED_PLACES_MAX + 2 {
        h.sync
            .expect_place(serde_json::from_value(json!(channel_at(n))).unwrap());
    }
    h.sync.expect_place(channel_id());
    h.run();
    let read: Vec<usize> = (1..=EXPECTED_PLACES_MAX + 2)
        .map(|n| h.asked(&format!("/api/v1/channels/{}/messages", channel_at(n))))
        .collect();
    let mut expected = vec![1; EXPECTED_PLACES_MAX];
    expected.extend([0, 0]);
    assert_eq!(read, expected);
}

#[test]
fn a_view_opening_a_window_held_at_the_latest_while_live_shows_it_with_no_read() {
    let mut h = live(history(Rc::new(Cell::new(200))), vec![]);
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 1, "nothing is held: it is read");
    h.sync
        .on_event(message_created(&message_at(201), "2027-01-15T07:00:00Z"));
    h.run();
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 1);
    assert_eq!(window_ids(&h), nth_messages(151..=201));
}

#[test]
fn a_window_short_of_the_latest_or_let_go_by_a_bootstrap_is_read_when_a_view_opens_it() {
    let mut h = live(history(Rc::new(Cell::new(200))), vec![]);
    assert!(
        h.pool
            .run_until(h.sync.load_around(channel_id(), nth_message(100)))
            .is_ok()
    );
    assert!(!window_ends(&h).1, "short of the latest");
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 2);
    assert!(window_ends(&h).1);

    // A resync, which a gap the stream could not replay starts, lets a window no view keeps go.
    h.sync.resync();
    h.run();
    assert_eq!(window_ids(&h), None);
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 3);
}

#[test]
fn a_window_held_while_the_stream_reconnects_is_shown_as_held_until_a_gap_is_read_again() {
    let mut h = harness(
        history(Rc::new(Cell::new(200))),
        vec![
            Connection::ending(vec![ready(true, None), caught_up()]),
            Connection::open(vec![ready(false, None), caught_up()]),
        ],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Reconnecting);
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(
        window_reads(&h),
        1,
        "what it missed is replayed or read again"
    );

    // The new connection's replay may lack some of what was missed: everything is read again,
    // which lets the window go, and a view opening it then reads it.
    for wait in h.runtime.waiting() {
        h.runtime.end_waits(wait);
    }
    h.run();
    assert!(h.heard.statuses.borrow().contains(&Status::Resyncing));
    assert_eq!(h.sync.status(), Status::Live);
    assert_eq!(window_ids(&h), None);
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 2);
}

#[test]
fn a_window_held_while_the_replay_arrives_is_shown_as_held_and_takes_the_replay_in() {
    let mut h = harness(
        history(Rc::new(Cell::new(200))),
        vec![Connection::open(vec![
            ready(true, None),
            event(1, message_created(&message_at(201), "2027-01-15T07:00:00Z")),
        ])],
    );
    let read = (151..=200)
        .map(|n| serde_json::from_value(message_record(&message_at(n), "2027-01-15T06:00:00Z")))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Connecting);
    h.sync
        .write(|store| store.replace_window(channel_id(), read, true, true, None));
    let opened = h.sync.open_latest(channel_id());
    assert!(h.pool.run_until(opened).is_ok());
    assert_eq!(window_reads(&h), 0);
    assert_eq!(window_ids(&h), nth_messages(151..=200));
    h.sync.on_caught_up();
    assert_eq!(window_ids(&h), nth_messages(151..=201));
}

#[test]
fn a_window_held_by_a_sync_whose_bootstrap_failed_is_read_when_a_view_opens_it() {
    let failing = Rc::new(Cell::new(false));
    let fails = Rc::clone(&failing);
    let answer = history(Rc::new(Cell::new(200)));
    let mut h = live(
        move |request| {
            if fails.get() && path(request) == "/api/v1/users/@me" {
                return Some(problem(500, "internal"));
            }
            answer(request)
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    failing.set(true);
    h.sync.resync();
    h.run();
    assert_eq!(h.sync.status(), Status::Failed);
    assert_eq!(
        window_ends(&h),
        (true, true),
        "a failed read lets nothing go"
    );
    assert!(h.pool.run_until(h.sync.open_latest(channel_id())).is_ok());
    assert_eq!(window_reads(&h), 2);
}

/// A page older than the window is answered once everything was read again, by when the window
/// begins elsewhere: put before it, the page would leave out what lies between.
#[test]
fn a_page_asked_for_before_a_bootstrap_is_not_put_by_the_window_it_brought() {
    let bootstrapping = Rc::new(RefCell::new(None::<Sync>));
    let sync = Rc::clone(&bootstrapping);
    let answer = history(Rc::new(Cell::new(200)));
    let mut h = live(
        move |request| {
            if request.url.contains("before=")
                && let Some(sync) = sync.take()
            {
                let me = serde_json::from_value(record_json("user", json!({ "id": ME }))).unwrap();
                let fresh = (251..=300)
                    .map(|n| message_record(&message_at(n), "2027-01-15T07:00:00Z"))
                    .map(|message| serde_json::from_value(message).unwrap())
                    .collect();
                sync.write(|store| {
                    store.bootstrap(me, Vec::new(), Default::default(), None);
                    store.replace_window(channel_id(), fresh, true, true, None);
                });
            }
            answer(request)
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    *bootstrapping.borrow_mut() = Some(h.sync.clone());
    let older = h.sync.load_older(channel_id(), None);
    assert!(h.pool.run_until(older).is_ok());
    assert!(
        bootstrapping.borrow().is_none(),
        "everything was read again meanwhile"
    );
    assert_eq!(window_ids(&h), nth_messages(251..=300));
}

#[test]
fn a_window_asked_for_twice_together_is_read_once() {
    let messages = format!("/api/v1/channels/{CHANNEL}/messages");
    let answered = messages.clone();
    let mut h = harness(
        move |request| {
            (path(request) == answered).then(|| {
                json(
                    200,
                    json!({
                        "data": [message_record(
                            "01900000-0000-7000-8000-000000000003",
                            "2027-01-15T07:00:00Z",
                        )],
                        "included": {}, "moreBefore": false, "moreAfter": false,
                    }),
                )
            })
        },
        vec![Connection::open(vec![ready(true, None), caught_up()])],
    );
    h.sync.start();
    h.run();
    let first = h.sync.load_latest(channel_id());
    let second = h.sync.load_latest(channel_id());
    let both = futures::future::join(first, second);
    let (first, second) = h.pool.run_until(both);
    assert!(first.is_ok() && second.is_ok());
    assert_eq!(h.asked(&messages), 1);
    let window = h
        .sync
        .store()
        .messages(channel_id())
        .map(|window| window.ids.len());
    assert_eq!(window, Some(1));
}

#[test]
fn stopping_forgets_what_is_held_and_a_read_left_behind_writes_nothing() {
    let mut h = harness(|_| None, vec![Connection::open(vec![])]);
    h.sync.start();
    // The bootstrap's reads are in flight when the sync stops.
    h.sync.stop();
    h.run();
    assert_eq!(h.sync.status(), Status::Stopped);
    assert!(h.sync.store().me().is_none());
}

fn ephemeral(event: Value) -> Incoming {
    Incoming::Text(json!({ "type": "ephemeral", "event": event }).to_string())
}

fn channel_n(n: usize) -> ChannelId {
    serde_json::from_value(json!(format!("aaaaaaaa-aaaa-7aaa-8aaa-{n:012x}"))).unwrap()
}

fn user_id(id: &str) -> UserId {
    serde_json::from_value(json!(id)).unwrap()
}

fn typing(user: &str, typing: bool) -> Incoming {
    ephemeral(json!({ "type": "typing", "channelId": CHANNEL, "userId": user, "typing": typing }))
}

fn the_query(request: &Request, name: &str) -> Option<String> {
    url::Url::parse(&request.url)
        .unwrap()
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn body(request: &Request) -> Value {
    serde_json::from_slice(request.body.as_deref().unwrap_or(b"null")).unwrap()
}

const POLL: &str = "b0b0b0b0-b0b0-7b0b-8b0b-000000000001";
const HELD: &str = "4e4e4e4e-4e4e-74e4-84e4-000000000001";
const MESSAGE: &str = "01900000-0000-7000-8000-000000000001";

fn poll_id() -> PollId {
    serde_json::from_value(json!(POLL)).unwrap()
}

fn message_id() -> MessageId {
    serde_json::from_value(json!(MESSAGE)).unwrap()
}

#[test]
fn typing_is_said_at_most_every_refresh_and_stopped_only_where_it_was_said() {
    let h = live(|_| None, vec![]);
    h.forget_told();
    let channel = channel_id();
    h.sync.note_typing(channel);
    h.runtime.now.set(NOW + TYPING_REFRESH_MS - 1);
    h.sync.note_typing(channel);
    h.runtime.now.set(NOW + TYPING_REFRESH_MS);
    h.sync.note_typing(channel);
    h.sync.stop_typing(channel);
    h.sync.stop_typing(channel);
    h.sync.stop_typing(channel_n(2));
    let typing = ClientMessage::Typing {
        channel_id: channel,
    };
    assert_eq!(
        h.told(),
        vec![
            typing.clone(),
            typing,
            ClientMessage::StoppedTyping {
                channel_id: channel
            },
        ]
    );
}

/// The account's preferences as the deployment answers them, with typing notices `on`, written
/// `at`.
fn typing_notices(on: bool, at: &str) -> aspen_client_api::UserPreferences {
    serde_json::from_value(json!({
        "values": { "privacy.typingNotices": on },
        "updatedAt": at,
    }))
    .unwrap()
}

#[test]
fn typing_notices_turned_off_say_the_caller_stopped_and_keep_quiet_until_on() {
    let h = live(|_| None, vec![]);
    h.forget_told();
    let channel = channel_id();
    h.sync.note_typing(channel);
    h.sync
        .install_account_preferences(typing_notices(false, "2027-01-15T07:00:00Z"));
    h.runtime.now.set(NOW + TYPING_REFRESH_MS);
    h.sync.note_typing(channel);
    h.sync
        .install_account_preferences(typing_notices(true, "2027-01-15T08:00:00Z"));
    h.sync.note_typing(channel);
    let typing = ClientMessage::Typing {
        channel_id: channel,
    };
    assert_eq!(
        h.told(),
        vec![
            typing.clone(),
            ClientMessage::StoppedTyping {
                channel_id: channel
            },
            typing,
        ]
    );
}

#[test]
fn typing_notices_follow_the_accounts_preference() {
    let h = live(
        |request| {
            (path(request) == "/api/v1/users/@me/preferences").then(|| {
                preferences(
                    json!({ "privacy.typingNotices": false }),
                    "2027-01-15T07:00:00Z",
                )
            })
        },
        vec![],
    );
    h.forget_told();
    let channel = channel_id();
    h.sync.note_typing(channel);
    assert_eq!(h.told(), vec![], "turned off on another device");
    h.sync
        .install_account_preferences(typing_notices(true, "2027-01-15T08:00:00Z"));
    h.sync.note_typing(channel);
    assert_eq!(
        h.told(),
        vec![ClientMessage::Typing {
            channel_id: channel
        }]
    );
}

#[test]
fn the_channels_shown_are_told_latest_first_up_to_the_limit_until_the_last_view_goes() {
    let h = live(|_| None, vec![]);
    let limit = aspen_wire::limits::LIMITS.viewing_channels as usize;
    let mut views: Vec<Viewing> = (1..=limit + 1)
        .map(|n| h.sync.watch_typing(channel_n(n)))
        .collect();
    let latest_first = |from: usize, to: usize| ClientMessage::Viewing {
        channel_ids: (from..=to).rev().map(channel_n).collect(),
    };
    assert_eq!(h.told().last(), Some(&latest_first(2, limit + 1)));
    // Shown twice, the newest stays shown until both let go.
    let again = h.sync.watch_typing(channel_n(limit + 1));
    views.pop();
    assert_eq!(h.told().last(), Some(&latest_first(2, limit + 1)));
    drop(again);
    assert_eq!(h.told().last(), Some(&latest_first(1, limit)));
}

#[test]
fn the_channels_shown_outlast_a_stop_and_are_told_to_each_new_connection() {
    let mut h = harness(
        |_| None,
        vec![
            Connection::open(vec![ready(true, None), caught_up()]),
            Connection::open(vec![ready(true, None), caught_up()]),
        ],
    );
    let _shown = h.sync.watch_typing(channel_id());
    let shown = ClientMessage::Viewing {
        channel_ids: vec![channel_id()],
    };
    h.sync.start();
    h.run();
    assert!(h.told().contains(&shown));
    h.sync.stop();
    h.run();
    h.sync.start();
    h.run();
    assert_eq!(h.connector.sent.borrow().len(), 2);
    assert!(h.told().contains(&shown));
}

#[test]
fn others_typing_is_shown_until_it_runs_out() {
    let mut h = live(|_| None, vec![typing(AUTHOR, true)]);
    assert_eq!(h.sync.store().typers(channel_id()), vec![user_id(AUTHOR)]);
    h.pass(
        TYPING_EXPIRY_MS,
        Duration::from_millis(TYPING_EXPIRY_MS as u64),
    );
    assert!(h.sync.store().typers(channel_id()).is_empty());
}

#[test]
fn others_stopping_typing_is_shown_at_once() {
    let h = live(|_| None, vec![typing(AUTHOR, true), typing(AUTHOR, false)]);
    assert!(h.sync.store().typers(channel_id()).is_empty());
}

#[test]
fn a_lost_connection_forgets_who_was_typing_and_every_channels_mana() {
    let mut h = harness(
        |_| None,
        vec![Connection::ending(vec![
            ready(true, None),
            caught_up(),
            typing(AUTHOR, true),
            ephemeral(json!({
                "type": "mana", "channelId": CHANNEL, "level": 0, "max": 10, "recharge": 1,
                "at": SERVER_TIME, "queued": false,
            })),
        ])],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Reconnecting);
    assert!(h.sync.store().typers(channel_id()).is_empty());
    assert!(h.sync.store().mana(channel_id()).is_none());
}

#[test]
fn mana_is_timed_by_the_device_and_ordered_by_the_server() {
    let h = live(
        |_| None,
        vec![ephemeral(json!({
            "type": "mana", "channelId": CHANNEL, "level": -500, "max": 10, "recharge": 1,
            "at": "2027-01-15T07:59:00Z", "queued": true,
        }))],
    );
    assert_eq!(
        h.sync.store().mana(channel_id()).copied(),
        Some(ChannelMana {
            level: -500,
            max: 10,
            recharge: 1,
            at: NOW,
            server_at: NOW - 60_000,
            queued: true,
        })
    );
}

#[test]
fn the_first_whole_read_of_presence_waits_for_the_watch_to_be_taken_up() {
    let mut h = live(|_| None, vec![]);
    let watched = ClientMessage::WatchPresence {
        user_ids: vec![user_id(ME)],
    };
    assert!(h.told().contains(&watched));
    assert_eq!(h.asked("/api/v1/users/statuses"), 0);
    h.sync.on_ephemeral(EphemeralEvent::PresenceWatching);
    h.run();
    let read = h.requests("/api/v1/users/statuses");
    assert_eq!(read.len(), 1);
    assert_eq!(the_query(&read[0], "ids").as_deref(), Some(ME));
}

#[test]
fn presence_is_read_whole_once_a_connection_and_again_only_after_a_failure() {
    let failing = Rc::new(Cell::new(true));
    let answers = Rc::clone(&failing);
    let statuses = "/api/v1/users/statuses";
    let mut h = live(
        move |request| {
            (path(request) == statuses && answers.get()).then(|| problem(500, "internal"))
        },
        vec![],
    );
    h.sync.on_ephemeral(EphemeralEvent::PresenceWatching);
    h.run();
    assert_eq!(h.asked(statuses), 1);
    failing.set(false);
    h.pass(PRESENCE_RETRY.as_millis() as i64, PRESENCE_RETRY);
    assert_eq!(h.asked(statuses), 2, "a failed read is tried again");
    assert!(
        !h.runtime.waiting().contains(&PRESENCE_RETRY),
        "and one that succeeded is not"
    );
    h.runtime.now.set(h.runtime.now.get() + 600_000);
    h.run();
    assert_eq!(h.asked(statuses), 2, "the stream tells the rest");
}

#[test]
fn a_hidden_app_reads_no_presence_and_reads_it_at_once_when_shown_again() {
    let mut h = live(|_| None, vec![]);
    let statuses = "/api/v1/users/statuses";
    h.sync.set_shown(false);
    h.sync.on_ephemeral(EphemeralEvent::PresenceWatching);
    h.run();
    h.runtime.now.set(h.runtime.now.get() + 600_000);
    h.run();
    assert_eq!(h.asked(statuses), 0, "the read waits while hidden");
    assert!(!h.runtime.waiting().contains(&PRESENCE_RETRY));

    // A sync made abroad while hidden starts hidden.
    let script = Script::new(empty);
    let (abroad, _connector) = abroad_of(&h, &script);
    abroad.start();
    h.run();
    assert_eq!(abroad.status(), Status::Live, "{:?}", abroad.last_error());
    abroad.on_ephemeral(EphemeralEvent::PresenceWatching);
    h.run();
    let read_abroad = || {
        script
            .paths()
            .iter()
            .filter(|sent| sent.ends_with(statuses))
            .count()
    };
    assert_eq!(read_abroad(), 0);

    h.sync.set_shown(true);
    abroad.set_shown(true);
    h.run();
    assert_eq!(h.asked(statuses), 1, "coming into view reads at once");
    assert_eq!(read_abroad(), 1);
    h.sync.set_shown(true);
    h.run();
    assert_eq!(h.asked(statuses), 1, "staying in view reads nothing more");
}

#[test]
fn a_watch_never_taken_up_is_sent_again_and_everyone_read_anyway() {
    let mut h = live(|_| None, vec![]);
    let watched = ClientMessage::WatchPresence {
        user_ids: vec![user_id(ME)],
    };
    let watches = |h: &Harness| h.told().iter().filter(|told| **told == watched).count();
    assert_eq!(watches(&h), 1);
    h.pass(
        WATCH_ACK_TIMEOUT_MS,
        Duration::from_millis(WATCH_ACK_TIMEOUT_MS as u64),
    );
    assert_eq!(watches(&h), 2);
    assert_eq!(h.asked("/api/v1/users/statuses"), 1);
}

#[test]
fn whom_to_watch_is_told_again_once_what_it_follows_settles() {
    let mut h = live(|_| None, vec![event(1, community_created())]);
    h.forget_told();
    // The community arrived; its members are read with it, and the caller is still first.
    h.pass(0, live::WATCH_SETTLE);
    assert!(h.told().is_empty(), "the same list is not sent twice");
    assert!(
        h.runtime
            .waiting()
            .iter()
            .all(|wait| *wait != live::WATCH_SETTLE)
    );
}

#[test]
fn a_channels_online_count_is_told_by_the_stream_and_never_read() {
    let presence = format!("/api/v1/channels/{CHANNEL}/presence");
    let mut h = live(|_| None, vec![]);
    h.forget_told();
    let watch = h.sync.watch_channel_presence(channel_id());
    h.run();
    assert!(h.told().contains(&ClientMessage::Viewing {
        channel_ids: vec![channel_id()],
    }));
    h.sync.on_ephemeral(EphemeralEvent::ChannelOnline {
        channel_id: channel_id(),
        online: 7,
    });
    assert_eq!(h.sync.store().channel_online(channel_id()), Some(7));
    drop(watch);
    let _watch = h.sync.watch_channel_presence(channel_id());
    h.sync.on_ephemeral(EphemeralEvent::PresenceWatching);
    h.run();
    h.runtime.now.set(h.runtime.now.get() + 600_000);
    h.run();
    assert_eq!(
        h.asked("/api/v1/users/statuses"),
        1,
        "the whole read was made, once"
    );
    assert!(!h.runtime.waiting().contains(&PRESENCE_RETRY));
    assert_eq!(h.asked(&presence), 0);
}

#[test]
fn a_chosen_presence_read_at_bootstrap_ends_on_the_servers_clock_and_reads_the_caller_again() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/users/@me/presence-override").then(|| {
                json(
                    200,
                    json!({ "presenceOverride": "away", "until": "2027-01-15T08:01:30Z" }),
                )
            })
        },
        vec![],
    );
    assert_eq!(
        h.sync
            .store()
            .chosen_presence()
            .map(|chosen| chosen.presence_override),
        Some(PresenceOverride::Away)
    );
    // Ninety seconds away, waited for a minute at a time.
    h.pass(60_000, live::LONGEST_CLOCK_WAIT);
    assert!(h.sync.store().chosen_presence().is_some());
    h.pass(30_000, Duration::from_secs(30));
    assert!(h.sync.store().chosen_presence().is_none());
    let read = h.requests("/api/v1/users/statuses");
    assert_eq!(read.len(), 1);
    assert_eq!(the_query(&read[0], "ids").as_deref(), Some(ME));
}

#[test]
fn choosing_a_presence_holds_it_at_once() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/users/@me/presence-override").then(|| {
                if request.method == crate::net::Method::Put {
                    json(
                        200,
                        json!({ "presenceOverride": "doNotDisturb", "until": null }),
                    )
                } else {
                    problem(404, "notFound")
                }
            })
        },
        vec![],
    );
    let chose = h.pool.run_until(h.sync.set_chosen_presence(
        Some(PresenceOverride::DoNotDisturb),
        Some(Duration::from_secs(3600)),
    ));
    assert!(chose.is_ok());
    assert!(h.sync.store().do_not_disturb());
    let put = h.requests("/api/v1/users/@me/presence-override");
    assert_eq!(
        body(put.last().unwrap()),
        json!({ "presenceOverride": "doNotDisturb", "durationSeconds": 3600 })
    );
}

#[test]
fn a_timed_mute_ends_on_the_servers_clock() {
    let mut h = live(
        |_| None,
        vec![event(
            1,
            json!({
                "serverEvent": "channelMuteChanged", "channel": CHANNEL, "muted": true,
                "until": "2027-01-15T08:00:45Z",
            }),
        )],
    );
    assert!(h.sync.store().next_mute_end().is_some());
    h.pass(45_000, Duration::from_secs(45));
    assert_eq!(h.sync.store().next_mute_end(), None);
}

#[test]
fn held_messages_are_read_page_by_page_until_no_cursor_follows() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/users/@me/held-messages").then(|| {
                let (id, next) = match the_query(request, "cursor") {
                    None => (HELD, json!("next")),
                    Some(_) => ("4e4e4e4e-4e4e-74e4-84e4-000000000002", Value::Null),
                };
                json(
                    200,
                    json!({ "data": [record_json("heldMessage", json!({ "id": id }))], "nextCursor": next }),
                )
            })
        },
        vec![],
    );
    let read = h.requests("/api/v1/users/@me/held-messages");
    assert_eq!(read.len(), 2);
    assert_eq!(the_query(&read[1], "cursor").as_deref(), Some("next"));
    let held = h
        .sync
        .store()
        .held_messages(HeldPlace::Channel(channel_id()))
        .len();
    assert_eq!(held, 2);
    // Cancelled, it goes at once, and so does one the deployment no longer holds.
    let held: HeldMessageId = serde_json::from_value(json!(HELD)).unwrap();
    assert!(h.pool.run_until(h.sync.cancel_held(held)).is_ok());
    h.run();
    let held = h
        .sync
        .store()
        .held_messages(HeldPlace::Channel(channel_id()))
        .len();
    assert_eq!(held, 1);
}

#[test]
fn a_dropped_first_reply_makes_its_thread_anew_and_a_dropped_echo_is_asked_again() {
    const THREAD: &str = "7e7e7e7e-7e7e-77e7-87e7-000000000001";
    const STARTER: &str = "7e7e7e7e-7e7e-77e7-87e7-000000000002";
    const REPLY: &str = "7e7e7e7e-7e7e-77e7-87e7-000000000003";
    const FIRST_REPLY: &str = "7e7e7e7e-7e7e-77e7-87e7-000000000011";
    const ECHO: &str = "7e7e7e7e-7e7e-77e7-87e7-000000000012";
    let mut h = live(
        |request| match path(request).as_str() {
            "/api/v1/messages/7e7e7e7e-7e7e-77e7-87e7-000000000002/thread/messages" => Some(json(
                201,
                record_json(
                    "message",
                    json!({ "id": "7e7e7e7e-7e7e-77e7-87e7-000000000021", "channelId": THREAD }),
                ),
            )),
            "/api/v1/messages/7e7e7e7e-7e7e-77e7-87e7-000000000003/echo" => Some(json(
                201,
                record_json(
                    "message",
                    json!({ "id": "7e7e7e7e-7e7e-77e7-87e7-000000000022", "channelId": CHANNEL }),
                ),
            )),
            _ => None,
        },
        vec![],
    );
    let mut thread = record_json(
        "channel",
        json!({
            "id": THREAD, "ty": "thread", "parentChannel": CHANNEL, "starterMessage": STARTER,
        }),
    );
    thread["serverEvent"] = json!("channel");
    thread["type"] = json!("create");
    h.sync.on_event(serde_json::from_value(thread).unwrap());
    for (id, fields) in [
        (
            FIRST_REPLY,
            json!({ "kind": "message", "content": "first", "channelId": THREAD }),
        ),
        (
            ECHO,
            json!({ "kind": "echo", "target": REPLY, "channelId": CHANNEL }),
        ),
    ] {
        let mut fields = fields;
        fields["id"] = json!(id);
        let held = record_json("heldMessage", fields);
        h.sync
            .write(|store| store.put_held_message(serde_json::from_value(held).unwrap()));
        h.sync.on_event(
            serde_json::from_value(json!({
                "serverEvent": "heldMessageFailed", "held": id, "channel": CHANNEL,
                "detail": "dropped",
            }))
            .unwrap(),
        );
    }
    // The thread goes with its only reply, which then waits on the message it started from.
    h.sync.on_event(
        serde_json::from_value(json!({ "serverEvent": "channel", "type": "delete", "id": THREAD }))
            .unwrap(),
    );
    let first: HeldMessageId = serde_json::from_value(json!(FIRST_REPLY)).unwrap();
    let echo: HeldMessageId = serde_json::from_value(json!(ECHO)).unwrap();
    {
        let store = h.sync.store();
        let entry = store.held_message(first).unwrap();
        assert!(entry.failure.is_some());
        assert_eq!(
            entry.starts_thread_of.map(|starter| starter.0.to_string()),
            Some(STARTER.to_owned())
        );
        assert!(can_send_held_again(entry));
        assert!(can_send_held_again(store.held_message(echo).unwrap()));
    }
    let sent = h.pool.run_until(h.sync.send_held_again(first)).unwrap();
    assert!(matches!(sent, Some(Sent::Posted(_))));
    let made = h.requests("/api/v1/messages/7e7e7e7e-7e7e-77e7-87e7-000000000002/thread/messages");
    assert_eq!(made.len(), 1);
    assert_eq!(body(&made[0])["content"], "first");
    let asked = h.pool.run_until(h.sync.send_held_again(echo)).unwrap();
    assert!(asked.is_none());
    assert_eq!(
        h.requests("/api/v1/messages/7e7e7e7e-7e7e-77e7-87e7-000000000003/echo")
            .len(),
        1
    );
    let store = h.sync.store();
    assert!(store.held_message(first).is_none());
    assert!(store.held_message(echo).is_none());
}

#[test]
fn scheduled_messages_and_saves_are_read_with_the_bootstrap() {
    let h = live(
        |request| match path(request).as_str() {
            "/api/v1/users/@me/scheduled-messages" => Some(json(
                200,
                json!({ "data": [record_json("scheduledMessage", json!({}))] }),
            )),
            "/api/v1/users/@me/saved-messages" => Some(json(
                200,
                json!({ "data": [{
                    "id": "5a5a5a5a-5a5a-75a5-85a5-000000000001", "message": MESSAGE,
                    "savedAt": SERVER_TIME,
                }] }),
            )),
            _ => None,
        },
        vec![],
    );
    assert_eq!(h.sync.store().scheduled_messages(channel_id()).len(), 1);
    assert!(h.sync.store().is_saved(message_id()));
}

#[test]
fn a_scheduled_message_taken_back_is_read_with_its_files_then_deleted() {
    const SCHEDULED: &str = "4e4e4e4e-4e4e-74e4-84e4-000000000001";
    const FIRST: &str = "abababab-abab-7bab-8bab-000000000001";
    const SECOND: &str = "abababab-abab-7bab-8bab-000000000002";
    let one = format!("/api/v1/users/@me/scheduled-messages/{SCHEDULED}");
    let answered = one.clone();
    let mut h = live(
        move |request| match path(request).as_str() {
            "/api/v1/users/@me/scheduled-messages" => Some(json(
                200,
                json!({ "data": [record_json("scheduledMessage", json!({}))] }),
            )),
            p if p == answered && request.method == crate::net::Method::Get => Some(json(
                200,
                json!({
                    "data": record_json(
                        "scheduledMessage",
                        json!({ "attachments": [SECOND, FIRST] }),
                    ),
                    "included": { "attachments": [
                        record_json("attachment", json!({ "id": FIRST })),
                        record_json("attachment", json!({ "id": SECOND, "fileName": "b.txt" })),
                    ] },
                }),
            )),
            p if p == answered && request.method == crate::net::Method::Delete => Some(Response {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }),
            _ => None,
        },
        vec![],
    );
    assert_eq!(h.sync.store().scheduled_messages(channel_id()).len(), 1);
    let scheduled: HeldMessageId = serde_json::from_value(json!(SCHEDULED)).unwrap();
    let (message, files) = h
        .pool
        .run_until(h.sync.unschedule(scheduled))
        .expect("taken back");
    assert_eq!(message.content, "later");
    let names: Vec<&str> = files.iter().map(|file| file.file_name.as_str()).collect();
    assert_eq!(names, ["b.txt", "picture.png"], "in the message's order");
    let read = h.requests(&one);
    assert_eq!(read.len(), 2);
    assert_eq!(
        the_query(&read[0], "include").as_deref(),
        Some("attachments")
    );
    assert_eq!(read[1].method, crate::net::Method::Delete);
    assert!(h.sync.store().scheduled_messages(channel_id()).is_empty());
}

#[test]
fn saving_and_unsaving_are_held_at_once() {
    let saves = format!("/api/v1/users/@me/saved-messages/{MESSAGE}");
    let answered = saves.clone();
    let mut h = live(
        move |request| {
            (path(request) == answered).then(|| match request.method {
                crate::net::Method::Put => json(
                    201,
                    json!({
                        "id": "5a5a5a5a-5a5a-75a5-85a5-000000000001", "message": MESSAGE,
                        "savedAt": SERVER_TIME,
                    }),
                ),
                _ => Response {
                    status: 204,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
            })
        },
        vec![],
    );
    assert!(
        h.pool
            .run_until(h.sync.set_saved(message_id(), true))
            .is_ok()
    );
    assert!(h.sync.store().is_saved(message_id()));
    assert!(
        h.pool
            .run_until(h.sync.set_saved(message_id(), false))
            .is_ok()
    );
    assert!(!h.sync.store().is_saved(message_id()));
    assert_eq!(h.asked(&saves), 2);
}

#[test]
fn a_channels_pins_asked_for_together_are_read_once() {
    let pins = format!("/api/v1/channels/{CHANNEL}/pins");
    let answered = pins.clone();
    let mut h = live(
        move |request| {
            (path(request) == answered)
                .then(|| json(200, json!({ "data": [record_json("pin", json!({}))] })))
        },
        vec![],
    );
    let both = futures::future::join(
        h.sync.load_pins(channel_id()),
        h.sync.load_pins(channel_id()),
    );
    let (first, second) = h.pool.run_until(both);
    assert!(first.is_ok() && second.is_ok());
    assert_eq!(h.asked(&pins), 1);
    assert_eq!(
        h.sync.store().pins(channel_id()).map(|pins| pins.len()),
        Some(1)
    );
}

#[test]
fn a_vote_and_a_write_in_are_the_callers_own_but_an_answer_found_is_not_written() {
    let written = Rc::new(Cell::new(201));
    let status = Rc::clone(&written);
    let mut h = live(
        move |request| {
            let path = path(request);
            if path == format!("/api/v1/polls/{POLL}/votes/1/@me") {
                return Some(json(200, record_json("poll", json!({}))));
            }
            (path == format!("/api/v1/polls/{POLL}/write-ins")).then(|| {
                json(
                    status.get(),
                    json!({ "option": 2, "poll": record_json("poll", json!({})) }),
                )
            })
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.vote(poll_id(), 1)).is_ok());
    assert!(h.sync.store().my_votes(poll_id()).contains(&1));
    let label = || aspen_client_api::WriteInRequestLabel::try_from("mine").unwrap();
    written.set(200);
    let found = h.pool.run_until(h.sync.write_in(poll_id(), label()));
    assert_eq!(found.ok(), Some(2));
    assert!(h.sync.store().my_votes(poll_id()).contains(&2));
    assert!(h.sync.store().my_write_ins(poll_id()).is_empty());
    written.set(201);
    let added = h.pool.run_until(h.sync.write_in(poll_id(), label()));
    assert_eq!(added.ok(), Some(2));
    assert!(h.sync.store().my_write_ins(poll_id()).contains(&2));
}

#[test]
fn a_poll_opened_is_held_at_once_or_shown_waiting_for_mana() {
    let polls = format!("/api/v1/channels/{CHANNEL}/polls");
    let status = Rc::new(Cell::new(201));
    let answer = Rc::clone(&status);
    let mut h = live(
        move |request| {
            (path(request) == polls && request.method == crate::net::Method::Post).then(|| {
                match answer.get() {
                    201 => json(201, record_json("poll", json!({ "id": POLL }))),
                    _ => json(202, record_json("heldMessage", json!({}))),
                }
            })
        },
        vec![],
    );
    let request: aspen_client_api::PollCreateRequest = serde_json::from_value(json!({
        "question": "Lunch?",
        "options": [{ "label": "Soup" }, { "label": "Salad", "emoji": "🥗" }],
        "multipleChoice": false,
        "allowWriteIns": true,
        "anonymous": false,
        "durationSeconds": 3600,
    }))
    .unwrap();
    let made = h.pool.run_until(h.sync.create_poll(channel_id(), &request));
    assert!(matches!(made, Ok(PollMade::Posted(_))));
    assert!(h.sync.store().poll(poll_id()).is_some());
    assert!(h.sync.store().my_votes(poll_id()).is_empty());
    status.set(202);
    let made = h.pool.run_until(h.sync.create_poll(channel_id(), &request));
    assert!(matches!(made, Ok(PollMade::Held(_))));
    let held = h
        .sync
        .store()
        .held_messages(HeldPlace::Channel(channel_id()))
        .len();
    assert_eq!(held, 1);
}

#[test]
fn an_answers_voters_are_read_a_page_at_a_time_and_kept() {
    let voters = format!("/api/v1/polls/{POLL}/votes/3");
    let mut h = live(
        move |request| {
            (path(request) == voters).then(|| {
                json(
                    200,
                    json!({
                        "data": [record_json("user", json!({ "id": AUTHOR }))],
                        "nextCursor": "next",
                    }),
                )
            })
        },
        vec![],
    );
    let page = h
        .pool
        .run_until(h.sync.load_voters(poll_id(), 3, Some("first".into())))
        .unwrap();
    assert_eq!(page.next_cursor.as_deref(), Some("next"));
    assert!(h.sync.store().user(page.data[0].id).is_some());
    let asked = h
        .requests(&format!("/api/v1/polls/{POLL}/votes/3"))
        .remove(0);
    assert!(asked.url.contains("cursor=first"));
    assert!(asked.url.contains(&format!("limit={VOTERS_PAGE}")));
}

#[test]
fn a_change_to_the_plugins_run_reads_them_again() {
    let installed = Rc::new(Cell::new(false));
    let answers = Rc::clone(&installed);
    let mut h = live(
        move |request| {
            (path(request) == "/api/v1/plugins").then(|| {
                let plugins = if answers.get() {
                    vec![record_json("plugin", json!({}))]
                } else {
                    Vec::new()
                };
                json(200, json!({ "data": plugins }))
            })
        },
        vec![],
    );
    assert!(h.sync.store().plugins().is_empty());
    installed.set(true);
    h.sync.on_ephemeral(EphemeralEvent::PluginCatalogueChanged);
    h.run();
    assert!(h.sync.store().plugin("org.example.checker").is_some());
}

/// A `ready` for a first connection whose deployment runs the plugin catalogue `revision`.
fn ready_naming_catalogue(revision: &str) -> Incoming {
    let Incoming::Text(text) = ready(true, None) else {
        unreachable!()
    };
    let mut frame: Value = serde_json::from_str(&text).unwrap();
    frame["pluginCatalogue"] = json!(revision);
    Incoming::Text(frame.to_string())
}

#[test]
fn a_new_connection_reads_the_plugins_again_only_when_their_revision_moved() {
    let revision = Rc::new(RefCell::new("first"));
    let answers = Rc::clone(&revision);
    let named = ["first", "first", "second", "second"];
    let last = named.len() - 1;
    let mut h = harness(
        move |request| {
            (path(request) == "/api/v1/plugins")
                .then(|| json(200, json!({ "data": [], "revision": *answers.borrow() })))
        },
        named
            .into_iter()
            .enumerate()
            .map(|(at, named)| {
                let frames = vec![ready_naming_catalogue(named), caught_up()];
                if at == last {
                    Connection::open(frames)
                } else {
                    Connection::ending(frames)
                }
            })
            .collect(),
    );
    h.sync.start();
    h.run();
    let reconnect = |h: &mut Harness| {
        for wait in h.runtime.waiting() {
            h.runtime.end_waits(wait);
        }
        h.run();
        h.asked("/api/v1/plugins")
    };
    let bootstrapped = h.asked("/api/v1/plugins");
    assert_eq!(bootstrapped, 1, "the bootstrap reads the catalogue");
    assert_eq!(
        reconnect(&mut h),
        bootstrapped,
        "the same revision is not read again"
    );
    *revision.borrow_mut() = "second";
    assert_eq!(
        reconnect(&mut h),
        bootstrapped + 1,
        "a revision that moved is"
    );
    assert_eq!(reconnect(&mut h), bootstrapped + 1);
    assert_eq!(h.connector.sent.borrow().len(), named.len());
}

#[test]
fn a_connection_made_while_the_bootstrap_reads_reads_the_plugins_again_only_for_another_revision() {
    let connected_while_reading = |named: &'static str| {
        let reads = Rc::new(Cell::new(0));
        let counted = Rc::clone(&reads);
        let mut h = harness(
            move |request| {
                (path(request) == "/api/v1/plugins").then(|| {
                    counted.set(counted.get() + 1);
                    let (plugins, revision) = if counted.get() > 1 {
                        (vec![record_json("plugin", json!({}))], "second")
                    } else {
                        (Vec::new(), "first")
                    };
                    json(200, json!({ "data": plugins, "revision": revision }))
                })
            },
            vec![Connection::open(vec![
                ready_naming_catalogue(named),
                caught_up(),
            ])],
        );
        h.sync.start();
        h.run();
        (h, reads.get())
    };
    let (_, reads) = connected_while_reading("first");
    assert_eq!(
        reads, 1,
        "the revision the bootstrap read is not read again"
    );
    let (h, reads) = connected_while_reading("second");
    assert_eq!(reads, 2);
    let paths = h.script.paths();
    let last_read = paths.iter().rposition(|sent| sent == "/api/v1/plugins");
    let me = paths.iter().position(|sent| sent == "/api/v1/users/@me");
    assert!(last_read > me, "read again once the bootstrap is installed");
    assert!(h.sync.store().plugin("org.example.checker").is_some());
}

#[test]
fn what_plugins_say_of_someone_is_read_only_where_the_catalogue_read_lists_one_noting_people() {
    let annotations = format!("/api/v1/users/{AUTHOR}/annotations");
    let read_with = |catalogue: Option<Value>| {
        let mut h = live(
            move |request| match path(request).as_str() {
                "/api/v1/plugins" => Some(match &catalogue {
                    Some(catalogue) => json(200, catalogue.clone()),
                    None => problem(404, "notFound"),
                }),
                annotations if annotations.ends_with("/annotations") => {
                    Some(json(200, json!({ "data": [] })))
                }
                _ => None,
            },
            vec![],
        );
        let author: UserId = serde_json::from_value(json!(AUTHOR)).unwrap();
        assert!(
            h.pool
                .run_until(h.sync.load_user_annotations(author))
                .is_ok()
        );
        h
    };
    let none_on = read_with(Some(json!({ "data": [], "revision": "r" })));
    assert_eq!(none_on.asked(&annotations), 0);
    let one_on = read_with(Some(
        json!({ "data": [record_json("plugin", json!({}))], "revision": "r" }),
    ));
    assert_eq!(one_on.asked(&annotations), 1);
    let none_noting = read_with(Some(json!({
        "data": [record_json("plugin", json!({ "annotatesUsers": false }))],
        "revision": "r",
    })));
    assert_eq!(
        none_noting.asked(&annotations),
        0,
        "plugins on, none granted to note people"
    );
    let mut older = record_json("plugin", json!({}));
    older.as_object_mut().unwrap().remove("annotatesUsers");
    let unsaid = read_with(Some(json!({ "data": [older], "revision": "r" })));
    assert_eq!(
        unsaid.asked(&annotations),
        1,
        "a deployment that does not say may answer notes"
    );
    let unread = read_with(None);
    assert_eq!(
        unread.asked(&annotations),
        1,
        "a catalogue not read says nothing of what is on"
    );
}

#[test]
fn a_message_altered_by_a_plugin_not_known_reads_the_plugins_and_one_known_does_not() {
    let altered = |id: &str, plugin: &str| {
        let mut message = message_record(id, "2027-01-15T08:00:01Z");
        message["alteredBy"] = json!([plugin]);
        json!({ "serverEvent": "message", "type": "create" })
            .as_object()
            .unwrap()
            .clone()
            .into_iter()
            .chain(message.as_object().unwrap().clone())
            .collect::<serde_json::Map<_, _>>()
    };
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/plugins")
                .then(|| json(200, json!({ "data": [record_json("plugin", json!({}))] })))
        },
        vec![],
    );
    let before = h.asked("/api/v1/plugins");
    h.sync.on_event(
        serde_json::from_value(Value::Object(altered(MESSAGE, "org.example.checker"))).unwrap(),
    );
    h.run();
    assert_eq!(h.asked("/api/v1/plugins"), before);
    h.sync.on_event(
        serde_json::from_value(Value::Object(altered(
            "01900000-0000-7000-8000-000000000002",
            "org.example.other",
        )))
        .unwrap(),
    );
    h.run();
    assert_eq!(h.asked("/api/v1/plugins"), before + 1);
}

#[test]
fn a_message_held_on_sending_is_shown_held() {
    let messages = format!("/api/v1/channels/{CHANNEL}/messages");
    let mut h = live(
        move |request| {
            (path(request) == messages && request.method == crate::net::Method::Post)
                .then(|| json(202, record_json("heldMessage", json!({}))))
        },
        vec![],
    );
    let sent = h.pool.run_until(
        h.sync
            .send_message(channel_id(), "held".into(), Vec::new(), None),
    );
    assert!(matches!(sent, Ok(Sent::Held(_))));
    let held = h
        .sync
        .store()
        .held_messages(HeldPlace::Channel(channel_id()))
        .len();
    assert_eq!(held, 1);
}

#[test]
fn a_window_read_takes_what_plugins_say_of_its_messages() {
    let messages = format!("/api/v1/channels/{CHANNEL}/messages");
    let mut h = live(
        move |request| {
            if path(request) == "/api/v1/plugins" {
                return Some(json(
                    200,
                    json!({ "data": [record_json("plugin", json!({}))] }),
                ));
            }
            (path(request) == messages).then(|| {
                json(
                    200,
                    json!({
                        "data": [message_record(MESSAGE, "2027-01-15T07:00:00Z")],
                        "included": { "messageAnnotations": [record_json("messageAnnotation", json!({}))] },
                        "moreBefore": false, "moreAfter": false,
                    }),
                )
            })
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    assert_eq!(h.sync.store().annotations(message_id()).len(), 1);
}

#[test]
fn stopping_ends_the_timers_and_tells_the_views() {
    let mut h = live(|_| None, vec![typing(AUTHOR, true)]);
    let expiry = Duration::from_millis(TYPING_EXPIRY_MS as u64);
    assert!(h.runtime.waiting().contains(&expiry));
    h.sync.stop();
    h.run();
    assert!(!h.runtime.waiting().contains(&expiry));
    assert_eq!(h.heard.statuses.borrow().last(), Some(&Status::Stopped));
}

fn message_path() -> String {
    format!("/api/v1/messages/{MESSAGE}")
}

/// A deployment whose one message is `MESSAGE`, with one plugin's note on it.
fn one_message(request: &Request) -> Option<Response> {
    if path(request) == "/api/v1/plugins" {
        return Some(json(
            200,
            json!({ "data": [record_json("plugin", json!({}))] }),
        ));
    }
    (path(request) == message_path() && request.method == crate::net::Method::Get).then(|| {
        json(
            200,
            json!({
                "data": message_record(MESSAGE, "2027-01-15T07:00:00Z"),
                "included": { "messageAnnotations": [record_json("messageAnnotation", json!({}))] },
            }),
        )
    })
}

#[test]
fn a_message_read_alone_is_kept_with_what_plugins_say_of_it_and_read_once() {
    let mut h = live(one_message, vec![]);
    assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
    assert!(h.sync.store().message(message_id()).is_some());
    assert_eq!(h.sync.store().annotations(message_id()).len(), 1);
    assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
    assert_eq!(h.asked(&message_path()), 1);
}

#[test]
fn a_message_gone_or_refused_is_marked_missing_and_a_failure_is_not() {
    for (status, code, missing) in [
        (404, "notFound", true),
        (403, "forbidden", true),
        (500, "internal", false),
    ] {
        let mut h = live(
            move |request| (path(request) == message_path()).then(|| problem(status, code)),
            vec![],
        );
        assert!(h.pool.run_until(h.sync.load_message(message_id())).is_err());
        assert_eq!(
            h.sync.store().missing(Missing::Message(message_id())),
            missing,
            "{code}"
        );
    }
}

#[test]
fn an_edit_held_for_mana_is_shown_held_and_one_made_waits_for_its_event() {
    let mut h = live(
        |request| {
            (path(request) == message_path() && request.method == crate::net::Method::Patch)
                .then(|| json(202, record_json("heldMessage", json!({}))))
        },
        vec![],
    );
    let edited = h
        .pool
        .run_until(h.sync.edit_message(message_id(), "rewritten".into()));
    assert!(matches!(edited, Ok(Edited::Held(_))));
    let held = HeldPlace::Channel(channel_id());
    assert_eq!(h.sync.store().held_messages(held).len(), 1);
    assert_eq!(
        body(&h.requests(&message_path())[0]),
        json!({ "content": "rewritten" })
    );

    let mut h = live(
        |request| {
            if path(request) != message_path() {
                return one_message(request);
            }
            Some(match request.method {
                crate::net::Method::Patch => json(
                    200,
                    record_json(
                        "message",
                        json!({ "id": MESSAGE, "channelId": CHANNEL, "content": "rewritten" }),
                    ),
                ),
                _ => one_message(request).unwrap(),
            })
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
    let edited = h
        .pool
        .run_until(h.sync.edit_message(message_id(), "rewritten".into()));
    assert!(matches!(edited, Ok(Edited::Edited(_))));
    let content = h
        .sync
        .store()
        .message(message_id())
        .unwrap()
        .content
        .clone();
    assert_ne!(
        content, "rewritten",
        "the update event changes what is held"
    );
}

#[test]
fn a_message_deleted_leaves_the_store_at_once() {
    let mut h = live(
        |request| {
            if path(request) == message_path() && request.method == crate::net::Method::Delete {
                return Some(Response {
                    status: 204,
                    headers: Vec::new(),
                    body: Vec::new(),
                });
            }
            one_message(request)
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
    assert!(
        h.pool
            .run_until(h.sync.delete_message(message_id()))
            .is_ok()
    );
    assert!(h.sync.store().message(message_id()).is_none());
}

fn attachment_id() -> aspen_wire::AttachmentId {
    serde_json::from_value(json!("1c0e1c0e-1c0e-71c0-81c0-0000000a0001")).unwrap()
}

/// Where a moderator takes something off a message, and whether the event stream brings what
/// happens there to them.
#[derive(Clone, Copy, Debug)]
enum Moderating {
    /// A channel of a community they belong to.
    Member,
    /// A channel of a community they are not in.
    Outsider,
    /// A DM they are one of.
    InDm,
    /// A DM of others.
    OutsideDm,
}

impl Moderating {
    const ALL: [Moderating; 4] = [
        Moderating::Member,
        Moderating::Outsider,
        Moderating::InDm,
        Moderating::OutsideDm,
    ];

    fn reads_events(self) -> bool {
        match self {
            Moderating::Member | Moderating::InDm => true,
            Moderating::Outsider | Moderating::OutsideDm => false,
        }
    }
}

/// A deployment whose one message is `MESSAGE`, by `AUTHOR` in `CHANNEL`, holding a file until
/// it is taken off, with `AUTHOR`'s 👍 on it; `CHANNEL` is where `moderating` says.
fn moderated(moderating: Moderating) -> impl Fn(&Request) -> Option<Response> {
    let file_taken = Rc::new(Cell::new(false));
    move |request| {
        let to = path(request);
        let deleting = request.method == crate::net::Method::Delete;
        let file = format!("{}/attachments/{}", message_path(), attachment_id().0);
        let reaction = format!("{}/reactions/👍/{AUTHOR}", message_path());
        let channel = match moderating {
            Moderating::Member | Moderating::Outsider => record_json(
                "channel",
                json!({ "id": CHANNEL, "name": "general", "community": COMMUNITY }),
            ),
            Moderating::InDm => record_json(
                "channel",
                json!({ "id": CHANNEL, "ty": "dm", "community": null, "recipients": [ME, AUTHOR] }),
            ),
            Moderating::OutsideDm => record_json(
                "channel",
                json!({
                    "id": CHANNEL, "ty": "dm", "community": null,
                    "recipients": [AUTHOR, "11111111-1111-7111-8111-000000000003"],
                }),
            ),
        };
        if deleting && (to == file || to == reaction) {
            file_taken.set(file_taken.get() || to == file);
            return Some(Response {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
        if to == message_path() && request.method == crate::net::Method::Get {
            let mut message = message_record(MESSAGE, "2027-01-15T07:00:00Z");
            let (files, attachments) = if file_taken.get() {
                (json!([]), json!([]))
            } else {
                (
                    json!([attachment_id()]),
                    json!([record_json("attachment", json!({ "id": attachment_id() }))]),
                )
            };
            message["attachments"] = files;
            return Some(json(
                200,
                json!({
                    "data": message,
                    "included": {
                        "channels": [channel],
                        "attachments": attachments,
                        "reactions": [{
                            "messageId": MESSAGE, "emoji": "👍", "count": 1, "me": false,
                            "users": [AUTHOR],
                        }],
                    },
                }),
            ));
        }
        let member = matches!(moderating, Moderating::Member);
        (member && to == "/api/v1/users/@me/communities").then(|| {
            json(
                200,
                json!({
                    "data": [record_json("community", json!({ "id": COMMUNITY, "name": "Ours" }))],
                    "included": {
                        "channels": [channel],
                        "userCommunities": [record_json(
                            "membership",
                            json!({ "community": COMMUNITY, "user": ME, "sortIndex": 0 }),
                        )],
                    },
                }),
            )
        })
    }
}

fn author_id() -> UserId {
    serde_json::from_value(json!(AUTHOR)).unwrap()
}

#[test]
fn a_reaction_taken_off_by_a_moderator_where_no_event_comes_goes_at_once() {
    for moderating in Moderating::ALL {
        let mut h = live(moderated(moderating), vec![]);
        assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
        assert_eq!(
            h.sync.store().is_member(community_id()),
            matches!(moderating, Moderating::Member),
            "{moderating:?}: the caller belongs to the community where it is said"
        );
        assert!(
            h.sync.store().channel(channel_id()).is_some(),
            "{moderating:?}: the message's channel is held"
        );
        let held = |h: &Harness| {
            h.sync
                .store()
                .reactions(message_id())
                .is_some_and(|reactions| reactions.contains_key("👍"))
        };
        assert!(held(&h), "{moderating:?}: the reaction is held before");
        let taken = h.pool.run_until(h.sync.remove_users_reaction(
            message_id(),
            "👍".into(),
            author_id(),
        ));
        assert!(taken.is_ok(), "{moderating:?}: {taken:?}");
        // Where the stream brings the removal, it waits for it.
        assert_eq!(held(&h), moderating.reads_events(), "{moderating:?}");
    }
}

#[test]
fn a_file_taken_off_by_a_moderator_where_no_event_comes_reads_its_message_again() {
    for moderating in Moderating::ALL {
        let mut h = live(moderated(moderating), vec![]);
        assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
        let files = |h: &Harness| {
            h.sync
                .store()
                .message(message_id())
                .unwrap()
                .attachments
                .clone()
        };
        assert_eq!(files(&h), vec![attachment_id()], "{moderating:?}");
        let taken = h
            .pool
            .run_until(h.sync.remove_attachment(message_id(), attachment_id()));
        assert!(taken.is_ok(), "{moderating:?}: {taken:?}");
        // Where the stream brings the message's update, it waits for it.
        let read_again = !moderating.reads_events();
        assert_eq!(
            h.asked(&message_path()),
            if read_again { 2 } else { 1 },
            "{moderating:?}"
        );
        assert_eq!(files(&h).is_empty(), read_again, "{moderating:?}");
    }
}

/// A deployment whose one message is `MESSAGE`, with a 👍 from `count` people, the first
/// four of `reactors` named; after the first reads, the next read names the first four of
/// `reactors` without its first, and counts one fewer.
fn reacted_to(count: u32, reactors: [&'static str; 5]) -> impl Fn(&Request) -> Option<Response> {
    let reads = Rc::new(Cell::new(0));
    move |request| {
        (path(request) == message_path()).then(|| {
            reads.set(reads.get() + 1);
            let (count, named) = if reads.get() == 1 {
                (count, &reactors[..4])
            } else {
                (count - 1, &reactors[1..])
            };
            json(
                200,
                json!({
                    "data": message_record(MESSAGE, "2027-01-15T07:00:00Z"),
                    "included": {
                        "reactions": [{
                            "messageId": MESSAGE, "emoji": "👍", "count": count, "me": false,
                            "users": named,
                        }],
                    },
                }),
            )
        })
    }
}

const REACTORS: [&str; 5] = [
    "11111111-1111-7111-8111-00000000000a",
    "11111111-1111-7111-8111-00000000000b",
    "11111111-1111-7111-8111-00000000000c",
    "11111111-1111-7111-8111-00000000000d",
    "11111111-1111-7111-8111-00000000000e",
];

fn reaction_taken_back(user: &str) -> ServerEvent {
    serde_json::from_value(json!({
        "serverEvent": "react", "type": "delete", "messageId": MESSAGE, "emoji": "👍",
        "userId": user,
    }))
    .unwrap()
}

fn named_reactors(h: &Harness) -> Vec<UserId> {
    h.sync.store().reactions(message_id()).unwrap()["👍"]
        .users
        .clone()
}

#[test]
fn a_named_reactor_leaving_while_others_go_unnamed_reads_the_summary_again() {
    let mut h = live(reacted_to(5, REACTORS), vec![]);
    assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
    h.sync.on_event(reaction_taken_back(REACTORS[0]));
    h.run();
    h.commit();
    assert_eq!(h.asked(&message_path()), 2, "the summary is read again");
    let named: Vec<UserId> = REACTORS[1..]
        .iter()
        .map(|id| serde_json::from_value(json!(id)).unwrap())
        .collect();
    assert_eq!(named_reactors(&h), named, "the next to react is named");
}

#[test]
fn a_named_reactor_leaving_when_every_one_left_is_named_reads_nothing() {
    // Four reacted, every one named: the three left are all there are.
    let mut h = live(reacted_to(4, REACTORS), vec![]);
    assert!(h.pool.run_until(h.sync.load_message(message_id())).is_ok());
    h.sync.on_event(reaction_taken_back(REACTORS[0]));
    h.run();
    assert_eq!(h.asked(&message_path()), 1, "nothing is read again");
    assert_eq!(named_reactors(&h).len(), 3);
}

#[test]
fn a_files_record_is_read_once_when_asked_for_twice() {
    let attachment = format!("/api/v1/attachments/{}", attachment_id().0);
    let asked_attachment = attachment.clone();
    let mut h = live(
        move |request| {
            (path(request) == asked_attachment).then(|| {
                json(
                    200,
                    record_json("attachment", json!({ "id": attachment_id() })),
                )
            })
        },
        vec![],
    );
    h.sync.ensure_attachment(attachment_id());
    h.sync.ensure_attachment(attachment_id());
    h.run();
    assert!(h.sync.store().attachment(attachment_id()).is_some());
    h.sync.ensure_attachment(attachment_id());
    h.run();
    assert_eq!(h.asked(&attachment), 1);
}

#[test]
fn a_file_gone_is_marked_missing_and_a_failure_is_asked_again() {
    for (status, code, missing) in [(404, "notFound", true), (500, "internal", false)] {
        let mut h = live(
            move |request| {
                path(request)
                    .starts_with("/api/v1/attachments/")
                    .then(|| problem(status, code))
            },
            vec![],
        );
        h.sync.ensure_attachment(attachment_id());
        h.run();
        let store = h.sync.store();
        assert_eq!(
            store.missing(Missing::Attachment(attachment_id())),
            missing,
            "{code}"
        );
        drop(store);
        h.sync.ensure_attachment(attachment_id());
        h.run();
        let attachment = format!("/api/v1/attachments/{}", attachment_id().0);
        assert_eq!(h.asked(&attachment), if missing { 1 } else { 2 }, "{code}");
    }
}

const LINKED: [&str; 2] = [
    "01900000-0000-7000-8000-0000000000a1",
    "01900000-0000-7000-8000-0000000000a2",
];

/// Holds `MESSAGE`, linking to both of `LINKED`, as a message that arrived by event is held.
fn hold_linking(h: &Harness) {
    let mut linking = message_record(MESSAGE, "2027-01-15T07:00:00Z");
    linking["linkedMessages"] = json!(LINKED);
    h.sync.write(|store| {
        store.ingest(
            Included {
                messages: Some(vec![serde_json::from_value(linking).unwrap()]),
                ..Included::default()
            },
            None,
        )
    });
}

fn linked_id(n: usize) -> MessageId {
    serde_json::from_value(json!(LINKED[n])).unwrap()
}

#[test]
fn a_messages_links_are_read_once_and_what_the_read_leaves_out_is_missing() {
    let mut h = live(
        |request| {
            (path(request) == message_path()).then(|| {
                json(
                    200,
                    json!({
                        "data": message_record(MESSAGE, "2027-01-15T07:00:00Z"),
                        "included": { "linkedMessages": [
                            { "community": COMMUNITY, "id": LINKED[0], "state": "deleted" },
                        ] },
                    }),
                )
            })
        },
        vec![],
    );
    hold_linking(&h);
    h.sync.ensure_links(message_id());
    h.sync.ensure_links(message_id());
    h.run();
    {
        let store = h.sync.store();
        assert_eq!(
            store.linked_message(linked_id(0)).map(|link| link.state),
            Some(aspen_client_api::LinkedState::Deleted)
        );
        assert!(store.missing(Missing::Link(linked_id(1))));
    }
    h.sync.ensure_links(message_id());
    h.run();
    assert_eq!(h.asked(&message_path()), 1);
}

#[test]
fn the_links_of_a_message_gone_are_missing_and_a_failure_is_asked_again() {
    for (status, code, missing) in [
        (404, "notFound", true),
        (403, "forbidden", true),
        (500, "internal", false),
    ] {
        let mut h = live(
            move |request| (path(request) == message_path()).then(|| problem(status, code)),
            vec![],
        );
        hold_linking(&h);
        h.sync.ensure_links(message_id());
        h.run();
        // The message is held, as its event brought it, so a read finding none is made again
        // for as long as its commit may take.
        let reads = if status == 404 {
            let mut wait = reads::UNCOMMITTED_READ_BASE;
            for _ in 1..reads::UNCOMMITTED_READ_ATTEMPTS {
                h.pass(wait.as_millis().try_into().unwrap(), wait);
                wait = (wait * 2).min(reads::UNCOMMITTED_READ_CAP);
            }
            reads::UNCOMMITTED_READ_ATTEMPTS as usize
        } else {
            1
        };
        for n in 0..LINKED.len() {
            assert_eq!(
                h.sync.store().missing(Missing::Link(linked_id(n))),
                missing,
                "{code}"
            );
        }
        h.sync.ensure_links(message_id());
        h.run();
        assert_eq!(
            h.asked(&message_path()),
            if missing { reads } else { 2 },
            "{code}"
        );
    }
}

/// The deployment's answer to a read or a write of the account's preferences, holding `values`
/// as written at `updated_at`.
fn preferences(values: Value, updated_at: &str) -> Response {
    json(200, json!({ "values": values, "updatedAt": updated_at }))
}

fn written_elsewhere(sequence: u64, updated_at: &str) -> Incoming {
    event(
        sequence,
        json!({ "serverEvent": "userPreferencesChanged", "user": ME, "updatedAt": updated_at }),
    )
}

#[test]
fn account_preferences_are_read_with_the_bootstrap_and_again_only_when_written_since() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            (path(request) == "/api/v1/users/@me/preferences").then(|| {
                counted.set(counted.get() + 1);
                if counted.get() == 1 {
                    preferences(json!({ "rail.order": ["a"] }), "2027-01-15T07:00:00Z")
                } else {
                    preferences(json!({ "rail.order": ["b", "a"] }), "2027-01-15T08:00:00Z")
                }
            })
        },
        vec![
            // This device's own write, as held, and one older still: neither is read.
            written_elsewhere(1, "2027-01-15T07:00:00Z"),
            written_elsewhere(2, "2027-01-15T06:00:00Z"),
        ],
    );
    assert_eq!(reads.get(), 1);
    assert_eq!(
        h.sync
            .preferences()
            .account(&crate::preferences::RAIL_ORDER),
        ["a"]
    );
    assert!(
        h.heard
            .topics
            .borrow()
            .contains(&Topic::Preference("rail.order".into()))
    );
    h.heard.topics.borrow_mut().clear();
    h.sync.on_event(
        serde_json::from_value(json!({
            "serverEvent": "userPreferencesChanged", "user": ME,
            "updatedAt": "2027-01-15T08:00:00Z",
        }))
        .unwrap(),
    );
    h.run();
    h.commit();
    assert_eq!(reads.get(), 2);
    assert_eq!(
        h.sync
            .preferences()
            .account(&crate::preferences::RAIL_ORDER),
        ["b", "a"]
    );
    assert_eq!(
        *h.heard.topics.borrow(),
        [Topic::Preference("rail.order".into())]
    );
    // Someone else's write is not the caller's.
    h.sync.on_event(
        serde_json::from_value(json!({
            "serverEvent": "userPreferencesChanged", "user": AUTHOR,
            "updatedAt": "2027-01-15T09:00:00Z",
        }))
        .unwrap(),
    );
    h.run();
    assert_eq!(reads.get(), 2);
}

#[test]
fn account_preferences_are_written_together_and_held_as_answered() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/users/@me/preferences"
                && request.method == crate::net::Method::Patch)
                .then(|| {
                    preferences(
                        json!({ "rail.order": ["folder:f"], "rail.folders": [] }),
                        "2027-01-15T08:00:00Z",
                    )
                })
        },
        vec![],
    );
    let values = [
        crate::preferences::AccountValue::new(
            &crate::preferences::RAIL_ORDER,
            &vec!["folder:f".to_owned()],
        ),
        crate::preferences::AccountValue::new(&crate::preferences::RAIL_FOLDERS, &Vec::new()),
    ];
    let wrote = h.pool.run_until(h.sync.set_account_preferences(&values));
    assert!(wrote.is_ok());
    let sent = h.requests("/api/v1/users/@me/preferences");
    let patches: Vec<&Request> = sent
        .iter()
        .filter(|request| request.method == crate::net::Method::Patch)
        .collect();
    assert_eq!(patches.len(), 1);
    assert_eq!(
        body(patches[0]),
        json!({ "rail.order": ["folder:f"], "rail.folders": [] })
    );
    assert_eq!(
        h.sync
            .preferences()
            .account(&crate::preferences::RAIL_ORDER),
        ["folder:f"]
    );
    // Its announcement, written when the answer says, reads nothing.
    h.sync.on_event(
        serde_json::from_value(json!({
            "serverEvent": "userPreferencesChanged", "user": ME,
            "updatedAt": "2027-01-15T08:00:00Z",
        }))
        .unwrap(),
    );
    h.run();
    assert_eq!(h.requests("/api/v1/users/@me/preferences").len(), 2);
}

#[test]
fn a_device_preference_is_told_by_its_key_and_stopping_forgets_the_accounts_alone() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/users/@me/preferences")
                .then(|| preferences(json!({ "rail.order": ["a"] }), "2027-01-15T07:00:00Z"))
        },
        vec![],
    );
    let sizing = &crate::preferences::CHANNEL_LIST;
    h.heard.topics.borrow_mut().clear();
    h.sync
        .set_device_preference(&sizing.preference, &sizing.keeping(250.));
    assert_eq!(
        *h.heard.topics.borrow(),
        [Topic::Preference("layout.channelList.width".into())]
    );
    h.sync.stop();
    h.run();
    assert!(
        h.sync
            .preferences()
            .account(&crate::preferences::RAIL_ORDER)
            .is_empty()
    );
    assert_eq!(sizing.kept(&h.sync.preferences()), Some(250.));
}

const OTHER_COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-00000000000a";
const CATEGORY: &str = "cacacaca-caca-7aca-8aca-000000000001";

fn channel_at(n: usize) -> String {
    format!("aaaaaaaa-aaaa-7aaa-8aaa-{n:012}")
}

fn message_at(n: usize) -> String {
    format!("01900000-0000-7000-8000-{n:012}")
}

fn no_content() -> Response {
    Response {
        status: 204,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

/// The caller's communities: `COMMUNITY` first and `OTHER_COMMUNITY` second, the first holding
/// channels 1 and 2 in `CATEGORY` and 3 at its top level. Channel 1 is unread from message 2
/// to 5, channel 2 read to its newest, message 5, and channel 3 has no read state.
fn sidebar_answer(request: &Request) -> Option<Response> {
    let channel = |n: usize, sort_index: i32, category: Option<&str>| {
        record_json(
            "channel",
            json!({
                "id": channel_at(n), "name": format!("c{n}"), "community": COMMUNITY,
                "sortIndex": sort_index, "parentCategory": category,
            }),
        )
    };
    let read = |n: usize, last_read: usize| {
        json!({
            "channel": channel_at(n), "lastRead": message_at(last_read),
            "lastMessage": message_at(5), "mentions": 0,
        })
    };
    let membership = |community: &str, sort_index: i32| {
        record_json(
            "membership",
            json!({ "community": community, "user": ME, "sortIndex": sort_index }),
        )
    };
    (path(request) == "/api/v1/users/@me/communities").then(|| {
        json(
            200,
            json!({
                "data": [
                    record_json("community", json!({ "id": COMMUNITY, "name": "First" })),
                    record_json("community", json!({ "id": OTHER_COMMUNITY, "name": "Second" })),
                ],
                "included": {
                    "channels": [
                        channel(1, 0, Some(CATEGORY)),
                        channel(2, 1, Some(CATEGORY)),
                        channel(3, 0, None),
                    ],
                    "categories": [record_json(
                        "category",
                        json!({ "id": CATEGORY, "community": COMMUNITY }),
                    )],
                    "readStates": [read(1, 1), read(2, 5)],
                    "userCommunities": [
                        membership(COMMUNITY, 0),
                        membership(OTHER_COMMUNITY, 1),
                    ],
                },
            }),
        )
    })
}

fn nth_channel(n: usize) -> ChannelId {
    serde_json::from_value(json!(channel_at(n))).unwrap()
}

fn nth_message(n: usize) -> MessageId {
    serde_json::from_value(json!(message_at(n))).unwrap()
}

fn category_id() -> aspen_wire::CategoryId {
    serde_json::from_value(json!(CATEGORY)).unwrap()
}

#[test]
fn arranging_channels_holds_the_order_at_once_and_puts_back_a_refused_patch() {
    let mut h = live(
        |request| {
            let to = path(request);
            if request.method != crate::net::Method::Patch {
                return sidebar_answer(request);
            }
            if to == format!("/api/v1/channels/{}", channel_at(3)) {
                return Some(problem(403, "forbidden"));
            }
            to.starts_with("/api/v1/channels/")
                .then(|| json(200, record_json("channel", json!({ "id": channel_at(1) }))))
        },
        vec![],
    );
    // Channel 3 moves into the category at its head, 2 stays second, and 1 goes last.
    let arranged = h.pool.run_until(h.sync.arrange_channels(
        &[nth_channel(3), nth_channel(2), nth_channel(1)],
        Some(category_id()),
    ));
    assert!(arranged.is_err());
    let patched = |n: usize| h.requests(&format!("/api/v1/channels/{}", channel_at(n)));
    assert_eq!(patched(2).len(), 0);
    assert_eq!(body(&patched(1)[0]), json!({ "sortIndex": 2 }));
    assert_eq!(
        body(&patched(3)[0]),
        json!({ "sortIndex": 0, "parentCategory": CATEGORY })
    );
    let store = h.sync.store();
    let first = store.channel(nth_channel(1)).unwrap();
    assert_eq!(
        (first.sort_index, first.parent_category),
        (2, Some(category_id()))
    );
    // The refused move is put back where the deployment still has it.
    let third = store.channel(nth_channel(3)).unwrap();
    assert_eq!((third.sort_index, third.parent_category), (0, None));
}

#[test]
fn reordering_communities_patches_those_moved_and_puts_back_a_refused_one() {
    let refused = format!("/api/v1/communities/{COMMUNITY}/members/@me");
    let mut h = live(
        move |request| {
            if request.method != crate::net::Method::Patch {
                return sidebar_answer(request);
            }
            Some(if path(request) == refused {
                problem(403, "forbidden")
            } else {
                json(
                    200,
                    record_json(
                        "membership",
                        json!({ "community": OTHER_COMMUNITY, "user": ME, "sortIndex": 0 }),
                    ),
                )
            })
        },
        vec![],
    );
    let other: CommunityId = serde_json::from_value(json!(OTHER_COMMUNITY)).unwrap();
    assert_eq!(h.sync.store().community_order(other), 1);
    let reordered = h
        .pool
        .run_until(h.sync.reorder_communities(&[other, community_id()]));
    assert!(reordered.is_err());
    let sent = h.requests(&format!(
        "/api/v1/communities/{OTHER_COMMUNITY}/members/@me"
    ));
    assert_eq!(body(&sent[0]), json!({ "sortIndex": 0 }));
    assert_eq!(h.sync.store().community_order(other), 0);
    assert_eq!(h.sync.store().community_order(community_id()), 0);
    // Arranged again as it already is, nothing is sent.
    let before = h.script.sent.borrow().len();
    assert!(
        h.pool
            .run_until(h.sync.reorder_communities(&[other]))
            .is_ok()
    );
    assert_eq!(h.script.sent.borrow().len(), before);
}

#[test]
fn marking_unread_from_a_message_moves_back_at_once_and_a_refusal_lets_go() {
    let refused = format!("/api/v1/channels/{}/read-states/@me", channel_at(2));
    let mut h = live(
        move |request| {
            let to = path(request);
            if !to.ends_with("/read-states/@me") {
                return sidebar_answer(request);
            }
            Some(match request.method {
                crate::net::Method::Put if to == refused => problem(403, "forbidden"),
                crate::net::Method::Put => no_content(),
                _ => json(
                    200,
                    json!({
                        "channel": channel_at(2), "lastRead": message_at(5),
                        "lastMessage": message_at(5), "mentions": 0,
                    }),
                ),
            })
        },
        vec![],
    );
    // A read of channel 1 not yet reported would undo the marking, so it is dropped.
    h.sync.mark_read(nth_channel(1), nth_message(4));
    let marked = h
        .pool
        .run_until(h.sync.mark_unread(nth_channel(1), Some(nth_message(3))));
    assert!(marked.is_ok());
    {
        let store = h.sync.store();
        let state = store.read_state(nth_channel(1)).unwrap();
        // Just before message 3, whose id here is one past message 2's.
        assert_eq!(state.last_read, nth_message(2));
        assert_eq!(state.last_message, Some(nth_message(5)));
        assert!(store.unread(nth_channel(1)) && store.unread_held(nth_channel(1)));
    }
    let sent = h.requests(&format!(
        "/api/v1/channels/{}/read-states/@me",
        channel_at(1)
    ));
    assert_eq!(sent.len(), 1);
    assert_eq!(body(&sent[0]), json!({ "unreadFrom": message_at(3) }));
    h.sync.flush_reads();
    h.run();
    assert_eq!(
        h.requests(&format!(
            "/api/v1/channels/{}/read-states/@me",
            channel_at(1)
        ))
        .len(),
        1
    );

    let refused = h.pool.run_until(h.sync.mark_unread(nth_channel(2), None));
    assert!(refused.is_err());
    h.run();
    let store = h.sync.store();
    assert!(!store.unread_held(nth_channel(2)));
    assert!(!store.unread(nth_channel(2)));
    let to_two = h.requests(&format!(
        "/api/v1/channels/{}/read-states/@me",
        channel_at(2)
    ));
    assert_eq!(body(&to_two[0]), json!({ "unreadNewest": true }));
    assert_eq!(to_two.len(), 2, "the refusal reads the state back");
}

#[test]
fn marking_channels_read_reports_the_unread_alone_together() {
    let mut h = live(
        |request| {
            if path(request) == "/api/v1/users/@me/read-states" {
                return Some(no_content());
            }
            sidebar_answer(request)
        },
        vec![],
    );
    let marked = h.pool.run_until(h.sync.mark_channels_read(&[
        nth_channel(1),
        nth_channel(2),
        nth_channel(3),
    ]));
    assert!(marked.is_ok());
    let sent = h.requests("/api/v1/users/@me/read-states");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        body(&sent[0]),
        json!({ "positions": [{ "channel": channel_at(1), "lastRead": message_at(5) }] })
    );
    assert!(!h.sync.store().unread(nth_channel(1)));
}

#[test]
fn the_tags_a_read_leaves_come_in_its_event_and_are_read_only_from_an_older_deployment() {
    let state_path = format!("/api/v1/channels/{}/read-states/@me", channel_at(1));
    let answered = state_path.clone();
    let mut h = live(
        move |request| {
            if path(request) != answered {
                return sidebar_answer(request);
            }
            Some(match request.method {
                crate::net::Method::Put => no_content(),
                _ => json(
                    200,
                    json!({
                        "channel": channel_at(1), "lastRead": message_at(4),
                        "lastMessage": message_at(5), "mentions": 1,
                    }),
                ),
            })
        },
        vec![],
    );
    let gets = |h: &Harness| {
        h.requests(&state_path)
            .iter()
            .filter(|request| request.method == crate::net::Method::Get)
            .count()
    };
    let tagged = |mentions: i32| {
        h.sync.write(|store| {
            store.put_read_state(
                serde_json::from_value(json!({
                    "channel": channel_at(1), "lastRead": message_at(1),
                    "lastMessage": message_at(5), "mentions": mentions,
                }))
                .unwrap(),
            )
        })
    };
    tagged(3);
    // Read on this device: the report is all it sends, and its own `channelRead` the count.
    h.sync.mark_read(nth_channel(1), nth_message(2));
    h.sync.flush_reads();
    h.run();
    h.sync.on_event(
        serde_json::from_value(json!({
            "serverEvent": "channelRead", "channel": channel_at(1),
            "lastRead": message_at(2), "mentions": 2,
        }))
        .unwrap(),
    );
    h.run();
    assert_eq!(h.sync.store().mentions(nth_channel(1)), 2);
    assert!(!h.runtime.waiting().contains(&COMMIT_ALLOWANCE));
    assert_eq!(gets(&h), 0, "the count comes with the event");

    // A deployment that predates the count: the state is read again once the read is committed.
    h.sync.on_event(
        serde_json::from_value(json!({
            "serverEvent": "channelRead", "channel": channel_at(1), "lastRead": message_at(3),
        }))
        .unwrap(),
    );
    h.run();
    h.commit();
    assert_eq!(gets(&h), 1);
    assert_eq!(h.sync.store().mentions(nth_channel(1)), 1);
}

#[test]
fn folding_a_category_and_every_category_puts_and_opening_deletes() {
    let mut h = live(
        |request| {
            let to = path(request);
            if !to.contains("collapses") {
                return None;
            }
            Some(match request.method {
                crate::net::Method::Put if to.starts_with("/api/v1/categories/") => json(
                    201,
                    json!({ "category": CATEGORY, "collapsedAt": SERVER_TIME }),
                ),
                crate::net::Method::Put => json(200, json!({ "categories": [] })),
                _ => no_content(),
            })
        },
        vec![],
    );
    let one = format!("/api/v1/categories/{CATEGORY}/collapses/@me");
    let all = format!("/api/v1/communities/{COMMUNITY}/category-collapses/@me");
    for collapsed in [true, false] {
        let folded = h
            .pool
            .run_until(h.sync.set_category_collapsed(category_id(), collapsed));
        assert!(folded.is_ok(), "{folded:?}");
        let folded = h.pool.run_until(
            h.sync
                .set_all_categories_collapsed(community_id(), collapsed),
        );
        assert!(folded.is_ok(), "{folded:?}");
    }
    let methods = |to: &str| {
        h.requests(to)
            .iter()
            .map(|request| request.method)
            .collect::<Vec<_>>()
    };
    let put_then_delete = [crate::net::Method::Put, crate::net::Method::Delete];
    assert_eq!(methods(&one), put_then_delete);
    assert_eq!(methods(&all), put_then_delete);
}

const NOBODY: &str = "11111111-1111-7111-8111-000000000003";
const BROKEN: &str = "11111111-1111-7111-8111-000000000004";

/// `GET /users`: everyone asked for whom the deployment has, in the order asked; `BROKEN` among
/// them fails the read.
fn people(request: &Request) -> Option<Response> {
    if path(request) != "/api/v1/users" {
        return None;
    }
    let asked = the_query(request, "filter[id]").unwrap_or_default();
    let asked: Vec<&str> = asked.split(',').collect();
    if asked.contains(&BROKEN) {
        return Some(problem(500, "internal"));
    }
    let found: Vec<Value> = asked
        .iter()
        .filter(|id| **id == AUTHOR || **id == FRIEND)
        .map(|id| record_json("user", json!({ "id": id, "name": format!("name of {id}") })))
        .collect();
    Some(json(200, json!({ "data": found })))
}

const FRIEND: &str = "11111111-1111-7111-8111-000000000005";

fn asked_for(h: &Harness) -> Vec<String> {
    h.requests("/api/v1/users")
        .iter()
        .map(|request| the_query(request, "filter[id]").unwrap_or_default())
        .collect()
}

#[test]
fn people_asked_for_together_are_read_once_in_one_read_and_one_not_there_is_none() {
    let mut h = live(people, vec![]);
    h.sync.ensure_user(user_id(AUTHOR));
    h.sync.ensure_user(user_id(FRIEND));
    let found = h
        .pool
        .run_until(
            h.sync
                .load_users(&[user_id(AUTHOR), user_id(NOBODY), user_id(AUTHOR)]),
        )
        .unwrap();
    let names: Vec<Option<String>> = found
        .into_iter()
        .map(|user| user.map(|user| crate::identity::username(&user).to_owned()))
        .collect();
    let author = format!("name of {AUTHOR}");
    assert_eq!(names, vec![Some(author.clone()), None, Some(author)]);
    assert_eq!(asked_for(&h), vec![format!("{AUTHOR},{FRIEND},{NOBODY}")]);
    assert!(h.sync.store().user(user_id(FRIEND)).is_some());
    // All three are known now: none is asked for again.
    h.pool
        .run_until(h.sync.load_users(&[user_id(AUTHOR), user_id(NOBODY)]))
        .unwrap();
    h.sync.ensure_user(user_id(FRIEND));
    h.run();
    assert_eq!(h.requests("/api/v1/users").len(), 1);
    assert!(h.sync.store().missing(Missing::User(user_id(NOBODY))));
}

#[test]
fn people_are_read_as_many_at_once_as_the_deployment_allows() {
    let mut h = live(people, vec![]);
    let per_read = aspen_wire::limits::LIMITS.users_per_read as usize;
    let many: Vec<UserId> = (0..per_read + 1)
        .map(|n| user_id(&format!("11111111-1111-7111-8111-{:012}", 100 + n)))
        .collect();
    h.pool.run_until(h.sync.load_users(&many)).unwrap();
    let reads = asked_for(&h);
    assert_eq!(
        reads
            .iter()
            .map(|ids| ids.split(',').count())
            .collect::<Vec<_>>(),
        vec![per_read, 1]
    );
    assert!(
        many.iter()
            .all(|id| h.sync.store().missing(Missing::User(*id)))
    );
}

#[test]
fn a_read_of_people_that_fails_says_so_and_is_tried_again_when_asked() {
    let mut h = live(people, vec![]);
    let read = h
        .pool
        .run_until(h.sync.load_users(&[user_id(AUTHOR), user_id(BROKEN)]));
    assert!(read.is_err());
    assert!(!h.sync.store().missing(Missing::User(user_id(BROKEN))));
    assert!(h.sync.store().user(user_id(AUTHOR)).is_none());
    assert!(
        h.pool
            .run_until(h.sync.load_users(&[user_id(BROKEN)]))
            .is_err()
    );
    assert_eq!(h.requests("/api/v1/users").len(), 2);
}

fn plugin_event(sequence: u64, plugin: &str) -> Incoming {
    event(
        sequence,
        json!({
            "serverEvent": "pluginEvent", "plugin": plugin, "kind": "moved",
            "channel": CHANNEL, "community": null, "payload": { "to": "e4" },
        }),
    )
}

#[test]
fn a_plugin_s_events_reach_each_listener_until_it_stops_listening() {
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![
            ready(true, None),
            caught_up(),
            plugin_event(1, "org.example.chess"),
        ])],
    );
    let first = Rc::new(RefCell::new(Vec::new()));
    let second = Rc::new(RefCell::new(Vec::new()));
    let noted = Rc::clone(&first);
    let listening = h.sync.on_plugin_event(Rc::new(move |event: &PluginEvent| {
        noted.borrow_mut().push(event.clone())
    }));
    let noted = Rc::clone(&second);
    let stopped = h.sync.on_plugin_event(Rc::new(move |event: &PluginEvent| {
        noted.borrow_mut().push(event.clone())
    }));
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    let expected = PluginEvent {
        plugin: "org.example.chess".into(),
        kind: "moved".into(),
        channel: Some(channel_id()),
        community: None,
        payload: json!({ "to": "e4" }),
    };
    assert_eq!(*first.borrow(), vec![expected.clone()]);
    assert_eq!(*second.borrow(), vec![expected]);
    drop(stopped);
    h.sync.on_event(
        serde_json::from_value(json!({
            "serverEvent": "pluginEvent", "plugin": "org.example.chess", "kind": "resigned",
            "channel": null, "community": COMMUNITY, "payload": null,
        }))
        .unwrap(),
    );
    assert_eq!(first.borrow().len(), 2);
    assert_eq!(first.borrow()[1].community, Some(community_id()));
    assert_eq!(second.borrow().len(), 1);
    drop(listening);
}

#[test]
fn the_homes_word_of_other_deployments_reaches_its_listener_and_changes_nothing_held() {
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![
            ready(true, None),
            caught_up(),
            event(
                1,
                json!({ "serverEvent": "foreignDeploymentsChanged", "domain": "b.example", "used": true }),
            ),
            event(
                2,
                json!({
                    "serverEvent": "foreignDmJoined", "domain": "b.example", "channel": CHANNEL,
                    "byName": "ana", "byDisplayName": null,
                }),
            ),
        ])],
    );
    let heard = Rc::new(RefCell::new(Vec::new()));
    let noted = Rc::clone(&heard);
    h.sync
        .on_foreign(Rc::new(move |notice| noted.borrow_mut().push(notice)));
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    assert_eq!(
        *heard.borrow(),
        [
            ForeignNotice::Deployments {
                domain: "b.example".into(),
                used: true
            },
            ForeignNotice::Dm {
                domain: "b.example".into(),
                channel: channel_id()
            },
        ]
    );
    assert!(h.sync.store().channel(channel_id()).is_none());
}

/// A sync on `b.example`, made abroad from `home`'s, whose requests `script` answers and whose
/// stream opens live.
fn abroad_of(home: &Harness, script: &Rc<Script>) -> (Sync, Rc<Scripted>) {
    let sessions = MemorySessionStore::default();
    sessions.save(&Session {
        server: Some("https://b.example".into()),
        ..home.sync.client().session().unwrap()
    });
    let client = Client::new(ClientOptions {
        base_url: "https://b.example".into(),
        loopback_plain_text: false,
        transport: Rc::new(ScriptedTransport(Rc::clone(script))),
        runtime: Rc::clone(&home.runtime) as Rc<dyn Runtime>,
        sessions: Box::new(sessions),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(Solved(None)),
    })
    .unwrap();
    let spawner = home.pool.spawner();
    let connector = Scripted::new(vec![Connection::open(vec![ready(true, None), caught_up()])]);
    let abroad = Sync::abroad(
        client,
        Rc::clone(&home.runtime) as Rc<dyn Runtime>,
        Rc::clone(&connector) as Rc<dyn crate::net::stream::Connector>,
        Rc::new(move |work| spawner.spawn_local(work).unwrap()),
        &home.sync,
    )
    .unwrap();
    (abroad, connector)
}

#[test]
fn a_sync_abroad_installs_nothing_from_a_deployment_sharing_no_protocol_version() {
    let home = live(|_| None, vec![]);
    let script = Script::new(|request| {
        if path(request) == "/api/v1/auth/methods" {
            let mut answer: Value = serde_json::from_slice(&methods(None).body).unwrap();
            answer["protocol"] = json!({ "version": 4, "minimum": 2 });
            json(200, answer)
        } else {
            empty(request)
        }
    });
    let (abroad, _) = abroad_of(&home, &script);
    abroad.start();
    let mut home = home;
    home.run();
    assert_eq!(abroad.status(), Status::Failed);
    assert!(matches!(
        abroad.last_error(),
        Some(Error::Unrecognized {
            operation: "authMethods"
        })
    ));
    assert!(abroad.store().me().is_none());
}

#[test]
fn a_sync_abroad_holds_and_follows_the_homes_preferences_and_neither_reads_nor_clears_them() {
    use crate::preferences::TYPING_NOTICES;
    let mut home = live(
        |request| {
            (path(request) == "/api/v1/users/@me/preferences").then(|| {
                json(
                    200,
                    json!({ "values": { "privacy.typingNotices": false }, "updatedAt": "2027-01-15T08:00:00Z" }),
                )
            })
        },
        vec![],
    );
    assert!(!home.sync.preferences().account(&TYPING_NOTICES));
    let script = Script::new(empty);
    let (abroad, connector) = abroad_of(&home, &script);
    abroad.start();
    home.run();
    assert_eq!(abroad.status(), Status::Live, "{:?}", abroad.last_error());
    assert!(
        !script
            .paths()
            .iter()
            .any(|sent| sent.ends_with("/preferences"))
    );
    assert!(!abroad.preferences().account(&TYPING_NOTICES));

    // Typing notices follow the home's preference abroad too: kept quiet while it is off, and
    // turning it off at home says the caller stopped there.
    let channel = channel_id();
    forget_told(&connector);
    abroad.note_typing(channel);
    assert_eq!(told(&connector), vec![], "typing notices are off at home");
    home.sync
        .install_account_preferences(typing_notices(true, "2027-01-15T09:00:00Z"));
    abroad.note_typing(channel);
    home.sync
        .install_account_preferences(typing_notices(false, "2027-01-15T10:00:00Z"));
    assert_eq!(
        told(&connector),
        vec![
            ClientMessage::Typing {
                channel_id: channel
            },
            ClientMessage::StoppedTyping {
                channel_id: channel
            },
        ]
    );

    abroad.stop();
    assert!(home.sync.preferences().account_loaded());
    assert!(!home.sync.preferences().account(&TYPING_NOTICES));
}

#[test]
fn a_topic_is_shown_while_a_subscription_to_it_is_held() {
    let h = harness(|_| None, vec![]);
    let window = Topic::Messages(channel_id());
    let first = h.sync.show(window.clone());
    let second = h.sync.show(window.clone());
    drop(first);
    assert!(
        h.sync.store().shown(&window),
        "one subscription is still held"
    );
    drop(second);
    assert!(!h.sync.store().shown(&window));
}

#[test]
fn a_shown_set_follows_what_its_view_draws_and_lets_go_when_dropped() {
    let h = harness(|_| None, vec![]);
    let message = |n: u8| {
        Topic::Message(
            serde_json::from_value(json!(format!("01900000-0000-7000-8000-0000000000{n:02}")))
                .unwrap(),
        )
    };
    let mut set = ShownSet::new(h.sync.clone());
    set.settle([message(1), message(2)]);
    set.settle([message(2), message(3)]);
    {
        let store = h.sync.store();
        assert!(!store.shown(&message(1)), "no longer drawn");
        assert!(store.shown(&message(2)) && store.shown(&message(3)));
    }
    // Something else showing the same message keeps it shown after the set lets go.
    let elsewhere = h.sync.show(message(3));
    drop(set);
    let store = h.sync.store();
    assert!(!store.shown(&message(2)));
    assert!(store.shown(&message(3)));
    drop(store);
    drop(elsewhere);
}

#[test]
fn a_channel_read_says_it_is_there_or_gone_and_a_failure_says_nothing_of_it() {
    const HERE: &str = "aaaaaaaa-aaaa-7aaa-8aaa-0000000000a1";
    const REFUSED: &str = "aaaaaaaa-aaaa-7aaa-8aaa-0000000000a2";
    const FAILING: &str = "aaaaaaaa-aaaa-7aaa-8aaa-0000000000a3";
    let mut h = live(
        |request| match path(request).strip_prefix("/api/v1/channels/") {
            Some(HERE) => Some(json(
                200,
                record_json("channel", json!({ "id": HERE, "community": COMMUNITY })),
            )),
            Some(REFUSED) => Some(problem(403, "forbidden")),
            Some(FAILING) => Some(problem(500, "internalError")),
            _ => None,
        },
        vec![],
    );
    let id = |written: &str| -> ChannelId { serde_json::from_value(json!(written)).unwrap() };
    h.pool.run_until(h.sync.read_channel(id(HERE))).unwrap();
    assert!(h.sync.store().channel(id(HERE)).is_some());
    h.pool.run_until(h.sync.read_channel(id(REFUSED))).unwrap();
    assert!(h.sync.store().missing(Missing::Channel(id(REFUSED))));
    assert!(h.pool.run_until(h.sync.read_channel(id(FAILING))).is_err());
    let store = h.sync.store();
    assert!(store.channel(id(FAILING)).is_none());
    assert!(!store.missing(Missing::Channel(id(FAILING))));
}

#[test]
fn a_communitys_notification_level_is_set_and_reset_and_held_at_once() {
    use aspen_wire::notification_setting::NotificationLevel;
    let setting = format!("/api/v1/communities/{COMMUNITY}/notification-settings/@me");
    let answered = setting.clone();
    let refused = Rc::new(Cell::new(false));
    let refusing = Rc::clone(&refused);
    let mut h = live(
        move |request| {
            (path(request) == answered).then(|| match (refusing.get(), request.method) {
                (true, _) => problem(403, "forbidden"),
                (false, crate::net::Method::Put) => json(
                    200,
                    json!({
                        "community": COMMUNITY, "category": null, "channel": null,
                        "level": "tags",
                    }),
                ),
                (false, _) => Response {
                    status: 204,
                    headers: Vec::new(),
                    body: Vec::new(),
                },
            })
        },
        vec![],
    );
    let level = |h: &Harness| h.sync.store().community_notification_level(community_id());
    assert_eq!(level(&h), None);
    h.pool
        .run_until(
            h.sync
                .set_community_notifications(community_id(), Some(NotificationLevel::Tags)),
        )
        .unwrap();
    let sent = h.requests(&setting);
    assert_eq!(sent[0].method, crate::net::Method::Put);
    let body: Value = serde_json::from_slice(sent[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body, json!({ "level": "tags" }));
    assert_eq!(level(&h), Some(NotificationLevel::Tags));
    // A refusal leaves the level held as it was.
    refused.set(true);
    assert!(
        h.pool
            .run_until(h.sync.set_community_notifications(community_id(), None))
            .is_err()
    );
    assert_eq!(level(&h), Some(NotificationLevel::Tags));
    refused.set(false);
    h.pool
        .run_until(h.sync.set_community_notifications(community_id(), None))
        .unwrap();
    assert_eq!(h.requests(&setting)[2].method, crate::net::Method::Delete);
    assert_eq!(level(&h), None);
}

mod committed;
mod joining;
mod uploads;

/// A deployment where the caller has two DMs, listed a page each, whose read states it counts
/// with `mentions` once the caller has blocked someone, and whose communities read answers
/// `communities` then.
fn blocking_deployment(
    blocked: Rc<Cell<bool>>,
    communities: Rc<Cell<u16>>,
) -> impl Fn(&Request) -> Option<Response> + 'static {
    const DMS: [&str; 2] = [
        "b10cb10c-b10c-7b10-8b10-000000000001",
        "b10cb10c-b10c-7b10-8b10-000000000002",
    ];
    move |request| match path(request).as_str() {
        "/api/v1/users/@me/dms" => {
            let page = usize::from(the_query(request, "cursor").is_some());
            let mentions = if blocked.get() { 0 } else { 3 };
            Some(json(
                200,
                json!({
                    "data": [record_json("channel", json!({ "id": DMS[page], "ty": "dm", "recipients": [ME, AUTHOR] }))],
                    "included": { "readStates": [{
                        "channel": DMS[page], "lastRead": message_at(1), "lastMessage": message_at(2),
                        "mentions": mentions,
                    }] },
                    "nextCursor": if page == 0 { json!("second") } else { Value::Null },
                }),
            ))
        }
        "/api/v1/users/@me/communities" if blocked.get() && communities.get() != 200 => {
            Some(problem(communities.get(), "serverBusy"))
        }
        _ => None,
    }
}

fn blocked_event(blocked: bool) -> ServerEvent {
    serde_json::from_value(
        json!({ "serverEvent": "userBlockChanged", "user": AUTHOR, "blocked": blocked }),
    )
    .unwrap()
}

fn mentions(h: &Harness, page: usize) -> Option<i32> {
    const DMS: [&str; 2] = [
        "b10cb10c-b10c-7b10-8b10-000000000001",
        "b10cb10c-b10c-7b10-8b10-000000000002",
    ];
    let dm: ChannelId = serde_json::from_value(json!(DMS[page])).unwrap();
    h.sync.store().read_state(dm).map(|state| state.mentions)
}

#[test]
fn a_block_reads_again_the_read_state_of_every_dm_held() {
    let blocked = Rc::new(Cell::new(false));
    let mut h = live(
        blocking_deployment(Rc::clone(&blocked), Rc::new(Cell::new(200))),
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_more_dms()).is_ok());
    assert_eq!((mentions(&h, 0), mentions(&h, 1)), (Some(3), Some(3)));
    blocked.set(true);
    h.sync.on_event(blocked_event(true));
    h.run();
    h.commit();
    assert_eq!((mentions(&h, 0), mentions(&h, 1)), (Some(0), Some(0)));
}

#[test]
fn a_block_answered_after_its_event_and_a_slow_commit_is_read_again() {
    let blocked = Rc::new(Cell::new(false));
    let deployment = blocking_deployment(Rc::clone(&blocked), Rc::new(Cell::new(200)));
    let block = format!("/api/v1/users/@me/blocks/{AUTHOR}");
    let mut h = live(
        move |request| {
            if path(request) == block && request.method == crate::net::Method::Put {
                return Some(json(
                    201,
                    json!({ "user": AUTHOR, "createdAt": "2026-01-01T00:00:00Z" }),
                ));
            }
            deployment(request)
        },
        vec![],
    );
    assert!(h.pool.run_until(h.sync.load_more_dms()).is_ok());
    h.sync.on_event(blocked_event(true));
    h.run();
    h.commit();
    assert_eq!(
        mentions(&h, 0),
        Some(3),
        "the event's read came before the commit"
    );
    blocked.set(true);
    assert!(
        h.pool
            .run_until(h.sync.set_blocked(author_id(), true))
            .is_ok()
    );
    h.run();
    assert_eq!(
        (mentions(&h, 0), mentions(&h, 1)),
        (Some(0), Some(0)),
        "the answer, which proves the commit, reads again though the store held the block"
    );
}

#[test]
fn a_block_reads_again_the_reactions_of_windows_shown_and_of_the_rest_once_shown() {
    let blocked = Rc::new(Cell::new(false));
    let deployment = blocking_deployment(Rc::clone(&blocked), Rc::new(Cell::new(200)));
    let messages = history(Rc::new(Cell::new(200)));
    let mut h = live(
        move |request| deployment(request).or_else(|| messages(request)),
        vec![],
    );
    let around = |h: &Harness| {
        h.requests(&format!("/api/v1/channels/{CHANNEL}/messages"))
            .iter()
            .filter(|request| the_query(request, "around").is_some())
            .count()
    };
    assert!(h.pool.run_until(h.sync.load_latest(channel_id())).is_ok());
    blocked.set(true);
    h.sync.on_event(blocked_event(true));
    h.run();
    h.commit();
    assert_eq!(mentions(&h, 0), Some(0), "the read states are read at once");
    assert_eq!(around(&h), 0, "no view shows the window");
    let shown = h.sync.show(Topic::Messages(channel_id()));
    h.run();
    let once = around(&h);
    assert!(once > 0, "read as a view shows it");
    drop(shown);
    let shown = h.sync.show(Topic::Messages(channel_id()));
    h.run();
    assert_eq!(around(&h), once, "and only once");
    h.sync.on_event(blocked_event(false));
    h.run();
    h.commit();
    assert_eq!(around(&h), 2 * once, "a window shown is read at once");
    drop(shown);
}

#[test]
fn a_block_whose_reread_fails_for_a_while_tries_again_after_a_spread_wait() {
    let (blocked, communities) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(503)));
    let mut h = live(
        blocking_deployment(Rc::clone(&blocked), Rc::clone(&communities)),
        vec![],
    );
    blocked.set(true);
    h.sync.on_event(blocked_event(true));
    h.run();
    h.commit();
    // Nothing is kept of a read that failed, and nothing claims it was read.
    assert_eq!(mentions(&h, 0), Some(3));
    assert_eq!(h.sync.status(), Status::Live);
    communities.set(200);
    // The first wait is anywhere within a second; the harness's `random` of 1 takes all of it.
    h.pass(1_000, Duration::from_secs(1));
    assert_eq!(mentions(&h, 0), Some(0));
}

#[test]
fn a_block_whose_reread_is_refused_reads_everything_again() {
    let (blocked, communities) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(403)));
    let mut h = live(
        blocking_deployment(Rc::clone(&blocked), Rc::clone(&communities)),
        vec![],
    );
    let bootstraps = h.asked("/api/v1/users/@me");
    blocked.set(true);
    h.sync.on_event(blocked_event(true));
    h.run();
    h.commit();
    assert!(h.heard.statuses.borrow().contains(&Status::Resyncing));
    assert_eq!(h.asked("/api/v1/users/@me"), bootstraps + 1);
}

#[test]
fn an_override_saved_here_keeps_the_permissions_a_newer_deployment_added() {
    use aspen_wire::RoleId;
    use aspen_wire::message_enum::ChannelOverride;
    use aspen_wire::message_enum::server_event::ChannelOverrideEvent;
    use aspen_wire::permissions::Permissions;
    const ROLE: &str = "eeeeeeee-eeee-7eee-8eee-000000000001";
    let role: RoleId = serde_json::from_value(json!(ROLE)).unwrap();
    let channel: ChannelId = serde_json::from_value(json!(CHANNEL)).unwrap();
    let mut h = live(|_| None, vec![]);
    let held: ChannelOverride = serde_json::from_value(json!({
        "channel": CHANNEL,
        "role": ROLE,
        "allow": ["sendMessages", "moderateForums"],
        "deny": ["attachFiles", "pinThreads"],
    }))
    .unwrap();
    h.sync
        .on_event(ServerEvent::ChannelOverride(ChannelOverrideEvent::Create(
            held,
        )));
    h.run();
    let saving = h.sync.set_override(
        OverrideTarget::Channel(channel),
        role,
        Some((Permissions::ADD_REACTIONS, Permissions::empty())),
    );
    let _ = h.pool.run_until(saving);
    let sent = h.requests(&format!("/api/v1/channels/{CHANNEL}/overrides/{ROLE}"));
    let [request] = &sent[..] else {
        panic!("sent {sent:?} of {:?}", h.script.paths());
    };
    let body: Value = serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        body,
        json!({ "allow": ["addReactions", "moderateForums"], "deny": ["pinThreads"] })
    );
}

#[test]
fn the_call_hears_of_ended_calls_and_of_server_mutes_of_the_caller_alone() {
    const SESSION: &str = "dddddddd-dddd-7ddd-8ddd-000000000001";
    let mute = |user: &str| {
        json!({
            "serverEvent": "voiceMute", "type": "create", "community": COMMUNITY, "user": user,
            "mutedBy": AUTHOR, "mutedAt": SERVER_TIME,
        })
    };
    let told: Rc<RefCell<Vec<CallEvent>>> = Rc::default();
    let mut h = harness(
        |_| None,
        vec![Connection::open(vec![
            ready(true, None),
            caught_up(),
            event(
                1,
                json!({
                    "serverEvent": "voiceSessionEnded", "id": SESSION, "channel": CHANNEL,
                    "reason": "idle",
                }),
            ),
            event(2, mute(AUTHOR)),
            event(3, mute(ME)),
            event(
                4,
                json!({
                    "serverEvent": "voiceMute", "type": "delete", "community": COMMUNITY,
                    "user": ME,
                }),
            ),
        ])],
    );
    let telling = Rc::clone(&told);
    h.sync
        .on_call_event(Rc::new(move |event| telling.borrow_mut().push(event)));
    h.sync.start();
    h.run();
    assert_eq!(
        *told.borrow(),
        vec![
            CallEvent::SessionEnded {
                session: serde_json::from_value(json!(SESSION)).unwrap(),
                channel: channel_id(),
                reason: VoiceSessionEndReason::Idle,
            },
            CallEvent::ServerMuted {
                community: community_id(),
                muted: true,
            },
            CallEvent::ServerMuted {
                community: community_id(),
                muted: false,
            },
        ]
    );
}

const SHOWN_APART: &str = "4040aaaa-aaaa-7aaa-8aaa-000000000001";
const NOT_APART: &str = "4040aaaa-aaaa-7aaa-8aaa-000000000002";

/// What tells of `COMMUNITY` with a role shown apart and one not, and `AUTHOR` among its
/// members, then of `frames`.
fn roles_heard(frames: Vec<Value>) -> Vec<Incoming> {
    let created = |kind: &str, server_event: &str, fields: Value| {
        let mut created = record_json(kind, fields);
        created["serverEvent"] = json!(server_event);
        created["type"] = json!("create");
        created
    };
    let role = |id: &str, hoist: bool, position: i32| {
        created(
            "role",
            "role",
            json!({ "id": id, "community": COMMUNITY, "hoist": hoist, "position": position }),
        )
    };
    let member = created(
        "membership",
        "userCommunity",
        json!({ "community": COMMUNITY, "user": AUTHOR, "roles": [] }),
    );
    let mut heard = vec![
        event(1, community_created()),
        event(2, role(SHOWN_APART, true, 2)),
        event(3, role(NOT_APART, false, 1)),
        event(4, member),
    ];
    heard.extend(
        frames
            .into_iter()
            .enumerate()
            .map(|(at, frame)| event(5 + at as u64, frame)),
    );
    heard
}

/// A sync gone live hearing [`roles_heard`] of `frames`, a view showing the community's member
/// sample throughout when `shown`, over a deployment answering by `respond` first.
fn with_roles_over(
    respond: impl Fn(&Request) -> Option<Response> + 'static,
    frames: Vec<Value>,
    shown: bool,
) -> (Harness, Option<MemberSampleShown>) {
    let mut heard = vec![ready(true, None), caught_up()];
    heard.extend(roles_heard(frames));
    let mut h = harness(respond, vec![Connection::open(heard)]);
    let shown = shown.then(|| h.sync.show_member_sample(community_id()));
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live, "{:?}", h.sync.last_error());
    (h, shown)
}

/// [`with_roles_over`] a deployment answering the member sample with none, the sample shown
/// throughout.
fn with_roles(frames: Vec<Value>) -> (Harness, Option<MemberSampleShown>) {
    with_roles_over(no_sample, frames, true)
}

/// Answers a read of `COMMUNITY`'s member sample with no members.
fn no_sample(request: &Request) -> Option<Response> {
    (path(request) == format!("/api/v1/communities/{COMMUNITY}/members")).then(|| {
        json(
            200,
            json!({ "data": [], "included": {}, "nextCursor": null }),
        )
    })
}

#[test]
fn a_change_to_a_role_shown_apart_reads_the_member_sample_again_once_within_the_spread() {
    let members = format!("/api/v1/communities/{COMMUNITY}/members");
    let moved = json!({
        "serverEvent": "role", "type": "update", "id": SHOWN_APART, "position": 3,
    });
    let given = json!({
        "serverEvent": "userCommunity", "type": "update",
        "community": COMMUNITY, "user": AUTHOR, "roles": [SHOWN_APART],
    });
    let (mut h, _shown) = with_roles(vec![moved, given]);
    assert_eq!(
        h.asked(&members),
        0,
        "nothing is read before the spread runs out"
    );
    h.pass(10_000, MEMBER_RESAMPLE_SPREAD);
    assert_eq!(
        h.asked(&members),
        1,
        "two changes meanwhile read the sample once"
    );
}

#[test]
fn a_change_to_a_role_shown_apart_or_not_is_told_apart() {
    let members = format!("/api/v1/communities/{COMMUNITY}/members");
    let changes = [
        (
            "a role not shown apart moving",
            json!({ "serverEvent": "role", "type": "update", "id": NOT_APART, "position": 5 }),
            false,
        ),
        (
            "a role coming to be shown apart",
            json!({ "serverEvent": "role", "type": "update", "id": NOT_APART, "hoist": true }),
            true,
        ),
        (
            "a role shown apart going",
            json!({ "serverEvent": "role", "type": "delete", "id": SHOWN_APART }),
            true,
        ),
        (
            "a role not shown apart given",
            json!({
                "serverEvent": "userCommunity", "type": "update",
                "community": COMMUNITY, "user": AUTHOR, "roles": [NOT_APART],
            }),
            false,
        ),
        (
            "a nickname changed",
            json!({
                "serverEvent": "userCommunity", "type": "update",
                "community": COMMUNITY, "user": AUTHOR, "nickname": "Ash",
            }),
            false,
        ),
    ];
    for (what, change, resamples) in changes {
        let (mut h, _shown) = with_roles(vec![change]);
        h.runtime.end_waits(MEMBER_RESAMPLE_SPREAD);
        h.run();
        assert_eq!(h.asked(&members), usize::from(resamples), "{what}");
    }
}

#[test]
fn a_change_while_no_view_shows_the_member_sample_marks_it_and_the_next_view_reads_it() {
    let members = format!("/api/v1/communities/{COMMUNITY}/members");
    let given = json!({
        "serverEvent": "userCommunity", "type": "update",
        "community": COMMUNITY, "user": AUTHOR, "roles": [SHOWN_APART],
    });
    let (mut h, _) = with_roles_over(no_sample, vec![given], false);
    for wait in h.runtime.waiting() {
        h.runtime.end_waits(wait);
    }
    h.run();
    assert_eq!(h.asked(&members), 0, "no view shows it");
    let shown = h.sync.show_member_sample(community_id());
    h.run();
    assert_eq!(h.asked(&members), 1, "read as a view shows it, at once");
    let again = h.sync.show_member_sample(community_id());
    drop((shown, again));
    let _shown = h.sync.show_member_sample(community_id());
    h.run();
    assert_eq!(h.asked(&members), 1, "read, it is current again");
}

#[test]
fn a_resample_due_once_no_view_shows_the_sample_marks_it_instead() {
    let members = format!("/api/v1/communities/{COMMUNITY}/members");
    let moved = json!({
        "serverEvent": "role", "type": "update", "id": SHOWN_APART, "position": 3,
    });
    let (mut h, shown) = with_roles(vec![moved]);
    drop(shown);
    h.pass(10_000, MEMBER_RESAMPLE_SPREAD);
    assert_eq!(h.asked(&members), 0);
    let _shown = h.sync.show_member_sample(community_id());
    h.run();
    assert_eq!(h.asked(&members), 1);
}

#[test]
fn a_sample_read_that_fails_leaves_it_out_of_date_for_the_next_view() {
    let members = format!("/api/v1/communities/{COMMUNITY}/members");
    let refused = members.clone();
    let given = json!({
        "serverEvent": "userCommunity", "type": "update",
        "community": COMMUNITY, "user": AUTHOR, "roles": [SHOWN_APART],
    });
    let (mut h, _) = with_roles_over(
        move |request| (path(request) == refused).then(|| problem(503, "serverBusy")),
        vec![given],
        false,
    );
    let shown = h.sync.show_member_sample(community_id());
    h.run();
    assert_eq!(h.asked(&members), 1);
    drop(shown);
    let _shown = h.sync.show_member_sample(community_id());
    h.run();
    assert_eq!(h.asked(&members), 2);
}

#[test]
fn a_bootstrap_reads_every_sample_anew_and_leaves_none_out_of_date() {
    let members = format!("/api/v1/communities/{COMMUNITY}/members");
    let given = json!({
        "serverEvent": "userCommunity", "type": "update",
        "community": COMMUNITY, "user": AUTHOR, "roles": [SHOWN_APART],
    });
    let mut first = vec![ready(true, None), caught_up()];
    first.extend(roles_heard(vec![given]));
    let mut h = harness(
        |_| None,
        vec![
            Connection::ending(first),
            Connection::open(vec![ready(false, None), caught_up()]),
        ],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Reconnecting);
    assert!(
        h.sync
            .0
            .state
            .borrow()
            .stale_member_samples
            .contains(&community_id())
    );
    // The connection made again could not replay all it missed: everything is read again.
    for wait in h.runtime.waiting() {
        h.runtime.end_waits(wait);
    }
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    assert!(h.sync.0.state.borrow().stale_member_samples.is_empty());
    let _shown = h.sync.show_member_sample(community_id());
    h.run();
    assert_eq!(h.asked(&members), 0);
}

#[test]
fn the_views_showing_a_sample_outlast_a_stop() {
    let (h, shown) = with_roles(vec![]);
    let shown_count = |h: &Harness| {
        h.sync
            .0
            .state
            .borrow()
            .member_samples_shown
            .get(&community_id())
            .copied()
    };
    h.sync.stop();
    assert_eq!(shown_count(&h), Some(1));
    drop(shown);
    assert_eq!(shown_count(&h), None);
}

#[test]
fn the_member_resample_spread_is_the_typescript_clients() {
    let source = include_str!("../../../../packages/protocol/src/sync.ts");
    let ms = MEMBER_RESAMPLE_SPREAD.as_millis();
    let written = format!("{},{:03}", ms / 1000, ms % 1000).replace(',', "_");
    let declaration = format!("export const MEMBER_RESAMPLE_SPREAD_MS = {written};");
    assert!(
        source.lines().any(|line| line == declaration),
        "sync.ts no longer declares {declaration}"
    );
}

#[test]
fn a_channel_read_on_demand_is_shown_under_way_until_it_ends_even_when_it_fails() {
    let channel = format!("/api/v1/channels/{CHANNEL}");
    let answered = channel.clone();
    let mut h = live(
        move |request| (path(request) == answered).then(|| problem(500, "internal")),
        Vec::new(),
    );
    h.heard.topics.borrow_mut().clear();
    h.sync.ensure_channel(channel_id());
    assert!(h.sync.channel_loading(channel_id()));
    h.run();
    assert!(!h.sync.channel_loading(channel_id()));
    assert_eq!(h.asked(&channel), 1);
    assert!(
        h.heard
            .topics
            .borrow()
            .contains(&Topic::Channel(channel_id())),
        "what showed the read under way is told it ended"
    );
    {
        let store = h.sync.store();
        assert!(store.channel(channel_id()).is_none());
        assert!(!store.missing(Missing::Channel(channel_id())));
    }
    // What is told draws whatever shows it again, which asks again.
    h.sync.ensure_channel(channel_id());
    h.run();
    assert_eq!(
        h.asked(&channel),
        1,
        "a read that failed is asked for on and on"
    );
}

#[test]
fn a_channel_whose_read_failed_is_asked_for_again_on_the_next_connection() {
    let channel = format!("/api/v1/channels/{CHANNEL}");
    let answered = channel.clone();
    let mut h = harness(
        move |request| (path(request) == answered).then(|| problem(500, "internal")),
        vec![
            Connection::ending(vec![ready(true, None), caught_up()]),
            Connection::open(vec![ready(true, None), caught_up()]),
        ],
    );
    h.sync.start();
    h.run();
    h.sync.ensure_channel(channel_id());
    h.run();
    assert_eq!(h.asked(&channel), 1);
    for wait in h.runtime.waiting() {
        h.runtime.end_waits(wait);
    }
    h.run();
    assert_eq!(h.sync.status(), Status::Live);
    h.sync.ensure_channel(channel_id());
    h.run();
    assert_eq!(h.asked(&channel), 2);
}

#[test]
fn a_read_replayed_from_before_a_bootstrap_leaves_the_tags_it_counted() {
    // Joining set the caller's position at the join, with no tags past it; a tag came after,
    // which the bootstrap counted. The stream's replay of the last minute then brings the join's
    // `channelRead`, whose count is from before the tag.
    let communities = |request: &Request| {
        (path(request) == "/api/v1/users/@me/communities").then(|| {
            json(
                200,
                json!({
                    "data": [record_json("community", json!({ "id": COMMUNITY, "name": "First" }))],
                    "included": {
                        "channels": [record_json("channel", json!({
                            "id": channel_at(1), "name": "c1", "community": COMMUNITY,
                        }))],
                        "readStates": [{
                            "channel": channel_at(1), "lastRead": message_at(1),
                            "lastMessage": message_at(5), "mentions": 1,
                        }],
                        "userCommunities": [record_json(
                            "membership",
                            json!({ "community": COMMUNITY, "user": ME, "sortIndex": 0 }),
                        )],
                    },
                }),
            )
        })
    };
    let joined = json!({
        "serverEvent": "channelRead", "channel": channel_at(1),
        "lastRead": message_at(1), "mentions": 0,
    });
    let mut h = harness(
        communities,
        vec![Connection::open(vec![
            ready(true, None),
            event(1, joined),
            caught_up(),
        ])],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Live, "{:?}", h.sync.last_error());
    assert_eq!(h.sync.store().mentions(nth_channel(1)), 1);
}
