use crate::channel::ChannelType;
use crate::context::GlobalServerContext;
use crate::cursor::{List, Paged};
use crate::icon::Icon;
use crate::moderation_log::{ModerationAction, log_moderation};
use crate::permissions::{Permissions, community_access, missing, require_member};
use crate::t;
use crate::{
    ChannelId, CommunityId, EventScope, IconId, Loadable, MaybeLoaded, RoleId, UserId,
    publish_event,
};
use aspen_schema::community;
use aspen_schema::community_member_role;
use aspen_schema::community_user;
use aspen_wire::message_enum;
use aspen_wire::message_enum::request::{CommunityCreateRequest, CommunityUpdateRequest};
use aspen_wire::message_enum::server_event::{CommunityEvent, ServerEvent, UserCommunityEvent};
use aspen_wire::user::UserOnlineStatus;
use diesel::{
    AsChangeset, BoolExpressionMethods, ExpressionMethods, Insertable, OptionalExtension, QueryDsl,
    Queryable, QueryableByName, Selectable, SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use futures_util::future::try_join_all;
use std::collections::HashSet;

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = community)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Community {
    pub id: CommunityId,
    pub name: String,
    pub icon: Option<MaybeLoaded<Icon>>,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Who holds every permission and alone may delete or hand on the community; `None` until
    /// a deployment operator names one for a community made before owners existed.
    pub owner: Option<UserId>,
    /// See `app::default_channel`.
    pub default_channel: Option<ChannelId>,
    pub suppress_join_messages: bool,
    /// When it became large (`app::large_community`); `None` while it has not.
    pub large_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = community_user)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct CommunityUser {
    pub user: UserId,
    pub community: CommunityId,
    pub sort_index: i32,
    pub nickname: Option<String>,
}

/// The communities that are not deleted, as a subquery for `community_user::community.eq_any`.
/// A deleted community keeps its memberships, so every read of what someone belongs to (what
/// they may search, whom they share a community with, how many they hold) keeps to these.
#[allow(clippy::type_complexity)]
pub fn live() -> diesel::dsl::Filter<
    diesel::dsl::Select<community::table, community::id>,
    diesel::dsl::IsNull<community::deleted_at>,
> {
    community::table
        .select(community::id)
        .filter(community::deleted_at.is_null())
}

/// The most roles a community holds, everyone's and bots' included.
pub const MAX_ROLES: i64 = 250;
/// The most channels and categories a community holds together, threads aside.
pub const MAX_CHANNELS_AND_CATEGORIES: i64 = 500;

/// Holds `community`'s row until the caller's transaction ends, refusing a deleted community,
/// so a count of what it holds checked against a cap stays true until what is added commits:
/// two additions at once take turns rather than both passing the count.
pub async fn hold_for_count(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
) -> crate::Result<()> {
    community::table
        .select(community::id)
        .filter(
            community::id
                .eq(community)
                .and(community::deleted_at.is_null()),
        )
        .for_no_key_update()
        .first::<CommunityId>(conn)
        .await?;
    Ok(())
}

/// Refuses another channel or category in `community` once it holds
/// `MAX_CHANNELS_AND_CATEGORIES` live ones, inside the transaction that adds it.
pub async fn ensure_room_for_channel(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
) -> crate::Result<()> {
    use aspen_schema::{category, channel};
    hold_for_count(conn, community).await?;
    let channels: i64 = channel::table
        .filter(channel::community.eq(Some(community)))
        .filter(channel::parent_channel.is_null())
        .filter(channel::deleted_at.is_null())
        .count()
        .get_result(conn)
        .await?;
    let categories: i64 = category::table
        .filter(category::community.eq(community))
        .filter(category::deleted_at.is_null())
        .count()
        .get_result(conn)
        .await?;
    if channels + categories >= MAX_CHANNELS_AND_CATEGORIES {
        return Err(crate::Error::Validation(t!(
            "channelLimit",
            max = MAX_CHANNELS_AND_CATEGORIES
        )));
    }
    Ok(())
}

impl Loadable for Community {
    type Id = CommunityId;

    async fn load_from_db(state: &GlobalServerContext, id: CommunityId) -> crate::Result<Self> {
        community::table
            .select(Community::as_select())
            .filter(
                community::dsl::id
                    .eq(id)
                    .and(community::deleted_at.is_null()),
            )
            .first(&mut state.connection_pool.get().await?)
            .await
            .map_err(Into::into)
    }

    fn id(&self) -> &Self::Id {
        &self.id
    }
}

/// The longest name a community, channel, or category may have, in characters.
pub const MAX_NAME_CHARS: usize = aspen_wire::limits::LIMITS.name_chars as usize;

/// `name` with the space around it taken off, when that leaves from 1 to [`MAX_NAME_CHARS`]
/// characters, of any script; otherwise the refusal `refusal` gives, told the limit.
pub fn trimmed_name(
    name: &str,
    refusal: impl FnOnce(usize) -> std::borrow::Cow<'static, str>,
) -> crate::Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(crate::Error::Validation(refusal(MAX_NAME_CHARS)));
    }
    Ok(name.to_owned())
}

fn community_name(name: &str) -> crate::Result<String> {
    trimmed_name(name, |max| t!("communityNameLength", max = max))
}

/// Makes a community owned by `user`, with the default roles (the creator holding Admin too, so
/// they keep it should they hand the community on) and a first text and voice channel, the text
/// channel its default. Its creator is not announced as joining it.
pub async fn create_community(
    state: GlobalServerContext,
    user: UserId,
    command: &CommunityCreateRequest,
) -> Result<Community, crate::Error> {
    let name = community_name(&command.name)?;
    // It has no channel yet to name; its first text channel becomes its default.
    if command.default_channel.is_some() {
        return Err(crate::Error::Validation(t!("defaultChannelNotText")));
    }
    let mut conn = state.connection_pool.get().await?;
    let state = &state;
    conn.transaction(|conn| {
        async move {
            if let Some(icon) = command.icon {
                crate::icon::require_own(conn.as_mut(), user, icon, t!("iconMissing")).await?;
            }
            let mut community = Community {
                id: CommunityId::new(),
                icon: command.icon.map(MaybeLoaded::NotLoaded),
                name,
                deleted_at: None,
                owner: Some(user),
                default_channel: None,
                suppress_join_messages: command.suppress_join_messages,
                large_at: None,
            };
            diesel::insert_into(community::table)
                .values(community.clone())
                .execute(conn.as_mut())
                .await?;
            // Nobody else can see the community yet, so it needs no event of its own.
            let admin = crate::role::create_default_roles(conn.as_mut(), community.id).await?;
            add_member(
                state,
                conn.as_mut(),
                user,
                community.id,
                &[admin],
                MembershipCap::Enforced,
            )
            .await?;
            for (name, ty) in [
                (t!("firstTextChannelName"), ChannelType::Text),
                (t!("firstVoiceChannelName"), ChannelType::Voice),
            ] {
                let new = crate::channel::NewChannel {
                    name: name.to_string(),
                    sort_index: 0,
                    ty,
                    community: community.id,
                    parent_category: None,
                    plugin_type: None,
                    mana_recharge: None,
                    mana_max: None,
                };
                let channel =
                    crate::channel::insert_channel(state, conn.as_mut(), new, &[]).await?;
                if ty == ChannelType::Text {
                    community.default_channel = Some(channel.id);
                }
            }
            Ok(community)
        }
        .scope_boxed()
    })
    .await
}

#[derive(Debug, Clone, AsChangeset)]
#[diesel(table_name = community)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct CommunityChangeset {
    pub name: Option<String>,
    pub icon: Option<Option<IconId>>,
    pub default_channel: Option<Option<ChannelId>>,
    pub suppress_join_messages: Option<bool>,
}

impl CommunityChangeset {
    /// Whether it changes nothing, which Diesel cannot write as an update: a patch that is empty,
    /// or names only fields this server does not know, which it ignores.
    pub fn is_empty(&self) -> bool {
        let Self {
            name,
            icon,
            default_channel,
            suppress_join_messages,
        } = self;
        name.is_none()
            && icon.is_none()
            && default_channel.is_none()
            && suppress_join_messages.is_none()
    }
}

