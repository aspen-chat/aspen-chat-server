//! Community permissions: the set the database stores, their names on the wire, and how a
//! member's roles and the overrides of a channel and its category resolve into what they may do,
//! which the server (`app::permissions`) and the GPUI client both resolve through.
//!
//! Every member holds the community's everyone role, and whichever others they are given. A
//! member's permissions across the community are the union of their roles'. In a channel, the
//! channel permissions among them are then adjusted twice, first by the overrides of the
//! channel's category and then by the channel's own: at each step the everyone role's override
//! applies first, and then those of the member's other roles together, denials before
//! allowances, so an allowance for one of their roles wins over a denial for everyone. The
//! owner holds every permission, and no override touches them. A member holding View all
//! channels views every channel and category whatever the overrides say, as a deployment
//! moderator does; every other channel permission is still decided by them.

use crate::RoleId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

bitflags::bitflags! {
    /// A set of permissions, as the bits the database stores. The values are fixed: migrations
    /// write them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(
        feature = "database",
        derive(diesel::FromSqlRow, diesel::AsExpression),
        diesel(sql_type = diesel::sql_types::BigInt)
    )]
    pub struct Permissions: i64 {
        // Across the community, bits 0 to 31.
        const MANAGE_COMMUNITY = 1 << 0;
        const MANAGE_CHANNELS = 1 << 1;
        const MANAGE_CATEGORIES = 1 << 2;
        const CREATE_INVITES = 1 << 3;
        const MANAGE_INVITES = 1 << 4;
        const MANAGE_ROLES = 1 << 5;
        const ASSIGN_ROLES = 1 << 6;
        const REMOVE_MEMBERS = 1 << 7;
        const MANAGE_MESSAGES = 1 << 8;
        const PIN_MESSAGES = 1 << 9;
        const MANAGE_CALLS = 1 << 10;
        const ADD_BOTS = 1 << 11;
        const MANAGE_CUSTOM_EMOJI = 1 << 12;
        const BAN_MEMBERS = 1 << 13;
        const CHANGE_NICKNAME = 1 << 14;
        const MANAGE_NICKNAMES = 1 << 15;
        const MANAGE_PLUGINS = 1 << 16;
        /// View every channel and category of the community, whatever their overrides say
        /// (`CommunityAccess::in_channel`).
        const VIEW_ALL_CHANNELS = 1 << 17;

        // In a channel, and adjustable per channel and category, bits 32 to 62.
        const VIEW_CHANNEL = 1 << 32;
        const SEND_MESSAGES = 1 << 33;
        const ATTACH_FILES = 1 << 34;
        const ADD_REACTIONS = 1 << 35;
        const START_THREADS = 1 << 36;
        const SEND_IN_THREADS = 1 << 37;
        const CREATE_POLLS = 1 << 38;
        const JOIN_VOICE = 1 << 39;
        const SPEAK = 1 << 40;
        const SHARE_SCREEN = 1 << 41;
        const MENTION_MEMBERS = 1 << 42;
        const MENTION_ROLES = 1 << 43;
        const MENTION_EVERYONE = 1 << 44;
        const TRANSFER_FILES = 1 << 45;
        const USE_CAMERA = 1 << 46;
        /// Post at once while the channel's mana is low, and never wait for it (`app::mana`).
        const BYPASS_CHANNEL_MANA = 1 << 47;
    }
}

#[cfg(feature = "database")]
crate::bigint_sql_traits!(Permissions);

impl Permissions {
    /// Every permission that holds across the community: those named in bits 0 to 31.
    pub const COMMUNITY: Self = Self::all().intersection(Self::from_bits_retain((1 << 32) - 1));
    /// Every permission an override may adjust: those named in bits 32 to 62.
    pub const CHANNEL: Self =
        Self::all().intersection(Self::from_bits_retain(i64::MAX & !((1 << 32) - 1)));

    /// What a DM's recipients hold in it: every channel permission but Bypass channel mana,
    /// which only a community's roles give.
    pub const IN_DM: Self = Self::CHANNEL.difference(Self::BYPASS_CHANNEL_MANA);

