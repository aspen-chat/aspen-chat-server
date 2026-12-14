//! Managing a community's roles, who holds them, and its per-channel and per-category
//! overrides; removing members; and handing a community to a new owner. Who may do each is
//! `app::permissions`: managing roles and overrides takes Manage roles, Manage channels, or
//! Manage categories, and reaches only roles ranked below the caller's; giving roles takes
//! Assign roles; removing someone takes Remove members and a higher rank than theirs.
//!
//! Roles keep dense positions: everyone's at 0 and the rest at 1 and up, renumbered whenever
//! one is made, deleted, or moved, each renumbered role announced by its update.

use crate::context::GlobalServerContext;
use crate::moderation_log::{ModerationAction, log_moderation};
use crate::permissions::{
    CommunityAccess, Permissions, channel_access, from_names, require_actual_member,
    require_member, to_names,
};
use crate::t;
use crate::{CategoryId, ChannelId, CommunityId, EventScope, RoleId, UserId, publish_event};
use aspen_schema::{
    category, category_override, channel, channel_override, community, community_member_role,
    community_role, community_user,
};
use aspen_wire::message_enum::request::{RoleCreateRequest, RoleUpdateRequest};
use aspen_wire::message_enum::{self, server_event::*};
pub use aspen_wire::role::RoleOverride;
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use std::collections::HashMap;

/// The longest a role's name may be, in characters.
pub const MAX_ROLE_NAME_CHARS: usize = aspen_wire::limits::LIMITS.role_name_chars as usize;

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = community_role)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct RoleRow {
    pub id: RoleId,
    pub community: CommunityId,
    pub name: String,
    pub position: i32,
    pub permissions: Permissions,
    pub everyone: bool,
    /// The bot this role was made for when it was added, whose alone it is.
    pub bot: Option<UserId>,
    /// The hue holders' names are drawn in, 0 to 359.
    pub hue: Option<i16>,
    /// Whether holders are shown apart in the member list and come first in its sample.
    pub hoist: bool,
}

/// A role to make, before it has an id or a place.
pub struct NewRole {
    pub name: String,
    pub permissions: Permissions,
    pub hue: Option<i16>,
    pub hoist: bool,
    /// The bot it is made for, whose alone it then is.
    pub bot: Option<UserId>,
}

impl From<&RoleRow> for message_enum::Role {
    fn from(row: &RoleRow) -> Self {
        message_enum::Role {
            id: row.id,
            community: row.community,
            name: row.name.clone(),
            position: row.position,
            permissions: to_names(row.permissions),
            everyone: row.everyone,
            bot: row.bot,
            hue: row.hue,
            hoist: row.hoist,
        }
    }
}

/// Makes a new community's roles, in the transaction that makes it: everyone's, with the
/// member template, then Moderator and Admin. Returns the Admin role.
pub async fn create_default_roles(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
) -> crate::Result<RoleId> {
    let roles = [
        (t!("roleEveryone"), 0, Permissions::MEMBER_TEMPLATE, true),
        (
            t!("roleModerator"),
            1,
            Permissions::MODERATOR_TEMPLATE,
            false,
        ),
        (t!("roleAdmin"), 2, Permissions::ADMIN_TEMPLATE, false),
    ];
    let rows: Vec<RoleRow> = roles
        .into_iter()
        .map(|(name, position, permissions, everyone)| RoleRow {
            id: RoleId::new(),
            community,
            name: name.to_string(),
            position,
            permissions,
            everyone,
            bot: None,
            hue: None,
            hoist: false,
        })
        .collect();
    diesel::insert_into(community_role::table)
        .values(&rows)
        .execute(conn)
        .await?;
    Ok(rows[2].id)
}

/// A community's roles, lowest first; deleted roles, whose holders a job is still taking off
/// (`retire_role`), are no longer any of them, here or anywhere roles are read.
async fn load_roles(
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
) -> crate::Result<Vec<RoleRow>> {
    Ok(community_role::table
        .select(RoleRow::as_select())
        .filter(community_role::community.eq(community_id))
        .filter(community_role::deleted_at.is_null())
        .order((community_role::position, community_role::id))
        .load(conn)
        .await?)
}

async fn load_role(conn: &mut AsyncPgConnection, id: RoleId) -> crate::Result<RoleRow> {
    Ok(community_role::table
        .select(RoleRow::as_select())
        .filter(community_role::id.eq(id))
        .filter(community_role::deleted_at.is_null())
        .first(conn)
        .await?)
}

/// The role `id`, locked for the rest of the caller's transaction, so a change made from what
/// it reads is never made over another change that committed meanwhile.
async fn lock_role(conn: &mut AsyncPgConnection, id: RoleId) -> crate::Result<RoleRow> {
    Ok(community_role::table
        .select(RoleRow::as_select())
        .filter(community_role::id.eq(id))
        .filter(community_role::deleted_at.is_null())
        .for_update()
        .first(conn)
        .await?)
}

/// The roles of every one of `communities`, lowest first.
pub async fn read_communities_roles(
    state: &GlobalServerContext,
    communities: &[CommunityId],
) -> crate::Result<Vec<message_enum::Role>> {
    let mut conn = state.connection_pool.get().await?;
    let rows: Vec<RoleRow> = community_role::table
        .select(RoleRow::as_select())
        .filter(community_role::community.eq_any(communities.to_vec()))
        .filter(community_role::deleted_at.is_null())
        .order((
            community_role::community,
            community_role::position,
            community_role::id,
        ))
        .load(conn.as_mut())
        .await?;
    Ok(rows.iter().map(message_enum::Role::from).collect())
}

