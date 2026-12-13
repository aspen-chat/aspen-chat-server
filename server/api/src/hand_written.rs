//! The request bodies written by hand, each with the reason it is not generated. Every `POST`,
//! `PUT`, and `PATCH` body is a record's request that `message_gen` generates or is listed here,
//! and the test below holds that over the OpenAPI document: a body that is neither fails, as do
//! an entry no operation takes and an entry whose name the macro also generates.
//!
//! A record that differs from the macro's model only by an option it lacks gets the option; one
//! that differs in what it means is listed here, since tying it to the macro would make every
//! change to the macro's rules a change to it.

use crate::admin::{CommunityTakedownRequest, RegistrationInviteRequest, UserBanRequest};
use crate::attachment::{AttachmentUploadInitRequest, AttachmentUploadRenewRequest};
use crate::auth::{
    LoginRequest, LogoutRequest, PasskeyCeremonyRequest, PasskeyClaimRequest,
    PasskeyCredentialRequest, ReauthenticateRequest, SecondFactorRequest, TokenRefreshRequest,
};
use crate::ban::CommunityBanRequest;
use crate::bot::{BotAddRequest, BotCreateRequest, BotOwnerRequest, BotUpdateRequest};
use crate::bot_command::InvocationRequest;
use crate::bulk_ban::{CommunityBulkBanRequest, DeploymentBulkBanRequest};
use crate::category_mute::CategoryMuteRequest;
use crate::channel_mute::ChannelMuteRequest;
use crate::deployment::DeploymentRoleOrderRequest;
use crate::deployment_document::PublishDocumentRequest;
use crate::deployment_settings::{DeploymentProfileUpdateRequest, DeploymentSettingsUpdateRequest};
use crate::device_credential::DeviceCredentialRequest;
use crate::device_link::{DeviceLinkClaimRequest, DeviceLinkEntryRequest, DeviceLinkRequest};
use crate::dm::DmCreateRequest;
use crate::email::{
    EmailAccountUpdateRequest, EmailAddressRequest, EmailVerificationRequest,
    PasswordResetCodeRequest, PasswordResetCompletionRequest, PasswordResetRequest,
};
use crate::federation::{
    AcceptKeyRequest, AssertionRequest, FederatedDeploymentCreateRequest,
    FederatedDeploymentUpdateRequest, FederatedSignInRequest, FederationUpdateRequest,
    NoticeRequest, StandingRequestBody,
};
use crate::icon::IconUploadInitRequest;
use crate::identity_provider::{
    IdentityProviderAccountRequest, IdentityProviderClaimRequest, IdentityProviderFlowRequest,
};
use crate::invite::InviteCreateRequest;
use crate::notification_setting::NotificationSettingRequest;
use crate::plugin::{AdminPluginUpdateRequest, CommunityPluginEnableRequest, PluginOrderRequest};
use crate::poll::WriteInRequest;
use crate::presence_override::PresenceOverrideRequest;
use crate::push::PushSubscriptionRequest;
use crate::read_state::{ReadStateUpdate, ReadStatesUpdate};
use crate::report::{
    MessageReportRequest, NicknameReportRequest, ProfileReportRequest, ReportCategoryOrder,
    ReportResolutionRequest,
};
use crate::role::{OwnerRequest, RoleOrderRequest};
use crate::scheduled_message::{ScheduledMessageCreateRequest, ScheduledMessageUpdateRequest};
use crate::security::{PasskeyUpdateRequest, TotpConfirmation};
use crate::user::{ChangePasswordRequest, UserPreferencesPatch};
use crate::voice::VoiceParticipantModerationRequest;
use aspen_app::bot_command::CommandList;
use aspen_wire::MergePatch;
use utoipa::ToSchema;

