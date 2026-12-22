//! The client's cache of server records, normalized by type and id.
//!
//! Every record the UI renders comes from here. REST reads are installed into it and server
//! events are applied to it as JSON Merge Patches (each record's `merge`), so a record has one
//! representation whether it arrived by bootstrap, by a sideloaded read, or by the event stream.
//! Nothing here does I/O: what reads the server decides what to fetch and when, and the store
//! only holds the results.
//!
//! Reads are organised around [`Topic`]s. A write touches the topics whose answers it changed,
//! and the owner takes them with [`RecordStore::take_changes`] after each write to tell the views
//! showing them. Writes nest in [`RecordStore::batch`]: what a write lets go of once it is whole
//! (attachments no record names, people and threads past their bounds) is let go when the
//! outermost batch ends. Getters work their answer out when asked, sorting as they go.
//!
//! The store is bounded, as a client left running for weeks must be: what it holds grows with
//! what the reader's communities are and what is shown, never with how long the session has run.
//! Each collection that would grow with the session has a bound, past which what was put longest
//! ago goes, but never what something shows (a subscriber to its topic).

mod access;
mod channels;
mod communities;
mod events;
mod held;
mod ingest;
mod kept;
mod live;
mod messages;
mod moderation;
mod people;
mod plugins;
mod polls;
mod reads;
mod recency;
mod topic;
mod voice;

pub use access::{CommunityAccess, DM_MODERATION, DM_PERMISSIONS, DM_READ_ONLY};
pub use held::{HeldEntry, HeldPlace, held_in_place};
pub use kept::FrequentEmojiEntry;
pub use live::ChosenPresence;
pub use messages::{EmojiReactions, MessageWindow, Reactions, WindowRecency};
pub use moderation::{PagedList, further_along};
pub use plugins::notes_people;
pub use polls::Options;
pub use reads::MuteInForce;
pub use topic::{Missing, Topic};
pub use voice::{ChannelVoice, VoiceParticipantState};

use crate::mana::ChannelMana;
use aspen_client_api::{
    BotCommands, CategoryMute, ChannelMute, Icon, LinkedMessage, PluginInfo, ReadState,
    ReviewedMessage,
};
use aspen_wire::bulk_ban::BulkBan;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::held::ScheduledMessage;
use aspen_wire::message_enum::server_event::ServerEvent;
use aspen_wire::message_enum::{
    Attachment, Category, CategoryOverride, Channel, ChannelOverride, Community, CommunityBan,
    CommunityPlugin, CustomEmoji, Invite, Message, Poll, Role, User, UserAnnotation, VoiceMute,
    VoiceRing, VoiceSession,
};
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::{
    AnnotationId, AttachmentId, BulkBanId, CategoryId, ChannelId, CommunityId, CustomEmojiId,
    HeldMessageId, IconId, MessageId, PollId, RoleId, SavedMessageId, UserId, VoiceSessionId,
};
use indexmap::{IndexMap, IndexSet};
use recency::Recency;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use topic::Touched;

