//! What the caller has read and is told of: read states, unread and unread tags, thread reads,
//! unread holds, mutes, notification levels and `notifies`, and collapsed categories.

use super::topic::{Topic, Touched};
use super::{RecordStore, UNREAD_TAGS_AFTER_TRIM, UNREAD_TAGS_MAX};
use crate::notify_rules::{
    self, ActivityView, Levels, UnreadChannel, UnreadPlace, community_default_level, is_unread,
    kind_notifies, level_of, tags_me,
};
use aspen_client_api::{CategoryMute, ChannelMute, NotificationSetting, ReadState};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::Message;
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::{CategoryId, ChannelId, CommunityId, MessageId};
use chrono::{DateTime, Utc};
use serde::Serialize;

/// The mute in force on a channel, while it lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MuteInForce {
    /// When it ends by itself; `None` for one that lasts until it is lifted.
    pub until: Option<DateTime<Utc>>,
    /// The category whose mute it is; `None` for the channel's own.
    pub category: Option<CategoryId>,
}

/// The caller's setting for a category, and what its channels without one of their own take
/// without it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryLevels {
    pub own: Option<NotificationLevel>,
    pub inherited: NotificationLevel,
}

/// The position before every message, which a read state takes in a channel made since the
/// caller's channels were last read: everything in it is unread.
const BEFORE_EVERY_MESSAGE: MessageId = MessageId(uuid::Uuid::nil());

impl RecordStore {
    /// Topic `Read(channel)`.
    pub fn read_state(&self, channel: ChannelId) -> Option<&ReadState> {
        self.read_states.get(&channel)
    }

    /// Topic `Read(channel)`: whether the channel holds a message by someone else not yet read.
    pub fn unread(&self, channel: ChannelId) -> bool {
        is_unread(self.read_states.get(&channel))
    }

    /// Topics `Read(channel)` and `Channel(channel)`: whether the caller keeps a read position
    /// in the channel, which marking it unread moves: a channel or DM they belong to, which has a
    /// read state, or a thread.
    pub fn keeps_read_position(&self, channel: ChannelId) -> bool {
        self.read_states.contains_key(&channel)
            || self
                .channel(channel)
                .is_some_and(|held| held.ty == ChannelType::Thread)
    }

    /// Topic `Read(channel)`: whether the caller keeps a read position in the channel and has
    /// read it to its end, in do not disturb too, which only hides what is unread.
    pub fn read_to_its_end(&self, channel: ChannelId) -> bool {
        self.read_states.contains_key(&channel) && !self.unread(channel)
    }

    /// Topic `Read(channel)`: how many unread messages in the channel tag the caller. They count
    /// in muted channels too, which is how a tag reaches someone through a mute.
    pub fn mentions(&self, channel: ChannelId) -> i32 {
        self.read_states
            .get(&channel)
            .map_or(0, |state| state.mentions)
    }

    /// Topic `Unread`: the unread tags of the caller across a community's channels, or across
    /// their DMs.
    pub fn place_mentions(&self, place: UnreadPlace) -> i64 {
        notify_rules::place_mentions(place, self.read_states.values(), |id| {
            self.channels.get(&id)
        })
    }

    /// Topic `Unread`: the communities with an unread channel, and the DMs when a DM is unread.
    /// A muted channel counts for neither. Each call reads every read state held.
    pub fn unread_places(&self) -> Vec<UnreadPlace> {
        notify_rules::unread_places(
            self.read_states.values(),
            |id| self.channels.get(&id),
            |id| self.muted(id),
        )
    }

    /// Topic `Unread`: the channels and DMs with something unread, never muted ones, newest
    /// message first. Threads are not among them: their positions are kept apart.
    pub fn unread_channels(&self) -> Vec<UnreadChannel> {
        notify_rules::unread_channels(
            self.read_states.values(),
            |id| self.channels.get(&id),
            |id| self.muted(id),
        )
    }

    /// The tracked channels whose newest message by someone else is `message`.
    pub fn channels_last_messaged(&self, message: MessageId) -> Vec<ChannelId> {
        self.read_states
            .values()
            .filter(|state| state.last_message == Some(message))
            .map(|state| state.channel)
            .collect()
    }

    /// Where the caller has read a channel up to: before every message when no read state is
    /// held.
    pub(super) fn last_read_of(&self, channel: ChannelId) -> MessageId {
        self.read_states
            .get(&channel)
            .map_or(BEFORE_EVERY_MESSAGE, |state| state.last_read)
    }

