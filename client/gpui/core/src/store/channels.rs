//! Channels, categories, DMs and their order and activity, channels removed, threads and their
//! bound, and the threads the caller follows.

use super::topic::{Missing, Topic, Touched};
use super::{
    MessageWindow, ONE_AT_A_TIME_KEPT_MAX, RecordStore, THREADS_KEPT_AFTER_TRIM, THREADS_KEPT_MAX,
};
use crate::notify_rules::is_dm;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::{Category, Channel};
use aspen_wire::{CategoryId, ChannelId, CommunityId, MessageId};
use std::collections::HashSet;

impl RecordStore {
    /// Topic `Channel(id)`.
    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.get(&id)
    }

    /// Topic `Category(id)`.
    pub fn category(&self, id: CategoryId) -> Option<&Category> {
        self.categories.get(&id)
    }

    /// Topic `Channel(id)`: whether the channel was held and has since been removed.
    pub fn channel_removed(&self, id: ChannelId) -> bool {
        self.removed_channels.contains(&id)
    }

    /// The channel whose overrides and recipients decide a channel's: its parent for a thread,
    /// otherwise itself.
    pub(super) fn governing(&self, id: ChannelId) -> Option<&Channel> {
        let channel = self.channels.get(&id)?;
        match channel.parent_channel {
            Some(parent) => self.channels.get(&parent),
            None => Some(channel),
        }
    }

    /// Topic `Channels(community)`: every channel of the community but its threads, which
    /// belong under their parent channels, by sort index, then name (by code point), then id, as
    /// the server reads them (`app::channel::listed_order`).
    pub fn channels(&self, community: CommunityId) -> Vec<&Channel> {
        let mut list: Vec<&Channel> = self
            .channels
            .values()
            .filter(|channel| {
                channel.community == Some(community) && channel.ty != ChannelType::Thread
            })
            .collect();
        list.sort_by(|a, b| {
            a.sort_index
                .cmp(&b.sort_index)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    /// Topic `Categories(community)`, by sort index, then name (by code point), then id, as the
    /// server reads them (`app::category::listed_order`).
    pub fn categories(&self, community: CommunityId) -> Vec<&Category> {
        let mut list: Vec<&Category> = self
            .categories
            .values()
            .filter(|category| category.community == community)
            .collect();
        list.sort_by(|a, b| {
            a.sort_index
                .cmp(&b.sort_index)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    pub(super) fn put_channel(&mut self, channel: Channel) {
        let id = channel.id;
        let (community, parent_category, dm) =
            (channel.community, channel.parent_category, is_dm(&channel));
        if channel.ty == ChannelType::Thread {
            self.threads.put_last(id, ());
            self.threads_over |= self.threads.len() > THREADS_KEPT_MAX;
        }
        let previous = self
            .channels
            .insert(id, channel)
            .map(|previous| (previous.community, previous.parent_category));
        self.removed_channels.shift_remove(&id);
        self.missing.shift_remove(&Missing::Channel(id));
        self.touch(Topic::Channel(id));
        self.touch(Topic::ChannelAccess(id));
        // A channel arriving in a category, or moved to another, takes that category's mute and
        // level.
        if previous.map(|(_, category)| category) != Some(parent_category) {
            self.touch(Topic::Mute(id));
            self.touch(Topic::Notifications);
            self.touch(Topic::Unread);
        }
        // Where an unread channel counts depends on the channel, which may arrive after its state.
        if self.read_states.contains_key(&id) {
            self.touch(Topic::Unread);
        }
        if dm {
            // A DM the listing did not have is new, so newer than everything listed.
            if !self.dm_listed.contains(&id) && !self.dm_activity.contains_key(&id) {
                self.dm_activity.insert(id, id.0);
            }
            self.touch(Topic::Dms);
        }
        if let Some(Some(previous)) = previous.map(|(community, _)| community) {
            self.touch(Topic::Channels(previous));
        }
        if let Some(community) = community {
            self.touch(Topic::Channels(community));
        }
    }

    pub(super) fn remove_channel(&mut self, id: ChannelId) {
        let Some(channel) = self.channels.get(&id) else {
            return;
        };
        let (community, dm) = (channel.community, is_dm(channel));
        let starter = (channel.ty == ChannelType::Thread)
            .then_some(channel.starter_message)
            .flatten();
        self.touch_removed(Touched::Channel(id));
        let threads: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|thread| thread.parent_channel == Some(id))
            .map(|thread| thread.id)
            .collect();
        for thread in threads {
            self.remove_channel(thread);
        }
        self.counts_awaited.remove(&id);
        if self.read_states.shift_remove(&id).is_some() {
            self.touch(Topic::Read(id));
            self.touch(Topic::Unread);
        }
        if self.thread_reads.remove(&id).is_some() {
            self.touch(Topic::Read(id));
        }
        self.set_following(id, false);
        self.remove_mute(id);
        if let Some(starter) = starter {
            self.held_thread_removed(id, starter);
        }
        self.forget_channel_commands(id);
        self.channels.shift_remove(&id);
        self.threads.remove(&id);
        self.removed_channels.insert(id);
        self.trim_removed_channels();
        self.touch(Topic::Channel(id));
        self.touch(Topic::ChannelAccess(id));
        if dm {
            if self.dm_listed.remove(&id) {
                self.dm_order.retain(|other| *other != id);
            }
            self.dm_activity.remove(&id);
            self.touch(Topic::Dms);
        }
        self.remove_channel_voice(id);
        if let Some(community) = community {
            self.touch(Topic::Channels(community));
        }
        // What links into it found is no longer the caller's to see, which the removal of its
        // messages below would otherwise tell as deleted.
        self.links_lost(id);
        // No pin events reach a channel the caller no longer has, so its pins are read afresh if
        // it comes back.
        if self.pins.remove(&id).is_some() {
            self.touch(Topic::Pins(id));
        }
        // Nor are its messages that no window holds, which the window's going below does not
        // reach.
        let loose: Vec<MessageId> = self
            .loose
            .keys()
            .copied()
            .filter(|message| {
                self.messages
                    .get(message)
                    .is_some_and(|message| message.channel_id == id)
            })
            .collect();
        for message in loose {
            self.remove_message(message);
        }
        if let Some(window) = self.windows.shift_remove(&id) {
            let MessageWindow { ids, .. } = window;
            for message in ids {
                self.remove_message(message);
            }
            self.touch(Topic::Messages(id));
        }
    }

    /// Lets the channels removed longest ago go past `ONE_AT_A_TIME_KEPT_MAX`, but none shown.
    fn trim_removed_channels(&mut self) {
        let oldest_first: Vec<ChannelId> = self.removed_channels.iter().copied().collect();
        for id in oldest_first {
            if self.removed_channels.len() <= ONE_AT_A_TIME_KEPT_MAX {
                break;
            }
            if !self.shown(&Topic::Channel(id)) {
                self.removed_channels.shift_remove(&id);
                self.touch(Topic::Channel(id));
            }
        }
    }

    pub(super) fn put_category(&mut self, category: Category) {
        let (id, community) = (category.id, category.community);
        let previous = self.categories.insert(id, category);
        self.touch(Topic::Category(id));
        if let Some(previous) = previous
            && previous.community != community
        {
            self.touch(Topic::Categories(previous.community));
        }
        self.touch(Topic::Categories(community));
    }

    /// Removes a deleted category, whose overrides went with it.
    pub(super) fn remove_category(&mut self, id: CategoryId) {
        if !self.forget_category(id) {
            return;
        }
        // Channels filed under the category become top-level rather than disappearing.
        let filed: Vec<Channel> = self
            .channels
            .values()
            .filter(|channel| channel.parent_category == Some(id))
            .cloned()
            .collect();
        for mut channel in filed {
            channel.parent_category = None;
            self.put_channel(channel);
        }
    }

    /// Lets go of a category and its overrides, leaving the channels filed under it as they are.
    /// Answers whether it was held.
    pub(super) fn forget_category(&mut self, id: CategoryId) -> bool {
        let Some(category) = self.categories.shift_remove(&id) else {
            return false;
        };
        self.category_overrides
            .retain(|(category, _), _| *category != id);
        // The caller's settings on it go with it: nothing of the category is told of again.
        self.remove_category_mute(id);
        self.set_collapsed(id, false);
        self.category_levels.remove(&id);
        self.touch(Topic::Notifications);
        self.touch(Topic::CategoryOverrides(id));
        self.touch(Topic::Category(id));
        self.touch(Topic::Categories(category.community));
        let filed: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| channel.parent_category == Some(id))
            .map(|channel| channel.id)
            .collect();
        for channel in filed {
            self.touch(Topic::ChannelAccess(channel));
        }
        true
    }

    // DMs

    /// Lists the caller's DMs as the first page of the server's listing gives them, in its order;
    /// `next_cursor` is the answer's, `None` when the page was the last. DMs held that it lacks
    /// are let go.
    pub fn set_dms(&mut self, dms: Vec<Channel>, next_cursor: Option<String>) {
        self.batch(|store| {
            let listed: HashSet<ChannelId> = dms.iter().map(|dm| dm.id).collect();
            let gone: Vec<ChannelId> = store
                .channels
                .values()
                .filter(|channel| is_dm(channel) && !listed.contains(&channel.id))
                .map(|channel| channel.id)
                .collect();
            for channel in gone {
                store.remove_channel(channel);
            }
            store.dm_order = dms.iter().map(|dm| dm.id).collect();
            store.dm_listed = listed;
            store.dm_activity.clear();
            store.dms_cursor = next_cursor;
            for dm in dms {
                store.put_channel(dm);
            }
            store.touch(Topic::Dms);
        });
    }

    /// Adds a later page of the caller's DMs after those listed, in the server's order;
    /// `next_cursor` is the answer's, `None` when the page was the last. A DM already listed
    /// keeps its place.
    pub fn append_dms(&mut self, dms: Vec<Channel>, next_cursor: Option<String>) {
        self.batch(|store| {
            for dm in dms {
                if store.dm_listed.insert(dm.id) {
                    store.dm_order.push(dm.id);
                }
                store.put_channel(dm);
            }
            store.dms_cursor = next_cursor;
            store.touch(Topic::Dms);
        });
    }

    /// Whether every DM is listed, so there is no further page to read.
    pub fn dms_complete(&self) -> bool {
        self.dms_cursor.is_none()
    }

    /// The cursor that asks for the page of DMs after those listed; `None` when there is none.
    pub fn dms_cursor(&self) -> Option<&str> {
        self.dms_cursor.as_deref()
    }

    /// How recently a DM was active, as the id of a message in it (or of the DM, when it was
    /// made): the newest seen arrive, or, for one only listed so far, the newer of its newest
    /// message by someone else and where the caller read up to, which their own posts move.
    /// Message ids are UUIDv7s, ordered by time, so these compare across deployments too, which
    /// is what the one DM list of every deployment sorts by. `None` for a DM with nothing in it.
    pub fn dm_activity(&self, channel: ChannelId) -> Option<uuid::Uuid> {
        let state = self.read_states.get(&channel);
        [
            self.dm_activity.get(&channel).copied(),
            state.and_then(|state| state.last_message).map(|id| id.0),
            state.map(|state| state.last_read.0),
        ]
        .into_iter()
        .flatten()
        .filter(|id| !id.is_nil())
        .max()
    }

    /// Topic `Dms`: the caller's DMs and group DMs, those with activity seen since they were
    /// listed first (newest first), then the rest in the server's order. A DM held that the
    /// caller is not in (one a moderator reads) is not theirs, and is not among them.
    pub fn dms(&self) -> Vec<&Channel> {
        let listed: std::collections::HashMap<ChannelId, usize> = self
            .dm_order
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect();
        let mut list: Vec<&Channel> = self
            .channels
            .values()
            .filter(|c| is_dm(c) && self.my_user_id.is_none_or(|me| c.recipients.contains(&me)))
            .collect();
        list.sort_by(
            |a, b| match (self.dm_activity.get(&a.id), self.dm_activity.get(&b.id)) {
                (Some(a), Some(b)) => b.cmp(a),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => listed
                    .get(&a.id)
                    .unwrap_or(&usize::MAX)
                    .cmp(listed.get(&b.id).unwrap_or(&usize::MAX)),
            },
        );
        list
    }

    /// Moves a DM up the list when a message arrives in it.
    pub(super) fn note_dm_activity(&mut self, channel: ChannelId, message: MessageId) {
        if !self.channels.get(&channel).is_some_and(is_dm) {
            return;
        }
        if self
            .dm_activity
            .get(&channel)
            .is_none_or(|seen| message.0 > *seen)
        {
            self.dm_activity.insert(channel, message.0);
            self.touch(Topic::Dms);
        }
    }

    // Threads

    /// Lets the threads put longest ago go past `THREADS_KEPT_MAX`, down to
    /// `THREADS_KEPT_AFTER_TRIM`, but none shown or holding anything of the caller's: followed,
    /// muted, read, its messages or pins read, a message of theirs held in it, or started from a
    /// message held, whose summary shows it. Unlike a removal this says nothing about the
    /// server: one shown again is read again.
    pub(super) fn trim_threads(&mut self) {
        self.threads_over = false;
        let named: HashSet<ChannelId> = self
            .messages
            .values()
            .filter_map(|message| message.thread)
            .chain(
                self.held_messages
                    .values()
                    .map(|entry| entry.message.channel_id),
            )
            .collect();
        let oldest_first: Vec<ChannelId> = self.threads.keys().copied().collect();
        for id in oldest_first {
            if self.threads.len() <= THREADS_KEPT_AFTER_TRIM {
                break;
            }
            let kept = named.contains(&id)
                || self.shown(&Topic::Channel(id))
                || self.shown(&Topic::Messages(id))
                || self.windows.contains_key(&id)
                || self.follows.contains(&id)
                || self.mutes.contains_key(&id)
                || self.read_states.contains_key(&id)
                || self.thread_reads.contains_key(&id)
                || self.pins.contains_key(&id);
            if kept {
                continue;
            }
            self.threads.remove(&id);
            let thread = self.channels.shift_remove(&id);
            self.channel_online.remove(&id);
            self.channel_online_told_at.remove(&id);
            self.forget_channel_commands(id);
            self.touch(Topic::Channel(id));
            self.touch(Topic::ChannelAccess(id));
            if let Some(community) = thread.and_then(|thread| thread.community) {
                self.touch(Topic::Channels(community));
            }
        }
    }

    /// Topic `Follow(thread)`: whether the caller follows the thread.
    pub fn follows(&self, thread: ChannelId) -> bool {
        self.follows.contains(&thread)
    }

    /// Replaces every follow held with `threads`, the complete list a bootstrap read.
    pub fn replace_follows(&mut self, threads: &[ChannelId]) {
        self.batch(|store| {
            let held: Vec<ChannelId> = store.follows.iter().copied().collect();
            for thread in held {
                store.set_following(thread, false);
            }
            for thread in threads {
                store.set_following(*thread, true);
            }
        });
    }

    pub(super) fn set_following(&mut self, thread: ChannelId, following: bool) {
        if following == self.follows.contains(&thread) {
            return;
        }
        if following {
            self.follows.insert(thread);
        } else {
            self.follows.remove(&thread);
        }
        self.touch(Topic::Follow(thread));
    }
}
