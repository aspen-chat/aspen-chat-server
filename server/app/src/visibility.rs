//! Which channels of a community each member may view, answered from memory.
//!
//! A `CommunityModel` holds what decides it: the community's owner, its roles' permissions,
//! every channel's category, and the channel and category overrides. It answers with the same
//! resolver the request handlers use (`CommunityAccess`), so the event stream and REST never
//! disagree about who sees a channel. The event feed keeps one per community its connections
//! read, loaded from the database and then kept current by the events that change it, which
//! `ModelChange::read` recognises in an event's payload. Every change is a value to set (a
//! role's permissions, an override, a channel's category), so applying a change the model
//! already reflects, or replaying a stretch of events over a model loaded partway through it,
//! ends in the same state as the database; `apply` says whether it changed anything, which
//! tells the feed that a model loaded from the database was read after the change.
//!
//! What a member holds besides everyone's role is not part of the model: the feed tracks it per
//! connection, from the member's own `userCommunity` events.

use crate::permissions::{
    CommunityAccess, Override, Permission, Permissions, RoleGrant, from_names,
};
use crate::{CategoryId, ChannelId, CommunityId, RoleId, UserId};
use aspen_schema::{
    category_override, channel, channel_override, community, community_member_role, community_role,
    community_user,
};
use aspen_wire::message_enum::server_event::{
    CategoryEvent, CategoryOverrideEvent, ChannelEvent, ChannelOverrideEvent, CommunityEvent,
    RoleEvent, ServerEvent,
};
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use std::collections::{HashMap, HashSet};

/// What decides who may view each channel of one community.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityModel {
    community: CommunityId,
    owner: Option<UserId>,
    /// Every role: its permissions, and whether it is everyone's.
    roles: HashMap<RoleId, (Permissions, bool)>,
    /// Every channel's category. A thread is not listed: it is viewed as its parent is.
    categories: HashMap<ChannelId, Option<CategoryId>>,
    channel_overrides: HashMap<ChannelId, Vec<Override>>,
    category_overrides: HashMap<CategoryId, Vec<Override>>,
}

/// One change an event makes to a `CommunityModel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelChange {
    Owner(Option<UserId>),
    /// A role made or changed; `None` fields are unchanged.
    Role {
        id: RoleId,
        permissions: Option<Permissions>,
        everyone: Option<bool>,
    },
    RoleDeleted(RoleId),
    /// A channel deleted, and its overrides with it.
    ChannelDeleted(ChannelId),
    /// A channel made, in a category or none. Applied as `ChannelCategory` is; kept apart from
    /// it since a creation the model already reflects cost nobody a view (nobody viewed the
    /// channel before), where a move it already reflects may have.
    ChannelCreated {
        channel: ChannelId,
        category: Option<CategoryId>,
    },
    /// A channel moved.
    ChannelCategory {
        channel: ChannelId,
        category: Option<CategoryId>,
    },
    /// An override set, or with `None` cleared.
    ChannelOverride {
        channel: ChannelId,
        role: RoleId,
        set: Option<(Permissions, Permissions)>,
    },
    CategoryOverride {
        category: CategoryId,
        role: RoleId,
        set: Option<(Permissions, Permissions)>,
    },
    /// A category deleted, and its overrides with it, which its deletion's event alone tells of.
    CategoryDeleted(CategoryId),
}

impl ModelChange {
    /// The kinds of community event (their `serverEvent` tags) that may change a model, which
    /// alone `read` decodes.
    pub const KINDS: [&str; 6] = [
        "community",
        "role",
        "channel",
        "category",
        "channelOverride",
        "categoryOverride",
    ];

    /// The change a community event of the kind `kind` (its `serverEvent` tag) makes, if any,
    /// read from its payload. Only `KINDS` are decoded. A permission name this build does not
    /// know, as a newer server on the same stream may publish, is left out of the change rather
    /// than costing all of it: the model could not hold it anyway.
    pub fn read(kind: Option<&str>, payload: &str) -> Option<ModelChange> {
        if !kind.is_some_and(|kind| Self::KINDS.contains(&kind)) {
            return None;
        }
        let mut event: serde_json::Value = serde_json::from_str(payload).ok()?;
        if let Some(fields) = event.as_object_mut() {
            for name in ["permissions", "allow", "deny"] {
                if let Some(serde_json::Value::Array(names)) = fields.get_mut(name) {
                    names.retain(|name| {
                        name.as_str()
                            .is_some_and(|name| name.parse::<Permission>().is_ok())
                    });
                }
            }
        }
        Self::of(&serde_json::from_value(event).ok()?)
    }

