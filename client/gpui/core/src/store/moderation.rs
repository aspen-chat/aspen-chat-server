//! What a community's managers and moderators read: its invites, its standing bans and server
//! mutes, whether one person's ban or mute stands, and the bulk bans the caller asked for.

use super::topic::Topic;
use super::{ONE_AT_A_TIME_KEPT_MAX, RecordStore};
use aspen_wire::bulk_ban::{BulkBan, BulkBanStatus};
use aspen_wire::message_enum::server_event::{CommunityBanEvent, InviteEvent, VoiceMuteEvent};
use aspen_wire::message_enum::{CommunityBan, Invite, VoiceMute};
use aspen_wire::{BulkBanId, CommunityId, UserId};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

/// How many bulk bans the store keeps, the latest by id.
const BULK_BANS_HELD: usize = 20;

/// A list read a page at a time, whose next page a cursor asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PagedList {
    /// A community's standing bans.
    Bans(CommunityId),
    /// A community's standing server mutes.
    VoiceMutes(CommunityId),
    /// A community's invites.
    Invites(CommunityId),
}

impl PagedList {
    /// The topic of the list as it is shown.
    pub fn topic(self) -> Topic {
        match self {
            PagedList::Bans(community) => Topic::Bans(community),
            PagedList::VoiceMutes(community) => Topic::VoiceMutes(community),
            PagedList::Invites(community) => Topic::Invites(community),
        }
    }

    fn community(self) -> CommunityId {
        match self {
            PagedList::Bans(community)
            | PagedList::VoiceMutes(community)
            | PagedList::Invites(community) => community,
        }
    }
}

/// Whether `a` is a later state of its bulk ban than `b`: one that has ended is later than one
/// running, and of two running, the one that has come to more of its accounts.
pub fn further_along(a: &BulkBan, b: &BulkBan) -> bool {
    let ended = |ban: &BulkBan| match ban.status {
        BulkBanStatus::Running => false,
        // As the TypeScript client reads it, every status but running has ended.
        BulkBanStatus::Done
        | BulkBanStatus::Stopped
        | BulkBanStatus::Failed
        | BulkBanStatus::Unrecognized => true,
    };
    if ended(a) != ended(b) {
        return ended(a);
    }
    u64::from(a.banned) + u64::from(a.skipped) > u64::from(b.banned) + u64::from(b.skipped)
}

impl RecordStore {
    // Invites

