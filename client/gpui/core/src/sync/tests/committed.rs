//! Reads made because of an event, which the deployment announces just before committing the
//! change it tells of: each waits for the commit, and one whose answer shows it came too early
//! is made again.

use super::*;
use crate::net::stream::reconnect_delay;
use crate::sync::ACCESS_RELOAD_SPREAD;
use crate::sync::reads::ANNOUNCED_READ_ATTEMPTS;
use aspen_wire::BulkBanId;

const ELSEWHERE: &str = "cccccccc-cccc-7ccc-8ccc-000000000003";
const BAN: &str = "dddddddd-dddd-7ddd-8ddd-000000000001";

fn elsewhere() -> CommunityId {
    serde_json::from_value(json!(ELSEWHERE)).unwrap()
}

fn community_path() -> String {
    format!("/api/v1/communities/{ELSEWHERE}")
}

/// The caller's other device made a community: they hear of their membership, which widens
/// their access, and of the community's channels, but not of the community itself.
fn made_elsewhere() -> Incoming {
    let membership = record_json("membership", json!({ "community": ELSEWHERE, "user": ME }));
    let mut event = json!({ "serverEvent": "userCommunity", "type": "create" });
    event
        .as_object_mut()
        .unwrap()
        .extend(membership.as_object().unwrap().clone());
    Incoming::Text(
        json!({
            "type": "event", "sequence": 1, "eventId": "e1", "widensAccess": ELSEWHERE,
            "event": event,
        })
        .to_string(),
    )
}

/// Ends the wait before the `attempt`th read after one that came too early: the harness's
/// `random` of 1 takes the whole of each growing spread.
fn read_again(h: &mut Harness, attempt: u32) {
    let wait = COMMIT_ALLOWANCE + reconnect_delay(attempt, 1.0);
    h.pass(wait.as_millis().try_into().unwrap(), wait);
}

fn community_read() -> Response {
    json(
        200,
        json!({
            "data": record_json("community", json!({ "id": ELSEWHERE, "name": "Elsewhere" })),
            "included": {},
        }),
    )
}

#[test]
fn a_community_made_on_another_device_is_read_until_it_is_committed() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            (path(request) == community_path()).then(|| {
                counted.set(counted.get() + 1);
                if counted.get() < 3 {
                    problem(404, "notFound")
                } else {
                    community_read()
                }
            })
        },
        vec![made_elsewhere()],
    );
    assert_eq!(reads.get(), 0, "nothing is read as the event arrives");
    h.pass(2_500, COMMIT_ALLOWANCE + ACCESS_RELOAD_SPREAD);
    assert_eq!(reads.get(), 1);
    assert!(h.sync.store().is_member(elsewhere()));
    assert!(h.sync.store().community(elsewhere()).is_none());
    read_again(&mut h, 0);
    read_again(&mut h, 1);
    assert_eq!(reads.get(), 3);
    assert_eq!(
        h.sync.store().community(elsewhere()).unwrap().name,
        "Elsewhere"
    );
}

/// The same community, deleted before the read the widening asked for is made, as a replay of
/// the last minute tells both together.
fn deleted_elsewhere() -> Incoming {
    Incoming::Text(
        json!({
            "type": "event", "sequence": 2, "eventId": "e2",
            "event": { "serverEvent": "community", "type": "delete", "id": ELSEWHERE },
        })
        .to_string(),
    )
}

#[test]
fn a_community_deleted_before_its_read_is_not_read() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            (path(request) == community_path()).then(|| {
                counted.set(counted.get() + 1);
                problem(404, "notFound")
            })
        },
        vec![made_elsewhere(), deleted_elsewhere()],
    );
    assert!(!h.sync.store().is_member(elsewhere()));
    h.pass(2_500, COMMIT_ALLOWANCE + ACCESS_RELOAD_SPREAD);
    assert_eq!(reads.get(), 0);
}

#[test]
fn a_community_that_never_comes_is_given_up() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            (path(request) == community_path()).then(|| {
                counted.set(counted.get() + 1);
                problem(404, "notFound")
            })
        },
        vec![made_elsewhere()],
    );
    h.pass(2_500, COMMIT_ALLOWANCE + ACCESS_RELOAD_SPREAD);
    for attempt in 0..ANNOUNCED_READ_ATTEMPTS - 1 {
        read_again(&mut h, attempt);
    }
    assert_eq!(reads.get(), ANNOUNCED_READ_ATTEMPTS);
    let next = COMMIT_ALLOWANCE + reconnect_delay(ANNOUNCED_READ_ATTEMPTS - 1, 1.0);
    assert_eq!(h.runtime.end_waits(next), 0);
}

#[test]
fn preferences_written_elsewhere_are_read_until_the_write_shows() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            (path(request) == "/api/v1/users/@me/preferences").then(|| {
                counted.set(counted.get() + 1);
                if counted.get() < 4 {
                    preferences(json!({ "rail.order": ["a"] }), "2027-01-15T07:00:00Z")
                } else {
                    preferences(json!({ "rail.order": ["b"] }), "2027-01-15T08:00:00Z")
                }
            })
        },
        vec![written_elsewhere(1, "2027-01-15T08:00:00Z")],
    );
    for _ in 0..3 {
        h.commit();
    }
    assert_eq!(
        h.runtime.end_waits(COMMIT_ALLOWANCE),
        0,
        "held, it is read no more"
    );
    assert_eq!(
        reads.get(),
        4,
        "the bootstrap's, two too early, and the write's"
    );
    assert_eq!(
        h.sync
            .preferences()
            .account(&crate::preferences::RAIL_ORDER),
        ["b"]
    );
}

#[test]
fn a_bulk_ban_is_committed_once_it_reads_as_ended() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            path(request).ends_with(BAN).then(|| {
                counted.set(counted.get() + 1);
                let status = if counted.get() < 3 { "running" } else { "done" };
                json(
                    200,
                    record_json("bulkBan", json!({ "id": BAN, "status": status })),
                )
            })
        },
        vec![],
    );
    let id: BulkBanId = serde_json::from_value(json!(BAN)).unwrap();
    let sync = h.sync.clone();
    let ended = Rc::new(Cell::new(false));
    let told = Rc::clone(&ended);
    h.pool
        .spawner()
        .spawn_local(async move {
            sync.bulk_ban_committed(id).await;
            told.set(true);
        })
        .unwrap();
    h.run();
    h.commit();
    assert!(!ended.get(), "a ban read as running is not committed");
    h.commit();
    assert!(ended.get());
    assert_eq!(reads.get(), 3);
}