    /// The change `event`, published on a community's subject, makes to its model, if any.
    pub fn of(event: &ServerEvent) -> Option<ModelChange> {
        match event {
            ServerEvent::Community(CommunityEvent::Update { owner, .. }) => {
                owner.map(ModelChange::Owner)
            }
            ServerEvent::Community(CommunityEvent::Create(_) | CommunityEvent::Delete { .. }) => {
                None
            }
            ServerEvent::Role(RoleEvent::Create(role)) => Some(ModelChange::Role {
                id: role.id,
                permissions: Some(from_names(&role.permissions)),
                everyone: Some(role.everyone),
            }),
            ServerEvent::Role(RoleEvent::Update {
                id, permissions, ..
            }) => Some(ModelChange::Role {
                id: *id,
                permissions: permissions.as_deref().map(from_names),
                everyone: None,
            }),
            ServerEvent::Role(RoleEvent::Delete { id }) => Some(ModelChange::RoleDeleted(*id)),
            // A thread is viewed as its parent is, and a DM has no community.
            ServerEvent::Channel(ChannelEvent::Create(channel)) => {
                (channel.parent_channel.is_none() && channel.community.is_some()).then_some(
                    ModelChange::ChannelCreated {
                        channel: channel.id,
                        category: channel.parent_category,
                    },
                )
            }
            ServerEvent::Channel(ChannelEvent::Update {
                id,
                parent_category,
                ..
            }) => parent_category.map(|category| ModelChange::ChannelCategory {
                channel: *id,
                category,
            }),
            ServerEvent::Channel(ChannelEvent::Delete { id }) => {
                Some(ModelChange::ChannelDeleted(*id))
            }
            ServerEvent::Category(CategoryEvent::Delete { id }) => {
                Some(ModelChange::CategoryDeleted(*id))
            }
            ServerEvent::Category(CategoryEvent::Create(_) | CategoryEvent::Update { .. }) => None,
            ServerEvent::ChannelOverride(ChannelOverrideEvent::Create(o)) => {
                Some(ModelChange::ChannelOverride {
                    channel: o.channel,
                    role: o.role,
                    set: Some((from_names(&o.allow), from_names(&o.deny))),
                })
            }
            ServerEvent::ChannelOverride(ChannelOverrideEvent::Update {
                channel,
                role,
                allow,
                deny,
            }) => Some(ModelChange::ChannelOverride {
                channel: *channel,
                role: *role,
                set: Some(overridden(allow.as_deref(), deny.as_deref())?),
            }),
            ServerEvent::ChannelOverride(ChannelOverrideEvent::Delete { channel, role }) => {
                Some(ModelChange::ChannelOverride {
                    channel: *channel,
                    role: *role,
                    set: None,
                })
            }
            ServerEvent::CategoryOverride(CategoryOverrideEvent::Create(o)) => {
                Some(ModelChange::CategoryOverride {
                    category: o.category,
                    role: o.role,
                    set: Some((from_names(&o.allow), from_names(&o.deny))),
                })
            }
            ServerEvent::CategoryOverride(CategoryOverrideEvent::Update {
                category,
                role,
                allow,
                deny,
            }) => Some(ModelChange::CategoryOverride {
                category: *category,
                role: *role,
                set: Some(overridden(allow.as_deref(), deny.as_deref())?),
            }),
            ServerEvent::CategoryOverride(CategoryOverrideEvent::Delete { category, role }) => {
                Some(ModelChange::CategoryOverride {
                    category: *category,
                    role: *role,
                    set: None,
                })
            }
            // What changes nothing of who may view what.
            ServerEvent::User(_)
            | ServerEvent::UserPreferencesChanged { .. }
            | ServerEvent::EmailAccountChanged { .. }
            | ServerEvent::SecurityChanged { .. }
            | ServerEvent::ChannelRead { .. }
            | ServerEvent::ChannelMarkedUnread { .. }
            | ServerEvent::AttachmentPreviewed { .. }
            | ServerEvent::AttachmentChanged { .. }
            | ServerEvent::HeldMessagePosted { .. }
            | ServerEvent::HeldMessageFailed { .. }
            | ServerEvent::HeldMessageCancelled { .. }
            | ServerEvent::HeldMessageChanged { .. }
            | ServerEvent::ScheduledMessageChanged { .. }
            | ServerEvent::BulkBanChanged { .. }
            | ServerEvent::CommunityResync { .. }
            | ServerEvent::UserResync { .. }
            | ServerEvent::SignInsEnded { .. }
            | ServerEvent::DeploymentAccessChanged { .. }
            | ServerEvent::AccountBanned { .. }
            | ServerEvent::ReportsChanged { .. }
            | ServerEvent::CategoryCollapseChanged { .. }
            | ServerEvent::BotCommandsChanged { .. }
            | ServerEvent::BotCommandInvoked { .. }
            | ServerEvent::UserBlockChanged { .. }
            | ServerEvent::ForeignDmJoined { .. }
            | ServerEvent::ChannelMuteChanged { .. }
            | ServerEvent::CategoryMuteChanged { .. }
            | ServerEvent::PresenceOverrideChanged { .. }
            | ServerEvent::NotificationSettingChanged { .. }
            | ServerEvent::SavedMessageChanged { .. }
            | ServerEvent::ThreadFollowChanged { .. }
            | ServerEvent::PollVotesChanged { .. }
            | ServerEvent::ForeignDeploymentsChanged { .. }
            | ServerEvent::Message(_)
            | ServerEvent::Poll(_)
            | ServerEvent::Pin(_)
            | ServerEvent::React(_)
            | ServerEvent::CustomEmoji(_)
            | ServerEvent::UserCommunity(_)
            | ServerEvent::VoiceSession(_)
            | ServerEvent::VoiceParticipant(_)
            | ServerEvent::VoiceRing(_)
            | ServerEvent::VoiceSessionEnded { .. }
            | ServerEvent::VoiceSpeaking { .. }
            | ServerEvent::CommunityBan(_)
            | ServerEvent::VoiceMute(_)
            | ServerEvent::MessageAnnotation(_)
            | ServerEvent::UserAnnotation(_)
            | ServerEvent::CommunityPlugin(_)
            | ServerEvent::PluginNotice { .. }
            | ServerEvent::PluginEvent { .. }
            | ServerEvent::Invite(_) => None,
        }
    }
}

