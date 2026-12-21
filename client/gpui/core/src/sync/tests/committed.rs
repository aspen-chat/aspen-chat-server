//! Reads made because of an event, which the deployment announces just before committing the
//! change it tells of: each waits for the commit, and one whose answer shows it came too early
//! is made again.

use super::*;
use crate::net::stream::reconnect_delay;
use crate::sync::ACCESS_RELOAD_SPREAD;
use crate::sync::reads::{
    ANNOUNCED_READ_ATTEMPTS, UNCOMMITTED_READ_ATTEMPTS, UNCOMMITTED_READ_BASE, UNCOMMITTED_READ_CAP,
};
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

const THREAD: &str = "cccccccc-cccc-7ccc-8ccc-000000000021";
const GROUP: &str = "cccccccc-cccc-7ccc-8ccc-000000000022";
const REPLY: &str = "01900000-0000-7000-8000-0000000000c1";
const STARTER_AT: &str = "01900000-0000-7000-8000-0000000000c0";

fn channel_id(id: &str) -> ChannelId {
    serde_json::from_value(json!(id)).unwrap()
}

fn channel_event(ty: &str, mut fields: serde_json::Value) -> serde_json::Value {
    fields["serverEvent"] = json!("channel");
    fields["type"] = json!(ty);
    fields
}

/// The announcement of a thread made just now, as a thread is announced: with no replies.
fn thread_made() -> serde_json::Value {
    channel_event(
        "create",
        record_json(
            "channel",
            json!({
                "id": THREAD, "ty": "thread", "parentChannel": CHANNEL,
                "starterMessage": STARTER_AT, "replyCount": 0,
            }),
        ),
    )
}

/// The thread's summary, as each reply posted or deleted changes it.
fn thread_counted(count: i32) -> serde_json::Value {
    channel_event("update", json!({ "id": THREAD, "replyCount": count }))
}

fn reply_posted() -> serde_json::Value {
    let mut reply = record_json(
        "message",
        json!({ "id": REPLY, "channelId": THREAD, "author": ME, "timestamp": "2027-01-15T07:00:00Z" }),
    );
    reply["serverEvent"] = json!("message");
    reply["type"] = json!("create");
    reply
}

fn hear(h: &Harness, event: serde_json::Value) {
    h.sync.on_event(serde_json::from_value(event).unwrap());
}

fn messages_path(channel: &str) -> String {
    format!("/api/v1/channels/{channel}/messages")
}

/// Answers a read of `channel`'s messages with `REPLY`, counting each read.
fn answers_reply(channel: &'static str) -> (impl Fn(&Request) -> Option<Response>, Rc<Cell<u32>>) {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let respond = move |request: &Request| {
        (path(request) == messages_path(channel)).then(|| {
            counted.set(counted.get() + 1);
            let reply = record_json("message", json!({ "id": REPLY, "channelId": channel }));
            json(
                200,
                json!({ "data": [reply], "included": {}, "moreBefore": false, "moreAfter": false }),
            )
        })
    };
    (respond, reads)
}

fn window_of(h: &Harness, channel: &str) -> Option<Vec<MessageId>> {
    h.sync
        .store()
        .messages(channel_id(channel))
        .map(|window| window.ids.clone())
}

fn reply_id() -> MessageId {
    serde_json::from_value(json!(REPLY)).unwrap()
}

#[test]
fn a_thread_announced_without_replies_is_opened_without_a_read() {
    let (respond, reads) = answers_reply(THREAD);
    let mut h = live(respond, vec![]);
    hear(&h, thread_made());
    assert_eq!(
        window_of(&h, THREAD),
        Some(vec![]),
        "held empty as it is announced"
    );
    hear(&h, reply_posted());
    hear(&h, thread_counted(1));
    h.run();
    // At the latest, so its view reads nothing (`Conversation::thread`), which could come before
    // the commit.
    assert!(
        h.sync
            .store()
            .messages(channel_id(THREAD))
            .unwrap()
            .at_latest
    );
    assert_eq!(
        reads.get(),
        0,
        "nothing is read, which may come before the commit"
    );
    assert_eq!(window_of(&h, THREAD), Some(vec![reply_id()]));
    // The dropped first reply that made it removes it, and its window with it.
    hear(&h, channel_event("delete", json!({ "id": THREAD })));
    assert_eq!(window_of(&h, THREAD), None);
}

#[test]
fn a_thread_announced_in_the_replay_holds_the_replies_told_after_it() {
    let (respond, reads) = answers_reply(THREAD);
    let mut h = harness(
        respond,
        vec![Connection::open(vec![
            ready(true, None),
            event(1, thread_made()),
            event(2, reply_posted()),
            event(3, thread_counted(1)),
            caught_up(),
        ])],
    );
    h.sync.start();
    h.run();
    assert_eq!(window_of(&h, THREAD), Some(vec![reply_id()]));
    h.run();
    // At the latest, so its view reads nothing (`Conversation::thread`), which could come before
    // the commit.
    assert!(
        h.sync
            .store()
            .messages(channel_id(THREAD))
            .unwrap()
            .at_latest
    );
    assert_eq!(reads.get(), 0);
}

