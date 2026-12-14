//! Voice calls: joining a channel's call, reading who is in it, the voice server registry, and
//! failure reports. The media flows through the voice servers; see `app::voice` for how a call
//! is assigned to one and how their reports become events.

use crate::admin::AdminUser;
use crate::auth::SessionUser;
use crate::ban::ModerationPageQuery;
use crate::error::{ApiResult, Problem};
use crate::extract::{Created, Json, NoContent, Path, Query};
use crate::include::{Listed, Page};
use crate::message_enum::request::{VoiceServerCreateRequest, VoiceServerUpdateRequest};
use crate::message_enum::{VoiceMute, VoiceParticipant, VoiceServer, VoiceSession};
use crate::{API_PREFIX, TAG_VOICE};
use aspen_app as app;
use aspen_app::context::GlobalServerContext;
use aspen_app::deployment::DeploymentPermission;
use aspen_app::{ChannelId, CommunityId, UserId, VoiceServerId};
use axum::extract::State;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

pub type VoiceServerList = Listed<VoiceServer>;
pub type VoiceMutePage = Page<VoiceMute>;

/// A moderator's change to someone else's state in a call.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceParticipantModerationRequest {
    /// Server mute: their microphone is no longer forwarded to anyone, whatever they ask, in
    /// any call of the channel's community, joins and rejoins included, until a moderator
    /// unmutes them (here, or `DELETE /communities/{community}/voice-mutes/{user}`). Unmuting
    /// lifts only the server mute: someone who also muted themself stays muted.
    pub muted: bool,
}

/// A voice server a client may try, as named in a join offer.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceServerCandidate {
    /// The voice server, as `POST /voice-servers/{server}/failures` names it.
    pub id: VoiceServerId,
    /// The name its operator registered it under.
    pub name: String,
    /// Its base URL; `http` only for a voice server on the deployment's own machine when the deployment itself is not served over HTTPS.
    pub url: String,
}

/// What a client needs to join a channel's call. The client measures its latency to each
/// candidate, tries them nearest first, and reports a server that fails to start the session.
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceJoinOffer {
    /// The channel whose call this joins.
    pub channel_id: ChannelId,
    /// The call already in progress on the channel, if any; then `candidates` holds only its
    /// server, since a call stays where it started. `null` when there is none.
    pub session: Option<VoiceSession>,
    /// In no particular order; at most ten unless the deployment's operator set another limit.
    // `[voice] candidate_limit` in `aspen.toml`.
    pub candidates: Vec<VoiceServerCandidate>,
    /// Presented to the voice server; good for every candidate until `expiresAt`.
    pub token: String,
    /// When `token` stops being accepted.
    pub expires_at: DateTime<Utc>,
    /// Whether the caller may send their microphone in this call (Speak). Without it they
    /// join to listen; the voice server refuses a microphone producer.
    pub speak: bool,
    /// Whether they may share a screen or game (Share screen), which the voice server also
    /// enforces.
    pub share_screen: bool,
    /// Whether they may offer files to the others in the call (Transfer files), which the voice
    /// server also enforces.
    pub transfer_files: bool,
    /// Whether they may turn on a camera (Use camera), which the voice server also enforces.
    pub use_camera: bool,
    /// Whether a moderator's mute of them stands in the channel's community: they join muted
    /// and stay so until a moderator lifts it, whatever they ask.
    #[serde(default)]
    pub server_muted: bool,
    /// How long a client that could not reach a server waits before asking again, when it named
    /// that server `unreachable` and was offered it once more (the server answered this
    /// deployment, so it is not given up on yet). The client adds up to a quarter more at
    /// random, so the people of one call spread out.
    pub offer_silence_seconds: u64,
}

/// What a client says as it asks to join a channel's call.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct VoiceJoinQuery {
    /// A voice server the caller could not reach: the channel's call's, or one it was offered
    /// lately. The deployment asks that server whether it is there, and when it does not
    /// answer, offers it to no one, ends its calls, and offers this caller servers that are.
    pub unreachable: Option<VoiceServerId>,
}

