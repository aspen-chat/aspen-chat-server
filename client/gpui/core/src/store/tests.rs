//! The store's bounds, which take thousands of records to reach, and the answers the shared
//! vectors in `spec/store/` leave out: the vectors hold every other behaviour a few records show,
//! and these what only a long session does.

use super::*;
use crate::testing::{record, record_json};
use aspen_client_api::{Icon, Included, LinkedMessage, LinkedState, ReadState, ReviewedMessage};
use aspen_wire::message_enum::server_event::{MessageEvent, ServerEvent, UserEvent};
use serde_json::{Value, json};
use std::cell::Cell;

fn id(prefix: &str, n: usize) -> String {
    format!("{prefix}-{n:012x}")
}
fn user_id(n: usize) -> String {
    id("11111111-1111-7111-8111", n)
}
fn channel_id(n: usize) -> String {
    id("aaaaaaaa-aaaa-7aaa-8aaa", n)
}
fn message_id(n: usize) -> String {
    id("01900000-0000-7000-8000", n)
}
const COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-000000000001";

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a record the wire reads")
}

fn user(n: usize) -> User {
    record(
        "user",
        json!({"id": user_id(n), "name": format!("user{n}")}),
    )
}

fn channel(n: usize, fields: Value) -> Channel {
    let mut laid = json!({"id": channel_id(n), "name": format!("c{n}"), "community": COMMUNITY});
    merge(&mut laid, fields);
    record("channel", laid)
}

fn message(n: usize, channel: usize, fields: Value) -> Message {
    let mut laid = json!({"id": message_id(n), "channelId": channel_id(channel)});
    merge(&mut laid, fields);
    record("message", laid)
}

fn merge(record: &mut Value, fields: Value) {
    if let (Value::Object(record), Value::Object(fields)) = (record, fields) {
        record.extend(fields);
    }
}

fn poll_id(n: usize) -> String {
    id("b0b0b0b0-b0b0-7b0b-8b0b", n)
}
fn held_id(n: usize) -> String {
    id("4e4e4e4e-4e4e-74e4-84e4", n)
}
fn icon_id(n: usize) -> String {
    id("1c0e1c0e-1c0e-71c0-81c0", n)
}
fn attachment_id(n: usize) -> String {
    id("abababab-abab-7bab-8bab", n)
}

/// The stream's creation of poll `n`, shown in message `n`.
fn poll_created(n: usize) -> ServerEvent {
    let mut event = record_json(
        "poll",
        json!({"id": poll_id(n), "messageId": message_id(n), "channelId": channel_id(1)}),
    );
    merge(&mut event, json!({"serverEvent": "poll", "type": "create"}));
    parse(event)
}

fn voice_session_id(n: usize) -> String {
    id("7c7c7c7c-7c7c-77c7-87c7", n)
}

/// The stream's creation of a voice record (`voiceSession`, `voiceParticipant`, `voiceRing`)
/// from its template with `fields` laid over it.
fn voice_created(kind: &str, fields: Value) -> ServerEvent {
    let mut event = record_json(kind, fields);
    merge(&mut event, json!({"serverEvent": kind, "type": "create"}));
    parse(event)
}

fn link(n: usize, state: &str) -> LinkedMessage {
    parse(json!({"community": COMMUNITY, "id": message_id(n), "state": state}))
}

fn store() -> (RecordStore, Rc<Cell<i64>>) {
    let clock = Rc::new(Cell::new(0));
    let now = clock.clone();
    let mut store = RecordStore::new(Rc::new(move || now.get()));
    store.bootstrap(
        user(1),
        Vec::new(),
        Included {
            channels: Some(vec![channel(1, json!({}))]),
            ..Included::default()
        },
        None,
    );
    (store, clock)
}

fn created(message: Message) -> ServerEvent {
    ServerEvent::Message(MessageEvent::Create(message.into()))
}

fn mid(n: usize) -> MessageId {
    parse(json!(message_id(n)))
}
fn cid(n: usize) -> ChannelId {
    parse(json!(channel_id(n)))
}
fn uid(n: usize) -> UserId {
    parse(json!(user_id(n)))
}

#[test]
fn a_window_read_past_its_cap_drops_from_the_other_end() {
    let (mut store, _) = store();
    let page = |from: usize| {
        (from..from + 200)
            .map(|n| message(n, 1, json!({})))
            .collect()
    };
    store.replace_window(cid(1), page(1000), true, true, None);
    store.prepend_window(cid(1), page(800), true, None, None);
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(window.ids.len(), WINDOW_MAX_MESSAGES);
    assert_eq!(window.ids.first(), Some(&mid(800)));
    assert!(!window.at_latest);
    assert!(store.message(mid(1199)).is_none(), "the newest are let go");

    store.append_window(cid(1), page(1100), false, None);
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(window.ids.len(), WINDOW_MAX_MESSAGES);
    assert_eq!(window.ids.last(), Some(&mid(1299)));
    assert!(window.has_older);
    assert!(store.message(mid(800)).is_none(), "the oldest are let go");
}

#[test]
fn a_page_read_above_never_drops_the_newest_message_in_view() {
    let (mut store, _) = store();
    let page = |from: usize, len: usize| -> Vec<Message> {
        (from..from + len)
            .map(|n| message(n, 1, json!({})))
            .collect()
    };
    store.replace_window(cid(1), page(1000, 250), true, true, None);
    // Arrivals while the page is read, watched at the foot of the view.
    for n in 1250..1260 {
        store.apply_event(created(message(n, 1, json!({}))));
    }
    store.prepend_window(cid(1), page(900, 100), true, None, Some(mid(1259)));
    let window = store.messages(cid(1)).expect("a window");
    assert!(window.at_latest, "the window stays at the latest");
    assert!(window.has_older);
    assert_eq!(window.ids.len(), WINDOW_MAX_MESSAGES);
    assert_eq!(
        window.ids.last(),
        Some(&mid(1259)),
        "what is in view is kept"
    );
    assert_eq!(
        window.ids.first(),
        Some(&mid(960)),
        "the page gives up its oldest"
    );
    assert!(store.message(mid(959)).is_none());

    // With the view well above what the page drops, the newest go.
    store.prepend_window(cid(1), page(900, 60), true, None, Some(mid(1100)));
    let window = store.messages(cid(1)).expect("a window");
    assert!(!window.at_latest);
    assert_eq!(window.ids.first(), Some(&mid(900)));
    assert_eq!(window.ids.last(), Some(&mid(1199)));

    // The first message dropped is the one watched: it stays.
    store.prepend_window(cid(1), page(850, 50), true, None, Some(mid(1150)));
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(
        window.ids.first(),
        Some(&mid(900)),
        "the page gave up all of itself"
    );
    assert_eq!(window.ids.last(), Some(&mid(1199)));
}

/// A message older than a window that has older ones to read is left to the page that reaches it:
/// what lies between the two is not known. A window that begins at the channel's first takes it.
#[test]
fn a_message_told_of_late_joins_no_window_that_begins_after_it() {
    let (mut store, _) = store();
    let page = |from: usize| {
        (from..from + 10)
            .map(|n| message(n, 1, json!({})))
            .collect()
    };
    store.replace_window(cid(1), page(100), true, true, None);
    for n in [50, 95, 105, 110] {
        store.apply_event(created(message(n, 1, json!({}))));
    }
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(window.ids, (100..=110).map(mid).collect::<Vec<_>>());
    assert!(window.has_older);
    store.prepend_window(cid(1), page(90), true, None, None);
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(window.ids, (90..=110).map(mid).collect::<Vec<_>>());

    store.replace_window(cid(1), page(100), false, true, None);
    store.apply_event(created(message(99, 1, json!({}))));
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(window.ids, (99..=110).map(mid).collect::<Vec<_>>());
}

