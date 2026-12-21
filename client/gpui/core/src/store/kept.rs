//! Records read one at a time and kept beside the messages: what links find, the messages
//! warnings are about, icons, the caller's saves, channels' pins, and the emoji the caller
//! reacts with most.

use super::topic::{Missing, Topic};
use super::{ONE_AT_A_TIME_KEPT_MAX, RecordStore};
use aspen_client_api::{Icon, LinkedMessage, LinkedState, ReviewedMessage, SavedMessage};
use aspen_wire::message_enum::Pin;
use aspen_wire::message_enum::server_event::PinEvent;
use aspen_wire::{ChannelId, CommunityId, IconId, MessageId, SavedMessageId};
use indexmap::IndexMap;
use serde::Serialize;

/// The emoji the caller reacts with most where they are, most used first, and whether they are
/// to be read again because the caller's own reactions have changed since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrequentEmojiEntry {
    pub emoji: Vec<String>,
    pub stale: bool,
}

impl RecordStore {
    // What links find

    /// Topic `Link(id)`: what the caller finds at a message another links to, once read.
    pub fn linked_message(&self, id: MessageId) -> Option<&LinkedMessage> {
        self.links.get(&id)
    }

    pub(super) fn put_links(&mut self, links: Vec<LinkedMessage>) {
        for link in links {
            let id = link.id;
            self.missing.shift_remove(&Missing::Link(id));
            self.links.insert(id, link);
            self.touch(Topic::Link(id));
        }
        let oldest_first: Vec<MessageId> = self.links.keys().copied().collect();
        for id in oldest_first {
            if self.links.len() <= ONE_AT_A_TIME_KEPT_MAX {
                break;
            }
            if !self.shown(&Topic::Link(id)) {
                self.links.shift_remove(&id);
                self.touch(Topic::Link(id));
            }
        }
    }

    /// A link that found `id` unavailable is read again once the message arrives, to say what
    /// the caller finds there now.
    pub(super) fn link_arrived(&mut self, id: MessageId) {
        if self
            .links
            .get(&id)
            .is_some_and(|link| link.state == LinkedState::Unavailable)
        {
            self.links.shift_remove(&id);
            self.touch(Topic::Link(id));
        }
    }

    /// A link that found `id` readable now finds it deleted.
    pub(super) fn link_deleted(&mut self, id: MessageId) {
        if let Some(link) = self.links.get_mut(&id)
            && link.state == LinkedState::Available
        {
            link.state = LinkedState::Deleted;
            self.touch(Topic::Link(id));
        }
    }

    /// A link that found `id` readable is forgotten with the message, to be read again, since
    /// without the message it would read as one to a message deleted.
    pub(super) fn link_evicted(&mut self, id: MessageId) {
        if self
            .links
            .get(&id)
            .is_some_and(|link| link.state == LinkedState::Available)
        {
            self.links.shift_remove(&id);
            self.touch(Topic::Link(id));
        }
    }

    /// Forgets every link that found its message unavailable, to be read again.
    pub(super) fn forget_unavailable_links(&mut self) {
        let unavailable: Vec<MessageId> = self
            .links
            .values()
            .filter(|link| link.state == LinkedState::Unavailable)
            .map(|link| link.id)
            .collect();
        for id in unavailable {
            self.links.shift_remove(&id);
            self.touch(Topic::Link(id));
        }
    }

    /// What links into a channel the caller lost found is no longer theirs to see.
    pub(super) fn links_lost(&mut self, channel: ChannelId) {
        let lost: Vec<MessageId> = self
            .links
            .values()
            .filter(|link| {
                link.state == LinkedState::Available
                    && self
                        .messages
                        .get(&link.id)
                        .is_some_and(|message| message.channel_id == channel)
            })
            .map(|link| link.id)
            .collect();
        for id in lost {
            if let Some(link) = self.links.get_mut(&id) {
                link.state = LinkedState::Unavailable;
            }
            self.touch(Topic::Link(id));
            self.remove_message(id);
        }
    }

    // The messages warnings are about