/// The most messages a channel's window holds. Extending it past this at one end drops
/// messages, and their records, from the other end, so a long scroll through history never
/// holds more than this many messages in memory; what was dropped is read again on the way back.
pub const WINDOW_MAX_MESSAGES: usize = 300;
/// How many messages a window followed live may grow to before its oldest are dropped: twice
/// the cap, because the reader may be reading the oldest of a full window when a message
/// arrives, and dropping them from under the reader would move what they are reading; by the
/// time this many have arrived, they have long since left.
pub const LIVE_WINDOW_MAX_MESSAGES: usize = WINDOW_MAX_MESSAGES * 2;
/// The most channels whose windows are kept. Past it, the windows longest unshown are dropped,
/// never one something shows, and a channel opened again reads its latest page afresh. Without
/// it a long session holds a window for every channel it ever opened, each followed live.
pub const KEPT_WINDOWS_MAX: usize = 30;
/// The most messages kept that no window holds: those that arrived in channels not followed
/// live, a dropped or replaced window's, and those read one at a time (a link's, a pin's, a
/// saved one). Past it the oldest go, but none that is still needed (`needed`). Without it a
/// client left running holds every message its communities post.
pub const LOOSE_MESSAGES_MAX: usize = 1000;
/// The most people kept. Past it, those put longest ago go, but none something shows (a
/// subscriber to their topic) or a record held names (`named_users`), with what is kept of them
/// per community (their roles and nickname there); one shown again is read again. Without it a
/// long session among busy communities holds everyone who posted while it ran.
pub const USERS_KEPT_MAX: usize = 5_000;
/// Where a pass letting people go past `USERS_KEPT_MAX` stops, so that the pass, which reads
/// every record held to find whom they name, comes once per this many people put, not per person.
const USERS_KEPT_AFTER_TRIM: usize = 4_500;
/// The most of what is kept of people per community (their roles and nicknames there), past
/// which what is kept of anyone no longer held goes too, though no one was let go: events about
/// members tell of people the store never held.
const MEMBERSHIPS_KEPT_MAX: usize = 20_000;
/// The most members a community's sample holds: the server's sample (`MEMBERS_PER_COMMUNITY`,
/// 100) and those who joined while the session ran, up to this; later joiners are left to the
/// next read of the sample, as anyone outside it is. Without it a session in a community people
/// keep joining holds, and keeps (`named_users`), every one of them.
pub const MEMBERS_SAMPLED_MAX: usize = 1_000;
/// The most unread tags of the caller remembered by message and channel (`unread_tag_in`). Past
/// it those already read go, then the oldest; an edit or deletion of one let go leaves its
/// channel's count as the server last said it until the channel's read state is next read.
pub const UNREAD_TAGS_MAX: usize = 5_000;
/// Where a pass letting unread tags go past `UNREAD_TAGS_MAX` stops, as `USERS_KEPT_AFTER_TRIM`.
const UNREAD_TAGS_AFTER_TRIM: usize = 4_500;
/// The most threads kept. Past it the oldest go, but none shown, followed, muted, read, or
/// started from a message held, whose summary shows it; one opened again is read again. Without
/// it a session holds every thread its communities start.
pub const THREADS_KEPT_MAX: usize = 1_000;
/// Where a pass letting threads go past `THREADS_KEPT_MAX` stops, as `USERS_KEPT_AFTER_TRIM`.
const THREADS_KEPT_AFTER_TRIM: usize = 900;
/// The most kept of each kind of record read one at a time and named by nothing else: refusals
/// (`mark_missing`), what links find, icons, the messages warnings are about, channels removed,
/// held messages settled, and bans and server mutes read one person at a time. Past it the oldest go, but none something shows; what is let go is
/// read again when shown, or, for what guards a read in flight, long outlived the read.
pub const ONE_AT_A_TIME_KEPT_MAX: usize = 1_000;
/// How long the store remembers when an event last changed each record, and when it deleted
/// each message, for judging reads: longer than any request stays in flight (the server answers
/// or refuses one within its `request_seconds`, a minute, and the client's own retry of a read
/// waits `RATE_LIMIT_RETRY_MAX` at most). A read that outlasts it is installed as if nothing had
/// changed.
pub const TOUCH_MEMORY_MS: i64 = 120_000;
/// The most records and deletions remembered at once, past which the oldest are forgotten
/// early, so a deployment busier than this costs memory bounded here rather than its event rate
/// times two minutes.
pub const TOUCHES_MAX: usize = 20_000;
/// The most updates kept of one record the store lacks, for a read under way to take: the
/// newest, since each carries its fields' values whole.
const UNAPPLIED_UPDATES_MAX: usize = 32;
/// How many of an emoji's reactors a summary names, as the server's `SUMMARY_USERS`.
pub const REACTION_SUMMARY_USERS: usize = 4;
/// How many arrivals `arrived_at`, and departures `departed_at`, remember.
const MAX_ARRIVALS: usize = 200;
/// The most channels whose mana the store keeps: those viewed lately while busy.
const MANA_KEPT: usize = 32;

/// The store's clock, in milliseconds since the epoch: when an event changed a record, when a
/// message arrived. Tests pass a fake one.
pub type Clock = Rc<dyn Fn() -> i64>;

