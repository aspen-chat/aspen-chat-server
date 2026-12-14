//! What the caller wants to be told of, for a community, a category, or a channel
//! (`app::notification_setting`).
//! Community and DM list reads sideload the caller's settings with `include=notifications`.

use crate::auth::SessionUser;
use crate::error::{ApiResult, Problem};
use crate::extract::{Json, NoContent, Path};
use crate::{TAG_CATEGORIES, TAG_CHANNELS, TAG_COMMUNITIES};
use aspen_app::context::GlobalServerContext;
use aspen_app::notification_setting::{NotificationLevel, NotificationTarget};
use aspen_app::{self as app, CategoryId, ChannelId, CommunityId};
use axum::extract::State;
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The caller's setting for a community (with `community`), a category (with `category`), or a
/// channel (with `channel`).
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSetting {
    /// The community the setting is for; `null` when it is a category's or a channel's.
    pub community: Option<CommunityId>,
    /// The category the setting is for; `null` when it is a community's or a channel's.
    pub category: Option<CategoryId>,
    /// The channel the setting is for; `null` when it is a community's or a category's.
    pub channel: Option<ChannelId>,
    /// What the caller wants to be told of there.
    pub level: NotificationLevel,
}

impl From<app::notification_setting::NotificationSetting> for NotificationSetting {
    fn from(setting: app::notification_setting::NotificationSetting) -> Self {
        NotificationSetting {
            community: setting.community,
            category: setting.category,
            channel: setting.channel,
            level: setting.level,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettingRequest {
    /// What the caller wants to be told of there.
    pub level: NotificationLevel,
}

fn created(existed: bool) -> StatusCode {
    if existed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    }
}

/// Sets what the caller is told of a community's channels that have no setting of their own.
/// The change reaches their devices as `notificationSettingChanged`.
#[utoipa::path(
    put,
    path = "/communities/{community}/notification-settings/@me",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    request_body = NotificationSettingRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Set", body = NotificationSetting),
        (status = OK, description = "Replaced the caller's setting", body = NotificationSetting),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, description = "No such community, or the caller is not a member", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn set_community_notifications(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Json(request): Json<NotificationSettingRequest>,
) -> ApiResult<(StatusCode, Json<NotificationSetting>)> {
    let existed = app::notification_setting::set(
        &state,
        user.id,
        NotificationTarget::Community(community),
        request.level,
    )
    .await?;
    Ok((
        created(existed),
        Json(NotificationSetting {
            community: Some(community),
            category: None,
            channel: None,
            level: request.level,
        }),
    ))
}

/// Returns a community to the default: tags only.
#[utoipa::path(
    delete,
    path = "/communities/{community}/notification-settings/@me",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn reset_community_notifications(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
) -> ApiResult<NoContent> {
    app::notification_setting::reset(&state, user.id, NotificationTarget::Community(community))
        .await?;
    Ok(NoContent)
}

/// Sets what the caller is told of a text channel or DM, whatever its category's or community's
/// setting. A
/// thread follows its channel. The change reaches their devices as `notificationSettingChanged`.
#[utoipa::path(
    put,
    path = "/channels/{channel}/notification-settings/@me",
    tag = TAG_CHANNELS,
    params(("channel" = ChannelId, Path)),
    request_body = NotificationSettingRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Set", body = NotificationSetting),
        (status = OK, description = "Replaced the caller's setting", body = NotificationSetting),
        (status = BAD_REQUEST, description = "`validation`: not a text channel or DM", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn set_channel_notifications(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(channel): Path<ChannelId>,
    Json(request): Json<NotificationSettingRequest>,
) -> ApiResult<(StatusCode, Json<NotificationSetting>)> {
    let existed = app::notification_setting::set(
        &state,
        user.id,
        NotificationTarget::Channel(channel),
        request.level,
    )
    .await?;
    Ok((
        created(existed),
        Json(NotificationSetting {
            community: None,
            category: None,
            channel: Some(channel),
            level: request.level,
        }),
    ))
}

/// Sets what the caller is told of a category's channels that have no setting of their own,
/// whatever its community's setting. The change reaches their devices as
/// `notificationSettingChanged`.
#[utoipa::path(
    put,
    path = "/categories/{category}/notification-settings/@me",
    tag = TAG_CATEGORIES,
    params(("category" = CategoryId, Path)),
    request_body = NotificationSettingRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Set", body = NotificationSetting),
        (status = OK, description = "Replaced the caller's setting", body = NotificationSetting),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn set_category_notifications(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(category): Path<CategoryId>,
    Json(request): Json<NotificationSettingRequest>,
) -> ApiResult<(StatusCode, Json<NotificationSetting>)> {
    let existed = app::notification_setting::set(
        &state,
        user.id,
        NotificationTarget::Category(category),
        request.level,
    )
    .await?;
    Ok((
        created(existed),
        Json(NotificationSetting {
            community: None,
            category: Some(category),
            channel: None,
            level: request.level,
        }),
    ))
}

/// Returns a category's channels to their community's setting.
#[utoipa::path(
    delete,
    path = "/categories/{category}/notification-settings/@me",
    tag = TAG_CATEGORIES,
    params(("category" = CategoryId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn reset_category_notifications(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(category): Path<CategoryId>,
) -> ApiResult<NoContent> {
    app::notification_setting::reset(&state, user.id, NotificationTarget::Category(category))
        .await?;
    Ok(NoContent)
}

/// Returns a channel to its category's setting, else its community's, or for a DM to every
/// message.
#[utoipa::path(
    delete,
    path = "/channels/{channel}/notification-settings/@me",
    tag = TAG_CHANNELS,
    params(("channel" = ChannelId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn reset_channel_notifications(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(channel): Path<ChannelId>,
) -> ApiResult<NoContent> {
    app::notification_setting::reset(&state, user.id, NotificationTarget::Channel(channel)).await?;
    Ok(NoContent)
}
