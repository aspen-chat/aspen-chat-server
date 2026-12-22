//! The deployment's settings (`app::deployment_settings`): how it presents itself at
//! `/deployment`, read by anyone, since the sign-in screen shows it before anyone has signed in,
//! and the policies its administrators set at `/admin/settings`. Changing either takes Manage
//! deployment settings. The federation gates are changed at `/admin/federation`
//! (`api::federation`).

use crate::admin::AdminUser;
use crate::error::{ApiResult, Problem};
use crate::extract::Json;
use crate::icon::{Icon, icon_to_api};
use crate::{TAG_ADMIN, TAG_DEPLOYMENT};
use aspen_app::IconId;
use aspen_app::context::GlobalServerContext;
use aspen_app::deployment::DeploymentPermission;
use aspen_app::deployment_settings::{self, SettingsChange, WithIcon};
use aspen_wire::limits::{LIMITS, Limits};
use aspen_wire::merge_patch;
use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;

/// How the deployment presents itself.
#[aspen_wire::sent]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentProfile {
    /// What the deployment calls itself; `null` when it has not said.
    pub display_name: Option<String>,
    /// Its picture; `null` when it has none.
    pub icon: Option<Icon>,
    /// Where it is, its web client and API alike (`public_url`), which links and QR codes for
    /// invites and signing in name.
    pub web_client_url: String,
    /// What it does with email, which registration and the account settings offer. Absent
    /// from a deployment that predates it, which sends no mail.
    #[schema(required = false)]
    pub email: EmailPolicy,
    /// Its channels' mana, which a channel's settings may lower but not exceed. Absent from a
    /// deployment that predates it, which has none.
    // See `app::mana`.
    #[schema(required = false)]
    pub mana: ManaPolicy,
    /// The limits on what its requests may carry, which clients hold forms and uploads to.
    pub limits: Limits,
    /// Where any icon's picture is read from, without a session: an RFC 6570 URI template whose
    /// one variable, `id`, is the icon's id (`https://media.example.org/icons/{id}`). A record
    /// naming an icon by id (a user's, a community's, an emoji's) is shown with no read of the
    /// icon; `GET /icons/{icon}` tells its media type.
    pub icon_url_template: String,
}

/// What a deployment's channels' mana may be.
// See `app::mana`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManaPolicy {
    /// The most any channel recharges a second, and what one that sets none recharges.
    pub max_recharge: u32,
    /// The most a channel holds where it sets none, and the most it may set.
    pub max: u32,
    /// What an attachment costs, in the mana a glyph costs.
    pub attachment_cost: u32,
}

/// What a deployment does with email.
// See `app::email`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailPolicy {
    /// Whether it sends mail at all. Without it, accounts have no address and nothing below
    /// applies.
    pub available: bool,
    /// Whether registering takes an address.
    pub required: bool,
    /// Whether an address must be verified before the account may use the deployment.
    pub verification_required: bool,
    /// Whether it has a newsletter to subscribe to.
    pub newsletter: bool,
}

impl EmailPolicy {
    pub fn new(
        state: &GlobalServerContext,
        settings: &deployment_settings::DeploymentSettings,
    ) -> Self {
        let available = aspen_app::email::available(state);
        Self {
            available,
            required: available && settings.email_required,
            verification_required: available && settings.email_verification_required,
            newsletter: available && settings.newsletter_enabled,
        }
    }
}

impl DeploymentProfile {
    pub fn new(state: &GlobalServerContext, read: &WithIcon) -> Self {
        Self {
            email: EmailPolicy::new(state, &read.settings),
            mana: ManaPolicy {
                max_recharge: read.settings.mana_max_recharge,
                max: read.settings.mana_max,
                attachment_cost: read.settings.mana_attachment_cost,
            },
            display_name: read.settings.display_name.clone(),
            icon: read.icon.clone().map(|icon| icon_to_api(state, icon)),
            web_client_url: state.config.public_url.clone(),
            limits: LIMITS,
            icon_url_template: aspen_app::icon::url_template(&state.media_store),
        }
    }
}

/// A change to how the deployment presents itself. An absent field is unchanged; `null` clears
/// it.
#[merge_patch]
#[derive(Debug)]
pub struct DeploymentProfileUpdateRequest {
    /// Trimmed, from 1 to 64 characters. It is also what the deployment's system account and
    /// the authenticator apps and passkey prompts of its users call it; without one, they say
    /// "Aspen".
    pub display_name: Option<String>,
    /// An icon whose upload is confirmed (`POST /icons`).
    pub icon: Option<IconId>,
}

impl From<DeploymentProfileUpdateRequest> for SettingsChange {
    fn from(request: DeploymentProfileUpdateRequest) -> Self {
        Self {
            display_name: request.display_name,
            icon: request.icon,
            ..Self::default()
        }
    }
}