/// The client's cache of server records; see the module's documentation.
pub struct RecordStore {
    now: Clock,
    /// People, the one put longest ago first (`trim_people`).
    users: Recency<UserId, User>,
    /// Records the server says do not exist, so no one waits on them.
    missing: IndexSet<Missing>,
    communities: IndexMap<CommunityId, Community>,
    channels: IndexMap<ChannelId, Channel>,
    categories: IndexMap<CategoryId, Category>,
    messages: HashMap<MessageId, Message>,
    /// How many bootstraps were installed ([`RecordStore::bootstraps`]).
    bootstraps: u64,
    /// What the caller finds at each message another links to, as read, the oldest read first.
    links: IndexMap<MessageId, LinkedMessage>,
    /// The messages warnings are about, as the warnings show them, the oldest read first.
    warned: IndexMap<MessageId, ReviewedMessage>,
    attachments: HashMap<AttachmentId, Attachment>,
    /// The attachments of messages forgotten or removed during the batch under way, which its end
    /// forgets too unless something still names or shows them (`forget_unnamed_attachments`).
    let_go: IndexSet<AttachmentId>,
    /// The caller's held messages, in the order they were held.
    held_messages: IndexMap<HeldMessageId, HeldEntry>,
    /// Held messages posted or dropped, the oldest first, which a read answering after must not
    /// bring back.
    settled_held: IndexSet<HeldMessageId>,
    scheduled_messages: IndexMap<HeldMessageId, ScheduledMessage>,
    /// Icons read, the one put longest ago first.
    icons: IndexMap<IconId, Icon>,
    /// The invites of the communities whose invites were read, and those the caller made, by
    /// code.
    invites: IndexMap<String, Invite>,
    /// Each community's standing bans, once read, by who is banned.
    bans: HashMap<CommunityId, IndexMap<UserId, CommunityBan>>,
    /// Each community's standing server mutes, once read, by who is muted.
    voice_mutes: HashMap<CommunityId, IndexMap<UserId, VoiceMute>>,
    /// Bans read one person at a time, `None` where none stands, the oldest read first.
    ban_of: IndexMap<(CommunityId, UserId), Option<CommunityBan>>,
    /// Whether a moderator's mute stands, read one person at a time, the oldest read first.
    voice_mute_of: IndexMap<(CommunityId, UserId), bool>,
    /// The cursor of the page after those read of each list read a page at a time: `None` once
    /// the server said there is none.
    list_cursors: HashMap<PagedList, Option<String>>,
    /// The bulk bans the caller asked for, by id, which orders them by when they were asked.
    bulk_bans: BTreeMap<BulkBanId, BulkBan>,
    /// What plugins say about each message held, by message.
    annotations: HashMap<MessageId, plugins::Annotations>,
    /// Which message each held annotation is about, for the events that name only the id.
    annotated: HashMap<AnnotationId, MessageId>,
    /// What plugins say about each person whose annotations were read, by person and id.
    user_annotations: HashMap<UserId, IndexMap<AnnotationId, UserAnnotation>>,
    /// The plugins the deployment runs, in its order.
    plugins: Vec<PluginInfo>,
    /// Each community's use of each plugin, once read, by plugin.
    community_plugins: HashMap<CommunityId, IndexMap<String, CommunityPlugin>>,
    /// The commands of the bots that can see each channel, once read.
    commands: HashMap<ChannelId, Vec<BotCommands>>,
    /// The calls under way that the caller can see, the one held longest first.
    voice_sessions: IndexMap<VoiceSessionId, VoiceSession>,
    /// Who is in each call.
    voice_participants: HashMap<VoiceSessionId, voice::Participants>,
    /// Who each call rings, by who it rings.
    voice_rings: HashMap<VoiceSessionId, IndexMap<UserId, VoiceRing>>,
    /// The sample of members the server returns per community, in the order it listed them.
    members: HashMap<CommunityId, IndexSet<UserId>>,
    /// The reverse of `members`, for telling member lists of a change to someone in them.
    member_of: HashMap<UserId, HashSet<CommunityId>>,
    reactions: HashMap<MessageId, Reactions>,
    /// Every community's own emoji.
    custom_emoji: IndexMap<CustomEmojiId, CustomEmoji>,
    polls: HashMap<PollId, Poll>,
    /// The options the caller voted for on each poll.
    my_votes: HashMap<PollId, Options>,
    /// The options the caller wrote in on each poll and that still stand.
    my_write_ins: HashMap<PollId, Options>,
    read_states: IndexMap<ChannelId, ReadState>,
    /// Channels and threads marked unread, which the lists showing them leave unread rather
    /// than marking read as they show them, until opened again or posted in.
    unread_holds: HashSet<ChannelId>,
    /// Positions this device moved to itself (a read reported, its own message), each until the
    /// `channelRead` that moves the server's position there or past it, whose count of the tags
    /// left is then the one to hold. A `channelRead` at a position held for any other reason,
    /// such as the stream's replay of a read from before a bootstrap, counted the tags of a
    /// moment already passed, and its count is not taken.
    counts_awaited: HashMap<ChannelId, MessageId>,
    /// The caller's own setting of each channel: a mute, or kept unmuted in a muted category.
    mutes: IndexMap<ChannelId, ChannelMute>,
    category_mutes: IndexMap<CategoryId, CategoryMute>,
    /// What the caller chose to show of their presence.
    chosen_presence: Option<ChosenPresence>,
    /// The caller's notification settings per channel, community, and category.
    channel_levels: HashMap<ChannelId, NotificationLevel>,
    community_levels: HashMap<CommunityId, NotificationLevel>,
    category_levels: HashMap<CategoryId, NotificationLevel>,
    collapsed: HashSet<CategoryId>,
    /// The users the caller has blocked, in the order they were blocked.
    blocked: IndexSet<UserId>,
    /// People the caller blocked on any deployment, by `identity_of`, with this deployment's
    /// domain, which names its own users' identities, and the caller's home's, whose records
    /// alone are believed about where a user is from; `silenced` reads them.
    blocked_identities: HashSet<String>,
    domain: String,
    home: Option<String>,
    roles: IndexMap<RoleId, Role>,
    channel_overrides: IndexMap<(ChannelId, RoleId), ChannelOverride>,
    category_overrides: IndexMap<(CategoryId, RoleId), CategoryOverride>,
    /// Each channel's pins, once read.
    pins: HashMap<ChannelId, kept::Pins>,
    /// The caller's saved messages: the save of each message saved.
    saved: IndexMap<MessageId, SavedMessageId>,
    /// The threads the caller follows, every reply in which tells them.
    follows: HashSet<ChannelId>,
    /// How far the caller has read each thread whose position a read brought: kept apart from
    /// channels' read states, which say what is unread in the lists of channels.
    thread_reads: HashMap<ChannelId, MessageId>,
    /// How many who may view each channel are online, once read or told.
    channel_online: HashMap<ChannelId, u32>,
    /// When the stream last told each channel's online count, by the store's clock, so a read
    /// sent before it does not overwrite it.
    channel_online_told_at: HashMap<ChannelId, i64>,
    /// Who is typing in each channel, in the order they began, and until when by the store's
    /// clock.
    typing: IndexMap<ChannelId, IndexMap<UserId, i64>>,
    /// Each channel's mana as last told, the one told longest ago first.
    mana: IndexMap<ChannelId, ChannelMana>,
    /// When messages that arrived while the app was open came, for drawing them arriving.
    arrivals: IndexMap<MessageId, i64>,
    /// When messages deleted while the app was open went, for drawing them going.
    departures: IndexMap<MessageId, i64>,
    /// The emoji the caller reacts with most in each community, and (`None`) in DMs.
    frequent_emoji: HashMap<Option<CommunityId>, FrequentEmojiEntry>,
    /// How many times the caller's own reactions changed, which reads of the frequent emoji
    /// note as they start.
    reaction_changes: u64,
    /// The roles each member holds in a community besides everyone's, as far as known.
    member_roles: HashMap<(CommunityId, UserId), Vec<RoleId>>,
    /// The nickname of each member known to have one in a community.
    nicknames: HashMap<(CommunityId, UserId), String>,
    /// What the caller may do across the deployment.
    deployment: IndexSet<DeploymentPermission>,
    /// How many report cases await review, for a reviewer, once read; and each change to them.
    open_reports: Option<i64>,
    reports_changes: u64,
    email_changes: u64,
    security_changes: u64,
    /// Each channel's window, the one shown longest ago first (`trim_windows`).
    windows: IndexMap<ChannelId, MessageWindow>,
    /// The messages that may be in no window, the one that came to be so longest ago first; one
    /// a window has since taken in is found out when its turn to go comes (`trim_loose`).
    loose: Recency<MessageId, ()>,
    /// Messages seen that tag the caller and were unread then, with their channel, the oldest
    /// first: an edit or deletion of one while it is still unread changes the channel's count of
    /// unread tags, which is then read again, whether or not the message is still held.
    unread_tags: Recency<MessageId, ChannelId>,
    /// The threads held, the one put longest ago first (`trim_threads`).
    threads: Recency<ChannelId, ()>,
    /// Whether the batch under way put people past `USERS_KEPT_MAX`, or what is kept of them
    /// per community past `memberships_trim_at`; its end lets some go (`trim_people`), once all
    /// it installs is in, so nobody it names is let go before what names them arrives.
    people_over: bool,
    memberships_trim_at: usize,
    /// As `people_over`, for threads past `THREADS_KEPT_MAX` (`trim_threads`).
    threads_over: bool,
    my_user_id: Option<UserId>,
    /// Communities the calling user belongs to, kept apart from `members` because the member
    /// sample is capped and need not hold the caller.
    my_communities: IndexSet<CommunityId>,
    /// The sort index of each of the caller's own memberships: the order of their list.
    my_order: HashMap<CommunityId, i32>,
    /// The caller's DMs in the order the server listed them, most recently active first.
    dm_order: Vec<ChannelId>,
    /// The DMs `dm_order` holds, for asking whether one is listed without a pass over it.
    dm_listed: HashSet<ChannelId>,
    /// The cursor of the page of DMs after those listed, the last answer's `nextCursor`: `None`
    /// once the server has listed every DM.
    dms_cursor: Option<String>,
    /// The newest activity seen in each DM since it was listed: the id of its latest message, or
    /// the DM's own id when it was made. Both are UUIDv7, so they compare by time, and anything
    /// seen live is newer than the listing.
    dm_activity: HashMap<ChannelId, uuid::Uuid>,
    /// Channels that were held and then removed (deleted, or a DM the caller left), so a screen
    /// showing one can tell it is gone rather than not yet read.
    removed_channels: IndexSet<ChannelId>,
    /// When an event last changed each record, by the store's clock, oldest first, for judging
    /// reads (`fresh`); forgotten after `TOUCH_MEMORY_MS` or past `TOUCHES_MAX`.
    touched_at: Recency<Touched, Touch>,
    /// When an event deleted each message, kept as `touched_at` is, so no read brings one back.
    tombstones: Recency<MessageId, i64>,
    /// How many subscribe to each topic shown.
    subscribers: HashMap<Topic, usize>,
    /// The topics touched since the owner last took them.
    dirty: IndexSet<Topic>,
    batch_depth: u32,
    /// While a read is being installed (`settling_access`), the communities whose access
    /// changed and has yet to be acted on; `None` otherwise.
    access_unsettled: Option<IndexSet<CommunityId>>,
}

