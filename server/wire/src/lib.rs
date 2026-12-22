//! What the API server and its clients exchange, as `message_gen` makes it from
//! `message_enum`: the records, the request bodies, and the server events, with the IDs and the
//! types the records hold, and, with the `database` feature, how each is stored in the database.
//! Without it the crate needs no database library, so a client of the API (`voice_client`,
//! `aspen_bench`) decodes the same types the server writes.
//!
//! A client may build it with `unknown_values`, which the server never enables: each enum marked
//! `#[open]`, a string enum or one told apart by a `type`, then reads a value a newer deployment
//! added as `Unrecognized` rather than failing the record or event that holds it, and the
//! permission enums keep such a value's name (`UnrecognizedName`) to send back. The server's enums stay closed, so a request naming a value
//! it does not know is refused rather than stored, and the schemas it writes name no
//! `Unrecognized`.

// `message_gen` names what it needs from this crate as `::aspen_wire::…`, which then resolves
// here as it does in every crate that uses its attributes.
extern crate self as aspen_wire;

// The catalogue `t!` reads, which `aspen_locale` holds.
use aspen_locale::{_rust_i18n_try_translate, t};
#[cfg(feature = "database")]
use diesel::{
    deserialize::FromSql,
    pg::sql_types::Uuid as PgUuid,
    pg::{Pg, PgValue},
    serialize::ToSql,
    sql_types::Uuid as DieselUuid,
};
use heck::ToKebabCase;
use serde::{Deserialize, Deserializer, Serialize};
#[cfg(feature = "database")]
use std::error::Error as StdError;
use std::fmt::{Display, Formatter};
#[cfg(feature = "database")]
use std::result::Result as StdResult;

pub use created::Created;

/// Every REST route and the event stream live under this prefix. Bumping the version means a
/// breaking change to the wire contract; additive changes stay within `v1`.
pub const API_PREFIX: &str = "/api/v1";

pub mod attachment;
pub mod bot_command;
pub mod bulk_ban;
pub mod channel;
pub mod created;
pub mod deployment;
pub mod device_link;
pub mod ephemeral;
pub mod event_stream;
pub mod federation;
pub mod held;
pub mod identity_provider;
pub mod job;
pub mod limits;
pub mod link_preview;
pub mod mention;
pub mod message;
pub mod message_enum;
pub mod notification_setting;
pub mod permissions;
pub mod plugin;
pub mod poll;
pub mod report;
pub mod role;
pub mod user;
pub mod voice;

/// `Display` and `FromStr` for a unit-variant enum through its serde names, so the names it
/// has on the wire are the only ones it has anywhere. A client build (`unknown_values`) has no
/// `Display`: an `Unrecognized` value has no name, so a client shows each value in words of its
/// own, decided by name, and cannot show one by its wire name by mistake.
#[macro_export]
macro_rules! wire_name_traits {
    ($type_name:ty) => {
        $crate::__wire_name_display!($type_name);

        impl std::str::FromStr for $type_name {
            type Err = serde_json::Error;
            fn from_str(name: &str) -> Result<Self, Self::Err> {
                serde_json::from_value(serde_json::Value::String(name.to_string()))
            }
        }
    };
}

#[doc(hidden)]
#[cfg(not(feature = "unknown_values"))]
#[macro_export]
macro_rules! __wire_name_display {
    ($type_name:ty) => {
        impl std::fmt::Display for $type_name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match serde_json::to_value(self) {
                    Ok(serde_json::Value::String(name)) => f.write_str(&name),
                    _ => Err(std::fmt::Error),
                }
            }
        }
    };
}

#[doc(hidden)]
#[cfg(feature = "unknown_values")]
#[macro_export]
macro_rules! __wire_name_display {
    ($type_name:ty) => {};
}