/// Why a request body is written by hand rather than generated from its record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The client chooses the record's id and sends it in the body, which a generated create
    /// request never carries: identity lives in the URL (Invite's `customCode`, a federated
    /// deployment's `domain`).
    IdInBody,
    /// Another way to make or change a record the macro owns, by another authority or from other
    /// inputs (a bot, a DM, an upload, a ban, a message sent later), which a change to the
    /// record's own requests must not change.
    AnotherPath,
    /// A patch of a single row or a computed view, not an entity with an id (the deployment
    /// settings, an email account, an installed plugin): built by `#[merge_patch]`.
    View,
    /// Not a record's create or patch at all: a command, a setter of a set, an order, or a map
    /// laid over another.
    NotAPatch,
}

/// One body written by hand: its schema's name, or `METHOD /path` for a body with no name.
pub struct Exception {
    pub name: String,
    pub why: Why,
    /// Whether it is built by `#[merge_patch]`, which `patch` alone can claim.
    pub merge_patch: bool,
}

/// A body that is a JSON Merge Patch, which the bound proves `#[merge_patch]` built.
fn patch<T: MergePatch + ToSchema>(why: Why) -> Exception {
    Exception {
        name: T::name().into_owned(),
        why,
        merge_patch: true,
    }
}

fn body<T: ToSchema>(why: Why) -> Exception {
    Exception {
        name: T::name().into_owned(),
        why,
        merge_patch: false,
    }
}

/// A body whose schema is written inline, known by its operation (its path without
/// `API_PREFIX`).
fn inline(method: &str, path: &str, why: Why) -> Exception {
    Exception {
        name: format!("{method} {path}"),
        why,
        merge_patch: false,
    }
}