/// A community's roles, lowest first, for a member of it.
pub async fn read_roles(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
) -> crate::Result<Vec<message_enum::Role>> {
    let mut conn = state.connection_pool.get().await?;
    require_member(conn.as_mut(), caller, community_id).await?;
    Ok(load_roles(conn.as_mut(), community_id)
        .await?
        .iter()
        .map(message_enum::Role::from)
        .collect())
}

/// Every override of the categories of `visible`'s communities that its user may learn of, and
/// of the channels in them its user may view.
pub async fn read_communities_overrides(
    state: &GlobalServerContext,
    visible: &crate::visibility::Visibility,
) -> crate::Result<(
    Vec<message_enum::ChannelOverride>,
    Vec<message_enum::CategoryOverride>,
)> {
    let communities = visible.communities();
    let mut conn = state.connection_pool.get().await?;
    let channels: Vec<(ChannelId, RoleId, Permissions, Permissions)> = channel_override::table
        .inner_join(channel::table)
        .select((
            channel_override::channel,
            channel_override::role,
            channel_override::allow,
            channel_override::deny,
        ))
        .filter(channel::community.eq_any(communities.to_vec()))
        .filter(channel::parent_channel.is_null())
        .filter(channel::deleted_at.is_null())
        .load(conn.as_mut())
        .await?;
    let categories: Vec<(CategoryId, RoleId, Permissions, Permissions, CommunityId)> =
        category_override::table
            .inner_join(category::table)
            .select((
                category_override::category,
                category_override::role,
                category_override::allow,
                category_override::deny,
                category::community,
            ))
            .filter(category::community.eq_any(communities.to_vec()))
            .filter(category::deleted_at.is_null())
            .load(conn.as_mut())
            .await?;

    Ok((
        channels
            .into_iter()
            .filter(|(channel, ..)| visible.can_view(*channel))
            .map(
                |(channel, role, allow, deny)| message_enum::ChannelOverride {
                    channel,
                    role,
                    allow: to_names(allow),
                    deny: to_names(deny),
                },
            )
            .collect(),
        categories
            .into_iter()
            .filter(|(category, .., community)| visible.can_view_category(*community, *category))
            .map(
                |(category, role, allow, deny, _)| message_enum::CategoryOverride {
                    category,
                    role,
                    allow: to_names(allow),
                    deny: to_names(deny),
                },
            )
            .collect(),
    ))
}

#[derive(diesel::QueryableByName)]
struct HeldRole {
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    community: CommunityId,
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    user: UserId,
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    role: RoleId,
}

/// The roles each of `members` holds besides everyone's, keyed by community and user: the pairs
/// themselves are matched, through `community_member_role_by_member`, so the rows read are
/// those pairs' roles and no one else's.
pub async fn roles_of_members(
    conn: &mut AsyncPgConnection,
    members: &[(CommunityId, UserId)],
) -> crate::Result<HashMap<(CommunityId, UserId), Vec<RoleId>>> {
    if members.is_empty() {
        return Ok(HashMap::new());
    }
    let pairs: std::collections::BTreeSet<(CommunityId, UserId)> =
        members.iter().copied().collect();
    let (communities, users): (Vec<uuid::Uuid>, Vec<uuid::Uuid>) =
        pairs.iter().map(|(c, u)| (c.0, u.0)).unzip();
    let rows: Vec<HeldRole> = diesel::sql_query(
        r#"
        SELECT mr.community, mr."user", mr.role
        FROM unnest($1::uuid[], $2::uuid[]) AS m(community, "user")
        JOIN community_member_role mr ON mr.community = m.community AND mr."user" = m."user"
        JOIN community_role r ON r.id = mr.role AND r.deleted_at IS NULL
        ORDER BY r.position, r.id
        "#,
    )
    .bind::<diesel::sql_types::Array<diesel::sql_types::Uuid>, _>(&communities)
    .bind::<diesel::sql_types::Array<diesel::sql_types::Uuid>, _>(&users)
    .load(conn)
    .await?;
    let mut held: HashMap<(CommunityId, UserId), Vec<RoleId>> = HashMap::new();
    for row in rows {
        held.entry((row.community, row.user))
            .or_default()
            .push(row.role);
    }
    Ok(held)
}

fn validate_name(name: &str) -> crate::Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_ROLE_NAME_CHARS {
        return Err(crate::Error::Validation(t!(
            "roleNameLength",
            max = MAX_ROLE_NAME_CHARS
        )));
    }
    Ok(name.to_string())
}

/// The highest hue, of 0 to 359 around the colour wheel.
pub const MAX_HUE: i16 = 359;

/// Checks that `hue`, when there is one, is on the colour wheel. Deployment roles' hues are
/// checked here too.
pub fn validate_hue(hue: Option<i16>) -> crate::Result<()> {
    match hue {
        Some(hue) if !(0..=MAX_HUE).contains(&hue) => {
            Err(crate::Error::Validation(t!("roleHueRange", max = MAX_HUE)))
        }
        _ => Ok(()),
    }
}

/// Refuses a hue or showing apart for everyone's role: a colour every member shares marks
/// nobody, and showing everyone apart shows nobody apart.
fn check_everyone_plain(everyone: bool, hue: Option<i16>, hoist: bool) -> crate::Result<()> {
    if everyone && (hue.is_some() || hoist) {
        return Err(crate::Error::Validation(t!("everyoneRolePlain")));
    }
    Ok(())
}