/// Diesel's `FromSql` and `ToSql` for a `bitflags` set stored as a `BIGINT`, so rows load and
/// store the set itself. Unknown bits are kept, as the database holds them.
#[macro_export]
macro_rules! bigint_sql_traits {
    ($type_name:ty) => {
        impl diesel::deserialize::FromSql<diesel::sql_types::BigInt, diesel::pg::Pg>
            for $type_name
        {
            fn from_sql(
                bytes: diesel::pg::PgValue<'_>,
            ) -> diesel::deserialize::Result<Self> {
                <i64 as diesel::deserialize::FromSql<diesel::sql_types::BigInt, diesel::pg::Pg>>::from_sql(bytes)
                    .map(Self::from_bits_retain)
            }
        }

        impl diesel::serialize::ToSql<diesel::sql_types::BigInt, diesel::pg::Pg> for $type_name {
            fn to_sql<'b>(
                &'b self,
                out: &mut diesel::serialize::Output<'b, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                use std::io::Write;
                out.write_all(&self.bits().to_be_bytes())?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
}

/// Diesel's `FromSql` and `ToSql` for a type stored as `TEXT` in its `Display` form and read
/// back through `FromStr`, such as an enum with `wire_name_traits!`. A client build
/// (`unknown_values`) stores nothing and has no `Display` for those enums, so it has neither.
#[cfg(not(feature = "unknown_values"))]
#[macro_export]
macro_rules! text_sql_traits {
    ($type_name:ty) => {
        impl diesel::deserialize::FromSql<diesel::sql_types::Text, diesel::pg::Pg> for $type_name {
            fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                let text = <String as diesel::deserialize::FromSql<
                    diesel::sql_types::Text,
                    diesel::pg::Pg,
                >>::from_sql(bytes)?;
                Ok(text.parse::<$type_name>()?)
            }
        }

        impl diesel::serialize::ToSql<diesel::sql_types::Text, diesel::pg::Pg> for $type_name {
            fn to_sql<'b>(
                &'b self,
                out: &mut diesel::serialize::Output<'b, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                use std::io::Write;
                write!(out, "{self}")?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
}

#[cfg(feature = "unknown_values")]
#[macro_export]
macro_rules! text_sql_traits {
    ($type_name:ty) => {};
}

/// Diesel's `FromSql` and `ToSql` for a serde type stored as `JSONB`, which Postgres sends and
/// takes as a version byte, 1, followed by the JSON text.
#[macro_export]
macro_rules! jsonb_sql_traits {
    ($type_name:ty) => {
        impl diesel::deserialize::FromSql<diesel::sql_types::Jsonb, diesel::pg::Pg> for $type_name {
            fn from_sql(value: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                match value.as_bytes().split_first() {
                    Some((1, json)) => Ok(serde_json::from_slice(json)?),
                    _ => Err("unsupported jsonb encoding".into()),
                }
            }
        }

        impl diesel::serialize::ToSql<diesel::sql_types::Jsonb, diesel::pg::Pg> for $type_name {
            fn to_sql<'b>(
                &'b self,
                out: &mut diesel::serialize::Output<'b, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                use std::io::Write;
                out.write_all(&[1])?;
                serde_json::to_writer(out, self)?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
}

macro_rules! id_type {
    ($type_name:ident) => {
        #[derive(
            Debug,
            Clone,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Copy,
            Deserialize,
            Serialize,
            Hash,
            utoipa::ToSchema,
            schemars::JsonSchema,
        )]
        #[serde(transparent)]
        #[cfg_attr(
                            feature = "database",
                            derive(diesel::FromSqlRow, diesel::QueryId, diesel::AsExpression),
                            diesel(sql_type = PgUuid)
                        )]
        pub struct $type_name(pub uuid::Uuid);

        // A new ID is a fresh one, never a default.
        #[allow(clippy::new_without_default)]
        impl $type_name {
            pub fn new() -> Self {
                Self(uuid::Uuid::now_v7())
            }
        }

        impl From<uuid::Uuid> for $type_name {
            fn from(value: uuid::Uuid) -> Self {
                Self(value)
            }
        }

        impl Display for $type_name {
            fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}-{}", stringify!($type_name).to_kebab_case(), self.0)
            }
        }

        #[cfg(feature = "database")]
        impl FromSql<DieselUuid, Pg> for $type_name {
            fn from_sql(v: PgValue) -> StdResult<Self, Box<dyn StdError + Send + Sync + 'static>> {
                uuid::Uuid::from_sql(v).map(|u| $type_name(u))
            }
        }

        #[cfg(feature = "database")]
        impl ToSql<DieselUuid, Pg> for $type_name {
            fn to_sql<'b>(
                &'b self,
                out: &mut diesel::serialize::Output<'b, '_, Pg>,
            ) -> diesel::serialize::Result {
                <uuid::Uuid as ToSql<diesel::sql_types::Uuid, Pg>>::to_sql(&self.0, out)
            }
        }
    };
}

