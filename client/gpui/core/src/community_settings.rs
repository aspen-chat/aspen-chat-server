//! What community settings decide, apart from drawing them (`features/community-settings` in the
//! TypeScript client): which tabs the caller's access opens, the access presets a channel or
//! category leads with, how permissions are grouped, what a ban form asks for, and whom the
//! caller may act on. The server checks every request itself; these only decide what to offer.

use crate::i18n::tr;
use crate::store::CommunityAccess;
use aspen_wire::bulk_ban::{BulkBanCandidate, BulkBanSkip};
use aspen_wire::message_enum::{Community, Role};
use aspen_wire::permissions::{MODERATION, Override, Permission, Permissions, to_names};
use aspen_wire::{CommunityId, RoleId, UserId};
use chrono::{DateTime, Utc};
use indexmap::IndexSet;

/// Community settings' tabs, in their order (`COMMUNITY_TABS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommunityTab {
    Overview,
    Layout,
    Roles,
    Members,
    Emoji,
    Plugins,
}

impl CommunityTab {
    pub const ALL: [CommunityTab; 6] = [
        CommunityTab::Overview,
        CommunityTab::Layout,
        CommunityTab::Roles,
        CommunityTab::Members,
        CommunityTab::Emoji,
        CommunityTab::Plugins,
    ];
}

/// Which tabs `access` opens (`communityTabsFor`): the arrangement for holders of Manage channels
/// or Manage categories, roles for those who may manage or assign them, plugins for holders of
/// Manage plugins, and the rest for every member.
pub fn community_tabs_for(access: Option<&CommunityAccess>) -> Vec<CommunityTab> {
    let has = |permission: Permissions| access.is_some_and(|access| access.has(permission));
    CommunityTab::ALL
        .into_iter()
        .filter(|tab| match tab {
            CommunityTab::Overview | CommunityTab::Members | CommunityTab::Emoji => true,
            CommunityTab::Layout => {
                has(Permissions::MANAGE_CHANNELS) || has(Permissions::MANAGE_CATEGORIES)
            }
            CommunityTab::Roles => has(Permissions::MANAGE_ROLES) || has(Permissions::ASSIGN_ROLES),
            CommunityTab::Plugins => has(Permissions::MANAGE_PLUGINS),
        })
        .collect()
}

/// The groups the role editor shows permissions in (`PERMISSION_GROUPS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionGroup {
    Community,
    Members,
    Moderation,
    Text,
    Voice,
}

impl PermissionGroup {
    pub const ALL: [PermissionGroup; 5] = [
        PermissionGroup::Community,
        PermissionGroup::Members,
        PermissionGroup::Moderation,
        PermissionGroup::Text,
        PermissionGroup::Voice,
    ];

    /// The groups a channel's or category's override adjusts (`CHANNEL_GROUPS`).
    pub const CHANNEL: [PermissionGroup; 2] = [PermissionGroup::Text, PermissionGroup::Voice];

    /// Its permissions, in the order shown.
    pub fn permissions(self) -> &'static [Permission] {
        use Permission::*;
        match self {
            PermissionGroup::Community => &[
                ManageCommunity,
                ManageChannels,
                ManageCategories,
                ViewAllChannels,
                ManagePlugins,
            ],
            PermissionGroup::Members => &[
                CreateInvites,
                ManageInvites,
                ManageRoles,
                AssignRoles,
                RemoveMembers,
                BanMembers,
                AddBots,
                ChangeNickname,
            ],
            PermissionGroup::Moderation => &[
                ManageMessages,
                PinMessages,
                ManageCalls,
                ManageCustomEmoji,
                ManageNicknames,
            ],
            PermissionGroup::Text => &[
                ViewChannel,
                SendMessages,
                AttachFiles,
                AddReactions,
                StartThreads,
                SendInThreads,
                CreatePolls,
                MentionMembers,
                MentionRoles,
                MentionEveryone,
                BypassChannelMana,
            ],
            PermissionGroup::Voice => &[JoinVoice, Speak, ShareScreen, UseCamera, TransferFiles],
        }
    }

    /// Its heading.
    pub fn name(self) -> String {
        match self {
            PermissionGroup::Community => tr::permission_groups::community(),
            PermissionGroup::Members => tr::permission_groups::members(),
            PermissionGroup::Moderation => tr::permission_groups::moderation(),
            PermissionGroup::Text => tr::permission_groups::text(),
            PermissionGroup::Voice => tr::permission_groups::voice(),
        }
    }
}

/// `permissions` as the names a request sends, followed by the names in `held` that this build
/// does not know (a newer deployment's), which no bit stands for. A list the deployment replaces
/// whole (a role's permissions, an override's allow and deny) keeps them so, as the TypeScript
/// client, which holds the names themselves, keeps them; dropping one would take it away.
pub fn names_keeping(permissions: Permissions, held: &[Permission]) -> Vec<Permission> {
    let mut names = to_names(permissions);
    names.extend(
        held.iter()
            .copied()
            .filter(|name| matches!(name, Permission::Unrecognized(_))),
    );
    names
}

