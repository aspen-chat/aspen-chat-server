//! People: users, the members sampled in each community, what is kept of each member per
//! community (their roles and nickname), blocks, and letting people go past `USERS_KEPT_MAX`.

use super::topic::{Missing, Topic, Touched};
use super::{
    MEMBERS_SAMPLED_MAX, MEMBERSHIPS_KEPT_MAX, RecordStore, USERS_KEPT_AFTER_TRIM, USERS_KEPT_MAX,
};
use crate::identity::{identity_of, username};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::{Message, User, UserCommunity};
use aspen_wire::{ChannelId, CommunityId, RoleId, UserId};
use std::collections::HashSet;

impl RecordStore {
    /// The calling user's id, once a bootstrap has said.
    pub fn my_user_id(&self) -> Option<UserId> {
        self.my_user_id
    }

    /// Topic `Me`.
    pub fn me(&self) -> Option<&User> {
        self.users.get(&self.my_user_id?)
    }

    /// Topic `User(id)`.
    pub fn user(&self, id: UserId) -> Option<&User> {
        self.users.get(&id)
    }

    /// A held user of this deployment by username, as a person types one: the one of that name
    /// as written, else the one name that matches it ignoring case, when exactly one does. Those
    /// of other deployments share names with it, so they are left out.
    pub fn user_named(&self, name: &str) -> Option<&User> {
        let local = || {
            self.users
                .values()
                .filter(|user| user.home_domain.is_none())
        };
        if let Some(user) = local().find(|user| username(user) == name) {
            return Some(user);
        }
        let wanted = name.to_lowercase();
        let mut folded = local().filter(|user| username(user).to_lowercase() == wanted);
        let found = folded.next()?;
        folded.next().is_none().then_some(found)
    }

    /// Topic `Bots`: the bots the caller owns, as far as the store holds them, the oldest first.
    pub fn owned_bots(&self) -> Vec<&User> {
        let mut bots: Vec<&User> = self
            .users
            .values()
            .filter(|user| self.owned_bot(user))
            .collect();
        bots.sort_by_key(|user| user.id);
        bots
    }

    fn owned_bot(&self, user: &User) -> bool {
        user.bot && user.bot_owner.is_some() && user.bot_owner == self.my_user_id
    }

    /// Forgets a user the caller deleted, such as their own bot, which no event may tell them of.
    pub fn forget_user(&mut self, id: UserId) {
        self.batch(|store| store.remove_user(id));
    }

    pub(super) fn put_user(&mut self, user: User) {
        let (was_bot, was_system) = self
            .users
            .get(&user.id)
            .map_or((false, false), |previous| (previous.bot, previous.system));
        let (id, bot, system) = (user.id, user.bot, user.system);
        // Put again, the newest of those `trim_people` lets go last.
        self.users.put_last(id, user);
        self.people_over |= self.users.len() > USERS_KEPT_MAX;
        self.missing.shift_remove(&Missing::User(id));
        self.touch(Topic::User(id));
        // A record can say who someone is elsewhere, which may be someone blocked there.
        if self.blocked_elsewhere(id) {
            self.touch(Topic::Silenced);
        }
        if bot || was_bot {
            self.touch(Topic::Bots);
        }
        // What the caller may do in a DM follows whether its other person is the system account.
        if system && !was_system {
            let dms: Vec<ChannelId> = self
                .channels
                .values()
                .filter(|c| c.ty == ChannelType::Dm && c.recipients.contains(&id))
                .map(|c| c.id)
                .collect();
            for dm in dms {
                self.touch(Topic::ChannelAccess(dm));
            }
        }
        if Some(id) == self.my_user_id {
            self.touch(Topic::Me);
        }
        let communities: Vec<CommunityId> = self
            .member_of
            .get(&id)
            .map(|of| of.iter().copied().collect())
            .unwrap_or_default();
        for community in communities {
            self.touch_members(community);
        }
    }

    /// Tells both views of a community's members, and everyone the caller shares one with.
    fn touch_members(&mut self, community: CommunityId) {
        self.touch(Topic::Members(community));
        self.touch(Topic::People);
    }

    pub(super) fn remove_user(&mut self, id: UserId) {
        let Some(user) = self.users.remove(&id) else {
            return;
        };
        self.touch(Topic::User(id));
        if user.bot {
            self.touch(Topic::Bots);
        }
        let communities: Vec<CommunityId> = self
            .member_of
            .get(&id)
            .map(|of| of.iter().copied().collect())
            .unwrap_or_default();
        for community in communities {
            self.remove_member(community, id);
        }
    }

    // Members