/// A thread held from a read with `count` replies and no window, as a link or a bootstrap leaves
/// one, whose messages are read as `REPLY`; and how often they were read.
fn thread_read_with(count: i32) -> (Harness, Rc<Cell<u32>>) {
    let (respond, reads) = answers_reply(THREAD);
    let h = live(respond, vec![]);
    let thread = record_json(
        "channel",
        json!({ "id": THREAD, "ty": "thread", "parentChannel": CHANNEL, "replyCount": count }),
    );
    h.sync.write(|store| {
        store.ingest(
            Included {
                channels: Some(vec![serde_json::from_value(thread).unwrap()]),
                ..Default::default()
            },
            None,
        )
    });
    (h, reads)
}

#[test]
fn a_thread_held_without_a_window_is_read_only_while_it_has_replies() {
    let (mut h, reads) = thread_read_with(1);
    assert!(
        h.pool
            .run_until(h.sync.load_latest(channel_id(THREAD)))
            .is_ok()
    );
    assert_eq!(reads.get(), 1, "one reply is read");
    assert_eq!(window_of(&h, THREAD), Some(vec![reply_id()]));

    let (mut h, reads) = thread_read_with(0);
    assert!(
        h.pool
            .run_until(h.sync.load_latest(channel_id(THREAD)))
            .is_ok()
    );
    assert_eq!(reads.get(), 0);
    assert_eq!(window_of(&h, THREAD), Some(vec![]));

    // Its replies deleted since, the count it is told of falls back to none to read.
    let (mut h, reads) = thread_read_with(2);
    hear(&h, thread_counted(0));
    assert!(
        h.pool
            .run_until(h.sync.load_latest(channel_id(THREAD)))
            .is_ok()
    );
    assert_eq!(reads.get(), 0);
    assert_eq!(window_of(&h, THREAD), Some(vec![]));
}

#[test]
fn a_thread_nobody_opened_is_the_first_window_let_go() {
    let mut h = live(|_| None, vec![]);
    hear(&h, thread_made());
    let store = h.sync.store();
    assert_eq!(store.held_windows().first(), Some(&channel_id(THREAD)));
    drop(store);
    // Opened, it is the window shown most recently.
    let _shown = h
        .sync
        .show(crate::store::Topic::Messages(channel_id(THREAD)));
    h.run();
    assert_eq!(
        h.sync.store().held_windows().last(),
        Some(&channel_id(THREAD))
    );
}

/// A client added to a group DM with a history, announced as the deployment commits it, whose
/// messages the deployment says are of no channel until they are read for the `there`th time;
/// and how often they were read.
fn group_announced(there: u32) -> (Harness, Rc<Cell<u32>>) {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let h = live(
        move |request| {
            (path(request) == messages_path(GROUP)).then(|| {
                counted.set(counted.get() + 1);
                if counted.get() < there {
                    return problem(404, "notFound");
                }
                let message = record_json("message", json!({ "channelId": GROUP }));
                json(
                    200,
                    json!({
                        "data": [message], "included": {}, "moreBefore": false, "moreAfter": false,
                    }),
                )
            })
        },
        vec![],
    );
    hear(
        &h,
        channel_event(
            "create",
            record_json(
                "channel",
                json!({ "id": GROUP, "ty": "groupDm", "recipients": [ME] }),
            ),
        ),
    );
    (h, reads)
}

/// Opens the group as its view does, and how its read ended, once it has.
fn open(h: &mut Harness) -> Rc<Cell<Option<bool>>> {
    let ended = Rc::new(Cell::new(None));
    let (told, load) = (Rc::clone(&ended), h.sync.load_latest(channel_id(GROUP)));
    h.pool
        .spawner()
        .spawn_local(async move { told.set(Some(load.await.is_ok())) })
        .unwrap();
    h.run();
    ended
}

/// Ends the wait after the `attempt`th read that found nothing.
fn read_again_soon(h: &mut Harness, attempt: u32) {
    let wait = (UNCOMMITTED_READ_BASE * 2u32.pow(attempt)).min(UNCOMMITTED_READ_CAP);
    h.pass(wait.as_millis().try_into().unwrap(), wait);
}

#[test]
fn a_channel_opened_as_it_is_announced_is_read_until_it_is_committed() {
    let (mut h, reads) = group_announced(3);
    let ended = open(&mut h);
    assert_eq!((reads.get(), ended.get()), (1, None), "no failure is told");
    read_again_soon(&mut h, 0);
    read_again_soon(&mut h, 1);
    assert_eq!((reads.get(), ended.get()), (3, Some(true)));
    assert_eq!(window_of(&h, GROUP).map(|ids| ids.len()), Some(1));
}

