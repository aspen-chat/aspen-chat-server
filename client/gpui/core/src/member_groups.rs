//! Who the member list shows under which heading (`memberGroups` in the TypeScript client's
//! `memberGroups.ts`, which `spec/member_group_vectors.json` holds the two to): online members
//! first, those holding a role shown apart under the highest such role, highest first, then the
//! other online members, then everyone offline whatever their roles, each group in the order of
//! their names. The server samples the members, connected ones and holders of roles shown apart
//! first, so in a large community this is the active part of the roster rather than all of it.

use crate::name_colors::shown_apart_role;
use crate::presence::shows_connected;
use aspen_wire::message_enum::{Role, User};
use aspen_wire::{RoleId, UserId};
use std::cmp::Ordering;

/// What a group of the member list is headed with.
#[derive(Clone, Copy, Debug)]
pub enum Heading<'a> {
    /// Online holders of `role`, shown apart, whose highest such role it is.
    Role(&'a Role),
    Online,
    Offline,
}

/// One group of the member list: never empty.
#[derive(Debug)]
pub struct Group<'a> {
    pub heading: Heading<'a>,
    pub members: Vec<&'a User>,
}

/// The member list's groups of `members`, in the order they are shown. `roles` are the
/// community's, lowest first; `held` the roles a member holds besides everyone's; `name` the
/// name a member is shown by there (their nickname, else their display name), and `compare` how
/// two names sort, in the reader's language (`i18n::collate`). Members whose names sort alike
/// keep the order they were given in.
pub fn member_groups<'a>(
    members: &[&'a User],
    roles: &[&'a Role],
    held: impl Fn(UserId) -> &'a [RoleId],
    name: impl Fn(&User) -> String,
    compare: impl Fn(&str, &str) -> Ordering,
) -> Vec<Group<'a>> {
    let mut apart: Vec<(&'a Role, Vec<(String, &'a User)>)> = Vec::new();
    let mut online = Vec::new();
    let mut offline = Vec::new();
    for &user in members {
        let named = (name(user), user);
        if !shows_connected(user.online_status) {
            offline.push(named);
            continue;
        }
        match shown_apart_role(roles, held(user.id)) {
            None => online.push(named),
            Some(role) => match apart.iter_mut().find(|(of, _)| of.id == role.id) {
                Some((_, holders)) => holders.push(named),
                None => apart.push((role, vec![named])),
            },
        }
    }
    apart.sort_by_key(|(role, _)| std::cmp::Reverse(role.position));
    let sorted = |mut named: Vec<(String, &'a User)>| -> Vec<&'a User> {
        named.sort_by(|(a, _), (b, _)| compare(a, b));
        named.into_iter().map(|(_, user)| user).collect()
    };
    apart
        .into_iter()
        .map(|(role, holders)| (Heading::Role(role), holders))
        .chain([(Heading::Online, online), (Heading::Offline, offline)])
        .filter(|(_, named)| !named.is_empty())
        .map(|(heading, named)| Group {
            heading,
            members: sorted(named),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::HashMap;

    /// The UUID standing for the vectors' id `written`, the same each time it is asked.
    fn uuid_of(ids: &mut HashMap<String, String>, written: &str) -> String {
        let next = ids.len() + 1;
        ids.entry(written.to_owned())
            .or_insert_with(|| format!("11111111-1111-7111-8111-{next:012}"))
            .clone()
    }

    #[test]
    fn groups_members_as_the_vectors_say() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../../spec/member_group_vectors.json"))
                .unwrap();
        let english = crate::i18n::resolve("en", &[]);
        crate::i18n::show(english);
        for case in vectors["cases"].as_array().unwrap() {
            let title = case["name"].as_str().unwrap();
            let mut ids = HashMap::new();
            let roles: Vec<Role> = case["roles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|role| {
                    crate::testing::record(
                        "role",
                        json!({
                            "id": uuid_of(&mut ids, role["id"].as_str().unwrap()),
                            "name": role["name"],
                            "position": role["position"],
                            "hoist": role["hoist"],
                        }),
                    )
                })
                .collect();
            let mut roles: Vec<&Role> = roles.iter().collect();
            roles.sort_by_key(|role| role.position);
            let mut held: HashMap<UserId, Vec<RoleId>> = HashMap::new();
            let mut names: HashMap<UserId, String> = HashMap::new();
            let users: Vec<User> = case["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|member| {
                    let user: User = crate::testing::record(
                        "user",
                        json!({
                            "id": uuid_of(&mut ids, member["id"].as_str().unwrap()),
                            "onlineStatus": member["status"],
                        }),
                    );
                    let roles = member["roles"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|role| {
                            RoleId(uuid_of(&mut ids, role.as_str().unwrap()).parse().unwrap())
                        })
                        .collect();
                    held.insert(user.id, roles);
                    names.insert(user.id, member["name"].as_str().unwrap().to_owned());
                    user
                })
                .collect();
            let members: Vec<&User> = users.iter().collect();
            let written: HashMap<String, String> =
                ids.iter().map(|(k, v)| (v.clone(), k.clone())).collect();
            let back = |id: String| written[&id].clone();
            let groups = member_groups(
                &members,
                &roles,
                |user| held.get(&user).map_or(&[][..], Vec::as_slice),
                |user| names[&user.id].clone(),
                crate::i18n::collate,
            );
            let got: Vec<Value> = groups
                .iter()
                .map(|group| {
                    let heading = match group.heading {
                        Heading::Role(role) => format!("role:{}", back(role.id.0.to_string())),
                        Heading::Online => "online".to_owned(),
                        Heading::Offline => "offline".to_owned(),
                    };
                    let members: Vec<String> = group
                        .members
                        .iter()
                        .map(|user| back(user.id.0.to_string()))
                        .collect();
                    json!({ "heading": heading, "members": members })
                })
                .collect();
            assert_eq!(Value::Array(got), case["groups"], "{title}");
        }
    }
}
