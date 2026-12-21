//! Communities, the caller's memberships and their order, custom emoji, roles and overrides, and
//! what the caller may do: across a community, in each channel, and letting go of what they may
//! no longer see.

use super::RecordStore;
use super::access::{CommunityAccess, dm_access, member_access};
use super::topic::{Topic, Touched};
use aspen_wire::message_enum::{CategoryOverride, ChannelOverride, Community, CustomEmoji, Role};
use aspen_wire::permissions::{Override, Permissions};
use aspen_wire::{CategoryId, ChannelId, CommunityId, CustomEmojiId, RoleId, UserId};
use indexmap::IndexSet;

impl RecordStore {
    pub fn community(&self, id: CommunityId) -> Option<&Community> {
        self.communities.get(&id)
    }

    /// Whether the caller belongs to the community, as their own memberships say, whether or not
    /// its record is held.
    pub fn is_member(&self, community: CommunityId) -> bool {
        self.my_communities.contains(&community)
    }

    /// Whether the stream took the community away from the caller (deleted, or their membership
    /// ended) within what the store remembers of its touches ([`super::TOUCH_MEMORY_MS`]), and
    /// they have not joined it again since: a read of it now finds nothing to install.
    pub fn community_taken_away(&self, community: CommunityId) -> bool {
        !self.is_member(community) && self.taken_away(Touched::Community(community))
    }