pub async fn update_community(
    state: &GlobalServerContext,
    caller: UserId,
    id: CommunityId,
    mut command: CommunityUpdateRequest,
) -> crate::error::Result<Community> {
    command.name = command.name.as_deref().map(community_name).transpose()?;
    // A community with a text channel always has a default; another may be chosen, but none
    // may be cleared.
    if command.default_channel == Some(None) {
        return Err(crate::Error::Validation(t!("defaultChannelNotText")));
    }
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, id).await?;
            let changes = CommunityChangeset {
                name: command.name.clone(),
                icon: command.icon,
                default_channel: command.default_channel,
                suppress_join_messages: command.suppress_join_messages,
            };
            let live = community::id.eq(id).and(community::deleted_at.is_null());
            if changes.is_empty() {
                return Ok(community::table
                    .select(Community::as_select())
                    .filter(live)
                    .first(conn.as_mut())
                    .await?);
            }
            // A deployment moderator may rename a community, and do nothing else to it here.
            if !access.has(Permissions::MANAGE_COMMUNITY) {
                let rename_only = command.icon.is_none()
                    && command.default_channel.is_none()
                    && command.suppress_join_messages.is_none();
                if !(access.moderator && rename_only) {
                    return Err(missing(Permissions::MANAGE_COMMUNITY));
                }
                log_moderation(
                    conn.as_mut(),
                    caller,
                    ModerationAction::RenameCommunity,
                    Some(id),
                    None,
                    command.name.clone(),
                )
                .await?;
            }
            // A new icon must be one the caller uploaded; the one it has may stay.
            if let Some(Some(icon)) = command.icon {
                let current: Option<IconId> = community::table
                    .select(community::icon)
                    .filter(community::id.eq(id))
                    .first(conn.as_mut())
                    .await?;
                if current != Some(icon) {
                    crate::icon::require_own(conn.as_mut(), caller, icon, t!("iconMissing"))
                        .await?;
                }
            }
            // Only a channel the caller may view, so none is named that they cannot see.
            if let Some(Some(channel)) = command.default_channel {
                crate::permissions::channel_access(state, conn.as_mut(), caller, channel).await?;
                crate::default_channel::check_candidate(conn.as_mut(), id, channel).await?;
            }
            let Some(community) = diesel::update(community::table)
                .set(changes)
                .filter(live)
                .returning(Community::as_select())
                .load(conn.as_mut())
                .await?
                .into_iter()
                .next()
            else {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            };
            publish_event(
                state,
                conn.as_mut(),
                EventScope::Community(id),
                &ServerEvent::Community(CommunityEvent::Update {
                    id,
                    name: command.name,
                    icon: command.icon,
                    owner: None,
                    default_channel: command.default_channel,
                    suppress_join_messages: command.suppress_join_messages,
                    small: None,
                }),
            )
            .await?;
            Ok(community)
        }
        .scope_boxed()
    })
    .await
}

/// A community the caller belongs to; any other is answered as not found.
pub async fn read_community(
    state: &GlobalServerContext,
    caller: UserId,
    id: CommunityId,
) -> crate::error::Result<Community> {
    require_member(state.connection_pool.get().await?.as_mut(), caller, id).await?;
    Community::load_from_db(state, id).await
}

/// The communities named in `ids` that still exist, for a deployment reviewer who need not
/// belong to them (`app::report`); the caller has decided who may.
pub async fn read_communities(
    state: &GlobalServerContext,
    ids: &[CommunityId],
) -> crate::error::Result<Vec<Community>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(community::table
        .select(Community::as_select())
        .filter(
            community::id
                .eq_any(ids)
                .and(community::deleted_at.is_null()),
        )
        .load(state.connection_pool.get().await?.as_mut())
        .await?)
}

/// The community an invite leads to, which holding its code is enough to see.
pub async fn read_invited_community(
    state: &GlobalServerContext,
    id: CommunityId,
) -> crate::error::Result<Community> {
    Community::load_from_db(state, id).await
}

/// Deletes a community. Only its owner may, or a deployment moderator.
pub async fn delete_community(
    state: &GlobalServerContext,
    caller: UserId,
    id: CommunityId,
) -> crate::error::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, id).await?;
            if !access.owner {
                if !access.moderator {
                    return Err(crate::Error::Forbidden(t!("permissionOwnerOnly")));
                }
                log_moderation(
                    conn.as_mut(),
                    caller,
                    ModerationAction::DeleteCommunity,
                    Some(id),
                    None,
                    None,
                )
                .await?;
            }
            mark_deleted(state, conn.as_mut(), id).await
        }
        .scope_boxed()
    })
    .await
}

/// Marks the community deleted inside the caller's transaction, forgets what plugins kept about
/// it, and announces it, which takes everyone out of its calls once it commits
/// (`app::events::rechecks_of`). Refuses a community already deleted as not found.
pub async fn mark_deleted(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    id: CommunityId,
) -> crate::error::Result<()> {
    let deleted = diesel::update(community::table)
        .set(community::deleted_at.eq(diesel::dsl::now))
        .filter(community::id.eq(id).and(community::deleted_at.is_null()))
        .execute(conn)
        .await?;
    if deleted == 0 {
        return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
    }
    crate::plugin::storage::forget(conn, crate::plugin::storage::Scope::Community(id)).await?;
    publish_event(
        state,
        conn,
        EventScope::Community(id),
        &ServerEvent::Community(CommunityEvent::Delete { id }),
    )
    .await
}

/// What became of a request to join a community.
pub enum Joining {
    /// The membership made, as the event carried it.
    Joined(message_enum::UserCommunity),
    /// The membership the user already had, which nothing was done to.
    AlreadyMember(message_enum::UserCommunity),
}

/// Adds `user` to the community with an invite to it. Someone already in it is answered with
/// the membership they have, before the limit on communities is looked at, which joining
/// again adds nothing toward.
pub async fn join_community(
    state: &GlobalServerContext,
    user: UserId,
    community: CommunityId,
    invite_code: String,
) -> crate::error::Result<Joining> {
    let mut conn = state.connection_pool.get().await?;
    let joining = conn
        .transaction(|conn| {
            async move {
                let invite_community = crate::invite::validate_invite(conn, &invite_code).await?;
                if invite_community != community {
                    return Err(crate::Error::Validation(t!("inviteCodeCommunityMismatch")));
                }
                if let Some(membership) = membership_of(conn, user, community).await? {
                    return Ok(Joining::AlreadyMember(membership));
                }
                let membership =
                    add_member(state, conn, user, community, &[], MembershipCap::Enforced).await?;
                crate::default_channel::announce_join(state, conn, user, community).await?;
                Ok(Joining::Joined(membership))
            }
            .scope_boxed()
        })
        .await?;
    if matches!(joining, Joining::Joined(_)) {
        crate::large_community::after_join(state, community).await;
    }
    Ok(joining)
}

/// Whether an addition counts toward `[limits] max_communities_per_user`, the most communities
/// a user may belong to. Every caller of [`add_member`] says which, so a new way in cannot
/// leave it undecided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipCap {
    /// Refused once the user belongs to as many communities as a user may
    /// ([`ensure_room_within`]).
    Enforced,
    /// Not counted, for the reason given.
    Exempt(CapExemption),
}

/// Why an addition is not counted toward the cap. Each is a bot, which serves many communities
/// as no person does; what is about a bot reaches its communities through jobs, a batch at a
/// time (`profile_fanout`), rather than inside the request that changes it. `add_member` refuses
/// an exemption for anyone but a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapExemption {
    /// A bot added by someone who may add bots (`bot::add_to_community`).
    Bot,
    /// A plugin's principal, joining a community that turns its plugin on
    /// (`plugin::principal::join`).
    PluginPrincipal,
}

/// Refuses `user` another community once they belong to `cap`. A deleted community counts for
/// nothing. The user's row is held until the caller's transaction ends, so two of their joins
/// at once take turns rather than both passing the count; `add_member` takes it before the
/// community's row, the order every way in takes the two.
async fn ensure_room_within(
    conn: &mut AsyncPgConnection,
    user: UserId,
    cap: u32,
) -> crate::Result<()> {
    aspen_schema::user::table
        .select(aspen_schema::user::id)
        .filter(aspen_schema::user::id.eq(user))
        .for_no_key_update()
        .first::<UserId>(conn)
        .await?;
    let held: i64 = community_user::table
        .filter(community_user::user.eq(user))
        .filter(community_user::community.eq_any(live()))
        .count()
        .get_result(conn)
        .await?;
    if held >= i64::from(cap) {
        return Err(crate::Error::Validation(t!("communityLimit", max = cap)));
    }
    Ok(())
}

