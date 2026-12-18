//! Who a user is across deployments, and what they are called: the one module that reads a
//! user's username (`User::name`), which `clippy.toml` refuses elsewhere, so a person is named
//! by the display-name rule everywhere else.
#![expect(
    clippy::disallowed_fields,
    reason = "the module that holds the display-name rule and the username's other uses"
)]

use crate::store::RecordStore;
use crate::sync::Sync;
use aspen_wire::UserId;
use std::collections::HashSet;

/// Who a user is across deployments: their home's domain and their id there. A record of one of
/// `domain`'s own users is `domain/id`. A record of another deployment's user names its home
/// (`home_domain`, `home_id`), which is believed only when `domain` is `home`, the viewer's own
/// home, which checked the assertion it was made from: any other deployment could name anyone
/// there, and a block of its record would then hide that person everywhere. Its users from
/// elsewhere are `domain/id` like its own.
pub fn identity_of(
    id: UserId,
    home_domain: Option<&str>,
    home_id: Option<uuid::Uuid>,
    domain: &str,
    home: Option<&str>,
) -> String {
    if let (Some(home_domain), Some(home_id)) = (home_domain, home_id)
        && home == Some(domain)
    {
        return format!("{home_domain}/{home_id}");
    }
    format!("{domain}/{}", id.0)
}

/// One person the viewer blocked on a deployment, as that deployment's record names them:
/// `home_domain` and `home_id` are `None` where it names no other home, or is not held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocked<'a> {
    pub id: UserId,
    pub home_domain: Option<&'a str>,
    pub home_id: Option<uuid::Uuid>,
}

impl<'a> Blocked<'a> {
    /// Each person `store` holds as blocked. One whose record it lacks is named as the
    /// deployment's own user, which is never someone else: their id there is theirs alone, so
    /// at worst the block reaches no other deployment until the record arrives.
    pub fn in_store(store: &'a RecordStore) -> impl Iterator<Item = Blocked<'a>> + 'a {
        store.blocked_users().into_iter().map(|id| {
            let user = store.user(id);
            Blocked {
                id,
                home_domain: user.and_then(|user| user.home_domain.as_deref()),
                home_id: user.and_then(|user| user.home_id),
            }
        })
    }
}

/// Everyone the viewer blocked on any of `sources`, by [`identity_of`]: each source a
/// deployment's domain (the home's name among deployments, empty where it takes no part in
/// federation) and who is blocked there; `home` is the viewer's home's domain. The TypeScript
/// client's `blockedIdentities`, held alike by `spec/blocked_identity_vectors.json`.
pub fn blocked_identities<'a>(
    sources: impl IntoIterator<Item = (&'a str, Vec<Blocked<'a>>)>,
    home: Option<&str>,
) -> HashSet<String> {
    sources
        .into_iter()
        .flat_map(|(domain, blocked)| {
            blocked.into_iter().map(move |person| {
                identity_of(person.id, person.home_domain, person.home_id, domain, home)
            })
        })
        .collect()
}

/// Tells each deployment's sync in `sources` (its domain, as [`blocked_identities`] takes it,
/// and its sync) who the viewer blocked on every one of them, so someone blocked on one is
/// silenced and hidden in calls on all (`RecordStore::silenced`); the TypeScript client's
/// `ShareBlocksAcrossDeployments`. A store already told the same changes nothing.
pub fn share_blocks(sources: &[(String, Sync)], home: Option<&str>) {
    let identities = {
        let stores: Vec<_> = sources
            .iter()
            .map(|(domain, sync)| (domain.as_str(), sync.store()))
            .collect();
        blocked_identities(
            stores
                .iter()
                .map(|(domain, store)| (*domain, Blocked::in_store(store).collect())),
            home,
        )
    };
    for (domain, sync) in sources {
        sync.set_blocked_identities(domain, home, identities.clone());
    }
}

