//! Bots' logic that does not touch the network: what making one asks (`BotsDialog.tsx`), the
//! link that adds one (`botLink.ts`), and what adding it may give (`BotAddScreen.tsx`).

use crate::store::CommunityAccess;
use aspen_client_api::BotCreateRequest;
use aspen_wire::UserId;
use aspen_wire::message_enum::User;
use aspen_wire::permissions::{Permission, Permissions, to_names};

/// The request making a bot named `name`, composed (NFC) as the deployment requires a new name
/// to be, and shown as `display_name` when one is given; `None` while either is blank where it
/// may not be, or longer than the request may carry.
pub fn create_request(name: &str, display_name: &str) -> Option<BotCreateRequest> {
    let name: String = icu_normalizer::ComposingNormalizerBorrowed::new_nfc()
        .normalize(name.trim())
        .into_owned();
    if name.is_empty() {
        return None;
    }
    let display_name = display_name.trim();
    Some(BotCreateRequest {
        name: name.try_into().ok()?,
        display_name: if display_name.is_empty() {
            None
        } else {
            Some(display_name.to_owned().try_into().ok()?)
        },
    })
}

/// The permissions a bot's link suggests, from its `permissions` parameter (`suggestedPermissions`):
/// comma separated names, those this build does not know dropped and each kept once, in the
/// order every permission is listed.
pub fn suggested_permissions(param: Option<&str>) -> Vec<Permission> {
    let named: Permissions = param
        .unwrap_or_default()
        .split(',')
        .filter_map(|name| name.parse::<Permission>().ok())
        .map(Permission::bits)
        .collect();
    to_names(named)
}

/// The route of `bot`'s add screen suggesting `permissions` (`botAddLink`), which a link shares
/// under the deployment's web client.
pub fn add_path(bot: UserId, permissions: Permissions) -> String {
    let names: Vec<String> = to_names(permissions)
        .into_iter()
        .map(|permission| match serde_json::to_value(permission) {
            Ok(serde_json::Value::String(name)) => name,
            _ => unreachable!("a permission is written as its name"),
        })
        .collect();
    if names.is_empty() {
        format!("/bots/{}/add", bot.0)
    } else {
        format!("/bots/{}/add?permissions={}", bot.0, names.join(","))
    }
}

/// Whether the caller, `me`, may add `bot` to a community: anyone allowed may add a public bot,
/// and only its owner a private one.
pub fn may_add(bot: &User, me: Option<UserId>) -> bool {
    bot.bot_public || me.is_some_and(|me| bot.bot_owner == Some(me))
}

/// Whether adding a bot where the caller holds `access` may give it `permission`: giving any
/// takes Manage roles and Assign roles there, and only what the caller holds may be given.
pub fn grantable(access: Option<&CommunityAccess>, permission: Permission) -> bool {
    access.is_some_and(|access| {
        access.has(Permissions::MANAGE_ROLES | Permissions::ASSIGN_ROLES)
            && access.has(permission.bits())
    })
}