/// What an override's update sets, when it carries both sides; one carrying either alone says
/// too little to set it by.
fn overridden(
    allow: Option<&[Permission]>,
    deny: Option<&[Permission]>,
) -> Option<(Permissions, Permissions)> {
    Some((from_names(allow?), from_names(deny?)))
}

/// Sets, or with `None` clears, `role`'s override in `list`; whether that changed it.
fn set_override(
    list: &mut Vec<Override>,
    role: RoleId,
    set: Option<(Permissions, Permissions)>,
) -> bool {
    let had = list
        .iter()
        .find(|o| o.role == role)
        .map(|o| (o.allow, o.deny));
    if had == set {
        return false;
    }
    list.retain(|o| o.role != role);
    if let Some((allow, deny)) = set {
        list.push(Override { role, allow, deny });
    }
    true
}

impl CommunityModel {
    /// A community with no owner, roles, or channels, which its changes then fill in.
    pub fn new(community: CommunityId) -> Self {
        CommunityModel {
            community,
            owner: None,
            roles: HashMap::new(),
            categories: HashMap::new(),
            channel_overrides: HashMap::new(),
            category_overrides: HashMap::new(),
        }
    }

    /// Applies `change`; whether the model changed, which it does not when it already
    /// reflected the change.
    pub fn apply(&mut self, change: &ModelChange) -> bool {
        match change {
            ModelChange::Owner(owner) => std::mem::replace(&mut self.owner, *owner) != *owner,
            ModelChange::Role {
                id,
                permissions,
                everyone,
            } => {
                let before = self.roles.get(id).copied();
                let entry = self
                    .roles
                    .entry(*id)
                    .or_insert((Permissions::empty(), false));
                if let Some(permissions) = permissions {
                    entry.0 = *permissions;
                }
                if let Some(everyone) = everyone {
                    entry.1 = *everyone;
                }
                before != Some(*entry)
            }
            ModelChange::RoleDeleted(id) => {
                let mut changed = self.roles.remove(id).is_some();
                for list in self
                    .channel_overrides
                    .values_mut()
                    .chain(self.category_overrides.values_mut())
                {
                    let had = list.len();
                    list.retain(|o| o.role != *id);
                    changed |= list.len() != had;
                }
                changed
            }
            ModelChange::ChannelDeleted(channel) => {
                self.categories.remove(channel).is_some()
                    | self.channel_overrides.remove(channel).is_some()
            }
            ModelChange::CategoryDeleted(category) => {
                self.category_overrides.remove(category).is_some()
            }
            ModelChange::ChannelCreated { channel, category }
            | ModelChange::ChannelCategory { channel, category } => {
                self.categories.insert(*channel, *category) != Some(*category)
            }
            ModelChange::ChannelOverride { channel, role, set } => set_override(
                self.channel_overrides.entry(*channel).or_default(),
                *role,
                *set,
            ),
            ModelChange::CategoryOverride {
                category,
                role,
                set,
            } => set_override(
                self.category_overrides.entry(*category).or_default(),
                *role,
                *set,
            ),
        }
    }

    /// Whether `channel` is a live channel of the community, as opposed to one not yet made (or
    /// deleted), which nobody viewed.
    pub fn knows(&self, channel: ChannelId) -> bool {
        self.categories.contains_key(&channel)
    }

    /// Whether `user` owns the community, and so views every channel.
    pub fn is_owner(&self, user: UserId) -> bool {
        self.owner == Some(user)
    }

    /// What `user`, holding `roles` besides everyone's, may do across the community.
    fn access_of(&self, user: UserId, roles: &[RoleId]) -> CommunityAccess {
        let grants = self
            .roles
            .iter()
            .filter(|(id, (_, everyone))| *everyone || roles.contains(id))
            .map(|(id, (permissions, everyone))| RoleGrant {
                id: *id,
                // Rank plays no part in what they may see.
                position: 0,
                permissions: *permissions,
                everyone: *everyone,
            })
            .collect();
        CommunityAccess::resolve(user, self.community, self.owner == Some(user), grants)
    }

