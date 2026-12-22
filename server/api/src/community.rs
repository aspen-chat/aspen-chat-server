use crate::auth::SessionUser;
use crate::error::{ApiResult, Problem, unique, violates};
use crate::extract::{Created, Json, NoContent, Path, Query};
use crate::include::{
    IncludeSet, Included, Listed, Sideloaded, SideloadedList, SideloadedPage, SideloadedWrite,
};
use crate::message_enum::request::{
    CommunityCreateRequest, CommunityUpdateRequest, UserCommunityCreateRequest,
};
use crate::message_enum::{Channel, User, UserCommunity};
use crate::user::UserRef;
use crate::{API_PREFIX, TAG_COMMUNITIES, message_enum};
use aspen_app as app;
use aspen_app::context::GlobalServerContext;
use aspen_app::{CommunityId, UserId};
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use std::collections::HashSet;
use utoipa::{IntoParams, ToSchema};

pub type ChannelList = Listed<Channel>;

/// Relationships a community read can sideload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum CommunityInclude {
    /// Every channel of the community, including those filed under a category, as
    /// `included.channels`.
    Channels,
    /// The community's categories, as `included.categories`.
    Categories,
    /// The most recently seen members, as `included.users` plus the `included.userCommunities`
    /// membership records that link them to each community. Capped at 100 per community, like
    /// `GET /communities/{community}/members`.
    Members,
    /// The calls in progress on the communities' voice channels, as `included.voiceSessions`
    /// and `included.voiceParticipants`.
    Voice,
    /// How far the caller has read each of the communities' channels, as `included.readStates`.
    ReadStates,
    /// The caller's mutes of the communities' channels, as `included.channelMutes`, and of their
    /// categories, as `included.categoryMutes`.
    Mutes,
    /// The communities' own emoji, as `included.customEmoji`.
    Emoji,
    /// The communities' categories the caller has collapsed, as `included.categoryCollapses`.
    Collapses,
    /// The caller's notification settings for the communities and their channels, as
    /// `included.notificationSettings`.
    Notifications,
    /// The communities' roles, as `included.roles`, and their channel and category overrides,
    /// as `included.channelOverrides` and `included.categoryOverrides`. Which roles each member
    /// holds is on their `userCommunities` record.
    Roles,
}

/// Body of a community read. Named aliases rather than `Sideloaded<Community>` at the handler
/// because `#[utoipa::path]` treats a generic type in `body = ...` as one it must compose
/// itself, bypassing the hand-written schema of the envelope.
pub type CommunityRead = Sideloaded<message_enum::Community>;
/// Body of a community list read; see [`CommunityRead`].
pub type CommunityList = SideloadedList<message_enum::Community>;
/// Body of making a community; see [`CommunityRead`].
pub type CommunityMade = SideloadedWrite<message_enum::Community>;
/// Body of joining a community; see [`CommunityRead`].
pub type MembershipJoined = SideloadedWrite<UserCommunity>;

/// Relationships joining a community can sideload: the community joined, and whatever a read of
/// it can, by the same names ([`CommunityInclude`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JoinInclude {
    /// The community joined, as `included.communities`.
    Community,
    /// What a read of the community sideloads by that name.
    #[serde(untagged)]
    Read(CommunityInclude),
}

/// The name [`JoinInclude::Community`] is given by, as serde reads it.
const JOIN_INCLUDE_COMMUNITY: &str = "community";

/// A string schema of every name: [`JOIN_INCLUDE_COMMUNITY`] and [`CommunityInclude`]'s own, so
/// the list a read of a community takes is written once.
impl utoipa::PartialSchema for JoinInclude {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::Schema> {
        use utoipa::openapi::RefOr;
        use utoipa::openapi::schema::{ObjectBuilder, Schema, Type};
        let RefOr::T(Schema::Object(read)) = CommunityInclude::schema() else {
            unreachable!("CommunityInclude's schema is a string enum");
        };
        let mut names = vec![serde_json::Value::from(JOIN_INCLUDE_COMMUNITY)];
        names.extend(read.enum_values.unwrap_or_default());
        ObjectBuilder::new()
            .schema_type(Type::String)
            .enum_values(Some(names))
            .description(Some(
                "`community`, the community joined, or a relationship a read of it sideloads",
            ))
            .into()
    }
}