    /// Stores a read state the server sent for one channel, replacing what was held but for a
    /// position already further on, since a position only moves forward and this device may
    /// have read on before telling the server.
    pub fn put_read_state(&mut self, state: ReadState) {
        self.batch(|store| store.merge_read_state(state));
    }

    pub(super) fn merge_read_state(&mut self, mut state: ReadState) {
        if let Some(held) = self.read_states.get(&state.channel)
            && held.last_read > state.last_read
        {
            state.last_read = held.last_read;
        }
        self.store_read_state(state);
    }

    pub(super) fn store_read_state(&mut self, mut state: ReadState) {
        // Tags are among the unread, so a channel read to its newest message holds none.
        let read = state
            .last_message
            .is_none_or(|last| last <= state.last_read);
        if state.mentions > 0 && read {
            state.mentions = 0;
        }
        let channel = state.channel;
        self.read_states.insert(channel, state);
        self.touch(Topic::Read(channel));
        self.touch(Topic::Unread);
    }

    /// Records that the caller has read `channel` up to `message`, ahead of the server's
    /// `channelRead`, whose count of the tags left it then takes. A position only moves forward.
    pub fn set_last_read(&mut self, channel: ChannelId, message: MessageId) {
        self.batch(|store| {
            if let Some(state) = store.read_states.get(&channel)
                && message > state.last_read
            {
                let mut state = state.clone();
                state.last_read = message;
                store.counts_awaited.insert(channel, message);
                store.store_read_state(state);
            }
        });
    }

    /// Topic `Read(thread)`: how far the caller has read a thread, a position among its message
    /// ids, when a read brought it.
    pub fn thread_read(&self, thread: ChannelId) -> Option<MessageId> {
        self.thread_reads.get(&thread).copied()
    }

    /// Records that the caller has read `thread` up to `message`, ahead of the server's
    /// `channelRead`. A position only moves forward.
    pub fn set_thread_read(&mut self, thread: ChannelId, message: MessageId) {
        self.batch(|store| store.move_thread_read(thread, message));
    }

    pub(super) fn move_thread_read(&mut self, thread: ChannelId, position: MessageId) {
        if self
            .thread_reads
            .get(&thread)
            .is_none_or(|held| position > *held)
        {
            self.thread_reads.insert(thread, position);
            self.touch(Topic::Read(thread));
        }
    }

    /// Topic `Read(channel)`: whether the caller marked the channel or thread unread, on this
    /// device or another, and has neither opened it since nor posted in it. A list showing it
    /// leaves it unread meanwhile.
    pub fn unread_held(&self, channel: ChannelId) -> bool {
        self.unread_holds.contains(&channel)
    }

    /// Records that the caller marked a channel or thread unread, ahead of the server's
    /// `channelMarkedUnread` or from it: its position moves to `state.last_read`, back or
    /// forward, and it is held unread (`unread_held`). A thread keeps only the position.
    pub fn mark_unread(&mut self, state: ReadState) {
        self.batch(|store| store.put_unread_mark(state));
    }

    pub(super) fn put_unread_mark(&mut self, state: ReadState) {
        let channel = state.channel;
        self.unread_holds.insert(channel);
        let thread = self.thread_reads.contains_key(&channel)
            || self
                .channels
                .get(&channel)
                .is_some_and(|held| held.ty == ChannelType::Thread);
        if thread {
            self.thread_reads.insert(channel, state.last_read);
            self.touch(Topic::Read(channel));
        } else {
            self.store_read_state(state);
        }
    }

    /// Lets the lists showing a channel or thread mark it read again (`unread_held`).
    pub fn release_unread_hold(&mut self, channel: ChannelId) {
        self.batch(|store| store.let_go_of_unread_hold(channel));
    }

    pub(super) fn let_go_of_unread_hold(&mut self, channel: ChannelId) {
        if self.unread_holds.remove(&channel) {
            self.touch(Topic::Read(channel));
        }
    }