    /// Whether `user`, holding `roles` besides everyone's, holds a community permission.
    pub fn holds(&self, user: UserId, roles: &[RoleId], permission: Permissions) -> bool {
        self.access_of(user, roles).has(permission)
    }

    /// Whether `user`, holding `roles` besides everyone's, may view `channel`, a channel of
    /// this community that is not a thread.
    pub fn can_view(&self, user: UserId, roles: &[RoleId], channel: ChannelId) -> bool {
        self.views(&self.access_of(user, roles), channel)
    }

    /// Whether everyone's role alone lets a member view `channel`, a channel of this community
    /// that is not a thread: whether every member may.
    pub fn everyone_views(&self, channel: ChannelId) -> bool {
        // The nil id owns no community, so this is a member holding everyone's role alone.
        self.views(&self.access_of(UserId(uuid::Uuid::nil()), &[]), channel)
    }

    fn views(&self, access: &CommunityAccess, channel: ChannelId) -> bool {
        let none = Vec::new();
        let category = self
            .categories
            .get(&channel)
            .copied()
            .flatten()
            .and_then(|category| self.category_overrides.get(&category))
            .unwrap_or(&none);
        let own = self.channel_overrides.get(&channel).unwrap_or(&none);
        access
            .in_channel(category, own)
            .contains(Permissions::VIEW_CHANNEL)
    }

    /// Whether `user`, holding `roles` besides everyone's, may learn of `category`: whether its
    /// own overrides, applied to what they may do across the community, leave them View channel
    /// there. A category the model holds no overrides of is decided by the community's
    /// permissions alone. What its channels' own overrides allow does not reveal it: a channel
    /// one may view in a category one may not is listed under no category they know.
    pub fn can_view_category(&self, user: UserId, roles: &[RoleId], category: CategoryId) -> bool {
        let none = Vec::new();
        let overrides = self.category_overrides.get(&category).unwrap_or(&none);
        self.access_of(user, roles)
            .in_channel(overrides, &none)
            .contains(Permissions::VIEW_CHANNEL)
    }

    /// The models of `communities` as the database has them. Five queries however many there
    /// are.
    pub async fn load(
        conn: &mut AsyncPgConnection,
        communities: &[CommunityId],
    ) -> crate::Result<HashMap<CommunityId, CommunityModel>> {
        let mut models: HashMap<CommunityId, CommunityModel> = HashMap::new();
        if communities.is_empty() {
            return Ok(models);
        }
        let ids = communities.to_vec();
        let owners: Vec<(CommunityId, Option<UserId>)> = community::table
            .select((community::id, community::owner))
            .filter(community::id.eq_any(&ids))
            .load(conn)
            .await?;
        for (id, owner) in owners {
            models.insert(
                id,
                CommunityModel {
                    owner,
                    ..CommunityModel::new(id)
                },
            );
        }
        let roles: Vec<(CommunityId, RoleId, Permissions, bool)> = community_role::table
            .select((
                community_role::community,
                community_role::id,
                community_role::permissions,
                community_role::everyone,
            ))
            .filter(community_role::community.eq_any(&ids))
            .filter(community_role::deleted_at.is_null())
            .load(conn)
            .await?;
        for (community, id, permissions, everyone) in roles {
            if let Some(model) = models.get_mut(&community) {
                model.roles.insert(id, (permissions, everyone));
            }
        }
        let channels: Vec<(ChannelId, Option<CommunityId>, Option<CategoryId>)> = channel::table
            .select((channel::id, channel::community, channel::parent_category))
            .filter(
                channel::community
                    .eq_any(ids.iter().map(|c| Some(*c)))
                    .and(channel::parent_channel.is_null())
                    .and(channel::deleted_at.is_null()),
            )
            .load(conn)
            .await?;
        for (id, community, category) in channels {
            if let Some(model) = community.and_then(|c| models.get_mut(&c)) {
                model.categories.insert(id, category);
            }
        }
        let channel_overrides: Vec<(Option<CommunityId>, ChannelId, Override)> =
            channel_override::table
                .inner_join(channel::table)
                .select((
                    channel::community,
                    channel_override::channel,
                    (
                        channel_override::role,
                        channel_override::allow,
                        channel_override::deny,
                    ),
                ))
                // Only live channels' overrides count (threads carry none), found through
                // `channel_community_live`.
                .filter(
                    channel::community
                        .eq_any(ids.iter().map(|c| Some(*c)))
                        .and(channel::parent_channel.is_null())
                        .and(channel::deleted_at.is_null()),
                )
                .load(conn)
                .await?;
        for (community, channel, entry) in channel_overrides {
            if let Some(model) = community.and_then(|c| models.get_mut(&c)) {
                model
                    .channel_overrides
                    .entry(channel)
                    .or_default()
                    .push(entry);
            }
        }
        let category_overrides: Vec<(CommunityId, CategoryId, Override)> = category_override::table
            .inner_join(aspen_schema::category::table)
            .select((
                aspen_schema::category::community,
                category_override::category,
                (
                    category_override::role,
                    category_override::allow,
                    category_override::deny,
                ),
            ))
            .filter(
                aspen_schema::category::community
                    .eq_any(&ids)
                    .and(aspen_schema::category::deleted_at.is_null()),
            )
            .load(conn)
            .await?;
        for (community, category, entry) in category_overrides {
            if let Some(model) = models.get_mut(&community) {
                model
                    .category_overrides
                    .entry(category)
                    .or_default()
                    .push(entry);
            }
        }
        Ok(models)
    }
}

