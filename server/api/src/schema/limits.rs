//! The input limits the server enforces, written into `openapi.yaml` as schema keywords
//! (`maxLength`, `minLength`, `maxItems`, `minItems`) on the request bodies' properties, with
//! their values read from the registry of limits (`app::limits::LIMITS`) that the enforcement
//! and `GET /deployment`'s `limits` read, so the three cannot differ.
//!
//! Each entry names a request schema and a property of it. JSON Schema counts a string's length
//! in Unicode code points, as the registry's characters are, so only limits counted in
//! characters or items are listed; a limit in bytes is said in its field's prose. A
//! name the server trims is counted after trimming, so the keyword is the bound on what a
//! client means to send. A test holds that every entry lands on a property of the right kind.
//!
//! The document also carries the registry's values whole, under [`VALUES_KEY`] at its root, from
//! which the web client generates `LIMITS` for whatever must answer as a deployment does (its
//! browser tests' `GET /deployment`).

use aspen_app::limits::LIMITS;
use utoipa::openapi::extensions::ExtensionsBuilder;
use utoipa::openapi::{OpenApi, RefOr, Schema};

/// A limit on one property's value.
#[derive(Debug, Clone, Copy)]
enum Limit {
    /// A string of `min` to `max` characters.
    Chars { min: u32, max: u32 },
    /// A list of `min` to `max` items.
    Items { min: u32, max: u32 },
}

const fn chars(max: u32) -> Limit {
    Limit::Chars { min: 0, max }
}

const fn items(max: u32) -> Limit {
    Limit::Items { min: 0, max }
}