    /// Keeps read states current as messages arrive: someone else's message is the channel's
    /// newest, unless the caller blocked them, and the caller's own is read, as the server
    /// records it. A channel with no read state yet, one made since the caller's channels were
    /// last read, is unread from its start. A thread's position moves with the caller's own
    /// replies, as the server records it.
    pub(super) fn note_new_message(&mut self, message: &Message) {
        let channel = message.channel_id;
        let mine = Some(message.author) == self.my_user_id;
        if mine {
            self.let_go_of_unread_hold(channel);
        }
        let ty = self.channels.get(&channel).map(|held| held.ty);
        if ty == Some(ChannelType::Thread) && mine {
            self.move_thread_read(channel, message.id);
        }
        if ty.is_none() || ty == Some(ChannelType::Thread) {
            return;
        }
        let mut state = self
            .read_states
            .get(&channel)
            .cloned()
            .unwrap_or(ReadState {
                channel,
                last_read: BEFORE_EVERY_MESSAGE,
                last_message: None,
                mentions: 0,
            });
        if mine {
            if message.id > state.last_read {
                self.touch_record(Touched::Read(channel));
                state.last_read = message.id;
                self.counts_awaited.insert(channel, message.id);
                self.store_read_state(state);
            }
        } else if self.blocked.contains(&message.author) {
            // Someone the caller blocked never makes a channel unread for them.
        } else {
            // A tag counts once: a message the state already reckons with, as the stream's
            // replay of the last minute brings over a bootstrap that counted it, is not a new
            // tag.
            let newer = state.last_message.is_none_or(|last| message.id > last);
            if newer {
                let tagged = message.id > state.last_read && self.mentions_me(message);
                self.touch_record(Touched::Read(channel));
                state.last_message = Some(message.id);
                state.mentions += i32::from(tagged);
                self.store_read_state(state);
            }
        }
    }

    /// Puts a channel's read state right after `message`, past its position, was deleted or had
    /// its tags changed, from the window: `last_message` becomes the newest held message by
    /// someone else when the deleted one was it, and the tags are counted again from what is
    /// held past the position. Only when the window is at the latest and reaches the position,
    /// so that it holds every message that could count; otherwise the server's count stands,
    /// and the owner reads it again. A thread has no read state here.
    pub(super) fn recount_unread(&mut self, message: &Message, deleted: bool) {
        let channel = message.channel_id;
        let Some(state) = self.read_states.get(&channel) else {
            return;
        };
        if message.id <= state.last_read {
            return;
        }
        let Some(window) = self.windows.get(&channel) else {
            return;
        };
        let reaches = !window.has_older
            || window
                .ids
                .first()
                .is_some_and(|oldest| *oldest <= state.last_read);
        if !window.at_latest || !reaches {
            return;
        }
        let counts = |held: &Message| {
            Some(held.author) != self.my_user_id && !self.blocked.contains(&held.author)
        };
        let mut last_message = state.last_message;
        if deleted && last_message == Some(message.id) {
            last_message = window
                .ids
                .iter()
                .rev()
                .filter_map(|id| self.messages.get(id))
                .find(|held| counts(held))
                .map(|held| held.id);
        }
        let mentions = window
            .ids
            .iter()
            .filter(|id| **id > state.last_read)
            .filter_map(|id| self.messages.get(id))
            .filter(|held| counts(held) && self.mentions_me(held))
            .count();
        let mentions = i32::try_from(mentions).unwrap_or(i32::MAX);
        if last_message != state.last_message || mentions != state.mentions {
            let mut state = state.clone();
            state.last_message = last_message;
            state.mentions = mentions;
            self.touch_record(Touched::Read(channel));
            self.store_read_state(state);
        }
    }

    /// The channel of a message seen that tags the caller and is still unread, whether or not
    /// the message is held; `None` for any other.
    pub fn unread_tag_in(&self, message: MessageId) -> Option<ChannelId> {
        let channel = *self.unread_tags.get(&message)?;
        (message > self.last_read_of(channel)).then_some(channel)
    }

    /// Lets unread tags go past `UNREAD_TAGS_MAX`, down to `UNREAD_TAGS_AFTER_TRIM`: those read
    /// since, or in a channel no longer held, first, then the oldest.
    pub(super) fn trim_unread_tags(&mut self) {
        if self.unread_tags.len() <= UNREAD_TAGS_MAX {
            return;
        }
        let gone: Vec<MessageId> = self
            .unread_tags
            .iter()
            .filter(|(message, channel)| {
                !self.channels.contains_key(*channel) || self.unread_tag_in(**message).is_none()
            })
            .map(|(message, _)| *message)
            .collect();
        for message in gone {
            self.unread_tags.remove(&message);
        }
        while self.unread_tags.len() > UNREAD_TAGS_AFTER_TRIM {
            self.unread_tags.pop_oldest();
        }
    }

