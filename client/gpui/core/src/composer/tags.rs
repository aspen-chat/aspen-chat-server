//! Tagging in the message box (`useTagging`): the people, roles, and `@everyone` an `@` word
//! (`aspen_client_markup::mentions::query_at`) may tag, each only with the permission to tag it
//! where the box is.

use super::picks::{PickKind, PickTarget};
use crate::identity::{handle_of, shown_name, username};
use aspen_wire::UserId;
use aspen_wire::message_enum::{Role, User};
use aspen_wire::permissions::Permissions;

/// The most suggestions offered at once.
pub const MAX_SUGGESTIONS: usize = 8;
/// One completion of an `@` word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagSuggestion {
    /// What the message box shows once it is picked.
    pub text: String,
    /// What the text stands for; `None` for what is sent as it is written (`@everyone`).
    pub target: Option<PickTarget>,
    pub kind: SuggestionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionKind {
    /// A person: what they are called where the box is, and their handle.
    Person {
        user: UserId,
        called: String,
        handle: String,
    },
    Role {
        name: String,
    },
    Everyone,
}

/// Where the box is, as far as tagging goes.
pub struct TagPlace<'a> {
    /// People who may be tagged: a DM's recipients, or a community's members found and sampled,
    /// those found first.
    pub people: Vec<&'a User>,
    /// The community's roles; none in a DM.
    pub roles: Vec<&'a Role>,
    /// A person's nickname in the community.
    pub nickname: &'a dyn Fn(UserId) -> Option<&'a str>,
    pub me: Option<UserId>,
    /// The caller's permissions where the box is.
    pub permissions: Permissions,
}

/// What `query` (the word after `@`) may complete to where `place` says, at most
/// [`MAX_SUGGESTIONS`]: people whose username, display name, or nickname holds it, ignoring
/// case, other than the caller; roles whose name holds it; and `@everyone` when it begins with
/// it, each with the permission to tag it.
pub fn tag_suggestions(query: &str, place: &TagPlace) -> Vec<TagSuggestion> {
    let query = query.to_lowercase();
    let mut suggestions = Vec::new();
    if place.permissions.contains(Permissions::MENTION_MEMBERS) {
        let mut seen = std::collections::HashSet::new();
        for user in &place.people {
            if Some(user.id) == place.me || !seen.insert(user.id) {
                continue;
            }
            let nickname = (place.nickname)(user.id);
            let matches = username(user).to_lowercase().contains(&query)
                || shown_name(user).to_lowercase().contains(&query)
                || nickname.is_some_and(|nickname| nickname.to_lowercase().contains(&query));
            if matches {
                suggestions.push(TagSuggestion {
                    text: format!("@{}", username(user)),
                    target: Some(PickTarget {
                        kind: PickKind::User,
                        id: user.id.0.to_string(),
                    }),
                    kind: SuggestionKind::Person {
                        user: user.id,
                        called: nickname.unwrap_or_else(|| shown_name(user)).to_owned(),
                        handle: handle_of(user),
                    },
                });
            }
        }
    }
    if place.permissions.contains(Permissions::MENTION_ROLES) {
        for role in &place.roles {
            if !role.everyone && role.name.to_lowercase().contains(&query) {
                suggestions.push(TagSuggestion {
                    text: format!("@{}", role.name),
                    target: Some(PickTarget {
                        kind: PickKind::Role,
                        id: role.id.0.to_string(),
                    }),
                    kind: SuggestionKind::Role {
                        name: role.name.clone(),
                    },
                });
            }
        }
    }
    if place.permissions.contains(Permissions::MENTION_EVERYONE) && "everyone".starts_with(&query) {
        suggestions.push(TagSuggestion {
            text: "@everyone".to_owned(),
            target: None,
            kind: SuggestionKind::Everyone,
        });
    }
    suggestions.truncate(MAX_SUGGESTIONS);
    suggestions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::record;
    use serde_json::json;

    #[test]
    fn suggests_only_what_the_caller_may_tag() {
        let me: User = record(
            "user",
            json!({ "id": "01a0e95a-8b0f-75df-a00b-29a4f0b878d0", "name": "me" }),
        );
        let ana: User = record(
            "user",
            json!({ "id": "01a0e95a-8b0f-75df-a00b-29a4f0b878d1", "name": "ana", "displayName": "Ana B" }),
        );
        let bo: User = record(
            "user",
            json!({ "id": "01a0e95a-8b0f-75df-a00b-29a4f0b878d2", "name": "bo", "homeDomain": "far.example" }),
        );
        let team: Role = record(
            "role",
            json!({ "id": "01a0e95a-8b0f-75df-a00b-29a4f0b878d3", "name": "Analysts", "everyone": false }),
        );
        let everyone: Role = record(
            "role",
            json!({ "id": "01a0e95a-8b0f-75df-a00b-29a4f0b878d4", "name": "everyone", "everyone": true }),
        );
        let nickname = |user: UserId| (user == bo.id).then_some("Bananas");
        let place = |permissions| TagPlace {
            people: vec![&me, &ana, &bo, &ana],
            roles: vec![&team, &everyone],
            nickname: &nickname,
            me: Some(me.id),
            permissions,
        };
        let all = Permissions::MENTION_MEMBERS
            | Permissions::MENTION_ROLES
            | Permissions::MENTION_EVERYONE;
        let texts = |found: Vec<TagSuggestion>| -> Vec<String> {
            found.into_iter().map(|found| found.text).collect()
        };
        assert_eq!(
            texts(tag_suggestions("AN", &place(all))),
            ["@ana", "@bo", "@Analysts"]
        );
        assert_eq!(texts(tag_suggestions("e", &place(all))), ["@everyone"]);
        assert_eq!(
            texts(tag_suggestions("", &place(Permissions::MENTION_ROLES))),
            ["@Analysts"]
        );
        assert!(tag_suggestions("an", &place(Permissions::empty())).is_empty());
        let bo_found = tag_suggestions("bananas", &place(all));
        assert_eq!(
            bo_found[0].kind,
            SuggestionKind::Person {
                user: bo.id,
                called: "Bananas".into(),
                handle: "@bo@far.example".into()
            }
        );
    }
}