id_type!(CommunityId);

id_type!(UserId);

id_type!(ChannelId);

id_type!(MessageId);
// A message waiting for its attachments' previews before it is posted (`app::message::held`).
id_type!(HeldMessageId);

id_type!(PollId);

id_type!(VoiceServerId);

id_type!(VoiceSessionId);

id_type!(CategoryId);

id_type!(AttachmentId);

id_type!(IconId);
id_type!(CustomEmojiId);

id_type!(LinkPreviewImageId);

id_type!(PasskeyId);
id_type!(RoleId);
id_type!(DeploymentRoleId);
id_type!(FederationKeyId);
id_type!(PushKeyId);
id_type!(PushSubscriptionId);
id_type!(ReportCaseId);
id_type!(ReportId);
id_type!(ReportCategoryId);
id_type!(AnnotationId);
id_type!(PluginNoticeId);
id_type!(NewsletterPostId);
// A message a user saved for themself (`app::saved_message`), its id a UUIDv7 of the saving.
id_type!(SavedMessageId);
id_type!(IdentityProviderId);
id_type!(UserIdentityId);
// A bulk ban (`app::bulk_ban`), the id of the job that carries it out.
id_type!(BulkBanId);

pub use message_gen::{merge_patch, open, sent};

/// The longest name an unknown value kept by `#[open(keep_names)]` may have: over twice the
/// longest permission name (`manageRegistrationInvites`, 25 bytes), so a deployment's new
/// permissions fit, while the name stays a fixed size and `Copy`. A longer one fails to decode, as
/// a value the client cannot keep.
#[cfg(feature = "unknown_values")]
pub const UNRECOGNIZED_NAME_CAPACITY: usize = 64;

/// The name of a value a newer deployment sent that this build does not know, kept so that a
/// list the client sends back whole (a role's permissions) still holds it. Written back exactly
/// as it was read.
#[cfg(feature = "unknown_values")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnrecognizedName(arrayvec::ArrayString<UNRECOGNIZED_NAME_CAPACITY>);

#[cfg(feature = "unknown_values")]
impl UnrecognizedName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(feature = "unknown_values")]
impl Serialize for UnrecognizedName {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[cfg(feature = "unknown_values")]
impl<'de> Deserialize<'de> for UnrecognizedName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        arrayvec::ArrayString::from(&name).map(Self).map_err(|_| {
            serde::de::Error::custom(format_args!(
                "a value of {} bytes, over the {UNRECOGNIZED_NAME_CAPACITY} an unknown name may have",
                name.len()
            ))
        })
    }
}

#[cfg(feature = "unknown_values")]
impl utoipa::PartialSchema for UnrecognizedName {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        String::schema()
    }
}

#[cfg(feature = "unknown_values")]
impl utoipa::ToSchema for UnrecognizedName {}

#[cfg(feature = "unknown_values")]
impl schemars::JsonSchema for UnrecognizedName {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        String::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        String::json_schema(generator)
    }
}

/// A request body that is a JSON Merge Patch built by the rules `message_gen` holds: every
/// `{Entity}UpdateRequest` it generates, and every struct `#[merge_patch]` makes. Implemented by
/// those alone, so naming it as a bound (`api::hand_written`) proves a body follows the rules.
pub trait MergePatch {}

