//! Bulk bans (`app::bulk_ban`): reading whom a window of join times picks, and banning the
//! accounts kept of them in one go, from a community (Ban members) or from the deployment (Ban
//! users), by a job that bans each as a ban of one person would.

use crate::admin::AdminUser;
use crate::auth::SessionUser;
use crate::error::{ApiResult, Problem};
use crate::extract::{Json, Path, Query};
use crate::include::{IncludeSet, Included};
use crate::message_enum::User;
use crate::{API_PREFIX, TAG_ADMIN, TAG_BANS};
use aspen_app::bulk_ban::{BulkBanRequest, Window};
use aspen_app::context::GlobalServerContext;
use aspen_app::cursor::Paged;
use aspen_app::{self as app, BulkBanId, CommunityId, UserId};
use aspen_wire::bulk_ban::{BulkBan, BulkBanCandidate};
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::LOCATION;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// Relationships a bulk ban's preview can sideload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum BulkBanInclude {
    /// The accounts of the page, as `included.users`.
    Users,
}

/// A window of join times and a page of whom it picks.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BulkBanCandidatesQuery {
    /// The window's first instant: those who joined at or after it.
    pub from: DateTime<Utc>,
    /// The instant the window ends, those who joined before it; absent for until now. It must
    /// be after `from`.
    pub until: Option<DateTime<Utc>>,
    /// Continue after the page whose `nextCursor` this is, read with the same window.
    pub cursor: Option<String>,
    /// Related records to return alongside the page, comma separated.
    #[serde(default)]
    #[param(value_type = Option<Vec<BulkBanInclude>>, style = Form, explode = false)]
    pub include: IncludeSet<BulkBanInclude>,
}

impl BulkBanCandidatesQuery {
    fn window(&self) -> Window {
        Window {
            from: self.from,
            until: self.until,
        }
    }
}

/// A page of whom a bulk ban's window picks, earliest first, each with the reason a ban by the
/// caller would pass over them, if one would. `nextCursor` is the `cursor` of the page after,
/// and `null` on the last.
#[aspen_wire::sent]
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BulkBanCandidatePage {
    /// The accounts the window picks on this page, earliest joined first.
    pub data: Vec<BulkBanCandidate>,
    /// The records `include` asked for: the page's accounts as `users`.
    pub included: Included,
    /// The `cursor` of the page after; `null` on the last.
    pub next_cursor: Option<String>,
    /// The most accounts one bulk ban may name.
    // `app::bulk_ban::MAX_ACCOUNTS`.
    pub max_accounts: u32,
}

async fn candidate_page(
    state: &GlobalServerContext,
    viewer: UserId,
    page: Paged<BulkBanCandidate>,
    include: &IncludeSet<BulkBanInclude>,
) -> ApiResult<BulkBanCandidatePage> {
    let users = if include.contains(BulkBanInclude::Users) {
        let ids: Vec<UserId> = page.items.iter().map(|c| c.user).collect();
        Some(
            app::user::read_users(state, viewer, &ids)
                .await?
                .into_iter()
                .map(User::from)
                .collect(),
        )
    } else {
        None
    };
    Ok(BulkBanCandidatePage {
        data: page.items,
        included: Included {
            users,
            ..Included::default()
        },
        next_cursor: page.next_cursor,
        max_accounts: app::bulk_ban::MAX_ACCOUNTS as u32,
    })
}

/// A community bulk ban: the accounts to ban, and the reason, end, and deletion window each ban
/// takes, as `PUT /communities/{community}/bans/{user}` takes them.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommunityBulkBanRequest {
    /// The accounts, at most `maxAccounts` of a preview (1000); one named twice is banned once.
    pub users: Vec<UserId>,
    /// What each banned person is told when they try to come back; at most 512 characters.
    // `app::ban::REASON_MAX_CHARS`.
    #[serde(default)]
    pub reason: Option<String>,
    /// How long the bans last, in seconds, at least a minute; absent or `null` until lifted.
    /// Every ban ends at the same moment, counted from the request.
    #[serde(default)]
    pub duration_seconds: Option<u32>,
    /// How far back each banned person's messages in the community are deleted: 3600 (the last
    /// hour) or 86400 (the last day); absent or `null` to leave them. Takes Manage messages.
    #[serde(default)]
    pub delete_messages_seconds: Option<u32>,
}

impl From<CommunityBulkBanRequest> for BulkBanRequest {
    fn from(request: CommunityBulkBanRequest) -> Self {
        Self {
            users: request.users,
            ban: app::ban::BanRequest {
                reason: request.reason,
                duration_seconds: request.duration_seconds,
                delete_messages_seconds: request.delete_messages_seconds,
            },
        }
    }
}

/// The members of a community who joined in a window, earliest first, a page at a time, for a
/// bulk ban: each with the reason a ban by the caller would pass over them (the caller, the
/// owner, the system account, someone banned already, or someone ranked at or above the
/// caller), if one would. Takes Ban members.
#[utoipa::path(
    get,
    path = "/communities/{community}/bulk-ban-candidates",
    tag = TAG_BANS,
    params(("community" = CommunityId, Path), BulkBanCandidatesQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = BulkBanCandidatePage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a window that ends before it starts or a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Ban members", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_community_bulk_ban_candidates(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Query(query): Query<BulkBanCandidatesQuery>,
) -> ApiResult<Json<BulkBanCandidatePage>> {
    let page = app::bulk_ban::community_candidates(
        &state,
        user.id,
        community,
        query.window(),
        query.cursor.as_deref(),
    )
    .await?;
    Ok(Json(
        candidate_page(&state, user.id, page, &query.include).await?,
    ))
}