/// Refuses `user` another community as `cap` says, `most` being the most a user may belong to;
/// an exemption only for a bot.
async fn within_cap(
    conn: &mut AsyncPgConnection,
    user: UserId,
    cap: MembershipCap,
    most: u32,
) -> crate::Result<()> {
    match cap {
        MembershipCap::Enforced => ensure_room_within(conn, user, most).await,
        MembershipCap::Exempt(CapExemption::Bot | CapExemption::PluginPrincipal) => {
            let bot: bool = aspen_schema::user::table
                .select(aspen_schema::user::bot)
                .filter(aspen_schema::user::id.eq(user))
                .first(conn)
                .await?;
            if bot {
                Ok(())
            } else {
                Err(crate::Error::Forbidden(std::borrow::Cow::Borrowed(
                    "only a bot's membership is exempt from the cap on communities",
                )))
            }
        }
    }
}

/// Adds `user` to `community` holding `roles` besides everyone's, at the end of their own list,
/// and announces the membership. `cap` says whether it counts toward the most communities a user
/// may belong to; when it does, call it before anything holds the community's row
/// (`hold_for_count`), since it holds the user's first.
pub async fn add_member(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user: UserId,
    community: CommunityId,
    roles: &[RoleId],
    cap: MembershipCap,
) -> crate::Result<message_enum::UserCommunity> {
    let membership = insert_member(
        state,
        conn,
        user,
        community,
        roles,
        cap,
        state.config.limits.max_communities_per_user,
    )
    .await?;
    crate::user_status::list_in_community(state, user, community);
    Ok(membership)
}

/// What [`add_member`] does in the database, `most` being the most communities a user may
/// belong to.
async fn insert_member(
    publisher: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    user: UserId,
    community: CommunityId,
    roles: &[RoleId],
    cap: MembershipCap,
    most: u32,
) -> crate::Result<message_enum::UserCommunity> {
    within_cap(conn, user, cap, most).await?;
    // Every way in passes here, so a deleted community refuses them all. The row is held until
    // the membership commits, so a deletion running beside it waits and is announced after it.
    community::table
        .select(community::id)
        .filter(
            community::id
                .eq(community)
                .and(community::deleted_at.is_null()),
        )
        .for_share()
        .first::<CommunityId>(conn)
        .await?;
    // Likewise a standing ban.
    crate::ban::check_not_banned(conn, community, user).await?;
    let last: Option<i32> = community_user::table
        .filter(community_user::user.eq(user))
        .select(diesel::dsl::max(community_user::sort_index))
        .first(conn)
        .await?;
    let sort_index = last.map_or(0, |last| last + 1);
    diesel::insert_into(community_user::table)
        .values(&CommunityUser {
            user,
            community,
            sort_index,
            nickname: None,
        })
        .execute(conn)
        .await?;
    let rows: Vec<_> = roles
        .iter()
        .map(|role| {
            (
                community_member_role::user.eq(user),
                community_member_role::community.eq(community),
                community_member_role::role.eq(*role),
            )
        })
        .collect();
    if !rows.is_empty() {
        diesel::insert_into(community_member_role::table)
            .values(rows)
            .execute(conn)
            .await?;
    }
    let membership = message_enum::UserCommunity {
        community,
        user,
        sort_index: Some(sort_index),
        roles: roles.to_vec(),
        nickname: None,
    };
    let event = ServerEvent::UserCommunity(UserCommunityEvent::Create(membership.clone()));
    crate::publish_event(
        publisher,
        conn,
        EventScope::Membership { community, user },
        &event,
    )
    .await?;
    Ok(membership)
}

/// The caller's membership of a community, or `NotFound` when they are not a member.
pub async fn read_membership(
    state: &GlobalServerContext,
    user: UserId,
    community: CommunityId,
) -> crate::error::Result<message_enum::UserCommunity> {
    let mut conn = state.connection_pool.get().await?;
    membership_of(conn.as_mut(), user, community)
        .await?
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))
}

/// `user`'s membership of `community` as they see it themselves, if they have one.
async fn membership_of(
    conn: &mut AsyncPgConnection,
    user: UserId,
    community: CommunityId,
) -> crate::Result<Option<message_enum::UserCommunity>> {
    let row: Option<CommunityUser> = community_user::table
        .select(CommunityUser::as_select())
        .filter(
            community_user::community
                .eq(community)
                .and(community_user::user.eq(user)),
        )
        .first(conn)
        .await
        .optional()?;
    let Some(row) = row else {
        return Ok(None);
    };
    let roles = crate::role::roles_of_members(conn, &[(community, user)])
        .await?
        .remove(&(community, user))
        .unwrap_or_default();
    Ok(Some(message_enum::UserCommunity {
        community: row.community,
        user: row.user,
        sort_index: Some(row.sort_index),
        roles,
        nickname: row.nickname,
    }))
}

/// Checks a nickname, which must be non-blank and no longer than a display name when set, and
/// trims it; `None` clears it.
fn checked_nickname(nickname: Option<String>) -> crate::Result<Option<String>> {
    let Some(nickname) = nickname else {
        return Ok(None);
    };
    let nickname = nickname.trim();
    if nickname.is_empty() || nickname.chars().count() > crate::user::DISPLAY_NAME_MAX_CHARS {
        return Err(crate::Error::Validation(t!(
            "nicknameLength",
            max = crate::user::DISPLAY_NAME_MAX_CHARS
        )));
    }
    Ok(Some(nickname.to_string()))
}

/// A membership patch's list position: absent is unchanged, and `null` is refused, since a
/// community always has a place in its member's list.
fn list_position(sort_index: Option<Option<i32>>) -> crate::error::Result<Option<i32>> {
    match sort_index {
        Some(None) => Err(crate::Error::Validation(t!("sortIndexCleared"))),
        Some(Some(index)) => Ok(Some(index)),
        None => Ok(None),
    }
}

/// Changes `user`'s own membership: where the community sits in their list, and their nickname
/// there, which takes Change nickname to set but nothing to clear. Absent fields are unchanged,
/// and a list position is never cleared, so `Some(None)` for it is refused. Announces what
/// changed, the list position to them alone, and returns the membership.
pub async fn update_membership(
    state: &GlobalServerContext,
    user: UserId,
    community: CommunityId,
    sort_index: Option<Option<i32>>,
    nickname: Option<Option<String>>,
) -> crate::error::Result<message_enum::UserCommunity> {
    let sort_index = list_position(sort_index)?;
    let nickname = nickname.map(checked_nickname).transpose()?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let row: CommunityUser = community_user::table
                .select(CommunityUser::as_select())
                .filter(
                    community_user::community
                        .eq(community)
                        .and(community_user::user.eq(user)),
                )
                .for_update()
                .first(conn.as_mut())
                .await?;
            if let Some(Some(_)) = &nickname {
                require_member(conn.as_mut(), user, community)
                    .await?
                    .require(Permissions::CHANGE_NICKNAME)?;
            }
            let sort_index = sort_index.filter(|index| *index != row.sort_index);
            let nickname = nickname.filter(|nickname| *nickname != row.nickname);
            if sort_index.is_some() || nickname.is_some() {
                #[derive(AsChangeset)]
                #[diesel(table_name = community_user)]
                struct Change {
                    sort_index: Option<i32>,
                    nickname: Option<Option<String>>,
                }
                diesel::update(community_user::table)
                    .filter(
                        community_user::community
                            .eq(community)
                            .and(community_user::user.eq(user)),
                    )
                    .set(Change {
                        sort_index,
                        nickname: nickname.clone(),
                    })
                    .execute(conn.as_mut())
                    .await?;
                publish_event(
                    state,
                    conn.as_mut(),
                    EventScope::Membership { community, user },
                    &ServerEvent::UserCommunity(UserCommunityEvent::Update {
                        community,
                        user,
                        sort_index: sort_index.map(Some),
                        roles: None,
                        nickname: nickname.clone(),
                    }),
                )
                .await?;
            }
            let roles = crate::role::roles_of_members(conn.as_mut(), &[(community, user)])
                .await?
                .remove(&(community, user))
                .unwrap_or_default();
            Ok(message_enum::UserCommunity {
                community,
                user,
                sort_index: Some(sort_index.unwrap_or(row.sort_index)),
                roles,
                nickname: nickname.unwrap_or(row.nickname),
            })
        }
        .scope_boxed()
    })
    .await
}