impl ToSchema for JoinInclude {}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JoinQuery {
    /// Related records to return beside the membership, comma separated.
    #[serde(default)]
    #[param(value_type = Option<Vec<JoinInclude>>, style = Form, explode = false)]
    pub include: IncludeSet<JoinInclude>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CommunityReadQuery {
    /// Related records to return alongside the community, comma separated.
    #[serde(default)]
    #[param(value_type = Option<Vec<CommunityInclude>>, style = Form, explode = false)]
    pub include: IncludeSet<CommunityInclude>,
}

/// Loads the relationships named in `include` for every community in `communities`. Each
/// requested relationship is one batched read regardless of how many communities there are,
/// and the reads run concurrently.
pub async fn sideload_communities(
    state: &GlobalServerContext,
    caller: UserId,
    communities: &[CommunityId],
    include: &IncludeSet<CommunityInclude>,
) -> ApiResult<Included> {
    // What lists channels, or things in them, is read through what the caller may view, which
    // its readers take: loaded by the first of them that is asked for, and once.
    let loaded = tokio::sync::OnceCell::new();
    let visible =
        || loaded.get_or_try_init(|| app::visibility::Visibility::load(state, caller, communities));
    // Read one after another, each taking a connection only while it reads, so one read of a
    // community list never holds more than one of the pool's connections however much it
    // sideloads; every reader is bounded, so the reads are quick in turn.
    let (
        channels,
        categories,
        members,
        voice,
        read_states,
        mutes,
        notifications,
        collapses,
        roles,
        emoji,
    ) = (
        async {
            if include.contains(CommunityInclude::Channels) {
                let visible = visible().await?;
                app::channel::read_communities_channels(state, visible)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Categories) {
                let visible = visible().await?;
                app::category::read_communities_categories(state, visible)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Members) {
                app::community::read_community_members(state, caller, communities)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Voice) {
                let visible = visible().await?;
                app::voice::read_communities_voice(state, visible)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::ReadStates) {
                let visible = visible().await?;
                app::read_state::read_communities_read_states(state, visible)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Mutes) {
                let visible = visible().await?;
                let channels = app::channel_mute::read_community_mutes(state, visible).await?;
                let categories = app::category_mute::read_category_mutes(state, visible).await?;
                Ok::<_, app::Error>(Some((channels, categories)))
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Notifications) {
                let visible = visible().await?;
                app::notification_setting::read_community_settings(state, visible)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Collapses) {
                let visible = visible().await?;
                app::category_collapse::read_collapsed(state, visible)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Roles) {
                let visible = visible().await?;
                let roles = app::role::read_communities_roles(state, communities).await?;
                let overrides = app::role::read_communities_overrides(state, visible).await?;
                Ok::<_, app::Error>(Some((roles, overrides)))
            } else {
                Ok(None)
            }
        }
        .await?,
        async {
            if include.contains(CommunityInclude::Emoji) {
                app::custom_emoji::read_communities_emoji(state, communities)
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        }
        .await?,
    );
    let mut included = Included {
        channels: channels.map(|channels| {
            channels
                .into_iter()
                .map(crate::channel::channel_to_api)
                .collect()
        }),
        categories: categories.map(|categories| {
            categories
                .into_iter()
                .map(message_enum::Category::from)
                .collect()
        }),
        read_states: read_states.map(|states| {
            states
                .into_iter()
                .map(crate::read_state::ReadState::from)
                .collect()
        }),
        notification_settings: notifications.map(|settings| {
            settings
                .into_iter()
                .map(crate::notification_setting::NotificationSetting::from)
                .collect()
        }),
        channel_mutes: mutes.as_ref().map(|(mutes, _)| {
            mutes
                .iter()
                .cloned()
                .map(crate::channel_mute::ChannelMute::from)
                .collect()
        }),
        category_mutes: mutes.map(|(_, mutes)| {
            mutes
                .into_iter()
                .map(crate::category_mute::CategoryMute::from)
                .collect()
        }),
        category_collapses: collapses.map(|collapses| {
            collapses
                .into_iter()
                .map(|category| crate::category_collapse::CategoryCollapse { category })
                .collect()
        }),
        ..Included::default()
    };
    if let Some((roles, (channel_overrides, category_overrides))) = roles {
        included.roles = Some(roles);
        included.channel_overrides = Some(channel_overrides);
        included.category_overrides = Some(category_overrides);
    }
    if let Some(emoji) = emoji {
        included.custom_emoji = Some(emoji);
    }
    if let Some((sessions, participants)) = voice {
        included.voice_sessions = Some(sessions);
        included.voice_participants = Some(participants);
    }
    if let Some(members) = members {
        // A user who belongs to several of the communities is one record in `users` and one
        // membership per community in `userCommunities`.
        let mut seen = HashSet::<UserId>::with_capacity(members.len());
        let mut users = Vec::with_capacity(members.len());
        let mut memberships = Vec::with_capacity(members.len());
        for membership in members {
            let user_id = membership.user.user_pg.id;
            memberships.push(UserCommunity::from(&membership));
            if seen.insert(user_id) {
                users.push(User::from(membership.user));
            }
        }
        included.users = Some(users);
        included.user_communities = Some(memberships);
    }
    Ok(included)
}

/// Creates a community. The caller becomes its first member and a default text and voice channel
/// are created. `include` sideloads what a read of it would, beside the community.
#[utoipa::path(
    post,
    path = "/communities",
    tag = TAG_COMMUNITIES,
    params(CommunityReadQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, body = CommunityMade, headers(("Location" = String, description = "URL of the new community"))),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn create_community(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Query(query): Query<CommunityReadQuery>,
    Json(request): Json<CommunityCreateRequest>,
) -> ApiResult<Created<CommunityMade>> {
    let c = app::community::create_community(state.clone(), user.id, &request).await?;
    let included = sideload_communities(&state, user.id, &[c.id], &query.include).await?;
    Ok(Created::new(
        format!("{API_PREFIX}/communities/{}", c.id.0),
        SideloadedWrite::new(c.record(&state), included),
    ))
}

/// Reads a community. `include` sideloads its channels, categories, and members so a client can
/// render the whole community from one response.
#[utoipa::path(
    get,
    path = "/communities/{community}",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path), CommunityReadQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = CommunityRead),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_community(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Query(query): Query<CommunityReadQuery>,
) -> ApiResult<Json<CommunityRead>> {
    let c = app::community::read_community(&state, user.id, community).await?;
    let included = sideload_communities(&state, user.id, &[c.id], &query.include).await?;
    Ok(Json(Sideloaded::new(c.record(&state), included)))
}