/// How the deployment presents itself: its display name and icon. Unauthenticated, and needs no
/// device credential: the sign-in screen shows it before anything else, and it is answered from
/// the server's own copy of the settings.
#[utoipa::path(
    get,
    path = "/deployment",
    tag = TAG_DEPLOYMENT,
    responses(
        (status = OK, body = DeploymentProfile),
    )
)]
pub async fn get_deployment_profile(
    State(state): State<GlobalServerContext>,
) -> Json<DeploymentProfile> {
    Json(DeploymentProfile::new(&state, &state.settings.profile()))
}

/// Changes the deployment's display name or icon. Takes Manage deployment settings.
#[utoipa::path(
    patch,
    path = "/deployment",
    tag = TAG_DEPLOYMENT,
    request_body = DeploymentProfileUpdateRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = DeploymentProfile),
        (status = BAD_REQUEST, description = "A display name that is blank or too long, or an icon whose upload is not confirmed", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired`, or `forbidden` without Manage deployment settings", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_deployment_profile(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Json(request): Json<DeploymentProfileUpdateRequest>,
) -> ApiResult<Json<DeploymentProfile>> {
    let read = deployment_settings::update_as(&state, &access, request.into()).await?;
    Ok(Json(DeploymentProfile::new(&state, &read)))
}

/// The policies the deployment's administrators set.
#[aspen_wire::sent]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentSettings {
    /// Whether creating an account takes a registration invite.
    pub registration_invite_required: bool,
    /// Whether every person's account must have a second factor. A session of an account
    /// without one may only add one, or sign out, until it does.
    pub require_two_factor: bool,
    /// Whether people may make bots. Bots already made keep working either way.
    pub bots_enabled: bool,
    /// The most bots one person may own.
    pub bots_max_per_user: u32,
    /// How many members a community gains before it is large: its everyone role loses Mention
    /// everyone, its channels notify of tags rather than every message unless members choose
    /// otherwise, and its default channel announces both, tagging everyone. With 0 no
    /// community crosses it, and every community's channels notify of tags.
    pub large_community_members: u32,
    /// The most custom emoji one community may hold.
    pub custom_emoji_limit: u32,
    /// How many GiB one person may upload, attachments and pictures together, in any 24 hours;
    /// 0 sets no limit.
    pub upload_quota_gib: u32,
    /// The most mana any channel recharges a second, and the rate of a channel that sets none
    /// of its own.
    pub mana_max_recharge: u32,
    /// The most mana a channel holds where it sets none of its own, and the most it may set;
    /// a group DM's.
    pub mana_max: u32,
    /// What an attachment costs, in the mana a glyph costs.
    pub mana_attachment_cost: u32,
    /// How many days the files of deleted messages, and their link previews' pictures, are
    /// kept for reviewing reports, and as long after any report case about them closes; 0
    /// keeps them for good.
    pub evidence_retention_days: u32,
    /// Whether people may offer files to one another in calls. Off, no one may, whatever a
    /// channel's permissions say.
    pub file_transfers: bool,
    /// Whether registering takes an email address.
    pub email_required: bool,
    /// Whether an account must verify its email address before using the deployment. A
    /// session of an account whose address is not verified may only verify, change, or resend
    /// it, or sign out, until it does.
    pub email_verification_required: bool,
    /// Whether the deployment has a newsletter its users may subscribe to.
    pub newsletter_enabled: bool,
    /// Whether this server can send mail (`[email]` in `aspen.toml`), without which the three
    /// above cannot be turned on.
    pub email_available: bool,
    /// How many MiB of NATS's memory the events of the last minute may take, at least 16;
    /// `null` sizes their stream to what NATS has. `GET /admin/fleet` gives the size in use.
    pub event_stream_mib: Option<u32>,
    /// The same for the voice servers' reports not yet applied.
    pub voice_report_stream_mib: Option<u32>,
}

impl DeploymentSettings {
    fn new(
        state: &GlobalServerContext,
        settings: &deployment_settings::DeploymentSettings,
    ) -> Self {
        Self {
            registration_invite_required: settings.registration_invite_required,
            require_two_factor: settings.require_two_factor,
            bots_enabled: settings.bots_enabled,
            bots_max_per_user: settings.bots_max_per_user,
            large_community_members: settings.large_community_members,
            custom_emoji_limit: settings.custom_emoji_limit,
            upload_quota_gib: settings.upload_quota_gib,
            mana_max_recharge: settings.mana_max_recharge,
            mana_max: settings.mana_max,
            mana_attachment_cost: settings.mana_attachment_cost,
            evidence_retention_days: settings.evidence_retention_days,
            file_transfers: settings.file_transfers,
            email_required: settings.email_required,
            email_verification_required: settings.email_verification_required,
            newsletter_enabled: settings.newsletter_enabled,
            email_available: aspen_app::email::available(state),
            event_stream_mib: settings.event_stream_mib,
            voice_report_stream_mib: settings.voice_report_stream_mib,
        }
    }
}

/// A change to the deployment's policies. An absent field is unchanged.
#[merge_patch]
#[derive(Debug)]
pub struct DeploymentSettingsUpdateRequest {
    /// Whether creating an account takes a registration invite.
    pub registration_invite_required: bool,
    /// Whether every person's account must have a second factor.
    pub require_two_factor: bool,
    /// Whether people may make bots. Bots already made keep working either way.
    pub bots_enabled: bool,
    /// The most bots one person may own; at most 2147483647, as are the other counts.
    pub bots_max_per_user: u32,
    /// How many members a community gains before it is large; 0 for none ever to be.
    pub large_community_members: u32,
    /// The most custom emoji one community may hold.
    pub custom_emoji_limit: u32,
    /// How many GiB one person may upload in any 24 hours; 0 sets no limit.
    pub upload_quota_gib: u32,
    /// The most mana any channel recharges a second, and the rate of a channel that sets none;
    /// at least 1. Channels set above it recharge at it.
    pub mana_max_recharge: u32,
    /// The most mana a channel holds where it sets none, and the most it may set; at least 1.
    /// Channels set above it hold it.
    pub mana_max: u32,
    /// What an attachment costs, in the mana a glyph costs.
    pub mana_attachment_cost: u32,
    /// How many days the files of deleted messages are kept for reviewing reports, and as long
    /// after any report case about them closes; 0 keeps them for good.
    pub evidence_retention_days: u32,
    /// Whether people may offer files to one another in calls.
    pub file_transfers: bool,
    /// Whether registering takes an email address; refused where this server sends no mail.
    pub email_required: bool,
    /// Whether an account must verify its email address before using the deployment; refused
    /// where this server sends no mail.
    pub email_verification_required: bool,
    /// Whether the deployment has a newsletter its users may subscribe to; refused where this
    /// server sends no mail.
    pub newsletter_enabled: bool,
    /// At least 16, and no more than NATS has memory for, or the change is refused with
    /// `validation`; `null` for automatic. The stream is that size before this answers, and
    /// one made smaller lets its oldest events go at once.
    pub event_stream_mib: Option<u32>,
    /// As `eventStreamMib`.
    pub voice_report_stream_mib: Option<u32>,
}

impl From<DeploymentSettingsUpdateRequest> for SettingsChange {
    fn from(request: DeploymentSettingsUpdateRequest) -> Self {
        Self {
            registration_invite_required: request.registration_invite_required,
            require_two_factor: request.require_two_factor,
            bots_enabled: request.bots_enabled,
            bots_max_per_user: request.bots_max_per_user,
            large_community_members: request.large_community_members,
            custom_emoji_limit: request.custom_emoji_limit,
            upload_quota_gib: request.upload_quota_gib,
            mana_max_recharge: request.mana_max_recharge,
            mana_max: request.mana_max,
            mana_attachment_cost: request.mana_attachment_cost,
            evidence_retention_days: request.evidence_retention_days,
            file_transfers: request.file_transfers,
            email_required: request.email_required,
            email_verification_required: request.email_verification_required,
            newsletter_enabled: request.newsletter_enabled,
            event_stream_mib: request.event_stream_mib,
            voice_report_stream_mib: request.voice_report_stream_mib,
            ..Self::default()
        }
    }
}

/// The deployment's policies. Takes Manage deployment settings.
#[utoipa::path(
    get,
    path = "/admin/settings",
    tag = TAG_ADMIN,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = DeploymentSettings),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired`, or `forbidden` without Manage deployment settings", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_settings(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
) -> ApiResult<Json<DeploymentSettings>> {
    access.require(DeploymentPermission::ManageDeploymentSettings)?;
    let settings = deployment_settings::read(&state).await?;
    Ok(Json(DeploymentSettings::new(&state, &settings)))
}

/// Changes the deployment's policies, for every server at once. Turning on two factors closes
/// the event streams of accounts without one, and requiring verified email addresses those of
/// accounts whose address is not; turning file transfers on or off brings every call in line.
/// Takes Manage deployment settings.
#[utoipa::path(
    patch,
    path = "/admin/settings",
    tag = TAG_ADMIN,
    request_body = DeploymentSettingsUpdateRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = DeploymentSettings),
        (status = BAD_REQUEST, description = "A count too large, or an email setting turned on where this server sends no mail", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired`, or `forbidden` without Manage deployment settings", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_settings(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Json(request): Json<DeploymentSettingsUpdateRequest>,
) -> ApiResult<Json<DeploymentSettings>> {
    let read = deployment_settings::update_as(&state, &access, request.into()).await?;
    Ok(Json(DeploymentSettings::new(&state, &read.settings)))
}