impl RecordStore {
    /// A store with nothing in it, reading the time from `now`.
    pub fn new(now: Clock) -> Self {
        RecordStore {
            now,
            users: Recency::default(),
            missing: IndexSet::new(),
            communities: IndexMap::new(),
            channels: IndexMap::new(),
            categories: IndexMap::new(),
            messages: HashMap::new(),
            bootstraps: 0,
            links: IndexMap::new(),
            warned: IndexMap::new(),
            attachments: HashMap::new(),
            let_go: IndexSet::new(),
            held_messages: IndexMap::new(),
            settled_held: IndexSet::new(),
            scheduled_messages: IndexMap::new(),
            icons: IndexMap::new(),
            invites: IndexMap::new(),
            bans: HashMap::new(),
            voice_mutes: HashMap::new(),
            ban_of: IndexMap::new(),
            voice_mute_of: IndexMap::new(),
            list_cursors: HashMap::new(),
            bulk_bans: BTreeMap::new(),
            annotations: HashMap::new(),
            annotated: HashMap::new(),
            user_annotations: HashMap::new(),
            plugins: Vec::new(),
            community_plugins: HashMap::new(),
            commands: HashMap::new(),
            voice_sessions: IndexMap::new(),
            voice_participants: HashMap::new(),
            voice_rings: HashMap::new(),
            members: HashMap::new(),
            member_of: HashMap::new(),
            reactions: HashMap::new(),
            custom_emoji: IndexMap::new(),
            polls: HashMap::new(),
            my_votes: HashMap::new(),
            my_write_ins: HashMap::new(),
            read_states: IndexMap::new(),
            unread_holds: HashSet::new(),
            counts_awaited: HashMap::new(),
            mutes: IndexMap::new(),
            category_mutes: IndexMap::new(),
            chosen_presence: None,
            channel_levels: HashMap::new(),
            community_levels: HashMap::new(),
            category_levels: HashMap::new(),
            collapsed: HashSet::new(),
            blocked: IndexSet::new(),
            blocked_identities: HashSet::new(),
            domain: String::new(),
            home: None,
            roles: IndexMap::new(),
            channel_overrides: IndexMap::new(),
            category_overrides: IndexMap::new(),
            pins: HashMap::new(),
            saved: IndexMap::new(),
            follows: HashSet::new(),
            thread_reads: HashMap::new(),
            channel_online: HashMap::new(),
            channel_online_told_at: HashMap::new(),
            typing: IndexMap::new(),
            mana: IndexMap::new(),
            arrivals: IndexMap::new(),
            departures: IndexMap::new(),
            frequent_emoji: HashMap::new(),
            reaction_changes: 0,
            member_roles: HashMap::new(),
            nicknames: HashMap::new(),
            deployment: IndexSet::new(),
            open_reports: None,
            reports_changes: 0,
            email_changes: 0,
            security_changes: 0,
            windows: IndexMap::new(),
            loose: Recency::default(),
            unread_tags: Recency::default(),
            threads: Recency::default(),
            people_over: false,
            memberships_trim_at: MEMBERSHIPS_KEPT_MAX,
            threads_over: false,
            my_user_id: None,
            my_communities: IndexSet::new(),
            my_order: HashMap::new(),
            dm_order: Vec::new(),
            dm_listed: HashSet::new(),
            dms_cursor: None,
            dm_activity: HashMap::new(),
            removed_channels: IndexSet::new(),
            touched_at: Recency::default(),
            tombstones: Recency::default(),
            subscribers: HashMap::new(),
            dirty: IndexSet::new(),
            batch_depth: 0,
            access_unsettled: None,
        }
    }