/// The roles `user` holds in each of `communities` besides everyone's.
pub async fn member_roles(
    conn: &mut AsyncPgConnection,
    user: UserId,
    communities: &[CommunityId],
) -> crate::Result<HashMap<CommunityId, Vec<RoleId>>> {
    let rows: Vec<(CommunityId, RoleId)> = community_member_role::table
        .select((
            community_member_role::community,
            community_member_role::role,
        ))
        .filter(
            community_member_role::user
                .eq(user)
                .and(community_member_role::community.eq_any(communities.to_vec())),
        )
        .load(conn)
        .await?;
    let mut held: HashMap<CommunityId, Vec<RoleId>> = HashMap::new();
    for (community, role) in rows {
        held.entry(community).or_default().push(role);
    }
    Ok(held)
}

/// Which channels of some communities one user may view, loaded once for a read that lists
/// several kinds of thing in them. Only `load` makes one, so a reader that takes a `Visibility`
/// cannot be handed channels nobody checked; the readers of what lies in a community's channels
/// take one and keep only what it lets the user see.
pub struct Visibility {
    user: UserId,
    /// The communities it was loaded for, which its readers read.
    listed: Vec<CommunityId>,
    /// Whether the user moderates the deployment, and so views every channel.
    moderator: bool,
    models: HashMap<CommunityId, CommunityModel>,
    roles: HashMap<CommunityId, Vec<RoleId>>,
    /// Each listed channel's community.
    communities: HashMap<ChannelId, CommunityId>,
}

impl Visibility {
    pub async fn load(
        state: &crate::context::GlobalServerContext,
        user: UserId,
        communities: &[CommunityId],
    ) -> crate::Result<Self> {
        let mut conn = state.connection_pool.get().await?;
        Self::load_on(conn.as_mut(), user, communities).await
    }

    /// As `load`, on a connection the caller holds, such as inside the transaction that acts on
    /// what it allows.
    pub async fn load_on(
        conn: &mut AsyncPgConnection,
        user: UserId,
        communities: &[CommunityId],
    ) -> crate::Result<Self> {
        // A deleted community is in no view: nothing of it is listed, searched, or read.
        let live: HashSet<CommunityId> = community::table
            .select(community::id)
            .filter(
                community::id
                    .eq_any(communities)
                    .and(community::deleted_at.is_null()),
            )
            .load::<CommunityId>(conn)
            .await?
            .into_iter()
            .collect();
        let listed: Vec<CommunityId> = communities
            .iter()
            .copied()
            .filter(|community| live.contains(community))
            .collect();
        let models = CommunityModel::load(conn, &listed).await?;
        let roles = member_roles(conn, user, &listed).await?;
        let moderator = crate::deployment::is_moderator(conn, user).await?;
        let communities = models
            .iter()
            .flat_map(|(community, model)| model.categories.keys().map(|c| (*c, *community)))
            .collect();
        Ok(Visibility {
            user,
            listed,
            moderator,
            models,
            roles,
            communities,
        })
    }

    /// The user whose view this is.
    pub fn user(&self) -> UserId {
        self.user
    }

    /// The communities it covers: those it was loaded for, less any deleted.
    pub fn communities(&self) -> &[CommunityId] {
        &self.listed
    }

    /// Every channel of the communities that the user may view, threads aside (each is viewed
    /// as its parent is).
    pub fn visible_channels(&self) -> Vec<ChannelId> {
        self.communities
            .keys()
            .copied()
            .filter(|channel| self.can_view(*channel))
            .collect()
    }

    /// Whether the user may learn of `category`, a category of `community`, one of the
    /// communities it covers (`CommunityModel::can_view_category`); a deployment moderator
    /// learns of every one.
    pub fn can_view_category(&self, community: CommunityId, category: CategoryId) -> bool {
        if self.moderator {
            return true;
        }
        let none = Vec::new();
        self.models.get(&community).is_some_and(|model| {
            model.can_view_category(
                self.user,
                self.roles.get(&community).unwrap_or(&none),
                category,
            )
        })
    }