    /// Topic `Invites(community)`: the community's invites held, newest first.
    pub fn invites(&self, community: CommunityId) -> Vec<&Invite> {
        let mut invites: Vec<&Invite> = self
            .invites
            .values()
            .filter(|invite| invite.community == community)
            .collect();
        invites.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.code.cmp(&b.code))
        });
        invites
    }

    /// Topic `Invite(code)`.
    pub fn invite(&self, code: &str) -> Option<&Invite> {
        self.invites.get(code)
    }

    /// Installs the first page of a community's invites as read, replacing what was held;
    /// `next_cursor` is the answer's, `None` when the page was the last.
    pub fn replace_invites(
        &mut self,
        community: CommunityId,
        invites: Vec<Invite>,
        next_cursor: Option<String>,
    ) {
        self.batch(|store| {
            let held: Vec<String> = store
                .invites
                .values()
                .filter(|invite| invite.community == community)
                .map(|invite| invite.code.clone())
                .collect();
            for code in held {
                store.drop_invite(&code);
            }
            for invite in invites {
                store.put_invite(invite);
            }
            store.set_list_cursor(PagedList::Invites(community), next_cursor);
        });
    }

    /// Adds a later page of a community's invites to what is held.
    pub fn append_invites(
        &mut self,
        community: CommunityId,
        invites: Vec<Invite>,
        next_cursor: Option<String>,
    ) {
        self.batch(|store| {
            for invite in invites {
                store.put_invite(invite);
            }
            store.set_list_cursor(PagedList::Invites(community), next_cursor);
        });
    }

    /// Holds an invite the caller just made; the event that follows changes nothing.
    pub fn upsert_invite(&mut self, invite: Invite) {
        self.batch(|store| store.put_invite(invite));
    }

    /// Drops an invite the caller just revoked; the event that follows changes nothing.
    pub fn remove_invite(&mut self, code: &str) {
        self.batch(|store| store.drop_invite(code));
    }

    pub(super) fn apply_invite(&mut self, event: InviteEvent) {
        match event {
            InviteEvent::Create(invite) => self.put_invite(invite),
            InviteEvent::Update { ref code, .. } => {
                if let Some(mut invite) = self.invites.get(code).cloned() {
                    invite.merge(event);
                    self.put_invite(invite);
                }
            }
            InviteEvent::Delete { code } => self.drop_invite(&code),
        }
    }

    fn put_invite(&mut self, invite: Invite) {
        let (code, community) = (invite.code.clone(), invite.community);
        self.invites.insert(code.clone(), invite);
        self.touch(Topic::Invite(code));
        self.touch(Topic::Invites(community));
    }

    pub(super) fn drop_invite(&mut self, code: &str) {
        if let Some(invite) = self.invites.shift_remove(code) {
            self.touch(Topic::Invite(invite.code));
            self.touch(Topic::Invites(invite.community));
        }
    }

    // Lists read a page at a time

    /// Whether `list` holds every record the server has, so there is no further page to read;
    /// also true of a list never read, which nothing shows as read.
    pub fn list_complete(&self, list: PagedList) -> bool {
        self.list_cursor(list).is_none()
    }

    /// The cursor that asks for the page after those read of `list`; `None` when the server
    /// said there is none, or the list was never read.
    pub fn list_cursor(&self, list: PagedList) -> Option<&str> {
        self.list_cursors.get(&list).and_then(Option::as_deref)
    }

    fn set_list_cursor(&mut self, list: PagedList, cursor: Option<String>) {
        self.list_cursors.insert(list, cursor);
        self.touch(list.topic());
    }

    // Bans and server mutes

    /// Topic `Bans(community)`: the community's standing bans, newest first, or `None` before a
    /// read has brought them; events then keep them.
    pub fn bans(&self, community: CommunityId) -> Option<Vec<&CommunityBan>> {
        let mut bans: Vec<&CommunityBan> = self.bans.get(&community)?.values().collect();
        bans.sort_by_key(|ban| (Reverse(ban.banned_at), ban.user));
        Some(bans)
    }

    /// Topic `VoiceMutes(community)`: the community's standing server mutes, newest first, or
    /// `None` before a read has brought them; events then keep them.
    pub fn voice_mutes(&self, community: CommunityId) -> Option<Vec<&VoiceMute>> {
        let mut mutes: Vec<&VoiceMute> = self.voice_mutes.get(&community)?.values().collect();
        mutes.sort_by_key(|mute| (Reverse(mute.muted_at), mute.user));
        Some(mutes)
    }

    /// Topic `VoiceMute(community, user)`: whether a moderator's mute of `user` stands in
    /// `community`, from the community's mutes when they say, or from a read of that one
    /// person's; `None` while unknown.
    pub fn voice_muted(&self, community: CommunityId, user: UserId) -> Option<bool> {
        let listed = self.voice_mutes.get(&community);
        if listed.is_some_and(|mutes| mutes.contains_key(&user)) {
            return Some(true);
        }
        if let Some(known) = self.voice_mute_of.get(&(community, user)) {
            return Some(*known);
        }
        (listed.is_some() && self.list_complete(PagedList::VoiceMutes(community))).then_some(false)
    }

    /// Topic `Ban(community, user)`: the ban of `user` standing in `community`, from the
    /// community's ban list when it holds it, else as read for that one person; `Some(None)`
    /// when none stands, `None` while unknown.
    pub fn standing_ban(
        &self,
        community: CommunityId,
        user: UserId,
    ) -> Option<Option<&CommunityBan>> {
        let listed = self.bans.get(&community);
        if let Some(ban) = listed.and_then(|bans| bans.get(&user)) {
            return Some(Some(ban));
        }
        if let Some(known) = self.ban_of.get(&(community, user)) {
            return Some(known.as_ref());
        }
        (listed.is_some() && self.list_complete(PagedList::Bans(community))).then_some(None)
    }

    /// Keeps the ban of `user` standing in `community`, or `None` for none, as read.
    pub fn set_standing_ban(
        &mut self,
        community: CommunityId,
        user: UserId,
        ban: Option<CommunityBan>,
    ) {
        self.batch(|store| {
            store.ban_of.insert((community, user), ban);
            store.touch(Topic::Ban(community, user));
            store.trim_per_person();
        });
    }

    /// Keeps whether a moderator's mute of `user` stands in `community`, as read.
    pub fn set_voice_muted(&mut self, community: CommunityId, user: UserId, muted: bool) {
        self.batch(|store| {
            store.voice_mute_of.insert((community, user), muted);
            store.touch(Topic::VoiceMute(community, user));
            store.trim_per_person();
        });
    }

    /// Lets the oldest of the bans and mutes read one person at a time go past
    /// `ONE_AT_A_TIME_KEPT_MAX`, but none shown.
    fn trim_per_person(&mut self) {
        let oldest_first: Vec<(CommunityId, UserId)> = self.ban_of.keys().copied().collect();
        for key in oldest_first {
            if self.ban_of.len() <= ONE_AT_A_TIME_KEPT_MAX {
                break;
            }
            let topic = Topic::Ban(key.0, key.1);
            if !self.shown(&topic) {
                self.ban_of.shift_remove(&key);
                self.touch(topic);
            }
        }
        let oldest_first: Vec<(CommunityId, UserId)> = self.voice_mute_of.keys().copied().collect();
        for key in oldest_first {
            if self.voice_mute_of.len() <= ONE_AT_A_TIME_KEPT_MAX {
                break;
            }
            let topic = Topic::VoiceMute(key.0, key.1);
            if !self.shown(&topic) {
                self.voice_mute_of.shift_remove(&key);
                self.touch(topic);
            }
        }
    }

    /// Installs the first page of a community's standing bans as read, replacing what was held;
    /// `next_cursor` is the answer's, `None` when the page was the last.
    pub fn replace_bans(
        &mut self,
        community: CommunityId,
        bans: Vec<CommunityBan>,
        next_cursor: Option<String>,
    ) {
        self.batch(|store| {
            store.bans.insert(community, IndexMap::new());
            store.add_bans(community, bans, next_cursor);
        });
    }

    /// Adds a later page of a community's standing bans to what is held.
    pub fn append_bans(
        &mut self,
        community: CommunityId,
        bans: Vec<CommunityBan>,
        next_cursor: Option<String>,
    ) {
        self.batch(|store| store.add_bans(community, bans, next_cursor));
    }

    fn add_bans(
        &mut self,
        community: CommunityId,
        bans: Vec<CommunityBan>,
        next_cursor: Option<String>,
    ) {
        let held = self.bans.entry(community).or_default();
        for ban in bans {
            held.insert(ban.user, ban);
        }
        self.set_list_cursor(PagedList::Bans(community), next_cursor);
    }

    /// Installs the first page of a community's standing server mutes as read, replacing what
    /// was held; `next_cursor` is the answer's, `None` when the page was the last.
    pub fn replace_voice_mutes(
        &mut self,
        community: CommunityId,
        mutes: Vec<VoiceMute>,
        next_cursor: Option<String>,
    ) {
        self.batch(|store| {
            store.voice_mutes.insert(community, IndexMap::new());
            store.add_voice_mutes(community, mutes, next_cursor);
        });
    }

    /// Adds a later page of a community's standing server mutes to what is held.
    pub fn append_voice_mutes(
        &mut self,
        community: CommunityId,
        mutes: Vec<VoiceMute>,
        next_cursor: Option<String>,
    ) {
        self.batch(|store| store.add_voice_mutes(community, mutes, next_cursor));
    }

    fn add_voice_mutes(
        &mut self,
        community: CommunityId,
        mutes: Vec<VoiceMute>,
        next_cursor: Option<String>,
    ) {
        let held = self.voice_mutes.entry(community).or_default();
        for mute in mutes {
            held.insert(mute.user, mute);
        }
        self.set_list_cursor(PagedList::VoiceMutes(community), next_cursor);
    }

    pub(super) fn apply_community_ban(&mut self, event: CommunityBanEvent) {
        let (community, user, ban) = match event {
            CommunityBanEvent::Create(ban) => (ban.community, ban.user, Some(ban)),
            CommunityBanEvent::Delete { community, user } => (community, user, None),
        };
        if let Some(known) = self.ban_of.get_mut(&(community, user)) {
            known.clone_from(&ban);
        }
        self.touch(Topic::Ban(community, user));
        // Only a community whose bans were read is followed; the rest are read when shown.
        if let Some(held) = self.bans.get_mut(&community) {
            match ban {
                Some(ban) => {
                    held.insert(user, ban);
                }
                None => {
                    held.shift_remove(&user);
                }
            }
            self.touch(Topic::Bans(community));
        }
    }

    pub(super) fn apply_voice_mute(&mut self, event: VoiceMuteEvent) {
        let (community, user, mute) = match event {
            VoiceMuteEvent::Create(mute) => (mute.community, mute.user, Some(mute)),
            VoiceMuteEvent::Delete { community, user } => (community, user, None),
        };
        if let Some(known) = self.voice_mute_of.get_mut(&(community, user)) {
            *known = mute.is_some();
        }
        self.touch(Topic::VoiceMute(community, user));
        // Only a community whose mutes were read is followed; the rest are read when shown.
        if let Some(held) = self.voice_mutes.get_mut(&community) {
            match mute {
                Some(mute) => {
                    held.insert(user, mute);
                }
                None => {
                    held.shift_remove(&user);
                }
            }
            self.touch(Topic::VoiceMutes(community));
        }
    }

    /// Forgets a community's ban list and the bans read one person at a time there, whose
    /// events no longer arrive, to be read afresh if they do again.
    pub(super) fn forget_bans(&mut self, community: CommunityId) {
        if self.bans.remove(&community).is_some() {
            self.touch(Topic::Bans(community));
        }
        self.list_cursors.remove(&PagedList::Bans(community));
        let known: Vec<(CommunityId, UserId)> = self
            .ban_of
            .keys()
            .copied()
            .filter(|(of, _)| *of == community)
            .collect();
        for (community, user) in known {
            self.ban_of.shift_remove(&(community, user));
            self.touch(Topic::Ban(community, user));
        }
    }

    /// As `forget_bans`, for server mutes.
    pub(super) fn forget_voice_mutes(&mut self, community: CommunityId) {
        if self.voice_mutes.remove(&community).is_some() {
            self.touch(Topic::VoiceMutes(community));
        }
        self.list_cursors.remove(&PagedList::VoiceMutes(community));
        let known: Vec<(CommunityId, UserId)> = self
            .voice_mute_of
            .keys()
            .copied()
            .filter(|(of, _)| *of == community)
            .collect();
        for (community, user) in known {
            self.voice_mute_of.shift_remove(&(community, user));
            self.touch(Topic::VoiceMute(community, user));
        }
    }

    /// Forgets what events keep current of every community's bans and server mutes, which a
    /// bootstrap reads afresh when next shown: some of those events may have been missed. The
    /// cursors of invite lists stay, with the invites the bootstrap keeps.
    pub(super) fn forget_moderation_lists(&mut self) {
        for community in std::mem::take(&mut self.bans).into_keys() {
            self.touch(Topic::Bans(community));
        }
        for community in std::mem::take(&mut self.voice_mutes).into_keys() {
            self.touch(Topic::VoiceMutes(community));
        }
        for (community, user) in std::mem::take(&mut self.voice_mute_of).into_keys() {
            self.touch(Topic::VoiceMute(community, user));
        }
        for (community, user) in std::mem::take(&mut self.ban_of).into_keys() {
            self.touch(Topic::Ban(community, user));
        }
        self.list_cursors.retain(|list, _| match list {
            PagedList::Invites(_) => true,
            PagedList::Bans(_) | PagedList::VoiceMutes(_) => false,
        });
    }

    /// Lets go of what a community removed kept of its moderation: its invites, bans, server
    /// mutes, and the cursors of their lists.
    pub(super) fn forget_community_moderation(&mut self, community: CommunityId) {
        let codes: Vec<String> = self
            .invites
            .values()
            .filter(|invite| invite.community == community)
            .map(|invite| invite.code.clone())
            .collect();
        for code in codes {
            self.drop_invite(&code);
        }
        self.forget_bans(community);
        self.forget_voice_mutes(community);
        self.list_cursors
            .retain(|list, _| list.community() != community);
    }

    // Bulk bans

    /// Topic `BulkBan(id)`: a bulk ban the caller asked for, as far as its job has come.
    pub fn bulk_ban(&self, id: BulkBanId) -> Option<&BulkBan> {
        self.bulk_bans.get(&id)
    }

    /// Keeps a bulk ban as an event or a read told it, unless what is held is further along:
    /// its counts only grow and it ends once, so the record further along is the newer,
    /// whichever arrived last.
    pub fn put_bulk_ban(&mut self, bulk_ban: BulkBan) {
        if self
            .bulk_bans
            .get(&bulk_ban.id)
            .is_some_and(|held| !further_along(&bulk_ban, held))
        {
            return;
        }
        self.batch(|store| {
            let id = bulk_ban.id;
            store.bulk_bans.insert(id, bulk_ban);
            store.touch(Topic::BulkBan(id));
            if store.bulk_bans.len() > BULK_BANS_HELD
                && let Some((oldest, _)) = store.bulk_bans.pop_first()
            {
                store.touch(Topic::BulkBan(oldest));
            }
        });
    }
}
