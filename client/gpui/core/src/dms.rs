//! What a DM or group DM is called and who is in it besides the caller (`dmName.ts`), and every
//! deployment's DMs in one list (`mergeDms.ts`).

use crate::i18n::tr;
use crate::identity::shown_name;
use crate::store::RecordStore;
use aspen_wire::UserId;
use aspen_wire::message_enum::{Channel, User};

/// Everyone in a DM or group DM besides the caller, in the order they joined.
pub fn other_recipients(channel: &Channel, me: Option<UserId>) -> Vec<UserId> {
    channel
        .recipients
        .iter()
        .copied()
        .filter(|user| Some(*user) != me)
        .collect()
}

/// What to call a DM: the other people's names, in the order they joined. `users` are those
/// people's records where the store has them; `unknown` stands in for one it lacks, and
/// `fallback` names a DM whose people are all gone.
pub fn dm_title(users: &[Option<&User>], unknown: &str, fallback: &str) -> String {
    if users.is_empty() {
        return fallback.to_owned();
    }
    users
        .iter()
        .map(|user| user.map_or(unknown, shown_name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// [`dm_title`] of `channel` as the store holds its people (`useDmTitle`).
pub fn dm_title_of(store: &RecordStore, channel: &Channel) -> String {
    let others = other_recipients(channel, store.my_user_id());
    let users: Vec<Option<&User>> = others.iter().map(|user| store.user(*user)).collect();
    dm_title(&users, &tr::unknown_user(), &tr::dms::label())
}

/// Every deployment's DMs in one list, the most recently active first (`mergeDms`, held alike by
/// `spec/dm_merge_vectors.json`). Each source is a deployment's DMs in its own order, each with
/// the id of its newest message: a UUIDv7, ordered by time, so ids from different deployments
/// compare. DMs with no messages yet follow, in each deployment's own order, the earlier sources
/// first.
pub fn merge_dms<T>(sources: impl IntoIterator<Item = Vec<(T, Option<uuid::Uuid>)>>) -> Vec<T> {
    let mut all: Vec<(T, Option<uuid::Uuid>)> = sources.into_iter().flatten().collect();
    // Stable, so DMs alike in activity keep the order of their sources and their places there.
    all.sort_by(|(_, a), (_, b)| match (a, b) {
        (Some(a), Some(b)) => b.cmp(a),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    all.into_iter().map(|(dm, _)| dm).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(id: &str, name: &str, display_name: Option<&str>) -> User {
        crate::testing::record(
            "user",
            json!({ "id": id, "name": name, "displayName": display_name }),
        )
    }

    const ME: &str = "11111111-1111-7111-8111-000000000001";
    const B: &str = "11111111-1111-7111-8111-000000000002";
    const C: &str = "11111111-1111-7111-8111-000000000003";

    #[test]
    fn a_dm_is_named_after_everyone_but_the_caller_in_the_order_they_joined() {
        let channel: Channel = crate::testing::record(
            "channel",
            json!({
                "id": "aaaaaaaa-aaaa-7aaa-8aaa-000000000001",
                "ty": "groupDm",
                "recipients": [ME, B, C],
            }),
        );
        let me = Some(UserId(ME.parse().unwrap()));
        assert_eq!(
            other_recipients(&channel, me),
            vec![UserId(B.parse().unwrap()), UserId(C.parse().unwrap())]
        );
        let (bob, carol) = (user(B, "bob", Some("Bob")), user(C, "carol", None));
        assert_eq!(
            dm_title(&[Some(&bob), Some(&carol)], "Unknown", "Nobody"),
            "Bob, carol"
        );
    }

    #[test]
    fn people_not_yet_loaded_and_a_dm_with_nobody_left_are_stood_in_for() {
        let carol = user(C, "carol", Some("  "));
        assert_eq!(
            dm_title(&[None, Some(&carol)], "Unknown", "Nobody"),
            "Unknown, carol"
        );
        assert_eq!(dm_title(&[], "Unknown", "Nobody"), "Nobody");
    }

    #[derive(serde::Deserialize)]
    struct Vectors {
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        sources: Vec<Vec<Listed>>,
        merged: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Listed {
        id: String,
        activity: Option<uuid::Uuid>,
    }

    #[test]
    fn merges_as_the_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../spec/dm_merge_vectors.json")).unwrap();
        assert!(!vectors.cases.is_empty());
        for case in vectors.cases {
            let merged = merge_dms(
                case.sources
                    .into_iter()
                    .map(|source| source.into_iter().map(|dm| (dm.id, dm.activity)).collect()),
            );
            assert_eq!(merged, case.merged, "{}", case.name);
        }
    }
}
