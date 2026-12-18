//! A plugin's text, as a key in its catalogue and the values filling it in.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// What a plugin says to people: a key of its `messages`, and the values of its placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Jsonb)
)]
#[serde(rename_all = "camelCase")]
pub struct PluginText {
    /// The key of the message in the plugin's catalogue (its `messages` in `GET /plugins`),
    /// which clients show in the reader's language.
    pub key: String,
    /// The values of the message's placeholders, by placeholder name; empty when it has none.
    #[serde(default)]
    pub args: BTreeMap<String, String>,
}

#[cfg(feature = "database")]
crate::jsonb_sql_traits!(PluginText);

pub mod annotation;
pub mod card;
pub mod settings;