/// A permission's name, as people read it.
pub fn permission_name(permission: Permission) -> String {
    match permission {
        Permission::ManageCommunity => tr::permission_names::manage_community::name(),
        Permission::ManageChannels => tr::permission_names::manage_channels::name(),
        Permission::ManageCategories => tr::permission_names::manage_categories::name(),
        Permission::CreateInvites => tr::permission_names::create_invites::name(),
        Permission::ManageInvites => tr::permission_names::manage_invites::name(),
        Permission::ManageRoles => tr::permission_names::manage_roles::name(),
        Permission::AssignRoles => tr::permission_names::assign_roles::name(),
        Permission::RemoveMembers => tr::permission_names::remove_members::name(),
        Permission::ManageMessages => tr::permission_names::manage_messages::name(),
        Permission::PinMessages => tr::permission_names::pin_messages::name(),
        Permission::ManageCalls => tr::permission_names::manage_calls::name(),
        Permission::AddBots => tr::permission_names::add_bots::name(),
        Permission::ManageCustomEmoji => tr::permission_names::manage_custom_emoji::name(),
        Permission::BanMembers => tr::permission_names::ban_members::name(),
        Permission::ChangeNickname => tr::permission_names::change_nickname::name(),
        Permission::ManageNicknames => tr::permission_names::manage_nicknames::name(),
        Permission::ManagePlugins => tr::permission_names::manage_plugins::name(),
        Permission::ViewAllChannels => tr::permission_names::view_all_channels::name(),
        Permission::ViewChannel => tr::permission_names::view_channel::name(),
        Permission::SendMessages => tr::permission_names::send_messages::name(),
        Permission::AttachFiles => tr::permission_names::attach_files::name(),
        Permission::AddReactions => tr::permission_names::add_reactions::name(),
        Permission::StartThreads => tr::permission_names::start_threads::name(),
        Permission::SendInThreads => tr::permission_names::send_in_threads::name(),
        Permission::CreatePolls => tr::permission_names::create_polls::name(),
        Permission::JoinVoice => tr::permission_names::join_voice::name(),
        Permission::Speak => tr::permission_names::speak::name(),
        Permission::ShareScreen => tr::permission_names::share_screen::name(),
        Permission::MentionMembers => tr::permission_names::mention_members::name(),
        Permission::MentionRoles => tr::permission_names::mention_roles::name(),
        Permission::MentionEveryone => tr::permission_names::mention_everyone::name(),
        Permission::TransferFiles => tr::permission_names::transfer_files::name(),
        Permission::UseCamera => tr::permission_names::use_camera::name(),
        Permission::BypassChannelMana => tr::permission_names::bypass_channel_mana::name(),
        // A newer deployment's, by the only name it has.
        Permission::Unrecognized(name) => name.as_str().to_owned(),
    }
}

/// What a permission lets its holder do, in a line.
pub fn permission_hint(permission: Permission) -> String {
    match permission {
        Permission::ManageCommunity => tr::permission_names::manage_community::hint(),
        Permission::ManageChannels => tr::permission_names::manage_channels::hint(),
        Permission::ManageCategories => tr::permission_names::manage_categories::hint(),
        Permission::CreateInvites => tr::permission_names::create_invites::hint(),
        Permission::ManageInvites => tr::permission_names::manage_invites::hint(),
        Permission::ManageRoles => tr::permission_names::manage_roles::hint(),
        Permission::AssignRoles => tr::permission_names::assign_roles::hint(),
        Permission::RemoveMembers => tr::permission_names::remove_members::hint(),
        Permission::ManageMessages => tr::permission_names::manage_messages::hint(),
        Permission::PinMessages => tr::permission_names::pin_messages::hint(),
        Permission::ManageCalls => tr::permission_names::manage_calls::hint(),
        Permission::AddBots => tr::permission_names::add_bots::hint(),
        Permission::ManageCustomEmoji => tr::permission_names::manage_custom_emoji::hint(),
        Permission::BanMembers => tr::permission_names::ban_members::hint(),
        Permission::ChangeNickname => tr::permission_names::change_nickname::hint(),
        Permission::ManageNicknames => tr::permission_names::manage_nicknames::hint(),
        Permission::ManagePlugins => tr::permission_names::manage_plugins::hint(),
        Permission::ViewAllChannels => tr::permission_names::view_all_channels::hint(),
        Permission::ViewChannel => tr::permission_names::view_channel::hint(),
        Permission::SendMessages => tr::permission_names::send_messages::hint(),
        Permission::AttachFiles => tr::permission_names::attach_files::hint(),
        Permission::AddReactions => tr::permission_names::add_reactions::hint(),
        Permission::StartThreads => tr::permission_names::start_threads::hint(),
        Permission::SendInThreads => tr::permission_names::send_in_threads::hint(),
        Permission::CreatePolls => tr::permission_names::create_polls::hint(),
        Permission::JoinVoice => tr::permission_names::join_voice::hint(),
        Permission::Speak => tr::permission_names::speak::hint(),
        Permission::ShareScreen => tr::permission_names::share_screen::hint(),
        Permission::MentionMembers => tr::permission_names::mention_members::hint(),
        Permission::MentionRoles => tr::permission_names::mention_roles::hint(),
        Permission::MentionEveryone => tr::permission_names::mention_everyone::hint(),
        Permission::TransferFiles => tr::permission_names::transfer_files::hint(),
        Permission::UseCamera => tr::permission_names::use_camera::hint(),
        Permission::BypassChannelMana => tr::permission_names::bypass_channel_mana::hint(),
        // Nothing is known of what a newer deployment's lets its holder do.
        Permission::Unrecognized(_) => String::new(),
    }
}

/// The plain settings a channel's or category's access leads with; `Custom` is overrides that
/// are none of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    /// Open to everyone: no overrides at all.
    Everyone,
    /// Seen only by the chosen roles.
    Private,
    /// Read by everyone, written in only by the chosen roles.
    ReadOnly,
    Custom,
}

