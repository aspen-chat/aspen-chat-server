use super::*;
use crate::i18n::{resolve, show};
use crate::preferences::FolderColor;
use crate::testing::record;
use aspen_client_api::Included;
use serde::Deserialize;
use serde_json::{Value, json};
use std::rc::Rc;

const COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-000000000001";

fn channel_id(n: usize) -> String {
    format!("aaaaaaaa-aaaa-7aaa-8aaa-{n:012}")
}

fn category_id(n: usize) -> String {
    format!("cacacaca-caca-7aca-8aca-{n:012}")
}

fn message_id(n: usize) -> String {
    format!("01900000-0000-7000-8000-{n:012}")
}

fn channel(n: usize, fields: Value) -> Channel {
    let mut laid = json!({"id": channel_id(n), "name": format!("c{n}"), "community": COMMUNITY});
    laid.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    record("channel", laid)
}

fn category(n: usize) -> Category {
    record(
        "category",
        json!({"id": category_id(n), "name": format!("k{n}"), "sortIndex": n}),
    )
}

fn cid(n: usize) -> ChannelId {
    serde_json::from_value(json!(channel_id(n))).unwrap()
}

/// A store of one community whose channel 1 is unread with 3 tags, 2 unread and muted on its own
/// until a moment, 3 read and muted for good by its category's mute, and 4 read.
fn store() -> RecordStore {
    let mut store = RecordStore::new(Rc::new(|| 0));
    let read = |n: usize, last_read: usize, last_message: usize, mentions: i32| {
        json!({
            "channel": channel_id(n),
            "lastRead": message_id(last_read),
            "lastMessage": message_id(last_message),
            "mentions": mentions,
        })
    };
    let included: Included = serde_json::from_value(json!({
        "channels": [
            channel(1, json!({"parentCategory": category_id(1)})),
            channel(2, json!({"parentCategory": category_id(1)})),
            channel(3, json!({"parentCategory": category_id(2)})),
            channel(4, json!({})),
        ],
        "categories": [category(1), category(2)],
        "readStates": [read(1, 1, 5, 3), read(2, 1, 5, 0), read(3, 5, 5, 0), read(4, 5, 5, 0)],
        "channelMutes": [
            {"channel": channel_id(2), "muted": true, "until": "2026-12-14T23:05:00Z"},
        ],
        "categoryMutes": [{"category": category_id(2), "until": null}],
    }))
    .unwrap();
    store.bootstrap(
        record("user", json!({})),
        vec![record("community", json!({"id": COMMUNITY}))],
        included,
        None,
    );
    store
}

#[test]
fn every_channel_type_takes_its_mark() {
    assert_eq!(glyph_kind(ChannelType::Text), GlyphKind::Text);
    assert_eq!(glyph_kind(ChannelType::Voice), GlyphKind::Voice);
    assert_eq!(glyph_kind(ChannelType::Plugin), GlyphKind::Plugin);
    for other in [ChannelType::Thread, ChannelType::Dm, ChannelType::GroupDm] {
        assert_eq!(glyph_kind(other), GlyphKind::Other);
    }
}

#[test]
fn channels_group_under_their_categories_and_the_lost_list_at_the_top() {
    let channels = [
        channel(1, json!({"parentCategory": category_id(2)})),
        channel(2, json!({})),
        channel(3, json!({"parentCategory": category_id(9)})),
        channel(4, json!({"parentCategory": category_id(2)})),
    ];
    let categories = [category(1), category(2)];
    let grouped = group_channels(
        &channels.iter().collect::<Vec<_>>(),
        &categories.iter().collect::<Vec<_>>(),
    );
    let ids = |list: &[&Channel]| list.iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&grouped.top_level), [cid(2), cid(3)]);
    assert_eq!(grouped.categories.len(), 2);
    assert_eq!(grouped.categories[0].0.id, categories[0].id);
    assert!(grouped.categories[0].1.is_empty());
    assert_eq!(ids(&grouped.categories[1].1), [cid(1), cid(4)]);
}

