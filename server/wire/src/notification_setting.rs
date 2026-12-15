//! How much of a channel, community, or DM someone is told of.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// How much of a community or channel to be told of.
#[crate::open]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum NotificationLevel {
    /// Every message.
    All,
    /// Only messages that tag the user: by name, through a role they hold, or as everyone.
    Tags,
    /// Nothing, not even tags.
    Nothing,
}

crate::wire_name_traits!(NotificationLevel);

#[cfg(feature = "database")]
crate::text_sql_traits!(NotificationLevel);