/// Bans from the community each account named, as `PUT /communities/{community}/bans/{user}`
/// would ban that one person, by a job that starts at once and bans them a batch at a time.
/// Those that ban would refuse, and anyone banned already, are passed over. Answers the bulk
/// ban as it begins; `bulkBanChanged` events tell the caller's devices how it goes. Takes Ban
/// members, and Manage messages besides to delete messages; the job stops once the caller
/// lacks them.
#[utoipa::path(
    post,
    path = "/communities/{community}/bulk-bans",
    tag = TAG_BANS,
    params(("community" = CommunityId, Path)),
    request_body = CommunityBulkBanRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = ACCEPTED, description = "Begun", body = BulkBan, headers(("Location" = String, description = "`/api/v1/bulk-bans/{ban}`"))),
        (status = BAD_REQUEST, description = "`validation`: no accounts or too many, the reason, the duration, or the deletion window", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Ban members (or Manage messages, to delete)", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn bulk_ban_community_members(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Json(request): Json<CommunityBulkBanRequest>,
) -> ApiResult<Begun> {
    let begun =
        app::bulk_ban::ban_in_community(&state, user.id, community, &request.into()).await?;
    Ok(Begun(begun))
}

/// A bulk ban from the deployment: the accounts to ban, and the reason, end, and deletion
/// window each ban takes, as `PUT /admin/users/{user}/ban` takes them.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentBulkBanRequest {
    /// The accounts, at most `maxAccounts` of a preview (1000); one named twice is banned once.
    pub users: Vec<UserId>,
    /// What each banned person is told when they try to sign in; at most 512 characters.
    // `app::ban::REASON_MAX_CHARS`.
    #[serde(default)]
    pub reason: Option<String>,
    /// How long the bans last, in seconds, at least a minute; absent or `null` until lifted.
    /// Every ban ends at the same moment, counted from the request.
    #[serde(default)]
    pub duration_seconds: Option<u32>,
    /// How far back each banned person's messages anywhere on the deployment, DMs included,
    /// are deleted: 3600 (the last hour) or 86400 (the last day); absent or `null` to leave
    /// them. Takes Remove content.
    #[serde(default)]
    pub delete_messages_seconds: Option<u32>,
}

impl From<DeploymentBulkBanRequest> for BulkBanRequest {
    fn from(request: DeploymentBulkBanRequest) -> Self {
        Self {
            users: request.users,
            ban: app::ban::BanRequest {
                reason: request.reason,
                duration_seconds: request.duration_seconds,
                delete_messages_seconds: request.delete_messages_seconds,
            },
        }
    }
}

/// The people whose accounts were made on this deployment in a window, foreign users' from when
/// they first arrived, earliest first, a page at a time, for a bulk ban: each with the reason a
/// ban by the caller would pass over them (the caller, someone banned already, or someone ranked
/// at or above the caller), if one would. Bots are left out: each is shut out while its owner is
/// banned. Takes Ban users.
#[utoipa::path(
    get,
    path = "/admin/bulk-ban-candidates",
    tag = TAG_ADMIN,
    params(BulkBanCandidatesQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = BulkBanCandidatePage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a window that ends before it starts or a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired`, or `forbidden` without Ban users", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_deployment_bulk_ban_candidates(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Query(query): Query<BulkBanCandidatesQuery>,
) -> ApiResult<Json<BulkBanCandidatePage>> {
    let page = app::bulk_ban::deployment_candidates(
        &state,
        &access,
        query.window(),
        query.cursor.as_deref(),
    )
    .await?;
    Ok(Json(
        candidate_page(&state, access.user, page, &query.include).await?,
    ))
}

/// Bans from the deployment each account named, as `PUT /admin/users/{user}/ban` would ban that
/// one person, by a job that starts at once and bans them a batch at a time. Those that ban
/// would refuse, and anyone banned already, are passed over. Answers the bulk ban as it begins;
/// `bulkBanChanged` events tell the caller's devices how it goes. Takes Ban users, and Remove
/// content besides to delete messages; the job stops once the caller lacks them.
#[utoipa::path(
    post,
    path = "/admin/bulk-bans",
    tag = TAG_ADMIN,
    request_body = DeploymentBulkBanRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = ACCEPTED, description = "Begun", body = BulkBan, headers(("Location" = String, description = "`/api/v1/bulk-bans/{ban}`"))),
        (status = BAD_REQUEST, description = "`validation`: no accounts or too many, the reason, the duration, or the deletion window", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`adminRequired`, or `forbidden` without Ban users (and Remove content to delete messages)", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn bulk_ban_from_deployment(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Json(request): Json<DeploymentBulkBanRequest>,
) -> ApiResult<Begun> {
    let begun = app::bulk_ban::ban_from_deployment(&state, &access, &request.into()).await?;
    Ok(Begun(begun))
}

/// `202 Accepted`, with the bulk ban as it begins and a `Location` header naming where it can
/// be read.
pub struct Begun(BulkBan);

impl IntoResponse for Begun {
    fn into_response(self) -> Response {
        (
            StatusCode::ACCEPTED,
            [(LOCATION, format!("{API_PREFIX}/bulk-bans/{}", self.0.id))],
            Json(self.0),
        )
            .into_response()
    }
}

/// A bulk ban the caller asked for, as it stands: how many of its accounts its job has banned
/// and passed over, and whether it has ended. Readable by the one who asked for it, for a week
/// after; anyone else, and anyone after, is answered `404`. `bulkBanChanged` events carry the
/// same record as it changes.
#[utoipa::path(
    get,
    path = "/bulk-bans/{ban}",
    tag = TAG_BANS,
    params(("ban" = BulkBanId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = BulkBan),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_bulk_ban(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(ban): Path<BulkBanId>,
) -> ApiResult<Json<BulkBan>> {
    Ok(Json(app::bulk_ban::read(&state, user.id, ban).await?))
}
