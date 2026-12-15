//! What a moderator's warning is about.

use crate::t;
use crate::user::CustomStatus;
use crate::{CommunityId, IconId, MessageId, UserId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Something on a profile a report may find objectionable.
#[crate::open]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    JsonSchema,
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
pub enum ProfileAspect {
    DisplayName,
    Username,
    Picture,
    Status,
    Bio,
    Pronouns,
}

crate::wire_name_traits!(ProfileAspect);

/// A profile as a report found it.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Jsonb)
)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSnapshot {
    /// Their username.
    pub name: String,
    /// Their display name; `null` for none.
    pub display_name: Option<String>,
    /// The picture, which is kept while a report names it; `null` for none.
    pub icon: Option<IconId>,
    /// What they said they were up to; `null` for nothing.
    pub status: Option<CustomStatus>,
    /// What they said of themself; `null` for nothing.
    pub bio: Option<String>,
    /// Their pronouns; `null` for none.
    pub pronouns: Option<String>,
}

#[cfg(feature = "database")]
crate::jsonb_sql_traits!(ProfileSnapshot);

/// What a moderator's warning is about: the person warned, and the message reported, or their
/// profile as the reports found it with the aspects they named. The message is shown to the
/// people of the warning's DM even once deleted.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Jsonb)
)]
#[serde(rename_all = "camelCase")]
pub struct Warning {
    /// The person warned.
    pub subject: UserId,
    /// The message reported; `null` for a warning about a profile or a nickname.
    pub message: Option<MessageId>,
    /// The profile as the reports found it; `null` for a warning about a message or a
    /// nickname.
    pub profile: Option<ProfileSnapshot>,
    /// The parts of `profile` the reports named; empty for a warning about anything else.
    #[serde(default)]
    pub aspects: Vec<ProfileAspect>,
    /// For a warning about a nickname, the nickname as the latest report found it.
    #[serde(default)]
    pub nickname: Option<NicknameSnapshot>,
}

#[cfg(feature = "database")]
crate::jsonb_sql_traits!(Warning);

/// A nickname a warning is about, with the community it was chosen in, named as it was when the
/// warning was sent, so the warning reads the same once the person has left or the community is
/// gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NicknameSnapshot {
    /// The community it was chosen in.
    pub community: CommunityId,
    /// The community's name when the warning was sent.
    pub community_name: String,
    /// The nickname.
    pub nickname: String,
}

/// The categories every deployment has, in the order they are offered; Other comes last,
/// after the deployment's own.
#[crate::open]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    JsonSchema,
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum BuiltinCategory {
    Spam,
    Harassment,
    HateSpeech,
    Violence,
    SelfHarm,
    IllegalContent,
    Impersonation,
    /// Something no other category names; a report in it must explain itself.
    Other,
}

crate::wire_name_traits!(BuiltinCategory);
#[cfg(feature = "database")]
crate::text_sql_traits!(BuiltinCategory);

impl BuiltinCategory {
    pub fn name(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Spam => t!("reportCategorySpam"),
            Self::Harassment => t!("reportCategoryHarassment"),
            Self::HateSpeech => t!("reportCategoryHateSpeech"),
            Self::Violence => t!("reportCategoryViolence"),
            Self::SelfHarm => t!("reportCategorySelfHarm"),
            Self::IllegalContent => t!("reportCategoryIllegalContent"),
            Self::Impersonation => t!("reportCategoryImpersonation"),
            Self::Other => t!("reportCategoryOther"),
            // A category this build does not know reads as the one for everything else.
            #[cfg(feature = "unknown_values")]
            Self::Unrecognized => t!("reportCategoryOther"),
        }
    }

    pub fn description(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Spam => t!("reportCategorySpamDescription"),
            Self::Harassment => t!("reportCategoryHarassmentDescription"),
            Self::HateSpeech => t!("reportCategoryHateSpeechDescription"),
            Self::Violence => t!("reportCategoryViolenceDescription"),
            Self::SelfHarm => t!("reportCategorySelfHarmDescription"),
            Self::IllegalContent => t!("reportCategoryIllegalContentDescription"),
            Self::Impersonation => t!("reportCategoryImpersonationDescription"),
            Self::Other => t!("reportCategoryOtherDescription"),
            #[cfg(feature = "unknown_values")]
            Self::Unrecognized => t!("reportCategoryOtherDescription"),
        }
    }

    /// Where it is offered among the built-in categories.
    pub fn rank(self) -> usize {
        <Self as strum::VariantArray>::VARIANTS
            .iter()
            .position(|c| *c == self)
            .unwrap_or(usize::MAX)
    }
}