#[test]
fn a_channel_removed_while_its_commit_is_waited_for_is_read_no_more() {
    let (mut h, reads) = group_announced(u32::MAX);
    let ended = open(&mut h);
    hear(&h, channel_event("delete", json!({ "id": GROUP })));
    read_again_soon(&mut h, 0);
    assert_eq!((reads.get(), ended.get()), (1, Some(false)));
}

#[test]
fn a_channel_that_never_comes_fails_at_last() {
    let (mut h, reads) = group_announced(u32::MAX);
    let ended = open(&mut h);
    for attempt in 0..UNCOMMITTED_READ_ATTEMPTS - 1 {
        assert_eq!(ended.get(), None);
        read_again_soon(&mut h, attempt);
    }
    assert_eq!(
        (reads.get(), ended.get()),
        (UNCOMMITTED_READ_ATTEMPTS, Some(false))
    );
}

/// A message `MESSAGE` holding `attachment_id()`, as its event brings it.
fn file_sent(h: &Harness) {
    let mut sent = message_record(MESSAGE, "2027-01-15T07:00:00Z");
    sent["attachments"] = json!([attachment_id()]);
    sent["serverEvent"] = json!("message");
    sent["type"] = json!("create");
    hear(h, sent);
}

/// Answers a read of `attachment_id()` with not found until its `there`th, counting each.
fn file_committed_at(there: u32) -> (impl Fn(&Request) -> Option<Response>, Rc<Cell<u32>>) {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let respond = move |request: &Request| {
        (path(request) == format!("/api/v1/attachments/{}", attachment_id().0)).then(|| {
            counted.set(counted.get() + 1);
            if counted.get() < there {
                problem(404, "notFound")
            } else {
                json(
                    200,
                    record_json("attachment", json!({ "id": attachment_id() })),
                )
            }
        })
    };
    (respond, reads)
}

#[test]
fn a_file_of_a_message_just_sent_is_read_until_the_message_is_committed() {
    let (respond, reads) = file_committed_at(3);
    let mut h = live(respond, vec![]);
    file_sent(&h);
    h.sync.ensure_attachment(attachment_id());
    h.run();
    read_again_soon(&mut h, 0);
    assert!(!h.sync.store().missing(Missing::Attachment(attachment_id())));
    read_again_soon(&mut h, 1);
    assert_eq!(reads.get(), 3);
    assert!(h.sync.store().attachment(attachment_id()).is_some());
}

#[test]
fn a_file_no_message_held_names_is_missing_at_once() {
    let (respond, reads) = file_committed_at(u32::MAX);
    let mut h = live(respond, vec![]);
    h.sync.ensure_attachment(attachment_id());
    h.run();
    assert_eq!(reads.get(), 1);
    assert!(h.sync.store().missing(Missing::Attachment(attachment_id())));
}

#[test]
fn a_message_just_sent_is_read_for_its_links_and_notification_until_committed() {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let mut h = live(
        move |request| {
            (path(request) == format!("/api/v1/messages/{MESSAGE}")).then(|| {
                counted.set(counted.get() + 1);
                if counted.get() % 2 == 1 {
                    return problem(404, "notFound");
                }
                let mut read = json!({
                    "data": message_record(MESSAGE, "2027-01-15T07:00:00Z"),
                    "included": {
                        "notificationTexts": [{ "message": MESSAGE, "text": "Hello" }],
                    },
                });
                read["included"]["linkedMessages"] = json!([]);
                json(200, read)
            })
        },
        vec![],
    );
    let mut sent = message_record(MESSAGE, "2027-01-15T07:00:00Z");
    sent["linkedMessages"] = json!(["01900000-0000-7000-8000-0000000000a1"]);
    sent["serverEvent"] = json!("message");
    sent["type"] = json!("create");
    hear(&h, sent);
    h.sync.ensure_links(message_id());
    h.run();
    read_again_soon(&mut h, 0);
    assert_eq!(reads.get(), 2);
    // The read found the message, and no link in it: the link is the only one marked missing.
    assert!(h.sync.store().missing(Missing::Link(
        serde_json::from_value(json!("01900000-0000-7000-8000-0000000000a1")).unwrap()
    )));
    let sync = h.sync.clone();
    let told = Rc::new(RefCell::new(None));
    let telling = Rc::clone(&told);
    h.pool
        .spawner()
        .spawn_local(async move {
            *telling.borrow_mut() = Some(sync.notification_text(message_id()).await)
        })
        .unwrap();
    h.run();
    read_again_soon(&mut h, 0);
    assert_eq!(reads.get(), 4);
    assert_eq!(
        told.borrow_mut().take().map(|text| text.unwrap()),
        Some(Some("Hello".to_owned()))
    );
}