#[test]
fn a_window_followed_live_lets_its_oldest_go_only_well_past_its_cap() {
    let (mut store, _) = store();
    store.replace_window(cid(1), Vec::new(), false, true, None);
    for n in 1..=LIVE_WINDOW_MAX_MESSAGES {
        store.apply_event(created(message(n, 1, json!({}))));
    }
    assert_eq!(
        store.messages(cid(1)).expect("a window").ids.len(),
        LIVE_WINDOW_MAX_MESSAGES
    );
    store.apply_event(created(message(LIVE_WINDOW_MAX_MESSAGES + 1, 1, json!({}))));
    let window = store.messages(cid(1)).expect("a window");
    assert_eq!(window.ids.len(), WINDOW_MAX_MESSAGES);
    assert!(window.has_older);
    assert!(store.message(mid(1)).is_none());
}

#[test]
fn windows_past_their_cap_go_but_none_shown() {
    let (mut store, _) = store();
    store.subscribe(Topic::Messages(cid(100)));
    for n in 100..=100 + KEPT_WINDOWS_MAX {
        store.ingest(
            Included {
                channels: Some(vec![channel(n, json!({}))]),
                ..Included::default()
            },
            None,
        );
        store.replace_window(cid(n), vec![message(n, n, json!({}))], false, true, None);
    }
    assert_eq!(store.held_windows().len(), KEPT_WINDOWS_MAX);
    assert!(store.messages(cid(100)).is_some(), "the shown window stays");
    assert!(
        store.messages(cid(101)).is_none(),
        "the oldest unshown goes"
    );
    assert!(
        store.message(mid(101)).is_some(),
        "its message is loose, not gone"
    );
}

#[test]
fn a_window_shown_as_held_is_the_last_to_go_and_one_not_at_the_latest_is_not_shown_so() {
    let (mut store, _) = store();
    for n in 100..100 + KEPT_WINDOWS_MAX - 1 {
        store.replace_window(cid(n), vec![message(n, n, json!({}))], false, true, None);
    }
    store.replace_window(cid(99), Vec::new(), true, false, None);
    assert_eq!(store.held_windows().len(), KEPT_WINDOWS_MAX);
    assert!(
        !store.show_latest_window(cid(99)),
        "a window short of the latest is read again"
    );
    assert!(!store.show_latest_window(cid(98)), "no window is held");
    assert!(store.show_latest_window(cid(100)));
    // Past the cap by one: the oldest shown goes, not the one just opened as held.
    store.replace_window(cid(200), Vec::new(), false, true, None);
    assert!(store.messages(cid(100)).is_some());
    assert!(store.messages(cid(101)).is_none());
    assert_eq!(store.held_windows().len(), KEPT_WINDOWS_MAX);
}

#[test]
fn loose_messages_past_their_cap_go_but_none_shown() {
    let (mut store, _) = store();
    store.subscribe(Topic::Message(mid(1)));
    for n in 1..=LOOSE_MESSAGES_MAX + 50 {
        store.apply_event(created(message(n, 1, json!({}))));
    }
    assert_eq!(store.loose.len(), LOOSE_MESSAGES_MAX);
    assert!(store.message(mid(1)).is_some(), "the shown message stays");
    assert!(store.message(mid(2)).is_none(), "the oldest unshown goes");
    assert!(store.message(mid(LOOSE_MESSAGES_MAX + 50)).is_some());
}

#[test]
#[expect(
    clippy::disallowed_fields,
    reason = "the test gives its people the usernames it looks up"
)]
fn a_username_shared_but_for_case_finds_whoever_wrote_it_so_and_no_one_else() {
    let (mut store, _) = store();
    let named = |n: usize, name: &str| {
        let mut record = user(n);
        record.name = name.to_owned();
        record
    };
    store.ingest(
        Included {
            users: Some(vec![named(2, "Kate"), named(3, "kate"), named(4, "Ana")]),
            ..Included::default()
        },
        None,
    );
    let found = |store: &RecordStore, name: &str| store.user_named(name).map(|user| user.id);
    assert_eq!(found(&store, "Kate"), Some(uid(2)));
    assert_eq!(found(&store, "kate"), Some(uid(3)));
    assert_eq!(found(&store, "KATE"), None, "two names match ignoring case");
    assert_eq!(found(&store, "ANA"), Some(uid(4)));
}

#[test]
fn names_order_by_code_point_and_ties_by_id_whatever_the_language() {
    let (mut store, _) = store();
    let community = |n: usize, name: &str| -> Community {
        parse(json!({
            "id": id("cccccccc-cccc-7ccc-8ccc", n), "owner": null, "small": false, "name": name,
            "icon": null, "defaultChannel": null, "suppressJoinMessages": false,
        }))
    };
    let communities = vec![
        community(1, "b"),
        community(2, "á"),
        community(3, "B"),
        community(5, "a"),
        community(4, "a"),
    ];
    let mut channels: Vec<Channel> = ["b", "á", "B", "a", "a"]
        .iter()
        .enumerate()
        .map(|(n, name)| channel(10 - n, json!({ "name": name, "sortIndex": 1 })))
        .collect();
    // A lower sort index comes first whatever its name.
    channels.push(channel(11, json!({ "name": "z", "sortIndex": 0 })));
    let categories = ["b", "á", "B", "a", "a"]
        .iter()
        .enumerate()
        .map(|(n, name)| -> Category {
            record(
                "category",
                json!({
                    "id": id("cacacaca-caca-7aca-8aca", 10 - n), "community": COMMUNITY,
                    "name": name, "sortIndex": 1,
                }),
            )
        })
        .collect();
    store.bootstrap(
        user(1),
        communities,
        Included {
            channels: Some(channels),
            categories: Some(categories),
            ..Included::default()
        },
        None,
    );
    let named = store
        .communities()
        .iter()
        .map(|community| (community.name.as_str(), community.id.0.as_u128() as u8))
        .collect::<Vec<_>>();
    assert_eq!(named, [("B", 3), ("a", 4), ("a", 5), ("b", 1), ("á", 2)]);
    let community: CommunityId = parse(json!(COMMUNITY));
    let named = store
        .channels(community)
        .iter()
        .map(|channel| (channel.name.as_str(), channel.id.0.as_u128() as u8))
        .collect::<Vec<_>>();
    assert_eq!(
        named,
        [("z", 11), ("B", 8), ("a", 6), ("a", 7), ("b", 10), ("á", 9)]
    );
    let named = store
        .categories(community)
        .iter()
        .map(|category| (category.name.as_str(), category.id.0.as_u128() as u8))
        .collect::<Vec<_>>();
    assert_eq!(named, [("B", 8), ("a", 6), ("a", 7), ("b", 10), ("á", 9)]);
}

#[test]
fn people_past_their_cap_go_but_none_named_or_shown() {
    let (mut store, _) = store();
    store.subscribe(Topic::User(uid(10)));
    store.apply_event(created(message(1, 1, json!({"author": user_id(11)}))));
    let users: Vec<User> = (10..10 + USERS_KEPT_MAX + 10).map(user).collect();
    store.ingest(
        Included {
            users: Some(users),
            ..Included::default()
        },
        None,
    );
    assert!(store.users.len() <= USERS_KEPT_AFTER_TRIM + 1);
    assert!(store.me().is_some(), "the caller stays");
    assert!(store.user(uid(10)).is_some(), "someone shown stays");
    assert!(store.user(uid(11)).is_some(), "an author held stays");
    assert!(store.user(uid(12)).is_none(), "the oldest of the rest goes");
    assert!(
        store.user(uid(10 + USERS_KEPT_MAX + 9)).is_some(),
        "the newest stays"
    );
}

