//! What a DM or group DM is called and who is in it besides the caller (`dmName.ts`).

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
}