impl Preset {
    /// The presets offered, in their order.
    pub const OFFERED: [Preset; 3] = [Preset::Everyone, Preset::Private, Preset::ReadOnly];

    /// What it withholds from everyone's role and gives back to the chosen roles.
    pub fn withheld(self) -> Permissions {
        match self {
            Preset::Private => Permissions::VIEW_CHANNEL,
            // Taking part.
            Preset::ReadOnly => Permissions::SEND_MESSAGES
                .union(Permissions::SEND_IN_THREADS)
                .union(Permissions::START_THREADS)
                .union(Permissions::CREATE_POLLS),
            Preset::Everyone | Preset::Custom => Permissions::empty(),
        }
    }

    /// Whether it names roles to let in.
    pub fn takes_roles(self) -> bool {
        matches!(self, Preset::Private | Preset::ReadOnly)
    }
}

/// The overrides a preset amounts to: everyone's role denied what it withholds and each chosen
/// role allowed it back, the chosen roles first, so that applying them in order lets those roles
/// in before everyone else is shut out and their members never lose the channel in between.
/// Open to everyone is no overrides at all.
pub fn preset_overrides(preset: Preset, chosen: &[RoleId], everyone: RoleId) -> Vec<Override> {
    let withheld = preset.withheld();
    if withheld.is_empty() {
        return Vec::new();
    }
    chosen
        .iter()
        .filter(|role| **role != everyone)
        .map(|&role| Override {
            role,
            allow: withheld,
            deny: Permissions::empty(),
        })
        .chain([Override {
            role: everyone,
            allow: Permissions::empty(),
            deny: withheld,
        }])
        .collect()
}

/// Which of the presets the overrides amount to, and the roles it names (`currentPreset`). A
/// preset is current only when the overrides are exactly its own for some roles, leaving out
/// overrides that allow and deny nothing: everyone's role denied what the preset withholds and
/// nothing else, and every other override allowing exactly that and denying nothing. No
/// overrides at all is open to everyone. Anything else is custom, since applying a preset over it
/// would take away whatever the preset does not hold.
pub fn current_preset(overrides: &[Override], everyone: Option<RoleId>) -> (Preset, Vec<RoleId>) {
    let held: Vec<&Override> = overrides
        .iter()
        .filter(|o| !o.allow.is_empty() || !o.deny.is_empty())
        .collect();
    if held.is_empty() {
        return (Preset::Everyone, Vec::new());
    }
    let Some(base) = held.iter().find(|o| Some(o.role) == everyone) else {
        return (Preset::Custom, Vec::new());
    };
    let others: Vec<&&Override> = held.iter().filter(|o| Some(o.role) != everyone).collect();
    for preset in [Preset::Private, Preset::ReadOnly] {
        let withheld = preset.withheld();
        if base.allow.is_empty()
            && base.deny == withheld
            && others
                .iter()
                .all(|o| o.deny.is_empty() && o.allow == withheld)
        {
            return (preset, others.iter().map(|o| o.role).collect());
        }
    }
    (Preset::Custom, Vec::new())
}

/// Whether a form's selection is the setting `current` describes, roles in any order
/// (`selects`).
pub fn selects(preset: Preset, chosen: &IndexSet<RoleId>, current: &(Preset, Vec<RoleId>)) -> bool {
    preset == current.0
        && chosen.len() == current.1.len()
        && current.1.iter().all(|role| chosen.contains(role))
}

/// What applying a preset sends: each override to set, in order, and then each role's to clear,
/// those held that the preset does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetPlan {
    pub set: Vec<Override>,
    pub clear: Vec<RoleId>,
}

/// The requests that turn `held` into `preset` for `chosen`: the preset's overrides that differ
/// from what is held, the chosen roles' before everyone's, then clearing every other held
/// override, which the preset does not keep.
pub fn preset_plan(
    held: &[Override],
    preset: Preset,
    chosen: &[RoleId],
    everyone: RoleId,
) -> PresetPlan {
    let wanted = preset_overrides(preset, chosen, everyone);
    let set = wanted
        .iter()
        .filter(|o| !held.contains(o))
        .copied()
        .collect();
    let clear = held
        .iter()
        .filter(|o| !wanted.iter().any(|w| w.role == o.role))
        .map(|o| o.role)
        .collect();
    PresetPlan { set, clear }
}

/// Where an override that decides a permission is: the category's layer or the channel's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Category,
    Channel,
}

/// Why someone may or may not do something in a channel (`explain`'s reason).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Owner,
    /// They moderate the deployment, which gives it and nothing of theirs does.
    Moderator,
    /// Roles of theirs that allow it.
    Roles(Vec<RoleId>),
    /// Roles of theirs that see every channel, though the overrides hide this one.
    ViewAllChannels(Vec<RoleId>),
    /// None of their roles allows it.
    NoRole,
    /// An override of one of their roles decided it.
    Override {
        layer: Layer,
        role: RoleId,
        allowed: bool,
    },
}

