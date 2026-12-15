//! What a view of the store follows: a [`Topic`] names one thing it shows, and a write tells
//! which topics it touched, so only the views showing those draw again.

use aspen_wire::{
    AttachmentId, BulkBanId, CategoryId, ChannelId, CommunityId, IconId, MessageId, PollId, UserId,
    VoiceSessionId,
};
use serde::{Deserialize, Serialize};

/// One thing a view shows. In JSON a topic of the store as a whole is its name (`"communities"`)
/// and one of a record names it by id (`{"messages": "<channel id>"}`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Topic {
    /// The calling user's own record.
    Me,
    /// The communities the caller belongs to, in their order.
    Communities,
    /// The caller's DMs and group DMs, the most recently active first.
    Dms,
    /// Everyone the caller shares a community with, as far as the members read so far show:
    /// whom they may start a DM with.
    People,
    /// Which communities and DMs hold something unread, and their unread tags.
    Unread,
    /// The caller's notification levels.
    Notifications,
    /// Who is silenced: blocked here or on another deployment the caller uses.
    Silenced,
    /// Everyone the caller has blocked.
    Blocks,
    /// What the caller may do across the deployment.
    Admin,
    /// How many report cases await review.
    Reports,
    /// The caller's email address and what they receive there, which changed.
    Email,
    /// What the caller's security settings show, which changed.
    Security,
    /// The bots the caller owns.
    Bots,
    /// What the caller chose to show of their presence.
    Presence,
    /// The calls ringing the caller.
    Rings,
    /// The caller's saved messages.
    Saved,
    /// The plugins the deployment runs.
    Plugins,
    /// The session's uploads (`Sync::uploads`), which the store does not hold.
    Uploads,
    Community(CommunityId),
    Channel(ChannelId),
    Category(CategoryId),
    User(UserId),
    Message(MessageId),
    Attachment(AttachmentId),
    /// A community's channels, threads excepted.
    Channels(CommunityId),
    Categories(CommunityId),
    /// A community's member sample, as ids and as records.
    Members(CommunityId),
    /// The loaded window of a channel's history, or a thread's.
    Messages(ChannelId),
    /// Who reacted to a message with what.
    Reactions(MessageId),
    /// One poll with its tally, and the caller's own votes on it.
    Poll(PollId),
    Icon(IconId),
    /// The call on a voice channel and who is in it.
    Voice(ChannelId),
    /// A community's invites, once loaded.
    Invites(CommunityId),
    /// One invite, by its code.
    Invite(String),
    /// A community's roles, and which of them each member holds.
    Roles(CommunityId),
    /// The nicknames members chose in a community.
    Nicknames(CommunityId),
    /// One channel's overrides.
    ChannelOverrides(ChannelId),
    /// One category's overrides.
    CategoryOverrides(CategoryId),
    /// What the caller may do across a community.
    Access(CommunityId),
    /// What the caller may do in one channel.
    ChannelAccess(ChannelId),
    /// A channel's pinned messages, once loaded.
    Pins(ChannelId),
    /// The caller's messages in a channel held for their attachments' previews.
    Held(ChannelId),
    /// The caller's held first reply of a thread not made yet, by the message it starts from.
    HeldThreadOf(MessageId),
    /// The messages the caller scheduled for later in a channel.
    Scheduled(ChannelId),
    /// One bulk ban the caller asked for, as far as its job has come.
    BulkBan(BulkBanId),
    /// The commands of the bots that can see a channel, once loaded.
    Commands(ChannelId),
    /// What plugins say about a message.
    Annotations(MessageId),
    /// What plugins say about a person, once loaded.
    UserAnnotations(UserId),
    /// A community's use of each plugin, once loaded.
    CommunityPlugins(CommunityId),
    /// A community's own emoji.
    Emoji(CommunityId),
    /// A community's standing bans, once loaded.
    Bans(CommunityId),
    /// A community's standing server mutes, once loaded.
    VoiceMutes(CommunityId),
    /// Whether one person's ban stands in a community.
    Ban(CommunityId, UserId),
    /// Whether a moderator's mute of one person stands in a community.
    VoiceMute(CommunityId, UserId),
    /// What the caller finds at a message another links to.
    Link(MessageId),
    /// A message a warning is about, as the warning shows it.
    Warned(MessageId),
    /// How far the caller has read a channel or thread, and whether it is held unread.
    Read(ChannelId),
    /// The mute in force on a channel, its own or its category's.
    Mute(ChannelId),
    /// The caller's mute of a category.
    CategoryMute(CategoryId),
    /// Whether the caller has a category collapsed.
    Collapse(CategoryId),
    /// Whether the caller has blocked someone.
    Block(UserId),
    /// Whether the caller follows a thread.
    Follow(ChannelId),
    /// Whether the caller saved a message.
    SavedMessage(MessageId),
    /// Who is typing in a channel.
    Typing(ChannelId),
    /// A channel's mana as last told.
    Mana(ChannelId),
    /// The emoji the caller reacts with most in a community, or (`None`) in a DM.
    FrequentEmoji(Option<CommunityId>),
    /// How many people who may view a channel are online.
    ChannelOnline(ChannelId),
    /// One of the caller's preferences, by its key: the account's or this install's. Told by
    /// the sync, which holds them apart from the store.
    Preference(String),
}

/// A record fetched on demand whose absence the server can tell, so that whatever waits for it
/// stops waiting. It is told on its record's own topic ([`Missing::topic`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "id")]
pub enum Missing {
    User(UserId),
    Icon(IconId),
    Poll(PollId),
    Attachment(AttachmentId),
    Channel(ChannelId),
    Message(MessageId),
    /// The message a warning is about, which its read did not bring.
    Warned(MessageId),
    /// What a link to a message finds, which the read of the message linking to it did not
    /// bring, or which that message, gone or not the caller's to read, could not.
    Link(MessageId),
}

impl Missing {
    /// The topic its record would come on.
    pub fn topic(self) -> Topic {
        match self {
            Missing::User(id) => Topic::User(id),
            Missing::Icon(id) => Topic::Icon(id),
            Missing::Poll(id) => Topic::Poll(id),
            Missing::Attachment(id) => Topic::Attachment(id),
            Missing::Channel(id) => Topic::Channel(id),
            Missing::Message(id) => Topic::Message(id),
            Missing::Warned(id) => Topic::Warned(id),
            Missing::Link(id) => Topic::Link(id),
        }
    }
}

/// A record whose last change by an event the store remembers, to judge a read that lands after
/// it (`RecordStore::fresh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Touched {
    Message(MessageId),
    User(UserId),
    Channel(ChannelId),
    Community(CommunityId),
    Category(CategoryId),
    Reactions(MessageId),
    /// One member's roles and nickname in a community.
    Member(CommunityId, UserId),
    /// A channel's read state.
    Read(ChannelId),
    /// A poll, and the caller's votes and write-ins on it.
    Poll(PollId),
    /// A call: the session, who is in it, and whom it rings.
    Voice(VoiceSessionId),
}