/// Gives the roles of a community dense positions in the order `order` lists them (everyone's
/// first, at 0), announcing each whose position changed.
async fn renumber(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
    order: &[RoleRow],
) -> crate::Result<()> {
    let moved: Vec<(RoleId, i32)> = order
        .iter()
        .enumerate()
        .map(|(position, role)| (role, i32::try_from(position).unwrap_or(i32::MAX)))
        .filter(|(role, position)| role.position != *position)
        .map(|(role, position)| (role.id, position))
        .collect();
    if moved.is_empty() {
        return Ok(());
    }
    // One statement moves them all, and their announcements wait for the stream together.
    diesel::sql_query(
        "UPDATE community_role SET position = moved.position \
         FROM unnest($1::uuid[], $2::int[]) AS moved(id, position) \
         WHERE community_role.id = moved.id AND community_role.community = $3",
    )
    .bind::<diesel::sql_types::Array<diesel::sql_types::Uuid>, _>(
        moved.iter().map(|(id, _)| id.0).collect::<Vec<_>>(),
    )
    .bind::<diesel::sql_types::Array<diesel::sql_types::Integer>, _>(
        moved
            .iter()
            .map(|(_, position)| *position)
            .collect::<Vec<_>>(),
    )
    .bind::<diesel::sql_types::Uuid, _>(community_id.0)
    .execute(conn)
    .await?;
    crate::events::publish_events(
        state,
        conn,
        moved
            .into_iter()
            .map(|(id, position)| {
                (
                    EventScope::Community(community_id),
                    ServerEvent::Role(RoleEvent::Update {
                        id,
                        name: None,
                        position: Some(position),
                        permissions: None,
                        hue: None,
                        hoist: None,
                    }),
                )
            })
            .collect(),
    )
    .await
}

/// Makes a role, placed just above everyone's, with permissions the caller holds.
pub async fn create_role(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    request: &RoleCreateRequest,
) -> crate::Result<message_enum::Role> {
    let name = validate_name(&request.name)?;
    validate_hue(request.hue)?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community_id).await?;
            access.require(Permissions::MANAGE_ROLES)?;
            let permissions = from_names(&request.permissions).valid();
            access.require_holds(permissions)?;
            let role = NewRole {
                name,
                permissions,
                hue: request.hue,
                hoist: request.hoist,
                bot: None,
            };
            insert_role(state, conn.as_mut(), community_id, role).await
        }
        .scope_boxed()
    })
    .await
}

/// Makes a role just above everyone's, inside the caller's transaction, and announces it; the
/// caller has checked who may.
pub async fn insert_role(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
    role: NewRole,
) -> crate::Result<message_enum::Role> {
    crate::community::hold_for_count(conn, community_id).await?;
    let mut roles = load_roles(conn, community_id).await?;
    if i64::try_from(roles.len()).unwrap_or(i64::MAX) >= crate::community::MAX_ROLES {
        return Err(crate::Error::Validation(t!(
            "roleLimit",
            max = crate::community::MAX_ROLES
        )));
    }
    let row = RoleRow {
        id: RoleId::new(),
        community: community_id,
        name: role.name,
        position: 1,
        permissions: role.permissions,
        everyone: false,
        bot: role.bot,
        hue: role.hue,
        hoist: role.hoist,
    };
    diesel::insert_into(community_role::table)
        .values(&row)
        .execute(conn)
        .await?;
    let record = message_enum::Role::from(&row);
    publish_event(
        state,
        conn,
        EventScope::Community(community_id),
        &ServerEvent::Role(RoleEvent::Create(record.clone())),
    )
    .await?;
    // Everyone's first, then the new role, then the rest as they were.
    let rest = roles.split_off(1.min(roles.len()));
    let mut order = roles;
    order.push(row);
    order.extend(rest);
    renumber(state, conn, community_id, &order).await?;
    Ok(record)
}

/// Deletes the role a bot was given when it was added to `community_id`, as the bot leaves,
/// inside the caller's transaction.
pub async fn delete_bot_role(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
    bot: UserId,
) -> crate::Result<()> {
    // Taking turns with every other change to the community's roles, as `hold_for_count` has
    // them do, whether or not the community is still there.
    aspen_schema::community::table
        .select(aspen_schema::community::id)
        .filter(aspen_schema::community::id.eq(community_id))
        .for_no_key_update()
        .first::<CommunityId>(conn)
        .await
        .optional()?;
    let deleted: Vec<RoleId> = community_role::table
        .select(community_role::id)
        .filter(
            community_role::community
                .eq(community_id)
                .and(community_role::bot.eq(bot))
                .and(community_role::deleted_at.is_null()),
        )
        .load(conn)
        .await?;
    for id in &deleted {
        retire_role(state, conn, community_id, *id).await?;
    }
    if !deleted.is_empty() {
        let order = load_roles(conn, community_id).await?;
        renumber(state, conn, community_id, &order).await?;
    }
    Ok(())
}

