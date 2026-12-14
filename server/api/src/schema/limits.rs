//! The input limits the server enforces, written into `openapi.yaml` as schema keywords
//! (`maxLength`, `minLength`, `maxItems`, `minItems`) on the request bodies' properties, with
//! their values read from the constants the enforcement reads, so the two cannot differ.
//!
//! Each entry names a request schema and a property of it. JSON Schema counts a string's length
//! in Unicode code points, as the constants listed here do (`str::chars`), so only limits
//! counted in characters or items are listed; a limit in bytes is said in its field's prose. A
//! name the server trims is counted after trimming, so the keyword is the bound on what a
//! client means to send. A test holds that every entry lands on a property of the right kind.

use aspen_app as app;
use utoipa::openapi::{OpenApi, RefOr, Schema};

/// A limit on one property's value.
#[derive(Debug, Clone, Copy)]
enum Limit {
    /// A string of `min` to `max` characters.
    Chars { min: usize, max: usize },
    /// A list of `min` to `max` items.
    Items { min: usize, max: usize },
}

const fn chars(max: usize) -> Limit {
    Limit::Chars { min: 0, max }
}

const fn items(max: usize) -> Limit {
    Limit::Items { min: 0, max }
}

/// Every request property with a limit: schema name, property name (as on the wire), limit.
const LIMITS: &[(&str, &str, Limit)] = &[
    (
        "UserCreateRequest",
        "name",
        chars(app::user::USERNAME_MAX_LENGTH),
    ),
    (
        "UserCreateRequest",
        "displayName",
        chars(app::user::DISPLAY_NAME_MAX_CHARS),
    ),
    (
        "UserUpdateRequest",
        "displayName",
        chars(app::user::DISPLAY_NAME_MAX_CHARS),
    ),
    (
        "UserCreateRequest",
        "pronouns",
        chars(app::user::PRONOUNS_MAX_CHARS),
    ),
    (
        "UserUpdateRequest",
        "pronouns",
        chars(app::user::PRONOUNS_MAX_CHARS),
    ),
    ("UserCreateRequest", "bio", chars(app::user::BIO_MAX_CHARS)),
    ("UserUpdateRequest", "bio", chars(app::user::BIO_MAX_CHARS)),
    ("CustomStatus", "text", chars(app::user::STATUS_MAX_CHARS)),
    (
        "BotCreateRequest",
        "name",
        chars(app::user::USERNAME_MAX_LENGTH),
    ),
    (
        "BotCreateRequest",
        "displayName",
        chars(app::user::DISPLAY_NAME_MAX_CHARS),
    ),
    (
        "IdentityProviderAccountRequest",
        "name",
        chars(app::user::USERNAME_MAX_LENGTH),
    ),
    (
        "UserCommunityUpdateRequest",
        "nickname",
        chars(app::user::DISPLAY_NAME_MAX_CHARS),
    ),
    (
        "CommunityCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::community::MAX_NAME_CHARS,
        },
    ),
    (
        "CommunityUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::community::MAX_NAME_CHARS,
        },
    ),
    (
        "CategoryCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::community::MAX_NAME_CHARS,
        },
    ),
    (
        "CategoryUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::community::MAX_NAME_CHARS,
        },
    ),
    (
        "ChannelCreateRequest",
        "name",
        chars(app::community::MAX_NAME_CHARS),
    ),
    (
        "ChannelUpdateRequest",
        "name",
        chars(app::community::MAX_NAME_CHARS),
    ),
    (
        "RoleCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::role::MAX_ROLE_NAME_CHARS,
        },
    ),
    (
        "RoleUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::role::MAX_ROLE_NAME_CHARS,
        },
    ),
    (
        "DeploymentRoleCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::deployment_role::MAX_ROLE_NAME_CHARS,
        },
    ),
    (
        "DeploymentRoleUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::deployment_role::MAX_ROLE_NAME_CHARS,
        },
    ),
    (
        "CustomEmojiCreateRequest",
        "name",
        Limit::Chars {
            min: app::custom_emoji::NAME_MIN_CHARS,
            max: app::custom_emoji::NAME_MAX_CHARS,
        },
    ),
    (
        "CustomEmojiUpdateRequest",
        "name",
        Limit::Chars {
            min: app::custom_emoji::NAME_MIN_CHARS,
            max: app::custom_emoji::NAME_MAX_CHARS,
        },
    ),
    (
        "MessageCreateRequest",
        "content",
        chars(app::message::MAX_CONTENT_CHARS),
    ),
    (
        "MessageUpdateRequest",
        "content",
        chars(app::message::MAX_CONTENT_CHARS),
    ),
    (
        "MessageCreateRequest",
        "attachments",
        items(app::message::MAX_ATTACHMENTS),
    ),
    (
        "ScheduledMessageCreateRequest",
        "content",
        chars(app::message::MAX_CONTENT_CHARS),
    ),
    (
        "PollCreateRequest",
        "question",
        Limit::Chars {
            min: 1,
            max: app::poll::MAX_QUESTION_CHARS,
        },
    ),
    (
        "PollCreateRequest",
        "options",
        Limit::Items {
            min: app::poll::MIN_OPTIONS,
            max: app::poll::MAX_OPTIONS,
        },
    ),
    (
        "PollOption",
        "label",
        Limit::Chars {
            min: 1,
            max: app::poll::MAX_OPTION_CHARS,
        },
    ),
    (
        "WriteInRequest",
        "label",
        Limit::Chars {
            min: 1,
            max: app::poll::MAX_OPTION_CHARS,
        },
    ),
    (
        "ReportCategoryCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::report::CATEGORY_NAME_MAX_CHARS,
        },
    ),
    (
        "ReportCategoryUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::report::CATEGORY_NAME_MAX_CHARS,
        },
    ),
    (
        "ReportCategoryCreateRequest",
        "description",
        chars(app::report::CATEGORY_DESCRIPTION_MAX_CHARS),
    ),
    (
        "ReportCategoryUpdateRequest",
        "description",
        chars(app::report::CATEGORY_DESCRIPTION_MAX_CHARS),
    ),
    (
        "MessageReportRequest",
        "explanation",
        chars(app::report::EXPLANATION_MAX_CHARS),
    ),
    (
        "ProfileReportRequest",
        "explanation",
        chars(app::report::EXPLANATION_MAX_CHARS),
    ),
    (
        "NicknameReportRequest",
        "explanation",
        chars(app::report::EXPLANATION_MAX_CHARS),
    ),
    (
        "AttachmentUpdateRequest",
        "description",
        chars(app::attachment::DESCRIPTION_MAX_CHARS),
    ),
    (
        "AttachmentUploadInitRequest",
        "description",
        chars(app::attachment::DESCRIPTION_MAX_CHARS),
    ),
    (
        "AttachmentUploadInitRequest",
        "fileName",
        chars(app::attachment::MAX_FILE_NAME_CHARS),
    ),
    (
        "CommunityBanRequest",
        "reason",
        chars(app::ban::REASON_MAX_CHARS),
    ),
    (
        "MemberBanRequest",
        "reason",
        chars(app::ban::REASON_MAX_CHARS),
    ),
    (
        "UserBanRequest",
        "reason",
        chars(app::ban::REASON_MAX_CHARS),
    ),
    (
        "CommunityBulkBanRequest",
        "reason",
        chars(app::ban::REASON_MAX_CHARS),
    ),
    (
        "DeploymentBulkBanRequest",
        "reason",
        chars(app::ban::REASON_MAX_CHARS),
    ),
    (
        "CommunityBulkBanRequest",
        "users",
        Limit::Items {
            min: 1,
            max: app::bulk_ban::MAX_ACCOUNTS,
        },
    ),
    (
        "DeploymentBulkBanRequest",
        "users",
        Limit::Items {
            min: 1,
            max: app::bulk_ban::MAX_ACCOUNTS,
        },
    ),
    (
        "NewsletterPostCreateRequest",
        "subject",
        Limit::Chars {
            min: 1,
            max: app::email::newsletter::SUBJECT_MAX_CHARS,
        },
    ),
    (
        "NewsletterPostUpdateRequest",
        "subject",
        Limit::Chars {
            min: 1,
            max: app::email::newsletter::SUBJECT_MAX_CHARS,
        },
    ),
    (
        "NewsletterPostCreateRequest",
        "body",
        Limit::Chars {
            min: 1,
            max: app::email::newsletter::BODY_MAX_CHARS,
        },
    ),
    (
        "NewsletterPostUpdateRequest",
        "body",
        Limit::Chars {
            min: 1,
            max: app::email::newsletter::BODY_MAX_CHARS,
        },
    ),
    (
        "RegistrationInviteRequest",
        "note",
        chars(app::registration_invite::MAX_NOTE_CHARS),
    ),
    (
        "FederatedDeploymentCreateRequest",
        "note",
        chars(app::federation::MAX_NOTE_CHARS),
    ),
    (
        "FederatedDeploymentUpdateRequest",
        "note",
        chars(app::federation::MAX_NOTE_CHARS),
    ),
    (
        "PasskeyCeremonyRequest",
        "name",
        chars(app::passkey::MAX_NAME_CHARS),
    ),
    (
        "PasskeyUpdateRequest",
        "name",
        chars(app::passkey::MAX_NAME_CHARS),
    ),
    (
        "DeviceLinkRequest",
        "deviceName",
        chars(app::device_link::MAX_DEVICE_NAME_CHARS),
    ),
    (
        "DeviceLinkEntryRequest",
        "deviceName",
        chars(app::device_link::MAX_DEVICE_NAME_CHARS),
    ),
    (
        "IdentityProviderCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::identity_provider::MAX_NAME_CHARS,
        },
    ),
    (
        "IdentityProviderUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: app::identity_provider::MAX_NAME_CHARS,
        },
    ),
    (
        "DeploymentProfileUpdateRequest",
        "displayName",
        Limit::Chars {
            min: 1,
            max: app::deployment_settings::DISPLAY_NAME_MAX_CHARS,
        },
    ),
    (
        "ReadStatesUpdate",
        "positions",
        items(app::read_state::MAX_MARKED),
    ),
    (
        "CommandList",
        "commands",
        items(app::bot_command::MAX_COMMANDS),
    ),
    (
        "Command",
        "parameters",
        items(app::bot_command::MAX_PARAMETERS),
    ),
    (
        "Command",
        "name",
        Limit::Chars {
            min: 1,
            max: app::bot_command::MAX_NAME_CHARS,
        },
    ),
    (
        "Parameter",
        "name",
        Limit::Chars {
            min: 1,
            max: app::bot_command::MAX_NAME_CHARS,
        },
    ),
];