    /// The everyone role of a new community: taking part, tagging one another, inviting
    /// others, and choosing a nickname. Tagging roles and everyone at once, and posting past
    /// the channel's mana, are left to moderators.
    pub const MEMBER_TEMPLATE: Self = Self::CHANNEL
        .difference(Self::MENTION_ROLES)
        .difference(Self::MENTION_EVERYONE)
        .difference(Self::BYPASS_CHANNEL_MANA)
        .union(Self::CREATE_INVITES)
        .union(Self::CHANGE_NICKNAME);
    /// A new community's Moderator role.
    pub const MODERATOR_TEMPLATE: Self = Self::MEMBER_TEMPLATE
        .union(Self::MENTION_ROLES)
        .union(Self::MENTION_EVERYONE)
        .union(Self::MANAGE_INVITES)
        .union(Self::REMOVE_MEMBERS)
        .union(Self::MANAGE_MESSAGES)
        .union(Self::PIN_MESSAGES)
        .union(Self::MANAGE_CALLS)
        .union(Self::ADD_BOTS)
        .union(Self::MANAGE_CUSTOM_EMOJI)
        .union(Self::BAN_MEMBERS)
        .union(Self::MANAGE_NICKNAMES)
        .union(Self::BYPASS_CHANNEL_MANA);
    /// A new community's Admin role: everything but what only the owner may do.
    pub const ADMIN_TEMPLATE: Self = Self::all();

    /// Every bit that names a permission, and no other.
    pub fn valid(self) -> Self {
        Self::from_bits_truncate(self.bits())
    }
}

/// Something a member may be allowed to do. The first group holds across the community; the
/// second is what a channel or category override may allow or deny.
#[crate::open(keep_names)]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    ToSchema,
    JsonSchema,
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    ManageCommunity,
    ManageChannels,
    ManageCategories,
    CreateInvites,
    ManageInvites,
    ManageRoles,
    AssignRoles,
    RemoveMembers,
    ManageMessages,
    PinMessages,
    ManageCalls,
    AddBots,
    ManageCustomEmoji,
    BanMembers,
    ChangeNickname,
    ManageNicknames,
    ManagePlugins,
    ViewAllChannels,
    ViewChannel,
    SendMessages,
    AttachFiles,
    AddReactions,
    StartThreads,
    SendInThreads,
    CreatePolls,
    JoinVoice,
    Speak,
    ShareScreen,
    MentionMembers,
    MentionRoles,
    MentionEveryone,
    TransferFiles,
    UseCamera,
    BypassChannelMana,
}

impl Permission {
    pub const ALL: &'static [Self] = <Self as strum::VariantArray>::VARIANTS;

    pub fn bits(self) -> Permissions {
        match self {
            Permission::ManageCommunity => Permissions::MANAGE_COMMUNITY,
            Permission::ManageChannels => Permissions::MANAGE_CHANNELS,
            Permission::ManageCategories => Permissions::MANAGE_CATEGORIES,
            Permission::CreateInvites => Permissions::CREATE_INVITES,
            Permission::ManageInvites => Permissions::MANAGE_INVITES,
            Permission::ManageRoles => Permissions::MANAGE_ROLES,
            Permission::AssignRoles => Permissions::ASSIGN_ROLES,
            Permission::RemoveMembers => Permissions::REMOVE_MEMBERS,
            Permission::ManageMessages => Permissions::MANAGE_MESSAGES,
            Permission::PinMessages => Permissions::PIN_MESSAGES,
            Permission::ManageCalls => Permissions::MANAGE_CALLS,
            Permission::AddBots => Permissions::ADD_BOTS,
            Permission::ManageCustomEmoji => Permissions::MANAGE_CUSTOM_EMOJI,
            Permission::BanMembers => Permissions::BAN_MEMBERS,
            Permission::ChangeNickname => Permissions::CHANGE_NICKNAME,
            Permission::ManageNicknames => Permissions::MANAGE_NICKNAMES,
            Permission::ManagePlugins => Permissions::MANAGE_PLUGINS,
            Permission::ViewAllChannels => Permissions::VIEW_ALL_CHANNELS,
            Permission::ViewChannel => Permissions::VIEW_CHANNEL,
            Permission::SendMessages => Permissions::SEND_MESSAGES,
            Permission::AttachFiles => Permissions::ATTACH_FILES,
            Permission::AddReactions => Permissions::ADD_REACTIONS,
            Permission::StartThreads => Permissions::START_THREADS,
            Permission::SendInThreads => Permissions::SEND_IN_THREADS,
            Permission::CreatePolls => Permissions::CREATE_POLLS,
            Permission::JoinVoice => Permissions::JOIN_VOICE,
            Permission::Speak => Permissions::SPEAK,
            Permission::ShareScreen => Permissions::SHARE_SCREEN,
            Permission::MentionMembers => Permissions::MENTION_MEMBERS,
            Permission::MentionRoles => Permissions::MENTION_ROLES,
            Permission::MentionEveryone => Permissions::MENTION_EVERYONE,
            Permission::TransferFiles => Permissions::TRANSFER_FILES,
            Permission::UseCamera => Permissions::USE_CAMERA,
            Permission::BypassChannelMana => Permissions::BYPASS_CHANNEL_MANA,
            // No bit this build knows: a client keeps the name beside the bits, to send back.
            #[cfg(feature = "unknown_values")]
            Permission::Unrecognized(_) => Permissions::empty(),
        }
    }
}