/// Renames a role, or changes its permissions, hue, or whether it is shown apart. The role must
/// rank below the caller, and any permission given or taken must be one the caller holds.
pub async fn update_role(
    state: &GlobalServerContext,
    caller: UserId,
    role_id: RoleId,
    request: &RoleUpdateRequest,
) -> crate::Result<message_enum::Role> {
    let name = request.name.as_deref().map(validate_name).transpose()?;
    if let Some(hue) = request.hue {
        validate_hue(hue)?;
    }
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let mut role = lock_role(conn.as_mut(), role_id).await?;
            if role.everyone && name.is_some() {
                return Err(crate::Error::Validation(t!("everyoneRoleFixed")));
            }
            check_everyone_plain(
                role.everyone,
                request.hue.flatten(),
                request.hoist.unwrap_or(false),
            )?;
            let access = require_member(conn.as_mut(), caller, role.community).await?;
            access.require(Permissions::MANAGE_ROLES)?;
            access.require_role_above(role.position)?;
            let permissions = request
                .permissions
                .as_deref()
                .map(|names| from_names(names).valid());
            if let Some(permissions) = permissions {
                // What changes must be the caller's to give or take.
                access.require_holds(permissions.symmetric_difference(role.permissions))?;
                role.permissions = permissions;
            }
            if let Some(name) = &name {
                role.name = name.clone();
            }
            if let Some(hue) = request.hue {
                role.hue = hue;
            }
            if let Some(hoist) = request.hoist {
                role.hoist = hoist;
            }
            diesel::update(community_role::table.filter(community_role::id.eq(role_id)))
                .set((
                    community_role::name.eq(&role.name),
                    community_role::permissions.eq(role.permissions),
                    community_role::hue.eq(role.hue),
                    community_role::hoist.eq(role.hoist),
                ))
                .execute(conn.as_mut())
                .await?;
            publish_event(
                state,
                conn.as_mut(),
                EventScope::Community(role.community),
                &ServerEvent::Role(RoleEvent::Update {
                    id: role_id,
                    name,
                    position: None,
                    permissions: permissions.map(to_names),
                    hue: request.hue,
                    hoist: request.hoist,
                }),
            )
            .await?;
            Ok(message_enum::Role::from(&role))
        }
        .scope_boxed()
    })
    .await
}

/// Takes `permission` from a community's everyone role for the deployment itself, and
/// announces it; whether the role held it.
pub async fn take_from_everyone(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
    permission: Permissions,
) -> crate::Result<bool> {
    // Locked, so a role edit at the same moment neither gives the permission back nor loses its
    // own change.
    let role: RoleRow = community_role::table
        .select(RoleRow::as_select())
        .filter(
            community_role::community
                .eq(community_id)
                .and(community_role::everyone),
        )
        .for_update()
        .first(conn)
        .await?;
    if !role.permissions.contains(permission) {
        return Ok(false);
    }
    let permissions = role.permissions.difference(permission);
    diesel::update(community_role::table.filter(community_role::id.eq(role.id)))
        .set(community_role::permissions.eq(permissions))
        .execute(conn)
        .await?;
    publish_event(
        state,
        conn,
        EventScope::Community(community_id),
        &ServerEvent::Role(RoleEvent::Update {
            id: role.id,
            name: None,
            position: None,
            permissions: Some(to_names(permissions)),
            hue: None,
            hoist: None,
        }),
    )
    .await?;
    Ok(true)
}

/// Deletes a role below the caller; its holders and overrides lose it.
pub async fn delete_role(
    state: &GlobalServerContext,
    caller: UserId,
    role_id: RoleId,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // Changes to a community's roles take turns, as making one does, so two that
            // renumber at once cannot leave two roles at one position. Only the role's
            // community, which never changes, is read before its turn; the role is read once
            // the turn is taken, so its rank is the one it holds now and a role another
            // change deleted meanwhile is not found. The community is held before the role
            // is locked, the order `reorder_roles` takes them in.
            let community: CommunityId = community_role::table
                .select(community_role::community)
                .filter(community_role::id.eq(role_id))
                .filter(community_role::deleted_at.is_null())
                .first(conn.as_mut())
                .await?;
            crate::community::hold_for_count(conn.as_mut(), community).await?;
            let role = lock_role(conn.as_mut(), role_id).await?;
            if role.everyone {
                return Err(crate::Error::Validation(t!("everyoneRoleFixed")));
            }
            if role.bot.is_some() {
                return Err(crate::Error::Validation(t!("botRoleFixed")));
            }
            let access = require_member(conn.as_mut(), caller, role.community).await?;
            access.require(Permissions::MANAGE_ROLES)?;
            access.require_role_above(role.position)?;
            retire_role(state, conn.as_mut(), role.community, role_id).await?;
            let order = load_roles(conn.as_mut(), role.community).await?;
            renumber(state, conn.as_mut(), role.community, &order).await?;
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// Deletes role `id` of `community`, inside the caller's transaction, which holds the
/// community's row (`hold_for_count`): at once it grants nothing and ranks nobody (its
/// permissions, hue, and showing apart are taken away, and its position put below every role),
/// its overrides go, and it is no longer read as a role anywhere; its holders and the tags of it
/// are taken off by a job a batch at a time (`purgeRole`, `purge_step`), which then deletes it.
/// The one event says so: readers of it (the event feed, clients) take the role from its holders
/// and its overrides away themselves, however many there are.
async fn retire_role(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    id: RoleId,
) -> crate::Result<()> {
    diesel::delete(channel_override::table.filter(channel_override::role.eq(id)))
        .execute(conn)
        .await?;
    diesel::delete(category_override::table.filter(category_override::role.eq(id)))
        .execute(conn)
        .await?;
    diesel::update(community_role::table.filter(community_role::id.eq(id)))
        .set((
            community_role::deleted_at.eq(diesel::dsl::now),
            community_role::permissions.eq(Permissions::empty()),
            community_role::hoist.eq(false),
            community_role::hue.eq(None::<i16>),
            community_role::position.eq(-1),
        ))
        .execute(conn)
        .await?;
    crate::jobs::enqueue(
        conn,
        crate::jobs::NewJob::new(
            crate::jobs::JobKind::PurgeRole,
            crate::jobs::JobClass::Normal,
            &ToPurge { role: id },
        )?
        .keyed(id.0.to_string()),
    )
    .await?;
    publish_event(
        state,
        conn,
        EventScope::Community(community),
        &ServerEvent::Role(RoleEvent::Delete { id }),
    )
    .await
}

/// What purging a deleted role is given (`jobs::JobKind::PurgeRole`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToPurge {
    pub role: RoleId,
}