/// Whether someone may do `permission` in a channel with the given overrides, and why
/// (`explain`): the owner may do everything; otherwise their roles decide, then the category's
/// overrides and then the channel's, everyone's role first and then theirs, a denial beaten by an
/// allowance in the same layer. Where that leaves View channel denied, roles that see every
/// channel give it, and what moderating gives is given last. It reaches the same answers as
/// `CommunityAccess::in_channel`, as the permission vectors hold it to.
pub fn explain(
    access: &CommunityAccess,
    permission: Permission,
    category: &[Override],
    channel: &[Override],
) -> (bool, Reason) {
    if access.owner {
        return (true, Reason::Owner);
    }
    let bits = permission.bits();
    let granting: Vec<RoleId> = access
        .roles
        .iter()
        .filter(|role| role.permissions.contains(bits))
        .map(|role| role.id)
        .collect();
    let mut decision = if granting.is_empty() {
        (false, Reason::NoRole)
    } else {
        (true, Reason::Roles(granting))
    };
    let moderated = |decision: (bool, Reason)| {
        if !decision.0 && access.moderator && MODERATION.contains(bits) {
            (true, Reason::Moderator)
        } else {
            decision
        }
    };
    if !Permissions::CHANNEL.contains(bits) {
        return moderated(decision);
    }
    let everyone = access
        .roles
        .iter()
        .find(|role| role.everyone)
        .map(|role| role.id);
    let mine = |role: RoleId| access.roles.iter().any(|held| held.id == role);
    for (layer, overrides) in [(Layer::Category, category), (Layer::Channel, channel)] {
        let decide = |o: &Override, allowed: bool| {
            (
                allowed,
                Reason::Override {
                    layer,
                    role: o.role,
                    allowed,
                },
            )
        };
        if let Some(base) = overrides.iter().find(|o| Some(o.role) == everyone) {
            if base.deny.contains(bits) {
                decision = decide(base, false);
            }
            if base.allow.contains(bits) {
                decision = decide(base, true);
            }
        }
        let others = || {
            overrides
                .iter()
                .filter(|o| Some(o.role) != everyone && mine(o.role))
        };
        if let Some(denying) = others().find(|o| o.deny.contains(bits)) {
            decision = decide(denying, false);
        }
        if let Some(allowing) = others().find(|o| o.allow.contains(bits)) {
            decision = decide(allowing, true);
        }
    }
    if !decision.0 && permission == Permission::ViewChannel {
        let seeing_all: Vec<RoleId> = access
            .roles
            .iter()
            .filter(|role| role.permissions.contains(Permissions::VIEW_ALL_CHANNELS))
            .map(|role| role.id)
            .collect();
        if !seeing_all.is_empty() {
            return (true, Reason::ViewAllChannels(seeing_all));
        }
    }
    moderated(decision)
}

/// How long a ban may be chosen to last (`DURATIONS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BanLength {
    #[default]
    Forever,
    Hour,
    Day,
    Week,
    Month,
}

impl BanLength {
    pub const ALL: [BanLength; 5] = [
        BanLength::Forever,
        BanLength::Hour,
        BanLength::Day,
        BanLength::Week,
        BanLength::Month,
    ];

    /// In seconds; `None` until lifted.
    pub fn seconds(self) -> Option<i32> {
        match self {
            BanLength::Forever => None,
            BanLength::Hour => Some(3_600),
            BanLength::Day => Some(86_400),
            BanLength::Week => Some(7 * 86_400),
            BanLength::Month => Some(30 * 86_400),
        }
    }
}

/// How far back a ban deletes the person's messages (`DELETE_WINDOWS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DeleteWindow {
    #[default]
    None,
    Hour,
    Day,
}

impl DeleteWindow {
    pub const ALL: [DeleteWindow; 3] = [DeleteWindow::None, DeleteWindow::Hour, DeleteWindow::Day];

    /// In seconds; `None` keeps them.
    pub fn seconds(self) -> Option<i32> {
        match self {
            DeleteWindow::None => None,
            DeleteWindow::Hour => Some(3_600),
            DeleteWindow::Day => Some(86_400),
        }
    }
}

/// What a ban form holds (`BanChoice`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BanChoice {
    pub reason: String,
    pub length: BanLength,
    pub window: DeleteWindow,
}

/// What a ban asks the server, as the request's fields: the reason trimmed and left out when
/// empty, as the request's own type for it (`R`), and the deletion left out where the banner may
/// not delete (`banRequest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanTerms<R> {
    pub reason: Option<R>,
    pub duration_seconds: Option<i32>,
    pub delete_messages_seconds: Option<i32>,
}

impl BanChoice {
    /// The terms the form asks for, or `None` while its reason is one the request cannot carry
    /// (longer than it allows), which the form's own limit keeps from being typed.
    pub fn terms<R: TryFrom<String>>(&self, may_delete: bool) -> Option<BanTerms<R>> {
        let reason = self.reason.trim();
        let reason = if reason.is_empty() {
            None
        } else {
            Some(R::try_from(reason.to_owned()).ok()?)
        };
        Some(BanTerms {
            reason,
            duration_seconds: self.length.seconds(),
            delete_messages_seconds: if may_delete {
                self.window.seconds()
            } else {
                None
            },
        })
    }
}

/// The windows of join times a bulk ban offers outright, each reaching back from now on the
/// server's clock (`WINDOWS` in `BulkBanDialog.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BulkBanWindow {
    Minutes15,
    #[default]
    Hour,
    Hours6,
    Day,
    Week,
}

impl BulkBanWindow {
    pub const ALL: [BulkBanWindow; 5] = [
        BulkBanWindow::Minutes15,
        BulkBanWindow::Hour,
        BulkBanWindow::Hours6,
        BulkBanWindow::Day,
        BulkBanWindow::Week,
    ];

