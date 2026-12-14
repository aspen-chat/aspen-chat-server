//! What only a live connection tells, and the store forgets once it is gone: people's
//! presence, the caller's chosen presence, who is typing, channels' mana, and how many are
//! online in a channel.

use super::topic::{Topic, Touched};
use super::{MANA_KEPT, RecordStore};
use crate::mana::ChannelMana;
use aspen_wire::user::{PresenceOverride, UserOnlineStatus, UserStatusRecord};
use aspen_wire::{ChannelId, UserId};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// What the caller chose to show of their presence in place of what their connections say;
/// `until` is `None` for one that lasts until they change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChosenPresence {
    pub presence_override: PresenceOverride,
    pub until: Option<DateTime<Utc>>,
}

impl RecordStore {
    // Presence

    /// Topic `Presence`: what the caller chose to show of their presence in place of what their
    /// connections say, while it lasts, if anything.
    pub fn chosen_presence(&self) -> Option<ChosenPresence> {
        self.chosen_presence
    }

    /// Topic `Presence`: whether the caller is in do not disturb, which keeps every
    /// notification, ring, and unread mark from them.
    pub fn do_not_disturb(&self) -> bool {
        self.chosen_presence
            .is_some_and(|chosen| chosen.presence_override == PresenceOverride::DoNotDisturb)
    }

    /// When the caller's timed presence override ends, in milliseconds since the epoch; `None`
    /// with none.
    pub fn chosen_presence_end(&self) -> Option<i64> {
        self.chosen_presence
            .and_then(|chosen| chosen.until)
            .map(|until| until.timestamp_millis())
    }

    /// Holds what the caller chose to show of their presence, as the server says it, or nothing.
    pub fn set_chosen_presence(&mut self, chosen: Option<ChosenPresence>) {
        self.batch(|store| store.put_chosen_presence(chosen));
    }

    /// Ends the caller's presence override if its time is up at `now` (milliseconds since the
    /// epoch, by the server's clock), and answers whether it did. Their own status is left as it
    /// was shown until a read says what their connections make it, since nothing here knows
    /// whether they are active.
    pub fn expire_chosen_presence(&mut self, now: i64) -> bool {
        if self.chosen_presence_end().is_none_or(|end| end > now) {
            return false;
        }
        self.batch(|store| {
            store.chosen_presence = None;
            store.touch(Topic::Presence);
        });
        true
    }

    /// Holds `chosen`, and shows the caller's own status by it at once rather than at the next
    /// presence read: the caller, connected here, is what they chose, or online.
    pub(super) fn put_chosen_presence(&mut self, chosen: Option<ChosenPresence>) {
        self.chosen_presence = chosen;
        self.touch(Topic::Presence);
        let Some(me) = self.me() else {
            return;
        };
        let status = chosen.map_or(UserOnlineStatus::Online, |chosen| {
            chosen.presence_override.into()
        });
        if me.online_status != status {
            let mut me = me.clone();
            me.online_status = status;
            self.touch_record(Touched::User(me.id));
            self.put_user(me);
        }
    }

    /// The presence of users, as `GET /users/statuses` answered a read sent at `since`. The read
    /// leaves alone anyone the stream changed since it began, the caller's own chosen status
    /// among them.
    pub fn apply_statuses(&mut self, statuses: &[UserStatusRecord], since: Option<i64>) {
        self.batch(|store| store.set_statuses(statuses, since, false));
    }

    /// The presence of watched users, as a `presence` frame of the event stream told it.
    pub fn note_statuses(&mut self, statuses: &[UserStatusRecord]) {
        self.batch(|store| store.set_statuses(statuses, None, true));
    }

    fn set_statuses(&mut self, statuses: &[UserStatusRecord], since: Option<i64>, told: bool) {
        for status in statuses {
            let Some(user) = self.users.get(&status.id) else {
                continue;
            };
            if !self.fresh(Touched::User(status.id), since) {
                continue;
            }
            let changed = user.online_status != status.online_status;
            if told {
                self.touch_record(Touched::User(status.id));
            }
            if changed && let Some(user) = self.users.get(&status.id) {
                let mut user = user.clone();
                user.online_status = status.online_status;
                self.put_user(user);
            }
        }
    }

    // Typing

    /// Topic `Typing(channel)`: who is typing in the channel, in the order they began, leaving
    /// out the caller and anyone they block on any deployment (`silenced`).
    pub fn typers(&self, channel: ChannelId) -> Vec<UserId> {
        self.typing
            .get(&channel)
            .into_iter()
            .flat_map(IndexMap::keys)
            .copied()
            .filter(|user| Some(*user) != self.my_user_id && !self.silenced(*user))
            .collect()
    }

