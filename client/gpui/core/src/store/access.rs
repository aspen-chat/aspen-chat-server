//! What the caller may do, as the store can tell from the roles, overrides, and memberships it
//! holds. Resolution is the server's own (`aspen_wire::permissions`); the client decides with it
//! only what to offer, and the server checks every request itself.

use aspen_wire::RoleId;
use aspen_wire::message_enum::Role;
use aspen_wire::permissions::{
    MODERATION, MODERATOR_RANK, Override, Permissions, RoleGrant, community_permissions,
    in_channel, role_rank,
};

/// What one member, or a deployment moderator, may do across one community.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityAccess {
    pub owner: bool,
    /// Whether they hold Moderate any community, which reaches every community.
    pub moderator: bool,
    /// Every role they hold, everyone's included, lowest first.
    pub roles: Vec<RoleGrant>,
    /// What they may do across the community, what moderating adds among it.
    pub held: Permissions,
    /// What their roles alone allow.
    pub member_held: Permissions,
}

impl CommunityAccess {
    pub(crate) fn new(owner: bool, roles: Vec<RoleGrant>, moderator: bool) -> Self {
        let member_held = community_permissions(owner, &roles);
        let held = if moderator {
            member_held | MODERATION
        } else {
            member_held
        };
        CommunityAccess {
            owner,
            moderator,
            roles,
            held,
            member_held,
        }
    }

    pub fn has(&self, permission: Permissions) -> bool {
        self.held.contains(permission)
    }

    /// Whether doing what `permission` allows would be moderation, allowed by nothing else.
    pub fn moderating(&self, permission: Permissions) -> bool {
        self.moderator && !self.member_held.contains(permission)
    }

    /// Their highest role's position, `MODERATOR_RANK` for a moderator, `OWNER_RANK` for the
    /// owner.
    pub fn rank(&self) -> i32 {
        if self.moderator && !self.owner {
            MODERATOR_RANK
        } else {
            self.role_rank()
        }
    }

    /// Their rank from the community alone, which is what others act on them by.
    pub fn role_rank(&self) -> i32 {
        role_rank(self.owner, &self.roles)
    }

    /// Whether they may act on a role or member ranked at `position`.
    pub fn outranks(&self, position: i32) -> bool {
        position < self.rank()
    }

    /// Their permissions in a channel, after its category's overrides and then its own.
    pub fn in_channel(&self, category: &[Override], channel: &[Override]) -> Permissions {
        in_channel(
            self.owner,
            self.moderator,
            self.held,
            &self.roles,
            category,
            channel,
        )
    }
}

/// Every channel permission but bypassing mana, which only a community's roles give, and
/// pinning too: what each recipient of a DM may do there. The server's `IN_DM`, with pinning,
/// which the server checks only in a community.
pub const DM_PERMISSIONS: Permissions = Permissions::IN_DM.union(Permissions::PIN_MESSAGES);
/// What a deployment moderator may do in a DM they are not in: look, and take things away.
pub const DM_MODERATION: Permissions =
    Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_MESSAGES);
/// A DM that is read and not answered: a one-to-one DM with someone the caller blocked, or the
/// system account's notices.
pub const DM_READ_ONLY: Permissions = Permissions::VIEW_CHANNEL;

/// What someone may do across a community, given the roles they hold besides everyone's
/// (`None` when no read has said), whether they own it, and whether they moderate the
/// deployment; `None` when they are not known to be a member. `roles`, the community's, lowest
/// first, is read only when they are.
pub(crate) fn member_access<'a>(
    holds: Option<&[RoleId]>,
    owner: bool,
    moderator: bool,
    roles: impl FnOnce() -> Vec<&'a Role>,
) -> Option<CommunityAccess> {
    if holds.is_none() && !owner && !moderator {
        return None;
    }
    // Holding no roles at all, not even everyone's, is a moderator's who is not a member.
    let held: Vec<RoleGrant> = match holds {
        Some(holds) => roles()
            .into_iter()
            .filter(|role| role.everyone || holds.contains(&role.id))
            .map(RoleGrant::from)
            .collect(),
        None if owner => roles()
            .into_iter()
            .filter(|role| role.everyone)
            .map(RoleGrant::from)
            .collect(),
        None => Vec::new(),
    };
    Some(CommunityAccess::new(owner, held, moderator))
}

/// What the caller may do in a DM: `DM_PERMISSIONS` as a recipient, unless `read_only`
/// (a block, or the system account's notices) leaves it to be read; a deployment moderator who
/// is not a recipient may look and take things away.
pub(crate) fn dm_access(recipient: bool, read_only: bool, moderator: bool) -> Permissions {
    if read_only {
        DM_READ_ONLY
    } else if recipient || !moderator {
        DM_PERMISSIONS
    } else {
        DM_MODERATION
    }
}