/// Every request property with a limit: schema name, property name (as on the wire), limit.
const PROPERTY_LIMITS: &[(&str, &str, Limit)] = &[
    ("UserCreateRequest", "name", chars(LIMITS.username_chars)),
    (
        "UserCreateRequest",
        "displayName",
        chars(LIMITS.display_name_chars),
    ),
    (
        "UserUpdateRequest",
        "displayName",
        chars(LIMITS.display_name_chars),
    ),
    (
        "UserCreateRequest",
        "pronouns",
        chars(LIMITS.pronouns_chars),
    ),
    (
        "UserUpdateRequest",
        "pronouns",
        chars(LIMITS.pronouns_chars),
    ),
    ("UserCreateRequest", "bio", chars(LIMITS.bio_chars)),
    ("UserUpdateRequest", "bio", chars(LIMITS.bio_chars)),
    ("CustomStatus", "text", chars(LIMITS.status_chars)),
    ("BotCreateRequest", "name", chars(LIMITS.username_chars)),
    (
        "BotCreateRequest",
        "displayName",
        chars(LIMITS.display_name_chars),
    ),
    (
        "IdentityProviderAccountRequest",
        "name",
        chars(LIMITS.username_chars),
    ),
    (
        "UserCommunityUpdateRequest",
        "nickname",
        chars(LIMITS.display_name_chars),
    ),
    (
        "CommunityCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.name_chars,
        },
    ),
    (
        "CommunityUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.name_chars,
        },
    ),
    (
        "CategoryCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.name_chars,
        },
    ),
    (
        "CategoryUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.name_chars,
        },
    ),
    ("ChannelCreateRequest", "name", chars(LIMITS.name_chars)),
    ("ChannelUpdateRequest", "name", chars(LIMITS.name_chars)),
    (
        "RoleCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.role_name_chars,
        },
    ),
    (
        "RoleUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.role_name_chars,
        },
    ),
    (
        "DeploymentRoleCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.deployment_role_name_chars,
        },
    ),
    (
        "DeploymentRoleUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.deployment_role_name_chars,
        },
    ),
    (
        "CustomEmojiCreateRequest",
        "name",
        Limit::Chars {
            min: LIMITS.custom_emoji_name_min_chars,
            max: LIMITS.custom_emoji_name_max_chars,
        },
    ),
    (
        "CustomEmojiUpdateRequest",
        "name",
        Limit::Chars {
            min: LIMITS.custom_emoji_name_min_chars,
            max: LIMITS.custom_emoji_name_max_chars,
        },
    ),
    (
        "MessageCreateRequest",
        "content",
        chars(LIMITS.message_chars),
    ),
    (
        "MessageUpdateRequest",
        "content",
        chars(LIMITS.message_chars),
    ),
    (
        "MessageCreateRequest",
        "attachments",
        items(LIMITS.message_attachments),
    ),
    (
        "ScheduledMessageCreateRequest",
        "content",
        chars(LIMITS.message_chars),
    ),
    (
        "PollCreateRequest",
        "question",
        Limit::Chars {
            min: 1,
            max: LIMITS.poll_question_chars,
        },
    ),
    (
        "PollCreateRequest",
        "options",
        Limit::Items {
            min: LIMITS.poll_min_options,
            max: LIMITS.poll_max_options,
        },
    ),
    (
        "PollOption",
        "label",
        Limit::Chars {
            min: 1,
            max: LIMITS.poll_option_chars,
        },
    ),
    (
        "WriteInRequest",
        "label",
        Limit::Chars {
            min: 1,
            max: LIMITS.poll_option_chars,
        },
    ),
    (
        "ReportCategoryCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.report_category_name_chars,
        },
    ),
    (
        "ReportCategoryUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.report_category_name_chars,
        },
    ),
    (
        "ReportCategoryCreateRequest",
        "description",
        chars(LIMITS.report_category_description_chars),
    ),
    (
        "ReportCategoryUpdateRequest",
        "description",
        chars(LIMITS.report_category_description_chars),
    ),
    (
        "MessageReportRequest",
        "explanation",
        chars(LIMITS.report_explanation_chars),
    ),
    (
        "ProfileReportRequest",
        "explanation",
        chars(LIMITS.report_explanation_chars),
    ),
    (
        "NicknameReportRequest",
        "explanation",
        chars(LIMITS.report_explanation_chars),
    ),
    (
        "AttachmentUpdateRequest",
        "description",
        chars(LIMITS.attachment_description_chars),
    ),
    (
        "AttachmentUploadInitRequest",
        "description",
        chars(LIMITS.attachment_description_chars),
    ),
    (
        "AttachmentUploadInitRequest",
        "fileName",
        chars(LIMITS.attachment_file_name_chars),
    ),
    (
        "CommunityBanRequest",
        "reason",
        chars(LIMITS.ban_reason_chars),
    ),
    ("MemberBanRequest", "reason", chars(LIMITS.ban_reason_chars)),
    ("UserBanRequest", "reason", chars(LIMITS.ban_reason_chars)),
    (
        "CommunityBulkBanRequest",
        "reason",
        chars(LIMITS.ban_reason_chars),
    ),
    (
        "DeploymentBulkBanRequest",
        "reason",
        chars(LIMITS.ban_reason_chars),
    ),
    (
        "CommunityBulkBanRequest",
        "users",
        Limit::Items {
            min: 1,
            max: LIMITS.bulk_ban_accounts,
        },
    ),
    (
        "DeploymentBulkBanRequest",
        "users",
        Limit::Items {
            min: 1,
            max: LIMITS.bulk_ban_accounts,
        },
    ),
    (
        "NewsletterPostCreateRequest",
        "subject",
        Limit::Chars {
            min: 1,
            max: LIMITS.newsletter_subject_chars,
        },
    ),
    (
        "NewsletterPostUpdateRequest",
        "subject",
        Limit::Chars {
            min: 1,
            max: LIMITS.newsletter_subject_chars,
        },
    ),
    (
        "NewsletterPostCreateRequest",
        "body",
        Limit::Chars {
            min: 1,
            max: LIMITS.newsletter_body_chars,
        },
    ),
    (
        "NewsletterPostUpdateRequest",
        "body",
        Limit::Chars {
            min: 1,
            max: LIMITS.newsletter_body_chars,
        },
    ),
    (
        "RegistrationInviteRequest",
        "note",
        chars(LIMITS.registration_invite_note_chars),
    ),
    (
        "FederatedDeploymentCreateRequest",
        "note",
        chars(LIMITS.federation_note_chars),
    ),
    (
        "FederatedDeploymentUpdateRequest",
        "note",
        chars(LIMITS.federation_note_chars),
    ),
    (
        "PasskeyCeremonyRequest",
        "name",
        chars(LIMITS.passkey_name_chars),
    ),
    (
        "PasskeyUpdateRequest",
        "name",
        chars(LIMITS.passkey_name_chars),
    ),
    (
        "DeviceLinkRequest",
        "deviceName",
        chars(LIMITS.device_name_chars),
    ),
    (
        "DeviceLinkEntryRequest",
        "deviceName",
        chars(LIMITS.device_name_chars),
    ),
    (
        "IdentityProviderCreateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.identity_provider_name_chars,
        },
    ),
    (
        "IdentityProviderUpdateRequest",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.identity_provider_name_chars,
        },
    ),
    (
        "DeploymentProfileUpdateRequest",
        "displayName",
        Limit::Chars {
            min: 1,
            max: LIMITS.deployment_display_name_chars,
        },
    ),
    (
        "ReadStatesUpdate",
        "positions",
        items(LIMITS.read_positions_per_request),
    ),
    ("CommandList", "commands", items(LIMITS.bot_commands)),
    (
        "Command",
        "parameters",
        items(LIMITS.bot_command_parameters),
    ),
    (
        "Command",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.bot_command_name_chars,
        },
    ),
    (
        "Parameter",
        "name",
        Limit::Chars {
            min: 1,
            max: LIMITS.bot_command_name_chars,
        },
    ),
];

