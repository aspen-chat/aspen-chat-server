//! The deployment's own roles (`app::deployment_role`), under `/admin`: what they allow, who
//! holds them, and the moderation log (`app::moderation_log`). Managing roles takes Manage
//! deployment roles and reaches only roles and people ranked below the caller's highest role.

use crate::admin::AdminUser;
use crate::error::{ApiResult, Problem};
use crate::extract::{Created, Json, NoContent, Path, Query};
use crate::include::{Listed, Page};
use crate::message_enum::DeploymentRole;
use crate::message_enum::request::{DeploymentRoleCreateRequest, DeploymentRoleUpdateRequest};
use crate::{API_PREFIX, TAG_ADMIN};
use aspen_app::context::GlobalServerContext;
use aspen_app::deployment::{DeploymentPermission, from_names};
use aspen_app::file_transfer::{FileTransferMode, FileTransferOutcome};
use aspen_app::{self as app, ChannelId, CommunityId, DeploymentRoleId, UserId};
use axum::extract::State;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

pub type DeploymentRoleList = Listed<DeploymentRole>;
pub type ModerationEntryPage = Page<ModerationEntry>;
pub type FileOfferEntryPage = Page<FileOfferEntry>;
pub type ChannelPage = Page<crate::message_enum::Channel>;

/// The deployment's roles, lowest first. Anyone with a deployment permission may read them.
#[utoipa::path(
    get,
    path = "/admin/roles",
    tag = TAG_ADMIN,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = DeploymentRoleList),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_deployment_roles(
    State(state): State<GlobalServerContext>,
    _admin: AdminUser,
) -> ApiResult<Json<DeploymentRoleList>> {
    Ok(Json(
        app::deployment_role::read_roles(&state)
            .await?
            .into_iter()
            .map(DeploymentRole::from)
            .collect(),
    ))
}

/// Makes a deployment role, placed lowest. Takes Manage deployment roles; only permissions the
/// caller holds may be given.
#[utoipa::path(
    post,
    path = "/admin/roles",
    tag = TAG_ADMIN,
    request_body = DeploymentRoleCreateRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, body = DeploymentRole, headers(("Location" = String, description = "URL of the new role"))),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn create_deployment_role(
    State(state): State<GlobalServerContext>,
    AdminUser(session, _access): AdminUser,
    Json(request): Json<DeploymentRoleCreateRequest>,
) -> ApiResult<Created<DeploymentRole>> {
    let role = app::deployment_role::create_role(
        &state,
        session.user.id,
        &request.name,
        from_names(&request.permissions),
        request.hue,
    )
    .await?;
    Ok(Created::new(
        format!("{API_PREFIX}/admin/roles/{}", role.id.0),
        DeploymentRole::from(role),
    ))
}

/// Renames a deployment role below the caller's highest, or changes its permissions or hue;
/// every permission given or taken must be one the caller holds. A hue changed reaches its
/// holders' `nameHue`, announced as an update of each.
#[utoipa::path(
    patch,
    path = "/admin/roles/{role}",
    tag = TAG_ADMIN,
    params(("role" = DeploymentRoleId, Path)),
    request_body = DeploymentRoleUpdateRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = DeploymentRole),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_deployment_role(
    State(state): State<GlobalServerContext>,
    AdminUser(session, _access): AdminUser,
    Path(role): Path<DeploymentRoleId>,
    Json(request): Json<DeploymentRoleUpdateRequest>,
) -> ApiResult<Json<DeploymentRole>> {
    let role = app::deployment_role::update_role(
        &state,
        session.user.id,
        role,
        request.name.as_deref(),
        request.permissions.as_deref().map(from_names),
        request.hue,
    )
    .await?;
    Ok(Json(DeploymentRole::from(role)))
}

