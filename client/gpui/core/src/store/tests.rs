//! The store's bounds, which take thousands of records to reach, and the answers the shared
//! vectors in `spec/store/` leave out: the vectors hold every other behaviour a few records show,
//! and these what only a long session does.

use super::*;
use aspen_client_api::{Included, ReadState};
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
    parse(json!({
        "id": user_id(n), "onlineStatus": "online", "bot": false, "system": false,
        "botOwner": null, "botPublic": false, "homeDomain": null, "homeId": null,
        "nameHue": null, "plugin": null, "publicEmail": null, "icon": null,
        "displayName": null, "pronouns": null, "bio": null, "status": null,
        "name": format!("user{n}"),
    }))
}

fn channel(n: usize, fields: Value) -> Channel {
    let mut record = json!({
        "id": channel_id(n), "parentChannel": null, "starterMessage": null, "replyCount": 0,
        "lastReplyAt": null, "recipients": [], "parentCategory": null, "name": format!("c{n}"),
        "sortIndex": 0, "manaRecharge": null, "manaMax": null, "community": COMMUNITY,
        "ty": "text", "pluginType": null,
    });
    merge(&mut record, fields);
    parse(record)
}

fn message(n: usize, channel: usize, fields: Value) -> Message {
    let mut record = json!({
        "id": message_id(n), "channelId": channel_id(channel), "author": user_id(2),
        "timestamp": "2026-01-01T00:00:00Z", "editedAt": null, "linkPreviews": [],
        "kind": "standard", "notifies": true, "poll": null, "thread": null, "echoOf": null,
        "echo": null, "mentions": {"users": [], "roles": [], "everyone": false},
        "callSeconds": null, "commandBot": null, "linkedMessages": [], "warning": null,
        "growth": null, "alteredBy": [], "card": null, "content": "hi", "attachments": [],
        "replyTo": null,
    });
    merge(&mut record, fields);
    parse(record)
}

fn merge(record: &mut Value, fields: Value) {
    if let (Value::Object(record), Value::Object(fields)) = (record, fields) {
        record.extend(fields);
    }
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
    ServerEvent::Message(MessageEvent::Create(message))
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
    store.prepend_window(cid(1), page(800), true, None);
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
    let channels = ["b", "á", "B", "a", "a"]
        .iter()
        .enumerate()
        .map(|(n, name)| channel(10 - n, json!({ "name": name })))
        .collect();
    store.bootstrap(
        user(1),
        communities,
        Included {
            channels: Some(channels),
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
fn threads_past_their_cap_go_but_none_followed() {
    let (mut store, _) = store();
    store.replace_follows(&[cid(1000)]);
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
    assert!(
        store.channel(cid(1001)).is_none(),
        "the oldest of the rest goes"
    );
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
            store.apply_event(created(message(n, 1, json!({"author": user_id(100 + n)}))));
            if n % 10 == 0 {
                store.apply_event(ServerEvent::Message(MessageEvent::Delete { id: mid(n) }));
            }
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
