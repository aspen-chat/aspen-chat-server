//! Bulk bans as their banner's apps see them (`app::bulk_ban`): the accounts a window of join
//! times picks, with who a ban would pass over and why, and a bulk ban's progress as its job
//! bans them.

use crate::{BulkBanId, CommunityId, UserId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Why a bulk ban passes over someone its window picked, as a ban of that one person would
/// refuse them, or as a bulk ban leaves alone those banned already.
#[crate::open]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum BulkBanSkip {
    /// The banner themself.
    Caller,
    /// The community's owner, whom no ban reaches.
    Owner,
    /// The deployment's system account.
    SystemAccount,
    /// Banned already: the ban that stands is left as it is.
    AlreadyBanned,
    /// Ranked at or above the banner: in a community, a highest role at or above theirs (or,
    /// for a deployment moderator acting there, a deployment role at or above theirs); on the
    /// deployment, a deployment role at or above theirs.
    Outranks,
}

crate::wire_name_traits!(BulkBanSkip);
#[cfg(feature = "database")]
crate::text_sql_traits!(BulkBanSkip);

/// Someone a bulk ban's window picks: who, when they joined the community (or, from the
/// dashboard, when their account was made here, or when a foreign user first arrived), and,
/// when a ban by the caller would pass over them, why.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkBanCandidate {
    /// Who the window picks.
    pub user: UserId,
    /// When they joined the community, or, from the dashboard, when their account was made
    /// here or a foreign user first arrived.
    pub joined_at: DateTime<Utc>,
    /// Why a ban by the caller would pass over them; `null` when it would ban them.
    pub skip: Option<BulkBanSkip>,
}

/// How a bulk ban stands.
#[crate::open]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum BulkBanStatus {
    /// Its job is banning the accounts it names, a batch at a time.
    Running,
    /// Every account it names was banned or passed over.
    Done,
    /// It stopped before the end because its banner may no longer ban as it asked (they lost
    /// the permission, or the community is gone); those not reached are counted as skipped.
    Stopped,
    /// Its job failed again and again and was given up; an operator may try it again
    /// (`aspen-chat-server jobs retry`).
    Failed,
}

crate::wire_name_traits!(BulkBanStatus);
#[cfg(feature = "database")]
crate::text_sql_traits!(BulkBanStatus);

/// A bulk ban as its banner's apps follow it: `bulkBanChanged` carries it as it is asked for,
/// after each batch its job bans, and as it ends, and `GET /bulk-bans/{ban}` reads it for a
/// week after it was asked for. `banned + skipped` is how many of `total` it has come to.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkBan {
    /// The bulk ban's id, which `GET /bulk-bans/{ban}` takes.
    pub id: BulkBanId,
    /// The community it bans from; `null` for a ban from the deployment.
    pub community: Option<CommunityId>,
    /// How many accounts it names.
    pub total: u32,
    /// How many it has banned so far.
    pub banned: u32,
    /// Those passed over: the banner, the owner, the system account, anyone banned already or
    /// ranked at or above the banner, an account deleted since, and, once it stops, everyone
    /// it had not come to.
    pub skipped: u32,
    /// How many messages the bans are deleting, as each ban's deletion window asked.
    pub deleted_messages: u32,
    /// Whether it is running, done, stopped, or failed.
    pub status: BulkBanStatus,
}