    /// Topic `Communities`: the caller's communities in the order they arranged them, by their
    /// membership's sort index, then by name, then by id.
    pub fn communities(&self) -> Vec<&Community> {
        let mut list: Vec<&Community> = self
            .my_communities
            .iter()
            .filter_map(|id| self.communities.get(id))
            .collect();
        list.sort_by(|a, b| {
            self.community_order(a.id)
                .cmp(&self.community_order(b.id))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    /// Where a community sits in the caller's list, as last told by the server or set locally.
    pub fn community_order(&self, community: CommunityId) -> i32 {
        self.my_order.get(&community).copied().unwrap_or(0)
    }

    /// Records the caller's own arrangement of a community, as a drag and drop has just decided
    /// it; the membership update event that follows then changes nothing.
    pub fn set_community_order(&mut self, community: CommunityId, sort_index: i32) {
        self.batch(|store| store.set_my_order(community, sort_index));
    }

    pub(super) fn set_my_order(&mut self, community: CommunityId, sort_index: i32) {
        if self.my_order.get(&community) != Some(&sort_index) {
            self.my_order.insert(community, sort_index);
            self.touch(Topic::Communities);
        }
    }

    pub(super) fn put_community(&mut self, community: Community) {
        let id = community.id;
        let previous = self
            .communities
            .insert(id, community)
            .map(|previous| (previous.owner, previous.small));
        let held = &self.communities[&id];
        let (owner, small) = (held.owner, held.small);
        self.touch(Topic::Community(id));
        if self.my_communities.contains(&id) {
            self.touch(Topic::Communities);
        }
        if previous.and_then(|(owner, _)| owner) != owner {
            self.access_changed(id);
        }
        // Whether it is small decides the level its channels take without a setting.
        if previous.map(|(_, small)| small) != Some(small) {
            self.touch(Topic::Notifications);
        }
    }

    /// Lets go of a community taken down from the dashboard whose events the caller does not
    /// read, not being a member, as its deletion event would.
    pub fn forget_taken_down(&mut self, id: CommunityId) {
        self.batch(|store| store.remove_community(id));
    }

    pub(super) fn remove_community(&mut self, id: CommunityId) {
        self.touch_removed(Touched::Community(id));
        let channels: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| channel.community == Some(id))
            .map(|channel| channel.id)
            .collect();
        for channel in channels {
            self.remove_channel(channel);
        }
        let categories: Vec<CategoryId> = self
            .categories
            .values()
            .filter(|category| category.community == id)
            .map(|category| category.id)
            .collect();
        for category in categories {
            self.remove_category(category);
        }
        self.replace_members(id, &[]);
        self.members.remove(&id);
        self.roles.retain(|_, role| role.community != id);
        self.member_roles
            .retain(|(community, _), _| *community != id);
        self.nicknames.retain(|(community, _), _| *community != id);
        self.touch(Topic::Roles(id));
        self.touch(Topic::Nicknames(id));
        self.touch(Topic::Access(id));
        self.custom_emoji.retain(|_, emoji| emoji.community != id);
        self.touch(Topic::Emoji(id));
        self.forget_community_moderation(id);
        self.forget_community_plugins(id);
        if self.my_communities.shift_remove(&id) {
            self.touch(Topic::Communities);
        }
        if self.communities.shift_remove(&id).is_some() {
            self.touch(Topic::Community(id));
        }
    }

    // Custom emoji

    /// Topic `Emoji(community)`: the community's own emoji, by name (compared by code point),
    /// then by id.
    pub fn custom_emoji(&self, community: CommunityId) -> Vec<&CustomEmoji> {
        let mut list: Vec<&CustomEmoji> = self
            .custom_emoji
            .values()
            .filter(|emoji| emoji.community == community)
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        list
    }

    pub fn custom_emoji_by_id(&self, id: CustomEmojiId) -> Option<&CustomEmoji> {
        self.custom_emoji.get(&id)
    }

    pub(super) fn put_custom_emoji(&mut self, emoji: CustomEmoji) {
        let community = emoji.community;
        self.custom_emoji.insert(emoji.id, emoji);
        self.touch(Topic::Emoji(community));
    }

    /// Removes an emoji, and the reactions made with it, which the server's cascade took and
    /// announced no further; a message's text still naming it renders as unknown.
    pub(super) fn remove_custom_emoji(&mut self, id: CustomEmojiId) {
        let Some(emoji) = self.custom_emoji.shift_remove(&id) else {
            return;
        };
        self.touch(Topic::Emoji(emoji.community));
        let key = format!("<:{}>", id.0);
        let mut touched = Vec::new();
        for (message, reactions) in &mut self.reactions {
            if reactions.shift_remove(&key).is_some() {
                touched.push(*message);
            }
        }
        for message in touched {
            self.touch(Topic::Reactions(message));
        }
    }

    /// A read's whole list of its communities' emoji replaces what was held for them. `covered`
    /// names the communities the read was of, which the emoji themselves cannot: one whose last
    /// emoji was deleted has none in the list.
    pub(super) fn replace_custom_emoji(
        &mut self,
        emoji: Vec<CustomEmoji>,
        covered: impl IntoIterator<Item = CommunityId>,
    ) {
        let mut communities: IndexSet<CommunityId> = covered.into_iter().collect();
        communities.extend(emoji.iter().map(|emoji| emoji.community));
        self.custom_emoji
            .retain(|_, held| !communities.contains(&held.community));
        for emoji in emoji {
            self.custom_emoji.insert(emoji.id, emoji);
        }
        for community in communities {
            self.touch(Topic::Emoji(community));
        }
    }

    // Roles and overrides

    /// Topic `Roles(community)`: the community's roles, lowest first.
    pub fn roles(&self, community: CommunityId) -> Vec<&Role> {
        let mut list: Vec<&Role> = self
            .roles
            .values()
            .filter(|role| role.community == community)
            .collect();
        list.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
        list
    }

    pub fn role(&self, id: RoleId) -> Option<&Role> {
        self.roles.get(&id)
    }

    /// Topic `ChannelOverrides(channel)`.
    pub fn channel_overrides(&self, channel: ChannelId) -> Vec<&ChannelOverride> {
        self.channel_overrides
            .values()
            .filter(|o| o.channel == channel)
            .collect()
    }

    /// Topic `CategoryOverrides(category)`.
    pub fn category_overrides(&self, category: CategoryId) -> Vec<&CategoryOverride> {
        self.category_overrides
            .values()
            .filter(|o| o.category == category)
            .collect()
    }

    pub(super) fn put_role(&mut self, role: Role) {
        let community = role.community;
        self.roles.insert(role.id, role);
        self.access_changed(community);
    }

    pub(super) fn remove_role(&mut self, id: RoleId) {
        let Some(role) = self.roles.shift_remove(&id) else {
            return;
        };
        let mut touched = Vec::new();
        self.channel_overrides.retain(|(channel, role), _| {
            let keep = *role != id;
            if !keep {
                touched.push(Topic::ChannelOverrides(*channel));
            }
            keep
        });
        self.category_overrides.retain(|(category, role), _| {
            let keep = *role != id;
            if !keep {
                touched.push(Topic::CategoryOverrides(*category));
            }
            keep
        });
        for topic in touched {
            self.touch(topic);
        }
        for held in self.member_roles.values_mut() {
            held.retain(|role| *role != id);
        }
        self.access_changed(role.community);
    }

    pub(super) fn put_channel_override(&mut self, o: ChannelOverride) {
        let channel = o.channel;
        self.channel_overrides.insert((o.channel, o.role), o);
        self.channel_override_changed(channel);
    }

    pub(super) fn remove_channel_override(&mut self, channel: ChannelId, role: RoleId) {
        if self
            .channel_overrides
            .shift_remove(&(channel, role))
            .is_some()
        {
            self.channel_override_changed(channel);
        }
    }

    pub(super) fn put_category_override(&mut self, o: CategoryOverride) {
        let category = o.category;
        self.category_overrides.insert((o.category, o.role), o);
        self.category_override_changed(category);
    }

    pub(super) fn remove_category_override(&mut self, category: CategoryId, role: RoleId) {
        if self
            .category_overrides
            .shift_remove(&(category, role))
            .is_some()
        {
            self.category_override_changed(category);
        }
    }

    fn channel_override_changed(&mut self, channel: ChannelId) {
        self.touch(Topic::ChannelOverrides(channel));
        if let Some(community) = self.channels.get(&channel).and_then(|c| c.community) {
            self.access_changed(community);
        }
    }

    fn category_override_changed(&mut self, category: CategoryId) {
        self.touch(Topic::CategoryOverrides(category));
        if let Some(community) = self.categories.get(&category).map(|c| c.community) {
            self.access_changed(community);
        }
    }

    /// Installs a complete listing of some communities' roles and overrides, dropping what those
    /// communities held that the listing lacks.
    pub(super) fn replace_roles(
        &mut self,
        roles: Vec<Role>,
        channel_overrides: Vec<ChannelOverride>,
        category_overrides: Vec<CategoryOverride>,
    ) {
        let communities: IndexSet<CommunityId> = roles.iter().map(|role| role.community).collect();
        self.roles
            .retain(|_, role| !communities.contains(&role.community));
        let mut touched = Vec::new();
        let channels = &self.channels;
        self.channel_overrides.retain(|(channel, _), _| {
            let listed = channels
                .get(channel)
                .and_then(|c| c.community)
                .is_some_and(|community| communities.contains(&community));
            if listed {
                touched.push(Topic::ChannelOverrides(*channel));
            }
            !listed
        });
        let categories = &self.categories;
        self.category_overrides.retain(|(category, _), _| {
            let listed = categories
                .get(category)
                .is_some_and(|c| communities.contains(&c.community));
            if listed {
                touched.push(Topic::CategoryOverrides(*category));
            }
            !listed
        });
        for role in roles {
            self.roles.insert(role.id, role);
        }
        for o in channel_overrides {
            touched.push(Topic::ChannelOverrides(o.channel));
            self.channel_overrides.insert((o.channel, o.role), o);
        }
        for o in category_overrides {
            touched.push(Topic::CategoryOverrides(o.category));
            self.category_overrides.insert((o.category, o.role), o);
        }
        for topic in touched {
            self.touch(topic);
        }
        for community in communities {
            self.access_changed(community);
        }
    }

    // What the caller may do

    /// Topic `Access(community)`: what the caller may do across a community, or `None` when they
    /// are not known to be a member.
    pub fn access(&self, community: CommunityId) -> Option<CommunityAccess> {
        self.access_of(community, self.my_user_id?)
    }

    /// What `user` may do across a community, or `None` when they are not known to be a member.
    /// Only the caller's moderation of the deployment is known; anyone else is resolved as a
    /// member.
    pub fn access_of(&self, community: CommunityId, user: UserId) -> Option<CommunityAccess> {
        let held = self.communities.get(&community)?;
        let holds = self.member_roles.get(&(community, user)).map(Vec::as_slice);
        let owner = held.owner == Some(user);
        let moderator = Some(user) == self.my_user_id && self.moderator();
        member_access(holds, owner, moderator, || self.roles(community))
    }

    /// What someone may do in a channel, given what they may do across its community: its
    /// category's overrides and then its own, or its parent's for a thread. A category the store
    /// does not hold is one whose own overrides hide it from the caller (the server sends no
    /// other), so it counts as denying View channel, which the channel's own overrides may grant
    /// again; what else it denies or allows is not known here, and the server decides.
    pub fn permissions_in(&self, channel: ChannelId, access: &CommunityAccess) -> Permissions {
        let Some(governing) = self.governing(channel) else {
            return Permissions::empty();
        };
        let category_layer: Vec<Override> = match governing.parent_category {
            None => Vec::new(),
            Some(category) if self.categories.contains_key(&category) => self
                .category_overrides(category)
                .into_iter()
                .map(Override::from)
                .collect(),
            Some(_) => governing
                .community
                .and_then(|community| {
                    self.roles
                        .values()
                        .find(|role| role.community == community && role.everyone)
                })
                .map(|everyone| Override {
                    role: everyone.id,
                    allow: Permissions::empty(),
                    deny: Permissions::VIEW_CHANNEL,
                })
                .into_iter()
                .collect(),
        };
        let channel_layer: Vec<Override> = self
            .channel_overrides(governing.id)
            .into_iter()
            .map(Override::from)
            .collect();
        access.in_channel(&category_layer, &channel_layer)
    }

    /// Topic `ChannelAccess(channel)`: what the caller may do in a channel. In a DM (or a thread
    /// in one) that is what `dm_access` gives a recipient, or a deployment moderator who is not
    /// one; in a channel of a community they are not known to be in, nothing. Worked out anew on
    /// each call, the community's roles sorted and its overrides scanned, so a list of many
    /// channels takes `access` once and `permissions_in` for each.
    pub fn channel_access(&self, channel: ChannelId) -> Permissions {
        let Some(held) = self.channels.get(&channel) else {
            return Permissions::empty();
        };
        let Some(community) = held.community else {
            // A moderator reading a DM they are not in may only look, and take things away.
            let recipient = self.my_user_id.is_some_and(|me| {
                self.governing(channel)
                    .is_some_and(|dm| dm.recipients.contains(&me))
            });
            // A block, or notices from the system account, leave a DM to be read and nothing more.
            let read_only = recipient
                && (self.blocked_dm_peer(channel).is_some()
                    || self.system_dm_peer(channel).is_some());
            return dm_access(recipient, read_only, self.moderator());
        };
        match self.access(community) {
            Some(access) => self.permissions_in(channel, &access),
            None => Permissions::empty(),
        }
    }

    /// Something that decides what the caller may do in a community changed: every answer that
    /// depends on it is told, and the channels they may no longer view are let go of, as the
    /// server stops sending anything about them; while a read is being installed, only once it
    /// all is (`settling_access`).
    pub(super) fn access_changed(&mut self, community: CommunityId) {
        self.touch(Topic::Roles(community));
        self.touch(Topic::Access(community));
        let channels: Vec<ChannelId> = self.channels_of(community);
        for channel in channels {
            self.touch(Topic::ChannelAccess(channel));
        }
        match &mut self.access_unsettled {
            Some(unsettled) => {
                unsettled.insert(community);
            }
            None => self.let_go_of_unseen(community),
        }
    }

    /// Runs `install`, a read being installed, letting go of nothing the caller may not see until
    /// all of it is in. A read brings roles, overrides, and the caller's own roles one after
    /// another, and what they may view judged by one read's roles and an earlier read's
    /// memberships is neither's answer: a channel only a role given since may view would be
    /// removed before the membership naming that role is installed.
    pub(super) fn settling_access(&mut self, install: impl FnOnce(&mut Self)) {
        if self.access_unsettled.is_some() {
            install(self);
            return;
        }
        self.access_unsettled = Some(IndexSet::new());
        install(self);
        let unsettled = self.access_unsettled.take().unwrap_or_default();
        for community in unsettled {
            self.let_go_of_unseen(community);
        }
    }

    /// Lets go of what the caller may no longer see in a community, once that can be decided.
    fn let_go_of_unseen(&mut self, community: CommunityId) {
        if !self.decided(community) {
            return;
        }
        let Some(access) = self.access(community) else {
            return;
        };
        let unseen: Vec<ChannelId> = self
            .channels_of(community)
            .into_iter()
            .filter(|channel| {
                !self
                    .permissions_in(*channel, &access)
                    .contains(Permissions::VIEW_CHANNEL)
            })
            .collect();
        for channel in unseen {
            self.remove_channel(channel);
        }
        // A category is the caller's to know while its own overrides leave them View channel
        // there; the server sends nothing more of one they lose, so it is let go here. Its
        // channels they may still view stay, under a category they do not know.
        let hidden: Vec<CategoryId> = self
            .categories
            .values()
            .filter(|category| category.community == community)
            .filter(|category| {
                let overrides: Vec<Override> = self
                    .category_overrides(category.id)
                    .into_iter()
                    .map(Override::from)
                    .collect();
                !access
                    .in_channel(&overrides, &[])
                    .contains(Permissions::VIEW_CHANNEL)
            })
            .map(|category| category.id)
            .collect();
        for category in hidden {
            self.forget_category(category);
        }
        // Without Manage invites, only the caller's own invites are theirs to see.
        if !access.has(Permissions::MANAGE_INVITES) {
            let others: Vec<String> = self
                .invites
                .values()
                .filter(|invite| {
                    invite.community == community && Some(invite.created_by) != self.my_user_id
                })
                .map(|invite| invite.code.clone())
                .collect();
            for code in others {
                self.drop_invite(&code);
            }
        }
        // Without Ban members no ban events arrive, so a list or a person's ban held now would
        // go stale; they are read afresh if the permission comes back.
        if !access.has(Permissions::BAN_MEMBERS) {
            self.forget_bans(community);
        }
        // Likewise server mutes without Manage calls.
        if !access.has(Permissions::MANAGE_CALLS) {
            self.forget_voice_mutes(community);
        }
    }

    /// Whether what the caller may do in a community can be decided: both its roles and the
    /// caller's own are known (or the caller moderates the deployment).
    pub(super) fn decided(&self, community: CommunityId) -> bool {
        let mine_known = self.moderator()
            || self
                .my_user_id
                .is_some_and(|me| self.member_roles.contains_key(&(community, me)));
        mine_known
            && self
                .roles
                .values()
                .any(|role| role.community == community && role.everyone)
    }

    /// The channels and threads of a community held, in the order they were put.
    pub(super) fn channels_of(&self, community: CommunityId) -> Vec<ChannelId> {
        self.channels
            .values()
            .filter(|channel| channel.community == Some(community))
            .map(|channel| channel.id)
            .collect()
    }
}
