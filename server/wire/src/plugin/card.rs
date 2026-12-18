//! Cards: what a message a plugin's account posts shows beneath its text.

use super::PluginText;
use crate::UserId;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a message of a plugin's account shows beneath its text.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Jsonb)
)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    /// The plugin whose card it is, whose catalogue its text is drawn from.
    pub plugin: String,
    /// The card's heading; `null` for none.
    pub title: Option<PluginText>,
    /// Its fields, in the order shown, at most 25.
    // `app::plugin::card::MAX_FIELDS`.
    pub fields: Vec<CardField>,
    /// Its buttons, in the order shown, at most 5.
    // `app::plugin::card::MAX_BUTTONS`.
    pub buttons: Vec<CardButton>,
}

#[cfg(feature = "database")]
crate::jsonb_sql_traits!(Card);

/// One labelled value of a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardField {
    /// What the value is, drawn from the plugin's catalogue.
    pub label: PluginText,
    /// The value shown.
    pub value: CardValue,
}

/// What a card's field shows.
#[crate::open]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CardValue {
    /// Text as it is, not translated.
    Plain {
        /// The text, at most 1,000 characters.
        // `app::plugin::card::MAX_PLAIN_CHARS`.
        text: String,
    },
    /// A time, which each client shows in its reader's time zone and language.
    Time {
        /// The time shown.
        at: DateTime<Utc>,
    },
    /// A number, which each client writes in its reader's language.
    Count {
        /// The number shown.
        count: u64,
    },
    /// A person, whom clients name.
    Person {
        /// The person named.
        user: UserId,
    },
    /// An `https` link, and the text it shows.
    Link {
        /// Where it leads: an `https` URL of at most 2,000 bytes.
        // `app::plugin::annotation::MAX_LINK`.
        url: String,
        /// The text it shows, drawn from the plugin's catalogue.
        text: PluginText,
    },
}

/// A button, which calls the card's plugin as whoever presses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CardButton {
    /// The plugin's name for the button, which pressing it names
    /// (`POST /messages/{message}/card/buttons/{button}`).
    pub id: String,
    /// The text it shows, drawn from the plugin's catalogue.
    pub label: PluginText,
    /// How it is drawn.
    pub style: ButtonStyle,
}

/// How a card's button is drawn.
#[crate::open]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ButtonStyle {
    Primary,
    Secondary,
    Danger,
}