/// Clears `member`'s nickname in `community`, if they have one, and announces it, inside the
/// caller's transaction, with no checks. Returns whether there was one to clear.
pub async fn erase_nickname(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    member: UserId,
) -> crate::Result<bool> {
    let cleared = diesel::update(community_user::table)
        .filter(
            community_user::community
                .eq(community)
                .and(community_user::user.eq(member))
                .and(community_user::nickname.is_not_null()),
        )
        .set(community_user::nickname.eq(None::<String>))
        .execute(conn)
        .await?;
    if cleared > 0 {
        publish_event(
            state,
            conn,
            EventScope::Membership {
                community,
                user: member,
            },
            &ServerEvent::UserCommunity(UserCommunityEvent::Update {
                community,
                user: member,
                sort_index: None,
                roles: None,
                nickname: Some(None),
            }),
        )
        .await?;
    }
    Ok(cleared > 0)
}

/// Takes the caller out of a community. Its owner cannot leave; they must hand it on first.
pub async fn leave_community(
    state: &GlobalServerContext,
    user: UserId,
    community: CommunityId,
) -> crate::error::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    if let Some(access) = community_access(conn.as_mut(), user, community).await?
        && access.owner
    {
        return Err(crate::Error::Validation(t!("ownerCannotLeave")));
    }
    end_membership(state, conn.as_mut(), user, community).await
}

