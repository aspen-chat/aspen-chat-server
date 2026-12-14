use super::*;
use futures::FutureExt;
use std::cell::RefCell;
use std::collections::VecDeque;

const COMMUNITY: &str = "0190f0a0-0000-7000-8000-0000000000c1";
const USER: &str = "0190f0a0-0000-7000-8000-000000000001";

/// Sleeps not at all, noting each wait; spreads nothing (`random` is 1).
#[derive(Default)]
struct TestRuntime {
    slept: RefCell<Vec<Duration>>,
}

impl Runtime for TestRuntime {
    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        self.slept.borrow_mut().push(duration);
        futures::future::ready(()).boxed_local()
    }

    fn now_ms(&self) -> i64 {
        1_800_000_000_000
    }

    fn random(&self) -> f64 {
        1.0
    }
}

#[derive(Default)]
struct Sent(RefCell<Vec<String>>);

impl Outgoing for Sent {
    fn send(&self, text: String) -> bool {
        self.0.borrow_mut().push(text);
        true
    }

    fn close(&self) {}
}

/// Gives each connection the next script of frames, and refuses once the scripts run out.
struct Scripted {
    scripts: RefCell<VecDeque<Vec<Incoming>>>,
    sent: RefCell<Vec<Rc<Sent>>>,
}

impl Connector for Scripted {
    fn connect(&self, _url: String) -> LocalBoxFuture<'static, Result<Connected, String>> {
        let Some(script) = self.scripts.borrow_mut().pop_front() else {
            return futures::future::ready(Err("no more".to_owned())).boxed_local();
        };
        let outgoing = Rc::new(Sent::default());
        self.sent.borrow_mut().push(Rc::clone(&outgoing));
        futures::future::ready(Ok(Connected {
            outgoing,
            incoming: futures::stream::iter(script).boxed_local(),
        }))
        .boxed_local()
    }
}

#[derive(Default)]
struct Heard(RefCell<Vec<String>>);

impl StreamHandler for Heard {
    fn event(&self, event: ServerEvent) {
        let kind: &str = ServerEventKind::from(&event).into();
        self.0.borrow_mut().push(format!("event {kind}"));
    }
    fn access_widened(&self, community: CommunityId) {
        self.0.borrow_mut().push(format!("widened {}", community.0));
    }
    fn ephemeral(&self, _: EphemeralEvent) {
        self.0.borrow_mut().push("ephemeral".into());
    }
    fn ready(&self, ready: Ready) {
        self.0.borrow_mut().push(format!("ready {}", ready.resumed));
    }
    fn caught_up(&self) {
        self.0.borrow_mut().push("caught up".into());
    }
    fn connection_lost(&self, reason: &str) {
        self.0.borrow_mut().push(format!("lost {reason}"));
    }
    fn resync_required(&self) {
        self.0.borrow_mut().push("resync".into());
    }
    fn invalid(&self, _: &str, _: &str) {
        self.0.borrow_mut().push("invalid".into());
    }
    fn enrollment_required(&self) {
        self.0.borrow_mut().push("enrollment".into());
    }
    fn verification_required(&self) {
        self.0.borrow_mut().push("verification".into());
    }
}

fn ready(resumed: bool) -> Incoming {
    Incoming::Text(format!(
        r#"{{"type":"ready","userId":"{USER}","resumed":{resumed},"replayComplete":true,"replayedSince":null,"catchUpFollows":true,"webClientBuild":null,"serverTime":"2027-01-15T08:00:00Z"}}"#
    ))
}