    // Subscriptions and changes

    /// Notes that something shows `topic`. A subscriber to a channel's window shows the channel,
    /// most recently of all (`trim_windows`). Each subscription is ended by an `unsubscribe`.
    pub fn subscribe(&mut self, topic: Topic) {
        if let Topic::Messages(channel) = topic {
            self.note_window_shown(channel);
        }
        *self.subscribers.entry(topic).or_insert(0) += 1;
    }

    /// Ends one subscription to `topic`.
    pub fn unsubscribe(&mut self, topic: &Topic) {
        if let Some(count) = self.subscribers.get_mut(topic) {
            *count -= 1;
            if *count == 0 {
                self.subscribers.remove(topic);
            }
        }
    }

    /// Whether something shows `topic`, which the store never lets go of past a bound.
    pub fn shown(&self, topic: &Topic) -> bool {
        self.subscribers.contains_key(topic)
    }

    /// The topics touched since this was last called, each once, for the owner to tell whatever
    /// shows them.
    pub fn take_changes(&mut self) -> Vec<Topic> {
        self.dirty.drain(..).collect()
    }

    /// Runs `write` as one write: batches nest, and when the outermost ends, what the write let
    /// go of that nothing names is forgotten and the bounds on people and threads are kept.
    pub fn batch<R>(&mut self, write: impl FnOnce(&mut Self) -> R) -> R {
        self.batch_depth += 1;
        let result = write(self);
        self.batch_depth -= 1;
        if self.batch_depth == 0 {
            self.forget_unnamed_attachments();
            if self.threads_over {
                self.trim_threads();
            }
            if self.people_over {
                self.trim_people();
            }
        }
        result
    }

    /// Marks `topic` changed. Every write that touches runs inside a batch.
    fn touch(&mut self, topic: Topic) {
        // Who is shown typing leaves out whoever is silenced.
        if topic == Topic::Silenced {
            let typing: Vec<ChannelId> = self.typing.keys().copied().collect();
            for channel in typing {
                self.dirty.insert(Topic::Typing(channel));
            }
        }
        self.dirty.insert(topic);
    }

    // Reads that land after events

    /// Notes that an event changed the record `key` names now, for `fresh`.
    fn touch_record(&mut self, key: Touched) {
        self.note_touch(key, false, Vec::new());
    }

    /// Notes that an event took the record `key` names away, so that no read sent before
    /// brings it back.
    fn touch_removed(&mut self, key: Touched) {
        self.note_touch(key, true, Vec::new());
    }

    /// Notes that `event` updated the record `key` names, which the store lacks. A read under
    /// way may bring the record as it stood before or after the update, so the update is kept
    /// to be applied over it (`install`).
    fn touch_unheld(&mut self, key: Touched, event: ServerEvent) {
        let now = (self.now)();
        let mut unapplied = self
            .touched_at
            .remove(&key)
            .map(|touch| touch.unapplied)
            .unwrap_or_default();
        unapplied.retain(|(at, _)| *at >= now - TOUCH_MEMORY_MS);
        if unapplied.len() == UNAPPLIED_UPDATES_MAX {
            unapplied.remove(0);
        }
        unapplied.push((now, event));
        self.note_touch(key, false, unapplied);
    }

    /// Whether the last event the store remembers of the record `key` names took it away.
    fn taken_away(&self, key: Touched) -> bool {
        self.touched_at.get(&key).is_some_and(|touch| touch.removed)
    }

    /// Whether `install` would install the record `key` names from a read sent at `since`.
    fn takes(&self, key: Touched, since: Option<i64>, held: bool) -> bool {
        self.fresh(key, since)
            || !held && self.touched_at.get(&key).is_none_or(|touch| !touch.removed)
    }

    fn note_touch(&mut self, key: Touched, removed: bool, unapplied: Vec<(i64, ServerEvent)>) {
        let now = (self.now)();
        let touch = Touch {
            at: now,
            removed,
            unapplied,
        };
        remember(&mut self.touched_at, key, touch, now, |touch| touch.at);
    }

