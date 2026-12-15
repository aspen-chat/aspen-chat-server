//! What the caller is told of, and what counts as unread, decided from the records the store
//! holds. The store reads its own state and asks these to decide.

use aspen_client_api::ReadState;
use aspen_wire::channel::ChannelType;
use aspen_wire::mention::Mentions;
use aspen_wire::message_enum::{Channel, Message};
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::{ChannelId, CommunityId, MessageId, RoleId, UserId};
use serde::{Deserialize, Serialize};

/// Where something unread is: one of the caller's communities, or their DMs together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnreadPlace {
    Community(CommunityId),
    Dms,
}

impl UnreadPlace {
    /// Where a channel's tags count: the DMs for a DM, else its community. A thread of a DM is
    /// neither's.
    fn of_tags(channel: &Channel) -> Option<UnreadPlace> {
        if is_dm(channel) {
            Some(UnreadPlace::Dms)
        } else {
            channel.community.map(UnreadPlace::Community)
        }
    }
}

/// Whether a channel is a DM or group DM.
pub fn is_dm(channel: &Channel) -> bool {
    match channel.ty {
        ChannelType::Dm | ChannelType::GroupDm => true,
        ChannelType::Text
        | ChannelType::Voice
        | ChannelType::Thread
        | ChannelType::Plugin
        | ChannelType::Unrecognized => false,
    }
}

/// Whether a read state holds a message by someone else not yet read.
pub fn is_unread(state: Option<&ReadState>) -> bool {
    state.is_some_and(|state| {
        state
            .last_message
            .is_some_and(|last| last > state.last_read)
    })
}

/// The unread tags of the caller across a community's channels, or across their DMs.
pub fn place_mentions<'a>(
    place: UnreadPlace,
    read_states: impl IntoIterator<Item = &'a ReadState>,
    channel: impl Fn(ChannelId) -> Option<&'a Channel>,
) -> i64 {
    read_states
        .into_iter()
        .filter(|state| channel(state.channel).and_then(UnreadPlace::of_tags) == Some(place))
        .map(|state| i64::from(state.mentions))
        .sum()
}

/// The level a channel notifies at, its own setting, and the level it would take without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Levels {
    pub level: NotificationLevel,
    pub own: Option<NotificationLevel>,
    pub inherited: NotificationLevel,
}

/// The level a channel notifies at, given the channel whose setting governs it (a thread's
/// parent), its own setting, its category's, its community's, and whether its community is
/// `small`: the channel's, else the category's, else the community's, else every message of a
/// DM or of a small community's channel, and tags in a large community.
pub fn level_of(
    place: Option<&Channel>,
    own: Option<NotificationLevel>,
    category: Option<NotificationLevel>,
    community: Option<NotificationLevel>,
    small: bool,
) -> Levels {
    let fallback = if place.is_some_and(is_dm) {
        NotificationLevel::All
    } else {
        community_default_level(small)
    };
    let inherited = category.or(community).unwrap_or(fallback);
    Levels {
        level: own.unwrap_or(inherited),
        own,
        inherited,
    }
}

/// The level of a community's channels with no setting: every message in a small community,
/// tags in a large one, where every message would be too many (the server's
/// `notification_setting::default_level`).
pub fn community_default_level(small: bool) -> NotificationLevel {
    if small {
        NotificationLevel::All
    } else {
        NotificationLevel::Tags
    }
}

/// Whether a message is one that may notify at all, by its kind. The deployment says
/// (`Message.notifies`, the server's `MessageKind::notifies`), and a record from a version that
/// does not decodes it as `false`: the kind's own answer then decides, the same list the server
/// keeps, so the two agree for every kind this build knows.
pub fn kind_notifies(message: &Message) -> bool {
    message.notifies || message.kind.notifies()
}

/// Whether a message's tags name `me`: by name, through one of the roles `held` in its
/// community, or as everyone.
pub fn tags_me(tags: &Mentions, me: UserId, held: Option<&[RoleId]>) -> bool {
    if tags.everyone || tags.users.contains(&me) {
        return true;
    }
    held.is_some_and(|held| tags.roles.iter().any(|role| held.contains(role)))
}

/// Which messages a read of the activity feed is of. `Notifying` is what tells the caller of
/// itself, by their notification levels and the threads they follow; the others read whatever
/// their levels: everything said where they read, what tags them, their DMs, and replies in the
/// threads they follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityView {
    Notifying,
    All,
    Mentions,
    Dms,
    Threads,
}

/// An unread channel or DM: where it is, and its newest message by someone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreadChannel {
    pub channel: ChannelId,
    /// `None` for a DM.
    pub community: Option<CommunityId>,
    pub last_message: MessageId,
}

/// The tracked channels and DMs with something unread, never muted ones, newest message first.
pub fn unread_channels<'a>(
    read_states: impl IntoIterator<Item = &'a ReadState>,
    channel: impl Fn(ChannelId) -> Option<&'a Channel>,
    muted: impl Fn(ChannelId) -> bool,
) -> Vec<UnreadChannel> {
    let mut unread: Vec<UnreadChannel> = read_states
        .into_iter()
        .filter_map(|state| {
            let held = channel(state.channel)?;
            let last_message = state.last_message.filter(|last| *last > state.last_read)?;
            (!muted(state.channel)).then_some(UnreadChannel {
                channel: state.channel,
                community: held.community,
                last_message,
            })
        })
        .collect();
    unread.sort_by_key(|unread| std::cmp::Reverse(unread.last_message));
    unread
}

/// The communities with an unread channel, and [`UnreadPlace::Dms`] when a DM is unread. A
/// muted channel counts for neither.
pub fn unread_places<'a>(
    read_states: impl IntoIterator<Item = &'a ReadState>,
    channel: impl Fn(ChannelId) -> Option<&'a Channel>,
    muted: impl Fn(ChannelId) -> bool,
) -> Vec<UnreadPlace> {
    let mut places = Vec::new();
    for state in read_states {
        if let Some(held) = channel(state.channel)
            && !muted(state.channel)
            && is_unread(Some(state))
        {
            let place = match held.community {
                Some(community) => UnreadPlace::Community(community),
                None => UnreadPlace::Dms,
            };
            if !places.contains(&place) {
                places.push(place);
            }
        }
    }
    places
}