    /// Whether the user may view `channel`. A channel of none of the communities (a DM, or a
    /// thread, which is answered by its parent where it is read) is not this struct's to
    /// refuse.
    pub fn can_view(&self, channel: ChannelId) -> bool {
        let Some(community) = self.communities.get(&channel) else {
            return true;
        };
        if self.moderator {
            return true;
        }
        let none = Vec::new();
        self.models.get(community).is_some_and(|model| {
            model.can_view(
                self.user,
                self.roles.get(community).unwrap_or(&none),
                channel,
            )
        })
    }
}

/// Who of a community is online, by what decides what they may view: each distinct set of roles
/// held (the owner apart), with how many hold it, beside the community's model. Asking how many
/// may view a channel then takes one check per distinct set rather than one per person
/// ([`OnlineGroups::viewers_of`]).
pub struct OnlineGroups {
    model: CommunityModel,
    /// A member holding each set, the set, and how many hold it.
    groups: Vec<(UserId, Vec<RoleId>, u32)>,
}

impl OnlineGroups {
    /// How many of them may view `place`, a channel of the community that is not a thread.
    pub fn viewers_of(&self, place: ChannelId) -> u32 {
        self.groups
            .iter()
            .filter(|(user, roles, _)| self.model.can_view(*user, roles, place))
            .map(|(_, _, count)| *count)
            .sum()
    }
}

/// `online`'s members of `community`, grouped as [`OnlineGroups`]. Three queries however many
/// there are.
pub async fn online_groups(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    online: &HashSet<UserId>,
) -> crate::Result<Option<OnlineGroups>> {
    let listed: Vec<UserId> = online.iter().copied().collect();
    let members: Vec<UserId> = community_user::table
        .select(community_user::user)
        .filter(community_user::community.eq(community))
        .filter(community_user::user.eq_any(&listed))
        .load(conn)
        .await?;
    let Some(model) = CommunityModel::load(conn, &[community])
        .await?
        .remove(&community)
    else {
        return Ok(None);
    };
    let mut roles: HashMap<UserId, Vec<RoleId>> = HashMap::new();
    for (user, role) in community_member_role::table
        .select((community_member_role::user, community_member_role::role))
        .filter(community_member_role::community.eq(community))
        .filter(community_member_role::user.eq_any(&members))
        .load::<(UserId, RoleId)>(conn)
        .await?
    {
        roles.entry(user).or_default().push(role);
    }
    let mut by_set: HashMap<(bool, Vec<RoleId>), (UserId, u32)> = HashMap::new();
    for user in members {
        let mut held = roles.remove(&user).unwrap_or_default();
        held.sort();
        let key = (model.owner == Some(user), held);
        by_set.entry(key).or_insert((user, 0)).1 += 1;
    }
    Ok(Some(OnlineGroups {
        groups: by_set
            .into_iter()
            .map(|((_, held), (user, count))| (user, held, count))
            .collect(),
        model,
    }))
}

/// Which of `users` belong to `community` and may view `place`, a channel of it that is not a
/// thread. Three queries however many there are.
pub async fn viewers(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    users: &HashSet<UserId>,
    place: ChannelId,
) -> crate::Result<HashSet<UserId>> {
    let listed: Vec<UserId> = users.iter().copied().collect();
    let members: Vec<UserId> = community_user::table
        .select(community_user::user)
        .filter(community_user::community.eq(community))
        .filter(community_user::user.eq_any(&listed))
        .load(conn)
        .await?;
    let Some(model) = CommunityModel::load(conn, &[community])
        .await?
        .remove(&community)
    else {
        return Ok(HashSet::new());
    };
    let mut roles: HashMap<UserId, Vec<RoleId>> = HashMap::new();
    for (user, role) in community_member_role::table
        .select((community_member_role::user, community_member_role::role))
        .filter(community_member_role::community.eq(community))
        .filter(community_member_role::user.eq_any(&members))
        .load::<(UserId, RoleId)>(conn)
        .await?
    {
        roles.entry(user).or_default().push(role);
    }
    let none = Vec::new();
    Ok(members
        .into_iter()
        .filter(|user| model.can_view(*user, roles.get(user).unwrap_or(&none), place))
        .collect())
}