#[test]
fn the_landing_channel_is_the_one_the_vectors_name() {
    #[derive(Deserialize)]
    struct Vectors {
        cases: Vec<Case>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        name: String,
        community: Option<Value>,
        channels: Vec<Value>,
        landing: Option<ChannelId>,
    }
    let vectors: Vectors = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../spec/landing_vectors.json"
    )))
    .unwrap();
    assert!(!vectors.cases.is_empty());
    for case in vectors.cases {
        let community: Option<Community> = case.community.map(|fields| record("community", fields));
        let channels: Vec<Channel> = case
            .channels
            .into_iter()
            .map(|fields| record("channel", fields))
            .collect();
        let landing = landing_channel(community.as_ref(), &channels.iter().collect::<Vec<_>>());
        assert_eq!(landing.map(|c| c.id), case.landing, "{}", case.name);
    }
}

#[test]
fn a_folded_category_shows_the_current_channel_and_those_kept_in_view() {
    let channels = [
        channel(1, json!({})),
        channel(2, json!({})),
        channel(3, json!({})),
    ];
    let list: Vec<&Channel> = channels.iter().collect();
    let kept = |id: ChannelId| id == cid(3);
    let ids = |list: Vec<&Channel>| list.iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(
        ids(visible_channels(&list, false, None, kept)),
        [cid(1), cid(2), cid(3)]
    );
    assert_eq!(
        ids(visible_channels(&list, true, Some(cid(1)), kept)),
        [cid(1), cid(3)]
    );
    assert_eq!(
        ids(visible_channels(&list, true, None, |_| false)),
        Vec::new()
    );
}

#[test]
fn a_row_is_marked_unless_muted_or_open_and_named_with_its_state_and_tags() {
    show(resolve("en", &[]));
    let store = store();
    let row = |n: usize, current: bool| {
        channel_row(&store, store.channel(cid(n)).unwrap(), current, false)
    };

    let unread = row(1, false);
    assert!(unread.marked && !unread.dimmed);
    assert_eq!(unread.tags, 3);
    assert_eq!(unread.accessible_name, "c1, unread, 3 mentions");
    let open = row(1, true);
    assert!(!open.marked && !open.dimmed);
    assert_eq!(open.accessible_name, "c1, unread, 3 mentions");

    let muted = row(2, false);
    assert!(!muted.marked && muted.dimmed);
    assert_eq!(muted.mute.unwrap().category, None);
    assert_eq!(muted.accessible_name, "c2, muted");
    assert!(!row(2, true).dimmed);

    let by_category = row(3, false);
    assert!(!by_category.marked && by_category.dimmed);
    assert!(by_category.mute.unwrap().category.is_some());

    let read = row(4, false);
    assert_eq!(
        read,
        ChannelRow {
            marked: false,
            dimmed: false,
            mute: None,
            tags: 0,
            accessible_name: "c4".into(),
        }
    );
}

#[test]
fn do_not_disturb_hides_a_rows_unread_and_tags_and_keeps_its_mute() {
    show(resolve("en", &[]));
    let store = store();
    let hidden = |n: usize| channel_row(&store, store.channel(cid(n)).unwrap(), false, true);

    let unread = hidden(1);
    assert!(store.unread(cid(1)) && store.mentions(cid(1)) == 3);
    assert_eq!(
        unread,
        ChannelRow {
            marked: false,
            dimmed: false,
            mute: None,
            tags: 0,
            accessible_name: "c1".into(),
        }
    );

    let muted = hidden(2);
    assert!(muted.dimmed && muted.mute.is_some());
    assert_eq!(muted.accessible_name, "c2, muted");
}

#[test]
fn a_mute_says_when_it_ends_and_whether_it_is_its_categorys() {
    show(resolve("en", &[]));
    let store = store();
    // Five hours behind UTC, where 23:05 is 6:05 in the evening.
    let local = |at_ms| LocalTime {
        at_ms,
        offset_seconds: -5 * 3600,
    };
    assert_eq!(
        mute_text(&store.mute(cid(2)).unwrap(), local),
        "Muted until Dec 14, 6:05\u{202f}PM"
    );
    assert_eq!(
        mute_text(&store.mute(cid(3)).unwrap(), local),
        "Muted until you unmute it, with its category"
    );
}

#[test]
fn a_badge_writes_its_count_to_99_and_then_99_plus() {
    assert_eq!(badge_text(1), "1");
    assert_eq!(badge_text(99), "99");
    assert_eq!(badge_text(100), "99+");
    assert_eq!(badge_text(12_345), "99+");
}