    pub fn ms(self) -> i64 {
        match self {
            BulkBanWindow::Minutes15 => 15 * 60_000,
            BulkBanWindow::Hour => 3_600_000,
            BulkBanWindow::Hours6 => 6 * 3_600_000,
            BulkBanWindow::Day => 86_400_000,
            BulkBanWindow::Week => 7 * 86_400_000,
        }
    }

    pub fn name(self) -> String {
        match self {
            BulkBanWindow::Minutes15 => tr::bulk_ban::windows::minutes15(),
            BulkBanWindow::Hour => tr::bulk_ban::windows::hour(),
            BulkBanWindow::Hours6 => tr::bulk_ban::windows::hours6(),
            BulkBanWindow::Day => tr::bulk_ban::windows::day(),
            BulkBanWindow::Week => tr::bulk_ban::windows::week(),
        }
    }
}

/// Where a bulk ban bans from: a community, for holders of Ban members, or the deployment, for
/// holders of Ban users (`communityId` null in `BulkBanDialog.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkBanFrom {
    Community(CommunityId),
    Deployment,
}

/// The window of join times a bulk ban reads: one offered outright, reaching back from now on
/// the server's clock, or two moments the reader typed on their own clock, the end left open
/// for until now (`custom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkBanSpan {
    Last(BulkBanWindow),
    Between { from_ms: i64, until_ms: Option<i64> },
}

impl BulkBanSpan {
    /// Whether the window ends at or before it starts, which the reader is asked to correct
    /// (`bulkBan.windowBackwards`) before anything is read.
    pub fn backwards(self) -> bool {
        match self {
            BulkBanSpan::Last(_) => false,
            BulkBanSpan::Between { from_ms, until_ms } => {
                until_ms.is_some_and(|until| until <= from_ms)
            }
        }
    }

    /// The window's first instant and its end, if it has one, with `server_now_ms` ending one
    /// offered outright; `None` for an instant outside the calendar's range, which picks no one
    /// rather than everyone since 1970.
    pub fn instants(self, server_now_ms: i64) -> Option<(DateTime<Utc>, Option<DateTime<Utc>>)> {
        let (from_ms, until_ms) = match self {
            BulkBanSpan::Last(window) => (server_now_ms - window.ms(), None),
            BulkBanSpan::Between { from_ms, until_ms } => (from_ms, until_ms),
        };
        let from = DateTime::from_timestamp_millis(from_ms)?;
        let until = match until_ms {
            None => None,
            Some(until) => Some(DateTime::from_timestamp_millis(until)?),
        };
        Some((from, until))
    }
}

/// Whom a bulk ban's window picks, read a page at a time, earliest first, until the last page
/// or as many as one bulk ban may name (`readPreview`), those it passes over among them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BulkBanPreview {
    pub rows: Vec<BulkBanCandidate>,
    /// How many accounts one bulk ban may name.
    pub max: usize,
    /// Whether more joined in the window than one bulk ban may name.
    pub truncated: bool,
}

impl BulkBanPreview {
    /// Takes in a page whose answer allows `max` accounts and gives `next_cursor`; whether the
    /// preview is whole, with no page to read after it.
    pub fn take_page(
        &mut self,
        rows: Vec<BulkBanCandidate>,
        max: usize,
        next_cursor: Option<&str>,
    ) -> bool {
        self.max = max;
        self.rows.extend(rows);
        if self.rows.len() > max {
            self.rows.truncate(max);
            self.truncated = true;
            return true;
        }
        if next_cursor.is_none() {
            return true;
        }
        if self.rows.len() == max {
            self.truncated = true;
            return true;
        }
        false
    }

    /// The accounts a ban of the preview may name.
    pub fn bannable(&self) -> impl Iterator<Item = UserId> + '_ {
        self.rows
            .iter()
            .filter(|row| row.skip.is_none())
            .map(|row| row.user)
    }
}

/// Why a bulk ban passes over someone, in the reader's words.
pub fn skip_text(skip: BulkBanSkip) -> String {
    match skip {
        BulkBanSkip::Caller => tr::bulk_ban::skips::caller(),
        BulkBanSkip::Owner => tr::bulk_ban::skips::owner(),
        BulkBanSkip::SystemAccount => tr::bulk_ban::skips::system_account(),
        BulkBanSkip::AlreadyBanned => tr::bulk_ban::skips::already_banned(),
        BulkBanSkip::Outranks => tr::bulk_ban::skips::outranks(),
        // A reason this build cannot name, which the TypeScript client also leaves unsaid.
        BulkBanSkip::Unrecognized => String::new(),
    }
}

/// Whether the caller may search every member of a community, as the server allows it: those
/// who act on members. Everyone else has the sample, which in a small community is everyone.
pub fn may_search_members(access: Option<&CommunityAccess>) -> bool {
    access.is_some_and(|access| {
        access.owner
            || access.moderator
            || access.has(Permissions::ASSIGN_ROLES)
            || access.has(Permissions::REMOVE_MEMBERS)
            || access.has(Permissions::MANAGE_CHANNELS)
            || access.has(Permissions::MANAGE_CATEGORIES)
    })
}

/// Whether the caller may remove a member, and whether ban them (`useMemberModeration`): with
/// Remove members or Ban members, over someone ranked below them who is neither the owner nor
/// themselves, and known to be a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemberModeration {
    pub may_remove: bool,
    pub may_ban: bool,
    /// Whether they may clear the member's nickname: Manage nicknames over someone below them.
    pub may_clear_nickname: bool,
}