fn event(sequence: u64, id: &str, widens: bool) -> Incoming {
    let widens = if widens {
        format!(r#""{COMMUNITY}""#)
    } else {
        "null".into()
    };
    Incoming::Text(format!(
        r#"{{"type":"event","sequence":{sequence},"eventId":"{id}","widensAccess":{widens},"event":{{"serverEvent":"community","type":"update","id":"{COMMUNITY}"}}}}"#
    ))
}

fn closed(code: u16) -> Incoming {
    Incoming::Closed {
        code,
        reason: String::new(),
    }
}

struct Run {
    heard: Rc<Heard>,
    connector: Rc<Scripted>,
    runtime: Rc<TestRuntime>,
    /// Whether each `authenticate` asked for a fresh token.
    refreshes: Rc<RefCell<Vec<bool>>>,
    last_sequence: Option<u64>,
}

/// Runs a stream through `scripts`, one connection each, with `tokens` sessions before there
/// is none.
fn run(scripts: Vec<Vec<Incoming>>, tokens: usize) -> Run {
    let heard = Rc::new(Heard::default());
    let connector = Rc::new(Scripted {
        scripts: RefCell::new(scripts.into()),
        sent: RefCell::default(),
    });
    let runtime = Rc::new(TestRuntime::default());
    let refreshes = Rc::new(RefCell::new(Vec::new()));
    let asked = Rc::clone(&refreshes);
    let authenticate: Authenticate = Rc::new(move |force_refresh| {
        asked.borrow_mut().push(force_refresh);
        let token = (asked.borrow().len() <= tokens).then(|| "token".to_owned());
        futures::future::ready(token).boxed_local()
    });
    let stream = EventStream::new(
        event_stream_url("https://chat.example.org").unwrap(),
        Rc::clone(&connector) as Rc<dyn Connector>,
        Rc::clone(&runtime) as Rc<dyn Runtime>,
        authenticate,
        Rc::clone(&heard) as Rc<dyn StreamHandler>,
    );
    futures::executor::block_on(stream.run());
    assert_eq!(stream.status(), Status::Closed);
    Run {
        heard,
        connector,
        runtime,
        refreshes,
        last_sequence: stream.last_sequence(),
    }
}

fn identify(run: &Run, connection: usize) -> serde_json::Value {
    let sent = run.connector.sent.borrow();
    serde_json::from_str(&sent[connection].0.borrow()[0]).unwrap()
}

#[test]
fn the_address_follows_the_origin() {
    let url = |origin: &str| event_stream_url(origin).map(String::from);
    assert_eq!(
        url("https://chat.example.org/x?y#z").as_deref(),
        Some("wss://chat.example.org/api/v1/events")
    );
    assert_eq!(
        url("http://localhost:8000").as_deref(),
        Some("ws://localhost:8000/api/v1/events")
    );
    assert_eq!(url("ftp://example.org"), None);
}

#[test]
fn reconnect_waits_grow_and_stop_at_the_cap() {
    assert_eq!(reconnect_delay(0, 1.0), Duration::from_secs(1));
    assert_eq!(reconnect_delay(3, 1.0), Duration::from_secs(8));
    assert_eq!(reconnect_delay(5, 1.0), RECONNECT_CAP);
    assert_eq!(reconnect_delay(u32::MAX, 1.0), RECONNECT_CAP);
    assert_eq!(reconnect_delay(4, 0.5), Duration::from_secs(8));
}

#[test]
fn a_copy_of_an_event_is_handed_on_once_and_its_widening_each_time() {
    let run = run(
        vec![vec![
            ready(false),
            event(1, "a", false),
            event(2, "a", true),
            Incoming::Text(r#"{"type":"caughtUp"}"#.into()),
            event(3, "b", false),
            closed(1000),
        ]],
        1,
    );
    assert_eq!(
        *run.heard.0.borrow(),
        vec![
            "ready false".to_owned(),
            "event community".into(),
            format!("widened {COMMUNITY}"),
            "caught up".into(),
            "event community".into(),
            "lost connection closed (1000)".into(),
            "lost no session".into(),
        ]
    );
    assert_eq!(run.last_sequence, Some(3));
    let identify = identify(&run, 0);
    assert_eq!(identify["type"], "identify");
    assert_eq!(identify["sessionToken"], "token");
    assert!(
        identify
            .get("resumeAfter")
            .is_none_or(|after| after.is_null())
    );
}

#[test]
fn a_refused_token_is_refreshed_and_the_stream_resumes_where_it_was() {
    let run = run(
        vec![
            vec![ready(false), event(4, "a", false), closed(4401)],
            vec![ready(false), closed(1006)],
        ],
        2,
    );
    assert_eq!(*run.refreshes.borrow(), vec![false, true, false]);
    assert_eq!(identify(&run, 1)["resumeAfter"], 4);
    let heard = run.heard.0.borrow();
    // The second connection could not resume: what is held is read again before `ready`.
    let resync = heard.iter().position(|said| said == "resync").unwrap();
    assert_eq!(heard[resync + 1], "ready false");
    // Each outage told once: the refusal, the second close, and no session left.
    assert_eq!(
        heard.iter().filter(|said| said.starts_with("lost")).count(),
        3
    );
    assert_eq!(run.last_sequence, None);
}

#[test]
fn a_busy_deployment_is_given_the_time_it_asks_for() {
    let run = run(
        vec![vec![
            Incoming::Text(
                r#"{"type":"error","code":"serverBusy","detail":"busy","retryAfterSeconds":40}"#
                    .into(),
            ),
            closed(1013),
        ]],
        1,
    );
    // Asked for 40 seconds, spread up to as long again.
    assert_eq!(run.runtime.slept.borrow()[0], Duration::from_secs(80));
}

#[test]
fn requirements_the_deployment_closes_with_are_told() {
    let run = run(vec![vec![closed(4403)], vec![closed(4428)]], 2);
    let heard = run.heard.0.borrow();
    assert!(heard.contains(&"enrollment".to_owned()));
    assert!(heard.contains(&"verification".to_owned()));
}

#[test]
fn what_a_newer_deployment_adds_is_passed_over_and_what_cannot_be_read_is_told() {
    let run = run(
        vec![vec![
            ready(false),
            Incoming::Text(r#"{"type":"somethingNewer"}"#.into()),
            Incoming::Text(
                r#"{"type":"event","sequence":1,"eventId":null,"widensAccess":null,"event":{"serverEvent":"somethingNewer"}}"#.into(),
            ),
            Incoming::Text(r#"{"type":"ephemeral","event":{"type":"somethingNewer"}}"#.into()),
            Incoming::Text("not json".into()),
            Incoming::Text(r#"{"type":"ready"}"#.into()),
            Incoming::Text(
                r#"{"type":"event","sequence":2,"eventId":null,"widensAccess":null,"event":{"serverEvent":"community"}}"#.into(),
            ),
            closed(1000),
        ]],
        1,
    );
    let heard = run.heard.0.borrow();
    assert_eq!(heard.iter().filter(|said| *said == "invalid").count(), 3);
    assert!(!heard.iter().any(|said| said.starts_with("event")));
    assert_eq!(run.last_sequence, Some(2));
}