/// What adding a bot gives it: those of the `suggested` permissions the caller may give where
/// they hold `access`, less those they chose to leave out (`left`).
pub fn giving(
    suggested: &[Permission],
    access: Option<&CommunityAccess>,
    left: Permissions,
) -> Vec<Permission> {
    suggested
        .iter()
        .copied()
        .filter(|&permission| grantable(access, permission) && !left.contains(permission.bits()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::record;
    use aspen_wire::RoleId;
    use aspen_wire::permissions::RoleGrant;
    use serde_json::json;

    const BOT: &str = "0190f1e2-0000-7000-8000-000000000001";
    const OWNER: &str = "0190f1e2-0000-7000-8000-000000000002";
    const OTHER: &str = "0190f1e2-0000-7000-8000-000000000003";

    fn id(written: &str) -> UserId {
        UserId::from(uuid::Uuid::parse_str(written).unwrap())
    }

    fn bot(public: bool) -> User {
        record(
            "user",
            json!({"id": BOT, "name": "helper", "bot": true, "botOwner": OWNER, "botPublic": public}),
        )
    }

    fn access(held: Permissions) -> CommunityAccess {
        let role = RoleGrant {
            id: RoleId::from(uuid::Uuid::nil()),
            position: 1,
            permissions: held,
            everyone: false,
        };
        CommunityAccess::new(false, vec![role], false)
    }

    #[test]
    fn a_link_suggests_the_permissions_it_knows_once_in_the_listed_order() {
        assert_eq!(
            suggested_permissions(Some("sendMessages,manageRoles,nonsense,sendMessages")),
            [Permission::ManageRoles, Permission::SendMessages]
        );
        assert_eq!(suggested_permissions(None), []);
        assert_eq!(suggested_permissions(Some("")), []);
    }

    #[test]
    fn a_bots_link_names_it_by_its_bare_id_and_what_it_suggests_in_the_listed_order() {
        let bot = id(BOT);
        assert_eq!(
            add_path(bot, Permissions::empty()),
            format!("/bots/{BOT}/add")
        );
        assert_eq!(
            add_path(bot, Permissions::SEND_MESSAGES | Permissions::MANAGE_ROLES),
            format!("/bots/{BOT}/add?permissions=manageRoles,sendMessages")
        );
        // What the link suggests reads back as it was written.
        let written = Permissions::SEND_MESSAGES | Permissions::ADD_REACTIONS;
        let path = add_path(bot, written);
        let param = path.split_once("?permissions=").map(|(_, names)| names);
        assert_eq!(
            suggested_permissions(param),
            aspen_wire::permissions::to_names(written)
        );
    }

    #[test]
    fn a_public_bot_is_anyones_to_add_and_a_private_one_its_owners_alone() {
        assert!(may_add(&bot(true), Some(id(OTHER))));
        assert!(may_add(&bot(true), None));
        assert!(may_add(&bot(false), Some(id(OWNER))));
        assert!(!may_add(&bot(false), Some(id(OTHER))));
        assert!(!may_add(&bot(false), None));
    }

    #[test]
    fn adding_gives_only_what_the_caller_holds_and_did_not_leave_out() {
        let suggested = [
            Permission::ManageRoles,
            Permission::SendMessages,
            Permission::BanMembers,
        ];
        // Giving any takes Manage roles and Assign roles.
        let without = access(Permissions::SEND_MESSAGES | Permissions::MANAGE_ROLES);
        assert!(!grantable(Some(&without), Permission::SendMessages));
        assert_eq!(giving(&suggested, Some(&without), Permissions::empty()), []);
        assert_eq!(giving(&suggested, None, Permissions::empty()), []);
        let with = access(
            Permissions::SEND_MESSAGES | Permissions::MANAGE_ROLES | Permissions::ASSIGN_ROLES,
        );
        // Ban members is not held, so it is not given.
        assert!(!grantable(Some(&with), Permission::BanMembers));
        assert_eq!(
            giving(&suggested, Some(&with), Permissions::empty()),
            [Permission::ManageRoles, Permission::SendMessages]
        );
        assert_eq!(
            giving(&suggested, Some(&with), Permissions::MANAGE_ROLES),
            [Permission::SendMessages]
        );
    }

    #[test]
    fn a_bots_name_is_composed_and_a_blank_display_name_left_out() {
        let request = create_request(" cafe\u{301}_bot ", "  ").unwrap();
        assert_eq!(request.name.as_str(), "caf\u{e9}_bot");
        assert!(request.display_name.is_none());
        let request = create_request("helper", " Helper ").unwrap();
        assert_eq!(
            request.display_name.as_ref().map(|name| name.as_str()),
            Some("Helper")
        );
        assert!(create_request("   ", "Helper").is_none());
        assert!(create_request(&"a".repeat(4096), "").is_none());
    }
}
