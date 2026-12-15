//! The caller's messages the server holds before posting them: held for their attachments'
//! previews, their uploads, or their channel's mana, and those scheduled for later.

use super::topic::Topic;
use super::{ONE_AT_A_TIME_KEPT_MAX, RecordStore};
use aspen_wire::held::{HeldMessage, HeldWaiting, ScheduledMessage};
use aspen_wire::{ChannelId, HeldMessageId, MessageId};
use serde::Serialize;

/// A held message of the caller's as their app shows it until it is posted: waiting, or dropped
/// with `failure` saying why, kept so they can send it again or let it go. A dropped first reply
/// whose thread went with it waits on the message the thread started from, `starts_thread_of`,
/// and is sent again as a reply that makes the thread anew.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldEntry {
    pub message: HeldMessage,
    pub failure: Option<String>,
    pub starts_thread_of: Option<MessageId>,
}

/// Where a held message is shown: its channel, or, for the first reply of a thread not made
/// yet, under the message the thread starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeldPlace {
    Channel(ChannelId),
    ThreadOf(MessageId),
}

impl HeldPlace {
    /// The topic of what is held there.
    pub fn topic(self) -> Topic {
        match self {
            HeldPlace::Channel(channel) => Topic::Held(channel),
            HeldPlace::ThreadOf(message) => Topic::HeldThreadOf(message),
        }
    }
}

impl HeldEntry {
    pub fn place(&self) -> HeldPlace {
        match self.starts_thread_of {
            None => HeldPlace::Channel(self.message.channel_id),
            Some(message) => HeldPlace::ThreadOf(message),
        }
    }
}

/// Whether a held message is shown where it will be posted, not yet sent, rather than waiting
/// above the message box: one sent while its files were still uploading, until they are there
/// and their previews made. Once it waits for its channel's mana it waits with the rest.
pub fn held_in_place(held: &HeldMessage) -> bool {
    match held.waiting {
        HeldWaiting::Uploads => true,
        HeldWaiting::Preview => held.awaited_uploads,
        // What it waits for unknown, it waits above the message box, where it can be let go.
        HeldWaiting::Mana | HeldWaiting::Scheduled | HeldWaiting::Unrecognized => false,
    }
}

impl RecordStore {
    // Held messages

    /// Topic `Held(channel)` or `HeldThreadOf(message)`: the caller's messages held where
    /// `place` is, in the order they were held.
    pub fn held_messages(&self, place: HeldPlace) -> Vec<&HeldEntry> {
        self.held_messages
            .values()
            .filter(|entry| entry.place() == place)
            .collect()
    }

    /// A held message's entry, when the store holds it.
    pub fn held_message(&self, id: HeldMessageId) -> Option<&HeldEntry> {
        self.held_messages.get(&id)
    }

    /// Keeps a message the server held, as a request's answer tells it, unless the stream told
    /// of it first: its record there is the newer, and one already posted or dropped is not
    /// brought back.
    pub fn put_held_message(&mut self, message: HeldMessage) {
        if self.settled_held.contains(&message.id) || self.held_messages.contains_key(&message.id) {
            return;
        }
        self.batch(|store| {
            let channel = message.channel_id;
            store.held_messages.insert(
                message.id,
                HeldEntry {
                    message,
                    failure: None,
                    starts_thread_of: None,
                },
            );
            store.touch(Topic::Held(channel));
        });
    }

    /// Replaces the held messages with those the server holds, keeping those it dropped, which
    /// only this app still shows.
    pub fn replace_held_messages(&mut self, messages: Vec<HeldMessage>) {
        self.batch(|store| {
            let waiting: Vec<HeldMessageId> = store
                .held_messages
                .iter()
                .filter(|(_, entry)| entry.failure.is_none())
                .map(|(id, _)| *id)
                .collect();
            for id in waiting {
                if let Some(entry) = store.held_messages.shift_remove(&id) {
                    store.touch(entry.place().topic());
                }
            }
            for message in messages {
                store.put_held_message(message);
            }
        });
    }

    /// Lets a dropped held message go, or one sent again.
    pub fn forget_held_message(&mut self, id: HeldMessageId) {
        self.batch(|store| {
            if let Some(entry) = store.held_messages.shift_remove(&id) {
                store.touch(entry.place().topic());
            }
        });
    }

    /// Notes that a held message was posted or dropped, which a read answering after must not
    /// bring back; reads answer within `TOUCH_MEMORY_MS`, long before a thousand more settle.
    pub(super) fn settle_held(&mut self, id: HeldMessageId) {
        self.settled_held.insert(id);
        while self.settled_held.len() > ONE_AT_A_TIME_KEPT_MAX {
            self.settled_held.shift_remove_index(0);
        }
    }

