//! Where a message, channel, DM, or thread is, for lists that show what was said out of its
//! channel (`place.ts` in the TypeScript client): saved messages, the activity feed, a
//! channel's pins, and search's results.

use crate::i18n::tr;
use crate::route::Destination;
use crate::store::RecordStore;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId};

/// Where a channel, DM, or thread is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlace {
    /// The channel that governs it (a thread's parent), once the store holds it.
    pub place: Option<ChannelId>,
    /// The thread, when it is one.
    pub thread: Option<ChannelId>,
    /// The community its links are built on; `None` for a DM, or while its channel is not held.
    pub community: Option<CommunityId>,
    /// The line naming the place, empty while its channel is not held, and naming `domain` when
    /// it is on another deployment than the home.
    pub line: String,
}

/// Where `channel` is, as the store holds it; the caller reads what it lacks
/// (`Sync::ensure_channel`).
pub fn channel_place(
    store: &RecordStore,
    channel: ChannelId,
    domain: Option<&str>,
) -> ChannelPlace {
    let held = store.channel(channel);
    let parent = held
        .and_then(|held| held.parent_channel)
        .and_then(|parent| store.channel(parent));
    let thread = held.filter(|held| held.parent_channel.is_some());
    let place = if thread.is_some() { parent } else { held };
    let community_name = |community: Option<CommunityId>| {
        community
            .and_then(|community| store.community(community))
            .map(|community| community.name.clone())
            .unwrap_or_default()
    };
    let line = match place {
        None => String::new(),
        Some(place) => match place.ty {
            ChannelType::Dm => tr::search::in_dm(),
            ChannelType::GroupDm => tr::search::in_group_dm(),
            ChannelType::Text
            | ChannelType::Voice
            | ChannelType::Thread
            | ChannelType::Plugin
            | ChannelType::Unrecognized => {
                let community = community_name(place.community);
                if thread.is_some() {
                    tr::search::in_thread(&place.name, community)
                } else {
                    tr::search::in_channel(&place.name, community)
                }
            }
        },
    };
    let line = match domain {
        Some(domain) if !line.is_empty() => format!("{line} · {}", tr::search::on_domain(domain)),
        _ => line,
    };
    ChannelPlace {
        place: place.map(|place| place.id),
        thread: thread.map(|thread| thread.id),
        community: place.and_then(|place| place.community),
        line,
    }
}

impl ChannelPlace {
    /// Where going to `message`, said here, leads: into its thread beside the thread's parent
    /// for a reply, else to the message in its channel.
    pub fn destination_of(&self, message: &Message) -> Destination {
        self.destination(message.channel_id, Some(message.id))
    }

    /// Where going to the place leads: the thread beside its parent, else `channel` (around
    /// `message`, when given).
    pub fn destination(&self, channel: ChannelId, message: Option<MessageId>) -> Destination {
        match (self.thread, self.place) {
            (Some(thread), Some(parent)) => Destination::Channel {
                community: self.community,
                channel: parent,
                message: None,
                thread: Some(thread),
            },
            _ => Destination::Channel {
                community: self.community,
                channel,
                message,
                thread: None,
            },
        }
    }
}
