//! The fields a plugin's manifest declares for its settings, which clients draw a form from.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// One setting.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SettingField {
    /// What the plugin calls it: letters and digits, starting with a letter.
    pub name: String,
    /// A key of the plugin's messages naming it.
    pub label: String,
    /// A key of the plugin's messages saying more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub kind: FieldKind,
    /// Whether it must be given; a field with a default never needs to be.
    #[serde(default)]
    pub required: bool,
    /// Its value until one is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// For a `text` field, kept out of every read and log: only the plugin receives it.
    #[serde(default)]
    pub secret: bool,
}

/// What a setting holds.
#[crate::open]
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FieldKind {
    Boolean,
    #[serde(rename_all = "camelCase")]
    Integer {
        /// The least the value may be; absent for no bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        /// The most the value may be; absent for no bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
    },
    /// One line of text.
    #[serde(rename_all = "camelCase")]
    Text {
        /// The longest the value may be, in characters; absent for 1,000. Never more than
        /// 20,000.
        // `app::plugin::settings::{DEFAULT_MAX_LENGTH, MAX_LENGTH}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u32>,
    },
    /// Text of several lines.
    #[serde(rename_all = "camelCase")]
    LongText {
        /// The longest the value may be, in characters; absent for 1,000. Never more than
        /// 20,000.
        // `app::plugin::settings::{DEFAULT_MAX_LENGTH, MAX_LENGTH}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u32>,
    },
    /// Lines of text, one entry each.
    #[serde(rename_all = "camelCase")]
    TextList {
        /// The most entries the value may have; absent for 100. Never more than 5,000.
        // `app::plugin::settings::{DEFAULT_MAX_ITEMS, MAX_ITEMS}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
    },
    /// One of `options`.
    #[serde(rename_all = "camelCase")]
    Choice {
        /// The options, in the order offered.
        options: Vec<ChoiceOption>,
    },
    /// One of the community's roles (community settings only).
    Role,
    /// Some of the community's roles (community settings only).
    #[serde(rename_all = "camelCase")]
    RoleList {
        /// The most entries the value may have; absent for 100. Never more than 5,000.
        // `app::plugin::settings::{DEFAULT_MAX_ITEMS, MAX_ITEMS}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
    },
    /// One of the community's channels (community settings only).
    Channel,
    /// Some of the community's channels (community settings only).
    #[serde(rename_all = "camelCase")]
    ChannelList {
        /// The most entries the value may have; absent for 100. Never more than 5,000.
        // `app::plugin::settings::{DEFAULT_MAX_ITEMS, MAX_ITEMS}`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
    },
}

/// One option of a `choice`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChoiceOption {
    /// What the setting holds when it is chosen.
    pub value: String,
    /// A key of the plugin's messages naming it.
    pub label: String,
}

impl FieldKind {
    /// Whether the field names something of a community, and so belongs only in community
    /// settings.
    pub fn of_community(&self) -> bool {
        match self {
            FieldKind::Role
            | FieldKind::RoleList { .. }
            | FieldKind::Channel
            | FieldKind::ChannelList { .. } => true,
            FieldKind::Boolean
            | FieldKind::Integer { .. }
            | FieldKind::Text { .. }
            | FieldKind::LongText { .. }
            | FieldKind::TextList { .. }
            | FieldKind::Choice { .. } => false,
            #[cfg(feature = "unknown_values")]
            FieldKind::Unrecognized => false,
        }
    }
}