    /// Whether a message tags the caller, as the server decided its tags: by name, through a
    /// role they hold in its community, or as everyone.
    pub fn mentions_me(&self, message: &Message) -> bool {
        let Some(me) = self.my_user_id else {
            return false;
        };
        let held = self
            .channels
            .get(&message.channel_id)
            .and_then(|channel| channel.community)
            .and_then(|community| self.member_roles.get(&(community, me)))
            .map(Vec::as_slice);
        tags_me(&message.mentions, me, held)
    }

    // Notification levels

    /// Topic `Notifications`: how much of a channel the caller wants to be told of (a thread
    /// follows its parent): their setting for the channel, else for its category, else for its
    /// community, else every message of a DM or of a small community's channel and tags in a
    /// large one.
    pub fn notification_level(&self, channel: ChannelId) -> Levels {
        let place = self.governing(channel);
        let own = self
            .channel_levels
            .get(&place.map_or(channel, |place| place.id))
            .copied();
        let category = place
            .and_then(|place| place.parent_category)
            .and_then(|category| self.category_levels.get(&category))
            .copied();
        let community = place.and_then(|place| place.community);
        let community_level = community
            .and_then(|community| self.community_levels.get(&community))
            .copied();
        level_of(place, own, category, community_level, self.small(community))
    }

    /// Topic `Notifications`: the level a community's channels take when the caller has set
    /// nothing for them or their category or community: every message in a small community,
    /// tags in a large one.
    pub fn community_default_notification_level(
        &self,
        community: CommunityId,
    ) -> NotificationLevel {
        community_default_level(self.small(Some(community)))
    }

    /// Whether a community is small, by its record; one not held counts as large.
    fn small(&self, community: Option<CommunityId>) -> bool {
        community
            .and_then(|community| self.communities.get(&community))
            .is_some_and(|community| community.small)
    }

    /// Topic `Notifications`: the caller's setting for a community, if they made one.
    pub fn community_notification_level(
        &self,
        community: CommunityId,
    ) -> Option<NotificationLevel> {
        self.community_levels.get(&community).copied()
    }

    /// Topic `Notifications`: the caller's setting for a category, and what its channels without
    /// one of their own take without it: the community's, else the community's default.
    pub fn category_notification_level(
        &self,
        category: CategoryId,
        community: CommunityId,
    ) -> CategoryLevels {
        CategoryLevels {
            own: self.category_levels.get(&category).copied(),
            inherited: self
                .community_levels
                .get(&community)
                .copied()
                .unwrap_or_else(|| self.community_default_notification_level(community)),
        }
    }

    /// Replaces every notification setting held with `settings`, the complete list a bootstrap
    /// read.
    pub fn replace_notification_settings(&mut self, settings: Vec<NotificationSetting>) {
        self.batch(|store| {
            store.channel_levels.clear();
            store.community_levels.clear();
            store.category_levels.clear();
            for setting in settings {
                store.put_notification_setting(
                    setting.community,
                    setting.category,
                    setting.channel,
                    Some(setting.level),
                );
            }
            store.touch(Topic::Notifications);
        });
    }

    /// Holds the caller's `level` (`None` for none) for what the target names: the channel when
    /// given, else the category, else the community.
    pub(super) fn put_notification_setting(
        &mut self,
        community: Option<CommunityId>,
        category: Option<CategoryId>,
        channel: Option<ChannelId>,
        level: Option<NotificationLevel>,
    ) {
        fn put<K: std::hash::Hash + Eq>(
            levels: &mut std::collections::HashMap<K, NotificationLevel>,
            key: K,
            level: Option<NotificationLevel>,
        ) {
            match level {
                Some(level) => {
                    levels.insert(key, level);
                }
                None => {
                    levels.remove(&key);
                }
            }
        }
        match (channel, category, community) {
            (Some(channel), _, _) => put(&mut self.channel_levels, channel, level),
            (None, Some(category), _) => put(&mut self.category_levels, category, level),
            (None, None, Some(community)) => put(&mut self.community_levels, community, level),
            (None, None, None) => return,
        }
        self.touch(Topic::Notifications);
    }