/// Deserializes `Option<Option<T>>` for JSON Merge Patch fields. Plain serde folds a JSON `null`
/// into the outer `None`, which would make "clear this field" indistinguishable from "leave it
/// alone". Routing the field through this function (together with `#[serde(default)]` for the
/// absent case) maps a present `null` to `Some(None)` and a present value to `Some(Some(v))`.
pub fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[cfg(all(test, feature = "unknown_values"))]
mod unrecognized_tests {
    use crate::channel::ChannelType;
    use crate::deployment::DeploymentPermission;
    use crate::permissions::Permission;
    use crate::plugin::card::{CardField, CardValue};
    use crate::plugin::settings::{FieldKind, SettingField};
    use crate::{UNRECOGNIZED_NAME_CAPACITY, UnrecognizedName};
    use serde_json::json;
    use strum::VariantArray;

    #[test]
    fn a_value_this_build_does_not_know_reads_as_unrecognized_and_is_never_written() {
        let read: Vec<ChannelType> = serde_json::from_value(json!(["text", "forum"])).unwrap();
        assert_eq!(read, [ChannelType::Text, ChannelType::Unrecognized]);
        assert!(serde_json::to_value(ChannelType::Unrecognized).is_err());
        assert!(!ChannelType::VARIANTS.contains(&ChannelType::Unrecognized));
    }

    #[test]
    fn a_tagged_value_of_a_type_this_build_does_not_know_reads_beside_those_it_does() {
        let read: Vec<CardField> = serde_json::from_value(json!([
            { "label": { "key": "a", "args": {} }, "value": { "type": "count", "count": 3 } },
            { "label": { "key": "b", "args": {} }, "value": { "type": "chart", "bars": [1, 2] } },
        ]))
        .unwrap();
        let values: Vec<&CardValue> = read.iter().map(|field| &field.value).collect();
        assert_eq!(
            values,
            [&CardValue::Count { count: 3 }, &CardValue::Unrecognized]
        );
        assert!(serde_json::to_value(CardValue::Unrecognized).is_err());

        let read: SettingField = serde_json::from_value(json!({
            "name": "tint", "label": "tint", "type": "colour", "palette": "warm", "required": true,
        }))
        .unwrap();
        assert_eq!(read.kind, FieldKind::Unrecognized);
        assert!(read.required);
        assert!(serde_json::to_value(read).is_err());
    }

    #[test]
    fn an_unrecognized_permission_keeps_its_name_and_is_written_back_as_it_came() {
        let read: Vec<Permission> =
            serde_json::from_value(json!(["sendMessages", "moderateForums"])).unwrap();
        let [Permission::SendMessages, Permission::Unrecognized(name)] = read[..] else {
            panic!("read {read:?}");
        };
        assert_eq!(name.as_str(), "moderateForums");
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            json!(["sendMessages", "moderateForums"])
        );
        assert!(
            !Permission::VARIANTS
                .iter()
                .any(|p| matches!(p, Permission::Unrecognized(_)))
        );
        let read: DeploymentPermission = serde_json::from_value(json!("auditLogs")).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), json!("auditLogs"));
    }

    #[test]
    fn a_name_longer_than_the_capacity_fails_to_decode() {
        let fits = "a".repeat(UNRECOGNIZED_NAME_CAPACITY);
        let read: Permission = serde_json::from_value(json!(fits)).unwrap();
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!("a".repeat(UNRECOGNIZED_NAME_CAPACITY))
        );
        let over = "a".repeat(UNRECOGNIZED_NAME_CAPACITY + 1);
        assert!(serde_json::from_value::<Permission>(json!(over.clone())).is_err());
        assert!(serde_json::from_value::<UnrecognizedName>(json!(over)).is_err());
    }
}

/// As the server builds: what it is given, a plugin's manifest among it, is refused where it
/// holds a value this build does not know.
#[cfg(all(test, not(feature = "unknown_values")))]
mod closed_tests {
    use crate::plugin::card::CardValue;
    use crate::plugin::settings::SettingField;
    use serde_json::json;

    #[test]
    fn a_tagged_value_of_a_type_this_build_does_not_know_is_refused() {
        assert!(serde_json::from_value::<CardValue>(json!({ "type": "chart" })).is_err());
        let field = |ty: &str| json!({ "name": "tint", "label": "tint", "type": ty });
        assert!(serde_json::from_value::<SettingField>(field("text")).is_ok());
        assert!(serde_json::from_value::<SettingField>(field("colour")).is_err());
    }
}