/// How many of a deleted role's holdings or tags one step takes off.
const PURGE_BATCH: i64 = 1000;

/// One step of purging a deleted role: a batch of its holdings, then of the tags of it, through
/// `community_member_role_by_role` and `mention_by_role`; once neither is left, the role itself.
/// Nothing is announced: the role's deletion already told everyone it is gone.
pub async fn purge_step(
    state: &GlobalServerContext,
    job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    let ToPurge { role } = job.payload()?;
    let mut conn = state.connection_pool.get().await?;
    let holdings = diesel::sql_query(
        "DELETE FROM community_member_role WHERE (\"user\", role) IN \
         (SELECT \"user\", role FROM community_member_role WHERE role = $1 LIMIT $2)",
    )
    .bind::<diesel::sql_types::Uuid, _>(role.0)
    .bind::<diesel::sql_types::BigInt, _>(PURGE_BATCH)
    .execute(conn.as_mut())
    .await?;
    if holdings as i64 >= PURGE_BATCH {
        return Ok(crate::jobs::Outcome::Progress(serde_json::Value::Null));
    }
    let tags = diesel::sql_query(
        "DELETE FROM mention WHERE ctid IN \
         (SELECT ctid FROM mention WHERE target_role = $1 LIMIT $2)",
    )
    .bind::<diesel::sql_types::Uuid, _>(role.0)
    .bind::<diesel::sql_types::BigInt, _>(PURGE_BATCH)
    .execute(conn.as_mut())
    .await?;
    if tags as i64 >= PURGE_BATCH {
        return Ok(crate::jobs::Outcome::Progress(serde_json::Value::Null));
    }
    diesel::delete(
        community_role::table.filter(
            community_role::id
                .eq(role)
                .and(community_role::deleted_at.is_not_null()),
        ),
    )
    .execute(conn.as_mut())
    .await?;
    Ok(crate::jobs::Outcome::Done)
}

/// Reorders the roles ranked below the caller: `order` lists exactly those, lowest first,
/// everyone's excepted; the roles at and above the caller's rank keep their places above them.
pub async fn reorder_roles(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    order: &[RoleId],
) -> crate::Result<Vec<message_enum::Role>> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // Taking turns with every other change to the community's roles (`hold_for_count`).
            crate::community::hold_for_count(conn.as_mut(), community_id).await?;
            let access = require_member(conn.as_mut(), caller, community_id).await?;
            access.require(Permissions::MANAGE_ROLES)?;
            let roles = load_roles(conn.as_mut(), community_id).await?;
            let rank = access.role_rank();
            let (everyone, others): (Vec<RoleRow>, Vec<RoleRow>) =
                roles.into_iter().partition(|r| r.everyone);
            let (movable, fixed): (Vec<RoleRow>, Vec<RoleRow>) =
                others.into_iter().partition(|r| r.position < rank);
            let mut wanted: Vec<RoleId> = order.to_vec();
            wanted.sort();
            let mut have: Vec<RoleId> = movable.iter().map(|r| r.id).collect();
            have.sort();
            if wanted != have {
                return Err(crate::Error::Validation(t!("roleOrderMismatch")));
            }
            let mut by_id: HashMap<RoleId, RoleRow> =
                movable.into_iter().map(|r| (r.id, r)).collect();
            let mut sequence = everyone;
            sequence.extend(order.iter().filter_map(|id| by_id.remove(id)));
            sequence.extend(fixed);
            renumber(state, conn.as_mut(), community_id, &sequence).await?;
            Ok(load_roles(conn.as_mut(), community_id)
                .await?
                .iter()
                .map(message_enum::Role::from)
                .collect())
        }
        .scope_boxed()
    })
    .await
}

/// Announces a member's roles as they now stand, as an update of their membership. The caller
/// holds the lock on the member's `community_user` row, so no other change to their roles is
/// read half made.
async fn announce_member_roles(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
    user: UserId,
) -> crate::Result<Vec<RoleId>> {
    let roles = roles_of_members(conn, &[(community_id, user)])
        .await?
        .remove(&(community_id, user))
        .unwrap_or_default();
    publish_event(
        state,
        conn,
        EventScope::Membership {
            community: community_id,
            user,
        },
        &ServerEvent::UserCommunity(UserCommunityEvent::Update {
            community: community_id,
            user,
            sort_index: None,
            roles: Some(roles.clone()),
            nickname: None,
        }),
    )
    .await?;
    Ok(roles)
}

/// Whether the caller may act on `member`: only when they are a member who ranks below the
/// caller, or the caller themself; never the owner. Returns their rank in the community.
async fn member_below(
    conn: &mut AsyncPgConnection,
    access: &CommunityAccess,
    member: UserId,
) -> crate::Result<i32> {
    let target = require_actual_member(conn, member, access.community).await?;
    if member == access.user {
        return Ok(target.role_rank());
    }
    if target.owner {
        return Err(crate::Error::Forbidden(t!("permissionRank")));
    }
    access.require_above(target.role_rank())?;
    Ok(target.role_rank())
}