/// Ends `user`'s membership of `community`, and with it every role they held there, announcing
/// it in the same transaction; a bot's own role there goes too. Nothing happens when they are
/// not a member.
pub async fn end_membership(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    user: UserId,
    community: CommunityId,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            let deleted = diesel::delete(community_user::table)
                .filter(
                    community_user::community
                        .eq(community)
                        .and(community_user::user.eq(user)),
                )
                .execute(conn)
                .await?;
            if deleted > 0 {
                let event =
                    ServerEvent::UserCommunity(UserCommunityEvent::Delete { community, user });
                crate::publish_event(
                    state,
                    conn,
                    EventScope::Membership { community, user },
                    &event,
                )
                .await?;
                crate::role::delete_bot_role(state, conn, community, user).await?;
                crate::message::held::drop_held_by(
                    conn,
                    user,
                    crate::message::held::HeldScope::Community { community },
                )
                .await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// Members a single community read returns, capped so a large community cannot make its member
/// list unbounded; which ones is [`read_community_members`].
pub const MEMBERS_PER_COMMUNITY: i64 = 100;

/// One row of [`read_community_members`]: a member together with the community the row was
/// selected for. A user in several of the requested communities appears once per community.
#[derive(Debug, QueryableByName)]
pub struct CommunityMember {
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    pub community: CommunityId,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    pub sort_index: i32,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    pub nickname: Option<String>,
    #[diesel(embed)]
    pub user: crate::user::UserPg,
}

/// A membership as [`read_community_members`] returns it.
pub struct Membership {
    pub community: CommunityId,
    pub user: crate::user::User,
    /// Where the community sits in this user's own list, for the caller's own membership only:
    /// it is theirs alone.
    pub sort_index: Option<i32>,
    /// The roles they hold there besides everyone's, lowest first.
    pub roles: Vec<RoleId>,
    /// Their name in the community, shown there in place of their display name.
    pub nickname: Option<String>,
}

/// The member sample of each of `communities`, at most [`MEMBERS_PER_COMMUNITY`] per community,
/// grouped by community and in order of priority within each group. Those with a connection
/// (online or away, `app::user_status::connected_members`) come first, and among them those
/// holding a role shown apart, by the rank of their highest such role, even when they fill the
/// whole sample; then the rest, each by when they were last seen, less those who blocked the
/// caller, whose `last_seen_at` would tell the caller when they come and go (they are left out of
/// the connected too, `app::user_status::presence_visible`). The caller's own membership
/// of each community is always among them, wherever they rank, because their memberships carry
/// the order of their own community list. One query serves any number of communities, and its
/// work grows with who is connected and the sample's size, never with how many members there
/// are: the connected are ranked from the pairs Valkey named, and the rest are the first few
/// through `community_user_recent`, each community's most recently seen.
pub async fn read_community_members(
    state: &GlobalServerContext,
    caller: UserId,
    communities: &[CommunityId],
) -> crate::error::Result<Vec<Membership>> {
    use diesel::sql_types::{Array, BigInt, Uuid};

    if communities.is_empty() {
        return Ok(Vec::new());
    }
    // Each community's connected members, as (community, user) pairs, less those who blocked the
    // caller (`app::user_status::presence_visible`).
    let connected = try_join_all(
        communities
            .iter()
            .map(|community| crate::user_status::connected_members(state, *community)),
    )
    .await?;
    let mut conn = state.connection_pool.get().await?;
    let blockers: HashSet<UserId> = if connected.iter().any(|members| !members.is_empty()) {
        aspen_schema::user_block::table
            .select(aspen_schema::user_block::blocker)
            .filter(aspen_schema::user_block::blocked.eq(caller))
            .load::<UserId>(conn.as_mut())
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };
    let (pair_communities, pair_users): (Vec<uuid::Uuid>, Vec<uuid::Uuid>) = communities
        .iter()
        .zip(&connected)
        .flat_map(|(community, members)| {
            members
                .iter()
                .filter(|user| !blockers.contains(user))
                .map(move |user| (community.0, user.0))
        })
        .unzip();
    let rows: Vec<CommunityMember> = diesel::sql_query(
        r#"
        WITH connected AS MATERIALIZED (
            SELECT * FROM unnest($4::uuid[], $5::uuid[]) AS k(community, "user")
        ),
        candidate AS (
            SELECT cu.community, cu."user", 0 AS tier,
                   (SELECT max(r.position)
                    FROM community_member_role mr
                    JOIN community_role r ON r.id = mr.role
                    WHERE mr.community = cu.community AND mr."user" = cu."user" AND r.hoist
                   ) AS rank,
                   cu.last_seen_at
            FROM connected k
            JOIN community_user cu ON cu.community = k.community AND cu."user" = k."user"
            UNION ALL
            SELECT recent.community, recent."user", 1, NULL, recent.last_seen_at
            FROM unnest($1::uuid[]) AS c(id)
            CROSS JOIN LATERAL (
                SELECT cu.community, cu."user", cu.last_seen_at
                FROM community_user cu
                WHERE cu.community = c.id
                  AND NOT EXISTS (
                      SELECT 1 FROM user_block b WHERE b.blocker = cu."user" AND b.blocked = $3
                  )
                ORDER BY cu.last_seen_at DESC, cu."user"
                LIMIT $2 * 2
            ) recent
            WHERE NOT EXISTS (
                SELECT 1 FROM connected k
                WHERE k.community = recent.community AND k."user" = recent."user"
            )
        ),
        ranked AS (
            SELECT community, "user",
                   ROW_NUMBER() OVER (
                       PARTITION BY community
                       ORDER BY tier, rank DESC NULLS LAST, last_seen_at DESC, "user"
                   ) AS priority
            FROM candidate
        ),
        picked AS (
            SELECT DISTINCT ON (community, "user") community, "user", priority
            FROM (
                SELECT community, "user", priority FROM ranked WHERE priority <= $2
                UNION ALL
                SELECT community, "user", 2147483647 FROM community_user
                WHERE "user" = $3 AND community = ANY($1)
            ) both_ways
            ORDER BY community, "user", priority
        )
        SELECT cu.community, cu.sort_index, cu.nickname, u.id, u.name, u.password_hash, u.icon,
               u.created_at, u.last_seen_at, u.deleted_at, u.display_name, u.pronouns, u.bio,
               u.status_text, u.status_emoji, u.bot, u.system, u.bot_owner, u.bot_public,
               u.home_domain, u.home_id, u.home_icon, u.name_hue, u.plugin, u.public_email
        FROM picked p
        JOIN community_user cu ON cu.community = p.community AND cu."user" = p."user"
        JOIN "user" u ON u.id = p."user"
        WHERE u.deleted_at IS NULL
        ORDER BY p.community, p.priority
        "#,
    )
    .bind::<Array<Uuid>, _>(communities.iter().map(|c| c.0).collect::<Vec<_>>())
    .bind::<BigInt, _>(MEMBERS_PER_COMMUNITY)
    .bind::<Uuid, _>(caller.0)
    .bind::<Array<Uuid>, _>(pair_communities)
    .bind::<Array<Uuid>, _>(pair_users)
    .load(conn.as_mut())
    .await?;
    memberships_of(state, conn.as_mut(), caller, rows).await
}

/// Member rows as memberships, as `caller` may see them: with the roles each holds and their
/// online status, and the list position only of the caller's own.
async fn memberships_of(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    caller: UserId,
    rows: Vec<CommunityMember>,
) -> crate::Result<Vec<Membership>> {
    let mut memberships = with_roles(conn, rows).await?;
    let ids: Vec<UserId> = memberships.iter().map(|m| m.user.user_pg.id).collect();
    let statuses = crate::user_status::statuses_for(state, conn, caller, ids).await?;
    for (membership, (_, online_status)) in memberships.iter_mut().zip(statuses) {
        membership.user.online_status = online_status;
        if membership.user.user_pg.id != caller {
            membership.sort_index = None;
        }
    }
    Ok(memberships)
}

/// Member rows as memberships with the roles each holds, each `offline` and with its list
/// position, which [`memberships_of`] and [`announced_authors_memberships`] then settle for
/// whom they are read.
async fn with_roles(
    conn: &mut AsyncPgConnection,
    rows: Vec<CommunityMember>,
) -> crate::Result<Vec<Membership>> {
    let keys: Vec<(CommunityId, UserId)> = rows
        .iter()
        .map(|row| (row.community, row.user.id))
        .collect();
    let mut roles = crate::role::roles_of_members(conn, &keys).await?;
    Ok(rows
        .into_iter()
        .map(|row| Membership {
            community: row.community,
            roles: roles
                .remove(&(row.community, row.user.id))
                .unwrap_or_default(),
            nickname: row.nickname,
            sort_index: Some(row.sort_index),
            user: crate::user::User {
                user_pg: row.user,
                online_status: UserOnlineStatus::Offline,
            },
        })
        .collect())
}

/// The most results one page of a member search holds.
pub const MAX_MEMBER_PAGE: i64 = 50;

/// `text` as a pattern over a membership's `search_name`: any part of any of the member's names,
/// or for fewer than `admin::MIN_CONTAINS_CHARS` characters the start of one, each of which
/// follows a space there. The trigram index `community_user_search` serves both. It is in the
/// case `text` was written in, and `search_name` is lowered by the database, so the query
/// lowers it there too (`admin::like_pattern`).
fn member_pattern(text: Option<&str>) -> crate::Result<Option<String>> {
    let Some(pattern) = crate::admin::like_pattern(text)? else {
        return Ok(None);
    };
    Ok(Some(match pattern.strip_prefix('%') {
        Some(_) => pattern,
        None => format!("% {pattern}"),
    }))
}

/// Where a member stands in a search, the columns it is ordered by: the name the community
/// shows them by, as `community_user.shown_name` holds it, and their id. A search's cursor.
#[derive(serde::Serialize, serde::Deserialize)]
struct MemberPosition(String, UserId);

#[derive(QueryableByName)]
struct SearchedMember {
    #[diesel(embed)]
    member: CommunityMember,
    #[diesel(sql_type = diesel::sql_types::Text)]
    shown_name: String,
}

/// One page of `community`'s members whose username, display name, or nickname there contains
/// `search` (or, for one or two characters, starts with it), by the name the community shows:
/// `limit` of them, after the place `cursor` holds when given, which is the `next_cursor` of the
/// page before. Read through `community_user_by_shown_name` and `community_user_search`, so a
/// page costs the same however large the community.
///
/// In a community no bigger than the member sample (`MEMBERS_PER_COMMUNITY`), which every
/// member already reads whole, anyone in it may search. In a larger one only those who act on
/// members may: its owner, a deployment moderator, and holders of Assign roles, Remove members,
/// Manage channels, or Manage categories (whose access settings name members). Everyone else
/// sees the sample and no more, so a large community's full membership cannot be listed by any
/// member, a page or a search at a time.
pub async fn search_community_members(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    search: Option<&str>,
    cursor: Option<&str>,
    limit: i64,
) -> crate::Result<Paged<Membership>> {
    let pattern = member_pattern(search)?;
    let after = cursor.map(member_position).transpose()?;
    let mut conn = state.connection_pool.get().await?;
    let access = require_member(conn.as_mut(), caller, community).await?;
    let privileged = access.owner
        || access.moderator
        || [
            Permissions::ASSIGN_ROLES,
            Permissions::REMOVE_MEMBERS,
            Permissions::MANAGE_CHANNELS,
            Permissions::MANAGE_CATEGORIES,
        ]
        .into_iter()
        .any(|p| access.has(p));
    if !privileged {
        // Counted only as far as the answer needs: whether there are more than the sample.
        let members: Vec<UserId> = community_user::table
            .select(community_user::user)
            .filter(community_user::community.eq(community))
            .limit(MEMBERS_PER_COMMUNITY + 1)
            .load(conn.as_mut())
            .await?;
        if members.len() as i64 > MEMBERS_PER_COMMUNITY {
            return Err(crate::Error::Forbidden(t!("memberSearchRefused")));
        }
    }
    let page = search_page(conn.as_mut(), community, pattern, after, limit).await?;
    Ok(Paged {
        items: memberships_of(state, conn.as_mut(), caller, page.items).await?,
        next_cursor: page.next_cursor,
    })
}

/// The place a member search's cursor holds.
fn member_position(cursor: &str) -> crate::Result<MemberPosition> {
    let position: MemberPosition = crate::cursor::decode(List::Members, cursor)?;
    // PostgreSQL takes no text holding U+0000, and no shown name holds one.
    if position.0.contains('\0') {
        return Err(crate::Error::Validation(t!("cursorInvalid")));
    }
    Ok(position)
}

/// The rows of one page of a member search and the cursor of the next, by `shown_name` and
/// then id, after `after`. The place is compared as a row value against the cursor's own, the
/// two columns `community_user_by_shown_name` orders a community by, so the page starts where
/// the index says, whether or not that member is still there or still shown by that name.
async fn search_page(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    pattern: Option<String>,
    after: Option<MemberPosition>,
    limit: i64,
) -> crate::Result<Paged<CommunityMember>> {
    use diesel::sql_types::{BigInt, Nullable, Text, Uuid};
    let limit = limit.clamp(1, MAX_MEMBER_PAGE);
    // The comparison is in the statement only when there is a cursor: behind
    // `$4 IS NULL OR …` a plan made for any parameters could not start the index scan at it.
    let after_clause = if after.is_some() {
        r#"AND (cu.shown_name, cu."user") > ($4, $5)"#
    } else {
        ""
    };
    let query = diesel::sql_query(format!(
        r#"
        SELECT cu.community, cu.sort_index, cu.nickname, cu.shown_name, u.id, u.name,
               u.password_hash, u.icon, u.created_at, u.last_seen_at, u.deleted_at,
               u.display_name, u.pronouns, u.bio, u.status_text, u.status_emoji, u.bot, u.system,
               u.bot_owner, u.bot_public, u.home_domain, u.home_id, u.home_icon, u.name_hue,
               u.plugin, u.public_email
        FROM community_user cu
        JOIN "user" u ON u.id = cu."user"
        WHERE cu.community = $1 AND u.deleted_at IS NULL
          AND ($2::text IS NULL OR cu.search_name LIKE lower($2))
          {after_clause}
        ORDER BY cu.shown_name, cu."user"
        LIMIT $3
        "#
    ))
    .into_boxed::<diesel::pg::Pg>()
    .bind::<Uuid, _>(community.0)
    .bind::<Nullable<Text>, _>(pattern)
    // One past the page, which says whether another follows.
    .bind::<BigInt, _>(limit + 1);
    let query = match after {
        Some(MemberPosition(name, user)) => query.bind::<Text, _>(name).bind::<Uuid, _>(user.0),
        None => query,
    };
    let rows: Vec<SearchedMember> = query.load(conn).await?;
    let page = crate::cursor::cut(List::Members, rows, limit as usize, |last| {
        MemberPosition(last.shown_name.clone(), last.member.user.id)
    });
    Ok(Paged {
        items: page.items.into_iter().map(|row| row.member).collect(),
        next_cursor: page.next_cursor,
    })
}

/// The member sample of one community, for a member of it (or a deployment moderator).
pub async fn read_community_sample(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
) -> crate::error::Result<Vec<Membership>> {
    require_member(
        state.connection_pool.get().await?.as_mut(),
        caller,
        community,
    )
    .await?;
    read_community_members(state, caller, &[community]).await
}

/// The memberships of the people who wrote messages, each of the community its channel is in (a
/// thread's included), with the roles they hold there: what a reader needs to draw an author's
/// name in their roles' colour, whether or not they are in the member sample. `written` pairs
/// each channel with an author; whoever reads a channel's messages may see the roles of those
/// who wrote them, so the caller's having read them is the check. Authors of DMs, and those who
/// have since left, have none.
pub async fn read_authors_memberships(
    state: &GlobalServerContext,
    caller: UserId,
    written: &[(ChannelId, UserId)],
) -> crate::Result<Vec<Membership>> {
    if written.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    let rows = authors_member_rows(conn.as_mut(), written).await?;
    memberships_of(state, conn.as_mut(), caller, rows).await
}

/// [`read_authors_memberships`] as a message's `create` event carries them to everyone who may
/// view its channel, read on `conn` inside the transaction that posts it: no one's list position,
/// and everyone `offline`, since whose presence a reader may learn is the reader's to ask
/// (`app::user_status::statuses_for`).
pub(crate) async fn announced_authors_memberships(
    conn: &mut AsyncPgConnection,
    written: &[(ChannelId, UserId)],
) -> crate::Result<Vec<Membership>> {
    if written.is_empty() {
        return Ok(Vec::new());
    }
    let rows = authors_member_rows(conn, written).await?;
    let mut memberships = with_roles(conn, rows).await?;
    for membership in &mut memberships {
        membership.sort_index = None;
    }
    Ok(memberships)
}

/// The member rows [`read_authors_memberships`] reads.
async fn authors_member_rows(
    conn: &mut AsyncPgConnection,
    written: &[(ChannelId, UserId)],
) -> crate::Result<Vec<CommunityMember>> {
    use diesel::sql_types::{Array, Uuid};
    let (channels, authors): (Vec<uuid::Uuid>, Vec<uuid::Uuid>) =
        written.iter().map(|(c, u)| (c.0, u.0)).unzip();
    Ok(diesel::sql_query(
        r#"
        SELECT DISTINCT cu.community, cu.sort_index, cu.nickname, u.id, u.name, u.password_hash, u.icon,
               u.created_at, u.last_seen_at, u.deleted_at, u.display_name, u.pronouns, u.bio,
               u.status_text, u.status_emoji, u.bot, u.system, u.bot_owner, u.bot_public,
               u.home_domain, u.home_id, u.home_icon, u.name_hue, u.plugin,
               u.public_email
        FROM unnest($1::uuid[], $2::uuid[]) AS written(channel, author)
        JOIN channel c ON c.id = written.channel
        JOIN community_user cu ON cu.community = c.community AND cu."user" = written.author
        JOIN "user" u ON u.id = cu."user"
        WHERE u.deleted_at IS NULL
        "#,
    )
    .bind::<Array<Uuid>, _>(channels)
    .bind::<Array<Uuid>, _>(authors)
    .load(conn)
    .await?)
}

/// One member of `community`, with their roles, for a member of it (or a deployment moderator):
/// who reads someone's messages there may see what roles they hold, whether or not they are in
/// the member sample. Someone who is not a member is not found.
pub async fn read_community_member(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    member: UserId,
) -> crate::Result<Membership> {
    use diesel::sql_types::Uuid;
    let mut conn = state.connection_pool.get().await?;
    require_member(conn.as_mut(), caller, community).await?;
    let rows: Vec<CommunityMember> = diesel::sql_query(
        r#"
        SELECT cu.community, cu.sort_index, cu.nickname, u.id, u.name, u.password_hash, u.icon, u.created_at,
               u.last_seen_at, u.deleted_at, u.display_name, u.pronouns, u.bio, u.status_text,
               u.status_emoji, u.bot, u.system, u.bot_owner, u.bot_public, u.home_domain,
               u.home_id, u.home_icon, u.name_hue, u.plugin,
               u.public_email
        FROM community_user cu
        JOIN "user" u ON u.id = cu."user"
        WHERE cu.community = $1 AND cu."user" = $2 AND u.deleted_at IS NULL
        "#,
    )
    .bind::<Uuid, _>(community.0)
    .bind::<Uuid, _>(member.0)
    .load(conn.as_mut())
    .await?;
    memberships_of(state, conn.as_mut(), caller, rows)
        .await?
        .pop()
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))
}