#[test]
fn threads_past_their_cap_go_but_none_followed_pinned_or_holding_a_message() {
    let (mut store, _) = store();
    store.replace_follows(&[cid(1000)]);
    store.set_pins(cid(1001), Vec::new());
    store.put_held_message(record(
        "heldMessage",
        json!({"id": held_id(1), "channelId": channel_id(1002)}),
    ));
    store.set_channel_online(cid(1003), 4, 0);
    let threads: Vec<Channel> = (1000..1000 + THREADS_KEPT_MAX + 1)
        .map(|n| channel(n, json!({"ty": "thread", "parentChannel": channel_id(1)})))
        .collect();
    store.ingest(
        Included {
            channels: Some(threads),
            ..Included::default()
        },
        None,
    );
    assert_eq!(store.threads.len(), THREADS_KEPT_AFTER_TRIM);
    assert!(
        store.channel(cid(1000)).is_some(),
        "a followed thread stays"
    );
    assert!(store.channel(cid(1001)).is_some(), "a pinned thread stays");
    assert!(
        store.channel(cid(1002)).is_some(),
        "a thread holding a message stays"
    );
    assert!(
        store.channel(cid(1003)).is_none(),
        "the oldest of the rest goes"
    );
    assert_eq!(store.channel_online(cid(1003)), None, "with its count");
    assert!(store.channel(cid(1000 + THREADS_KEPT_MAX)).is_some());
}

#[test]
fn unread_tags_past_their_cap_go_those_read_first() {
    let (mut store, _) = store();
    store.put_read_state(parse::<ReadState>(json!({
        "channel": channel_id(1), "lastRead": message_id(0), "lastMessage": null, "mentions": 0,
    })));
    let tagging = json!({"mentions": {"users": [user_id(1)], "roles": [], "everyone": false}});
    for n in 1..=UNREAD_TAGS_MAX + 1 {
        store.apply_event(created(message(n, 1, tagging.clone())));
    }
    assert_eq!(store.unread_tags.len(), UNREAD_TAGS_AFTER_TRIM);
    assert_eq!(store.unread_tag_in(mid(UNREAD_TAGS_MAX + 1)), Some(cid(1)));
    assert_eq!(store.unread_tag_in(mid(1)), None, "the oldest go");
}

#[test]
fn touches_are_forgotten_after_their_time_and_past_their_cap() {
    let (mut store, clock) = store();
    for n in 0..TOUCHES_MAX + 10 {
        clock.set(i64::try_from(n).expect("a time"));
        store.apply_event(ServerEvent::User(UserEvent::Delete {
            id: uid(1_000_000 + n),
        }));
    }
    assert_eq!(store.touched_at.len(), TOUCHES_MAX);
    clock.set(i64::try_from(TOUCHES_MAX).expect("a time") + TOUCH_MEMORY_MS + 20);
    store.apply_event(ServerEvent::User(UserEvent::Delete { id: uid(5) }));
    assert_eq!(
        store.touched_at.len(),
        1,
        "what is older than the memory is forgotten"
    );
}

/// A community's read as `GET /communities/{id}` answers it, naming it `name`.
fn community_read(name: &str) -> Included {
    Included {
        communities: Some(vec![record(
            "community",
            json!({ "id": COMMUNITY, "name": name }),
        )]),
        ..Included::default()
    }
}

fn community_event(fields: Value) -> ServerEvent {
    let mut event = json!({ "serverEvent": "community", "id": COMMUNITY });
    merge(&mut event, fields);
    parse(event)
}

#[test]
fn a_record_updated_while_first_read_is_installed_with_the_update_over_it() {
    let (mut store, clock) = store();
    let id: CommunityId = parse(json!(COMMUNITY));
    clock.set(1_000);
    let since = 1_000;
    clock.set(1_010);
    store.apply_event(community_event(
        json!({ "type": "update", "defaultChannel": channel_id(1) }),
    ));
    store.apply_event(community_event(
        json!({ "type": "update", "name": "Newer" }),
    ));
    clock.set(1_020);
    // The read's snapshot came before either update.
    store.ingest(community_read("Older"), Some(since));
    let held = store.community(id).expect("the community is held");
    assert_eq!(held.name, "Newer");
    assert_eq!(held.default_channel, Some(cid(1)));
    // Held now, it is the stream's: the same read again changes nothing.
    store.ingest(community_read("Older"), Some(since));
    assert_eq!(store.community(id).unwrap().name, "Newer");
    // A read sent after the updates stands as it came.
    clock.set(2_000);
    store.ingest(community_read("Newest"), Some(2_000));
    assert_eq!(store.community(id).unwrap().name, "Newest");
}

#[test]
fn a_record_deleted_while_first_read_stays_away() {
    let (mut store, clock) = store();
    clock.set(1_010);
    store.apply_event(community_event(
        json!({ "type": "update", "name": "Newer" }),
    ));
    store.apply_event(community_event(json!({ "type": "delete" })));
    store.ingest(community_read("Older"), Some(1_000));
    assert!(store.community(parse(json!(COMMUNITY))).is_none());
}

#[test]
fn the_updates_kept_of_a_record_not_held_are_the_newest_few() {
    let (mut store, clock) = store();
    clock.set(1_000);
    for n in 0..UNAPPLIED_UPDATES_MAX + 5 {
        store.apply_event(community_event(
            json!({ "type": "update", "name": format!("n{n}") }),
        ));
    }
    let key = Touched::Community(parse(json!(COMMUNITY)));
    assert_eq!(
        store.touched_at.get(&key).unwrap().unapplied.len(),
        UNAPPLIED_UPDATES_MAX
    );
    store.ingest(community_read("Older"), Some(1_000));
    assert_eq!(
        store.community(parse(json!(COMMUNITY))).unwrap().name,
        format!("n{}", UNAPPLIED_UPDATES_MAX + 4)
    );
    assert!(store.touched_at.get(&key).unwrap().unapplied.is_empty());
}