/// Gives `member` a role, or takes it away, which takes Assign roles, the role and the member
/// ranking below the caller, and, to give it, holding every permission it allows. Returns
/// whether anything changed.
pub async fn set_member_role(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    member: UserId,
    role_id: RoleId,
    held: bool,
) -> crate::Result<bool> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community_id).await?;
            access.require(Permissions::ASSIGN_ROLES)?;
            let role = load_role(conn.as_mut(), role_id).await?;
            if role.community != community_id || role.everyone {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            if role.bot.is_some() {
                return Err(crate::Error::Validation(t!("botRoleFixed")));
            }
            access.require_role_above(role.position)?;
            // Giving a role gives what it allows, which must be the caller's to give, as for
            // making or editing one; taking it away takes rank alone.
            if held {
                access.require_holds(role.permissions)?;
            }
            // The member's row is locked first, so that changes to their roles are made, read
            // whole, and announced one at a time: each announcement then carries the list as it
            // stands after every change committed before it, in the order they commit.
            community_user::table
                .select(community_user::user)
                .filter(
                    community_user::community
                        .eq(community_id)
                        .and(community_user::user.eq(member)),
                )
                .for_no_key_update()
                .first::<UserId>(conn.as_mut())
                .await?;
            let their_rank = member_below(conn.as_mut(), &access, member).await?;
            // Roles are given and taken by rank in the community alone, as they are managed.
            if member != caller {
                access.require_role_above(their_rank)?;
            }
            let changed = if held {
                diesel::insert_into(community_member_role::table)
                    .values((
                        community_member_role::user.eq(member),
                        community_member_role::community.eq(community_id),
                        community_member_role::role.eq(role_id),
                    ))
                    .on_conflict_do_nothing()
                    .execute(conn.as_mut())
                    .await?
            } else {
                diesel::delete(
                    community_member_role::table.filter(
                        community_member_role::user
                            .eq(member)
                            .and(community_member_role::role.eq(role_id)),
                    ),
                )
                .execute(conn.as_mut())
                .await?
            };
            if changed > 0 {
                announce_member_roles(state, conn.as_mut(), community_id, member).await?;
            }
            Ok(changed > 0)
        }
        .scope_boxed()
    })
    .await
}

/// Removes `member` from the community, which ends their membership as leaving does.
pub async fn remove_member(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    member: UserId,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    // Checked in the transaction that removes them, so a rank that changes meanwhile decides.
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community_id).await?;
            access.require(Permissions::REMOVE_MEMBERS)?;
            if member == caller {
                return Err(crate::Error::Validation(t!("removeSelf")));
            }
            let their_rank = member_below(conn.as_mut(), &access, member).await?;
            // Moderation when the community's own permissions would not have allowed it.
            if access.moderator
                && !(access
                    .member_permissions
                    .contains(Permissions::REMOVE_MEMBERS)
                    && their_rank < access.role_rank())
            {
                crate::deployment::require_outranks(conn.as_mut(), caller, member).await?;
                log_moderation(
                    conn.as_mut(),
                    caller,
                    ModerationAction::RemoveMember,
                    Some(community_id),
                    None,
                    Some(member.0.to_string()),
                )
                .await?;
            }
            crate::community::end_membership(state, conn.as_mut(), member, community_id).await
        }
        .scope_boxed()
    })
    .await
}

/// Clears `member`'s nickname in the community. Anyone may clear their own; anyone else's takes
/// Manage nicknames, and a member ranked below the caller, never the owner. Returns whether
/// there was one to clear.
pub async fn clear_nickname(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    member: UserId,
) -> crate::Result<bool> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            if member != caller {
                let access = require_member(conn.as_mut(), caller, community_id).await?;
                access.require(Permissions::MANAGE_NICKNAMES)?;
                let their_rank = member_below(conn.as_mut(), &access, member).await?;
                // Moderation when the community's own permissions would not have allowed it.
                if access.moderator
                    && !(access
                        .member_permissions
                        .contains(Permissions::MANAGE_NICKNAMES)
                        && their_rank < access.role_rank())
                {
                    crate::deployment::require_outranks(conn.as_mut(), caller, member).await?;
                    log_moderation(
                        conn.as_mut(),
                        caller,
                        ModerationAction::ClearNickname,
                        Some(community_id),
                        None,
                        Some(member.0.to_string()),
                    )
                    .await?;
                }
            } else {
                require_actual_member(conn.as_mut(), member, community_id).await?;
            }
            crate::community::erase_nickname(state, conn.as_mut(), community_id, member).await
        }
        .scope_boxed()
    })
    .await
}

/// Makes `owner` the community's owner, or leaves it with none, and announces it, in the
/// caller's transaction, with no checks: the callers decide who may hand a community on and to
/// whom.
pub async fn set_owner(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    community_id: CommunityId,
    owner: Option<UserId>,
) -> crate::Result<()> {
    diesel::update(community::table.filter(community::id.eq(community_id)))
        .set(community::owner.eq(owner))
        .execute(conn)
        .await?;
    publish_event(
        state,
        conn,
        EventScope::Community(community_id),
        &ServerEvent::Community(CommunityEvent::Update {
            id: community_id,
            name: None,
            icon: None,
            owner: Some(owner),
            default_channel: None,
            suppress_join_messages: None,
            small: None,
        }),
    )
    .await
}

/// Hands the community to another member. Only its owner may, and they stay a member.
pub async fn transfer_ownership(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    new_owner: UserId,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community_id).await?;
            if !access.owner {
                return Err(crate::Error::Forbidden(t!("permissionOwnerOnly")));
            }
            require_actual_member(conn.as_mut(), new_owner, community_id).await?;
            set_owner(state, conn.as_mut(), community_id, Some(new_owner)).await
        }
        .scope_boxed()
    })
    .await
}