pub fn exceptions() -> Vec<Exception> {
    use Why::*;
    vec![
        body::<InviteCreateRequest>(IdInBody),
        body::<FederatedDeploymentCreateRequest>(IdInBody),
        body::<BotCreateRequest>(AnotherPath),
        patch::<BotUpdateRequest>(AnotherPath),
        body::<BotAddRequest>(AnotherPath),
        body::<DmCreateRequest>(AnotherPath),
        body::<AttachmentUploadInitRequest>(AnotherPath),
        body::<CommunityBanRequest>(AnotherPath),
        body::<ScheduledMessageCreateRequest>(AnotherPath),
        patch::<DeploymentSettingsUpdateRequest>(View),
        patch::<DeploymentProfileUpdateRequest>(View),
        patch::<FederationUpdateRequest>(View),
        // Its record's types live in `app` and `aspen_federation_core`, beneath which
        // `aspen_wire` cannot name them, so it is no entity yet.
        patch::<FederatedDeploymentUpdateRequest>(View),
        patch::<EmailAccountUpdateRequest>(View),
        patch::<AdminPluginUpdateRequest>(View),
        patch::<ScheduledMessageUpdateRequest>(View),
        patch::<PasskeyUpdateRequest>(View),
        body::<UserPreferencesPatch>(NotAPatch),
        inline(
            "PATCH",
            "/communities/{community}/plugins/{plugin}",
            NotAPatch,
        ),
        body::<AcceptKeyRequest>(NotAPatch),
        body::<AssertionRequest>(NotAPatch),
        body::<AttachmentUploadRenewRequest>(NotAPatch),
        body::<BotOwnerRequest>(NotAPatch),
        body::<CategoryMuteRequest>(NotAPatch),
        body::<ChangePasswordRequest>(NotAPatch),
        body::<ChannelMuteRequest>(NotAPatch),
        body::<CommandList>(NotAPatch),
        body::<CommunityBulkBanRequest>(NotAPatch),
        body::<CommunityPluginEnableRequest>(NotAPatch),
        body::<CommunityTakedownRequest>(NotAPatch),
        body::<DeploymentBulkBanRequest>(NotAPatch),
        body::<DeploymentRoleOrderRequest>(NotAPatch),
        body::<DeviceCredentialRequest>(NotAPatch),
        body::<DeviceLinkClaimRequest>(NotAPatch),
        body::<DeviceLinkEntryRequest>(NotAPatch),
        body::<DeviceLinkRequest>(NotAPatch),
        body::<EmailAddressRequest>(NotAPatch),
        body::<EmailVerificationRequest>(NotAPatch),
        body::<FederatedSignInRequest>(NotAPatch),
        body::<IconUploadInitRequest>(NotAPatch),
        body::<IdentityProviderAccountRequest>(NotAPatch),
        body::<IdentityProviderClaimRequest>(NotAPatch),
        body::<IdentityProviderFlowRequest>(NotAPatch),
        body::<InvocationRequest>(NotAPatch),
        body::<LoginRequest>(NotAPatch),
        body::<LogoutRequest>(NotAPatch),
        body::<MessageReportRequest>(NotAPatch),
        body::<NicknameReportRequest>(NotAPatch),
        body::<NoticeRequest>(NotAPatch),
        body::<NotificationSettingRequest>(NotAPatch),
        body::<OwnerRequest>(NotAPatch),
        body::<PasskeyCeremonyRequest>(NotAPatch),
        body::<PasskeyClaimRequest>(NotAPatch),
        body::<PasskeyCredentialRequest>(NotAPatch),
        body::<PasswordResetCodeRequest>(NotAPatch),
        body::<PasswordResetCompletionRequest>(NotAPatch),
        body::<PasswordResetRequest>(NotAPatch),
        body::<PluginOrderRequest>(NotAPatch),
        body::<PresenceOverrideRequest>(NotAPatch),
        body::<ProfileReportRequest>(NotAPatch),
        body::<PublishDocumentRequest>(NotAPatch),
        body::<PushSubscriptionRequest>(NotAPatch),
        body::<ReadStateUpdate>(NotAPatch),
        body::<ReadStatesUpdate>(NotAPatch),
        body::<ReauthenticateRequest>(NotAPatch),
        body::<RegistrationInviteRequest>(NotAPatch),
        body::<ReportCategoryOrder>(NotAPatch),
        body::<ReportResolutionRequest>(NotAPatch),
        body::<RoleOrderRequest>(NotAPatch),
        body::<SecondFactorRequest>(NotAPatch),
        body::<StandingRequestBody>(NotAPatch),
        body::<TokenRefreshRequest>(NotAPatch),
        body::<TotpConfirmation>(NotAPatch),
        body::<UserBanRequest>(NotAPatch),
        body::<VoiceParticipantModerationRequest>(NotAPatch),
        body::<WriteInRequest>(NotAPatch),
    ]
}