crate::wire_name_traits!(Permission);

/// A set of permissions as the names the API uses, in their fixed order.
pub fn to_names(permissions: Permissions) -> Vec<Permission> {
    Permission::ALL
        .iter()
        .copied()
        .filter(|p| permissions.contains(p.bits()))
        .collect()
}

/// The names the API uses as a set of permissions.
pub fn from_names(names: &[Permission]) -> Permissions {
    names.iter().map(|p| p.bits()).collect()
}

/// A role as the resolver needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleGrant {
    pub id: RoleId,
    pub position: i32,
    pub permissions: Permissions,
    pub everyone: bool,
}

/// One role's override in a channel or category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "database", derive(diesel::Queryable))]
pub struct Override {
    pub role: RoleId,
    pub allow: Permissions,
    pub deny: Permissions,
}

/// The rank that decides whom a member may act on: the owner's is above every role's.
pub const OWNER_RANK: i32 = i32::MAX;
/// A deployment moderator's rank: above every role, below only the owner.
pub const MODERATOR_RANK: i32 = i32::MAX - 1;

/// What Moderate any community gives in every community: seeing everything, and the powers
/// that take things away (deleting messages, attachments, reactions, and write-ins, removing
/// members, and clearing nicknames). Renaming and deleting channels and communities are checked
/// by name where they are done.
pub const MODERATION: Permissions = Permissions::VIEW_CHANNEL
    .union(Permissions::MANAGE_MESSAGES)
    .union(Permissions::REMOVE_MEMBERS)
    .union(Permissions::MANAGE_NICKNAMES);

/// What a member may do across a community by being in it: every permission for its owner,
/// and otherwise what their roles allow together.
pub fn community_permissions(owner: bool, roles: &[RoleGrant]) -> Permissions {
    if owner {
        Permissions::all()
    } else {
        roles
            .iter()
            .map(|role| role.permissions)
            .collect::<Permissions>()
            .valid()
    }
}

/// A member's rank from what they are in the community alone: their highest role's position,
/// or `OWNER_RANK` for the owner.
pub fn role_rank(owner: bool, roles: &[RoleGrant]) -> i32 {
    if owner {
        OWNER_RANK
    } else {
        roles.iter().map(|r| r.position).max().unwrap_or(0)
    }
}

/// A member's permissions in a channel, after its category's overrides and then its own.
/// `permissions` are theirs across the community, what moderating the deployment adds among
/// them, and `roles` every role they hold, everyone's included.
pub fn in_channel(
    owner: bool,
    moderator: bool,
    permissions: Permissions,
    roles: &[RoleGrant],
    category: &[Override],
    channel: &[Override],
) -> Permissions {
    if owner {
        return Permissions::all();
    }
    let mut resolved = permissions;
    for layer in [category, channel] {
        resolved = apply(roles, resolved, layer);
    }
    // No override hides a channel from a moderator, or from a holder of View all channels.
    if moderator || permissions.contains(Permissions::VIEW_ALL_CHANNELS) {
        resolved |= Permissions::VIEW_CHANNEL;
    }
    resolved
}

fn apply(roles: &[RoleGrant], permissions: Permissions, overrides: &[Override]) -> Permissions {
    let everyone = roles.iter().find(|r| r.everyone).map(|r| r.id);
    let mut permissions = permissions;
    if let Some(o) = overrides.iter().find(|o| Some(o.role) == everyone) {
        permissions =
            (permissions & !(o.deny & Permissions::CHANNEL)) | (o.allow & Permissions::CHANNEL);
    }
    let (deny, allow) = overrides
        .iter()
        .filter(|o| Some(o.role) != everyone && roles.iter().any(|r| r.id == o.role))
        .fold(
            (Permissions::empty(), Permissions::empty()),
            |(deny, allow), o| (deny | o.deny, allow | o.allow),
        );
    (permissions & !(deny & Permissions::CHANNEL)) | (allow & Permissions::CHANNEL)
}

impl From<&crate::message_enum::Role> for RoleGrant {
    fn from(role: &crate::message_enum::Role) -> Self {
        RoleGrant {
            id: role.id,
            position: role.position,
            permissions: from_names(&role.permissions),
            everyone: role.everyone,
        }
    }
}

impl From<&crate::message_enum::ChannelOverride> for Override {
    fn from(o: &crate::message_enum::ChannelOverride) -> Self {
        Override {
            role: o.role,
            allow: from_names(&o.allow),
            deny: from_names(&o.deny),
        }
    }
}

impl From<&crate::message_enum::CategoryOverride> for Override {
    fn from(o: &crate::message_enum::CategoryOverride) -> Self {
        Override {
            role: o.role,
            allow: from_names(&o.allow),
            deny: from_names(&o.deny),
        }
    }
}