    /// Topic `Warned(id)`: a message a warning is about, as the warning shows it, once read.
    pub fn warned_message(&self, id: MessageId) -> Option<&ReviewedMessage> {
        self.warned.get(&id)
    }

    /// Keeps the messages warnings are about, letting the oldest go past
    /// `ONE_AT_A_TIME_KEPT_MAX`, but none shown, with the attachments they named.
    pub(super) fn put_warned(&mut self, warned: Vec<ReviewedMessage>) {
        for kept in warned {
            let id = kept.message.id;
            self.missing.shift_remove(&Missing::Warned(id));
            self.warned.insert(id, kept);
            self.touch(Topic::Warned(id));
        }
        let oldest_first: Vec<MessageId> = self.warned.keys().copied().collect();
        for id in oldest_first {
            if self.warned.len() <= ONE_AT_A_TIME_KEPT_MAX {
                break;
            }
            if !self.shown(&Topic::Warned(id))
                && let Some(kept) = self.warned.shift_remove(&id)
            {
                self.let_go_of_warned(kept);
                self.touch(Topic::Warned(id));
            }
        }
    }

    pub(super) fn let_go_of_warned(&mut self, kept: ReviewedMessage) {
        self.let_go.extend(kept.removed().iter().copied());
        self.let_go.extend(kept.message.attachments);
    }

    // Icons

    /// Topic `Icon(id)`.
    pub fn icon(&self, id: IconId) -> Option<&Icon> {
        self.icons.get(&id)
    }

    /// Keeps an icon read or uploaded by the caller, letting those put longest ago go past
    /// `ONE_AT_A_TIME_KEPT_MAX`, but none shown. Icons never change once confirmed.
    pub fn put_icon(&mut self, icon: Icon) {
        self.batch(|store| {
            let id = icon.id;
            store.icons.shift_remove(&id);
            store.icons.insert(id, icon);
            let oldest_first: Vec<IconId> = store.icons.keys().copied().collect();
            for held in oldest_first {
                if store.icons.len() <= ONE_AT_A_TIME_KEPT_MAX {
                    break;
                }
                if !store.shown(&Topic::Icon(held)) {
                    store.icons.shift_remove(&held);
                    store.touch(Topic::Icon(held));
                }
            }
            store.missing.shift_remove(&Missing::Icon(id));
            store.touch(Topic::Icon(id));
        });
    }

    // Saves

    /// Topic `Saved`: the caller's saved messages, newest save first.
    pub fn saves(&self) -> Vec<SavedMessage> {
        let mut saves: Vec<SavedMessage> = self
            .saved
            .iter()
            .map(|(message, id)| SavedMessage {
                id: *id,
                message: *message,
            })
            .collect();
        saves.sort_by_key(|save| std::cmp::Reverse(save.id));
        saves
    }

    /// Topic `SavedMessage(message)`: whether the caller saved the message.
    pub fn is_saved(&self, message: MessageId) -> bool {
        self.saved.contains_key(&message)
    }

    /// Replaces every save held with `saves`, the complete list a bootstrap read.
    pub fn replace_saves(&mut self, saves: &[SavedMessage]) {
        self.batch(|store| {
            let held: Vec<MessageId> = store.saved.keys().copied().collect();
            for message in held {
                store.set_saved(message, None);
            }
            for save in saves {
                store.set_saved(save.message, Some(save.id));
            }
        });
    }

    /// Records the caller's save of `message` as `id`, or, with `None`, that it is not saved.
    pub(super) fn set_saved(&mut self, message: MessageId, id: Option<SavedMessageId>) {
        let unchanged = match id {
            None => self.saved.shift_remove(&message).is_none(),
            Some(id) => self.saved.get(&message) == Some(&id),
        };
        if unchanged {
            return;
        }
        if let Some(id) = id {
            self.saved.insert(message, id);
        }
        self.touch(Topic::Saved);
        self.touch(Topic::SavedMessage(message));
    }

    // Pins

