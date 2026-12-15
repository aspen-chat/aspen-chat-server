//! What a user says they are up to, and whether they are online.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a user says they are up to: a short line of text and, optionally, an emoji beside it.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CustomStatus {
    /// The line of text, not blank.
    // At most `app::user::STATUS_MAX_CHARS`.
    pub text: String,
    /// A single emoji; `null` for none, which a request may also leave out.
    #[serde(default)]
    pub emoji: Option<String>,
}

#[crate::open]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Deserialize,
    Serialize,
    utoipa::ToSchema,
    schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum UserOnlineStatus {
    Online,
    Offline,
    Away,
    /// Connected, and asking not to be disturbed: they are told of nothing and no call rings
    /// them.
    DoNotDisturb,
    /// Connected, but showing as offline to everyone else. Only the user themself is told this.
    Invisible,
}

/// One user's presence, as `GET /users/statuses` answers it and an `ephemeral` `presence`
/// frame tells of a change to it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserStatusRecord {
    /// Whose presence it is.
    pub id: crate::UserId,
    /// Whether they are online, as others are shown it.
    pub online_status: UserOnlineStatus,
}

/// What a user may choose to show of their presence in place of what their connections say.
// See `app::presence_override`.
#[crate::open]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum PresenceOverride {
    /// Offline to everyone else while connected.
    Invisible,
    /// Away while connected, however recently they used Aspen.
    Away,
    /// Do not disturb while connected; and, connected or not, no notice, phone push, or ring
    /// reaches them.
    DoNotDisturb,
}

crate::wire_name_traits!(PresenceOverride);

/// The status the user shows, to themself, while connected with an override in force.
impl From<PresenceOverride> for UserOnlineStatus {
    fn from(chosen: PresenceOverride) -> Self {
        match chosen {
            PresenceOverride::Invisible => UserOnlineStatus::Invisible,
            PresenceOverride::Away => UserOnlineStatus::Away,
            PresenceOverride::DoNotDisturb => UserOnlineStatus::DoNotDisturb,
            #[cfg(feature = "unknown_values")]
            PresenceOverride::Unrecognized => UserOnlineStatus::Unrecognized,
        }
    }
}

#[cfg(feature = "database")]
crate::text_sql_traits!(PresenceOverride);