/// Writes every limit into `openapi`'s schemas, and answers the entries that found no property
/// of their kind, which the test holds to none.
pub(crate) fn document_limits(openapi: &mut OpenApi) -> Vec<String> {
    let mut misses = Vec::new();
    let Some(components) = openapi.components.as_mut() else {
        return LIMITS
            .iter()
            .map(|(schema, property, _)| format!("{schema}.{property}"))
            .collect();
    };
    for &(schema, property, limit) in LIMITS {
        let target = match components.schemas.get_mut(schema) {
            Some(RefOr::T(Schema::Object(object))) => object.properties.get_mut(property),
            _ => None,
        };
        let applied = match (target, limit) {
            (Some(RefOr::T(Schema::Object(text))), Limit::Chars { min, max }) => {
                text.max_length = Some(max);
                text.min_length = (min > 0).then_some(min);
                true
            }
            (Some(RefOr::T(Schema::Array(list))), Limit::Items { min, max }) => {
                list.max_items = Some(max);
                list.min_items = (min > 0).then_some(min);
                true
            }
            _ => false,
        };
        if !applied {
            misses.push(format!("{schema}.{property}"));
        }
    }
    misses
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_limit_lands_on_a_property_of_its_kind() {
        let mut openapi = crate::openapi();
        assert_eq!(super::document_limits(&mut openapi), Vec::<String>::new());
    }
}