    /// Topic `Members(community)`: ids of the members the server has told of, in the order it
    /// listed them (most recently seen first).
    pub fn member_ids(&self, community: CommunityId) -> Vec<UserId> {
        self.members
            .get(&community)
            .map(|members| members.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Topic `Members(community)`: the member records themselves, in the same order. The topic is
    /// touched when the membership changes and when any listed member's record changes, so a
    /// list grouped by online status regroups on a status event.
    pub fn members(&self, community: CommunityId) -> Vec<&User> {
        self.members
            .get(&community)
            .into_iter()
            .flatten()
            .filter_map(|id| self.users.get(id))
            .collect()
    }

    /// Topic `People`: the ids of everyone in the caller's communities besides the caller, from
    /// the member lists read so far, sorted.
    pub fn people(&self) -> Vec<UserId> {
        let mut people: Vec<UserId> = self
            .my_communities
            .iter()
            .filter_map(|community| self.members.get(community))
            .flatten()
            .copied()
            .filter(|id| Some(*id) != self.my_user_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        people.sort();
        people
    }

    pub(super) fn add_member(&mut self, community: CommunityId, user: UserId) {
        let members = self.members.entry(community).or_default();
        if members.contains(&user)
            || (members.len() >= MEMBERS_SAMPLED_MAX && Some(user) != self.my_user_id)
        {
            return;
        }
        members.insert(user);
        self.member_of.entry(user).or_default().insert(community);
        self.touch_members(community);
    }

    pub(super) fn remove_member(&mut self, community: CommunityId, user: UserId) {
        let Some(members) = self.members.get_mut(&community) else {
            return;
        };
        if !members.shift_remove(&user) {
            return;
        }
        if let Some(of) = self.member_of.get_mut(&user) {
            of.remove(&community);
            if of.is_empty() {
                self.member_of.remove(&user);
            }
        }
        self.touch_members(community);
    }

    pub(super) fn replace_members(&mut self, community: CommunityId, users: &[UserId]) {
        for user in self.member_ids(community) {
            self.remove_member(community, user);
        }
        for user in users {
            self.add_member(community, *user);
        }
    }

    /// Records the roles and nicknames of members a search or a read found, without making them
    /// part of the community's member sample, which stays what the community read gave. `since`
    /// is as `ingest`'s.
    pub fn note_memberships(&mut self, memberships: Vec<UserCommunity>, since: Option<i64>) {
        self.batch(|store| {
            for membership in memberships {
                let (community, user) = (membership.community, membership.user);
                if store.fresh(Touched::Member(community, user), since) {
                    store.set_member_roles(community, user, Some(membership.roles));
                    store.set_nickname(community, user, membership.nickname);
                }
            }
        });
    }

    /// Topic `Roles(community)`: the roles a member holds besides everyone's, or `None` when no
    /// read has said.
    pub fn member_roles(&self, community: CommunityId, user: UserId) -> Option<&[RoleId]> {
        self.member_roles.get(&(community, user)).map(Vec::as_slice)
    }

    /// Topic `Nicknames(community)`: the name a member chose in the community, which it shows in
    /// place of their display name, or `None` when they chose none or no read has said.
    pub fn nickname(&self, community: CommunityId, user: UserId) -> Option<&str> {
        self.nicknames.get(&(community, user)).map(String::as_str)
    }

    /// Topic `Nicknames(community)`: the nickname of every member known to have one there.
    pub fn nicknames(&self, community: CommunityId) -> Vec<(UserId, &str)> {
        let mut found: Vec<(UserId, &str)> = self
            .nicknames
            .iter()
            .filter(|((of, _), _)| *of == community)
            .map(|((_, user), nickname)| (*user, nickname.as_str()))
            .collect();
        found.sort_by_key(|(user, _)| *user);
        found
    }

    pub(super) fn set_nickname(
        &mut self,
        community: CommunityId,
        user: UserId,
        nickname: Option<String>,
    ) {
        let key = (community, user);
        if nickname.as_deref() == self.nicknames.get(&key).map(String::as_str) {
            return;
        }
        match nickname {
            None => {
                self.nicknames.remove(&key);
            }
            Some(nickname) => {
                self.nicknames.insert(key, nickname);
                self.note_people_kept();
            }
        }
        self.touch(Topic::Nicknames(community));
    }

    pub(super) fn set_member_roles(
        &mut self,
        community: CommunityId,
        user: UserId,
        roles: Option<Vec<RoleId>>,
    ) {
        let key = (community, user);
        match roles {
            None => {
                self.member_roles.remove(&key);
            }
            Some(roles) => {
                self.member_roles.insert(key, roles);
                self.note_people_kept();
            }
        }
        self.touch(Topic::Roles(community));
        if Some(user) == self.my_user_id {
            self.access_changed(community);
        }
    }

    /// Notes that what is kept of people per community grew, past which some of it goes.
    fn note_people_kept(&mut self) {
        self.people_over |=
            self.member_roles.len() + self.nicknames.len() > self.memberships_trim_at;
    }

    /// Lets the people put longest ago go past `USERS_KEPT_MAX`, down to
    /// `USERS_KEPT_AFTER_TRIM`, but none shown or named (`named_users`), and with them what is
    /// kept of them per community; what is kept per community of anyone else not held goes too.
    pub(super) fn trim_people(&mut self) {
        self.people_over = false;
        let named = self.named_users();
        let kept = |store: &Self, id: &UserId| named.contains(id) || store.shown(&Topic::User(*id));
        if self.users.len() > USERS_KEPT_MAX {
            let oldest_first: Vec<UserId> = self.users.keys().copied().collect();
            for id in oldest_first {
                if self.users.len() <= USERS_KEPT_AFTER_TRIM {
                    break;
                }
                if kept(self, &id) {
                    continue;
                }
                if let Some(user) = self.users.remove(&id) {
                    self.touch(Topic::User(id));
                    if user.bot {
                        self.touch(Topic::Bots);
                    }
                }
            }
        }
        let held = |store: &Self, id: &UserId| store.users.contains_key(id) || kept(store, id);
        let mut touched = Vec::new();
        let roles_gone: Vec<(CommunityId, UserId)> = self
            .member_roles
            .keys()
            .filter(|(_, user)| !held(self, user))
            .copied()
            .collect();
        for key in roles_gone {
            self.member_roles.remove(&key);
            touched.push(Topic::Roles(key.0));
        }
        let nicknames_gone: Vec<(CommunityId, UserId)> = self
            .nicknames
            .keys()
            .filter(|(_, user)| !held(self, user))
            .copied()
            .collect();
        for key in nicknames_gone {
            self.nicknames.remove(&key);
            touched.push(Topic::Nicknames(key.0));
        }
        let annotations_gone: Vec<UserId> = self
            .user_annotations
            .keys()
            .filter(|user| !held(self, user))
            .copied()
            .collect();
        self.forget_user_annotations(&annotations_gone);
        for topic in touched {
            self.touch(topic);
        }
        // What is kept per community now names only people held, whom the cap bounds; the next
        // pass for it comes once it has grown by a tenth.
        let kept_now = self.member_roles.len() + self.nicknames.len();
        self.memberships_trim_at = MEMBERSHIPS_KEPT_MAX.max(kept_now + kept_now.div_ceil(10));
    }

    /// Everyone a record the store holds names, whom what shows that record reads: the caller,
    /// the members sampled, the authors of messages (those warnings are about among them) and
    /// whoever they tag or name, those reacting or typing, owning a community or making a poll or
    /// an invite, banned or muted where the caller reads it, in a DM, blocked, and the caller's
    /// bots.
    fn named_users(&self) -> HashSet<UserId> {
        let mut named: HashSet<UserId> = self.blocked.iter().copied().collect();
        let from_message = |named: &mut HashSet<UserId>, message: &Message| {
            named.insert(message.author);
            named.extend(message.command_bot);
            named.extend(message.mentions.users.iter().copied());
        };
        named.extend(self.my_user_id);
        for members in self.members.values() {
            named.extend(members.iter().copied());
        }
        for message in self.messages.values() {
            from_message(&mut named, message);
        }
        for kept in self.warned.values() {
            from_message(&mut named, &kept.message);
        }
        for reactions in self.reactions.values() {
            for summary in reactions.values() {
                named.extend(summary.users.iter().copied());
            }
        }
        for participants in self.voice_participants.values() {
            named.extend(participants.keys().copied());
        }
        for ring in self.voice_rings.values().flat_map(|rings| rings.values()) {
            named.extend([ring.caller, ring.user]);
        }
        for typing in self.typing.values() {
            named.extend(typing.keys().copied());
        }
        for community in self.communities.values() {
            named.extend(community.owner);
        }
        for channel in self.channels.values() {
            named.extend(channel.recipients.iter().copied());
        }
        for poll in self.polls.values() {
            named.insert(poll.created_by);
        }
        for bans in self.bans.values() {
            named.extend(bans.keys().copied());
        }
        for mutes in self.voice_mutes.values() {
            named.extend(mutes.keys().copied());
        }
        named.extend(self.ban_of.keys().map(|(_, user)| *user));
        named.extend(self.voice_mute_of.keys().map(|(_, user)| *user));
        for invite in self.invites.values() {
            named.insert(invite.created_by);
        }
        for user in self.users.values() {
            if self.owned_bot(user) {
                named.insert(user.id);
            }
        }
        named
    }

    // Blocks

    /// Topic `Block(user)`: whether the caller has blocked the user. Their messages are
    /// collapsed, their reactions left out, and they are silenced and hidden in calls.
    pub fn blocked(&self, user: UserId) -> bool {
        self.blocked.contains(&user)
    }

    /// Topic `Blocks`: everyone the caller has blocked, in the order they were blocked.
    pub fn blocked_users(&self) -> Vec<UserId> {
        self.blocked.iter().copied().collect()
    }

    /// Topic `ChannelAccess(channel)`: the other person of a one-to-one DM (or of the DM a thread
    /// is in) when the caller has blocked them, so neither may write there; otherwise `None`. A
    /// block the other person made is theirs alone, and the server's refusal is the only sign of
    /// it.
    pub fn blocked_dm_peer(&self, channel: ChannelId) -> Option<UserId> {
        self.dm_peer(channel)
            .filter(|other| self.blocked.contains(other))
    }

    /// Topic `ChannelAccess(channel)`: the system account, when it is the other person of a
    /// one-to-one DM (or of the DM a thread is in), whose notices are read and not answered.
    pub fn system_dm_peer(&self, channel: ChannelId) -> Option<UserId> {
        self.dm_peer(channel)
            .filter(|other| self.users.get(other).is_some_and(|user| user.system))
    }

    /// The other person of a one-to-one DM, or of the DM a thread is in.
    fn dm_peer(&self, channel: ChannelId) -> Option<UserId> {
        let dm = self.governing(channel)?;
        if dm.ty != ChannelType::Dm {
            return None;
        }
        dm.recipients
            .iter()
            .copied()
            .find(|user| Some(*user) != self.my_user_id)
    }

    /// Replaces everyone blocked with `users`, the complete list a bootstrap read, so a block
    /// lifted while the stream was away does not linger.
    pub fn replace_blocks(&mut self, users: &[UserId]) {
        self.batch(|store| {
            let listed: HashSet<UserId> = users.iter().copied().collect();
            let lifted: Vec<UserId> = store
                .blocked
                .iter()
                .copied()
                .filter(|user| !listed.contains(user))
                .collect();
            for user in lifted {
                store.put_blocked(user, false);
            }
            for user in users {
                store.put_blocked(*user, true);
            }
        });
    }

    /// Records that the caller blocked or unblocked someone. Answers whether that changed.
    pub fn set_blocked(&mut self, user: UserId, blocked: bool) -> bool {
        self.batch(|store| store.put_blocked(user, blocked))
    }

    pub(super) fn put_blocked(&mut self, user: UserId, blocked: bool) -> bool {
        if self.blocked.contains(&user) == blocked {
            return false;
        }
        if blocked {
            self.blocked.insert(user);
        } else {
            self.blocked.shift_remove(&user);
        }
        self.touch(Topic::Block(user));
        self.touch(Topic::Blocks);
        self.touch(Topic::Silenced);
        // What the caller may do in a one-to-one DM with them, and in its threads, changes too.
        let affected: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| {
                self.governing(channel.id)
                    .is_some_and(|dm| dm.ty == ChannelType::Dm && dm.recipients.contains(&user))
            })
            .map(|channel| channel.id)
            .collect();
        for channel in affected {
            self.touch(Topic::ChannelAccess(channel));
        }
        true
    }

    /// Topic `Silenced`: whether the caller blocked the user, here or on any other deployment they
    /// use (`set_blocked_identities`): silenced and hidden in calls, and their words hidden
    /// wherever a message of theirs is shown, spoken, or quoted. Only a block made here changes
    /// what the server counts and whether the two may write to each other ([`Self::blocked`]).
    pub fn silenced(&self, user: UserId) -> bool {
        self.blocked.contains(&user) || self.blocked_elsewhere(user)
    }

    /// Who the caller blocked on every deployment they use, by `identity_of`, with `domain`, the
    /// name of this one, so its own users' identities can be told, and `home`, the caller's
    /// home's.
    pub fn set_blocked_identities(
        &mut self,
        domain: &str,
        home: Option<&str>,
        identities: HashSet<String>,
    ) {
        if domain == self.domain
            && home == self.home.as_deref()
            && identities == self.blocked_identities
        {
            return;
        }
        self.batch(|store| {
            store.domain = domain.to_owned();
            store.home = home.map(str::to_owned);
            store.blocked_identities = identities;
            store.touch(Topic::Silenced);
        });
    }

    fn blocked_elsewhere(&self, id: UserId) -> bool {
        if self.blocked_identities.is_empty() {
            return false;
        }
        let user = self.users.get(&id);
        let identity = identity_of(
            id,
            user.and_then(|user| user.home_domain.as_deref()),
            user.and_then(|user| user.home_id),
            &self.domain,
            self.home.as_deref(),
        );
        self.blocked_identities.contains(&identity)
    }
}