/// The call on a channel, if any, and who is in it.
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceChannelState {
    /// The call in progress; `null` when there is none.
    pub session: Option<VoiceSession>,
    /// Who is in the call; empty when there is none.
    pub participants: Vec<VoiceParticipant>,
}

/// What a failure report led to.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoiceServerFailureOutcome {
    /// Distinct users whose reports about the server count within the failure window.
    pub failures: u32,
    /// Whether the server is now out of join offers: disabled, or suspended for failures.
    pub disabled: bool,
    /// Whether this report counted: only one from one of this deployment's people offered the
    /// server in a recent join offer, who has not joined a call on it lately, does.
    pub counted: bool,
}

/// Asks to join the channel's call. Returns a short-lived token and the servers to try; the
/// client connects to one of them with the token.
#[utoipa::path(
    post,
    path = "/channels/{channel}/voice/join",
    tag = TAG_VOICE,
    params(("channel" = ChannelId, Path), VoiceJoinQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceJoinOffer),
        (status = BAD_REQUEST, description = "`badRequest` or `validation` (not a voice channel, DM, or group DM, or no voice server is available)", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: a permission this needs is missing; `blocked`: a block stands between the two people of this one-to-one DM", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn join_voice(
    State(state): State<GlobalServerContext>,
    SessionUser { caller, .. }: SessionUser,
    Path(channel): Path<ChannelId>,
    Query(query): Query<VoiceJoinQuery>,
) -> ApiResult<Json<VoiceJoinOffer>> {
    let offer = app::voice::join_offer(&state, &caller, channel, query.unreachable).await?;
    Ok(Json(VoiceJoinOffer {
        channel_id: channel,
        session: offer.session,
        candidates: offer
            .candidates
            .into_iter()
            .map(|server| VoiceServerCandidate {
                id: server.id,
                name: server.name,
                url: server.url,
            })
            .collect(),
        token: offer.token,
        expires_at: offer.expires_at,
        speak: offer.speak,
        share_screen: offer.share_screen,
        transfer_files: offer.transfer_files,
        use_camera: offer.camera,
        server_muted: offer.server_muted,
        offer_silence_seconds: offer.offer_silence_seconds,
    }))
}