/// Writes every limit into `openapi`'s schemas, and answers the entries that found no property
/// of their kind, which the test holds to none.
pub(crate) fn document_limits(openapi: &mut OpenApi) -> Vec<String> {
    let mut misses = Vec::new();
    let Some(components) = openapi.components.as_mut() else {
        return PROPERTY_LIMITS
            .iter()
            .map(|(schema, property, _)| format!("{schema}.{property}"))
            .collect();
    };
    for &(schema, property, limit) in PROPERTY_LIMITS {
        let target = match components.schemas.get_mut(schema) {
            Some(RefOr::T(Schema::Object(object))) => object.properties.get_mut(property),
            _ => None,
        };
        let applied = match (target, limit) {
            (Some(RefOr::T(Schema::Object(text))), Limit::Chars { min, max }) => {
                text.max_length = Some(max as usize);
                text.min_length = (min > 0).then_some(min as usize);
                true
            }
            (Some(RefOr::T(Schema::Array(list))), Limit::Items { min, max }) => {
                list.max_items = Some(max as usize);
                list.min_items = (min > 0).then_some(min as usize);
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

/// Where the document's root carries the registry's values.
pub const VALUES_KEY: &str = "x-limits";

/// Writes the registry's values into `openapi`'s root, under [`VALUES_KEY`].
pub(crate) fn document_limit_values(openapi: &mut OpenApi) {
    let values = serde_json::to_value(LIMITS).expect("the limits are plain numbers");
    let extensions = ExtensionsBuilder::new().add(VALUES_KEY, values).build();
    match openapi.extensions.as_mut() {
        Some(existing) => existing.merge(extensions),
        None => openapi.extensions = Some(extensions),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_limit_lands_on_a_property_of_its_kind() {
        let mut openapi = crate::openapi();
        assert_eq!(super::document_limits(&mut openapi), Vec::<String>::new());
    }

    /// The document carries the registry's values as `GET /deployment` answers them.
    #[test]
    fn the_document_carries_the_limits() {
        let document = serde_json::to_value(crate::openapi()).unwrap();
        assert_eq!(
            document[super::VALUES_KEY],
            serde_json::to_value(super::LIMITS).unwrap()
        );
        assert!(document[super::VALUES_KEY]["viewingChannels"].is_u64());
    }
}