    /// The server changed a held message: what it waits for, or what it says.
    pub(super) fn held_message_changed(&mut self, held: HeldMessage) {
        if self.settled_held.contains(&held.id) {
            return;
        }
        let id = held.id;
        let (failure, starts_thread_of) =
            self.held_messages.get(&id).map_or((None, None), |entry| {
                (entry.failure.clone(), entry.starts_thread_of)
            });
        let entry = HeldEntry {
            message: held,
            failure,
            starts_thread_of,
        };
        let topic = entry.place().topic();
        self.held_messages.insert(id, entry);
        self.touch(topic);
    }

    /// The server posted, or the caller cancelled, a held or scheduled message; a posted one's
    /// message arrives by its own event.
    pub(super) fn held_message_settled(&mut self, id: HeldMessageId) {
        self.settle_held(id);
        self.forget_held_message(id);
        self.forget_scheduled_message(id);
    }

    /// The server dropped a held message, saying why in `detail`. A scheduled message dropped
    /// rather than kept failed: its author can no longer see where it would have gone.
    pub(super) fn held_message_failed(&mut self, id: HeldMessageId, detail: String) {
        self.settle_held(id);
        self.forget_scheduled_message(id);
        if let Some(entry) = self.held_messages.get_mut(&id) {
            entry.failure = Some(detail);
            let topic = entry.place().topic();
            self.touch(topic);
        }
    }

    /// A thread removed with the dropped first reply that made it leaves that reply waiting on
    /// the message it started from, to be sent again as a reply that makes the thread anew.
    pub(super) fn held_thread_removed(&mut self, thread: ChannelId, starter: MessageId) {
        let mut moved = false;
        for entry in self.held_messages.values_mut() {
            if entry.message.channel_id == thread && entry.starts_thread_of.is_none() {
                entry.starts_thread_of = Some(starter);
                moved = true;
            }
        }
        if moved {
            self.touch(Topic::Held(thread));
            self.touch(Topic::HeldThreadOf(starter));
        }
    }

    /// An edit of a message deleted, or an echo of it, waiting for its channel's mana went with
    /// it.
    pub(super) fn held_target_removed(&mut self, target: MessageId) {
        let gone: Vec<HeldMessageId> = self
            .held_messages
            .iter()
            .filter(|(_, entry)| entry.message.target == Some(target))
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            self.settle_held(id);
            self.forget_held_message(id);
        }
    }

    // Scheduled messages

    /// Topic `Scheduled(channel)`: the messages the caller scheduled for later in a channel, the
    /// soonest due first, those that failed and those waiting for the channel's mana among them.
    pub fn scheduled_messages(&self, channel: ChannelId) -> Vec<&ScheduledMessage> {
        let mut scheduled: Vec<&ScheduledMessage> = self
            .scheduled_messages
            .values()
            .filter(|scheduled| scheduled.channel_id == channel)
            .collect();
        scheduled.sort_by_key(|scheduled| (scheduled.send_at, scheduled.id));
        scheduled
    }

    pub fn scheduled_message(&self, id: HeldMessageId) -> Option<&ScheduledMessage> {
        self.scheduled_messages.get(&id)
    }

    /// Keeps a scheduled message as the stream told it, in place of what was held of it.
    pub(super) fn put_scheduled_message(&mut self, scheduled: ScheduledMessage) {
        let channel = scheduled.channel_id;
        let moved_from = self
            .scheduled_messages
            .insert(scheduled.id, scheduled)
            .map(|held| held.channel_id)
            .filter(|held| *held != channel);
        self.touch(Topic::Scheduled(channel));
        if let Some(from) = moved_from {
            self.touch(Topic::Scheduled(from));
        }
    }

    /// Keeps a scheduled message a request made, unless the stream told of it first: its record
    /// there is the newer, and one already posted or deleted is not brought back.
    pub fn fill_scheduled_message(&mut self, scheduled: ScheduledMessage) {
        if self.scheduled_messages.contains_key(&scheduled.id)
            || self.settled_held.contains(&scheduled.id)
        {
            return;
        }
        self.batch(|store| store.put_scheduled_message(scheduled));
    }

    /// Replaces the scheduled messages held with `scheduled`, the complete list a bootstrap read.
    pub fn replace_scheduled_messages(&mut self, scheduled: Vec<ScheduledMessage>) {
        self.batch(|store| {
            let held: Vec<HeldMessageId> = store.scheduled_messages.keys().copied().collect();
            for id in held {
                store.forget_scheduled_message(id);
            }
            for message in scheduled {
                store.put_scheduled_message(message);
            }
        });
    }

    /// Lets go of a scheduled message that was posted, deleted, or dropped.
    pub fn forget_scheduled_message(&mut self, id: HeldMessageId) {
        self.batch(|store| {
            if let Some(scheduled) = store.scheduled_messages.shift_remove(&id) {
                store.touch(Topic::Scheduled(scheduled.channel_id));
            }
        });
    }
}