/// The operations outside `/admin` whose bodies only this deployment's own clients send, as
/// `(METHOD, path without API_PREFIX)`, which refuse fields they do not know. Every operation
/// under `/admin` does too, and every other one takes what it does not know, since other
/// versions' and deployments' clients call the API.
pub const OWN_CLIENTS: &[(&str, &str)] = &[
    ("POST", "/auth/assertions"),
    ("PATCH", "/bots/{bot}"),
    ("PUT", "/bots/{bot}/transfer"),
    ("PATCH", "/deployment"),
    ("PUT", "/deployment/documents/{document}"),
    ("POST", "/users/@me/bots"),
    ("PUT", "/users/{user}/email/address"),
    ("POST", "/users/{user}/email/verification"),
    ("POST", "/voice-servers"),
    ("PATCH", "/voice-servers/{server}"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::API_PREFIX;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    /// A request body of the OpenAPI document, by its operation.
    struct Body {
        method: String,
        path: String,
        /// Its schema's name, or `METHOD /path` when it is written inline.
        name: String,
        refuses_unknown: bool,
    }

    fn bodies() -> Vec<Body> {
        let document = serde_json::to_value(crate::openapi()).unwrap();
        let schemas = &document["components"]["schemas"];
        let mut bodies = Vec::new();
        for (path, operations) in document["paths"].as_object().unwrap() {
            let path = path.strip_prefix(API_PREFIX).unwrap_or(path);
            for method in ["post", "put", "patch"] {
                let Some(content) = operations[method]["requestBody"]["content"].as_object() else {
                    continue;
                };
                let method = method.to_uppercase();
                for media in content.values() {
                    let schema = &media["schema"];
                    let (name, resolved) = match schema["$ref"].as_str() {
                        Some(reference) => {
                            let name = reference.rsplit('/').next().unwrap().to_string();
                            let resolved = schemas[&name].clone();
                            (name, resolved)
                        }
                        None => (format!("{method} {path}"), schema.clone()),
                    };
                    bodies.push(Body {
                        method: method.clone(),
                        path: path.to_string(),
                        name,
                        refuses_unknown: resolved["additionalProperties"] == Value::Bool(false),
                    });
                }
            }
        }
        bodies
    }

    #[test]
    fn every_body_is_generated_or_says_why_not() {
        let generated: BTreeSet<String> = aspen_wire::message_enum::request::names()
            .into_iter()
            .collect();
        let exceptions: BTreeMap<String, Exception> = exceptions()
            .into_iter()
            .map(|exception| (exception.name.clone(), exception))
            .collect();
        let bodies = bodies();
        let mut failures = Vec::new();
        for body in &bodies {
            let operation = format!("{} {}", body.method, body.path);
            match (generated.contains(&body.name), exceptions.get(&body.name)) {
                (true, _) => {}
                (false, None) => failures.push(format!(
                    "{operation} takes {}, which message_gen does not generate: make its record an \
                     entity of message_enum.rs, or list it in api::hand_written with its reason",
                    body.name
                )),
                (false, Some(exception)) => {
                    if body.method == "PATCH"
                        && !exception.merge_patch
                        && exception.why != Why::NotAPatch
                    {
                        failures.push(format!(
                            "{operation} patches with {}, which #[merge_patch] does not build",
                            body.name
                        ));
                    }
                }
            }
        }
        let taken: BTreeSet<&str> = bodies.iter().map(|body| body.name.as_str()).collect();
        for exception in exceptions.values() {
            if !taken.contains(exception.name.as_str()) {
                failures.push(format!(
                    "{} is listed in api::hand_written, but no operation takes it",
                    exception.name
                ));
            }
            if generated.contains(&exception.name) {
                failures.push(format!(
                    "{} is listed in api::hand_written, but message_gen generates it",
                    exception.name
                ));
            }
            if exception.why == Why::View && !exception.merge_patch {
                failures.push(format!(
                    "{} is a view's patch, which #[merge_patch] builds (patch::<T>)",
                    exception.name
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn unknown_fields_are_refused_by_the_own_clients_alone() {
        let own: BTreeSet<(&str, &str)> = OWN_CLIENTS.iter().copied().collect();
        let bodies = bodies();
        let mut failures = Vec::new();
        for body in &bodies {
            let operation = (body.method.as_str(), body.path.as_str());
            let own_clients = body.path.starts_with("/admin/") || own.contains(&operation);
            if body.refuses_unknown != own_clients {
                failures.push(format!(
                    "{} {} takes {}, which {} unknown fields, though {}",
                    body.method,
                    body.path,
                    body.name,
                    if body.refuses_unknown {
                        "refuses"
                    } else {
                        "takes"
                    },
                    if own_clients {
                        "only this deployment's own clients send it"
                    } else {
                        "any client may send it (api::hand_written::OWN_CLIENTS)"
                    },
                ));
            }
        }
        let operations: BTreeSet<(&str, &str)> = bodies
            .iter()
            .map(|body| (body.method.as_str(), body.path.as_str()))
            .collect();
        for operation in &own {
            if !operations.contains(operation) {
                failures.push(format!(
                    "{operation:?} is in api::hand_written::OWN_CLIENTS, but takes no body"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