impl Community {
    /// The community's wire record, which says whether it is small by the deployment's
    /// threshold of the moment.
    pub fn record(self, state: &GlobalServerContext) -> aspen_wire::message_enum::Community {
        aspen_wire::message_enum::Community {
            small: crate::large_community::small(state, self.large_at),
            id: self.id,
            name: self.name,
            icon: self.icon.map(|i| *i.id()),
            owner: self.owner,
            default_channel: self.default_channel,
            suppress_join_messages: self.suppress_join_messages,
        }
    }
}

impl From<&Membership> for aspen_wire::message_enum::UserCommunity {
    fn from(membership: &Membership) -> Self {
        aspen_wire::message_enum::UserCommunity {
            community: membership.community,
            user: membership.user.user_pg.id,
            sort_index: membership.sort_index,
            roles: membership.roles.clone(),
            nickname: membership.nickname.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::list_position;

    #[test]
    fn a_list_position_is_moved_or_left_never_cleared() {
        assert_eq!(list_position(None).unwrap(), None);
        assert_eq!(list_position(Some(Some(-3))).unwrap(), Some(-3));
        assert!(matches!(
            list_position(Some(None)),
            Err(crate::Error::Validation(_))
        ));
    }
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use diesel_async::SimpleAsyncConnection;

    const COMMUNITY: &str = "5ea7c400-0000-4000-8000-000000000001";

    fn id(n: u8) -> String {
        format!("5ea7c400-0000-4000-8000-0000000001{n:02x}")
    }

    /// A connection to the database `DATABASE_URL` names, inside a transaction that is never
    /// committed, with a community of members named as `names`, the n-th with the id `id(n)`;
    /// `None` without one, when the test checks nothing.
    async fn community_of(names: &[&str]) -> Option<AsyncPgConnection> {
        let url = crate::database::test_database_url()?;
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        conn.batch_execute(&format!(
            "INSERT INTO community (id, name) VALUES ('{COMMUNITY}', 'c');"
        ))
        .await
        .unwrap();
        for (n, name) in names.iter().enumerate() {
            let user = id(n as u8);
            conn.batch_execute(&format!(
                r#"INSERT INTO "user" (id, name, display_name, password_hash, created_at, last_seen_at)
                     VALUES ('{user}', 'member{n}', '{name}', '', now(), now());
                 INSERT INTO community_user ("user", community) VALUES ('{user}', '{COMMUNITY}');"#,
            ))
            .await
            .unwrap();
        }
        Some(conn)
    }

    /// The display names of one page of a search for `pattern`, and the next page's cursor.
    async fn page(
        conn: &mut AsyncPgConnection,
        pattern: Option<&str>,
        cursor: Option<&str>,
        limit: i64,
    ) -> (Vec<String>, Option<String>) {
        let page = search_page(
            conn,
            CommunityId(COMMUNITY.parse().unwrap()),
            member_pattern(pattern).unwrap(),
            cursor.map(|c| member_position(c).unwrap()),
            limit,
        )
        .await
        .unwrap();
        let names = page
            .items
            .into_iter()
            .map(|row| row.user.display_name.unwrap())
            .collect();
        (names, page.next_cursor)
    }

    /// A search's cursor is a place, not a member: the pages go on after someone who left, or
    /// whom the community now shows by another name, and the last page says it is the last
    /// however many it holds.
    #[tokio::test]
    async fn a_search_pages_past_a_member_who_is_gone() {
        let Some(mut conn) = community_of(&["Ada", "Bea", "Cy", "Dee", "Eve", "Fay"]).await else {
            return;
        };
        let (names, cursor) = page(&mut conn, None, None, 2).await;
        assert_eq!(names, ["Ada", "Bea"]);
        // Bea, whom the cursor was made from, leaves.
        conn.batch_execute(&format!(
            r#"DELETE FROM community_user WHERE "user" = '{}'"#,
            id(1)
        ))
        .await
        .unwrap();
        let (names, cursor) = page(&mut conn, None, cursor.as_deref(), 2).await;
        assert_eq!(names, ["Cy", "Dee"]);
        // Dee takes a nickname that sorts before everyone already read.
        conn.batch_execute(&format!(
            r#"UPDATE community_user SET nickname = 'Abe' WHERE "user" = '{}'"#,
            id(3)
        ))
        .await
        .unwrap();
        // A page as long as its limit with nothing after it is the last.
        let (names, cursor) = page(&mut conn, None, cursor.as_deref(), 2).await;
        assert_eq!(names, ["Eve", "Fay"]);
        assert_eq!(cursor, None);
        let (names, cursor) = page(&mut conn, None, None, 50).await;
        assert_eq!(names, ["Dee", "Ada", "Cy", "Eve", "Fay"]);
        assert_eq!(cursor, None);
    }

    /// Members shown by one name are ordered by id, and a page that ends among them goes on
    /// with the rest; a filtered search pages the same way.
    #[tokio::test]
    async fn a_search_pages_through_members_of_one_name() {
        let Some(mut conn) = community_of(&["Sam", "sam", "SAM", "Tess", "Samir"]).await else {
            return;
        };
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let (names, next) = page(&mut conn, Some("sam"), cursor.as_deref(), 1).await;
            seen.extend(names);
            match next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, ["Sam", "sam", "SAM", "Samir"]);
    }

    /// A user who belongs to `cap` live communities, and to one deleted, which counts for
    /// nothing, on `conn`.
    async fn member_of_many(conn: &mut AsyncPgConnection, cap: u32) -> UserId {
        let user = UserId::new();
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 VALUES ('{user}', 'joiner{user}', '', now(), now())"#,
            user = user.0,
        ))
        .await
        .unwrap();
        for n in 0..=cap {
            let community = CommunityId::new();
            let deleted = if n == cap { "now()" } else { "NULL" };
            conn.batch_execute(&format!(
                r#"INSERT INTO community (id, name, deleted_at) VALUES ('{c}', 'c', {deleted});
                 INSERT INTO community_user ("user", community, sort_index)
                     VALUES ('{user}', '{c}', {n});"#,
                c = community.0,
                user = user.0,
            ))
            .await
            .unwrap();
        }
        user
    }

    /// A user at the cap is refused another community, and one under it is not; a deleted
    /// community they still belong to leaves room.
    #[tokio::test]
    async fn a_user_at_the_cap_is_refused_another_community() {
        let Some(mut conn) = community_of(&[]).await else {
            return;
        };
        let user = member_of_many(&mut conn, 3).await;
        assert!(matches!(
            ensure_room_within(&mut conn, user, 3).await,
            Err(crate::Error::Validation(_))
        ));
        assert!(matches!(
            ensure_room_within(&mut conn, user, 2).await,
            Err(crate::Error::Validation(_))
        ));
        ensure_room_within(&mut conn, user, 4).await.unwrap();
    }

    /// A bot is admitted past the cap when exempt, and refused at it when not; a person is
    /// never exempt.
    #[tokio::test]
    async fn only_a_bot_is_exempt_from_the_cap() {
        let Some(mut conn) = community_of(&[]).await else {
            return;
        };
        let person = member_of_many(&mut conn, 3).await;
        let bot = member_of_many(&mut conn, 3).await;
        conn.batch_execute(&format!(
            r#"UPDATE "user" SET bot = true WHERE id = '{}'"#,
            bot.0
        ))
        .await
        .unwrap();
        let exempt = MembershipCap::Exempt(CapExemption::Bot);
        within_cap(&mut conn, bot, exempt, 3).await.unwrap();
        within_cap(
            &mut conn,
            bot,
            MembershipCap::Exempt(CapExemption::PluginPrincipal),
            3,
        )
        .await
        .unwrap();
        assert!(matches!(
            within_cap(&mut conn, bot, MembershipCap::Enforced, 3).await,
            Err(crate::Error::Validation(_))
        ));
        assert!(matches!(
            within_cap(&mut conn, person, exempt, 3).await,
            Err(crate::Error::Forbidden(_))
        ));
        assert!(matches!(
            within_cap(&mut conn, person, MembershipCap::Enforced, 3).await,
            Err(crate::Error::Validation(_))
        ));
        within_cap(&mut conn, person, MembershipCap::Enforced, 4)
            .await
            .unwrap();
    }

    /// `user`'s row, when no other transaction holds it.
    async fn unheld(conn: &mut AsyncPgConnection, user: UserId) -> Vec<UserId> {
        aspen_schema::user::table
            .select(aspen_schema::user::id)
            .filter(aspen_schema::user::id.eq(user))
            .for_no_key_update()
            .skip_locked()
            .load(conn)
            .await
            .unwrap()
    }

    /// Looking for room holds the user's row until the transaction ends, so a second join of
    /// theirs waits for the first to commit before it counts.
    #[tokio::test]
    async fn looking_for_room_holds_the_user() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        // Committed, so the other connection sees the row; removed at the end.
        let mut other = crate::database::connect(&url).await.unwrap();
        let user = member_of_many(&mut other, 1).await;
        let mut joining = crate::database::connect(&url).await.unwrap();
        joining.batch_execute("BEGIN").await.unwrap();
        ensure_room_within(&mut joining, user, 5).await.unwrap();
        let while_joining = unheld(&mut other, user).await;
        joining.batch_execute("ROLLBACK").await.unwrap();
        let after = unheld(&mut other, user).await;
        other
            .batch_execute(&format!(
                r#"CREATE TEMP TABLE joined AS
                     SELECT community FROM community_user WHERE "user" = '{user}';
                 DELETE FROM community_user WHERE "user" = '{user}';
                 DELETE FROM community WHERE id IN (SELECT community FROM joined);
                 DELETE FROM "user" WHERE id = '{user}';"#,
                user = user.0
            ))
            .await
            .unwrap();
        assert!(while_joining.is_empty(), "the user's row was not held");
        assert_eq!(after, [user]);
    }

    #[test]
    fn a_cursor_of_no_search_is_refused() {
        let refused =
            |cursor: &str| matches!(member_position(cursor), Err(crate::Error::Validation(_)));
        assert!(refused("garbage"));
        assert!(refused(&id(1)));
        // A place of another shape, a name PostgreSQL could not take, and a cursor of another
        // list holding a place of a member's shape.
        assert!(refused(&crate::cursor::encode(
            List::Members,
            &(1_i64, id(1))
        )));
        assert!(refused(&crate::cursor::encode(
            List::Members,
            &("a\0b", id(1))
        )));
        assert!(refused(&crate::cursor::encode(
            List::Voters,
            &("ada", id(1))
        )));
        assert!(!refused(&crate::cursor::encode(
            List::Members,
            &("ada", id(1))
        )));
    }
}

