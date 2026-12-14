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
