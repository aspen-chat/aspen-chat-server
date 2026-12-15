//! What kind a channel is.

#[cfg(feature = "database")]
use diesel::{
    deserialize::FromSql,
    pg::Pg,
    serialize::{IsNull, Output, ToSql},
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "database")]
use std::io::Write;
#[cfg(feature = "database")]
use strum::VariantArray as _;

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
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = aspen_schema::sql_types::ChannelType)
)]
pub enum ChannelType {
    Text,
    Voice,
    /// Replies to one message of a text channel, DM, or group DM; see `Channel.parentChannel`.
    Thread,
    /// A conversation between two people, outside any community.
    Dm,
    /// A conversation among up to 10 people, outside any community.
    // The 10 is app::dm::MAX_RECIPIENTS.
    GroupDm,
    /// A channel of a kind a plugin adds, which `pluginType` names; its contents are the
    /// plugin's, shown by its view.
    // See app::plugin::channel_type.
    Plugin,
}

crate::wire_name_traits!(ChannelType);

#[cfg(feature = "database")]
impl ChannelType {
    /// The variant's label in the database's `channel_type` enum, read in both directions.
    const fn sql_name(self) -> &'static str {
        match self {
            ChannelType::Text => "text",
            ChannelType::Voice => "voice",
            ChannelType::Thread => "thread",
            ChannelType::Dm => "dm",
            ChannelType::GroupDm => "group_dm",
            ChannelType::Plugin => "plugin",
            // Only a client build reads one, and it stores nothing; PostgreSQL refuses the empty
            // label, so storing one fails.
            #[cfg(feature = "unknown_values")]
            ChannelType::Unrecognized => "",
        }
    }
}

#[cfg(feature = "database")]
impl ToSql<aspen_schema::sql_types::ChannelType, Pg> for ChannelType {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> diesel::serialize::Result {
        out.write_all(self.sql_name().as_bytes())?;
        Ok(IsNull::No)
    }
}

#[cfg(feature = "database")]
impl FromSql<aspen_schema::sql_types::ChannelType, Pg> for ChannelType {
    fn from_sql(
        bytes: <Pg as diesel::backend::Backend>::RawValue<'_>,
    ) -> diesel::deserialize::Result<Self> {
        Self::VARIANTS
            .iter()
            .copied()
            .find(|variant| variant.sql_name().as_bytes() == bytes.as_bytes())
            .ok_or_else(|| {
                format!(
                    "Unrecognized enum variant: {:?}",
                    String::from_utf8_lossy(bytes.as_bytes())
                )
                .into()
            })
    }
}
