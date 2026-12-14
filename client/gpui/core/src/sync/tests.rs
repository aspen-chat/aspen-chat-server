use super::*;
use crate::net::stream::Incoming;
use crate::net::{
    ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, Request, Response, Session,
    SessionStore,
};
use crate::testing::{
    Connection, Script, Scripted, ScriptedTransport, Solved, TestRuntime, json, path, problem,
    record, record_json,
};
use aspen_wire::message_enum::Community;
use aspen_wire::message_enum::server_event::CommunityEvent;
use futures::executor::LocalPool;
use futures::task::LocalSpawnExt;
use serde_json::{Value, json};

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
}

impl SyncListener for Heard {
    fn changed(&self, _: &[Topic]) {}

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
    });
    let client = Client::new(ClientOptions {
        base_url: ORIGIN.into(),
        loopback_plain_text: false,
        transport: Rc::new(ScriptedTransport(Rc::clone(&script))),
        runtime: Rc::clone(&runtime) as Rc<dyn Runtime>,
        sessions: Box::new(sessions),
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(Solved(None)),
    })
    .unwrap();
    let pool = LocalPool::new();
    let spawner = pool.spawner();
    let spawn: Spawn = Rc::new(move |work| spawner.spawn_local(work).unwrap());
    let sync = Sync::new(
        client,
        Rc::clone(&runtime) as Rc<dyn Runtime>,
        Scripted::new(connections),
        spawn,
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
    }
}

/// A deployment where the caller belongs to nothing, follows nothing, and blocks no one; it
/// has no admin read or profile to give.
fn empty(request: &Request) -> Response {
    match path(request).as_str() {
        "/api/v1/users/@me" => json(200, record_json("user", json!({ "id": ME }))),
        "/api/v1/users/@me/communities" | "/api/v1/users/@me/blocks" => {
            json(200, json!({ "data": [], "included": {} }))
        }
        "/api/v1/users/@me/dms" => json(
            200,
            json!({ "data": [], "included": {}, "nextCursor": null }),
        ),
        "/api/v1/users/@me/thread-follows" => json(200, json!({ "data": [] })),
        _ => problem(404, "notFound"),
    }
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
    assert_eq!(
        *h.heard.statuses.borrow(),
        vec![Status::Bootstrapping, Status::Connecting, Status::Live]
    );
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
    ] {
        assert_eq!(h.asked(read), 1, "{read}");
    }
}

#[test]
fn a_replay_that_may_lack_events_reads_again_and_holds_what_arrives_meanwhile() {
    // The rename arrives while the second read is in flight, whose answer was read before it:
    // applied at once, the read's older name would be laid over it.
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
        h.sync.store().me().map(|me| me.name.as_str()),
        Some("renamed")
    );
    assert!(h.sync.store().community(community_id()).is_some());
    assert_eq!(h.sync.status(), Status::Live);
    assert!(h.heard.statuses.borrow().contains(&Status::Resyncing));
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
        vec![],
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
        vec![],
    );
    h.sync.start();
    h.run();
    assert_eq!(h.sync.status(), Status::Failed);
    assert!(h.runtime.slept.borrow().is_empty());
}

#[test]
fn only_messages_from_after_the_bootstrap_are_told_of_as_arrivals() {
    const OLD: &str = "01900000-0000-7000-8000-000000000001";
    const NEW: &str = "01900000-0000-7000-8000-000000000002";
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