#[test]
fn refusals_and_removed_channels_past_their_cap_go_but_none_shown() {
    let (mut store, _) = store();
    store.subscribe(Topic::User(uid(0)));
    for n in 0..=ONE_AT_A_TIME_KEPT_MAX {
        store.mark_missing(Missing::User(uid(n)));
    }
    assert_eq!(store.missing.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert!(
        store.missing(Missing::User(uid(0))),
        "a shown refusal stays"
    );
    assert!(!store.missing(Missing::User(uid(1))));

    let channels: Vec<Channel> = (10..=10 + ONE_AT_A_TIME_KEPT_MAX)
        .map(|n| channel(n, json!({})))
        .collect();
    store.ingest(
        Included {
            channels: Some(channels),
            ..Included::default()
        },
        None,
    );
    for n in 10..=10 + ONE_AT_A_TIME_KEPT_MAX {
        store.apply_event(ServerEvent::Channel(
            aspen_wire::message_enum::server_event::ChannelEvent::Delete { id: cid(n) },
        ));
    }
    assert_eq!(store.removed_channels.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert!(!store.channel_removed(cid(10)));
    assert!(store.channel_removed(cid(11)));
}

#[test]
fn a_community_samples_no_more_members_than_its_cap_but_the_caller() {
    let (mut store, _) = store();
    let memberships: Vec<Value> = (2..2 + MEMBERS_SAMPLED_MAX)
        .chain([1])
        .map(|n| {
            json!({"community": COMMUNITY, "user": user_id(n), "roles": [], "sortIndex": null,
                "nickname": null})
        })
        .collect();
    for membership in memberships {
        store.apply_event(parse(json!({
            "serverEvent": "userCommunity", "type": "create",
            "community": membership["community"], "user": membership["user"],
            "roles": [], "sortIndex": null, "nickname": null,
        })));
    }
    let community: CommunityId = parse(json!(COMMUNITY));
    assert_eq!(store.member_ids(community).len(), MEMBERS_SAMPLED_MAX + 1);
    assert!(store.member_ids(community).contains(&uid(1)));
}

#[test]
fn arrivals_and_departures_remember_the_latest() {
    let (mut store, _) = store();
    for n in 1..=MAX_ARRIVALS + 1 {
        store.apply_event(created(message(n, 1, json!({}))));
        store.apply_event(ServerEvent::Message(MessageEvent::Delete { id: mid(n) }));
    }
    assert_eq!(store.arrivals.len(), MAX_ARRIVALS);
    assert_eq!(store.departures.len(), MAX_ARRIVALS);
    assert!(store.arrived_at(mid(1)).is_none());
    assert!(store.departed_at(mid(MAX_ARRIVALS + 1)).is_some());
}

/// An arrival is fresh for as long as asked, by the clock that stamped it, and a message read in
/// with history never arrived.
#[test]
fn an_arrival_is_fresh_within_the_time_asked() {
    let (mut store, clock) = store();
    clock.set(50_000);
    store.apply_event(created(message(1, 1, json!({}))));
    assert!(store.arrived_within(mid(1), 10_000));
    clock.set(60_000);
    assert!(store.arrived_within(mid(1), 10_000));
    clock.set(60_001);
    assert!(!store.arrived_within(mid(1), 10_000));
    assert!(!store.arrived_within(mid(2), 10_000));
}

/// A deletion is recent for as long as asked, by the clock that stamped it.
#[test]
fn a_departure_is_recent_within_the_time_asked() {
    let (mut store, clock) = store();
    store.apply_event(created(message(1, 1, json!({}))));
    clock.set(50_000);
    store.apply_event(ServerEvent::Message(MessageEvent::Delete { id: mid(1) }));
    clock.set(51_000);
    assert!(store.departed_within(mid(1), 1_000));
    clock.set(51_001);
    assert!(!store.departed_within(mid(1), 1_000));
    assert!(!store.departed_within(mid(2), 1_000));
}

/// What a long session holds is bounded by what its communities are and what is shown, never
/// by how long it ran: a day of messages, people, and threads arriving in channels not followed
/// live leaves the store no larger than an hour of them did.
#[test]
fn a_long_session_holds_no_more_than_a_short_one() {
    let (mut store, clock) = store();
    let session = |store: &mut RecordStore, from: usize, to: usize| {
        for n in from..to {
            clock.set(i64::try_from(n).expect("a time") * 1_000);
            store.ingest(
                Included {
                    users: Some(vec![user(100 + n)]),
                    ..Included::default()
                },
                None,
            );
            store.apply_event(created(message(
                n,
                1,
                json!({"author": user_id(100 + n), "kind": "poll", "poll": poll_id(n)}),
            )));
            store.apply_event(poll_created(n));
            store.note_typing(cid(1), uid(100 + n), Some(clock.get() + 3_000));
            store.expire_typing(clock.get());
            store.apply_event(parse(json!({
                "serverEvent": "heldMessageChanged",
                "held": record_json("heldMessage", json!({"id": held_id(n)})),
            })));
            store.apply_event(parse(json!({
                "serverEvent": "heldMessagePosted", "held": held_id(n), "channel": channel_id(1),
                "message": message_id(n),
            })));
            if n % 10 == 0 {
                store.apply_event(ServerEvent::Message(MessageEvent::Delete { id: mid(n) }));
            }
            let call = json!({"id": voice_session_id(n), "session": voice_session_id(n)});
            store.apply_event(voice_created("voiceSession", call.clone()));
            let mut participant = call.clone();
            merge(&mut participant, json!({"user": user_id(100 + n)}));
            store.apply_event(voice_created("voiceParticipant", participant));
            let mut ring = call;
            merge(&mut ring, json!({"caller": user_id(100 + n)}));
            store.apply_event(voice_created("voiceRing", ring));
            store.apply_event(ServerEvent::VoiceSpeaking {
                channel: cid(1),
                user: uid(100 + n),
                speaking: true,
            });
            store.apply_event(parse(json!({
                "serverEvent": "voiceSession", "type": "delete", "id": voice_session_id(n),
            })));
            // As the owner does after every write, telling the views.
            store.take_changes();
        }
    };
    session(&mut store, 1, 20_000);
    let short = store.held_size();
    session(&mut store, 20_000, 60_000);
    let long = store.held_size();
    assert!(
        long <= short,
        "{long} entries after the long session, {short} after the short"
    );
}

#[test]
fn a_message_evicted_takes_what_was_kept_for_it_but_a_poll_shown_apart() {
    let (mut store, _) = store();
    let page = |from: usize| -> Vec<Message> {
        (from..from + 200)
            .map(|n| message(n, 1, json!({"kind": "poll", "poll": poll_id(n)})))
            .collect()
    };
    store.replace_window(cid(1), page(1000), true, true, None);
    store.ingest(
        Included {
            linked_messages: Some(vec![link(1198, "available"), link(1199, "deleted")]),
            ..Included::default()
        },
        None,
    );
    store.apply_event(poll_created(1198));
    store.apply_event(poll_created(1199));
    store.subscribe(Topic::Poll(parse(json!(poll_id(1199)))));
    store.take_changes();
    store.prepend_window(cid(1), page(800), true, None, None);
    assert!(store.message(mid(1198)).is_none(), "the newest are let go");
    let changes = store.take_changes();
    assert!(changes.contains(&Topic::HeldThreadOf(mid(1198))));
    assert!(changes.contains(&Topic::Annotations(mid(1198))));
    assert!(
        store.linked_message(mid(1198)).is_none(),
        "a link that found it is read again"
    );
    assert_eq!(
        store.linked_message(mid(1199)).map(|link| link.state),
        Some(LinkedState::Deleted),
        "a link that found it deleted stays"
    );
    assert!(store.poll(parse(json!(poll_id(1198)))).is_none());
    assert!(
        store.poll(parse(json!(poll_id(1199)))).is_some(),
        "a poll shown apart from its message stays"
    );
}

#[test]
fn links_into_a_channel_removed_find_it_unavailable_though_no_window_held_it() {
    let (mut store, _) = store();
    store.ingest(
        Included {
            channels: Some(vec![channel(2, json!({}))]),
            messages: Some(vec![message(5, 2, json!({}))]),
            linked_messages: Some(vec![link(5, "available")]),
            ..Included::default()
        },
        None,
    );
    store.apply_event(ServerEvent::Channel(
        aspen_wire::message_enum::server_event::ChannelEvent::Delete { id: cid(2) },
    ));
    assert!(store.message(mid(5)).is_none());
    assert_eq!(
        store.linked_message(mid(5)).map(|link| link.state),
        Some(LinkedState::Unavailable)
    );
}

#[test]
fn a_link_found_after_being_missed_is_no_longer_missing() {
    let (mut store, _) = store();
    store.mark_missing(Missing::Link(mid(5)));
    store.ingest(
        Included {
            linked_messages: Some(vec![link(5, "deleted")]),
            ..Included::default()
        },
        None,
    );
    assert!(!store.missing(Missing::Link(mid(5))));
    assert_eq!(
        store.linked_message(mid(5)).map(|link| link.state),
        Some(LinkedState::Deleted)
    );
}

#[test]
fn links_warned_messages_and_icons_past_their_cap_go_but_none_shown() {
    let (mut store, _) = store();
    store.subscribe(Topic::Link(mid(0)));
    store.subscribe(Topic::Warned(mid(0)));
    store.subscribe(Topic::Icon(parse(json!(icon_id(0)))));
    let warned = |n: usize| -> ReviewedMessage {
        parse(json!({
            "deletedAt": null,
            "message": record_json("message", json!({
                "id": message_id(n), "attachments": [attachment_id(n)],
            })),
            "removedAttachments": [],
        }))
    };
    // One shown and one more than the cap: the two oldest of the rest go.
    for n in 0..=ONE_AT_A_TIME_KEPT_MAX + 1 {
        store.ingest(
            Included {
                linked_messages: Some(vec![link(n, "deleted")]),
                warned_messages: Some(vec![warned(n)]),
                attachments: Some(vec![record("attachment", json!({"id": attachment_id(n)}))]),
                ..Included::default()
            },
            None,
        );
        store.put_icon(record::<Icon>("icon", json!({"id": icon_id(n)})));
    }
    assert_eq!(store.links.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert_eq!(store.warned.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert_eq!(store.icons.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert!(store.linked_message(mid(0)).is_some(), "a shown link stays");
    assert!(store.warned_message(mid(0)).is_some());
    assert!(store.icon(parse(json!(icon_id(0)))).is_some());
    assert!(
        store.linked_message(mid(1)).is_none(),
        "the oldest unshown goes"
    );
    assert!(store.warned_message(mid(1)).is_none());
    assert!(store.icon(parse(json!(icon_id(1)))).is_none());
    assert!(
        store.attachment(parse(json!(attachment_id(1)))).is_none(),
        "a warned message let go lets go of its files"
    );
    assert!(store.warned_message(mid(3)).is_some());
    assert!(store.attachment(parse(json!(attachment_id(3)))).is_some());
}

/// A deployment that predates `removedAttachments` leaves it out when nothing was removed; the
/// warned message reads, with no removed files, and letting it go lets go of its own.
#[test]
fn a_warned_message_without_removed_files_named_has_none() {
    let (mut store, _) = store();
    let warned: ReviewedMessage = parse(json!({
        "deletedAt": null,
        "message": record_json("message", json!({
            "id": message_id(0), "attachments": [attachment_id(0)],
        })),
    }));
    assert!(warned.removed().is_empty());
    store.ingest(
        Included {
            warned_messages: Some(vec![warned]),
            attachments: Some(vec![record("attachment", json!({"id": attachment_id(0)}))]),
            ..Included::default()
        },
        None,
    );
    assert!(store.warned_message(mid(0)).is_some());
    for n in 1..=ONE_AT_A_TIME_KEPT_MAX {
        store.ingest(
            Included {
                warned_messages: Some(vec![parse(json!({
                    "deletedAt": null,
                    "message": record_json("message", json!({"id": message_id(n)})),
                    "removedAttachments": [],
                }))]),
                ..Included::default()
            },
            None,
        );
    }
    assert!(store.warned_message(mid(0)).is_none());
    assert!(store.attachment(parse(json!(attachment_id(0)))).is_none());
}

#[test]
fn an_icon_put_again_is_the_newest() {
    let (mut store, _) = store();
    for n in 0..ONE_AT_A_TIME_KEPT_MAX {
        store.put_icon(record::<Icon>("icon", json!({"id": icon_id(n)})));
    }
    store.put_icon(record::<Icon>("icon", json!({"id": icon_id(0)})));
    store.put_icon(record::<Icon>(
        "icon",
        json!({"id": icon_id(ONE_AT_A_TIME_KEPT_MAX)}),
    ));
    assert!(store.icon(parse(json!(icon_id(0)))).is_some());
    assert!(store.icon(parse(json!(icon_id(1)))).is_none());
}

#[test]
fn held_messages_settled_are_remembered_only_so_long() {
    let (mut store, _) = store();
    for n in 0..=ONE_AT_A_TIME_KEPT_MAX {
        store.apply_event(parse(json!({
            "serverEvent": "heldMessageCancelled", "held": held_id(n), "channel": channel_id(1),
        })));
    }
    assert_eq!(store.settled_held.len(), ONE_AT_A_TIME_KEPT_MAX);
    store.put_held_message(record("heldMessage", json!({"id": held_id(0)})));
    store.put_held_message(record("heldMessage", json!({"id": held_id(1)})));
    assert!(
        store.held_message(parse(json!(held_id(0)))).is_some(),
        "one settled long ago may come back"
    );
    assert!(store.held_message(parse(json!(held_id(1)))).is_none());
}

#[test]
fn expiring_typing_tells_when_the_next_runs_out() {
    let (mut store, _) = store();
    assert_eq!(store.expire_typing(0), None);
    store.note_typing(cid(1), uid(2), Some(1_000));
    store.note_typing(cid(1), uid(3), Some(3_000));
    store.note_typing(cid(2), uid(4), Some(2_000));
    assert_eq!(store.expire_typing(999), Some(1_000));
    assert_eq!(store.expire_typing(1_000), Some(2_000));
    assert_eq!(store.expire_typing(2_500), Some(3_000));
    assert_eq!(store.expire_typing(3_000), None);
    assert!(store.typing.is_empty());
}

#[test]
fn people_typing_calling_making_polls_or_warned_about_are_kept_past_the_cap() {
    let (mut store, _) = store();
    store.note_typing(cid(1), uid(10), Some(i64::MAX));
    store.apply_event(voice_created("voiceSession", json!({})));
    store.apply_event(voice_created(
        "voiceParticipant",
        json!({"user": user_id(14)}),
    ));
    store.apply_event(voice_created(
        "voiceRing",
        json!({"user": user_id(15), "caller": user_id(16)}),
    ));
    let mut poll = record_json("poll", json!({"id": poll_id(1), "createdBy": user_id(11)}));
    merge(&mut poll, json!({"serverEvent": "poll", "type": "create"}));
    store.apply_event(parse(poll));
    store.ingest(
        Included {
            warned_messages: Some(vec![parse(json!({
                "deletedAt": null,
                "message": record_json("message", json!({"author": user_id(12)})),
                "removedAttachments": [],
            }))]),
            ..Included::default()
        },
        None,
    );
    let users: Vec<User> = (10..10 + USERS_KEPT_MAX + 10).map(user).collect();
    store.ingest(
        Included {
            users: Some(users),
            ..Included::default()
        },
        None,
    );
    assert!(store.user(uid(10)).is_some(), "someone typing stays");
    assert!(store.user(uid(11)).is_some(), "a poll's maker stays");
    assert!(
        store.user(uid(12)).is_some(),
        "a warned message's author stays"
    );
    assert!(store.user(uid(14)).is_some(), "someone in a call stays");
    assert!(store.user(uid(15)).is_some(), "someone a call rings stays");
    assert!(store.user(uid(16)).is_some(), "who rings them stays");
    assert!(store.user(uid(13)).is_none(), "the oldest of the rest goes");
}

#[test]
fn a_call_ended_takes_its_rings_and_participants_though_the_call_was_never_held() {
    let (mut store, _) = store();
    store.take_changes();
    let empty = store.held_size();
    store.apply_event(voice_created(
        "voiceParticipant",
        json!({"user": user_id(2)}),
    ));
    store.apply_event(voice_created("voiceRing", json!({"user": user_id(1)})));
    assert_eq!(store.my_rings().len(), 1);
    store.take_changes();
    store.apply_event(parse(json!({
        "serverEvent": "voiceSession", "type": "delete", "id": voice_session_id(1),
    })));
    assert!(store.my_rings().is_empty());
    assert_eq!(store.take_changes(), vec![Topic::Rings]);
    // What stays is when the stream last changed the call, which `remember` forgets in time, so a
    // read sent before the call ended cannot bring it back.
    assert_eq!(store.held_size(), empty + 1);
}

#[test]
fn clearing_leaves_what_a_new_store_holds() {
    let (mut store, _) = store();
    let community: CommunityId = parse(json!(COMMUNITY));
    store.note_typing(cid(1), uid(2), Some(1_000));
    store.note_mana(cid(1), parse(record_json("mana", json!({}))));
    store.set_channel_online(cid(1), 3, 0);
    store.note_channel_online(cid(1), 4, 1);
    store.set_chosen_presence(Some(ChosenPresence {
        presence_override: aspen_wire::user::PresenceOverride::Away,
        until: None,
    }));
    store.put_icon(record::<Icon>("icon", json!({})));
    store.replace_saves(&[parse(json!({"id": held_id(9), "message": message_id(1)}))]);
    store.set_pins(cid(1), vec![record("pin", json!({}))]);
    store.set_frequent_emoji(Some(community), vec!["👍".into()], 0);
    store.apply_event(poll_created(1));
    store.set_my_vote(parse(json!(poll_id(1))), 0, true);
    store.set_my_write_in(parse(json!(poll_id(1))), 2, true);
    store.put_held_message(record("heldMessage", json!({})));
    store.fill_scheduled_message(record("scheduledMessage", json!({"id": held_id(2)})));
    store.apply_event(parse(json!({
        "serverEvent": "heldMessageCancelled", "held": held_id(3), "channel": channel_id(1),
    })));
    store.ingest(
        Included {
            linked_messages: Some(vec![link(1, "deleted")]),
            warned_messages: Some(vec![parse(json!({
                "deletedAt": null, "message": record_json("message", json!({})),
                "removedAttachments": [],
            }))]),
            ..Included::default()
        },
        None,
    );
    store.replace_invites(
        community,
        vec![record("invite", json!({}))],
        Some("x".into()),
    );
    store.replace_bans(community, vec![record("communityBan", json!({}))], None);
    store.replace_voice_mutes(community, vec![record("voiceMute", json!({}))], None);
    store.set_standing_ban(community, uid(5), None);
    store.set_voice_muted(community, uid(5), true);
    store.put_bulk_ban(record("bulkBan", json!({})));
    store.set_plugins(vec![record("plugin", json!({}))]);
    store.set_annotations(&[mid(1)], vec![record("messageAnnotation", json!({}))]);
    store.set_user_annotations(uid(2), vec![record("userAnnotation", json!({}))]);
    store.put_community_plugin(record("communityPlugin", json!({})));
    store.set_commands(cid(1), vec![record("botCommands", json!({}))]);
    store.apply_event(voice_created("voiceSession", json!({})));
    store.apply_event(voice_created("voiceParticipant", json!({})));
    store.apply_event(voice_created("voiceRing", json!({})));
    store.clear();
    store.take_changes();
    let fresh = RecordStore::new(Rc::new(|| 0));
    assert_eq!(store.held_size(), fresh.held_size());
    assert_eq!(store.chosen_presence(), None);
}

#[test]
fn bans_and_mutes_read_one_person_at_a_time_past_their_cap_go_but_none_shown() {
    let (mut store, _) = store();
    let community: CommunityId = parse(json!(COMMUNITY));
    store.subscribe(Topic::Ban(community, uid(0)));
    store.subscribe(Topic::VoiceMute(community, uid(0)));
    for n in 0..=ONE_AT_A_TIME_KEPT_MAX {
        store.set_standing_ban(community, uid(n), None);
        store.set_voice_muted(community, uid(n), false);
    }
    assert_eq!(store.ban_of.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert_eq!(store.voice_mute_of.len(), ONE_AT_A_TIME_KEPT_MAX);
    assert!(matches!(store.standing_ban(community, uid(0)), Some(None)));
    assert_eq!(store.voice_muted(community, uid(0)), Some(false));
    assert!(store.standing_ban(community, uid(1)).is_none());
    assert_eq!(store.voice_muted(community, uid(1)), None);
}

#[test]
fn a_community_removed_takes_its_moderation_and_its_use_of_plugins() {
    let (mut store, _) = store();
    let community: CommunityId = parse(json!(COMMUNITY));
    store.replace_invites(
        community,
        vec![record("invite", json!({}))],
        Some("next".into()),
    );
    store.replace_bans(
        community,
        vec![record("communityBan", json!({}))],
        Some("more".into()),
    );
    store.set_standing_ban(community, uid(4), None);
    store.replace_voice_mutes(community, vec![record("voiceMute", json!({}))], None);
    store.set_voice_muted(community, uid(4), true);
    store.put_community_plugin(record("communityPlugin", json!({})));
    store.remove_community(community);
    assert!(store.invites(community).is_empty());
    assert!(store.bans(community).is_none());
    assert!(store.standing_ban(community, uid(4)).is_none());
    assert!(store.voice_mutes(community).is_none());
    assert_eq!(store.voice_muted(community, uid(4)), None);
    assert!(store.community_plugins(community).is_none());
    assert!(store.list_cursors.is_empty());
}

#[test]
fn what_plugins_say_of_a_message_not_held_comes_with_the_message() {
    let (mut store, _) = store();
    let annotation = |n: usize| {
        let mut event = record_json(
            "messageAnnotation",
            json!({"id": id("a0a0a0a0-a0a0-7a0a-8a0a", n), "message": message_id(n)}),
        );
        merge(
            &mut event,
            json!({"serverEvent": "messageAnnotation", "type": "create"}),
        );
        parse::<ServerEvent>(event)
    };
    store.set_plugins(vec![record("plugin", json!({}))]);
    store.apply_event(created(message(1, 1, json!({}))));
    store.apply_event(annotation(1));
    store.apply_event(annotation(2));
    assert_eq!(store.annotations(mid(1)).len(), 1);
    assert!(store.annotations(mid(2)).is_empty());
    assert!(!store.annotations.contains_key(&mid(2)));
}

#[test]
fn a_plugin_no_longer_granted_to_note_people_takes_its_notes_of_them() {
    let (mut store, _) = store();
    let person: UserId = parse(json!("11111111-1111-7111-8111-000000000002"));
    store.set_plugins(vec![record("plugin", json!({}))]);
    store.set_user_annotations(person, vec![record("userAnnotation", json!({}))]);
    assert_eq!(
        store.user_annotations(person).map(|held| held.len()),
        Some(1)
    );
    store.set_plugins(vec![record("plugin", json!({ "annotatesUsers": false }))]);
    assert_eq!(
        store.user_annotations(person).map(|held| held.len()),
        Some(0)
    );
}

#[test]
fn a_channel_removed_or_let_go_takes_its_commands() {
    let (mut store, _) = store();
    store.ingest(
        Included {
            channels: Some(vec![channel(2, json!({}))]),
            ..Included::default()
        },
        None,
    );
    store.set_commands(cid(2), Vec::new());
    store.apply_event(ServerEvent::Channel(
        aspen_wire::message_enum::server_event::ChannelEvent::Delete { id: cid(2) },
    ));
    assert!(store.commands(cid(2)).is_none());
    assert!(store.commands.is_empty());
}

#[test]
fn people_banned_muted_or_making_invites_are_kept_past_the_cap() {
    let (mut store, _) = store();
    let community: CommunityId = parse(json!(COMMUNITY));
    store.replace_bans(
        community,
        vec![record("communityBan", json!({"user": user_id(10)}))],
        None,
    );
    store.set_voice_muted(community, uid(11), true);
    store.upsert_invite(record("invite", json!({"createdBy": user_id(12)})));
    store.set_user_annotations(uid(13), Vec::new());
    let users: Vec<User> = (10..10 + USERS_KEPT_MAX + 10).map(user).collect();
    store.ingest(
        Included {
            users: Some(users),
            ..Included::default()
        },
        None,
    );
    assert!(store.user(uid(10)).is_some(), "someone banned stays");
    assert!(store.user(uid(11)).is_some(), "someone muted stays");
    assert!(store.user(uid(12)).is_some(), "an invite's maker stays");
    assert!(store.user(uid(13)).is_none(), "the oldest of the rest goes");
    assert!(
        store.user_annotations(uid(13)).is_none(),
        "with what plugins say of them"
    );
}

#[test]
fn a_poll_closed_by_request_replaces_the_one_held_and_drops_votes_on_answers_gone() {
    let (mut store, _) = store();
    store.add_message(message(1, 1, json!({"kind": "poll", "poll": poll_id(1)})));
    let written = json!([{"label": "mine", "writtenBy": user_id(1)}]);
    let mut open = record_json("poll", json!({"id": poll_id(1), "writeIns": written}));
    merge(&mut open, json!({"serverEvent": "poll", "type": "create"}));
    store.apply_event(parse(open));
    let poll: PollId = parse(json!(poll_id(1)));
    store.set_my_vote(poll, 2, true);
    store.set_my_write_in(poll, 2, true);
    let closed: Poll = record(
        "poll",
        json!({"id": poll_id(1), "closedAt": "2026-01-02T00:00:00Z", "writeIns": [null]}),
    );
    store.update_poll(closed);
    assert!(
        store
            .poll(poll)
            .is_some_and(|held| held.closed_at.is_some())
    );
    assert!(
        store.my_votes(poll).is_empty(),
        "the answer voted for was removed"
    );
    assert!(store.my_write_ins(poll).is_empty());
    // A poll not held is not taken up from a request's answer alone.
    let other: PollId = parse(json!(poll_id(2)));
    store.update_poll(record("poll", json!({"id": poll_id(2)})));
    assert!(store.poll(other).is_none());
}

/// A participant of the call on channel 1 (session 1), user `n`, with `fields` laid over them.
fn call_participant(n: usize, fields: Value) -> Value {
    let mut laid = json!({"session": voice_session_id(1), "user": user_id(n)});
    merge(&mut laid, fields);
    laid
}

/// Whether each participant of the call on channel 1 speaks, and when they last began, in the
/// order they joined.
fn spoken(store: &RecordStore) -> Vec<(UserId, bool, Option<i64>)> {
    store
        .channel_voice(cid(1))
        .participants
        .iter()
        .map(|participant| {
            (
                participant.user,
                participant.speaking,
                participant.last_spoke_at,
            )
        })
        .collect()
}

#[test]
fn a_read_of_a_call_says_who_speaks_and_keeps_when_they_began() {
    let (mut store, clock) = store();
    let call = json!({"id": voice_session_id(1)});
    store.apply_event(voice_created("voiceSession", call.clone()));
    for n in [2, 3, 4] {
        store.apply_event(voice_created(
            "voiceParticipant",
            call_participant(n, json!({})),
        ));
    }
    clock.set(5_000);
    store.apply_event(ServerEvent::VoiceSpeaking {
        channel: cid(1),
        user: uid(2),
        speaking: true,
    });
    clock.set(6_000);
    store.apply_event(ServerEvent::VoiceSpeaking {
        channel: cid(1),
        user: uid(3),
        speaking: true,
    });
    clock.set(7_000);
    store.ingest(
        Included {
            voice_sessions: Some(vec![record("voiceSession", call)]),
            voice_participants: Some(vec![
                record(
                    "voiceParticipant",
                    call_participant(2, json!({"speaking": true})),
                ),
                record(
                    "voiceParticipant",
                    call_participant(3, json!({"speaking": false})),
                ),
                record(
                    "voiceParticipant",
                    call_participant(4, json!({"speaking": true})),
                ),
            ]),
            ..Included::default()
        },
        None,
    );
    assert_eq!(
        spoken(&store),
        [
            (uid(2), true, Some(5_000)),
            (uid(3), false, Some(6_000)),
            (uid(4), true, Some(7_000)),
        ]
    );
}

#[test]
fn a_participant_created_speaking_began_when_the_store_heard() {
    let (mut store, clock) = store();
    store.apply_event(voice_created(
        "voiceSession",
        json!({"id": voice_session_id(1)}),
    ));
    clock.set(3_000);
    store.apply_event(voice_created(
        "voiceParticipant",
        call_participant(2, json!({"speaking": true})),
    ));
    assert_eq!(spoken(&store), [(uid(2), true, Some(3_000))]);
}

#[test]
fn an_update_says_whether_they_speak_and_leaves_it_when_silent_on_it() {
    let (mut store, clock) = store();
    store.apply_event(voice_created(
        "voiceSession",
        json!({"id": voice_session_id(1)}),
    ));
    store.apply_event(voice_created(
        "voiceParticipant",
        call_participant(2, json!({})),
    ));
    let update = |fields: Value| {
        let mut event = call_participant(2, fields);
        merge(
            &mut event,
            json!({"serverEvent": "voiceParticipant", "type": "update"}),
        );
        parse::<ServerEvent>(event)
    };
    clock.set(3_000);
    store.apply_event(update(json!({"speaking": true})));
    assert_eq!(spoken(&store), [(uid(2), true, Some(3_000))]);
    // The `voiceSpeaking` that follows the update says the same, and changes nothing.
    clock.set(3_500);
    store.apply_event(ServerEvent::VoiceSpeaking {
        channel: cid(1),
        user: uid(2),
        speaking: true,
    });
    assert_eq!(spoken(&store), [(uid(2), true, Some(3_000))]);
    clock.set(4_000);
    store.apply_event(update(json!({"muted": true})));
    assert_eq!(spoken(&store), [(uid(2), true, Some(3_000))]);
    store.apply_event(update(json!({"speaking": false})));
    assert_eq!(spoken(&store), [(uid(2), false, Some(3_000))]);
}

#[test]
fn a_read_sent_before_a_speaking_change_does_not_undo_it() {
    // From a deployment that carries `speaking` in the record, and from one that predates it,
    // which tells of it by `voiceSpeaking` alone.
    let changes = [
        {
            let mut event = call_participant(2, json!({"speaking": true}));
            merge(
                &mut event,
                json!({"serverEvent": "voiceParticipant", "type": "update"}),
            );
            parse::<ServerEvent>(event)
        },
        ServerEvent::VoiceSpeaking {
            channel: cid(1),
            user: uid(2),
            speaking: true,
        },
    ];
    for change in changes {
        let (mut store, clock) = store();
        let call = json!({"id": voice_session_id(1)});
        store.apply_event(voice_created("voiceSession", call.clone()));
        store.apply_event(voice_created(
            "voiceParticipant",
            call_participant(2, json!({})),
        ));
        let sent = 1_000;
        clock.set(2_000);
        store.apply_event(change);
        store.ingest(
            Included {
                voice_sessions: Some(vec![record("voiceSession", call)]),
                voice_participants: Some(vec![record(
                    "voiceParticipant",
                    call_participant(2, json!({"speaking": false})),
                )]),
                ..Included::default()
            },
            Some(sent),
        );
        assert_eq!(spoken(&store), [(uid(2), true, Some(2_000))]);
    }
}

#[test]
fn a_read_sent_before_someone_joined_keeps_them_in_the_call() {
    let (mut store, clock) = store();
    let call = json!({"id": voice_session_id(1), "session": voice_session_id(1)});
    let participant = |n: usize| {
        let mut laid = call.clone();
        merge(&mut laid, json!({"user": user_id(n)}));
        laid
    };
    store.apply_event(voice_created("voiceSession", call.clone()));
    store.apply_event(voice_created("voiceParticipant", participant(2)));
    let sent = 1_000;
    clock.set(2_000);
    store.apply_event(voice_created("voiceParticipant", participant(3)));
    store.apply_event(ServerEvent::VoiceSpeaking {
        channel: cid(1),
        user: uid(3),
        speaking: true,
    });
    store.ingest(
        Included {
            voice_sessions: Some(vec![record("voiceSession", call.clone())]),
            voice_participants: Some(vec![record("voiceParticipant", participant(2))]),
            ..Included::default()
        },
        Some(sent),
    );
    let voice = store.channel_voice(cid(1));
    let held: Vec<(UserId, bool)> = voice
        .participants
        .iter()
        .map(|participant| (participant.user, participant.speaking))
        .collect();
    assert_eq!(held, vec![(uid(2), false), (uid(3), true)]);
}

#[test]
fn a_read_sent_before_a_call_ended_does_not_bring_it_back() {
    let (mut store, clock) = store();
    let call = json!({"id": voice_session_id(1), "session": voice_session_id(1)});
    let mut participant = call.clone();
    merge(&mut participant, json!({"user": user_id(2)}));
    store.apply_event(voice_created("voiceSession", call.clone()));
    let sent = 1_000;
    clock.set(2_000);
    store.apply_event(parse(json!({
        "serverEvent": "voiceSession", "type": "delete", "id": voice_session_id(1),
    })));
    store.ingest(
        Included {
            voice_sessions: Some(vec![record("voiceSession", call)]),
            voice_participants: Some(vec![record("voiceParticipant", participant)]),
            ..Included::default()
        },
        Some(sent),
    );
    let voice = store.channel_voice(cid(1));
    assert!(voice.session.is_none());
    assert!(voice.participants.is_empty());
}

#[test]
fn a_message_created_holds_the_files_it_carries() {
    let (mut store, _) = store();
    let file = |n: usize| -> Attachment {
        record(
            "attachment",
            json!({"id": attachment_id(n), "fileName": format!("f{n}.txt")}),
        )
    };
    let mut event = record_json(
        "message",
        json!({"id": message_id(1), "channelId": channel_id(1),
               "attachments": [attachment_id(2), attachment_id(1)]}),
    );
    merge(
        &mut event,
        json!({"serverEvent": "message", "type": "create",
               "included": {"attachments": [file(2), file(1)], "users": [],
                            "userCommunities": []}}),
    );
    store.apply_event(parse(event));
    for n in [1, 2] {
        let id: AttachmentId = parse(json!(attachment_id(n)));
        assert_eq!(
            store.attachment(id).map(|held| held.file_name.clone()),
            Some(format!("f{n}.txt")),
            "held without a read of its own"
        );
    }
}

#[test]
fn a_read_elsewhere_brings_the_tags_it_left() {
    let (mut store, _) = store();
    let state = |last_read: usize, mentions: u32| -> ReadState {
        parse(
            json!({"channel": channel_id(1), "lastRead": message_id(last_read),
                     "lastMessage": message_id(9), "mentions": mentions}),
        )
    };
    store.put_read_state(state(1, 3));
    let read = |last_read: usize, mentions: Option<u32>| -> ServerEvent {
        parse(
            json!({"serverEvent": "channelRead", "channel": channel_id(1),
                     "lastRead": message_id(last_read), "mentions": mentions}),
        )
    };
    store.apply_event(read(4, Some(2)));
    let held = store.read_state(cid(1)).unwrap();
    assert_eq!((held.last_read, held.mentions), (mid(4), 2));
    // A read at the position held, from before what it was held from, counted tags since
    // joined by others, as the stream's replay of a read from before a bootstrap does.
    store.apply_event(read(4, Some(0)));
    assert_eq!(store.mentions(cid(1)), 2);
    // This device read to there itself first: the server's read counts what is past it.
    store.set_last_read(cid(1), mid(5));
    assert_eq!(store.mentions(cid(1)), 2, "awaiting the count");
    store.apply_event(read(5, Some(1)));
    assert_eq!(store.mentions(cid(1)), 1);
    // Taken once: a repeat of it, as a replay brings, is from before what came after.
    store.apply_event(read(5, Some(0)));
    assert_eq!(store.mentions(cid(1)), 1);
    // A read behind the position counts tags this device has read past.
    store.apply_event(read(2, Some(3)));
    let held = store.read_state(cid(1)).unwrap();
    assert_eq!((held.last_read, held.mentions), (mid(5), 1));
    // A deployment that predates the count moves the position alone.
    store.apply_event(read(6, None));
    let held = store.read_state(cid(1)).unwrap();
    assert_eq!((held.last_read, held.mentions), (mid(6), 1));
}

#[test]
fn a_message_created_brings_its_author_where_the_store_holds_none() {
    let (mut store, clock) = store();
    let community: CommunityId = parse(json!(COMMUNITY));
    let author = |n: usize, display_name: &str| {
        record_json(
            "user",
            json!({"id": user_id(n), "name": format!("user{n}"), "displayName": display_name,
                   "onlineStatus": "offline"}),
        )
    };
    let membership = |n: usize, nickname: &str| {
        json!({"community": COMMUNITY, "user": user_id(n), "sortIndex": null, "roles": [],
               "nickname": nickname})
    };
    let posted = |m: usize, n: usize, display_name: &str, nickname: &str| -> ServerEvent {
        let mut event = record_json(
            "message",
            json!({"id": message_id(m), "channelId": channel_id(1), "author": user_id(n)}),
        );
        merge(
            &mut event,
            json!({"serverEvent": "message", "type": "create",
                   "included": {"attachments": [], "users": [author(n, display_name)],
                                "userCommunities": [membership(n, nickname)]}}),
        );
        parse(event)
    };
    let shown = |store: &RecordStore, n: usize| {
        let user = store.user(uid(n)).expect("held without a read of its own");
        (
            user.display_name.clone(),
            store.nickname(community, uid(n)).map(str::to_owned),
        )
    };

    store.apply_event(posted(1, 2, "Two", "two"));
    assert_eq!(shown(&store, 2), (Some("Two".into()), Some("two".into())));

    // Renamed just before posting, the post having read them before the rename committed: the
    // rename the stream told of is applied over what the message carries.
    clock.set(10);
    store.apply_event(parse(
        json!({"serverEvent": "user", "type": "update", "id": user_id(3),
                                   "displayName": "Three, renamed"}),
    ));
    store.apply_event(posted(2, 3, "Three", "three"));
    assert_eq!(
        shown(&store, 3),
        (Some("Three, renamed".into()), Some("three".into()))
    );

    // Held already, the stream keeps them current: a message carries nothing newer.
    store.apply_event(posted(3, 2, "Two, as the post read it", "two, as read"));
    assert_eq!(shown(&store, 2), (Some("Two".into()), Some("two".into())));

    // A membership the stream told of, for someone not held, is the stream's.
    store.apply_event(parse(
        json!({"serverEvent": "userCommunity", "type": "update",
                                   "community": COMMUNITY, "user": user_id(4),
                                   "nickname": "four, renamed"}),
    ));
    store.apply_event(posted(4, 4, "Four", "four"));
    assert_eq!(
        shown(&store, 4),
        (Some("Four".into()), Some("four, renamed".into()))
    );
}