#[test]
fn do_not_disturb_hides_every_mark_on_the_rail() {
    show(resolve("en", &[]));
    let store = store();
    let community = UnreadPlace::Community(serde_json::from_value(json!(COMMUNITY)).unwrap());
    let shown = RailMarks::read(&store, false).of(&store, community);
    assert!(shown.unread);
    assert_eq!(shown.tags, 3);
    assert_eq!(
        place_label("Community", shown),
        "Community, unread, 3 mentions"
    );
    assert_eq!(
        RailMarks::read(&store, true).of(&store, community),
        PlaceMarks::default()
    );
    assert_eq!(place_label("Community", PlaceMarks::default()), "Community");
}

#[test]
fn a_closed_folder_speaks_for_its_communities_and_an_open_one_for_none() {
    show(resolve("en", &[]));
    let members = [
        PlaceMarks {
            unread: false,
            tags: 2,
        },
        PlaceMarks {
            unread: true,
            tags: 0,
        },
        PlaceMarks::default(),
    ];
    let closed = folder_marks(false, &members);
    assert_eq!(
        closed,
        PlaceMarks {
            unread: true,
            tags: 2
        }
    );
    assert_eq!(folder_marks(true, &members), PlaceMarks::default());

    let mut folder = RailFolder {
        id: "f".into(),
        name: " \u{feff} ".into(),
        color: FolderColor::Sky,
        open: false,
        members: Vec::new(),
    };
    assert_eq!(
        folder_label(&folder, 3, closed),
        "Folder folder, 3 communities, unread, 2 mentions"
    );
    folder.name = "Games".into();
    folder.open = true;
    assert_eq!(
        folder_label(&folder, 1, PlaceMarks::default()),
        "Games folder, open, 1 community"
    );
}

#[test]
fn a_channel_steps_past_its_neighbour_and_across_the_ends_of_its_group() {
    let kid = |n: usize| -> CategoryId { serde_json::from_value(json!(category_id(n))).unwrap() };
    let groups = vec![
        (None, vec![cid(1), cid(2)]),
        (Some(kid(1)), vec![]),
        (Some(kid(2)), vec![cid(3), cid(4)]),
    ];
    let arranged = |ordered: Vec<ChannelId>, parent_category: Option<CategoryId>| {
        Some(Arranged {
            ordered,
            parent_category,
        })
    };
    assert_eq!(
        step_channel(&groups, cid(2), Step::Up),
        arranged(vec![cid(2), cid(1)], None)
    );
    assert_eq!(
        step_channel(&groups, cid(3), Step::Down),
        arranged(vec![cid(4), cid(3)], Some(kid(2)))
    );
    // From an end into the group beside it, an empty one among them.
    assert_eq!(
        step_channel(&groups, cid(2), Step::Down),
        arranged(vec![cid(2)], Some(kid(1)))
    );
    assert_eq!(
        step_channel(&groups, cid(3), Step::Up),
        arranged(vec![cid(3)], Some(kid(1)))
    );
    assert_eq!(step_channel(&groups, cid(1), Step::Up), None);
    assert_eq!(step_channel(&groups, cid(4), Step::Down), None);
    assert_eq!(step_channel(&groups, cid(9), Step::Down), None);
}

#[test]
fn a_position_is_kept_where_there_is_a_read_state_or_a_thread() {
    let mut store = store();
    let included: Included = serde_json::from_value(json!({
        "channels": [
            channel(5, json!({})),
            channel(6, json!({"ty": "thread", "parentChannel": channel_id(4)})),
        ],
    }))
    .unwrap();
    store.ingest(included, None);
    assert!(store.keeps_read_position(cid(1)));
    assert!(
        store.keeps_read_position(cid(6)),
        "a thread's is kept apart"
    );
    assert!(!store.keeps_read_position(cid(5)));
    assert!(store.read_to_its_end(cid(4)));
    assert!(!store.read_to_its_end(cid(1)), "it is unread");
    assert!(!store.read_to_its_end(cid(5)), "it keeps no position");
    assert!(!store.read_to_its_end(cid(6)));
}