    /// Installs a record a read sent at `since` brought, with `put`, unless the store holds one
    /// the stream changed since, or the stream took it away since. One the store lacks
    /// (`held` false) is installed though the stream updated it since the read began, and the
    /// updates it told of meanwhile are applied over it: they carry the values as they came to
    /// be, so the record ends right whether or not the read already had them.
    fn install(
        &mut self,
        key: Touched,
        since: Option<i64>,
        held: bool,
        put: impl FnOnce(&mut Self),
    ) {
        if !self.takes(key, since, held) {
            return;
        }
        let fresh = self.fresh(key, since);
        let unapplied = self
            .touched_at
            .get_mut(&key)
            .map(|touch| std::mem::take(&mut touch.unapplied))
            .unwrap_or_default();
        put(self);
        // A read sent after the updates has them.
        if fresh {
            return;
        }
        for (_, event) in unapplied {
            self.apply(event);
        }
    }

    /// Whether a read sent at `since` may install the record `key` names: when no event changed
    /// it at or after `since`. A read with no `since` may install anything.
    ///
    /// How a REST read's records are judged against the stream: the server publishes an event
    /// before it answers the request that made the change, so a response can carry a record
    /// older than an event this store has applied. A read never overwrites a record the stream
    /// changed since the read began, and never brings back a message the stream deleted since.
    /// `since` is the store's clock when the request was sent; without it the read is installed
    /// whole, as a bootstrap is, whose events are held back and applied after it.
    fn fresh(&self, key: Touched, since: Option<i64>) -> bool {
        let Some(since) = since else {
            return true;
        };
        self.touched_at
            .get(&key)
            .is_none_or(|touch| touch.at < since)
    }

    /// Whether an event deleted message `id` at or after `since`, so that a read sent then may
    /// not bring it back.
    fn removed_since(&self, id: MessageId, since: Option<i64>) -> bool {
        let Some(since) = since else {
            return false;
        };
        self.tombstones
            .get(&id)
            .is_some_and(|removed| *removed >= since)
    }

    /// How many bootstraps the store was filled from. Each lets every message and every window
    /// go, so what a view read on its own before the latest is to be read again.
    pub fn bootstraps(&self) -> u64 {
        self.bootstraps
    }

    // Missing records

    /// Whether the server said there is no such record; told on the topic its record would come
    /// on, so whatever waits for it hears the answer either way.
    pub fn missing(&self, missing: Missing) -> bool {
        self.missing.contains(&missing)
    }

    /// Notes that the server knows no such record, which ends any wait for it.
    pub fn mark_missing(&mut self, missing: Missing) {
        if self.missing.contains(&missing) {
            return;
        }
        self.batch(|store| {
            store.missing.insert(missing);
            store.trim_missing();
            store.touch(missing.topic());
        });
    }

    /// Forgets every refusal held, each record marked missing and each link that found its
    /// message unavailable, so whatever shows one asks the server again; for when the caller's
    /// access may have grown. A record installed forgets its own mark as it comes.
    pub fn forget_refusals(&mut self) {
        self.batch(|store| {
            for missing in std::mem::take(&mut store.missing) {
                store.touch(missing.topic());
            }
            store.forget_unavailable_links();
        });
    }

    /// Lets the oldest refusals go past `ONE_AT_A_TIME_KEPT_MAX`, but none something shows.
    fn trim_missing(&mut self) {
        let over: Vec<Missing> = self.missing.iter().copied().collect();
        for missing in over {
            if self.missing.len() <= ONE_AT_A_TIME_KEPT_MAX {
                break;
            }
            let topic = missing.topic();
            if !self.shown(&topic) {
                self.missing.shift_remove(&missing);
                self.touch(topic);
            }
        }
    }

    // What the caller may do across the deployment, and what awaits review