/// What joining, banning, posting, and adding a bot hold against each other, each checked with
/// two connections whose transactions interleave. The rows are committed, since the other
/// connection must see them, and removed at the end.
#[cfg(test)]
mod race_tests {
    use super::*;
    use crate::events::TestBus;
    use diesel_async::SimpleAsyncConnection;
    use std::sync::Arc;

    /// How long a statement that should be waiting on a lock is given to show it is not.
    const WAIT: std::time::Duration = std::time::Duration::from_millis(300);

    /// A community its owner, `banner`, belongs to, with its default roles and a text channel;
    /// `person`, a member when `member` is true; and a bot `banner` owns, in no community.
    struct Stage {
        url: String,
        banner: UserId,
        person: UserId,
        bot: UserId,
        community: CommunityId,
        channel: crate::ChannelId,
    }

    impl Stage {
        async fn new(member: bool) -> Option<Self> {
            let url = crate::database::test_database_url()?;
            let mut conn = crate::database::connect(&url).await.unwrap();
            let stage = Stage {
                url,
                banner: UserId::new(),
                person: UserId::new(),
                bot: UserId::new(),
                community: CommunityId::new(),
                channel: crate::ChannelId::new(),
            };
            conn.batch_execute(&format!(
                r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot, bot_owner)
                     VALUES ('{banner}', 'r{banner}', '', now(), now(), false, NULL),
                            ('{person}', 'r{person}', '', now(), now(), false, NULL),
                            ('{bot}', 'r{bot}', '', now(), now(), true, '{banner}');
                 INSERT INTO community (id, name, owner) VALUES ('{community}', 'c', '{banner}');
                 INSERT INTO community_user ("user", community) VALUES ('{banner}', '{community}');
                 INSERT INTO channel (id, community, name, ty, sort_index)
                     VALUES ('{channel}', '{community}', 'general', 'text', 0);"#,
                banner = stage.banner.0,
                person = stage.person.0,
                bot = stage.bot.0,
                community = stage.community.0,
                channel = stage.channel.0,
            ))
            .await
            .unwrap();
            crate::role::create_default_roles(&mut conn, stage.community)
                .await
                .unwrap();
            if member {
                conn.batch_execute(&format!(
                    r#"INSERT INTO community_user ("user", community) VALUES ('{}', '{}')"#,
                    stage.person.0, stage.community.0
                ))
                .await
                .unwrap();
            }
            Some(stage)
        }