/// Where an override applies: one channel, or every channel of a category.
#[derive(Debug, Clone, Copy)]
pub enum OverrideTarget {
    Channel(ChannelId),
    Category(CategoryId),
}

/// An override checked for its caller and ready to write.
#[derive(Debug, Clone, Copy)]
pub struct GrantedOverride {
    pub role: RoleId,
    pub allow: Permissions,
    pub deny: Permissions,
}

/// Refuses an override that names a community permission or both allows and denies one.
fn check_override_permissions(allow: Permissions, deny: Permissions) -> crate::Result<()> {
    if !Permissions::CHANNEL.contains(allow | deny) {
        return Err(crate::Error::Validation(t!("overrideCommunityPermission")));
    }
    if allow & deny != Permissions::empty() {
        return Err(crate::Error::Validation(t!("overrideConflict")));
    }
    Ok(())
}

/// Refuses unless `access` may set `role`'s override to `allow` and `deny`: the role ranks
/// below the caller's highest, and the caller holds every permission it names.
fn check_grantable(
    access: &CommunityAccess,
    role: &RoleRow,
    allow: Permissions,
    deny: Permissions,
) -> crate::Result<()> {
    access.require_role_above(role.position)?;
    access.require_holds(allow | deny)
}

/// Checks the overrides a new channel of `access`'s community is to start with, on the terms
/// setting each afterwards would be checked on, and with each role named at most once. One
/// that allows and denies nothing is no override and is left out.
pub async fn check_initial_overrides(
    conn: &mut AsyncPgConnection,
    access: &CommunityAccess,
    overrides: &[RoleOverride],
) -> crate::Result<Vec<GrantedOverride>> {
    if overrides.is_empty() {
        return Ok(Vec::new());
    }
    let roles: HashMap<RoleId, RoleRow> = load_roles(conn, access.community)
        .await?
        .into_iter()
        .map(|role| (role.id, role))
        .collect();
    let mut granted: Vec<GrantedOverride> = Vec::with_capacity(overrides.len());
    for o in overrides {
        let (allow, deny) = (from_names(&o.allow), from_names(&o.deny));
        check_override_permissions(allow, deny)?;
        let role = roles
            .get(&o.role)
            .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
        check_grantable(access, role, allow, deny)?;
        if granted.iter().any(|g| g.role == o.role) {
            return Err(crate::Error::Validation(t!("overrideRoleRepeated")));
        }
        if !(allow | deny).is_empty() {
            granted.push(GrantedOverride {
                role: o.role,
                allow,
                deny,
            });
        }
    }
    Ok(granted)
}

/// Writes a new channel's overrides and announces each, in the transaction that makes it and
/// before the channel's own creation, so that creation reaches only those they let view it.
pub async fn insert_initial_overrides(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    channel_id: ChannelId,
    overrides: &[GrantedOverride],
) -> crate::Result<()> {
    if overrides.is_empty() {
        return Ok(());
    }
    diesel::insert_into(channel_override::table)
        .values(
            overrides
                .iter()
                .map(|o| {
                    (
                        channel_override::channel.eq(channel_id),
                        channel_override::role.eq(o.role),
                        channel_override::allow.eq(o.allow),
                        channel_override::deny.eq(o.deny),
                    )
                })
                .collect::<Vec<_>>(),
        )
        .execute(conn)
        .await?;
    for o in overrides {
        publish_event(
            state,
            conn,
            EventScope::ChannelDefinition {
                channel: channel_id,
                departed: None,
            },
            &ServerEvent::ChannelOverride(ChannelOverrideEvent::Create(
                message_enum::ChannelOverride {
                    channel: channel_id,
                    role: o.role,
                    allow: to_names(o.allow),
                    deny: to_names(o.deny),
                },
            )),
        )
        .await?;
    }
    Ok(())
}

/// What setting or clearing an override did.
#[derive(Debug, Clone, Copy)]
pub struct OverrideOutcome {
    pub allow: Permissions,
    pub deny: Permissions,
    /// For a set, whether the override is new; for a clear, whether there was one.
    pub changed_presence: bool,
}

