//! Who a user is across deployments.

use aspen_wire::UserId;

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