    /// Whether a message should notify the caller: someone else's, not someone they blocked here
    /// or elsewhere, still unread, in a channel not muted, and at a level that asks for it or in
    /// a thread they follow.
    pub fn notifies(&self, message: &Message) -> bool {
        if Some(message.author) == self.my_user_id || self.silenced(message.author) {
            return false;
        }
        if !kind_notifies(message) {
            return false;
        }
        let place = self.place_of(message.channel_id);
        // A mute that ran out is gone already: the owner ends each by the clock
        // (`expire_mutes`).
        if self.muted(place) {
            return false;
        }
        let read = self
            .thread_reads
            .get(&message.channel_id)
            .or_else(|| self.read_states.get(&place).map(|state| &state.last_read));
        if read.is_some_and(|read| message.id <= *read) {
            return false;
        }
        if self.follows.contains(&message.channel_id) {
            return true;
        }
        match self.notification_level(message.channel_id).level {
            NotificationLevel::All => true,
            NotificationLevel::Tags => self.mentions_me(message),
            // As the TypeScript client reads it, only all and tags tell.
            NotificationLevel::Nothing | NotificationLevel::Unrecognized => false,
        }
    }

    /// Whether a message belongs to `view` of the caller's activity feed, as the server reads
    /// that view: someone else's, not someone they blocked, saying something of its own, in a
    /// channel not muted, and then by the view. `Notifying` is `notifies`.
    pub fn in_activity(&self, message: &Message, view: ActivityView) -> bool {
        if view == ActivityView::Notifying {
            return self.notifies(message);
        }
        if Some(message.author) == self.my_user_id
            || self.silenced(message.author)
            || !kind_notifies(message)
        {
            return false;
        }
        let channel = self.channels.get(&message.channel_id);
        // A thread whose parent channel is gone went with it, as the server reads the feed.
        if let Some(channel) = channel
            && channel.ty == ChannelType::Thread
            && channel
                .parent_channel
                .is_none_or(|parent| !self.channels.contains_key(&parent))
        {
            return false;
        }
        let place = self.place_of(message.channel_id);
        if self.muted(place) {
            return false;
        }
        match view {
            ActivityView::Notifying => self.notifies(message),
            ActivityView::All => true,
            ActivityView::Mentions => self.mentions_me(message),
            ActivityView::Dms => self
                .channels
                .get(&place)
                .is_some_and(|home| home.community.is_none()),
            ActivityView::Threads => self.follows.contains(&message.channel_id),
        }
    }

    /// The channel whose mute and read state govern a message's: a thread's parent, else its
    /// own channel.
    fn place_of(&self, channel: ChannelId) -> ChannelId {
        self.channels
            .get(&channel)
            .and_then(|held| held.parent_channel)
            .unwrap_or(channel)
    }

    // Mutes

    /// Topic `Mute(channel)`: the mute in force on the channel, by its own setting or else its
    /// category's, while it lasts, if any. A thread has none of its own; ask of its parent.
    pub fn mute(&self, channel: ChannelId) -> Option<MuteInForce> {
        if let Some(own) = self.mutes.get(&channel) {
            return own.muted.then_some(MuteInForce {
                until: own.until,
                category: None,
            });
        }
        let category = self.channels.get(&channel)?.parent_category?;
        let by_category = self.category_mutes.get(&category)?;
        Some(MuteInForce {
            until: by_category.until,
            category: Some(category),
        })
    }

    /// Topic `Mute(channel)`: the caller's own setting for the channel, a mute or kept unmuted
    /// while its category is muted, if they made one.
    pub fn own_mute(&self, channel: ChannelId) -> Option<&ChannelMute> {
        self.mutes.get(&channel)
    }

    /// Topic `CategoryMute(category)`: the caller's mute of the category while it lasts, if any.
    pub fn category_mute(&self, category: CategoryId) -> Option<&CategoryMute> {
        self.category_mutes.get(&category)
    }

    /// Whether `place` (a channel, not a thread) is muted for the caller, as `mute` says.
    fn muted(&self, place: ChannelId) -> bool {
        self.mute(place).is_some()
    }

    /// When the first timed mute ends, in milliseconds since the epoch; `None` with none.
    pub fn next_mute_end(&self) -> Option<i64> {
        self.mutes
            .values()
            .filter_map(|mute| mute.until)
            .chain(self.category_mutes.values().filter_map(|mute| mute.until))
            .map(|until| until.timestamp_millis())
            .min()
    }