pub fn member_moderation(
    mine: Option<&CommunityAccess>,
    me: bool,
    owner: bool,
    theirs: Option<&CommunityAccess>,
) -> MemberModeration {
    let (Some(mine), Some(theirs)) = (mine, theirs) else {
        return MemberModeration::default();
    };
    let open = !me && !owner && mine.outranks(theirs.role_rank());
    MemberModeration {
        may_remove: open && mine.has(Permissions::REMOVE_MEMBERS),
        may_ban: open && mine.has(Permissions::BAN_MEMBERS),
        may_clear_nickname: open && mine.has(Permissions::MANAGE_NICKNAMES),
    }
}

/// The roles the caller may take from a member, and those they may give
/// (`useAssignableRoles`): with Assign roles, on themselves or anyone but the owner ranked below
/// them, roles ranked below the caller's highest, never everyone's or a bot's own; giving one
/// also takes holding every permission it allows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssignableRoles {
    pub take: Vec<RoleId>,
    pub give: Vec<RoleId>,
}

pub fn assignable_roles(
    mine: Option<&CommunityAccess>,
    me: bool,
    community: &Community,
    member: aspen_wire::UserId,
    theirs: Option<&CommunityAccess>,
    roles: &[&Role],
) -> AssignableRoles {
    let Some(mine) = mine.filter(|access| access.has(Permissions::ASSIGN_ROLES)) else {
        return AssignableRoles::default();
    };
    let outranked = theirs.is_some_and(|theirs| mine.outranks(theirs.role_rank()));
    if !me && (community.owner == Some(member) || !outranked) {
        return AssignableRoles::default();
    }
    let take: Vec<&Role> = roles
        .iter()
        .copied()
        .filter(|role| !role.everyone && role.bot.is_none() && mine.outranks(role.position))
        .collect();
    let give = take
        .iter()
        .filter(|role| role.permissions.iter().all(|p| mine.has(p.bits())))
        .map(|role| role.id)
        .collect();
    AssignableRoles {
        take: take.iter().map(|role| role.id).collect(),
        give,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::permissions::RoleGrant;

    fn candidate(n: u128, skip: Option<BulkBanSkip>) -> BulkBanCandidate {
        BulkBanCandidate {
            user: UserId(uuid::Uuid::from_u128(n)),
            joined_at: chrono::DateTime::UNIX_EPOCH,
            skip,
        }
    }

    #[test]
    fn a_window_reaches_back_from_the_servers_now_or_between_the_times_typed() {
        let now = 1_800_000_000_000;
        let at = |ms| DateTime::from_timestamp_millis(ms).unwrap();
        assert_eq!(
            BulkBanSpan::Last(BulkBanWindow::Hour).instants(now),
            Some((at(now - 3_600_000), None))
        );
        let between = BulkBanSpan::Between {
            from_ms: now - 10,
            until_ms: Some(now),
        };
        assert_eq!(between.instants(now), Some((at(now - 10), Some(at(now)))));
        assert!(!between.backwards());
        let open = BulkBanSpan::Between {
            from_ms: now,
            until_ms: None,
        };
        assert_eq!(open.instants(0), Some((at(now), None)));
        assert!(!open.backwards());
        // An end at the start, or before it, is no window.
        for until in [now, now - 1] {
            let backwards = BulkBanSpan::Between {
                from_ms: now,
                until_ms: Some(until),
            };
            assert!(backwards.backwards());
        }
        assert!(!BulkBanSpan::Last(BulkBanWindow::Week).backwards());
        // Beyond the calendar's range picks no one.
        assert_eq!(
            BulkBanSpan::Between {
                from_ms: i64::MAX,
                until_ms: None
            }
            .instants(now),
            None
        );
    }

    #[test]
    fn a_preview_stops_at_the_last_page_or_the_most_one_ban_names() {
        let mut whole = BulkBanPreview::default();
        assert!(!whole.take_page(vec![candidate(1, None)], 3, Some("next")));
        assert!(whole.take_page(vec![candidate(2, Some(BulkBanSkip::Owner))], 3, None));
        assert!(!whole.truncated);
        assert_eq!(whole.bannable().count(), 1);

        let mut full = BulkBanPreview::default();
        assert!(full.take_page(
            vec![candidate(1, None), candidate(2, None)],
            2,
            Some("next")
        ));
        assert!(full.truncated);

        let mut over = BulkBanPreview::default();
        let page = (1..=4).map(|n| candidate(n, None)).collect();
        assert!(over.take_page(page, 3, Some("next")));
        assert!(over.truncated);
        assert_eq!(over.rows.len(), 3);

        let mut exact_last = BulkBanPreview::default();
        assert!(exact_last.take_page(vec![candidate(1, None), candidate(2, None)], 2, None));
        assert!(!exact_last.truncated);

        let mut empty = BulkBanPreview::default();
        assert!(empty.take_page(Vec::new(), 2, None));
        assert!(empty.rows.is_empty());
    }

    fn role(n: u128) -> RoleId {
        RoleId(uuid::Uuid::from_u128(n))
    }

    const EVERYONE: u128 = 1;

    fn denied(deny: Permissions) -> Override {
        Override {
            role: role(EVERYONE),
            allow: Permissions::empty(),
            deny,
        }
    }

    fn allowed(n: u128, allow: Permissions) -> Override {
        Override {
            role: role(n),
            allow,
            deny: Permissions::empty(),
        }
    }

    fn access(permissions: Permissions, position: i32) -> CommunityAccess {
        let roles = vec![RoleGrant {
            id: role(9),
            position,
            permissions,
            everyone: false,
        }];
        CommunityAccess::new(false, roles, false)
    }

    #[test]
    fn each_preset_reads_back_from_its_own_overrides_in_any_order() {
        for preset in [Preset::Private, Preset::ReadOnly] {
            let mut overrides = preset_overrides(preset, &[role(2), role(3)], role(EVERYONE));
            assert_eq!(
                current_preset(&overrides, Some(role(EVERYONE))),
                (preset, vec![role(2), role(3)])
            );
            overrides.reverse();
            assert_eq!(
                current_preset(&overrides, Some(role(EVERYONE))),
                (preset, vec![role(3), role(2)])
            );
        }
        let none = preset_overrides(Preset::Private, &[], role(EVERYONE));
        assert_eq!(
            current_preset(&none, Some(role(EVERYONE))),
            (Preset::Private, vec![])
        );
    }

    #[test]
    fn no_overrides_or_only_empty_ones_is_open_to_everyone() {
        assert_eq!(
            current_preset(&[], Some(role(EVERYONE))),
            (Preset::Everyone, vec![])
        );
        let empty = [
            denied(Permissions::empty()),
            allowed(2, Permissions::empty()),
        ];
        assert_eq!(
            current_preset(&empty, Some(role(EVERYONE))),
            (Preset::Everyone, vec![])
        );
    }

    #[test]
    fn an_empty_override_is_left_out_of_a_preset() {
        let overrides = [
            denied(Permissions::VIEW_CHANNEL),
            allowed(2, Permissions::VIEW_CHANNEL),
            allowed(3, Permissions::empty()),
        ];
        assert_eq!(
            current_preset(&overrides, Some(role(EVERYONE))),
            (Preset::Private, vec![role(2)])
        );
    }

    #[test]
    fn overrides_holding_more_than_a_preset_are_custom() {
        let custom = (Preset::Custom, vec![]);
        let more = [
            denied(Permissions::VIEW_CHANNEL),
            allowed(2, Permissions::VIEW_CHANNEL | Permissions::MANAGE_MESSAGES),
        ];
        assert_eq!(current_preset(&more, Some(role(EVERYONE))), custom);
        let a_denial = [
            denied(Permissions::VIEW_CHANNEL),
            Override {
                role: role(2),
                allow: Permissions::VIEW_CHANNEL,
                deny: Permissions::ATTACH_FILES,
            },
        ];
        assert_eq!(current_preset(&a_denial, Some(role(EVERYONE))), custom);
        // Everyone's untouched while another role is denied something.
        let no_base = [Override {
            role: role(2),
            allow: Permissions::empty(),
            deny: Permissions::SEND_MESSAGES,
        }];
        assert_eq!(current_preset(&no_base, Some(role(EVERYONE))), custom);
        // Everyone's denied part of what read-only withholds.
        assert_eq!(
            current_preset(&[denied(Permissions::SEND_MESSAGES)], Some(role(EVERYONE))),
            custom
        );
    }

    #[test]
    fn a_selection_is_the_current_setting_whatever_order_its_roles_were_chosen_in() {
        let current = (Preset::Private, vec![role(2), role(3)]);
        let chosen: IndexSet<RoleId> = [role(3), role(2)].into_iter().collect();
        assert!(selects(Preset::Private, &chosen, &current));
        assert!(!selects(Preset::ReadOnly, &chosen, &current));
        let fewer: IndexSet<RoleId> = [role(3)].into_iter().collect();
        assert!(!selects(Preset::Private, &fewer, &current));
    }

    #[test]
    fn a_preset_lets_its_roles_in_before_shutting_everyone_else_out() {
        let plan = preset_plan(&[], Preset::Private, &[role(2)], role(EVERYONE));
        assert_eq!(
            plan.set,
            vec![
                allowed(2, Permissions::VIEW_CHANNEL),
                denied(Permissions::VIEW_CHANNEL)
            ]
        );
        assert!(plan.clear.is_empty());
    }

    #[test]
    fn applying_a_preset_clears_what_it_does_not_hold_and_resends_nothing_held() {
        let held = [
            denied(Permissions::VIEW_CHANNEL),
            allowed(2, Permissions::VIEW_CHANNEL),
            allowed(3, Permissions::VIEW_CHANNEL),
        ];
        let plan = preset_plan(&held, Preset::Private, &[role(2)], role(EVERYONE));
        assert!(plan.set.is_empty());
        assert_eq!(plan.clear, vec![role(3)]);
        let open = preset_plan(&held, Preset::Everyone, &[], role(EVERYONE));
        assert!(open.set.is_empty());
        assert_eq!(open.clear, vec![role(EVERYONE), role(2), role(3)]);
    }

    #[test]
    fn the_tabs_follow_what_the_caller_may_do() {
        let tabs = |permissions| community_tabs_for(Some(&access(permissions, 1)));
        assert_eq!(
            tabs(Permissions::empty()),
            vec![
                CommunityTab::Overview,
                CommunityTab::Members,
                CommunityTab::Emoji
            ]
        );
        assert!(tabs(Permissions::MANAGE_CATEGORIES).contains(&CommunityTab::Layout));
        assert!(tabs(Permissions::ASSIGN_ROLES).contains(&CommunityTab::Roles));
        assert!(tabs(Permissions::MANAGE_PLUGINS).contains(&CommunityTab::Plugins));
        assert_eq!(community_tabs_for(None).len(), 3);
    }

    #[test]
    fn a_ban_asks_only_for_what_was_chosen_and_may_be_done() {
        let choice = BanChoice {
            reason: "  spam  ".into(),
            length: BanLength::Week,
            window: DeleteWindow::Hour,
        };
        assert_eq!(
            choice.terms::<String>(true),
            Some(BanTerms {
                reason: Some("spam".into()),
                duration_seconds: Some(604_800),
                delete_messages_seconds: Some(3_600),
            })
        );
        assert_eq!(
            choice
                .terms::<String>(false)
                .unwrap()
                .delete_messages_seconds,
            None
        );
        let plain = BanChoice {
            reason: "   ".into(),
            ..BanChoice::default()
        };
        assert_eq!(
            plain.terms::<String>(true),
            Some(BanTerms {
                reason: None,
                duration_seconds: None,
                delete_messages_seconds: None,
            })
        );
    }

    #[test]
    fn members_are_acted_on_only_from_above() {
        let banner = access(Permissions::BAN_MEMBERS | Permissions::REMOVE_MEMBERS, 5);
        let below = access(Permissions::empty(), 2);
        let level = access(Permissions::empty(), 5);
        let over = member_moderation(Some(&banner), false, false, Some(&below));
        assert!(over.may_ban && over.may_remove && !over.may_clear_nickname);
        assert_eq!(
            member_moderation(Some(&banner), false, false, Some(&level)),
            MemberModeration::default()
        );
        assert_eq!(
            member_moderation(Some(&banner), true, false, Some(&below)),
            MemberModeration::default()
        );
        assert_eq!(
            member_moderation(Some(&banner), false, true, Some(&below)),
            MemberModeration::default()
        );
        assert_eq!(
            member_moderation(Some(&banner), false, false, None),
            MemberModeration::default()
        );
    }

    #[test]
    fn searching_every_member_is_for_those_who_act_on_members() {
        assert!(!may_search_members(None));
        assert!(!may_search_members(Some(&access(
            Permissions::SEND_MESSAGES,
            1
        ))));
        for permission in [
            Permissions::ASSIGN_ROLES,
            Permissions::REMOVE_MEMBERS,
            Permissions::MANAGE_CHANNELS,
            Permissions::MANAGE_CATEGORIES,
        ] {
            assert!(may_search_members(Some(&access(permission, 1))));
        }
    }

    #[test]
    fn every_permission_is_in_exactly_one_group() {
        let mut seen: Vec<Permission> = PermissionGroup::ALL
            .iter()
            .flat_map(|group| group.permissions().iter().copied())
            .collect();
        let count = seen.len();
        seen.sort_by_key(|p| p.bits().bits());
        seen.dedup();
        assert_eq!(seen.len(), count);
        assert_eq!(count, Permission::ALL.len());
        for group in PermissionGroup::CHANNEL {
            for permission in group.permissions() {
                assert!(Permissions::CHANNEL.contains(permission.bits()));
            }
        }
    }

    /// The cases of `spec/permission_vectors.json`, which the server's resolver and the
    /// TypeScript client's run too: what the store resolves, and what `explain` decides of each
    /// permission, are what each case says.
    #[test]
    fn the_shared_permission_vectors_resolve_and_explain_as_written() {
        #[derive(serde::Deserialize)]
        struct Vectors {
            cases: Vec<Case>,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Case {
            name: String,
            roles: Vec<VectorRole>,
            owner: bool,
            moderator: bool,
            holds: Option<Vec<RoleId>>,
            category_overrides: Vec<VectorOverride>,
            channel_overrides: Vec<VectorOverride>,
            community: Vec<Permission>,
            channel: Vec<Permission>,
            rank: i32,
        }
        #[derive(serde::Deserialize)]
        struct VectorRole {
            id: RoleId,
            position: i32,
            permissions: Vec<Permission>,
            everyone: bool,
        }
        #[derive(serde::Deserialize)]
        struct VectorOverride {
            role: RoleId,
            allow: Vec<Permission>,
            deny: Vec<Permission>,
        }
        use aspen_wire::permissions::{from_names, to_names};
        let overrides = |list: &[VectorOverride]| -> Vec<Override> {
            list.iter()
                .map(|o| Override {
                    role: o.role,
                    allow: from_names(&o.allow),
                    deny: from_names(&o.deny),
                })
                .collect()
        };
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../spec/permission_vectors.json")).unwrap();
        assert!(!vectors.cases.is_empty());
        for case in vectors.cases {
            let roles = match &case.holds {
                None => Vec::new(),
                Some(holds) => case
                    .roles
                    .iter()
                    .filter(|r| r.everyone || holds.contains(&r.id))
                    .map(|r| RoleGrant {
                        id: r.id,
                        position: r.position,
                        permissions: from_names(&r.permissions),
                        everyone: r.everyone,
                    })
                    .collect(),
            };
            let access = CommunityAccess::new(case.owner, roles, case.moderator);
            let (category, channel) = (
                overrides(&case.category_overrides),
                overrides(&case.channel_overrides),
            );
            assert_eq!(to_names(access.held), case.community, "{}", case.name);
            assert_eq!(
                to_names(access.in_channel(&category, &channel)),
                case.channel,
                "{}",
                case.name
            );
            assert_eq!(access.rank(), case.rank, "{}", case.name);
            let explained: Vec<Permission> = Permission::ALL
                .iter()
                .copied()
                .filter(|p| explain(&access, *p, &category, &channel).0)
                .collect();
            assert_eq!(explained, case.channel, "{}", case.name);
        }
    }
}