/// Deletes a deployment role below the caller's highest; its holders lose what it allowed.
#[utoipa::path(
    delete,
    path = "/admin/roles/{role}",
    tag = TAG_ADMIN,
    params(("role" = DeploymentRoleId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn delete_deployment_role(
    State(state): State<GlobalServerContext>,
    AdminUser(session, _access): AdminUser,
    Path(role): Path<DeploymentRoleId>,
) -> ApiResult<NoContent> {
    app::deployment_role::delete_role(&state, session.user.id, role).await?;
    Ok(NoContent)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentRoleOrderRequest {
    /// Every role ranked below the caller's highest, lowest first.
    pub roles: Vec<DeploymentRoleId>,
}

/// Reorders the deployment roles below the caller's highest. Returns every role, lowest first.
#[utoipa::path(
    put,
    path = "/admin/role-order",
    tag = TAG_ADMIN,
    request_body = DeploymentRoleOrderRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = DeploymentRoleList),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn reorder_deployment_roles(
    State(state): State<GlobalServerContext>,
    AdminUser(session, _access): AdminUser,
    Json(request): Json<DeploymentRoleOrderRequest>,
) -> ApiResult<Json<DeploymentRoleList>> {
    Ok(Json(
        app::deployment_role::reorder_roles(&state, session.user.id, &request.roles)
            .await?
            .into_iter()
            .map(DeploymentRole::from)
            .collect(),
    ))
}

/// Gives someone a deployment role below the caller's highest, allowing only permissions the
/// caller holds: `201` when it is new to them, `200` when they held it. They must rank below the
/// caller, unless they are the caller.
#[utoipa::path(
    put,
    path = "/admin/users/{user}/roles/{role}",
    tag = TAG_ADMIN,
    params(("user" = UserId, Path), ("role" = DeploymentRoleId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Given"),
        (status = OK, description = "Already held"),
        (status = BAD_REQUEST, description = "`validation`: the user is a bot or from another deployment, which hold no deployment roles", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn add_user_deployment_role(
    State(state): State<GlobalServerContext>,
    AdminUser(session, _access): AdminUser,
    Path((user, role)): Path<(UserId, DeploymentRoleId)>,
) -> ApiResult<StatusCode> {
    let added =
        app::deployment_role::set_user_role(&state, session.user.id, user, role, true).await?;
    Ok(if added {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    })
}

/// Takes a deployment role from someone below the caller, which, unlike giving it, takes none of
/// its permissions.
#[utoipa::path(
    delete,
    path = "/admin/users/{user}/roles/{role}",
    tag = TAG_ADMIN,
    params(("user" = UserId, Path), ("role" = DeploymentRoleId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn remove_user_deployment_role(
    State(state): State<GlobalServerContext>,
    AdminUser(session, _access): AdminUser,
    Path((user, role)): Path<(UserId, DeploymentRoleId)>,
) -> ApiResult<NoContent> {
    app::deployment_role::set_user_role(&state, session.user.id, user, role, false).await?;
    Ok(NoContent)
}

/// One use of Moderate any community.
#[aspen_wire::sent]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModerationEntry {
    /// The entry's id, a UUIDv7, so ids order entries by when they were made.
    pub id: uuid::Uuid,
    /// The account that did it; `null` for an operator's command from the terminal, which no
    /// account takes, and once the account's record is gone.
    pub actor: Option<UserId>,
    /// Who did it: the account `actor` names, an operator from the terminal, or an account
    /// since gone. A deployment of a version without it leaves it out.
    #[schema(required = false)]
    pub actor_kind: app::moderation_log::ActorKind,
    /// What they did: `readDm`, `deleteMessage`, `removeAttachment`,
    /// `removeReaction`, `removeMember`, `renameChannel`, `deleteChannel`, `renameCommunity`,
    /// `deleteCommunity`, or `removeWriteIn`.
    pub action: String,
    /// The community it was done in; `null` for something outside any community, as a DM.
    pub community: Option<CommunityId>,
    /// The channel it was done in; `null` for something done to no channel.
    pub channel: Option<ChannelId>,
    /// What else it was done to: a message, a user, an attachment, a reaction.
    pub subject: Option<String>,
    /// When it was done.
    pub at: DateTime<Utc>,
    /// What the ids above name, as they stand now.
    pub details: app::moderation_log::ModerationDetails,
}

impl From<app::moderation_log::ModerationEntry> for ModerationEntry {
    fn from(e: app::moderation_log::ModerationEntry) -> Self {
        Self {
            id: e.id,
            actor: e.actor,
            actor_kind: e.actor_kind,
            action: e.action,
            community: e.community,
            channel: e.channel,
            subject: e.subject,
            at: e.at,
            details: e.details,
        }
    }
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ModerationLogQuery {
    /// Continue after the page whose `nextCursor` this is.
    pub cursor: Option<String>,
    /// How many to return, at most 100; 50 when absent.
    pub limit: Option<u32>,
}

/// The moderation log, newest first, a page at a time. `nextCursor` is the `cursor` of the
/// page after this one, and `null` on the last; a page may hold fewer than `limit` and not be
/// the last. Anyone who may view the dashboard may read it, so moderators answer to the
/// deployment's other administrators.
#[utoipa::path(
    get,
    path = "/admin/moderation-log",
    tag = TAG_ADMIN,
    params(ModerationLogQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = ModerationEntryPage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_moderation_log(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Query(query): Query<ModerationLogQuery>,
) -> ApiResult<Json<ModerationEntryPage>> {
    access.require(DeploymentPermission::ViewDashboard)?;
    let page = app::moderation_log::read_moderation_log(
        &state,
        query.cursor.as_deref(),
        i64::from(query.limit.unwrap_or(50)),
    )
    .await?;
    Ok(Json(Page::new(
        page.items.into_iter().map(ModerationEntry::from).collect(),
        page.next_cursor,
    )))
}

/// A file offered in a call, as the deployment's record of transfers keeps it: never its
/// contents, which never reach the server.
#[aspen_wire::sent]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileOfferEntry {
    /// The offer's id, as its voice server named it, time-ordered.
    pub id: uuid::Uuid,
    /// The call's channel; `null` once it is gone.
    pub channel: Option<ChannelId>,
    /// Who offered it; `null` once their account is gone.
    pub sender: Option<UserId>,
    /// The file's name, as the sender gave it.
    pub file_name: String,
    /// In bytes, as the sender stated it.
    pub file_size: i64,
    /// Whether the sender let receivers connect to them directly.
    pub allow_direct: bool,
    /// How long the offer could be accepted, in seconds.
    pub valid_for_seconds: i32,
    /// When it was offered.
    pub offered_at: DateTime<Utc>,
    /// Everyone who accepted it, in the order they did; someone who accepted again after a
    /// transfer stopped appears again.
    pub transfers: Vec<FileTransferEntry>,
}

#[aspen_wire::sent]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferEntry {
    /// `null` once their account is gone.
    pub receiver: Option<UserId>,
    /// How the file was to travel, as the receiver chose: straight between the two devices where
    /// it could (`directPreferred`), or only through the voice server's relay (`relayOnly`).
    pub mode: FileTransferMode,
    /// When the receiver accepted it.
    pub started_at: DateTime<Utc>,
    /// `null` while it is under way, or when its end was never reported.
    pub ended_at: Option<DateTime<Utc>>,
    /// How it ended; `null` while it is under way, or when its end was never reported.
    pub outcome: Option<FileTransferOutcome>,
    /// Which side ended it.
    pub ended_by: Option<UserId>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FileTransferLogQuery {
    /// Continue after the page whose `nextCursor` this is, read with the same `filter[user]`.
    pub cursor: Option<String>,
    /// Only offers this user made or received.
    #[serde(rename = "filter[user]")]
    #[param(rename = "filter[user]")]
    pub user: Option<UserId>,
    /// How many offers to return, at most 100; 50 when absent.
    pub limit: Option<u32>,
}

/// The record of files offered in calls and who received them, newest offer first, a page at a
/// time. `nextCursor` is the `cursor` of the page after this one, and `null` on the last; a
/// page may hold fewer than `limit` and not be the last. It tells who sent what to whom in
/// private calls, so it takes Moderate any community.
#[utoipa::path(
    get,
    path = "/admin/file-transfers",
    tag = TAG_ADMIN,
    params(FileTransferLogQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = FileOfferEntryPage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_file_transfer_log(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Query(query): Query<FileTransferLogQuery>,
) -> ApiResult<Json<FileOfferEntryPage>> {
    access.require(DeploymentPermission::ModerateCommunities)?;
    let page = app::file_transfer::read_log(
        &state,
        query.cursor.as_deref(),
        query.user,
        i64::from(query.limit.unwrap_or(50)),
    )
    .await?;
    Ok(Json(Page::new(
        page.items
            .into_iter()
            .map(|(offer, transfers)| FileOfferEntry {
                id: offer.id,
                channel: offer.channel,
                sender: offer.sender,
                file_name: offer.file_name,
                file_size: offer.file_size,
                allow_direct: offer.allow_direct,
                valid_for_seconds: offer.valid_for_seconds,
                offered_at: offer.offered_at,
                transfers: transfers
                    .into_iter()
                    .map(|t| FileTransferEntry {
                        receiver: t.receiver,
                        mode: t.mode,
                        started_at: t.started_at,
                        ended_at: t.ended_at,
                        outcome: t.outcome,
                        ended_by: t.ended_by,
                    })
                    .collect(),
            })
            .collect(),
        page.next_cursor,
    )))
}

/// Someone's DMs and group DMs, the most recently active first, a page at a time, for a
/// deployment moderator to open. `nextCursor` is the `cursor` of the page after this one, and
/// `null` on the last; a page may hold fewer than `limit` and not be the last. Takes Moderate
/// any community; listing them, and reading any of them, is written to the moderation log.
#[utoipa::path(
    get,
    path = "/admin/users/{user}/dms",
    tag = TAG_ADMIN,
    params(("user" = UserId, Path), crate::dm::DmPageQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = ChannelPage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired` or `forbidden`", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_user_dms(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Path(user): Path<UserId>,
    crate::extract::Query(page): crate::extract::Query<crate::dm::DmPageQuery>,
) -> ApiResult<Json<ChannelPage>> {
    let page =
        app::dm::list_dms_moderating(&state, &access, user, page.cursor.as_deref(), page.limit())
            .await?;
    Ok(Json(Page::new(
        page.items
            .into_iter()
            .map(|(dm, recipients)| app::channel::record(&dm, recipients))
            .collect(),
        page.next_cursor,
    )))
}