#[utoipa::path(
    patch,
    path = "/communities/{community}",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = message_enum::Community),
        (status = BAD_REQUEST, description = "`validation`: a name blank or too long, or a default channel that is not one of the community's text channels", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: a permission this needs is missing", body = Problem),
        (status = NOT_FOUND, description = "Not a member, or a default channel the caller may not view", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_community(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Json(request): Json<CommunityUpdateRequest>,
) -> ApiResult<Json<message_enum::Community>> {
    let c = app::community::update_community(&state, user.id, community, request).await?;
    Ok(Json(c.record(&state)))
}

#[utoipa::path(
    delete,
    path = "/communities/{community}",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: a permission this needs is missing", body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn delete_community(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
) -> ApiResult<NoContent> {
    app::community::delete_community(&state, user.id, community).await?;
    Ok(NoContent)
}

/// Body of a member read: the members, with their memberships (their roles among them) as
/// `included.userCommunities`.
pub type MemberPage = SideloadedPage<User>;

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MemberListQuery {
    /// Search: members whose username, display name, or nickname contains this, ignoring case,
    /// or for one or two characters starts with it; at most 100 characters.
    #[serde(rename = "filter[name]")]
    #[param(rename = "filter[name]")]
    pub name: Option<String>,
    /// Continue a search after the page whose `nextCursor` this is, with the same
    /// `filter[name]`.
    pub cursor: Option<String>,
    /// How many a search returns, at most 50; 20 when absent.
    pub limit: Option<i64>,
}

/// How many members a search page holds when no `limit` is given.
const DEFAULT_MEMBER_PAGE: i64 = 20;

/// The community's members. Without parameters, the sample every member reads: the 100 most
/// recently seen, the caller always among them, with `nextCursor` `null`. With `filter[name]`,
/// `cursor`, or `limit`, a search of every member by name, sorted by name, a page at a time:
/// `nextCursor` is the `cursor` of the page after this one, and `null` on the last. In a
/// community of more than 100 members only those who act on members may search it (its owner,
/// a deployment moderator, and holders of Assign roles, Remove members, Manage channels, or
/// Manage categories); anyone else is refused with `forbidden`, so no ordinary member can list
/// a large community whole.
#[utoipa::path(
    get,
    path = "/communities/{community}/members",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path), MemberListQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = MemberPage),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation` for a `cursor` this search did not give", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: searching a large community without acting on members", body = Problem),
        (status = NOT_FOUND, description = "No such community, or the caller is not a member", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_community_members(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Query(query): Query<MemberListQuery>,
) -> ApiResult<Json<MemberPage>> {
    let searching = query.name.is_some() || query.cursor.is_some() || query.limit.is_some();
    let (members, next_cursor) = if searching {
        let page = app::community::search_community_members(
            &state,
            user.id,
            community,
            query.name.as_deref(),
            query.cursor.as_deref(),
            query.limit.unwrap_or(DEFAULT_MEMBER_PAGE),
        )
        .await?;
        (page.items, page.next_cursor)
    } else {
        let sample = app::community::read_community_sample(&state, user.id, community).await?;
        (sample, None)
    };
    let mut users = Vec::with_capacity(members.len());
    let mut memberships = Vec::with_capacity(members.len());
    for membership in members {
        memberships.push(UserCommunity::from(&membership));
        users.push(User::from(membership.user));
    }
    Ok(Json(MemberPage {
        data: users,
        included: Included {
            user_communities: Some(memberships),
            ..Included::default()
        },
        next_cursor,
    }))
}

/// One member's membership of the community: the roles they hold there besides everyone's,
/// whether or not they are in the member sample. Any member may read it, as a deployment
/// moderator may; `sortIndex` is given only for the caller's own.
#[utoipa::path(
    get,
    path = "/communities/{community}/members/{user}",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path), ("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = UserCommunity),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, description = "No such community, the caller is not a member, or the user is not", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_community_member(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path((community, user)): Path<(CommunityId, UserRef)>,
) -> ApiResult<Json<UserCommunity>> {
    let member = user.resolve(&session);
    let membership =
        app::community::read_community_member(&state, session.user.id, community, member).await?;
    Ok(Json(UserCommunity::from(&membership)))
}

/// Top-level channels of the community (those not filed under a category), in sort order.
#[utoipa::path(
    get,
    path = "/communities/{community}/channels",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = ChannelList),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, description = "No such community, or the caller is not a member", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_community_channels(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
) -> ApiResult<Json<ChannelList>> {
    let channels = app::channel::read_community_channels(&state, user.id, community).await?;
    Ok(Json(
        channels
            .into_iter()
            .map(crate::channel::channel_to_api)
            .collect(),
    ))
}

/// Joins the calling user to the community using an invite code. Joining a community the user
/// already belongs to succeeds with `200`. `include` sideloads the community, and what a read of
/// it would, beside the membership.
#[utoipa::path(
    put,
    path = "/communities/{community}/members/@me",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path), JoinQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = CREATED, description = "Joined", body = MembershipJoined),
        (status = OK, description = "Already a member", body = MembershipJoined),
        (status = BAD_REQUEST, description = "`badRequest` or `validation` (invite invalid, expired, or for another community)", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn join_community(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Query(query): Query<JoinQuery>,
    Json(request): Json<UserCommunityCreateRequest>,
) -> ApiResult<(StatusCode, Json<MembershipJoined>)> {
    let (status, membership) =
        match app::community::join_community(&state, user.id, community, request.invite_code).await
        {
            Ok(app::community::Joining::Joined(membership)) => (StatusCode::CREATED, membership),
            Ok(app::community::Joining::AlreadyMember(membership)) => (StatusCode::OK, membership),
            // Two requests to join at once: the other's membership is the one that stands.
            Err(e) if violates(&e, unique::MEMBERSHIP) => (
                StatusCode::OK,
                app::community::read_membership(&state, user.id, community).await?,
            ),
            Err(e) => return Err(e.into()),
        };
    let read = query
        .include
        .iter()
        .filter_map(|name| match name {
            JoinInclude::Community => None,
            JoinInclude::Read(name) => Some(name),
        })
        .collect();
    let mut included = sideload_communities(&state, user.id, &[community], &read).await?;
    if query.include.contains(JoinInclude::Community) {
        let joined = app::community::read_community(&state, user.id, community).await?;
        included.communities = Some(vec![joined.record(&state)]);
    }
    Ok((status, Json(SideloadedWrite::new(membership, included))))
}

#[utoipa::path(
    patch,
    path = "/communities/{community}/members/@me",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = UserCommunity),
        (status = BAD_REQUEST, description = "`validation` (a nickname blank or too long, or a `null` sortIndex)", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: setting a nickname takes Change nickname", body = Problem),
        (status = NOT_FOUND, description = "Not a member", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_membership(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
    Json(request): Json<message_enum::request::UserCommunityUpdateRequest>,
) -> ApiResult<Json<UserCommunity>> {
    let membership = app::community::update_membership(
        &state,
        user.id,
        community,
        request.sort_index,
        request.nickname,
    )
    .await?;
    Ok(Json(membership))
}

/// Clears a member's nickname in the community. Anyone may clear their own (`@me`); clearing
/// someone else's takes Manage nicknames, and they must rank below the caller's highest role, so
/// the owner's is theirs alone. Clearing a nickname that is not there still yields `204`.
#[utoipa::path(
    delete,
    path = "/communities/{community}/members/{user}/nickname",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path), ("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`: Manage nicknames is missing, or they do not rank below the caller", body = Problem),
        (status = NOT_FOUND, description = "No such community, or either person is not a member", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn clear_nickname(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path((community, member)): Path<(CommunityId, UserRef)>,
) -> ApiResult<NoContent> {
    let member = member.resolve(&session);
    app::role::clear_nickname(&state, session.user.id, community, member).await?;
    Ok(NoContent)
}

/// Removes the calling user from the community. Leaving a community the user is not a member of
/// still yields `204`.
#[utoipa::path(
    delete,
    path = "/communities/{community}/members/@me",
    tag = TAG_COMMUNITIES,
    params(("community" = CommunityId, Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn leave_community(
    State(state): State<GlobalServerContext>,
    SessionUser { user, .. }: SessionUser,
    Path(community): Path<CommunityId>,
) -> ApiResult<NoContent> {
    app::community::leave_community(&state, user.id, community).await?;
    Ok(NoContent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::IntoDeserializer as _;

    fn joined(names: &str) -> Vec<JoinInclude> {
        let read: Result<IncludeSet<JoinInclude>, serde::de::value::Error> =
            IncludeSet::deserialize(names.into_deserializer());
        read.unwrap().iter().collect()
    }

    /// Every name the schema of joining's `include` lists is one it reads, the community joined
    /// and each a read of the community takes, and a name it lacks is left out.
    #[test]
    fn joining_reads_every_name_its_schema_gives() {
        let utoipa::openapi::RefOr::T(utoipa::openapi::Schema::Object(schema)) =
            <JoinInclude as utoipa::PartialSchema>::schema()
        else {
            panic!("JoinInclude's schema is an object");
        };
        let names: Vec<String> = schema
            .enum_values
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names[0], JOIN_INCLUDE_COMMUNITY);
        assert_eq!(joined(&names.join(",")).len(), names.len());
        assert_eq!(
            joined("community,channels,emoji,unheardOf"),
            [
                JoinInclude::Community,
                JoinInclude::Read(CommunityInclude::Channels),
                JoinInclude::Read(CommunityInclude::Emoji),
            ]
        );
    }
}
