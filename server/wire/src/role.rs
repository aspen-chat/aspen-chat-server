//! A role's override as a request names it.

use crate::RoleId;
use crate::permissions::Permission;

/// One role's override as a request names it before its channel exists (`overrides` on a new
/// channel): what the role is allowed and denied there besides its own permissions.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
    schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct RoleOverride {
    /// The role, of the channel's community.
    pub role: RoleId,
    /// The permissions it allows in the channel, whatever the role grants.
    pub allow: Vec<Permission>,
    /// The permissions it denies in the channel, whatever the role grants.
    pub deny: Vec<Permission>,
}
