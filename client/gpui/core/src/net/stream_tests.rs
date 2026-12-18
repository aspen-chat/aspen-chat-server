use super::*;
use crate::testing::{Connection, Scripted, TestRuntime};
use futures::FutureExt;
use std::cell::RefCell;

const COMMUNITY: &str = "0190f0a0-0000-7000-8000-0000000000c1";
const USER: &str = "0190f0a0-0000-7000-8000-000000000001";

/// What the stream told, in order, and each `ready` whole.
#[derive(Default)]
struct Heard(RefCell<Vec<String>>, RefCell<Vec<Ready>>);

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
        self.1.borrow_mut().push(ready);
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
    let connector = Scripted::new(scripts.into_iter().map(Connection::ending));
    let runtime = TestRuntime::new(1_800_000_000_000, 1.0);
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
fn a_server_going_away_is_returned_to_as_after_a_drop_and_resumed() {
    let run = run(
        vec![
            vec![
                ready(false),
                event(5, "a", false),
                closed(GOING_AWAY_CLOSE_CODE),
            ],
            vec![ready(true), closed(1000)],
        ],
        2,
    );
    // The session stands: the token is not refreshed, and nothing is asked of the account.
    assert_eq!(*run.refreshes.borrow(), vec![false, false, false]);
    assert_eq!(identify(&run, 1)["resumeAfter"], 5);
    // The wait is the one a dropped connection's first takes: anywhere in its window, here at
    // its end, as the test runtime's chance is.
    assert_eq!(run.runtime.slept.borrow()[0], reconnect_delay(0, 1.0));
    assert_eq!(
        *run.heard.0.borrow(),
        vec![
            "ready false".to_owned(),
            "event community".into(),
            "lost connection closed (1001)".into(),
            "ready true".into(),
            "lost connection closed (1000)".into(),
            "lost no session".into(),
        ]
    );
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

/// The kinds each union of the stream is told apart by, found in `event_schema.json`: a frame, an
/// event, one that happens and is never kept, and what became of each record an event is about.
#[test]
fn every_kind_the_stream_tells_apart_is_passed_over_when_unknown() {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../event_schema.json")).unwrap();
    let definitions = &schema["$defs"];
    let of_records: Vec<(&str, &str)> = definitions["ServerEvent"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| {
            let record = event["$ref"].as_str()?.rsplit('/').next()?;
            Some((
                event["properties"]["serverEvent"]["const"].as_str()?,
                record,
            ))
        })
        .collect();
    assert!(of_records.contains(&("message", "MessageEvent")));
    let mut frames = vec![
        ready(false),
        Incoming::Text(r#"{"type":"somethingNewer"}"#.into()),
        Incoming::Text(r#"{"type":"ephemeral","event":{"type":"somethingNewer"}}"#.into()),
    ];
    let sequenced = |sequence: usize, event: serde_json::Value| {
        let frame = serde_json::json!({
            "type": "event", "sequence": sequence, "eventId": null, "widensAccess": null,
            "event": event,
        });
        Incoming::Text(frame.to_string())
    };
    frames.push(sequenced(
        1,
        serde_json::json!({ "serverEvent": "somethingNewer" }),
    ));
    for (at, (event, record)) in of_records.iter().enumerate() {
        let changes = definitions[*record]["oneOf"].as_array().unwrap();
        for change in changes {
            let name = change["properties"]["type"]["const"].as_str().unwrap();
            assert!(
                super::RECORD_CHANGES.contains(&name),
                "{event} tells of a record's {name}, which the stream reader would pass over"
            );
        }
        frames.push(sequenced(
            at + 2,
            serde_json::json!({ "serverEvent": event, "type": "somethingNewer" }),
        ));
    }
    frames.push(closed(1000));
    let run = run(vec![frames], 1);
    let heard = run.heard.0.borrow();
    assert!(
        !heard
            .iter()
            .any(|said| said == "invalid" || said.starts_with("event")),
        "{heard:?}"
    );
    assert_eq!(run.last_sequence, Some(of_records.len() as u64 + 1));
}

#[test]
fn an_older_deployments_ready_is_read_as_its_absent_fields_mean() {
    let run = run(
        vec![vec![
            Incoming::Text(format!(
                r#"{{"type":"ready","userId":"{USER}","resumed":false}}"#
            )),
            ready(false),
            closed(1000),
        ]],
        1,
    );
    let readies = run.heard.1.borrow();
    let [older, current] = readies.as_slice() else {
        panic!("two readies, heard {:?}", run.heard.0.borrow());
    };
    assert!(older.replay_complete);
    assert!(!older.catch_up_follows);
    assert_eq!(older.replayed_since, None);
    assert_eq!(older.server_time, None);
    assert!(current.catch_up_follows);
    assert_eq!(
        current.server_time.map(|time| time.to_rfc3339()),
        Some("2027-01-15T08:00:00+00:00".to_owned())
    );
}