    /// Replaces every mute held with `mutes` and `category_mutes`, the complete lists a
    /// bootstrap read.
    pub fn replace_mutes(&mut self, mutes: Vec<ChannelMute>, category_mutes: Vec<CategoryMute>) {
        self.batch(|store| {
            let held: Vec<ChannelId> = store.mutes.keys().copied().collect();
            for channel in held {
                store.remove_mute(channel);
            }
            let held: Vec<CategoryId> = store.category_mutes.keys().copied().collect();
            for category in held {
                store.remove_category_mute(category);
            }
            for mute in mutes {
                store.put_mute(mute);
            }
            for mute in category_mutes {
                store.put_category_mute(mute);
            }
        });
    }

    /// Ends the mutes whose time is up at `now` (milliseconds since the epoch).
    pub fn expire_mutes(&mut self, now: i64) {
        let ended = |until: Option<DateTime<Utc>>| {
            until.is_some_and(|until| until.timestamp_millis() <= now)
        };
        self.batch(|store| {
            let channels: Vec<ChannelId> = store
                .mutes
                .values()
                .filter(|mute| ended(mute.until))
                .map(|mute| mute.channel)
                .collect();
            for channel in channels {
                store.remove_mute(channel);
            }
            let categories: Vec<CategoryId> = store
                .category_mutes
                .values()
                .filter(|mute| ended(mute.until))
                .map(|mute| mute.category)
                .collect();
            for category in categories {
                store.remove_category_mute(category);
            }
        });
    }

    pub(super) fn put_mute(&mut self, mute: ChannelMute) {
        let channel = mute.channel;
        self.mutes.insert(channel, mute);
        self.touch(Topic::Mute(channel));
        self.touch(Topic::Unread);
    }

    pub(super) fn remove_mute(&mut self, channel: ChannelId) {
        if self.mutes.shift_remove(&channel).is_some() {
            self.touch(Topic::Mute(channel));
            self.touch(Topic::Unread);
        }
    }

    pub(super) fn put_category_mute(&mut self, mute: CategoryMute) {
        let category = mute.category;
        self.category_mutes.insert(category, mute);
        self.touch_category_mute(category);
    }

    pub(super) fn remove_category_mute(&mut self, category: CategoryId) {
        if self.category_mutes.shift_remove(&category).is_some() {
            self.touch_category_mute(category);
        }
    }

    /// Tells whatever shows a category's mute, or the mute of a channel in it, that it changed.
    fn touch_category_mute(&mut self, category: CategoryId) {
        self.touch(Topic::CategoryMute(category));
        let filed: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| channel.parent_category == Some(category))
            .map(|channel| channel.id)
            .collect();
        for channel in filed {
            self.touch(Topic::Mute(channel));
        }
        self.touch(Topic::Unread);
    }

    // Collapsed categories

    /// Topic `Collapse(category)`: whether the caller has the category collapsed.
    pub fn collapsed(&self, category: CategoryId) -> bool {
        self.collapsed.contains(&category)
    }

    /// Whether a channel stays in view under its collapsed category: while it is unread and not
    /// muted, or its call has someone in it. Reads topics `Read(channel)`, `Mute(channel)`, and
    /// `Voice(channel)`; `unread` covers the first two.
    pub fn shown_when_collapsed(&self, channel: ChannelId) -> bool {
        (self.unread(channel) && !self.muted(channel))
            || !self.channel_voice(channel).participants.is_empty()
    }

    /// Replaces every collapsed category held with `categories`, the complete list a bootstrap
    /// read, so one expanded while the stream was away does not stay folded.
    pub fn replace_collapsed(&mut self, categories: &[CategoryId]) {
        self.batch(|store| {
            let held: Vec<CategoryId> = store.collapsed.iter().copied().collect();
            for category in held {
                store.set_collapsed(category, false);
            }
            for category in categories {
                store.set_collapsed(*category, true);
            }
        });
    }

    pub(super) fn set_collapsed(&mut self, category: CategoryId, collapsed: bool) {
        if self.collapsed.contains(&category) == collapsed {
            return;
        }
        if collapsed {
            self.collapsed.insert(category);
        } else {
            self.collapsed.remove(&category);
        }
        self.touch(Topic::Collapse(category));
    }
}