/// Reads the call on a channel and who is in it.
/// Declines the call in a DM or group DM that is ringing the caller: it stops ringing them
/// on every device, which their `voiceRing` delete event tells. A call that is not ringing
/// them, or no call at all, is left as it is, and still answers `204`.
#[utoipa::path(
    delete,
    path = "/channels/{channel}/voice/rings/@me",
    tag = TAG_VOICE,
    params(("channel" = ChannelId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, description = "No such channel, or not one the caller is in", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn decline_call(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(channel): Path<ChannelId>,
) -> ApiResult<NoContent> {
    app::voice::decline_ring(&state, user.id, channel).await?;
    Ok(NoContent)
}

#[utoipa::path(
    get,
    path = "/channels/{channel}/voice",
    tag = TAG_VOICE,
    params(("channel" = ChannelId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceChannelState),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_channel_voice(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(channel): Path<ChannelId>,
) -> ApiResult<Json<VoiceChannelState>> {
    let (session, participants) = app::voice::read_channel_voice(&state, user.id, channel).await?;
    Ok(Json(VoiceChannelState {
        session,
        participants,
    }))
}

#[utoipa::path(
    get,
    path = "/voice-servers",
    tag = TAG_VOICE,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceServerList),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "Without Manage voice servers", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_voice_servers(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
) -> ApiResult<Json<VoiceServerList>> {
    access.require(DeploymentPermission::ManageVoiceServers)?;
    let servers = app::voice::list_servers(&state).await?;
    Ok(Json(servers.into_iter().map(VoiceServer::from).collect()))
}

#[utoipa::path(
    post,
    path = "/voice-servers",
    tag = TAG_VOICE,
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, body = VoiceServer, headers(("Location" = String, description = "URL of the new server"))),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "Without Manage voice servers", body = Problem),
        (status = CONFLICT, description = "A server with that name exists", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn create_voice_server(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Json(request): Json<VoiceServerCreateRequest>,
) -> ApiResult<Created<VoiceServer>> {
    access.require(DeploymentPermission::ManageVoiceServers)?;
    let server =
        app::voice::create_server(&state, request.name, request.url, request.capacity).await?;
    Ok(Created::new(
        format!("{API_PREFIX}/voice-servers/{}", server.id.0),
        VoiceServer::from(server),
    ))
}

#[utoipa::path(
    patch,
    path = "/voice-servers/{server}",
    tag = TAG_VOICE,
    params(("server" = VoiceServerId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceServer),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = FORBIDDEN, description = "Without Manage voice servers", body = Problem),
        (status = CONFLICT, description = "A server with that name exists", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_voice_server(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Path(server): Path<VoiceServerId>,
    Json(request): Json<VoiceServerUpdateRequest>,
) -> ApiResult<Json<VoiceServer>> {
    access.require(DeploymentPermission::ManageVoiceServers)?;
    let updated = app::voice::update_server(
        &state,
        server,
        app::voice::VoiceServerChangeset {
            name: request.name,
            url: request.url,
            capacity: request.capacity,
            enabled: request.enabled,
        },
    )
    .await?;
    Ok(Json(VoiceServer::from(updated)))
}

/// Removes a server. Any call on it ends.
#[utoipa::path(
    delete,
    path = "/voice-servers/{server}",
    tag = TAG_VOICE,
    params(("server" = VoiceServerId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "Without Manage voice servers", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn delete_voice_server(
    State(state): State<GlobalServerContext>,
    AdminUser(_session, access): AdminUser,
    Path(server): Path<VoiceServerId>,
) -> ApiResult<NoContent> {
    access.require(DeploymentPermission::ManageVoiceServers)?;
    app::voice::delete_server(&state, server).await?;
    Ok(NoContent)
}

/// Reports that the server failed to start the caller's session. A report counts only from one
/// of this deployment's people (not a bot, nor a foreign user) whom a recent join offer named
/// the server to and who has not joined a call on it within the failure window; each counts
/// once per window, and at the configured number of distinct users the server is suspended for
/// the window, unless no other server would be left taking calls. A report that does not count
/// is answered the same way, with `counted` false, and changes nothing.
#[utoipa::path(
    post,
    path = "/voice-servers/{server}/failures",
    tag = TAG_VOICE,
    params(("server" = VoiceServerId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceServerFailureOutcome),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, description = "No such server", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn report_voice_server_failure(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(server): Path<VoiceServerId>,
) -> ApiResult<Json<VoiceServerFailureOutcome>> {
    let outcome = app::voice::report_failure(&state, &user, server).await?;
    Ok(Json(VoiceServerFailureOutcome {
        failures: outcome.failures,
        disabled: outcome.disabled,
        counted: outcome.counted,
    }))
}

#[utoipa::path(
    patch,
    path = "/channels/{channel}/voice/participants/{user}",
    tag = TAG_VOICE,
    params(("channel" = ChannelId, Path), ("user" = UserId, Path)),
    request_body = VoiceParticipantModerationRequest,
    security(("bearerAuth" = [])),
    responses(
        (status = ACCEPTED, description = "The voice server has been told; the participant's `update` event follows once it applies", body = VoiceParticipant),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Manage calls, or the participant is the owner or ranks at or above the caller", body = Problem),
        (status = NOT_FOUND, description = "No call on the channel, or the user is not in it", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn moderate_voice_participant(
    State(state): State<GlobalServerContext>,
    SessionUser { user: caller, .. }: SessionUser,
    Path((channel, user)): Path<(ChannelId, UserId)>,
    Json(request): Json<VoiceParticipantModerationRequest>,
) -> ApiResult<(StatusCode, Json<VoiceParticipant>)> {
    let participant =
        app::voice::mute_participant(&state, caller.id, channel, user, request.muted).await?;
    Ok((StatusCode::ACCEPTED, Json(participant)))
}

#[utoipa::path(
    delete,
    path = "/channels/{channel}/voice/participants/{user}",
    tag = TAG_VOICE,
    params(("channel" = ChannelId, Path), ("user" = UserId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = ACCEPTED, description = "The voice server has been told to disconnect them; their participant `delete` event follows"),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Manage calls, or the participant is the owner or ranks at or above the caller", body = Problem),
        (status = NOT_FOUND, description = "No call on the channel, or the user is not in it", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn kick_voice_participant(
    State(state): State<GlobalServerContext>,
    SessionUser { user: caller, .. }: SessionUser,
    Path((channel, user)): Path<(ChannelId, UserId)>,
) -> ApiResult<StatusCode> {
    app::voice::kick_participant(&state, caller.id, channel, user).await?;
    Ok(StatusCode::ACCEPTED)
}

/// The community's standing server mutes, newest first, a page at a time. `nextCursor` is the
/// `cursor` of the page after this one, and `null` on the last; a page may hold fewer than
/// `limit` and not be the last. Takes Manage calls.
#[utoipa::path(
    get,
    path = "/communities/{community}/voice-mutes",
    tag = TAG_VOICE,
    params(("community" = CommunityId, Path), ModerationPageQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceMutePage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a `cursor` this list did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Manage calls", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_voice_mutes(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Query(page): Query<ModerationPageQuery>,
) -> ApiResult<Json<VoiceMutePage>> {
    Ok(Json(
        app::voice::mutes::read_mutes(
            &state,
            user.id,
            community,
            page.cursor.as_deref(),
            page.limit(),
        )
        .await?
        .into(),
    ))
}

/// Someone's standing server mute in the community; not found when they have none. Takes
/// Manage calls.
#[utoipa::path(
    get,
    path = "/communities/{community}/voice-mutes/{user}",
    tag = TAG_VOICE,
    params(("community" = CommunityId, Path), ("user" = UserId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = VoiceMute),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Manage calls", body = Problem),
        (status = NOT_FOUND, description = "No such community, or no mute of them stands", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_voice_mute(
    State(state): State<GlobalServerContext>,
    SessionUser { user: caller, .. }: SessionUser,
    Path((community, user)): Path<(CommunityId, UserId)>,
) -> ApiResult<Json<VoiceMute>> {
    app::voice::mutes::read_mute(&state, caller.id, community, user)
        .await?
        .map(Json)
        .ok_or_else(|| app::Error::Diesel(diesel::result::Error::NotFound).into())
}

/// Server-mutes someone in every call of the community until a moderator lifts it, whether or
/// not they are in one now, and whether or not they stay a member. Takes Manage calls, over
/// someone below the caller's highest role and never the owner. A mute standing already is
/// left as it is (`200`).
#[utoipa::path(
    put,
    path = "/communities/{community}/voice-mutes/{user}",
    tag = TAG_VOICE,
    params(("community" = CommunityId, Path), ("user" = UserId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Muted", body = VoiceMute),
        (status = OK, description = "A mute stood already", body = VoiceMute),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Manage calls, or the person is the owner or ranks at or above the caller", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn put_voice_mute(
    State(state): State<GlobalServerContext>,
    SessionUser { user: caller, .. }: SessionUser,
    Path((community, user)): Path<(CommunityId, UserId)>,
) -> ApiResult<(StatusCode, Json<VoiceMute>)> {
    let (mute, changed) = app::voice::mutes::mute(&state, caller.id, community, user).await?;
    let status = if changed {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(mute)))
}

/// Lifts someone's server mute in the community, in a call or not. Nothing standing is not an
/// error. Takes Manage calls, over someone below the caller's highest role.
#[utoipa::path(
    delete,
    path = "/communities/{community}/voice-mutes/{user}",
    tag = TAG_VOICE,
    params(("community" = CommunityId, Path), ("user" = UserId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: lacks Manage calls, or the person is the owner or ranks at or above the caller", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn delete_voice_mute(
    State(state): State<GlobalServerContext>,
    SessionUser { user: caller, .. }: SessionUser,
    Path((community, user)): Path<(CommunityId, UserId)>,
) -> ApiResult<NoContent> {
    app::voice::mutes::set_muted(&state, caller.id, community, user, false).await?;
    Ok(NoContent)
}