/// Sets, or with `None` clears, `role`'s override of a channel or category. It takes Manage
/// channels for a channel the caller may view and Manage categories for a category whose own
/// overrides let them view it, the role ranking below the caller, and permissions the caller
/// holds. Only channel permissions may be overridden, and
/// none may be both allowed and denied.
pub async fn set_override(
    state: &GlobalServerContext,
    caller: UserId,
    target: OverrideTarget,
    role_id: RoleId,
    permissions: Option<(Permissions, Permissions)>,
) -> crate::Result<OverrideOutcome> {
    if let Some((allow, deny)) = permissions {
        check_override_permissions(allow, deny)?;
    }
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // Only someone who may view the channel (`channel_access`), or what the category's
            // overrides leave them (`managed_category`), may change what hides it from them.
            let (community_id, access) = match target {
                OverrideTarget::Channel(id) => {
                    let access = channel_access(state, conn.as_mut(), caller, id).await?;
                    // Threads follow their parent; DMs have no roles.
                    let (Some(access), false) = (access.community, access.thread) else {
                        return Err(crate::Error::Validation(t!("overrideTarget")));
                    };
                    // A community permission, which no override changes.
                    access.require(Permissions::MANAGE_CHANNELS)?;
                    (access.community, access)
                }
                OverrideTarget::Category(id) => {
                    let (category, access) =
                        crate::category::managed_category(conn.as_mut(), caller, id).await?;
                    (*category.community.id(), access)
                }
            };
            let role = load_role(conn.as_mut(), role_id).await?;
            if role.community != community_id {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            let (allow, deny) = permissions.unwrap_or((Permissions::empty(), Permissions::empty()));
            check_grantable(&access, &role, allow, deny)?;
            let cleared = OverrideOutcome {
                allow,
                deny,
                changed_presence: false,
            };
            let scope = EventScope::Community(community_id);
            match target {
                OverrideTarget::Channel(channel_id) => {
                    // The channel's own event, so it reaches those who may view the channel
                    // before or after it, and no one else learns of the channel.
                    let scope = EventScope::ChannelDefinition {
                        channel: channel_id,
                        departed: None,
                    };
                    if permissions.is_none() {
                        let existed = 0 < diesel::delete(
                            channel_override::table.filter(
                                channel_override::channel
                                    .eq(channel_id)
                                    .and(channel_override::role.eq(role_id)),
                            ),
                        )
                        .execute(conn.as_mut())
                        .await?;
                        if existed {
                            publish_event(
                                state,
                                conn.as_mut(),
                                scope,
                                &ServerEvent::ChannelOverride(ChannelOverrideEvent::Delete {
                                    channel: channel_id,
                                    role: role_id,
                                }),
                            )
                            .await?;
                        }
                        return Ok(OverrideOutcome {
                            changed_presence: existed,
                            ..cleared
                        });
                    }
                    let existed: bool = diesel::insert_into(channel_override::table)
                        .values((
                            channel_override::channel.eq(channel_id),
                            channel_override::role.eq(role_id),
                            channel_override::allow.eq(allow),
                            channel_override::deny.eq(deny),
                        ))
                        .on_conflict((channel_override::channel, channel_override::role))
                        .do_update()
                        .set((
                            channel_override::allow.eq(allow),
                            channel_override::deny.eq(deny),
                        ))
                        // Whether it replaced one, said by the statement that wrote it.
                        .returning(diesel::dsl::sql::<diesel::sql_types::Bool>("xmax <> 0"))
                        .get_result::<bool>(conn.as_mut())
                        .await?;
                    let record = message_enum::ChannelOverride {
                        channel: channel_id,
                        role: role_id,
                        allow: to_names(allow),
                        deny: to_names(deny),
                    };
                    let event = if existed {
                        ChannelOverrideEvent::Update {
                            channel: channel_id,
                            role: role_id,
                            allow: Some(record.allow.clone()),
                            deny: Some(record.deny.clone()),
                        }
                    } else {
                        ChannelOverrideEvent::Create(record)
                    };
                    publish_event(
                        state,
                        conn.as_mut(),
                        scope,
                        &ServerEvent::ChannelOverride(event),
                    )
                    .await?;
                    Ok(OverrideOutcome {
                        changed_presence: !existed,
                        ..cleared
                    })
                }
                OverrideTarget::Category(category_id) => {
                    if permissions.is_none() {
                        let existed = 0 < diesel::delete(
                            category_override::table.filter(
                                category_override::category
                                    .eq(category_id)
                                    .and(category_override::role.eq(role_id)),
                            ),
                        )
                        .execute(conn.as_mut())
                        .await?;
                        if existed {
                            publish_event(
                                state,
                                conn.as_mut(),
                                scope,
                                &ServerEvent::CategoryOverride(CategoryOverrideEvent::Delete {
                                    category: category_id,
                                    role: role_id,
                                }),
                            )
                            .await?;
                        }
                        return Ok(OverrideOutcome {
                            changed_presence: existed,
                            ..cleared
                        });
                    }
                    let existed: bool = diesel::insert_into(category_override::table)
                        .values((
                            category_override::category.eq(category_id),
                            category_override::role.eq(role_id),
                            category_override::allow.eq(allow),
                            category_override::deny.eq(deny),
                        ))
                        .on_conflict((category_override::category, category_override::role))
                        .do_update()
                        .set((
                            category_override::allow.eq(allow),
                            category_override::deny.eq(deny),
                        ))
                        // Whether it replaced one, said by the statement that wrote it.
                        .returning(diesel::dsl::sql::<diesel::sql_types::Bool>("xmax <> 0"))
                        .get_result::<bool>(conn.as_mut())
                        .await?;
                    let record = message_enum::CategoryOverride {
                        category: category_id,
                        role: role_id,
                        allow: to_names(allow),
                        deny: to_names(deny),
                    };
                    let event = if existed {
                        CategoryOverrideEvent::Update {
                            category: category_id,
                            role: role_id,
                            allow: Some(record.allow.clone()),
                            deny: Some(record.deny.clone()),
                        }
                    } else {
                        CategoryOverrideEvent::Create(record)
                    };
                    publish_event(
                        state,
                        conn.as_mut(),
                        scope,
                        &ServerEvent::CategoryOverride(event),
                    )
                    .await?;
                    Ok(OverrideOutcome {
                        changed_presence: !existed,
                        ..cleared
                    })
                }
            }
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hues_lie_on_the_colour_wheel() {
        assert!(validate_hue(None).is_ok());
        assert!(validate_hue(Some(0)).is_ok());
        assert!(validate_hue(Some(MAX_HUE)).is_ok());
        assert!(validate_hue(Some(MAX_HUE + 1)).is_err());
        assert!(validate_hue(Some(-1)).is_err());
    }

    #[test]
    fn everyones_role_stays_plain() {
        assert!(check_everyone_plain(true, None, false).is_ok());
        assert!(check_everyone_plain(true, Some(10), false).is_err());
        assert!(check_everyone_plain(true, None, true).is_err());
        assert!(check_everyone_plain(false, Some(10), true).is_ok());
    }
}