    /// What the caller may do across the deployment.
    pub fn deployment_permissions(&self) -> impl Iterator<Item = DeploymentPermission> + '_ {
        self.deployment.iter().copied()
    }

    /// Whether the caller moderates the deployment, and so reaches every community and DM.
    pub fn moderator(&self) -> bool {
        self.deployment
            .contains(&DeploymentPermission::ModerateCommunities)
    }

    /// Records what the caller may do across the deployment, as the server says. Moderating it
    /// changes what they may do everywhere.
    pub fn set_deployment_permissions(&mut self, permissions: &[DeploymentPermission]) {
        self.batch(|store| store.put_deployment_permissions(permissions));
    }

    fn put_deployment_permissions(&mut self, permissions: &[DeploymentPermission]) {
        let was_moderator = self.moderator();
        self.deployment = permissions.iter().copied().collect();
        self.touch(Topic::Admin);
        if was_moderator != self.moderator() {
            let communities: Vec<CommunityId> = self.communities.keys().copied().collect();
            for community in communities {
                self.access_changed(community);
            }
            let channels: Vec<ChannelId> = self.channels.keys().copied().collect();
            for channel in channels {
                self.touch(Topic::ChannelAccess(channel));
            }
        }
    }

    /// Topic `Reports`: how many report cases await review, once a read or event has said.
    pub fn open_reports(&self) -> Option<i64> {
        self.open_reports
    }

    /// Topic `Reports`: counts every change to what awaits review, for lists to read again.
    pub fn reports_changes(&self) -> u64 {
        self.reports_changes
    }

    /// Topic `Email`: counts every change to the caller's email address or what they receive
    /// there (`emailAccountChanged`), for the screen showing it to read it again.
    pub fn email_changes(&self) -> u64 {
        self.email_changes
    }

    /// Topic `Security`: counts every change to what the caller's security settings show
    /// (`securityChanged`), for the screen showing them to read them again.
    pub fn security_changes(&self) -> u64 {
        self.security_changes
    }

    /// Records how many report cases are open, from a read or a `reportsChanged` event.
    pub fn set_open_reports(&mut self, open: i64) {
        self.batch(|store| {
            store.open_reports = Some(open);
            store.reports_changes += 1;
            store.touch(Topic::Reports);
        });
    }

    // The whole store

    /// Forgets everything, for sign-out.
    pub fn clear(&mut self) {
        self.batch(|store| {
            let shown: Vec<Topic> = store.subscribers.keys().cloned().collect();
            for topic in shown {
                store.touch(topic);
            }
            // Whatever reads them next counts the caller's reactions afresh.
            store.stale_frequent_emoji();
            store.touch(Topic::Rings);
            let RecordStore {
                now: _,
                // Never starts over, so a view that outlives a sign-out still finds it changed.
                bootstraps: _,
                users,
                missing,
                communities,
                channels,
                categories,
                messages,
                links,
                warned,
                attachments,
                let_go,
                held_messages,
                settled_held,
                scheduled_messages,
                icons,
                invites,
                bans,
                voice_mutes,
                ban_of,
                voice_mute_of,
                list_cursors,
                bulk_bans,
                annotations,
                annotated,
                user_annotations,
                plugins,
                community_plugins,
                commands,
                voice_sessions,
                voice_participants,
                voice_rings,
                members,
                member_of,
                reactions,
                custom_emoji,
                polls,
                my_votes,
                my_write_ins,
                read_states,
                unread_holds,
                counts_awaited,
                mutes,
                category_mutes,
                chosen_presence,
                channel_levels,
                community_levels,
                category_levels,
                collapsed,
                blocked,
                blocked_identities: _,
                domain: _,
                home: _,
                roles,
                channel_overrides,
                category_overrides,
                pins,
                saved,
                follows,
                thread_reads,
                channel_online,
                channel_online_told_at,
                typing,
                mana,
                arrivals,
                departures,
                frequent_emoji,
                reaction_changes: _,
                member_roles,
                nicknames,
                deployment,
                open_reports,
                reports_changes: _,
                email_changes: _,
                security_changes: _,
                windows,
                loose,
                unread_tags,
                threads,
                people_over: _,
                memberships_trim_at: _,
                threads_over: _,
                my_user_id,
                my_communities,
                my_order,
                dm_order,
                dm_listed,
                dms_cursor,
                dm_activity,
                removed_channels,
                touched_at,
                tombstones,
                subscribers: _,
                dirty: _,
                batch_depth: _,
                access_unsettled: _,
            } = store;
            users.clear();
            missing.clear();
            communities.clear();
            channels.clear();
            categories.clear();
            messages.clear();
            links.clear();
            warned.clear();
            attachments.clear();
            let_go.clear();
            held_messages.clear();
            settled_held.clear();
            scheduled_messages.clear();
            icons.clear();
            invites.clear();
            bans.clear();
            voice_mutes.clear();
            ban_of.clear();
            voice_mute_of.clear();
            list_cursors.clear();
            bulk_bans.clear();
            annotations.clear();
            annotated.clear();
            user_annotations.clear();
            plugins.clear();
            community_plugins.clear();
            commands.clear();
            voice_sessions.clear();
            voice_participants.clear();
            voice_rings.clear();
            members.clear();
            member_of.clear();
            reactions.clear();
            custom_emoji.clear();
            polls.clear();
            my_votes.clear();
            my_write_ins.clear();
            read_states.clear();
            unread_holds.clear();
            counts_awaited.clear();
            mutes.clear();
            category_mutes.clear();
            *chosen_presence = None;
            channel_levels.clear();
            community_levels.clear();
            category_levels.clear();
            collapsed.clear();
            blocked.clear();
            roles.clear();
            channel_overrides.clear();
            category_overrides.clear();
            pins.clear();
            saved.clear();
            follows.clear();
            thread_reads.clear();
            channel_online.clear();
            channel_online_told_at.clear();
            typing.clear();
            mana.clear();
            arrivals.clear();
            departures.clear();
            frequent_emoji.clear();
            member_roles.clear();
            nicknames.clear();
            deployment.clear();
            *open_reports = None;
            windows.clear();
            loose.clear();
            unread_tags.clear();
            threads.clear();
            *my_user_id = None;
            my_communities.clear();
            my_order.clear();
            dm_order.clear();
            dm_listed.clear();
            *dms_cursor = None;
            dm_activity.clear();
            removed_channels.clear();
            touched_at.clear();
            tombstones.clear();
        });
    }

    /// How many entries the store holds, across every collection and those nested in them: what
    /// the bounds on a long session (`USERS_KEPT_MAX`, `LOOSE_MESSAGES_MAX`, ...) keep from
    /// growing with how long it runs, for tests and diagnostics. A collection added to the store
    /// is counted here, which the destructuring holds to.
    pub fn held_size(&self) -> usize {
        let RecordStore {
            now: _,
            bootstraps: _,
            users,
            missing,
            communities,
            channels,
            categories,
            messages,
            links,
            warned,
            attachments,
            let_go,
            held_messages,
            settled_held,
            scheduled_messages,
            icons,
            invites,
            bans,
            voice_mutes,
            ban_of,
            voice_mute_of,
            list_cursors,
            bulk_bans,
            annotations,
            annotated,
            user_annotations,
            plugins,
            community_plugins,
            commands,
            voice_sessions,
            voice_participants,
            voice_rings,
            members,
            member_of,
            reactions,
            custom_emoji,
            polls,
            my_votes,
            my_write_ins,
            read_states,
            unread_holds,
            counts_awaited,
            mutes,
            category_mutes,
            chosen_presence: _,
            channel_levels,
            community_levels,
            category_levels,
            collapsed,
            blocked,
            blocked_identities,
            domain: _,
            home: _,
            roles,
            channel_overrides,
            category_overrides,
            pins,
            saved,
            follows,
            thread_reads,
            channel_online,
            channel_online_told_at,
            typing,
            mana,
            arrivals,
            departures,
            frequent_emoji,
            reaction_changes: _,
            member_roles,
            nicknames,
            deployment,
            open_reports: _,
            reports_changes: _,
            email_changes: _,
            security_changes: _,
            windows,
            loose,
            unread_tags,
            threads,
            people_over: _,
            memberships_trim_at: _,
            threads_over: _,
            my_user_id: _,
            my_communities,
            my_order,
            dm_order,
            dm_listed,
            dms_cursor: _,
            dm_activity,
            removed_channels,
            touched_at,
            tombstones,
            subscribers,
            dirty,
            batch_depth: _,
            access_unsettled,
        } = self;
        users.len()
            + missing.len()
            + communities.len()
            + channels.len()
            + categories.len()
            + messages.len()
            + links.len()
            + warned.len()
            + attachments.len()
            + let_go.len()
            + held_messages.len()
            + settled_held.len()
            + scheduled_messages.len()
            + icons.len()
            + invites.len()
            + bans.len()
            + bans.values().map(IndexMap::len).sum::<usize>()
            + voice_mutes.len()
            + voice_mutes.values().map(IndexMap::len).sum::<usize>()
            + ban_of.len()
            + voice_mute_of.len()
            + list_cursors.len()
            + bulk_bans.len()
            + annotations.len()
            + annotations.values().map(IndexMap::len).sum::<usize>()
            + annotated.len()
            + user_annotations.len()
            + user_annotations.values().map(IndexMap::len).sum::<usize>()
            + plugins.len()
            + community_plugins.len()
            + community_plugins.values().map(IndexMap::len).sum::<usize>()
            + commands.len()
            + commands.values().map(Vec::len).sum::<usize>()
            + voice_sessions.len()
            + voice_participants.len()
            + voice_participants
                .values()
                .map(IndexMap::len)
                .sum::<usize>()
            + voice_rings.len()
            + voice_rings.values().map(IndexMap::len).sum::<usize>()
            + members.len()
            + members.values().map(IndexSet::len).sum::<usize>()
            + member_of.len()
            + member_of.values().map(HashSet::len).sum::<usize>()
            + reactions.len()
            + reactions.values().map(IndexMap::len).sum::<usize>()
            + custom_emoji.len()
            + polls.len()
            + my_votes.len()
            + my_votes.values().map(Options::len).sum::<usize>()
            + my_write_ins.len()
            + my_write_ins.values().map(Options::len).sum::<usize>()
            + read_states.len()
            + unread_holds.len()
            + counts_awaited.len()
            + mutes.len()
            + category_mutes.len()
            + channel_levels.len()
            + community_levels.len()
            + category_levels.len()
            + collapsed.len()
            + blocked.len()
            + blocked_identities.len()
            + roles.len()
            + channel_overrides.len()
            + category_overrides.len()
            + pins.len()
            + pins.values().map(IndexMap::len).sum::<usize>()
            + saved.len()
            + follows.len()
            + thread_reads.len()
            + channel_online.len()
            + channel_online_told_at.len()
            + typing.len()
            + typing.values().map(IndexMap::len).sum::<usize>()
            + mana.len()
            + arrivals.len()
            + departures.len()
            + frequent_emoji.len()
            + member_roles.len()
            + nicknames.len()
            + deployment.len()
            + windows.len()
            + windows.values().map(|w| w.ids.len()).sum::<usize>()
            + loose.len()
            + unread_tags.len()
            + threads.len()
            + my_communities.len()
            + my_order.len()
            + dm_order.len()
            + dm_listed.len()
            + dm_activity.len()
            + removed_channels.len()
            + touched_at.len()
            + tombstones.len()
            + subscribers.len()
            + dirty.len()
            + access_unsettled.as_ref().map_or(0, IndexSet::len)
    }
}

/// What an event last did to a record, as `RecordStore::touched_at` remembers it.
#[derive(Debug, Clone)]
struct Touch {
    /// When, by the store's clock.
    at: i64,
    /// Whether it took the record away.
    removed: bool,
    /// The updates told of the record while the store lacked it, each with when, oldest first.
    unapplied: Vec<(i64, ServerEvent)>,
}

/// Records `key` in `times` as of `now`, newest last, forgetting what `at` says is older than
/// `TOUCH_MEMORY_MS` and the oldest past `TOUCHES_MAX`.
fn remember<K: std::hash::Hash + Eq + Clone, V>(
    times: &mut Recency<K, V>,
    key: K,
    value: V,
    now: i64,
    at: impl Fn(&V) -> i64,
) {
    times.put_last(key, value);
    while let Some((_, oldest)) = times.oldest() {
        if at(oldest) >= now - TOUCH_MEMORY_MS && times.len() <= TOUCHES_MAX {
            break;
        }
        times.pop_oldest();
    }
}

#[cfg(test)]
mod tests;