        async fn connect(&self) -> AsyncPgConnection {
            crate::database::connect(&self.url).await.unwrap()
        }

        /// Whether `user` belongs to the community, as committed.
        async fn belongs(&self, user: UserId) -> bool {
            let mut conn = self.connect().await;
            membership_of(&mut conn, user, self.community)
                .await
                .unwrap()
                .is_some()
        }

        async fn remove(self) {
            let mut conn = self.connect().await;
            conn.batch_execute(&format!(
                r#"DELETE FROM job WHERE kind = 'deleteMessagesBy' AND payload::text LIKE '%{person}%';
                 DELETE FROM moderation_log WHERE community = '{community}';
                 DELETE FROM message WHERE channel = '{channel}';
                 DELETE FROM community_member_role WHERE community = '{community}';
                 DELETE FROM community_user WHERE community = '{community}';
                 DELETE FROM channel WHERE id = '{channel}';
                 DELETE FROM community WHERE id = '{community}';
                 DELETE FROM "user" WHERE id IN ('{bot}', '{person}', '{banner}');"#,
                person = self.person.0,
                bot = self.bot.0,
                banner = self.banner.0,
                community = self.community.0,
                channel = self.channel.0,
            ))
            .await
            .unwrap();
        }
    }

    /// Bans `stage.person` as `stage.banner` on `conn`, inside the transaction open there.
    async fn ban(
        bus: &TestBus,
        conn: &mut AsyncPgConnection,
        stage_banner: UserId,
        community: CommunityId,
        person: UserId,
        delete_messages_seconds: Option<u32>,
    ) -> crate::Result<crate::ban::Banned> {
        let access = crate::permissions::community_access(conn, stage_banner, community)
            .await?
            .expect("the banner owns the community");
        crate::ban::ban_with(
            bus,
            conn,
            &access,
            person,
            None,
            None,
            delete_messages_seconds,
        )
        .await
    }

    /// A ban made while a join is under way waits for it, and ends the membership it made.
    #[tokio::test]
    async fn a_ban_waits_for_a_join_under_way_and_ends_it() {
        let Some(stage) = Stage::new(false).await else {
            return;
        };
        let bus = Arc::new(TestBus::new().await);
        let mut joining = stage.connect().await;
        crate::test_transaction::begin(&mut joining).await;
        insert_member(
            &*bus,
            &mut joining,
            stage.person,
            stage.community,
            &[],
            MembershipCap::Enforced,
            500,
        )
        .await
        .unwrap();
        let banning = tokio::spawn({
            let (mut conn, bus) = (stage.connect().await, bus.clone());
            let (banner, community, person) = (stage.banner, stage.community, stage.person);
            async move {
                crate::test_transaction::begin(&mut conn).await;
                let banned = ban(&bus, &mut conn, banner, community, person, None).await;
                crate::test_transaction::commit(&mut conn).await;
                banned
            }
        });
        tokio::time::sleep(WAIT).await;
        let waited = !banning.is_finished();
        crate::test_transaction::commit(&mut joining).await;
        let banned = banning.await.unwrap();
        let belongs = stage.belongs(stage.person).await;
        stage.remove().await;
        assert!(waited, "the ban did not wait for the join");
        banned.unwrap();
        assert!(!belongs, "the join made during the ban outlived it");
    }

    /// A join begun while a ban is being made waits for it, and is then refused.
    #[tokio::test]
    async fn a_join_waits_for_a_ban_under_way_and_is_refused() {
        let Some(stage) = Stage::new(false).await else {
            return;
        };
        let bus = Arc::new(TestBus::new().await);
        let mut banning = stage.connect().await;
        crate::test_transaction::begin(&mut banning).await;
        ban(
            &bus,
            &mut banning,
            stage.banner,
            stage.community,
            stage.person,
            None,
        )
        .await
        .unwrap();
        let joining = tokio::spawn({
            let (mut conn, bus) = (stage.connect().await, bus.clone());
            let (community, person) = (stage.community, stage.person);
            async move {
                crate::test_transaction::begin(&mut conn).await;
                let joined = insert_member(
                    &*bus,
                    &mut conn,
                    person,
                    community,
                    &[],
                    MembershipCap::Enforced,
                    500,
                )
                .await;
                crate::test_transaction::rollback(&mut conn).await;
                joined
            }
        });
        tokio::time::sleep(WAIT).await;
        let waited = !joining.is_finished();
        crate::test_transaction::commit(&mut banning).await;
        let joined = joining.await.unwrap();
        stage.remove().await;
        assert!(waited, "the join did not wait for the ban");
        assert!(
            matches!(joined, Err(crate::Error::Banned { .. })),
            "the join was not refused: {joined:?}"
        );
    }

    /// A message being posted when its author is banned with a deletion window holds the ban's
    /// end of the membership until it commits, and the window then takes it in.
    #[tokio::test]
    async fn a_message_posted_during_a_ban_is_in_its_deletion_window() {
        let Some(stage) = Stage::new(true).await else {
            return;
        };
        let bus = Arc::new(TestBus::new().await);
        let mut posting = stage.connect().await;
        crate::test_transaction::begin(&mut posting).await;
        crate::message::hold_membership(&mut posting, stage.community, stage.person)
            .await
            .unwrap();
        posting
            .batch_execute(&format!(
                r#"INSERT INTO message (id, channel, author, content, timestamp)
                     VALUES ('{id}', '{channel}', '{person}', 'during the ban', now())"#,
                id = crate::MessageId::new().0,
                channel = stage.channel.0,
                person = stage.person.0,
            ))
            .await
            .unwrap();
        let banning = tokio::spawn({
            let (mut conn, bus) = (stage.connect().await, bus.clone());
            let (banner, community, person) = (stage.banner, stage.community, stage.person);
            async move {
                crate::test_transaction::begin(&mut conn).await;
                let banned = ban(&bus, &mut conn, banner, community, person, Some(3600)).await;
                crate::test_transaction::commit(&mut conn).await;
                banned
            }
        });
        tokio::time::sleep(WAIT).await;
        let waited = !banning.is_finished();
        crate::test_transaction::commit(&mut posting).await;
        let banned = banning.await.unwrap();
        stage.remove().await;
        assert!(waited, "ending the membership did not wait for the message");
        assert_eq!(banned.unwrap().deleted_messages, 1);
    }

    /// A bot's addition holds the community first and, being exempt from the cap, takes no lock
    /// on the bot's row that conflicts with the one a join counting toward the cap holds there
    /// (`FOR NO KEY UPDATE`, before the community's). So the two never wait on each other in a
    /// circle: the addition goes ahead while the join waits on the community, and the join then
    /// finds the bot already a member.
    #[tokio::test]
    async fn a_bots_addition_and_its_own_join_do_not_deadlock() {
        let Some(stage) = Stage::new(false).await else {
            return;
        };
        let bus = Arc::new(TestBus::new().await);
        let mut adding = stage.connect().await;
        crate::test_transaction::begin(&mut adding).await;
        // As the bot's role does (`role::insert_role`), before the membership.
        hold_for_count(&mut adding, stage.community).await.unwrap();
        let joining = tokio::spawn({
            let (mut conn, bus) = (stage.connect().await, bus.clone());
            let (community, bot) = (stage.community, stage.bot);
            async move {
                crate::test_transaction::begin(&mut conn).await;
                let joined = insert_member(
                    &*bus,
                    &mut conn,
                    bot,
                    community,
                    &[],
                    MembershipCap::Enforced,
                    500,
                )
                .await;
                crate::test_transaction::rollback(&mut conn).await;
                joined
            }
        });
        tokio::time::sleep(WAIT).await;
        let join_waited = !joining.is_finished();
        let added = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            insert_member(
                &*bus,
                &mut adding,
                stage.bot,
                stage.community,
                &[],
                MembershipCap::Exempt(CapExemption::Bot),
                500,
            ),
        )
        .await;
        crate::test_transaction::commit(&mut adding).await;
        let joined = joining.await.unwrap();
        let belongs = stage.belongs(stage.bot).await;
        stage.remove().await;
        assert!(join_waited, "the join did not wait for the community");
        assert!(
            matches!(added, Ok(Ok(_))),
            "the addition waited on the join: {added:?}"
        );
        assert!(belongs);
        assert!(
            matches!(
                joined,
                Err(crate::Error::Diesel(diesel::result::Error::DatabaseError(
                    diesel::result::DatabaseErrorKind::UniqueViolation,
                    _
                )))
            ),
            "the join ended otherwise than finding the bot a member: {joined:?}"
        );
    }
}