/// Which of `pairs`, each a user and a channel of `community` that is not a thread, the user
/// belongs to the community and may view. Three queries however many there are.
pub async fn may_view(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    pairs: &[(UserId, ChannelId)],
) -> crate::Result<HashSet<(UserId, ChannelId)>> {
    let users: HashSet<UserId> = pairs.iter().map(|(user, _)| *user).collect();
    let listed: Vec<UserId> = users.into_iter().collect();
    let members: HashSet<UserId> = community_user::table
        .select(community_user::user)
        .filter(community_user::community.eq(community))
        .filter(community_user::user.eq_any(&listed))
        .load::<UserId>(conn)
        .await?
        .into_iter()
        .collect();
    let Some(model) = CommunityModel::load(conn, &[community])
        .await?
        .remove(&community)
    else {
        return Ok(HashSet::new());
    };
    let members_listed: Vec<UserId> = members.iter().copied().collect();
    let mut roles: HashMap<UserId, Vec<RoleId>> = HashMap::new();
    for (user, role) in community_member_role::table
        .select((community_member_role::user, community_member_role::role))
        .filter(community_member_role::community.eq(community))
        .filter(community_member_role::user.eq_any(&members_listed))
        .load::<(UserId, RoleId)>(conn)
        .await?
    {
        roles.entry(user).or_default().push(role);
    }
    let none = Vec::new();
    Ok(pairs
        .iter()
        .copied()
        .filter(|(user, place)| {
            members.contains(user)
                && model.can_view(*user, roles.get(user).unwrap_or(&none), *place)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    /// What `payload` changes, read with its kind as `publish_event` names it.
    fn read(payload: &str) -> Option<ModelChange> {
        ModelChange::read(crate::events::kind_of(payload).as_deref(), payload)
    }

    #[test]
    fn events_are_read_as_the_changes_they_make() {
        use aspen_wire::message_enum::{self as wire, server_event::*};
        let role = RoleId(id(1));
        let channel = ChannelId(id(2));
        let category = CategoryId(id(3));
        let user = UserId(id(4));
        let community = CommunityId(id(9));
        let of = |event: ServerEvent| read(&serde_json::to_string(&event).unwrap());
        let made = wire::Role {
            id: role,
            community,
            name: "x".into(),
            position: 1,
            permissions: vec![Permission::ViewChannel],
            everyone: false,
            bot: None,
            hue: None,
            hoist: false,
        };
        assert_eq!(
            of(ServerEvent::Role(RoleEvent::Create(made.clone()))),
            Some(ModelChange::Role {
                id: role,
                permissions: Some(Permissions::VIEW_CHANNEL),
                everyone: Some(false),
            })
        );
        // A permission a newer server names is passed over, and the rest still applies.
        let mut newer = serde_json::to_value(ServerEvent::Role(RoleEvent::Create(made))).unwrap();
        newer["permissions"] = serde_json::json!(["viewChannel", "somethingNewer"]);
        assert_eq!(
            read(&newer.to_string()),
            Some(ModelChange::Role {
                id: role,
                permissions: Some(Permissions::VIEW_CHANNEL),
                everyone: Some(false),
            })
        );
        assert_eq!(
            of(ServerEvent::Role(RoleEvent::Update {
                id: role,
                name: None,
                position: Some(2),
                permissions: None,
                hue: None,
                hoist: None,
            })),
            Some(ModelChange::Role {
                id: role,
                permissions: None,
                everyone: None,
            })
        );
        assert_eq!(
            of(ServerEvent::ChannelOverride(ChannelOverrideEvent::Delete {
                channel,
                role
            })),
            Some(ModelChange::ChannelOverride {
                channel,
                role,
                set: None,
            })
        );
        let moved = |parent_category, name| ChannelEvent::Update {
            id: channel,
            parent_category,
            community: None,
            name,
            sort_index: None,
            reply_count: None,
            last_reply_at: None,
            recipients: None,
            mana_recharge: None,
            mana_max: None,
        };
        assert_eq!(
            of(ServerEvent::Channel(moved(Some(Some(category)), None))),
            Some(ModelChange::ChannelCategory {
                channel,
                category: Some(category),
            })
        );
        // Moved out of every category: the `null` is a change, which an absent field is not.
        assert_eq!(
            of(ServerEvent::Channel(moved(Some(None), None))),
            Some(ModelChange::ChannelCategory {
                channel,
                category: None,
            })
        );
        assert_eq!(
            of(ServerEvent::Channel(moved(None, Some("n".into())))),
            None
        );
        let created = |community, parent_channel| {
            ServerEvent::Channel(ChannelEvent::Create(wire::Channel {
                id: channel,
                parent_category: None,
                community,
                name: "n".into(),
                ty: crate::channel::ChannelType::Text,
                sort_index: 0,
                parent_channel,
                starter_message: None,
                reply_count: 0,
                last_reply_at: None,
                recipients: Vec::new(),
                plugin_type: None,
                mana_recharge: None,
                mana_max: None,
            }))
        };
        assert_eq!(
            of(created(Some(community), None)),
            Some(ModelChange::ChannelCreated {
                channel,
                category: None,
            })
        );
        // A thread is viewed as its parent is, and a DM has no community.
        assert_eq!(of(created(Some(community), Some(ChannelId(id(5))))), None);
        assert_eq!(of(created(None, None)), None);
        let owned = |owner| {
            ServerEvent::Community(CommunityEvent::Update {
                id: community,
                name: None,
                icon: None,
                owner,
                default_channel: None,
                suppress_join_messages: None,
                small: None,
            })
        };
        assert_eq!(
            of(owned(Some(Some(user)))),
            Some(ModelChange::Owner(Some(user)))
        );
        assert_eq!(of(owned(Some(None))), Some(ModelChange::Owner(None)));
        assert_eq!(of(owned(None)), None);
        let category = CategoryId(id(10));
        assert_eq!(
            of(ServerEvent::Category(CategoryEvent::Delete {
                id: category
            })),
            Some(ModelChange::CategoryDeleted(category))
        );
        assert_eq!(
            of(ServerEvent::Category(CategoryEvent::Update {
                id: category,
                name: Some("n".into()),
                sort_index: None,
            })),
            None
        );
        assert_eq!(
            of(ServerEvent::Message(MessageEvent::Delete {
                id: crate::MessageId(id(11)),
            })),
            None
        );
    }

    #[test]
    fn the_model_follows_its_changes() {
        let everyone = RoleId(id(1));
        let moderator = RoleId(id(2));
        let channel = ChannelId(id(3));
        let category = CategoryId(id(4));
        let member = UserId(id(5));
        let mut model = CommunityModel::new(CommunityId(id(6)));
        model.apply(&ModelChange::Role {
            id: everyone,
            permissions: Some(Permissions::MEMBER_TEMPLATE),
            everyone: Some(true),
        });
        model.apply(&ModelChange::Role {
            id: moderator,
            permissions: Some(Permissions::empty()),
            everyone: Some(false),
        });
        assert!(model.apply(&ModelChange::ChannelCreated {
            channel,
            category: None,
        }));
        assert!(model.can_view(member, &[], channel));
        let hidden = ModelChange::ChannelOverride {
            channel,
            role: everyone,
            set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
        };
        assert!(model.apply(&hidden));
        // Applying a change twice is applying it once, and the second says it changed nothing.
        assert!(!model.apply(&hidden));
        assert!(!model.apply(&ModelChange::ChannelCategory {
            channel,
            category: None,
        }));
        assert!(!model.can_view(member, &[], channel));
        // A category's overrides come before the channel's own, so a moderator allowance on
        // the category does not lift the channel's denial for everyone...
        model.apply(&ModelChange::CategoryOverride {
            category,
            role: moderator,
            set: Some((Permissions::VIEW_CHANNEL, Permissions::empty())),
        });
        model.apply(&ModelChange::ChannelCategory {
            channel,
            category: Some(category),
        });
        assert!(!model.can_view(member, &[moderator], channel));
        // ...but with the denial moved to the category, it wins over it there.
        model.apply(&ModelChange::ChannelOverride {
            channel,
            role: everyone,
            set: None,
        });
        model.apply(&ModelChange::CategoryOverride {
            category,
            role: everyone,
            set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
        });
        assert!(model.can_view(member, &[moderator], channel));
        assert!(model.apply(&ModelChange::RoleDeleted(moderator)));
        assert!(!model.apply(&ModelChange::RoleDeleted(moderator)));
        assert!(!model.can_view(member, &[moderator], channel));
        assert!(model.apply(&ModelChange::Owner(Some(member))));
        assert!(!model.apply(&ModelChange::Owner(Some(member))));
        assert!(model.can_view(member, &[], channel));
        assert!(model.apply(&ModelChange::ChannelDeleted(channel)));
        assert!(!model.apply(&ModelChange::ChannelDeleted(channel)));
    }

    #[test]
    fn view_all_channels_follows_the_role_that_gives_it() {
        let everyone = RoleId(id(1));
        let staff = RoleId(id(2));
        let channel = ChannelId(id(3));
        let category = CategoryId(id(4));
        let member = UserId(id(5));
        let mut model = CommunityModel::new(CommunityId(id(6)));
        model.apply(&ModelChange::Role {
            id: everyone,
            permissions: Some(Permissions::MEMBER_TEMPLATE),
            everyone: Some(true),
        });
        model.apply(&ModelChange::Role {
            id: staff,
            permissions: Some(Permissions::empty()),
            everyone: Some(false),
        });
        model.apply(&ModelChange::ChannelCreated {
            channel,
            category: Some(category),
        });
        let hide = Some((Permissions::empty(), Permissions::VIEW_CHANNEL));
        model.apply(&ModelChange::CategoryOverride {
            category,
            role: everyone,
            set: hide,
        });
        model.apply(&ModelChange::ChannelOverride {
            channel,
            role: staff,
            set: hide,
        });
        assert!(!model.can_view(member, &[staff], channel));
        assert!(!model.can_view_category(member, &[staff], category));
        let gives = |permissions| ModelChange::Role {
            id: staff,
            permissions: Some(permissions),
            everyone: None,
        };
        assert!(model.apply(&gives(Permissions::VIEW_ALL_CHANNELS)));
        // It outlasts a denial to the very role that gives it, in the channel and its category.
        assert!(model.can_view(member, &[staff], channel));
        assert!(model.can_view_category(member, &[staff], category));
        assert!(!model.can_view(member, &[], channel));
        assert!(!model.everyone_views(channel));
        assert!(model.apply(&gives(Permissions::empty())));
        assert!(!model.can_view(member, &[staff], channel));
        assert!(!model.can_view_category(member, &[staff], category));
    }
}