    /// Notes that someone is typing in a channel until `until` (by the store's clock), keeping
    /// their place among those already typing, or, with `None`, that they stopped.
    pub fn note_typing(&mut self, channel: ChannelId, user: UserId, until: Option<i64>) {
        self.batch(|store| store.put_typing(channel, user, until));
    }

    pub(super) fn put_typing(&mut self, channel: ChannelId, user: UserId, until: Option<i64>) {
        match until {
            None => {
                let Some(typing) = self.typing.get_mut(&channel) else {
                    return;
                };
                if typing.shift_remove(&user).is_none() {
                    return;
                }
                if typing.is_empty() {
                    self.typing.shift_remove(&channel);
                }
            }
            Some(until) => {
                self.typing.entry(channel).or_default().insert(user, until);
            }
        }
        self.touch(Topic::Typing(channel));
    }

    /// Lets go of everyone whose typing ran out by `now`; answers when the next of those still
    /// typing runs out, or `None` when nobody is.
    pub fn expire_typing(&mut self, now: i64) -> Option<i64> {
        self.batch(|store| {
            let mut next: Option<i64> = None;
            let mut ended = Vec::new();
            for (channel, typing) in &mut store.typing {
                let before = typing.len();
                typing.retain(|_, until| {
                    if *until <= now {
                        return false;
                    }
                    next = Some(next.map_or(*until, |next| next.min(*until)));
                    true
                });
                if typing.len() != before {
                    ended.push(*channel);
                }
            }
            store.typing.retain(|_, typing| !typing.is_empty());
            for channel in ended {
                store.touch(Topic::Typing(channel));
            }
            next
        })
    }

    /// Forgets who is typing anywhere, once the connection that told of it is gone.
    pub fn forget_typing(&mut self) {
        self.batch(|store| {
            for channel in std::mem::take(&mut store.typing).into_keys() {
                store.touch(Topic::Typing(channel));
            }
        });
    }

    // Mana

    /// Topic `Mana(channel)`: the channel's mana as last told, or `None` while it is full or was
    /// never told of.
    pub fn mana(&self, channel: ChannelId) -> Option<&ChannelMana> {
        let now = (self.now)();
        self.mana
            .get(&channel)
            .filter(|mana| mana.full_at().is_none_or(|full| full > now))
    }

    /// Notes a channel's mana as the server told it. Frames come from whichever API server last
    /// spent or saw the channel's mana, and one from another server may arrive after a later
    /// one, so a frame older than the one held (by its `server_at`) is dropped. The channels
    /// told of longest ago go past `MANA_KEPT`.
    pub fn note_mana(&mut self, channel: ChannelId, mana: ChannelMana) {
        if self
            .mana
            .get(&channel)
            .is_some_and(|held| mana.server_at < held.server_at)
        {
            return;
        }
        self.batch(|store| {
            store.mana.shift_remove(&channel);
            store.mana.insert(channel, mana);
            while store.mana.len() > MANA_KEPT {
                if let Some((oldest, _)) = store.mana.shift_remove_index(0) {
                    store.touch(Topic::Mana(oldest));
                }
            }
            store.touch(Topic::Mana(channel));
        });
    }

    /// Forgets every channel's mana, once the connection that told of it is gone.
    pub fn forget_mana(&mut self) {
        self.batch(|store| {
            for channel in std::mem::take(&mut store.mana).into_keys() {
                store.touch(Topic::Mana(channel));
            }
        });
    }

    // How many are online in a channel

    /// Topic `ChannelOnline(channel)`: how many people who may view the channel are online, or
    /// `None` until read.
    pub fn channel_online(&self, channel: ChannelId) -> Option<u32> {
        self.channel_online.get(&channel).copied()
    }

    /// Installs a channel's online count as read by a request sent at `since`, unless the stream
    /// told a count after that, which is newer.
    pub fn set_channel_online(&mut self, channel: ChannelId, online: u32, since: i64) {
        if self
            .channel_online_told_at
            .get(&channel)
            .is_some_and(|told| *told > since)
        {
            return;
        }
        self.install_channel_online(channel, online);
    }

    /// Installs a channel's online count as the stream told it at `at`, by the store's clock.
    pub fn note_channel_online(&mut self, channel: ChannelId, online: u32, at: i64) {
        self.channel_online_told_at.insert(channel, at);
        self.install_channel_online(channel, online);
    }

    fn install_channel_online(&mut self, channel: ChannelId, online: u32) {
        if self.channel_online.get(&channel) == Some(&online) {
            return;
        }
        self.batch(|store| {
            store.channel_online.insert(channel, online);
            store.touch(Topic::ChannelOnline(channel));
        });
    }
}