    /// Topic `Pins(channel)`: a channel's pinned messages in their order, or `None` until read.
    pub fn pins(&self, channel: ChannelId) -> Option<Vec<&Pin>> {
        let pins = self.pins.get(&channel)?;
        let mut pins: Vec<&Pin> = pins.values().collect();
        pins.sort_by_key(|pin| (pin.sort_index, pin.message_id));
        Some(pins)
    }

    /// Installs a channel's pins as read, replacing what was held.
    pub fn set_pins(&mut self, channel: ChannelId, pins: Vec<Pin>) {
        self.batch(|store| {
            store.pins.insert(
                channel,
                pins.into_iter().map(|p| (p.message_id, p)).collect(),
            );
            store.touch(Topic::Pins(channel));
        });
    }

    pub(super) fn apply_pin(&mut self, event: PinEvent) {
        match event {
            PinEvent::Create(pin) => {
                // A pin names only its message; it is placed in that message's channel, when the
                // message and the channel's pins are both held. A message not held (an old one,
                // outside every window) may be in any channel, so every list held may now lack
                // a pin: all are dropped, to be read again where shown.
                let Some(channel) = self
                    .messages
                    .get(&pin.message_id)
                    .map(|message| message.channel_id)
                else {
                    for channel in std::mem::take(&mut self.pins).into_keys() {
                        self.touch(Topic::Pins(channel));
                    }
                    return;
                };
                if let Some(pins) = self.pins.get_mut(&channel) {
                    pins.insert(pin.message_id, pin);
                    self.touch(Topic::Pins(channel));
                }
            }
            PinEvent::Update { .. } => {
                // The server moves no pin in place: pinning again unpins and pins anew.
            }
            PinEvent::Delete { message_id } => {
                let unpinned: Vec<ChannelId> = self
                    .pins
                    .iter_mut()
                    .filter_map(|(channel, pins)| pins.shift_remove(&message_id).map(|_| *channel))
                    .collect();
                for channel in unpinned {
                    self.touch(Topic::Pins(channel));
                }
            }
        }
    }

    // The emoji the caller reacts with most

    /// Topic `FrequentEmoji(community)`: the emoji the caller reacts with most where they are,
    /// in `community` or (`None`) a DM; `None` until read.
    pub fn frequent_emoji(&self, community: Option<CommunityId>) -> Option<&FrequentEmojiEntry> {
        self.frequent_emoji.get(&community)
    }

    /// How many times the caller's own reactions have changed, or may have (a bootstrap, which
    /// follows whatever the stream missed); a read notes it as it starts.
    pub fn reaction_changes(&self) -> u64 {
        self.reaction_changes
    }

    /// Installs the emoji the caller reacts with most in `community` (`None`: a DM), as read by a
    /// request started when `reaction_changes` was `as_of`. A reaction that came or went while
    /// it was answered may not be counted in it, so it is kept to show but read again.
    pub fn set_frequent_emoji(
        &mut self,
        community: Option<CommunityId>,
        emoji: Vec<String>,
        as_of: u64,
    ) {
        self.batch(|store| {
            let stale = as_of != store.reaction_changes;
            store
                .frequent_emoji
                .insert(community, FrequentEmojiEntry { emoji, stale });
            store.touch(Topic::FrequentEmoji(community));
        });
    }

    /// Marks every list of the caller's most used emoji to be read again, keeping it to show
    /// meanwhile: the server counts them from the caller's reactions, one of which has just come
    /// or gone, on this device or another, or may have while the stream was away.
    pub(super) fn stale_frequent_emoji(&mut self) {
        self.reaction_changes += 1;
        let fresh: Vec<Option<CommunityId>> = self
            .frequent_emoji
            .iter_mut()
            .filter(|(_, entry)| !entry.stale)
            .map(|(community, entry)| {
                entry.stale = true;
                *community
            })
            .collect();
        for community in fresh {
            self.touch(Topic::FrequentEmoji(community));
        }
    }
}

/// The pins held of each channel, by message.
pub(super) type Pins = IndexMap<MessageId, Pin>;