/// What a person is called where no nickname of theirs applies: the display name they chose,
/// unless it is blank, and their username otherwise. The TypeScript client's `displayNameOf`.
pub fn shown_name(user: &aspen_wire::message_enum::User) -> &str {
    name_shown(user.display_name.as_deref(), &user.name)
}

/// [`shown_name`] of a person known by their `display_name` and username `name` alone, as a
/// report's snapshot of their profile keeps them.
pub fn name_shown<'a>(display_name: Option<&'a str>, name: &'a str) -> &'a str {
    match display_name.map(str::trim) {
        Some(display) if !display.is_empty() => display,
        _ => name,
    }
}

/// A user's username itself, where that and not what they are called is meant: what a person
/// types to find or tag them, and what a page told of them reads as their `name`.
pub fn username(user: &aspen_wire::message_enum::User) -> &str {
    &user.name
}

/// A user's handle (`handleOf`): `@name` for this deployment's own users, and `@name@domain`
/// for a user of another deployment, whose name is their home's.
pub fn handle_of(user: &aspen_wire::message_enum::User) -> String {
    match &user.home_domain {
        None => format!("@{}", user.name),
        Some(domain) => format!("@{}@{domain}", user.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::record;
    use serde_json::json;
    use std::rc::Rc;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        name: String,
        home: Option<String>,
        sources: Vec<Source>,
        identities: HashSet<String>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Source {
        domain: String,
        blocked: Vec<Person>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Person {
        id: UserId,
        home_domain: Option<String>,
        home_id: Option<uuid::Uuid>,
    }

    #[test]
    fn gathers_blocks_as_the_vectors_say() {
        let vectors: Vectors = serde_json::from_str(include_str!(
            "../../../../spec/blocked_identity_vectors.json"
        ))
        .unwrap();
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            let gathered = blocked_identities(
                case.sources.iter().map(|source| {
                    let blocked = source
                        .blocked
                        .iter()
                        .map(|person| Blocked {
                            id: person.id,
                            home_domain: person.home_domain.as_deref(),
                            home_id: person.home_id,
                        })
                        .collect();
                    (source.domain.as_str(), blocked)
                }),
                case.home.as_deref(),
            );
            assert_eq!(gathered, case.identities, "{}", case.name);
        }
    }

    #[test]
    fn a_blocked_person_whose_record_is_not_held_is_the_deployments_own() {
        let mut store = RecordStore::new(Rc::new(|| 0));
        let held: aspen_wire::message_enum::User = record(
            "user",
            json!({
                "id": "11111111-1111-7111-8111-000000000001",
                "name": "far",
                "homeDomain": "far.example",
                "homeId": "22222222-2222-7222-8222-000000000001",
            }),
        );
        let unheld = UserId("11111111-1111-7111-8111-000000000002".parse().unwrap());
        store.ingest(
            aspen_client_api::Included {
                users: Some(vec![held.clone()]),
                ..Default::default()
            },
            None,
        );
        store.replace_blocks(&[held.id, unheld]);
        let gathered = blocked_identities(
            [("home.example", Blocked::in_store(&store).collect())],
            Some("home.example"),
        );
        assert_eq!(
            gathered,
            HashSet::from([
                "far.example/22222222-2222-7222-8222-000000000001".to_owned(),
                format!("home.example/{}", unheld.0),
            ])
        );
    }

    #[test]
    fn a_blank_display_name_shows_the_username() {
        let named = |display: Option<&str>| -> String {
            shown_name(&record(
                "user",
                json!({ "name": "ana", "displayName": display }),
            ))
            .to_owned()
        };
        assert_eq!(named(Some("  Ana B  ")), "Ana B");
        assert_eq!(named(Some("   ")), "ana");
        assert_eq!(named(None), "ana");
        assert_eq!(name_shown(Some("\t"), "ana"), "ana");
        assert_eq!(name_shown(Some(" Ana "), "ana"), "Ana");
    }
}
