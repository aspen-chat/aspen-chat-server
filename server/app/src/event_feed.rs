//! The server's one reading of the event stream, shared by every event stream connection it
//! holds.
//!
//! A single ordered JetStream consumer per API server reads every event subject, and one
//! dispatcher task hands each event, in order, to a fixed set of routing shards. Every connection
//! belongs to one shard, which delivers to it the events it is entitled to: those on its user's
//! subject, or on the subject of a community its user belongs to (`events::subject_owner`).
//! NATS therefore does work in proportion to events times API servers, however many people are
//! connected, and each event is parsed once per server. Handing an event to a connection's queue
//! wakes the task writing its socket, which costs a little for each reader; the shards split that
//! across cores, so an event in a community of thousands does not hold every later event back.
//!
//! The dispatcher also keeps what the stream retains, the last `MAX_EVENT_AGE` of events and at
//! most `event_retained_mib` of their text, indexed by owner. Catch-up is served from it: a
//! reconnect's `resumeAfter`, and the window a first connection replays so that nothing
//! published while it loaded its state from REST is lost. A connection is registered inside the
//! dispatcher's loop, which takes the retained events its catch-up may pass through
//! ([`Snapshot`]) and sends them with the connection to its shard through the same ordered
//! channel as the events, ahead of the next one; the shard judges what it missed, queues it,
//! and adds the connection before routing anything later, so it sees every event exactly once
//! with no handoff to reconcile, and catch-ups are judged across the shards rather than in turn
//! on the dispatcher. A reconnect storm costs NATS nothing. The retained events are loaded from
//! the stream when the server starts, and registrations wait until they are.
//!
//! What a connection reads is its user and their communities, read from the database when it
//! connects. Membership changes arrive as `userCommunity` events on the user's own subject; each
//! shard applies them to its connections of that user as it routes them, in stream order, so a
//! join brings the community's events from that point and a leave ends them. A catch-up replay
//! applies the ones it passes over the same way, and judges a community's events from before
//! the user's own changes as they stood then rather than as the database shows them
//! (`Retained::catch_up`). What a catch-up could not vouch for is told to the client with its
//! `ready` frame (`Outcome::Registered`): whether it was complete, and the moment the retained
//! window begins when that is later than `MAX_EVENT_AGE` ago; a `caughtUp` frame follows the
//! replay, so the client knows where live events begin.
//!
//! A connection also follows the profiles of its user's DM partners (`Following`): the copy of
//! an event about a user published on their profile subject (`events::profile_subject`) reaches
//! the connections following them, so a partner who shares no community with the user still
//! learns of their new name, or that their account is gone. The partners of the user's most
//! recent DMs are followed from registration, bounded by `[limits] max_followed_dm_partners`,
//! and a DM made, changed, or left while the connection is open changes them.
//!
//! What happens in a community channel, and the channel's own events, reach only those who may
//! view it. Publishers name the channel that decides it in the `Aspen-Channel` header (a
//! thread's parent), and the dispatcher keeps a `CommunityModel` of every community its
//! connections read, applying each change in stream order and attaching the model as it then
//! stands to every event of the community it routes. A shard decides each reader's view from
//! that attached model and the roles the reader holds, which it follows from their own
//! `userCommunity` events as it follows their memberships. The decision for an event is
//! therefore the one the permissions of that moment in the stream give, whichever shard makes
//! it and however late. A model is loaded with the connection that first needs it, and dropped
//! with the last; a connection that joins a community no local connection reads is dropped so
//! that it resumes, loading the model as it registers again.
//!
//! A connection's queue is bounded (`event_queue_size`). One that fills is dropped, and its
//! client resumes from the last event it processed. If the feed itself misses events (the
//! stream's sequence jumps, or restarts after NATS lost it), every local connection is dropped,
//! and each learns from `resumed: false` that it must rebuild its state.
//!
//! Besides the stream's events, the feed hands every local connection a notice the server has
//! for all of them at once (`EventFeed::tell_everyone`: the installed plugins changed), written
//! as an `ephemeral` frame.

use crate::channel_presence::live::{Moved, OnlineFeed};
use crate::context::GlobalServerContext;
use crate::events::{
    CATEGORY_HEADER, CHANNEL_HEADER, CREATOR_HEADER, EVENT_HEADER, REQUIRES_HEADER, SubjectOwner,
    kind_in, memberships, subject_owner,
};
use crate::mana::live::MANA_SUBJECT;
use crate::permissions::{Permission, Permissions};
use crate::typing::{Audience, EphemeralEvent, Relay, TYPING_SUBJECT};
use crate::visibility::{CommunityModel, ModelChange, member_roles};
use crate::{ASPEN_NATS_STREAM_NAME, CategoryId, ChannelId, CommunityId, RoleId, UserId};
use aspen_bus::{Bus, Ordered, Start};
use aspen_wire::message_enum::server_event::{
    ChannelEvent, ServerEvent, ServerEventKind, UserCommunityEvent,
};
use chrono::{DateTime, Utc};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use futures_util::StreamExt;
use serde_json::value::RawValue;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tracing::{error, info, warn};

/// How long the stream keeps an event, and so how far back a client may resume and how much a
/// first connection replays.
pub const MAX_EVENT_AGE: Duration = Duration::from_secs(60);

/// The stream every event is published to, which holds the last [`MAX_EVENT_AGE`] of them and at
/// most `max_bytes`, its oldest going first past either (`app::nats_memory` chooses the size).
pub fn stream_config(max_bytes: u64) -> aspen_bus::StreamConfig {
    aspen_bus::StreamConfig {
        name: ASPEN_NATS_STREAM_NAME.to_string(),
        subjects: vec![format!("{}.>", crate::events::SUBJECT_ROOT)],
        retention: aspen_bus::Retention::Limits,
        storage: aspen_bus::Storage::Memory,
        max_age: MAX_EVENT_AGE,
        max_bytes,
        max_messages: Some(1_000_000_000),
        consumer_limits: Some(aspen_bus::ConsumerLimits {
            max_ack_pending: 1000,
            inactive_threshold: Duration::from_secs(60),
        }),
    }
}

/// How long a starting server waits for the retained events before serving connections with
/// what it has.
const LOAD_DEADLINE: Duration = Duration::from_secs(10);

/// How often retained events past `MAX_EVENT_AGE` are let go of when nothing new arrives.
const EVICT_INTERVAL: Duration = Duration::from_secs(1);

/// How many registrations may wait for the dispatcher at once.
const REGISTRATION_QUEUE: usize = 1024;

/// How many commands may wait for one routing shard before the dispatcher waits for it.
const SHARD_QUEUE: usize = 4096;

/// One event as the stream delivered it.
pub struct FeedEvent {
    /// The stream sequence, which clients hand back as `resumeAfter`.
    pub sequence: u64,
    /// The `Aspen-Event-Id` header, the same on every copy of the event.
    pub event_id: Option<String>,
    /// The `ServerEvent`, as published.
    pub payload: Box<RawValue>,
    owner: SubjectOwner,
    /// On a user's own subject, the membership of theirs the event makes or ends: the community
    /// and whether it was joined.
    membership: Option<(CommunityId, bool)>,
    /// On a user's own subject, the roles they now hold in a community besides everyone's.
    roles: Option<(CommunityId, HeldRoles)>,
    /// On a user's own subject, whether they now moderate the deployment, and so view every
    /// channel of the communities they read.
    moderator: Option<bool>,
    /// On a user's own subject, a DM of theirs made or whose people changed, with its people as
    /// the event leaves them: what their connections follow the profiles of (`Following`).
    dm: Option<DmChange>,
    /// The community channel whose View channel permission decides who receives the event.
    channel: Option<ChannelId>,
    /// The category whose own overrides decide who receives the event (`CATEGORY_HEADER`).
    category: Option<CategoryId>,
    /// A community permission the event needs besides membership (Manage invites for an
    /// invite's), and the member who receives it without that permission (the invite's creator).
    requires: Option<Permissions>,
    creator: Option<UserId>,
    /// On a community's subject, that a header restricting who receives it (`CHANNEL_HEADER`,
    /// `CATEGORY_HEADER`, `REQUIRES_HEADER`) was there and this build could not read it, as
    /// when a newer server names a permission this one lacks: whom it was restricted to is
    /// unknown, so it reaches deployment moderators alone. The headers restrict nothing on a
    /// user's subject, where it is never set.
    unreadable: bool,
    /// On a community's subject, the change the event makes to who may view what.
    change: Option<ModelChange>,
    /// The community's model as it stood after this event, when the dispatcher held one. Set
    /// as the event is followed, or for one retained before the dispatcher held the model, as
    /// the model is adopted.
    access: OnceLock<Arc<CommunityModel>>,
    /// For an event that changes the model, the model as it stood before: when the change is to
    /// who may view the channel or category it names, those who could view it then receive it
    /// too, so they learn they no longer can; and whom it shows more to is judged against it
    /// ([`Delivered::widens`]).
    before: OnceLock<Arc<CommunityModel>>,
    /// When it was published, on this process's clock.
    published: Instant,
    /// On a user's own subject, that the connections receiving it end once it is written to
    /// them, and why.
    ends: Option<StreamEnd>,
    /// On a user's own subject, the sign-ins of theirs that ended: only their connections
    /// receive the event.
    sign_ins: Option<EndedSignIns>,
    /// For an end of sign-ins or a ban, when it was made (its `at`): it does not reach a
    /// sign-in begun at or after then.
    ends_at: Option<DateTime<Utc>>,
    /// That what was announced on its subject may not have happened (`app::events::settle`):
    /// on a community's, the model is dropped and its readers resume; on a user's, their
    /// connections resume.
    resync: bool,
    /// On a user's own subject, that their email account changed (`app::email`): whether it now
    /// holds an address it has not verified, which a connection checks against the deployment's
    /// settings.
    email_unverified: Option<bool>,
    /// That it came from outside the stream (`app::typing`): it has no sequence, is never
    /// retained, and is skipped rather than dropping a connection whose queue is full.
    ephemeral: bool,
    /// Readers it never reaches, although its subject's owner is theirs.
    unseen_by: Option<Arc<HashSet<UserId>>>,
    /// For one from outside the stream about a channel (someone typing there), the channel: it
    /// reaches only connections that said they have it open ([`Subscription::viewing`]).
    place: Option<ChannelId>,
    /// The frame the event is written to sockets as, made by the first connection that writes
    /// it and shared by every other ([`FeedEvent::frame`]).
    frame: OnceLock<bytes::Bytes>,
    /// The same for the readers it widens the access of ([`Delivered::widens`]), whose frame
    /// says so.
    widening_frame: OnceLock<bytes::Bytes>,
}

impl FeedEvent {
    /// The frame this event is written as, made by `make` the first time it is asked for and
    /// the same for every connection after, so an event read by thousands is serialized once.
    /// For a reader whose access it widens (`widens`), `make` is given the community it widens
    /// it in ([`FeedEvent::widens_in`]), and that frame is likewise made once.
    pub fn frame<E>(
        &self,
        widens: bool,
        make: impl FnOnce(&Self, Option<CommunityId>) -> Result<String, E>,
    ) -> Result<bytes::Bytes, E> {
        let (cache, community) = if widens {
            (&self.widening_frame, self.widens_in())
        } else {
            (&self.frame, None)
        };
        if let Some(frame) = cache.get() {
            return Ok(frame.clone());
        }
        let made = bytes::Bytes::from(make(self, community)?);
        Ok(cache.get_or_init(|| made).clone())
    }

    /// The community in which this event may widen a reader's access: the community whose
    /// event it is, or on a user's own subject, the one their membership or roles changed in.
    pub fn widens_in(&self) -> Option<CommunityId> {
        match self.owner {
            SubjectOwner::Community(community) => Some(community),
            SubjectOwner::User(_) => self
                .membership
                .map(|(community, _)| community)
                .or_else(|| self.roles.as_ref().map(|(community, _)| *community)),
            SubjectOwner::Profile(_) => None,
        }
    }

    /// Whether it came from outside the stream (`app::typing`), with no sequence.
    pub fn is_ephemeral(&self) -> bool {
        self.ephemeral
    }

    /// Whether a connection that delivers this event closes after it, and why.
    pub fn ends(&self) -> Option<StreamEnd> {
        self.ends
    }

    /// When it tells its user that their email account changed, whether the account now holds
    /// an address it has not verified.
    pub fn email_unverified(&self) -> Option<bool> {
        self.email_unverified
    }

    /// Whether a connection of `sign_in` receives this event: every connection of its user does,
    /// except that an end of sign-ins reaches only theirs, and neither it nor a ban reaches a
    /// sign-in begun at or after it was made, as one retained from before a sign-in began, and
    /// replayed to its first connection, would otherwise.
    fn reaches(&self, sign_in: &SignIn) -> bool {
        let began_after = matches!(
            (self.ends_at, sign_in.began),
            (Some(at), Some(began)) if began >= at
        );
        !began_after
            && self
                .sign_ins
                .as_ref()
                .is_none_or(|ended| ended.covers(&sign_in.id))
    }

    /// An event from outside the stream about `place`, for `owner`'s readers who may view
    /// `channel` (when it names one), have `place` open, and are not among `unseen_by`.
    fn ephemeral(
        payload: Box<RawValue>,
        owner: SubjectOwner,
        channel: Option<ChannelId>,
        place: ChannelId,
        unseen_by: Arc<HashSet<UserId>>,
    ) -> Self {
        FeedEvent {
            sequence: 0,
            event_id: None,
            payload,
            owner,
            membership: None,
            roles: None,
            moderator: None,
            dm: None,
            channel,
            category: None,
            requires: None,
            creator: None,
            unreadable: false,
            change: None,
            ends_at: None,
            access: OnceLock::new(),
            before: OnceLock::new(),
            published: Instant::now(),
            ends: None,
            sign_ins: None,
            resync: false,
            email_unverified: None,
            ephemeral: true,
            unseen_by: Some(unseen_by),
            place: Some(place),
            frame: OnceLock::new(),
            widening_frame: OnceLock::new(),
        }
    }
}

/// The sign-in a connection belongs to.
#[derive(Debug, Clone, Default)]
pub struct SignIn {
    /// `app::login::sign_in_id`; empty for a bot's token.
    pub id: String,
    /// When it began (`refresh_token.created_at`, or a bot's `bot_token.created_at`); `None`
    /// when unknown, which every end of sign-ins and ban covers.
    pub began: Option<DateTime<Utc>>,
}

/// Why a connection closes after an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEnd {
    /// Its user was banned from the deployment (`app::user_ban`).
    Banned,
    /// Its sign-in ended (`app::login`): signed out, or revoked.
    SignedOut,
}

/// The sign-ins a `signInsEnded` event ends, by `app::login::sign_in_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EndedSignIns {
    /// The one sign-in that ended; without it, every one but `kept` did.
    ended: Option<String>,
    kept: Option<String>,
}

impl EndedSignIns {
    fn covers(&self, sign_in: &str) -> bool {
        match &self.ended {
            Some(ended) => ended == sign_in,
            None => self.kept.as_deref() != Some(sign_in),
        }
    }
}

/// One event for one connection.
pub struct Delivered {
    pub event: Arc<FeedEvent>,
    /// Whether it lets the connection's user view or do something in its community
    /// ([`FeedEvent::widens_in`]) they could not before: joining it, a role given, their
    /// community permissions grown, or a channel or category shown to them
    /// (`CommunityModel::widens`). Their client then asks again for what it was refused.
    pub widens: bool,
}

/// What a connection receives, in order.
pub enum Delivery {
    /// What it missed before it registered. Always first, and only once; left out when it
    /// missed nothing.
    CatchUp(Vec<Delivered>),
    /// The catch-up is over and what follows happens live. Always once, right after `CatchUp`
    /// or first when there was none, so the client knows the replay is written.
    CaughtUp,
    /// One event as it happens.
    Live(Delivered),
    /// One event from outside the stream (`app::typing`), which has no sequence.
    Ephemeral(Arc<FeedEvent>),
    /// One ephemeral event for every connection of this server at once
    /// (`EventFeed::tell_everyone`), serialized once for all of them.
    Notice(Arc<RawValue>),
}

/// A registered connection's end of the feed. Dropping it unregisters the connection. The
/// deliveries end when the server drops the connection for falling behind or for a gap.
pub struct Subscription {
    /// Whether `resume_after` was honoured; when not, the catch-up is the whole retained window.
    pub resumed: bool,
    /// Whether the catch-up delivered everything the connection may read of what it passed
    /// through. It did not when it had to leave out what the database's reading would have
    /// shown (`catch_up`), or when it passed through a community whose model was read from the
    /// database after a retained change to who views a channel there (`Models::adopt`); the
    /// client then reads its state again.
    pub replay_complete: bool,
    /// When the window the catch-up replayed begins, if that is later than `MAX_EVENT_AGE` ago
    /// (`Retained::replayed_since`): the client compares it with when it began reading its
    /// state. `None` when the whole window was there, or the connection resumed.
    pub replayed_since: Option<DateTime<Utc>>,
    pub deliveries: mpsc::Receiver<Delivery>,
    /// The shard the connection belongs to, told what its client has open.
    shard: mpsc::Sender<ShardCommand>,
    _registration: Registration,
}

/// The most channels one connection may say it has open.
pub const MAX_VIEWING: usize = aspen_wire::limits::LIMITS.viewing_channels as usize;

impl Subscription {
    /// The channels the connection's client has open (at most [`MAX_VIEWING`]), which alone it
    /// hears typing in: a client shows typing only where someone could answer. Each call
    /// replaces the last. Best-effort: when the shard is too busy to hear it, the client's next
    /// change says it again.
    pub fn viewing(&self, channels: impl IntoIterator<Item = ChannelId>) {
        let channels = channels.into_iter().take(MAX_VIEWING).collect();
        let _ = self
            .shard
            .try_send(ShardCommand::Viewing(self._registration.id, channels));
    }
}

struct Registration {
    id: u64,
    unregister: mpsc::UnboundedSender<u64>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        // The dispatcher is gone only when the server is shutting down.
        let _ = self.unregister.send(self.id);
    }
}

/// The handle connections register through; cheap to clone.
#[derive(Clone)]
pub struct EventFeed {
    registrations: mpsc::Sender<Register>,
    /// The routing shards, by index, which a connection's id picks.
    shards: Arc<[mpsc::Sender<ShardCommand>]>,
    unregister: mpsc::UnboundedSender<u64>,
    next_id: Arc<AtomicU64>,
    /// The sequence of the last stream message the dispatcher has taken in. Whatever a
    /// registration reads from the database after looking here, it reads after everything up
    /// to this was published (`Register::read_after`).
    seen: Arc<AtomicU64>,
    /// The communities the dispatcher holds models of, whose models a registration need not
    /// load.
    held: Held,
    queue_size: usize,
    /// How many streams each user and each client address hold open here, against the caps.
    pub caps: StreamCaps,
}

/// How many event streams each user and each client address hold open on this server, and the
/// most either may (`[limits] max_event_streams_per_user` and `max_event_streams_per_address`).
/// Counted in this process alone: a count kept elsewhere would outlive a server that stopped
/// without giving its streams back, while this one cannot, and a client holding streams on every
/// API server is still bounded by their number.
#[derive(Clone)]
pub struct StreamCaps {
    counts: Arc<Mutex<StreamCounts>>,
    per_user: usize,
    per_address: usize,
}

#[derive(Default)]
struct StreamCounts {
    users: HashMap<UserId, usize>,
    addresses: HashMap<String, usize>,
}

#[derive(Clone, PartialEq, Eq)]
enum StreamHolder {
    User(UserId),
    Address(String),
}

/// One stream's place under a cap, given back when dropped.
pub struct StreamHold {
    counts: Arc<Mutex<StreamCounts>>,
    holder: StreamHolder,
}

impl StreamCaps {
    pub fn new(limits: &crate::aspen_config::LimitsConfig) -> Self {
        Self {
            counts: Arc::default(),
            per_user: limits.max_event_streams_per_user.max(1),
            per_address: limits.max_event_streams_per_address.max(1),
        }
    }

    /// A place for one more stream of `user`'s, or `None` when they hold as many as they may.
    pub fn hold_user(&self, user: UserId) -> Option<StreamHold> {
        self.hold(StreamHolder::User(user), self.per_user)
    }

    /// A place for one more stream from the client address `address` (as the rate limits count
    /// it, `aspen_limits::ClientAddresses::key`), or `None` when it holds as many as it may.
    pub fn hold_address(&self, address: String) -> Option<StreamHold> {
        self.hold(StreamHolder::Address(address), self.per_address)
    }

    fn hold(&self, holder: StreamHolder, cap: usize) -> Option<StreamHold> {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        let count = match &holder {
            StreamHolder::User(user) => counts.users.entry(*user).or_default(),
            StreamHolder::Address(address) => counts.addresses.entry(address.clone()).or_default(),
        };
        if *count >= cap {
            return None;
        }
        *count += 1;
        Some(StreamHold {
            counts: self.counts.clone(),
            holder,
        })
    }
}

impl Drop for StreamHold {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        fn give_back<K: std::hash::Hash + Eq>(map: &mut HashMap<K, usize>, key: &K) {
            if let Some(count) = map.get_mut(key) {
                *count -= 1;
                if *count == 0 {
                    map.remove(key);
                }
            }
        }
        match &self.holder {
            StreamHolder::User(user) => give_back(&mut counts.users, user),
            StreamHolder::Address(address) => give_back(&mut counts.addresses, address),
        }
    }
}

struct Register {
    id: u64,
    user: UserId,
    sign_in: SignIn,
    communities: Vec<CommunityId>,
    roles: HashMap<CommunityId, HeldRoles>,
    moderator: bool,
    /// The DM partners whose profiles the connection follows, as the database had them.
    following: Following,
    /// Models of the communities, as the database had them, for those the dispatcher lacks.
    models: HashMap<CommunityId, CommunityModel>,
    /// The stream sequence everything above is known to have been read from the database
    /// after: what the dispatcher had taken in when the reading began (`EventFeed::seen`), or
    /// the resync a refused attempt was told to read again for (`Outcome::Reread`).
    read_after: u64,
    resume_after: Option<u64>,
    deliveries: mpsc::Sender<Delivery>,
    outcome: oneshot::Sender<Outcome>,
}

/// What became of a registration.
enum Outcome {
    /// Registered: whether `resume_after` was honoured, whether the catch-up was complete, and
    /// when its window begins if short (`Subscription`'s fields of the same names).
    Registered {
        resumed: bool,
        complete: bool,
        replayed_since: Option<DateTime<Utc>>,
    },
    /// The communities the connection reads once caught up whose models it must load before
    /// registering again.
    Load(Vec<CommunityId>),
    /// The stream retains a resync, at this sequence, of the user or of a community whose
    /// model the registration brought, and the registration is not known to have read the
    /// database after it: it reads everything again and registers as having read after it.
    Reread(u64),
    /// Refused: the stream retains an event before the resumed position that ends it.
    Ended(StreamEnd),
}

/// Why a connection could not be registered.
#[derive(Debug)]
pub enum Refused {
    /// Its sign-in ended, or its account was banned, by an event the stream still retains.
    Ended(StreamEnd),
    Failed(crate::Error),
}

impl From<crate::Error> for Refused {
    fn from(e: crate::Error) -> Self {
        Refused::Failed(e)
    }
}

/// How many times a connection registers before giving up. Each retry is for a community
/// joined in the moments since the last, whose model it loads, or for a resync retained since
/// it read the database, which it reads again.
const REGISTER_ATTEMPTS: usize = 3;

impl EventFeed {
    /// A feed that reads no events, for a server that holds no event stream connections (a
    /// private worker, `app::context::Role`). A connection registered with it is refused.
    pub fn idle() -> Self {
        let (registrations, _) = mpsc::channel(1);
        let (unregister, _) = mpsc::unbounded_channel();
        Self {
            registrations,
            shards: Arc::new([]),
            unregister,
            next_id: Arc::new(AtomicU64::new(0)),
            seen: Arc::new(AtomicU64::new(0)),
            held: Held::default(),
            queue_size: 1,
            caps: StreamCaps::new(&Default::default()),
        }
    }

    /// Starts the dispatcher on `bus`'s event stream, routing through `shards` tasks.
    /// `queue_size` bounds each connection's queue, `retained_bytes` the events kept for
    /// catching connections up, and `caps` how many streams each user and address may hold.
    pub fn start(
        bus: Bus,
        queue_size: usize,
        shards: usize,
        retained_bytes: usize,
        caps: StreamCaps,
        online: Arc<OnlineFeed>,
    ) -> Self {
        let (registrations, registrations_rx) = mpsc::channel(REGISTRATION_QUEUE);
        let (unregister, unregister_rx) = mpsc::unbounded_channel();
        let shards: Vec<mpsc::Sender<ShardCommand>> = (0..shards.max(1))
            .map(|_| {
                let (commands, commands_rx) = mpsc::channel(SHARD_QUEUE);
                tokio::spawn(route_shard(commands_rx, unregister.clone()));
                commands
            })
            .collect();
        let held: Arc<[mpsc::Sender<ShardCommand>]> = shards.clone().into();
        let seen = Arc::new(AtomicU64::new(0));
        let models_held = Held::default();
        tokio::spawn(dispatch(
            bus,
            shards,
            retained_bytes,
            registrations_rx,
            unregister_rx,
            Shared {
                seen: seen.clone(),
                held: models_held.clone(),
                online,
            },
        ));
        Self {
            registrations,
            shards: held,
            unregister,
            next_id: Arc::new(AtomicU64::new(0)),
            seen,
            held: models_held,
            // A catch-up and the `CaughtUp` after it are queued together before the connection
            // reads anything.
            queue_size: queue_size.max(2),
            caps,
        }
    }

    /// Hands `event` to every connection of this server, written as an `ephemeral` frame: for
    /// what every client here must hear of at once and the stream does not carry (the
    /// installed plugins changed). Serialized once; a connection whose queue is full misses it,
    /// as it would a relay.
    pub async fn tell_everyone(&self, event: &EphemeralEvent) {
        let payload: Arc<RawValue> = match serde_json::value::to_raw_value(event) {
            Ok(payload) => Arc::from(payload),
            Err(e) => {
                error!("a notice for every connection could not be serialized: {e}");
                return;
            }
        };
        for shard in self.shards.iter() {
            tell(shard, ShardCommand::Notice(payload.clone())).await;
        }
    }
}

/// What a registration reads from the database: the user's communities, the roles they hold
/// in each, the communities' models, whether they moderate the deployment, and whose profiles
/// they follow.
struct Read {
    communities: Vec<CommunityId>,
    roles: HashMap<CommunityId, HeldRoles>,
    models: HashMap<CommunityId, CommunityModel>,
    moderator: bool,
    following: Following,
}

impl Read {
    /// Reads it on a connection that goes back to the pool before the dispatcher is waited
    /// on, so a crowd of reconnections waiting their turn holds none. Only the models the
    /// dispatcher lacks are read: a model it lets go of before the registration reaches it is
    /// asked for again (`Outcome::Load`).
    async fn of(state: &GlobalServerContext, user: UserId) -> crate::Result<Read> {
        let mut conn = state.connection_pool.get().await?;
        let communities = memberships(conn.as_mut(), user).await?;
        let roles = member_roles(conn.as_mut(), user, &communities)
            .await?
            .into_iter()
            .map(|(community, roles)| (community, roles.into()))
            .collect();
        let models =
            CommunityModel::load(conn.as_mut(), &state.event_feed.held.lacking(&communities))
                .await?;
        let moderator = crate::deployment::is_moderator(conn.as_mut(), user).await?;
        let cap = state.config.limits.max_followed_dm_partners;
        let mut following = Following::new(cap);
        for (dm, people) in recent_dms(conn.as_mut(), user, cap).await? {
            following.follow(user, dm, &people);
        }
        Ok(Read {
            communities,
            roles,
            models,
            moderator,
            following,
        })
    }
}

/// Registers a connection of `user`'s, of the sign-in `sign_in`, resuming after `resume_after`
/// when that is still retained.
pub async fn subscribe(
    state: &GlobalServerContext,
    user: UserId,
    sign_in: SignIn,
    resume_after: Option<u64>,
) -> Result<Subscription, Refused> {
    let feed = &state.event_feed;
    let mut read_after = AtomicU64::load(&feed.seen, Ordering::Acquire);
    let mut read = Read::of(state, user).await?;
    let id = feed.next_id.fetch_add(1, Ordering::Relaxed);
    let (deliveries_tx, deliveries) = mpsc::channel(feed.queue_size);
    for _ in 0..REGISTER_ATTEMPTS {
        let (outcome_tx, outcome_rx) = oneshot::channel();
        feed.registrations
            .send(Register {
                id,
                user,
                sign_in: sign_in.clone(),
                communities: read.communities.clone(),
                roles: read.roles.clone(),
                moderator: read.moderator,
                following: read.following.clone(),
                models: std::mem::take(&mut read.models),
                read_after,
                resume_after,
                deliveries: deliveries_tx.clone(),
                outcome: outcome_tx,
            })
            .await
            .map_err(|_| crate::Error::EventFeedStopped)?;
        let Ok(outcome) = outcome_rx.await else {
            // Registration went no further; whatever the dispatcher counted for it is let go.
            let _ = feed.unregister.send(id);
            return Err(crate::Error::EventFeedStopped.into());
        };
        match outcome {
            Outcome::Registered {
                resumed,
                complete,
                replayed_since,
            } => {
                let Some(shard) = feed
                    .shards
                    .get((id % feed.shards.len().max(1) as u64) as usize)
                else {
                    return Err(crate::Error::EventFeedStopped.into());
                };
                return Ok(Subscription {
                    resumed,
                    replay_complete: complete,
                    replayed_since,
                    deliveries,
                    shard: shard.clone(),
                    _registration: Registration {
                        id,
                        unregister: feed.unregister.clone(),
                    },
                });
            }
            Outcome::Load(missing) => {
                // The dispatcher let go of the models it was handed that no other connection
                // reads, so the next attempt brings every one it lacks, not the missing alone.
                let mut wanted = read.communities.clone();
                wanted.extend(
                    missing
                        .into_iter()
                        .filter(|c| !read.communities.contains(c)),
                );
                let wanted = feed.held.lacking(&wanted);
                let mut conn = state
                    .connection_pool
                    .get()
                    .await
                    .map_err(crate::Error::from)?;
                read.models = CommunityModel::load(conn.as_mut(), &wanted).await?
            }
            Outcome::Reread(resync) => {
                read_after = resync.max(AtomicU64::load(&feed.seen, Ordering::Acquire));
                read = Read::of(state, user).await?;
            }
            Outcome::Ended(end) => return Err(Refused::Ended(end)),
        }
    }
    Err(crate::Error::EventFeedStopped.into())
}

/// A DM's people as an event on one of their own subjects leaves them: the DM made, or its
/// recipients changed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DmChange {
    channel: ChannelId,
    recipients: Vec<UserId>,
}

/// The DM partners whose profile events a connection follows (`SubjectOwner::Profile`): the
/// people in its user's most recent DMs, as many DMs as keep the partners within `cap`
/// (`[limits] max_followed_dm_partners`). A DM made or changed while the connection is open is
/// followed from then, the oldest DMs let go of past the cap, and one the user leaves is let go
/// of at once; a partner in another followed DM stays followed through it.
#[derive(Debug, Clone, Default)]
pub struct Following {
    cap: usize,
    /// Each followed DM's partners, and the DMs oldest first.
    dms: HashMap<ChannelId, Vec<UserId>>,
    recent: VecDeque<ChannelId>,
    /// How many followed DMs each partner is in.
    partners: HashMap<UserId, usize>,
}

/// Whom a change to a `Following` started and stopped following, for the index of who follows
/// whom (`Routes::by_profile`).
#[derive(Debug, Default, PartialEq, Eq)]
struct Followed {
    started: Vec<UserId>,
    stopped: Vec<UserId>,
}

impl Following {
    pub fn new(cap: usize) -> Self {
        Following {
            cap,
            ..Self::default()
        }
    }

    fn follows(&self, user: UserId) -> bool {
        self.partners.contains_key(&user)
    }

    fn partners(&self) -> impl Iterator<Item = UserId> + '_ {
        self.partners.keys().copied()
    }

    /// Follows `recipients` but `user` as the people of `dm`, the most recent DM, in place of
    /// whoever it held before; lets go of the oldest DMs while the partners exceed the cap.
    fn follow(&mut self, user: UserId, dm: ChannelId, recipients: &[UserId]) -> Followed {
        let mut changed = self.unfollow(dm);
        let people: Vec<UserId> = recipients.iter().copied().filter(|p| *p != user).collect();
        for partner in &people {
            let count = self.partners.entry(*partner).or_default();
            *count += 1;
            if *count == 1 {
                changed.started.push(*partner);
            }
        }
        self.dms.insert(dm, people);
        self.recent.push_back(dm);
        while self.partners.len() > self.cap {
            let Some(oldest) = self.recent.front().copied() else {
                break;
            };
            let gone = self.unfollow(oldest);
            changed.stopped.extend(gone.stopped);
        }
        // A partner let go of and followed again in one change is neither.
        changed
            .started
            .retain(|p| self.partners.contains_key(p) && !changed.stopped.contains(p));
        changed.stopped.retain(|p| !self.partners.contains_key(p));
        changed
    }

    /// Stops following `dm`'s people, but for those in another followed DM.
    fn unfollow(&mut self, dm: ChannelId) -> Followed {
        let mut changed = Followed::default();
        let Some(people) = self.dms.remove(&dm) else {
            return changed;
        };
        self.recent.retain(|c| *c != dm);
        for partner in people {
            if let Some(count) = self.partners.get_mut(&partner) {
                *count -= 1;
                if *count == 0 {
                    self.partners.remove(&partner);
                    changed.stopped.push(partner);
                }
            }
        }
        changed
    }

    /// Follows what `change`, on `user`'s own subject, leaves of a DM: its people when `user` is
    /// among them, and nobody when they have left it.
    fn apply(&mut self, user: UserId, change: &DmChange) -> Followed {
        if change.recipients.contains(&user) {
            self.follow(user, change.channel, &change.recipients)
        } else {
            self.unfollow(change.channel)
        }
    }
}

/// The people of `user`'s `dms` most recently active DMs (`dm_recipient.active_at`, through
/// `dm_recipient_by_activity`), the oldest DM first and each with everyone in it, `user`
/// included: what a connection follows the profiles of as it registers.
async fn recent_dms(
    conn: &mut AsyncPgConnection,
    user: UserId,
    dms: usize,
) -> crate::Result<Vec<(ChannelId, Vec<UserId>)>> {
    #[derive(diesel::QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        channel: ChannelId,
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        user: UserId,
    }
    if dms == 0 {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = diesel::sql_query(
        r#"
        SELECT other.channel, other."user" FROM (
            SELECT dr.channel, dr.active_at FROM dm_recipient dr
            JOIN channel c ON c.id = dr.channel
            WHERE dr."user" = $1 AND c.deleted_at IS NULL
            ORDER BY dr.active_at DESC, dr.channel DESC
            LIMIT $2
        ) recent
        JOIN dm_recipient other ON other.channel = recent.channel
        ORDER BY recent.active_at ASC, recent.channel ASC
        "#,
    )
    .bind::<diesel::sql_types::Uuid, _>(user.0)
    .bind::<diesel::sql_types::BigInt, _>(i64::try_from(dms).unwrap_or(i64::MAX))
    .load(conn)
    .await?;
    let mut grouped: Vec<(ChannelId, Vec<UserId>)> = Vec::new();
    for row in rows {
        match grouped.last_mut() {
            Some((dm, people)) if *dm == row.channel => people.push(row.user),
            _ => grouped.push((row.channel, vec![row.user])),
        }
    }
    Ok(grouped)
}

/// Whether `event`, of a community's, may reach `user` holding `roles` there: they hold the
/// permission it requires, if any, or made what it is about; and it names no channel, or they
/// may view the one it names, by `model` or, for an event that changes who may, by the model
/// before it (`event.before`); and likewise for the category it names. A channel a model does
/// not know (one not yet made, or deleted) nobody views by it. A deployment moderator reads
/// everything, and alone reads one whose restriction this build could not read
/// (`FeedEvent::unreadable`). Anything restricted reaches no one without a model.
fn may_read(
    event: &FeedEvent,
    model: Option<&CommunityModel>,
    user: UserId,
    roles: Option<&HeldRoles>,
    moderator: bool,
) -> bool {
    if moderator {
        return true;
    }
    if event.unreadable {
        return false;
    }
    if event.requires.is_none() && event.channel.is_none() && event.category.is_none() {
        return true;
    }
    let roles = roles.map_or(&[][..], |roles| &roles.0);
    let Some(model) = model else {
        return false;
    };
    if let Some(required) = event.requires
        && event.creator != Some(user)
        && !model.holds(user, roles, required)
    {
        return false;
    }
    let views = |model: &CommunityModel, channel: ChannelId| {
        model.knows(channel) && model.can_view(user, roles, channel)
    };
    let views_category = |model: &CommunityModel, category: CategoryId| {
        model.can_view_category(user, roles, category)
    };
    // A deleted category's overrides are gone from the model after it, which would show the
    // deletion to everyone; it reaches those who could view the category before.
    let deleted = matches!(event.change, Some(ModelChange::CategoryDeleted(_)));
    event.channel.is_none_or(|channel| {
        views(model, channel)
            || event
                .before
                .get()
                .is_some_and(|before| views(before, channel))
    }) && event.category.is_none_or(|category| {
        (!deleted && views_category(model, category))
            || event
                .before
                .get()
                .is_some_and(|before| views_category(before, category))
    })
}

/// Whether `event`, which reaches `user`, widens their access ([`Delivered::widens`]):
/// `roles` are those they held in its community before it, and `moderator` whether they
/// moderate the deployment, and so already view everything. On their own subject, a join or
/// a role given; on a community's, a change to its model that shows them more, judged on the
/// models before and after it.
fn widens(event: &FeedEvent, user: UserId, roles: Option<&HeldRoles>, moderator: bool) -> bool {
    let roles = roles.map_or(&[][..], |roles| &roles.0);
    match event.owner {
        SubjectOwner::User(_) => {
            matches!(event.membership, Some((_, true)))
                || event
                    .roles
                    .as_ref()
                    .is_some_and(|(_, now)| now.0.iter().any(|role| !roles.contains(role)))
        }
        SubjectOwner::Community(_) => {
            let (Some(change), Some(before), Some(after)) =
                (&event.change, event.before.get(), event.access.get())
            else {
                return false;
            };
            !moderator && after.widens(before, change, user, roles)
        }
        SubjectOwner::Profile(_) => false,
    }
}

/// The events the stream retains, by owner: the last `MAX_EVENT_AGE` of them, and at most
/// `cap` bytes of their text, past which the oldest go early (`event_retained_mib`).
struct Retained {
    by_owner: HashMap<SubjectOwner, VecDeque<Arc<FeedEvent>>>,
    /// Every retained event's owner and sequence, oldest first, for letting them go in order.
    order: VecDeque<(Instant, SubjectOwner, u64)>,
    /// The last sequence seen, 0 before any.
    last_sequence: u64,
    bytes: usize,
    /// The most bytes kept; 0 for no limit.
    cap: usize,
    /// The moment from which every event published is held until it ages out: when this
    /// process began reading, moved later by each event let go of early for the cap and by a
    /// gap, and earlier to the start of the window once the stream is read to its end and
    /// found not to have cut the window itself (`vouch_since`).
    holds_since: Instant,
}

impl Default for Retained {
    fn default() -> Self {
        Retained {
            by_owner: HashMap::new(),
            order: VecDeque::new(),
            last_sequence: 0,
            bytes: 0,
            cap: 0,
            holds_since: Instant::now(),
        }
    }
}

impl Retained {
    /// Takes `since` as the moment from which every event is held, when that is earlier than
    /// what is held from now.
    fn vouch_since(&mut self, since: Instant) {
        self.holds_since = self.holds_since.min(since);
    }

    /// How far back from `now` every event published is held, at most `MAX_EVENT_AGE`.
    fn coverage(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.holds_since)
            .min(MAX_EVENT_AGE)
    }

    /// When the retained window begins, if that is later than `MAX_EVENT_AGE` before `now`: a
    /// first connection's replay then covers less than a client assumes, and its `ready` frame
    /// says so (`replayedSince`). `None` when the whole window is held.
    fn replayed_since(&self, now: Instant) -> Option<DateTime<Utc>> {
        let whole = now
            .checked_sub(MAX_EVENT_AGE)
            .is_some_and(|edge| self.holds_since <= edge);
        if whole {
            return None;
        }
        let ago = chrono::Duration::from_std(now.saturating_duration_since(self.holds_since))
            .unwrap_or_default();
        Some(Utc::now() - ago)
    }

    /// The sequence of the oldest event retained, or the next to come when none is.
    fn first_sequence(&self) -> u64 {
        self.order
            .front()
            .map_or(self.last_sequence.saturating_add(1), |(_, _, sequence)| {
                *sequence
            })
    }

    fn with_cap(cap: usize) -> Self {
        Self {
            cap,
            ..Self::default()
        }
    }

    /// Whether the stream message at `sequence` does not follow the last one seen: messages
    /// between them were missed.
    fn gap_before(&self, sequence: u64) -> bool {
        self.last_sequence != 0 && self.last_sequence.checked_add(1) != Some(sequence)
    }

    /// Takes the stream message at `sequence` as seen though it held no event (`Skipped`),
    /// so the event after it is not taken for one that follows a gap.
    fn skip(&mut self, sequence: u64) {
        self.last_sequence = sequence;
    }

    fn push(&mut self, event: Arc<FeedEvent>) {
        self.last_sequence = event.sequence;
        self.bytes += event.payload.get().len();
        self.order
            .push_back((event.published, event.owner, event.sequence));
        self.by_owner
            .entry(event.owner)
            .or_default()
            .push_back(event);
        while self.cap > 0 && self.bytes > self.cap && self.order.len() > 1 {
            if let Some(published) = self.pop_oldest() {
                self.holds_since = self.holds_since.max(published);
            }
        }
    }

    fn evict(&mut self, now: Instant) {
        while let Some(&(published, _, _)) = self.order.front() {
            if now.duration_since(published) < MAX_EVENT_AGE {
                break;
            }
            self.pop_oldest();
        }
    }

    /// Lets go of the oldest event retained, answering when it was published. Catch-up then
    /// starts after it, and a client resuming from before it is told it did not resume
    /// (`start_after`).
    fn pop_oldest(&mut self) -> Option<Instant> {
        let (published, owner, _) = self.order.pop_front()?;
        if let Some(events) = self.by_owner.get_mut(&owner) {
            if let Some(event) = events.pop_front() {
                self.bytes -= event.payload.get().len();
            }
            if events.is_empty() {
                self.by_owner.remove(&owner);
            }
        }
        Some(published)
    }

    /// Forgets everything, as after a gap: nothing retained can be resumed across it, and
    /// nothing from before now is vouched for.
    fn clear(&mut self) {
        *self = Self {
            last_sequence: self.last_sequence,
            cap: self.cap,
            ..Self::default()
        };
    }

    /// `owner`'s retained events after `after`, oldest first.
    fn since(&self, owner: SubjectOwner, after: u64) -> impl Iterator<Item = &Arc<FeedEvent>> {
        Window::since(self, owner, after)
    }

    /// The newest resync retained on the subjects a registration of `user`'s leans on, if
    /// its database reading is not known to follow it (`read_after`): the user's own, and each
    /// of `adopting`, the communities whose models it brings and would have adopted. What was
    /// announced on a subject before its resync may not have happened, so only a reading taken
    /// after the resync can stand in for it ([`resync_floor`]).
    fn unvouched_resync(
        &self,
        user: UserId,
        adopting: impl IntoIterator<Item = CommunityId>,
        read_after: u64,
    ) -> Option<u64> {
        std::iter::once(SubjectOwner::User(user))
            .chain(adopting.into_iter().map(SubjectOwner::Community))
            .map(|owner| resync_floor(self.since(owner, 0)))
            .max()
            .filter(|newest| *newest > read_after)
    }

    /// Where a connection's catch-up starts and whether that honours `resume_after`: a position
    /// the stream still holds the next event after, and not ahead of it (which happens when the
    /// in-memory stream was recreated and its sequence restarted). `resume_after` is the
    /// client's to choose, so it is compared without arithmetic that could overflow.
    fn start_after(&self, resume_after: Option<u64>) -> (u64, bool) {
        let before_first = self.first_sequence().saturating_sub(1);
        match resume_after {
            Some(after) if after >= before_first && after <= self.last_sequence => (after, true),
            _ => (before_first, false),
        }
    }

    /// [`catch_up`] from everything retained.
    #[cfg(test)]
    fn catch_up(
        &self,
        user: UserId,
        sign_in: &SignIn,
        reading: Reading,
        after: u64,
        models: &HashMap<CommunityId, Arc<CommunityModel>>,
    ) -> Result<(Vec<Delivered>, Reading, bool), StreamEnd> {
        catch_up(self, user, sign_in, reading, after, models)
    }
}

/// Where a catch-up reads retained events: the dispatcher's whole window ([`Retained`]), or the
/// part of it one registration needs, taken as it registered ([`Snapshot`]).
trait Window {
    /// `owner`'s events after `after`, oldest first.
    fn since(&self, owner: SubjectOwner, after: u64) -> impl Iterator<Item = &Arc<FeedEvent>>;
}

impl Window for Retained {
    fn since(&self, owner: SubjectOwner, after: u64) -> impl Iterator<Item = &Arc<FeedEvent>> {
        let events = self.by_owner.get(&owner);
        let start = events.map_or(0, |events| events.partition_point(|e| e.sequence <= after));
        events
            .into_iter()
            .flat_map(move |events| events.range(start..))
    }
}

/// The retained events one registration's catch-up reads, taken by the dispatcher at the moment
/// it registers: every event on the user's own subject, and those of each community they may
/// read and each profile they may follow after where the catch-up starts. A routing shard
/// judges them while the dispatcher goes on routing, and since it adds the connection before
/// any event routed after, the connection receives each event once.
struct Snapshot {
    user: UserId,
    own: Vec<Arc<FeedEvent>>,
    communities: HashMap<CommunityId, Vec<Arc<FeedEvent>>>,
    profiles: HashMap<UserId, Vec<Arc<FeedEvent>>>,
}

impl Window for Snapshot {
    fn since(&self, owner: SubjectOwner, after: u64) -> impl Iterator<Item = &Arc<FeedEvent>> {
        let events: &[Arc<FeedEvent>] = match owner {
            SubjectOwner::User(user) if user == self.user => &self.own,
            SubjectOwner::Community(community) => {
                self.communities.get(&community).map_or(&[], Vec::as_slice)
            }
            SubjectOwner::Profile(user) => self.profiles.get(&user).map_or(&[], Vec::as_slice),
            SubjectOwner::User(_) => &[],
        };
        let start = events.partition_point(|e| e.sequence <= after);
        events[start..].iter()
    }
}

/// The sequence of the newest resync among `events`, one subject's retained events; 0 without
/// one. What the subject's events at or before it announced may not have happened
/// (`app::events::settle`), so they are never laid over what the database says: a membership,
/// a role, or a model read from the database after the resync (the dispatcher takes no other,
/// `Outcome::Reread`) already holds whatever of them did.
fn resync_floor<'a>(events: impl Iterator<Item = &'a Arc<FeedEvent>>) -> u64 {
    events
        .filter(|e| e.resync)
        .map(|e| e.sequence)
        .last()
        .unwrap_or(0)
}

/// What a connection of `user`'s, of the sign-in `sign_in`, reading what `reading` says
/// missed after `after`, and what it reads once it has caught up.
/// The database was read at some moment in the retained window, possibly before changes
/// published just ahead of it were committed, so every membership, role, and DM change of the
/// user's retained up to `after` is applied first (each sets a value, so applying one the
/// database already shows changes nothing), and those after it as they are passed. Channel
/// events are kept by the model attached to each, or `models`' for one routed before the
/// dispatcher held its community's. The profile events of the partners followed as the
/// catch-up starts, and of the people of each DM it passes, are delivered from where each is
/// followed.
///
/// The database may as well have been read after changes retained beyond `after` were
/// committed, so a community's events from before the user's own changes there are judged
/// as they stood then, not by what the database shows: before a join retained beyond
/// `after`, the user was not a member and reads nothing of the community; before a change
/// of their roles there, the roles they held are not known, so nothing of the community is
/// read; before a change of whether they moderate the deployment, they are taken not to.
/// What the last two leave out that the database's reading would have shown makes the
/// catch-up incomplete (the `bool`), and a resumed connection is then told it did not
/// resume, so that its client reads its state again.
///
/// The user's own events at or before a resync of theirs ([`resync_floor`]) are delivered
/// and change nothing of what the connection reads, which is the database's from there. What
/// the user read of a community before the resync is then not known, so nothing of a
/// community from at or before it is delivered, and a catch-up that leaves any of it out is
/// incomplete.
///
/// The session was checked against the database just as possibly before an end of the
/// sign-in or a ban was committed, so a retained event at or before `after` that ends the
/// connection refuses it, with why: resuming past it is not a way around it. One after
/// `after` is in the catch-up, which closes the connection once written.
fn catch_up(
    window: &impl Window,
    user: UserId,
    sign_in: &SignIn,
    reading: Reading,
    after: u64,
    models: &HashMap<CommunityId, Arc<CommunityModel>>,
) -> Result<(Vec<Delivered>, Reading, bool), StreamEnd> {
    let own = SubjectOwner::User(user);
    let Reading {
        communities: mut reading,
        mut roles,
        mut moderator,
        mut following,
    } = reading;
    let floor = resync_floor(window.since(own, 0));
    for e in window.since(own, 0).take_while(|e| e.sequence <= after) {
        // An end is not passed over for a resync after it: the session was not checked again
        // since, so whether it happened is not known, and it refuses.
        if let Some(end) = e.ends
            && e.reaches(sign_in)
        {
            return Err(end);
        }
        if e.sequence <= floor {
            continue;
        }
        apply_membership(&mut reading, &mut roles, e);
        moderator = e.moderator.unwrap_or(moderator);
        if let Some(dm) = &e.dm {
            following.apply(user, dm);
        }
    }
    // Where the user's own events begin to say what they read.
    let said_after = after.max(floor);
    // The user's own changes beyond `after`, each community's and the deployment's first.
    let mut joins_ahead = HashSet::new();
    let mut roles_ahead = HashSet::new();
    let mut moderation_ahead = false;
    let mut memberships_seen = HashSet::new();
    let mut roles_seen = HashSet::new();
    for e in window.since(own, said_after) {
        if let Some((community, joined)) = e.membership
            && memberships_seen.insert(community)
            && joined
        {
            joins_ahead.insert(community);
        }
        if let Some((community, _)) = &e.roles
            && roles_seen.insert(*community)
            && !joins_ahead.contains(community)
        {
            roles_ahead.insert(*community);
        }
        moderation_ahead |= e.moderator.is_some();
    }
    for community in &joins_ahead {
        reading.remove(community);
        roles.remove(community);
    }
    let mut complete = true;
    let mut owners = reading.clone();
    owners.extend(
        window
            .since(own, said_after)
            .filter_map(|e| e.membership)
            .filter(|(_, joined)| *joined)
            .map(|(community, _)| community),
    );
    let mut events: Vec<Arc<FeedEvent>> = window.since(own, after).cloned().collect();
    for community in owners {
        events.extend(
            window
                .since(SubjectOwner::Community(community), after)
                .cloned(),
        );
    }
    // Profiles followed as the catch-up starts and those of every DM it passes; whether each
    // event of theirs is read is decided where it falls.
    let mut profiles: HashSet<UserId> = following.partners().collect();
    for e in window.since(own, after) {
        if let Some(dm) = &e.dm {
            profiles.extend(dm.recipients.iter().copied().filter(|p| *p != user));
        }
    }
    for profile in profiles {
        events.extend(window.since(SubjectOwner::Profile(profile), after).cloned());
    }
    events.sort_unstable_by_key(|e| e.sequence);
    let mut delivered = Vec::with_capacity(events.len());
    for e in events {
        // Judged before a change of the user's own is applied, against what it changes.
        let widened = |roles: &HashMap<CommunityId, HeldRoles>, moderator: bool| {
            e.widens_in()
                .is_some_and(|community| widens(&e, user, roles.get(&community), moderator))
        };
        let kept = match e.owner {
            SubjectOwner::User(_) => {
                let widened = e.sequence > floor && widened(&roles, moderator);
                if e.sequence > floor {
                    apply_membership(&mut reading, &mut roles, &e);
                    if let Some((community, _)) = &e.roles {
                        roles_ahead.remove(community);
                    }
                    if let Some(now) = e.moderator {
                        moderator = now;
                        moderation_ahead = false;
                    }
                    if let Some(dm) = &e.dm {
                        following.apply(user, dm);
                    }
                }
                e.reaches(sign_in).then_some(widened)
            }
            SubjectOwner::Profile(profile) => following.follows(profile).then_some(false),
            SubjectOwner::Community(community) => {
                if !reading.contains(&community) {
                    None
                } else if e.sequence <= floor {
                    complete = false;
                    None
                } else {
                    let judged = |moderator| {
                        may_read(
                            &e,
                            e.access
                                .get()
                                .map(Arc::as_ref)
                                .or_else(|| models.get(&community).map(Arc::as_ref)),
                            user,
                            roles.get(&community),
                            moderator,
                        )
                    };
                    let as_read = judged(moderator);
                    let as_then = !roles_ahead.contains(&community)
                        && if moderation_ahead {
                            judged(false)
                        } else {
                            as_read
                        };
                    complete &= as_then || !as_read;
                    as_then.then(|| widened(&roles, moderator))
                }
            }
        };
        if let Some(widens) = kept {
            delivered.push(Delivered { event: e, widens });
        }
    }
    let caught_up = Reading {
        communities: reading,
        roles,
        moderator,
        following,
    };
    Ok((delivered, caught_up, complete))
}

/// The roles a member holds in a community besides everyone's, sorted and without repeats, so
/// that readers holding the same roles in any order share one decision in `Routes::route`,
/// which borrows them as its key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct HeldRoles(Vec<RoleId>);

impl From<Vec<RoleId>> for HeldRoles {
    fn from(mut roles: Vec<RoleId>) -> Self {
        roles.sort_unstable();
        roles.dedup();
        HeldRoles(roles)
    }
}

/// What a connection reads: its user's communities, the roles they hold in each besides
/// everyone's, whether they moderate the deployment, and whose profiles it follows.
#[derive(Clone)]
struct Reading {
    communities: HashSet<CommunityId>,
    roles: HashMap<CommunityId, HeldRoles>,
    moderator: bool,
    following: Following,
}

/// Applies what an event on the user's own subject changes about their memberships and roles.
fn apply_membership(
    reading: &mut HashSet<CommunityId>,
    roles: &mut HashMap<CommunityId, HeldRoles>,
    event: &FeedEvent,
) {
    match event.membership {
        Some((community, true)) => {
            reading.insert(community);
        }
        Some((community, false)) => {
            reading.remove(&community);
            roles.remove(&community);
        }
        None => {}
    }
    if let Some((community, held)) = &event.roles {
        roles.insert(*community, held.clone());
    }
}

struct Connection {
    user: UserId,
    sign_in: SignIn,
    communities: HashSet<CommunityId>,
    /// The roles the user holds in each community besides everyone's.
    roles: HashMap<CommunityId, HeldRoles>,
    /// Whether the user moderates the deployment.
    moderator: bool,
    /// The DM partners whose profile events it receives.
    following: Following,
    deliveries: mpsc::Sender<Delivery>,
    /// The channels its client has open, which it hears typing in ([`Subscription::viewing`]).
    viewing: HashSet<ChannelId>,
}

/// Who reads what, on this server.
#[derive(Default)]
struct Routes {
    connections: HashMap<u64, Connection>,
    by_user: HashMap<UserId, Vec<u64>>,
    by_community: HashMap<CommunityId, Vec<u64>>,
    /// The connections following each profile (`Connection::following`).
    by_profile: HashMap<UserId, Vec<u64>>,
}

impl Routes {
    fn add(&mut self, id: u64, connection: Connection) {
        self.by_user.entry(connection.user).or_default().push(id);
        for community in &connection.communities {
            self.by_community.entry(*community).or_default().push(id);
        }
        for profile in connection.following.partners() {
            self.by_profile.entry(profile).or_default().push(id);
        }
        self.connections.insert(id, connection);
    }

    fn remove(&mut self, id: u64) {
        let Some(connection) = self.connections.remove(&id) else {
            return;
        };
        remove_from(&mut self.by_user, connection.user, id);
        for community in connection.communities {
            remove_from(&mut self.by_community, community, id);
        }
        for profile in connection.following.partners() {
            remove_from(&mut self.by_profile, profile, id);
        }
    }

    /// Follows, on connection `id`, what `change` leaves of a DM of its user's.
    fn follow_dm(&mut self, id: u64, change: &DmChange) {
        let Some(connection) = self.connections.get_mut(&id) else {
            return;
        };
        let changed = connection.following.apply(connection.user, change);
        for profile in changed.stopped {
            remove_from(&mut self.by_profile, profile, id);
        }
        for profile in changed.started {
            self.by_profile.entry(profile).or_default().push(id);
        }
    }

    /// Hands `payload`, one ephemeral event, to every connection; one whose queue is full goes
    /// without it, as without a relay.
    fn tell_everyone(&self, payload: &Arc<RawValue>) {
        for connection in self.connections.values() {
            let _ = connection
                .deliveries
                .try_send(Delivery::Notice(payload.clone()));
        }
    }

    fn join(&mut self, id: u64, community: CommunityId) {
        if let Some(connection) = self.connections.get_mut(&id)
            && connection.communities.insert(community)
        {
            self.by_community.entry(community).or_default().push(id);
        }
    }

    fn leave(&mut self, id: u64, community: CommunityId) {
        if let Some(connection) = self.connections.get_mut(&id)
            && connection.communities.remove(&community)
        {
            remove_from(&mut self.by_community, community, id);
        }
    }

    /// Sends `event` to every connection that reads it and may view the channel it names, and
    /// applies any membership or role change it carries. Returns the connections that must be
    /// dropped: those whose queue is full.
    fn route(&mut self, event: &Arc<FeedEvent>) -> Vec<u64> {
        let readers = match event.owner {
            SubjectOwner::User(user) => self.by_user.get(&user),
            SubjectOwner::Profile(user) => self.by_profile.get(&user),
            SubjectOwner::Community(community) => self.by_community.get(&community),
        };
        let Some(readers) = readers else {
            return Vec::new();
        };
        let readers = readers.clone();
        // Readers holding the same roles see the same; each set is decided once, apart from the
        // one who made what the event is about.
        let mut decided: HashMap<(bool, bool, &[RoleId]), bool> = HashMap::new();
        // Whether it widens each set's access, decided likewise for an event that changes the
        // model, apart from moderators, whom it never widens, and whoever owns the community
        // before or after it.
        let mut widening: HashMap<(bool, Option<UserId>, &[RoleId]), bool> = HashMap::new();
        let mut slow = Vec::new();
        for id in &readers {
            let Some(connection) = self.connections.get(id) else {
                continue;
            };
            if !event.reaches(&connection.sign_in)
                || event
                    .unseen_by
                    .as_ref()
                    .is_some_and(|unseen| unseen.contains(&connection.user))
                || event
                    .place
                    .is_some_and(|place| !connection.viewing.contains(&place))
            {
                continue;
            }
            if event.unreadable {
                // Decided apart from the role sets below, whose key takes an owner for a
                // moderator.
                if !connection.moderator {
                    continue;
                }
            } else if let SubjectOwner::Community(community) = event.owner
                && (event.channel.is_some() || event.category.is_some() || event.requires.is_some())
            {
                let model = event.access.get().map(Arc::as_ref);
                let roles = connection.roles.get(&community);
                let key = (
                    connection.moderator || model.is_some_and(|m| m.is_owner(connection.user)),
                    event.creator == Some(connection.user),
                    roles.map_or(&[][..], |roles| &roles.0),
                );
                let visible = *decided.entry(key).or_insert_with(|| {
                    may_read(event, model, connection.user, roles, connection.moderator)
                });
                if !visible {
                    continue;
                }
            }
            let delivery = if event.ephemeral {
                Delivery::Ephemeral(event.clone())
            } else {
                let widens = match event.owner {
                    SubjectOwner::Community(community) if event.change.is_some() => {
                        let roles = connection.roles.get(&community);
                        let held = roles.map_or(&[][..], |roles| &roles.0);
                        let owns = [event.access.get(), event.before.get()]
                            .into_iter()
                            .flatten()
                            .any(|m| m.is_owner(connection.user));
                        *widening
                            .entry((connection.moderator, owns.then_some(connection.user), held))
                            .or_insert_with(|| {
                                widens(event, connection.user, roles, connection.moderator)
                            })
                    }
                    SubjectOwner::User(_) => event.widens_in().is_some_and(|community| {
                        widens(
                            event,
                            connection.user,
                            connection.roles.get(&community),
                            connection.moderator,
                        )
                    }),
                    SubjectOwner::Community(_) | SubjectOwner::Profile(_) => false,
                };
                Delivery::Live(Delivered {
                    event: event.clone(),
                    widens,
                })
            };
            match connection.deliveries.try_send(delivery) {
                Ok(()) => {}
                // What happens and is never kept is not worth a connection's resuming.
                Err(mpsc::error::TrySendError::Full(_)) if event.ephemeral => {}
                Err(mpsc::error::TrySendError::Full(_)) => slow.push(*id),
                // The connection is ending; its unregistration is on the way.
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        }
        if let SubjectOwner::User(_) = event.owner {
            for id in readers {
                if let Some((community, joined)) = event.membership {
                    if joined {
                        self.join(id, community);
                    } else {
                        self.leave(id, community);
                    }
                }
                if let Some(connection) = self.connections.get_mut(&id) {
                    if let Some((community, false)) = event.membership {
                        connection.roles.remove(&community);
                    }
                    if let Some((community, held)) = &event.roles {
                        connection.roles.insert(*community, held.clone());
                    }
                    if let Some(moderator) = event.moderator {
                        connection.moderator = moderator;
                    }
                }
                if let Some(dm) = &event.dm {
                    self.follow_dm(id, dm);
                }
            }
        }
        slow
    }

    fn drop_all(&mut self, reason: &'static str) {
        let dropped = self.connections.len();
        if dropped > 0 {
            metrics::counter!(aspen_metrics::api::EVENT_STREAMS_DROPPED, "reason" => reason)
                .increment(dropped as u64);
        }
        *self = Self::default();
    }
}

/// What a shard needs to catch a connection up before adding it: the events it may have
/// missed, what it read as they begin, where the catch-up starts and whether that is where the
/// client asked to resume, the models of its communities and whether they vouch for the window,
/// when the window begins if short, and where to say how it went.
struct CatchingUp {
    snapshot: Snapshot,
    initial: Reading,
    after: u64,
    resumed: bool,
    models: HashMap<CommunityId, Arc<CommunityModel>>,
    /// Whether every model the catch-up judges by stood as it does at each retained event: not
    /// when one was read from the database after a retained change to who views a channel
    /// (`Models::adopt`), which the events before it then carry as their moment's.
    models_complete: bool,
    replayed_since: Option<DateTime<Utc>>,
    outcome: oneshot::Sender<Outcome>,
}

/// The retained event on the user's own subject, at or before `after`, that ends a connection
/// of `sign_in`, if one does: resuming past it is not a way around it.
fn ended_by(own: &[Arc<FeedEvent>], sign_in: &SignIn, after: u64) -> Option<StreamEnd> {
    own.iter()
        .take_while(|e| e.sequence <= after)
        .find_map(|e| e.ends.filter(|_| e.reaches(sign_in)))
}

/// What a connection reads once caught up: `initial` with every membership, role,
/// moderation, and DM change of the user's own retained events applied in order, but those at
/// or before a resync of theirs ([`resync_floor`]), as [`catch_up`] leaves it.
fn reading_after(initial: &Reading, own: &[Arc<FeedEvent>], user: UserId) -> Reading {
    let mut reading = initial.clone();
    let floor = resync_floor(own.iter());
    for e in own.iter().filter(|e| e.sequence > floor) {
        apply_membership(&mut reading.communities, &mut reading.roles, e);
        reading.moderator = e.moderator.unwrap_or(reading.moderator);
        if let Some(dm) = &e.dm {
            reading.following.apply(user, dm);
        }
    }
    reading
}

/// What the dispatcher tells a routing shard, in stream order.
enum ShardCommand {
    Route(Arc<FeedEvent>),
    /// Catches a connection up, then adds it.
    Add(u64, Box<Connection>, Box<CatchingUp>),
    /// The channels a connection's client has open.
    Viewing(u64, HashSet<ChannelId>),
    Remove(u64),
    /// Drops one connection, which then resumes: it joined a community whose model this
    /// server does not hold.
    Resync(u64),
    /// One ephemeral event for every connection (`EventFeed::tell_everyone`).
    Notice(Arc<RawValue>),
    DropAll(&'static str),
}

/// Sends a shard a command. A shard ends only with the server, so a failed send means it is
/// shutting down.
async fn tell(shard: &mpsc::Sender<ShardCommand>, command: ShardCommand) {
    let _ = shard.send(command).await;
}

/// Hands each shard what a relay (`app::typing::Relay`) carries. A relay is ephemeral, so a
/// shard whose queue is full goes without it rather than holding up the dispatcher, and with it
/// the stream's events, behind relays.
fn route_relays(payload: &[u8], models: &Models, shards: &[mpsc::Sender<ShardCommand>]) {
    for event in relayed_events(payload, models) {
        let event = Arc::new(event);
        for to in shards {
            let _ = to.try_send(ShardCommand::Route(event.clone()));
        }
    }
}

/// One routing shard: the connections whose id falls to it, and the events they read. A
/// connection it could not add is given back to the dispatcher through `unregister`.
async fn route_shard(
    mut commands: mpsc::Receiver<ShardCommand>,
    unregister: mpsc::UnboundedSender<u64>,
) {
    let mut routes = Routes::default();
    while let Some(command) = commands.recv().await {
        match command {
            ShardCommand::Route(event) => {
                let started = Instant::now();
                for id in routes.route(&event) {
                    routes.remove(id);
                    metrics::counter!(aspen_metrics::api::EVENT_STREAMS_DROPPED, "reason" => "slow")
                        .increment(1);
                }
                metrics::histogram!(aspen_metrics::api::EVENT_ROUTE_DURATION)
                    .record(started.elapsed().as_secs_f64());
            }
            ShardCommand::Add(id, connection, catching_up) => {
                if add_caught_up(&mut routes, id, *connection, *catching_up).is_err() {
                    let _ = unregister.send(id);
                }
            }
            ShardCommand::Remove(id) => routes.remove(id),
            ShardCommand::Viewing(id, channels) => {
                if let Some(connection) = routes.connections.get_mut(&id) {
                    connection.viewing = channels;
                }
            }
            ShardCommand::Resync(id) => {
                routes.remove(id);
                metrics::counter!(aspen_metrics::api::EVENT_STREAMS_DROPPED, "reason" => "resync")
                    .increment(1);
            }
            ShardCommand::Notice(payload) => routes.tell_everyone(&payload),
            ShardCommand::DropAll(reason) => routes.drop_all(reason),
        }
    }
}

/// Catches `connection` up from what it missed and adds it, telling its subscriber whether it
/// resumed; an error when it went no further (its subscriber is gone, or its sign-in ended).
fn add_caught_up(
    routes: &mut Routes,
    id: u64,
    connection: Connection,
    catching_up: CatchingUp,
) -> Result<(), ()> {
    let started = Instant::now();
    let CatchingUp {
        snapshot,
        initial,
        after,
        resumed,
        models,
        models_complete,
        replayed_since,
        outcome,
    } = catching_up;
    let caught_up = catch_up(
        &snapshot,
        connection.user,
        &connection.sign_in,
        initial,
        after,
        &models,
    );
    metrics::histogram!(aspen_metrics::api::EVENT_CATCH_UP_DURATION)
        .record(started.elapsed().as_secs_f64());
    let (missed, _, complete) = match caught_up {
        Ok(caught_up) => caught_up,
        Err(end) => {
            let _ = outcome.send(Outcome::Ended(end));
            return Err(());
        }
    };
    if !missed.is_empty()
        && connection
            .deliveries
            .try_send(Delivery::CatchUp(missed))
            .is_err()
    {
        return Err(());
    }
    if connection.deliveries.try_send(Delivery::CaughtUp).is_err() {
        return Err(());
    }
    outcome
        .send(Outcome::Registered {
            resumed,
            complete: complete && models_complete,
            replayed_since,
        })
        .map_err(|_| ())?;
    routes.add(id, connection);
    Ok(())
}

fn remove_from<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Vec<u64>>, key: K, id: u64) {
    if let Some(ids) = map.get_mut(&key) {
        if let Some(i) = ids.iter().position(|x| *x == id) {
            ids.swap_remove(i);
        }
        if ids.is_empty() {
            map.remove(&key);
        }
    }
}

/// Opens the server's reading of the event stream from `start`, retried until the bus answers.
/// Returns it with how many events it has to deliver before it reaches the end of the stream.
async fn reopen(bus: &Bus, start: Start) -> (Ordered, u64) {
    let mut wait = Duration::from_millis(250);
    loop {
        match bus.ordered(ASPEN_NATS_STREAM_NAME, start).await {
            Ok(opened) => return opened,
            Err(e) => {
                error!("could not open the event feed's consumer, retrying: {e}");
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(5));
            }
        }
    }
}

/// What an event's payload tells the feed itself, by whose subject it is on: each field is
/// the [`FeedEvent`] field of its name.
#[derive(Default)]
struct Glanced {
    membership: Option<(CommunityId, bool)>,
    roles: Option<(CommunityId, HeldRoles)>,
    moderator: Option<bool>,
    dm: Option<DmChange>,
    change: Option<ModelChange>,
    ends: Option<StreamEnd>,
    sign_ins: Option<EndedSignIns>,
    ends_at: Option<DateTime<Utc>>,
    resync: bool,
    email_unverified: Option<bool>,
}

impl Glanced {
    /// Reads `payload`, a serialized `ServerEvent` of the kind `kind` (`events::kind_in`)
    /// published on `owner`'s subject. Each kind is decided by name, and only those that tell
    /// the feed more than their kind are decoded, each as its own entity's events. One this
    /// build cannot decode, as a newer server may publish, tells it nothing more.
    fn read(owner: SubjectOwner, kind: Option<ServerEventKind>, payload: &str) -> Glanced {
        let Some(kind) = kind else {
            return Glanced::default();
        };
        match owner {
            SubjectOwner::Community(_) => Glanced {
                change: ModelChange::read(kind, payload),
                resync: kind == ServerEventKind::CommunityResync,
                ..Glanced::default()
            },
            SubjectOwner::User(user) => Glanced::own(user, kind, payload).unwrap_or_default(),
            // A resync of a user is announced on their own subject, not their profile's, and
            // nothing a profile subject carries changes what a connection reads.
            SubjectOwner::Profile(_) => Glanced::default(),
        }
    }

    /// What an event on `user`'s own subject tells the feed: a membership of theirs made or
    /// ended and the roles they now hold there, a DM of theirs made or whose people changed,
    /// whether they now moderate the deployment, an end of their sign-ins or a ban, a change to
    /// their email account, and a resync of them.
    fn own(user: UserId, kind: ServerEventKind, payload: &str) -> Option<Glanced> {
        use crate::deployment::DeploymentPermission;
        use ServerEventKind as K;
        let none = Glanced::default();
        // A kind with no events of its own type is decoded whole, as the variant it names.
        let whole = || serde_json::from_str::<ServerEvent>(payload).ok();
        Some(match kind {
            K::UserCommunity => Glanced::membership(user, serde_json::from_str(payload).ok()?),
            K::Channel => Glanced::dm(serde_json::from_str(payload).ok()?),
            K::DeploymentAccessChanged => {
                let ServerEvent::DeploymentAccessChanged { permissions } = whole()? else {
                    return None;
                };
                Glanced {
                    moderator: Some(
                        permissions.contains(&DeploymentPermission::ModerateCommunities),
                    ),
                    ..none
                }
            }
            K::SignInsEnded => {
                let ServerEvent::SignInsEnded { ended, kept, at } = whole()? else {
                    return None;
                };
                Glanced {
                    ends: Some(StreamEnd::SignedOut),
                    sign_ins: Some(EndedSignIns { ended, kept }),
                    ends_at: Some(at),
                    ..none
                }
            }
            K::AccountBanned => {
                let ServerEvent::AccountBanned { at, .. } = whole()? else {
                    return None;
                };
                Glanced {
                    ends: Some(StreamEnd::Banned),
                    ends_at: Some(at),
                    ..none
                }
            }
            K::EmailAccountChanged => {
                let ServerEvent::EmailAccountChanged { unverified, .. } = whole()? else {
                    return None;
                };
                Glanced {
                    email_unverified: Some(unverified),
                    ..none
                }
            }
            K::UserResync => Glanced {
                resync: true,
                ..none
            },
            // What tells the feed nothing beyond its kind; a community's resync is on its own
            // subject.
            K::CommunityResync
            | K::User
            | K::UserPreferencesChanged
            | K::SecurityChanged
            | K::ChannelRead
            | K::ChannelMarkedUnread
            | K::AttachmentPreviewed
            | K::AttachmentChanged
            | K::HeldMessagePosted
            | K::HeldMessageFailed
            | K::HeldMessageCancelled
            | K::HeldMessageChanged
            | K::ScheduledMessageChanged
            | K::BulkBanChanged
            | K::ReportsChanged
            | K::CategoryCollapseChanged
            | K::BotCommandsChanged
            | K::BotCommandInvoked
            | K::UserBlockChanged
            | K::ForeignDmJoined
            | K::ChannelMuteChanged
            | K::CategoryMuteChanged
            | K::PresenceOverrideChanged
            | K::NotificationSettingChanged
            | K::SavedMessageChanged
            | K::ThreadFollowChanged
            | K::PollVotesChanged
            | K::ForeignDeploymentsChanged
            | K::Message
            | K::Poll
            | K::Pin
            | K::React
            | K::Category
            | K::Community
            | K::CustomEmoji
            | K::Role
            | K::ChannelOverride
            | K::CategoryOverride
            | K::VoiceSession
            | K::VoiceParticipant
            | K::VoiceRing
            | K::VoiceSessionEnded
            | K::VoiceSpeaking
            | K::CommunityBan
            | K::VoiceMute
            | K::MessageAnnotation
            | K::UserAnnotation
            | K::CommunityPlugin
            | K::PluginNotice
            | K::PluginEvent
            | K::Invite => none,
        })
    }

    /// What a membership event on `user`'s own subject tells the feed: one of theirs made or
    /// ended, and the roles they now hold there.
    fn membership(user: UserId, event: UserCommunityEvent) -> Glanced {
        let none = Glanced::default();
        match event {
            UserCommunityEvent::Create(membership) if membership.user == user => Glanced {
                membership: Some((membership.community, true)),
                roles: Some((membership.community, membership.roles.into())),
                ..none
            },
            UserCommunityEvent::Update {
                community,
                user: member,
                roles,
                ..
            } if member == user => Glanced {
                roles: roles.map(|roles| (community, roles.into())),
                ..none
            },
            UserCommunityEvent::Delete {
                community,
                user: member,
            } if member == user => Glanced {
                membership: Some((community, false)),
                ..none
            },
            // Someone else's membership, as a community's subject carries it.
            UserCommunityEvent::Create(_)
            | UserCommunityEvent::Update { .. }
            | UserCommunityEvent::Delete { .. } => none,
        }
    }

    /// What a channel event on a user's own subject tells the feed: a DM of theirs made, or
    /// whose people changed.
    fn dm(event: ChannelEvent) -> Glanced {
        use crate::channel::ChannelType;
        let dm = match event {
            ChannelEvent::Create(channel) => {
                matches!(channel.ty, ChannelType::Dm | ChannelType::GroupDm).then_some(DmChange {
                    channel: channel.id,
                    recipients: channel.recipients,
                })
            }
            ChannelEvent::Update { id, recipients, .. } => recipients.map(|recipients| DmChange {
                channel: id,
                recipients,
            }),
            ChannelEvent::Delete { .. } => None,
        };
        Glanced {
            dm,
            ..Glanced::default()
        }
    }
}

/// A restricting header that was there and could not be read.
struct Unreadable;

/// The value of the header `name`, which restricts who receives an event: `Ok(None)` without
/// the header, and `Err` with one this build cannot read, which must not pass for none.
fn restricting<T: std::str::FromStr>(
    headers: &aspen_bus::Headers,
    name: &str,
) -> Result<Option<T>, Unreadable> {
    match headers.get(name) {
        None => Ok(None),
        Some(value) => value.parse().map(Some).map_err(|_| Unreadable),
    }
}

/// A delivered message that is not an event this build reads: a subject shape or a payload
/// this build does not know, as a newer server on the same stream may publish. Its place is
/// known, so the stream is still read whole.
struct Skipped {
    sequence: u64,
    pending: u64,
}

/// Reads a delivered message into an event and how many messages are still to be delivered.
fn read(message: &aspen_bus::StreamMessage) -> Result<(FeedEvent, u64), Skipped> {
    let skipped = Skipped {
        sequence: message.sequence,
        pending: message.pending,
    };
    let Some(owner) = subject_owner(message.subject.as_str()) else {
        warn!(subject = %message.subject, "event on a subject with no owner");
        return Err(skipped);
    };
    let payload = match std::str::from_utf8(&message.payload)
        .map_err(|e| e.to_string())
        .and_then(|s| RawValue::from_string(s.to_owned()).map_err(|e| e.to_string()))
    {
        Ok(payload) => payload,
        Err(e) => {
            error!("event stream message was not JSON text: {e}");
            return Err(skipped);
        }
    };
    let headers = &message.headers;
    let kind = kind_in(headers.get(EVENT_HEADER), payload.get());
    let Glanced {
        membership,
        roles,
        moderator,
        dm,
        change,
        ends,
        sign_ins,
        ends_at,
        resync,
        email_unverified,
    } = Glanced::read(owner, kind, payload.get());
    let channel = restricting::<uuid::Uuid>(headers, CHANNEL_HEADER);
    let category = restricting::<uuid::Uuid>(headers, CATEGORY_HEADER);
    let requires = restricting::<Permission>(headers, REQUIRES_HEADER);
    let unreadable = matches!(owner, SubjectOwner::Community(_))
        && (channel.is_err() || category.is_err() || requires.is_err());
    if unreadable {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            warn!(
                subject = %message.subject,
                "an event's restricting header could not be read, so it reaches deployment \
                 moderators alone; a newer server on the same stream may have published it \
                 (logged once)"
            );
        });
    }
    let channel = channel.ok().flatten().map(ChannelId);
    let category = category.ok().flatten().map(CategoryId);
    let requires = requires.ok().flatten().map(Permission::bits);
    // Its creator only adds a reader to those `requires` allows, so one that cannot be read
    // narrows.
    let creator = headers
        .get(CREATOR_HEADER)
        .and_then(|id| id.parse().ok())
        .map(UserId);
    let age = (time::OffsetDateTime::now_utc() - message.published).clamp(
        time::Duration::ZERO,
        time::Duration::try_from(MAX_EVENT_AGE).unwrap_or_default(),
    );
    let published = Instant::now()
        .checked_sub(age.try_into().unwrap_or_default())
        .unwrap_or_else(Instant::now);
    let event_id = headers
        .get(crate::events::EVENT_ID_HEADER)
        .map(str::to_string);
    Ok((
        FeedEvent {
            sequence: message.sequence,
            event_id,
            payload,
            owner,
            membership,
            roles,
            moderator,
            dm,
            channel,
            category,
            requires,
            creator,
            unreadable,
            change,
            access: OnceLock::new(),
            before: OnceLock::new(),
            published,
            ends,
            sign_ins,
            ends_at,
            resync,
            email_unverified,
            ephemeral: false,
            unseen_by: None,
            place: None,
            frame: OnceLock::new(),
            widening_frame: OnceLock::new(),
        },
        message.pending,
    ))
}

/// Which communities the dispatcher holds a model of, as registrations read it before reading
/// the database, so that a reconnect storm loads each model once rather than once a
/// connection. Written by the dispatcher alone, through [`HeldModels`].
#[derive(Clone, Default)]
struct Held(Arc<RwLock<HashSet<CommunityId>>>);

impl Held {
    /// Those of `communities` whose models the dispatcher lacks.
    fn lacking(&self, communities: &[CommunityId]) -> Vec<CommunityId> {
        let held = self.0.read().unwrap_or_else(|e| e.into_inner());
        communities
            .iter()
            .filter(|c| !held.contains(c))
            .copied()
            .collect()
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashSet<CommunityId>> {
        self.0.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// The dispatcher's models, by community. Every model taken in or let go of is shown in its
/// [`Held`] in the same call, so the two never differ.
#[derive(Default)]
struct HeldModels {
    by_community: HashMap<CommunityId, Arc<CommunityModel>>,
    shown: Held,
}

impl HeldModels {
    /// No models, shown through `shown`, which is emptied.
    fn showing(shown: Held) -> Self {
        shown.write().clear();
        HeldModels {
            by_community: HashMap::new(),
            shown,
        }
    }

    fn get(&self, community: CommunityId) -> Option<&Arc<CommunityModel>> {
        self.by_community.get(&community)
    }

    fn get_mut(&mut self, community: CommunityId) -> Option<&mut Arc<CommunityModel>> {
        self.by_community.get_mut(&community)
    }

    fn contains(&self, community: CommunityId) -> bool {
        self.by_community.contains_key(&community)
    }

    fn insert(&mut self, community: CommunityId, model: Arc<CommunityModel>) {
        self.shown.write().insert(community);
        self.by_community.insert(community, model);
    }

    fn remove(&mut self, community: CommunityId) {
        self.shown.write().remove(&community);
        self.by_community.remove(&community);
    }

    fn retain(&mut self, mut keep: impl FnMut(&CommunityId) -> bool) {
        let mut shown = self.shown.write();
        self.by_community.retain(|community, _| {
            let kept = keep(community);
            if !kept {
                shown.remove(community);
            }
            kept
        });
    }
}

/// The dispatcher's account of which communities its connections read, so that it holds a
/// model for each and only those.
#[derive(Default)]
struct Models {
    models: HeldModels,
    /// For a community whose model was adopted after a retained change to who views a channel
    /// or category there, the newest such event's sequence: the snapshot already reflected it,
    /// so the events before it carry a model newer than their moment, and a catch-up through
    /// the community from before it is incomplete (`CatchingUp::models_complete`). Dropped
    /// with the model.
    adopted_over: HashMap<CommunityId, u64>,
    /// How many registered connections read each community.
    readers: HashMap<CommunityId, usize>,
    /// Each registered connection's user and the communities it reads.
    connections: HashMap<u64, (UserId, HashSet<CommunityId>)>,
    by_user: HashMap<UserId, Vec<u64>>,
}

impl Models {
    /// No models, shown to registrations through `held`.
    fn showing(held: Held) -> Self {
        Models {
            models: HeldModels::showing(held),
            ..Self::default()
        }
    }

    /// Takes `snapshot` as `community`'s model unless one is held already, bringing it up to
    /// date with every retained event of the community and attaching to each one routed
    /// without a model the model as it stood there, so a catch-up judges it by the permissions
    /// of its moment rather than today's. A change the snapshot already reflects (the database
    /// was read after it) is noted in `adopted_over` when it is to who views a channel or
    /// category: the model before it is then lost, and with it whom the change took a view
    /// from. A creation is not: nobody viewed the channel before it.
    ///
    /// A change at or before a resync of the community ([`resync_floor`]) may not have
    /// happened and is not applied: the snapshot, read after the resync, is attached to its
    /// event as it is, and noted in `adopted_over` as one the snapshot already reflects.
    fn adopt(&mut self, retained: &Retained, community: CommunityId, snapshot: CommunityModel) {
        if self.models.contains(community) {
            return;
        }
        let mut model = Arc::new(snapshot);
        let mut over = None;
        let owner = SubjectOwner::Community(community);
        let floor = resync_floor(retained.since(owner, 0));
        for e in retained.since(owner, 0) {
            let changed = if e.sequence > floor {
                apply_and_attach(&mut model, e)
            } else {
                attach(&model, e);
                e.change.as_ref().map(|_| false)
            };
            let views = (e.channel.is_some() || e.category.is_some())
                && !matches!(e.change, Some(ModelChange::ChannelCreated { .. }));
            if changed == Some(false) && views {
                over = Some(e.sequence);
            }
        }
        self.models.insert(community, model);
        if let Some(sequence) = over {
            self.adopted_over.insert(community, sequence);
        }
    }

    /// Whether every model of `communities` stood as it does at each retained event after
    /// `after`: a catch-up through them from there judges each event by its moment.
    fn vouch_for(&self, communities: &HashSet<CommunityId>, after: u64) -> bool {
        !communities.iter().any(|community| {
            self.adopted_over
                .get(community)
                .is_some_and(|over| *over > after)
        })
    }

    fn forget(&mut self, community: CommunityId) {
        self.models.remove(community);
        self.adopted_over.remove(&community);
    }

    /// Lets go of the models no registered connection reads.
    fn release_unread(&mut self) {
        let readers = &self.readers;
        self.models
            .retain(|community| readers.get(community).is_some_and(|n| *n > 0));
        let models = &self.models;
        self.adopted_over
            .retain(|community, _| models.contains(*community));
    }

    fn read(&mut self, community: CommunityId) {
        *self.readers.entry(community).or_default() += 1;
    }

    fn unread(&mut self, community: CommunityId) {
        if let Some(n) = self.readers.get_mut(&community) {
            *n -= 1;
            if *n == 0 {
                self.readers.remove(&community);
                self.forget(community);
            }
        }
    }

    fn register(&mut self, id: u64, user: UserId, communities: HashSet<CommunityId>) {
        for community in &communities {
            self.read(*community);
        }
        self.by_user.entry(user).or_default().push(id);
        self.connections.insert(id, (user, communities));
    }

    fn unregister(&mut self, id: u64) {
        let Some((user, communities)) = self.connections.remove(&id) else {
            return;
        };
        remove_from(&mut self.by_user, user, id);
        for community in communities {
            self.unread(community);
        }
    }

    /// Applies `event`'s change to its community's model and attaches the model as it now
    /// stands; follows the memberships it makes or ends. Returns the connections that must
    /// resume: those that joined a community with no model here, on a community's resync every
    /// one reading the community, whose model is dropped, and on a user's, every one of theirs,
    /// whose communities and roles were followed from events that may not have happened.
    fn follow(&mut self, event: &mut FeedEvent) -> Vec<u64> {
        match event.owner {
            SubjectOwner::Community(community) if event.resync => {
                let resync: Vec<u64> = self
                    .connections
                    .iter()
                    .filter(|(_, (_, communities))| communities.contains(&community))
                    .map(|(id, _)| *id)
                    .collect();
                for id in &resync {
                    self.unregister(*id);
                }
                self.forget(community);
                resync
            }
            SubjectOwner::Community(community) => {
                if let Some(model) = self.models.get_mut(community) {
                    apply_and_attach(model, event);
                }
                Vec::new()
            }
            // What a profile subject carries changes no model and no membership.
            SubjectOwner::Profile(_) => Vec::new(),
            SubjectOwner::User(user) if event.resync => {
                let resync = self.by_user.get(&user).cloned().unwrap_or_default();
                for id in &resync {
                    self.unregister(*id);
                }
                resync
            }
            SubjectOwner::User(user) => {
                let Some((community, joined)) = event.membership else {
                    return Vec::new();
                };
                let ids = self.by_user.get(&user).cloned().unwrap_or_default();
                let mut resync = Vec::new();
                for id in ids {
                    let Some((_, communities)) = self.connections.get_mut(&id) else {
                        continue;
                    };
                    if !joined {
                        if communities.remove(&community) {
                            self.unread(community);
                        }
                    } else if self.models.contains(community) {
                        if communities.insert(community) {
                            self.read(community);
                        }
                    } else {
                        resync.push(id);
                    }
                }
                for id in &resync {
                    self.unregister(*id);
                }
                resync
            }
        }
    }
}

/// What `event` may move the online counts of channels (`app::channel_presence::live`) by,
/// though nobody's presence changed: a change to who may view what in a community or to who
/// belongs to it, a member's roles there, or a DM's people. Each is told on the subject the feed
/// reads it from; a membership, published on the community's subject and the member's own, is
/// taken from the member's, where the feed reads it whole.
fn moves_online_counts(event: &FeedEvent) -> Option<Moved> {
    match event.owner {
        SubjectOwner::Community(community) => match &event.change {
            // Nobody viewed a channel before it was made.
            Some(ModelChange::ChannelCreated { .. }) => None,
            Some(
                ModelChange::Owner(_)
                | ModelChange::Role { .. }
                | ModelChange::RoleDeleted(_)
                | ModelChange::ChannelDeleted(_)
                | ModelChange::ChannelCategory { .. }
                | ModelChange::ChannelOverride { .. }
                | ModelChange::CategoryOverride { .. }
                | ModelChange::CategoryDeleted(_),
            ) => Some(Moved::Community(community)),
            None => event.resync.then_some(Moved::Community(community)),
        },
        SubjectOwner::User(_) => {
            if let Some(dm) = &event.dm {
                return Some(Moved::Direct {
                    dm: dm.channel,
                    recipients: dm.recipients.clone(),
                });
            }
            event
                .membership
                .map(|(community, _)| community)
                .or_else(|| event.roles.as_ref().map(|(community, _)| *community))
                .map(Moved::Community)
        }
        SubjectOwner::Profile(_) => None,
    }
}

/// Applies `event`'s change to `model` and attaches the model to the event as it then stands,
/// and, for an event that changes it, as it stood before. Events already given models keep
/// them. Answers whether the change changed the model, or `None` for an event that carries
/// none.
fn apply_and_attach(model: &mut Arc<CommunityModel>, event: &FeedEvent) -> Option<bool> {
    let changed = event.change.as_ref().map(|change| {
        let _ = event.before.set(model.clone());
        Arc::make_mut(model).apply(change)
    });
    let _ = event.access.set(model.clone());
    changed
}

/// Attaches `model` to `event` as the model it is judged by, before its change and after it
/// alike, without applying the change. Events already given models keep them.
fn attach(model: &Arc<CommunityModel>, event: &FeedEvent) {
    if event.change.is_some() {
        let _ = event.before.set(model.clone());
    }
    let _ = event.access.set(model.clone());
}

/// The events a relay of what happens in a channel and is never kept (`app::typing::Relay`:
/// someone typing, a channel's mana) makes for this server's readers: one for the community,
/// carrying its model as it stands, or one for each of a DM's people who read here. None for an
/// audience nobody here reads, or a relay this server cannot read.
fn relayed_events(payload: &[u8], models: &Models) -> Vec<FeedEvent> {
    let relay: Relay = match serde_json::from_slice(payload) {
        Ok(relay) => relay,
        Err(e) => {
            warn!("a relay could not be read: {e}");
            return Vec::new();
        }
    };
    let Ok(payload) = serde_json::value::to_raw_value(&relay.event) else {
        return Vec::new();
    };
    let unseen_by = Arc::new(relay.unseen_by.into_iter().collect::<HashSet<_>>());
    let place = match relay.event {
        crate::typing::EphemeralEvent::Typing { channel_id, .. }
        | crate::typing::EphemeralEvent::Mana { channel_id, .. } => channel_id,
        // Presence and online counts are told by each server's own routers
        // (`app::presence_feed`, `app::channel_presence::live`), never relayed, and a change to
        // the plugins is told by each server to all its connections (`EventFeed::tell_everyone`).
        crate::typing::EphemeralEvent::Presence { .. }
        | crate::typing::EphemeralEvent::PresenceWatching
        | crate::typing::EphemeralEvent::ChannelOnline { .. }
        | crate::typing::EphemeralEvent::PluginCatalogueChanged => return Vec::new(),
    };
    match relay.audience {
        Audience::Community {
            community,
            governing,
        } => {
            let Some(model) = models.models.get(community) else {
                return Vec::new();
            };
            let event = FeedEvent::ephemeral(
                payload,
                SubjectOwner::Community(community),
                Some(governing),
                place,
                unseen_by,
            );
            let _ = event.access.set(model.clone());
            vec![event]
        }
        Audience::Direct { recipients } => recipients
            .into_iter()
            .filter(|user| models.by_user.contains_key(user) && !unseen_by.contains(user))
            .map(|user| {
                FeedEvent::ephemeral(
                    payload.clone(),
                    SubjectOwner::User(user),
                    None,
                    place,
                    unseen_by.clone(),
                )
            })
            .collect(),
    }
}

/// Subscribes to a subject of relays (`app::typing::TYPING_SUBJECT`,
/// `app::mana::live::MANA_SUBJECT`), retried until the bus answers.
async fn subscribe_relays(bus: &Bus, subject: &'static str) -> aspen_bus::Subscriber {
    let mut wait = Duration::from_millis(250);
    loop {
        match bus.subscribe(subject).await {
            Ok(subscriber) => return subscriber,
            Err(e) => {
                error!("could not subscribe to {subject}, retrying: {e}");
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(5));
            }
        }
    }
}

/// Once the stream is read to its end, takes the whole window the consumer was opened from
/// (`MAX_EVENT_AGE` before `started`) as held, unless the stream may have cut it: NATS lets
/// its oldest events go past `max_bytes` whatever their age, and a stream near that limit may
/// have, where one well under it cannot have lost anything in the window. Then only what was
/// read since the server started is vouched for, and a first connection in the next minute is
/// told so (`Retained::replayed_since`).
fn vouch_loaded_window(
    retained: &mut Retained,
    started: Instant,
    stream_info: &aspen_bus::StreamInfo,
) {
    let max_bytes = stream_info.config.max_bytes;
    let near_limit = max_bytes > 0 && stream_info.state.bytes.saturating_mul(10) >= max_bytes * 9;
    if near_limit {
        return;
    }
    if let Some(window_start) = started.checked_sub(MAX_EVENT_AGE) {
        retained.vouch_since(window_start);
    }
}

/// What the dispatcher shares with the rest of the server as it follows the stream.
struct Shared {
    /// The last sequence it has seen.
    seen: Arc<AtomicU64>,
    /// Which communities' models it holds.
    held: Held,
    /// Told of each event that may move channels' online counts though nobody's presence
    /// changed.
    online: Arc<OnlineFeed>,
}

async fn dispatch(
    bus: Bus,
    shards: Vec<mpsc::Sender<ShardCommand>>,
    retained_bytes: usize,
    mut registrations: mpsc::Receiver<Register>,
    mut unregister: mpsc::UnboundedReceiver<u64>,
    Shared { seen, held, online }: Shared,
) {
    let window_start = || Start::ByTime(time::OffsetDateTime::now_utc() - MAX_EVENT_AGE);
    let started = Instant::now();
    let (mut messages, pending) = reopen(&bus, window_start()).await;
    let mut retained = Retained::with_cap(retained_bytes);
    let mut models = Models::showing(held.clone());
    let shard = |id: u64| &shards[(id % shards.len() as u64) as usize];
    // Connections wait until the retained window is loaded, or the deadline passes.
    let mut loaded = pending == 0;
    let load_deadline = Instant::now() + LOAD_DEADLINE;
    if loaded {
        if let Ok(Some(stream_info)) = bus.stream_info(ASPEN_NATS_STREAM_NAME).await {
            retained.last_sequence = stream_info.state.last_sequence;
            seen.store(retained.last_sequence, Ordering::Release);
            vouch_loaded_window(&mut retained, started, &stream_info);
        }
        info!("event feed ready");
    }
    let mut evict = tokio::time::interval(EVICT_INTERVAL);
    let mut typing = subscribe_relays(&bus, TYPING_SUBJECT).await;
    let mut mana = subscribe_relays(&bus, MANA_SUBJECT).await;
    loop {
        tokio::select! {
            message = typing.next() => {
                let Some(message) = message else {
                    error!("the typing subscription ended, subscribing again");
                    typing = subscribe_relays(&bus, TYPING_SUBJECT).await;
                    continue;
                };
                route_relays(&message.payload, &models, &shards);
            }
            message = mana.next() => {
                let Some(message) = message else {
                    error!("the mana subscription ended, subscribing again");
                    mana = subscribe_relays(&bus, MANA_SUBJECT).await;
                    continue;
                };
                route_relays(&message.payload, &models, &shards);
            }
            message = messages.next() => {
                let message = match message {
                    Some(Ok(message)) => message,
                    failure => {
                        // A reading ends wherever it can no longer vouch for what it would
                        // deliver next, as when a NATS cluster loses the server holding its
                        // consumer, and the next starts after the last event taken.
                        match failure {
                            Some(Err(e)) => warn!("event feed consumer failed, reopening: {e}"),
                            _ => warn!("event feed consumer ended, reopening"),
                        }
                        let start = Start::BySequence(retained.last_sequence.saturating_add(1));
                        (messages, _) = reopen(&bus, start).await;
                        continue;
                    }
                };
                let (event, sequence, pending) = match read(&message) {
                    Ok((event, pending)) => {
                        let sequence = event.sequence;
                        (Some(event), sequence, pending)
                    }
                    Err(Skipped { sequence, pending }) => (None, sequence, pending),
                };
                if retained.gap_before(sequence) {
                    warn!(
                        last = retained.last_sequence,
                        next = sequence,
                        "the event feed missed events; every connection must resume"
                    );
                    for to in &shards {
                        tell(to, ShardCommand::DropAll("gap")).await;
                    }
                    retained.clear();
                    // The models missed the changes too; every connection registers afresh.
                    models = Models::showing(held.clone());
                }
                match event {
                    Some(mut event) => {
                        let resync = models.follow(&mut event);
                        if let Some(moved) = moves_online_counts(&event) {
                            online.moved(moved);
                        }
                        let event = Arc::new(event);
                        for to in &shards {
                            tell(to, ShardCommand::Route(event.clone())).await;
                        }
                        for id in resync {
                            tell(shard(id), ShardCommand::Resync(id)).await;
                        }
                        retained.push(event);
                    }
                    None => retained.skip(sequence),
                }
                seen.store(sequence, Ordering::Release);
                if !loaded && pending == 0 {
                    loaded = true;
                    if let Ok(Some(stream_info)) = bus.stream_info(ASPEN_NATS_STREAM_NAME).await {
                        vouch_loaded_window(&mut retained, started, &stream_info);
                    }
                    info!(retained = retained.order.len(), "event feed ready");
                }
            }
            Some(registration) = registrations.recv(), if loaded || Instant::now() >= load_deadline => {
                if !loaded {
                    warn!("event feed serving connections before its retained window loaded");
                    loaded = true;
                }
                let adopting = registration
                    .models
                    .keys()
                    .filter(|community| !models.models.contains(**community))
                    .copied();
                // A position ahead of the stream is from before the stream was made again,
                // and says nothing of this one.
                let read_after = if registration.read_after > retained.last_sequence {
                    0
                } else {
                    registration.read_after
                };
                if let Some(resync) =
                    retained.unvouched_resync(registration.user, adopting, read_after)
                {
                    let _ = registration.outcome.send(Outcome::Reread(resync));
                    continue;
                }
                for (community, snapshot) in registration.models {
                    models.adopt(&retained, community, snapshot);
                }
                let (after, resumed) = retained.start_after(registration.resume_after);
                // A resumed connection missed nothing after `after`, however short the window.
                let replayed_since = if resumed {
                    None
                } else {
                    retained.replayed_since(Instant::now())
                };
                let user = registration.user;
                let initial = Reading {
                    communities: registration.communities.into_iter().collect(),
                    roles: registration.roles,
                    moderator: registration.moderator,
                    following: registration.following,
                };
                // The user's own events decide, cheaply and here, whether the sign-in ended and
                // what the connection reads once caught up; judging what it missed is the shard's.
                let own: Vec<Arc<FeedEvent>> =
                    retained.since(SubjectOwner::User(user), 0).cloned().collect();
                if let Some(end) = ended_by(&own, &registration.sign_in, after) {
                    models.release_unread();
                    let _ = registration.outcome.send(Outcome::Ended(end));
                    continue;
                }
                let reads = reading_after(&initial, &own, user);
                // The registration brought only the models it saw were lacking, so one let go of
                // since, of a community it reads now or read as its catch-up begins, is asked
                // for again.
                let missing: Vec<CommunityId> = reads
                    .communities
                    .union(&initial.communities)
                    .filter(|c| !models.models.contains(**c))
                    .copied()
                    .collect();
                if !missing.is_empty() {
                    models.release_unread();
                    let _ = registration.outcome.send(Outcome::Load(missing));
                    continue;
                }
                // Every community the catch-up may pass through: those read as it starts and
                // those the user's own events join or leave.
                let mut passed: HashSet<CommunityId> = initial.communities.clone();
                passed.extend(own.iter().filter_map(|e| e.membership).map(|(c, _)| c));
                // Every profile the catch-up may deliver from: those followed as it starts and
                // the people of every DM the user's own events change.
                let mut profiles: HashSet<UserId> = initial.following.partners().collect();
                profiles.extend(
                    own.iter()
                        .filter_map(|e| e.dm.as_ref())
                        .flat_map(|dm| dm.recipients.iter().copied())
                        .filter(|p| *p != user),
                );
                let snapshot = Snapshot {
                    user,
                    communities: passed
                        .iter()
                        .map(|c| {
                            let events = retained
                                .since(SubjectOwner::Community(*c), after)
                                .cloned()
                                .collect();
                            (*c, events)
                        })
                        .collect(),
                    profiles: profiles
                        .iter()
                        .map(|p| {
                            let events = retained
                                .since(SubjectOwner::Profile(*p), after)
                                .cloned()
                                .collect();
                            (*p, events)
                        })
                        .collect(),
                    own,
                };
                let held = passed
                    .iter()
                    .filter_map(|c| models.models.get(*c).map(|m| (*c, m.clone())))
                    .collect();
                let models_complete = models.vouch_for(&passed, after);
                models.register(registration.id, user, reads.communities.clone());
                let connection = Connection {
                    user,
                    sign_in: registration.sign_in,
                    communities: reads.communities,
                    roles: reads.roles,
                    moderator: reads.moderator,
                    following: reads.following,
                    deliveries: registration.deliveries,
                    viewing: HashSet::new(),
                };
                let catching_up = CatchingUp {
                    snapshot,
                    initial,
                    after,
                    resumed,
                    models: held,
                    models_complete,
                    replayed_since,
                    outcome: registration.outcome,
                };
                tell(
                    shard(registration.id),
                    ShardCommand::Add(registration.id, Box::new(connection), Box::new(catching_up)),
                )
                .await;
            }
            Some(id) = unregister.recv() => {
                models.unregister(id);
                tell(shard(id), ShardCommand::Remove(id)).await;
            }
            _ = evict.tick() => {
                retained.evict(Instant::now());
                metrics::gauge!(aspen_metrics::api::EVENT_FEED_RETAINED)
                    .set(retained.order.len() as f64);
                metrics::gauge!(aspen_metrics::api::EVENT_FEED_RETAINED_BYTES)
                    .set(retained.bytes as f64);
                metrics::gauge!(aspen_metrics::api::EVENT_FEED_RETAINED_SECONDS)
                    .set(retained.coverage(Instant::now()).as_secs_f64());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_wire::message_enum::server_event::{ChannelEvent, ServerEvent, UserCommunityEvent};

    fn event(
        sequence: u64,
        owner: SubjectOwner,
        membership: Option<(CommunityId, bool)>,
    ) -> Arc<FeedEvent> {
        Arc::new(plain(sequence, owner, membership))
    }

    /// An event to adjust before it is routed.
    fn plain(
        sequence: u64,
        owner: SubjectOwner,
        membership: Option<(CommunityId, bool)>,
    ) -> FeedEvent {
        FeedEvent {
            sequence,
            event_id: None,
            payload: RawValue::from_string(format!("{{\"n\":{sequence}}}")).unwrap(),
            owner,
            membership,
            roles: None,
            moderator: None,
            dm: None,
            channel: None,
            category: None,
            requires: None,
            creator: None,
            unreadable: false,
            change: None,
            access: OnceLock::new(),
            before: OnceLock::new(),
            published: Instant::now(),
            ends: None,
            sign_ins: None,
            ends_at: None,
            resync: false,
            email_unverified: None,
            ephemeral: false,
            unseen_by: None,
            place: None,
            frame: OnceLock::new(),
            widening_frame: OnceLock::new(),
        }
    }

    /// An event in `channel` of a community, routed with `model` attached.
    fn in_channel(
        sequence: u64,
        community: CommunityId,
        channel: ChannelId,
        model: &Arc<CommunityModel>,
    ) -> Arc<FeedEvent> {
        let mut e = plain(sequence, SubjectOwner::Community(community), None);
        e.channel = Some(channel);
        let _ = e.access.set(model.clone());
        Arc::new(e)
    }

    trait Sequenced {
        fn sequence(&self) -> u64;
    }

    impl Sequenced for Arc<FeedEvent> {
        fn sequence(&self) -> u64 {
            self.sequence
        }
    }

    impl Sequenced for Delivered {
        fn sequence(&self) -> u64 {
            self.event.sequence
        }
    }

    fn sequences(events: &[impl Sequenced]) -> Vec<u64> {
        events.iter().map(Sequenced::sequence).collect()
    }

    /// What the feed reads of `event` as it is published on `owner`'s subject, with its kind
    /// named in `EVENT_HEADER` as `publish_event` names it.
    fn glanced(owner: SubjectOwner, event: &ServerEvent) -> Glanced {
        let payload = serde_json::to_string(event).unwrap();
        Glanced::read(owner, Some(ServerEventKind::from(event)), &payload)
    }

    #[test]
    fn membership_changes_are_read_from_the_users_own_events() {
        let user = UserId::new();
        let community = CommunityId::new();
        let own = SubjectOwner::User(user);
        let join = ServerEvent::UserCommunity(UserCommunityEvent::Create(
            aspen_wire::message_enum::UserCommunity {
                community,
                user,
                sort_index: Some(0),
                roles: Vec::new(),
                nickname: None,
            },
        ));
        let read = glanced(own, &join);
        assert_eq!(read.membership, Some((community, true)));
        assert_eq!(read.roles, Some((community, Vec::new().into())));
        let leave = ServerEvent::UserCommunity(UserCommunityEvent::Delete { community, user });
        let read = glanced(own, &leave);
        assert_eq!(read.membership, Some((community, false)));
        assert_eq!(read.roles, None);
        // Someone else's membership, as a community's subject carries it, is not the user's.
        let read = glanced(SubjectOwner::User(UserId::new()), &join);
        assert_eq!((read.membership, read.roles), (None, None));
        let role = RoleId::new();
        let promoted = ServerEvent::UserCommunity(UserCommunityEvent::Update {
            community,
            user,
            sort_index: None,
            roles: Some(vec![role]),
            nickname: None,
        });
        let read = glanced(own, &promoted);
        assert_eq!(read.membership, None);
        assert_eq!(read.roles, Some((community, vec![role].into())));
        let read = glanced(own, &ServerEvent::UserResync { user });
        assert_eq!((read.membership, read.roles), (None, None));
    }

    #[test]
    fn deployment_access_says_whether_its_user_moderates() {
        use crate::deployment::DeploymentPermission;
        let own = SubjectOwner::User(UserId::new());
        let access = |permissions| ServerEvent::DeploymentAccessChanged { permissions };
        let moderating = access(vec![
            DeploymentPermission::ViewDashboard,
            DeploymentPermission::ModerateCommunities,
        ]);
        assert_eq!(glanced(own, &moderating).moderator, Some(true));
        assert_eq!(glanced(own, &access(Vec::new())).moderator, Some(false));
        assert_eq!(
            glanced(SubjectOwner::Community(CommunityId::new()), &moderating).moderator,
            None
        );
    }

    #[test]
    fn ends_resyncs_and_email_changes_are_read_from_the_events_that_say_them() {
        let user = UserId::new();
        let community = CommunityId::new();
        let own = SubjectOwner::User(user);
        let at = Utc::now();

        let one = glanced(
            own,
            &ServerEvent::SignInsEnded {
                ended: Some("a".into()),
                kept: None,
                at,
            },
        );
        assert_eq!(one.ends, Some(StreamEnd::SignedOut));
        assert_eq!(one.ends_at, Some(at));
        let ended = one.sign_ins.unwrap();
        assert!(ended.covers("a") && !ended.covers("b"));

        let others = glanced(
            own,
            &ServerEvent::SignInsEnded {
                ended: None,
                kept: Some("a".into()),
                at,
            },
        );
        assert_eq!(others.ends, Some(StreamEnd::SignedOut));
        let ended = others.sign_ins.unwrap();
        assert!(!ended.covers("a") && ended.covers("b"));

        let banned = glanced(
            own,
            &ServerEvent::AccountBanned {
                reason: None,
                until: None,
                at,
            },
        );
        assert_eq!(banned.ends, Some(StreamEnd::Banned));
        assert_eq!(banned.ends_at, Some(at));
        assert_eq!(banned.sign_ins, None);

        let user_resync = ServerEvent::UserResync { user };
        let community_resync = ServerEvent::CommunityResync { community };
        assert!(glanced(own, &user_resync).resync);
        assert!(glanced(SubjectOwner::Community(community), &community_resync).resync);
        // Each on the subject it is announced on, and no other.
        assert!(!glanced(SubjectOwner::Profile(user), &user_resync).resync);
        assert!(!glanced(own, &community_resync).resync);
        assert!(!glanced(SubjectOwner::Community(community), &user_resync).resync);

        for unverified in [true, false] {
            let changed = ServerEvent::EmailAccountChanged { user, unverified };
            assert_eq!(glanced(own, &changed).email_unverified, Some(unverified));
        }

        let plain = glanced(
            own,
            &ServerEvent::DeploymentAccessChanged {
                permissions: vec![],
            },
        );
        assert_eq!(plain.ends, None);
        assert_eq!(plain.ends_at, None);
        assert!(!plain.resync);
        assert_eq!(plain.email_unverified, None);
    }

    #[test]
    fn catch_up_follows_memberships_made_and_ended_along_the_way() {
        let user = UserId::new();
        let (kept, joined, left, other) = (
            CommunityId::new(),
            CommunityId::new(),
            CommunityId::new(),
            CommunityId::new(),
        );
        let own = SubjectOwner::User(user);
        let mut retained = Retained::default();
        for e in [
            event(1, SubjectOwner::Community(joined), None),
            event(2, SubjectOwner::Community(kept), None),
            event(3, own, Some((joined, true))),
            event(4, SubjectOwner::Community(joined), None),
            event(5, SubjectOwner::Community(left), None),
            event(6, own, Some((left, false))),
            event(7, SubjectOwner::Community(left), None),
            event(8, SubjectOwner::Community(other), None),
            event(9, SubjectOwner::User(UserId::new()), None),
        ] {
            retained.push(e);
        }
        // The database, read at connect, still showed `left` and did not yet show `joined`.
        let none = HashMap::new();
        let reading = || Reading {
            communities: HashSet::from([kept, left]),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let (missed, caught_up, _) = retained
            .catch_up(user, &SignIn::default(), reading(), 0, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![2, 3, 4, 5, 6]);
        assert_eq!(caught_up.communities, HashSet::from([kept, joined]));
        // Resuming after the join, with a database read from before it was committed, still
        // reads the community joined.
        let (missed, caught_up, _) = retained
            .catch_up(user, &SignIn::default(), reading(), 4, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![5, 6]);
        assert_eq!(caught_up.communities, HashSet::from([kept, joined]));
    }

    #[test]
    fn catch_up_reads_nothing_of_a_community_from_before_the_users_join() {
        let user = UserId::new();
        let joined = CommunityId::new();
        let own = SubjectOwner::User(user);
        let mut retained = Retained::default();
        for e in [
            event(1, SubjectOwner::Community(joined), None),
            event(2, own, Some((joined, true))),
            event(3, SubjectOwner::Community(joined), None),
        ] {
            retained.push(e);
        }
        // The database, read at connect, already showed the join.
        let reading = || Reading {
            communities: HashSet::from([joined]),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let none = HashMap::new();
        let (missed, caught_up, complete) = retained
            .catch_up(user, &SignIn::default(), reading(), 0, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![2, 3]);
        assert_eq!(caught_up.communities, HashSet::from([joined]));
        assert!(complete);
    }

    #[test]
    fn catch_up_reads_nothing_of_a_community_from_before_the_users_roles_changed() {
        let user = UserId::new();
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let model = Arc::new(two_channels(community, open, hidden, moderator));
        let own = SubjectOwner::User(user);
        let mut granted = plain(3, own, None);
        granted.roles = Some((community, vec![moderator].into()));
        let mut retained = Retained::default();
        for e in [
            in_channel(1, community, open, &model),
            in_channel(2, community, hidden, &model),
            Arc::new(granted),
            in_channel(4, community, hidden, &model),
            in_channel(5, community, open, &model),
        ] {
            retained.push(e);
        }
        // The database, read at connect, already showed the role given.
        let reading = || Reading {
            communities: HashSet::from([community]),
            roles: HashMap::from([(community, vec![moderator].into())]),
            moderator: false,
            following: Following::default(),
        };
        let none = HashMap::new();
        let (missed, _, complete) = retained
            .catch_up(user, &SignIn::default(), reading(), 0, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![3, 4, 5]);
        // The open channel's event before it was theirs to read either way, so a resumed
        // connection is told to read its state again.
        assert!(!complete);
        // Resuming past the change judges the rest by the roles it gave.
        let (missed, _, complete) = retained
            .catch_up(user, &SignIn::default(), reading(), 3, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![4, 5]);
        assert!(complete);
    }

    #[test]
    fn catch_up_judges_what_came_before_moderating_the_deployment_without_it() {
        let user = UserId::new();
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let model = Arc::new(two_channels(community, open, hidden, moderator));
        let own = SubjectOwner::User(user);
        let mut promoted = plain(3, own, None);
        promoted.moderator = Some(true);
        let mut retained = Retained::default();
        for e in [
            in_channel(1, community, open, &model),
            in_channel(2, community, hidden, &model),
            Arc::new(promoted),
            in_channel(4, community, hidden, &model),
        ] {
            retained.push(e);
        }
        let reading = || Reading {
            communities: HashSet::from([community]),
            roles: HashMap::new(),
            moderator: true,
            following: Following::default(),
        };
        let none = HashMap::new();
        let (missed, caught_up, complete) = retained
            .catch_up(user, &SignIn::default(), reading(), 0, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![1, 3, 4]);
        assert!(caught_up.moderator);
        assert!(!complete);
    }

    #[test]
    fn streams_are_capped_per_user_and_per_address() {
        let caps = StreamCaps::new(&crate::aspen_config::LimitsConfig {
            max_event_streams_per_user: 2,
            max_event_streams_per_address: 3,
            ..Default::default()
        });
        let (user, other) = (UserId::new(), UserId::new());
        let first = caps.hold_user(user).unwrap();
        let _second = caps.hold_user(user).unwrap();
        assert!(caps.hold_user(user).is_none());
        assert!(caps.hold_user(other).is_some());
        drop(first);
        assert!(caps.hold_user(user).is_some());
        let address = || "192.0.2.1".to_string();
        let held: Vec<_> = (0..3)
            .map(|_| caps.hold_address(address()).unwrap())
            .collect();
        assert!(caps.hold_address(address()).is_none());
        drop(held);
        assert!(caps.counts.lock().unwrap().addresses.is_empty());
    }

    #[test]
    fn resuming_needs_the_next_event_to_be_retained() {
        let owner = SubjectOwner::User(UserId::new());
        let mut retained = Retained::default();
        for sequence in 10..=20 {
            retained.push(event(sequence, owner, None));
        }
        assert_eq!(retained.start_after(Some(9)), (9, true));
        assert_eq!(retained.start_after(Some(20)), (20, true));
        assert_eq!(retained.start_after(Some(8)), (9, false));
        assert_eq!(retained.start_after(Some(21)), (9, false));
        assert_eq!(retained.start_after(None), (9, false));
        assert_eq!(retained.start_after(Some(u64::MAX)), (9, false));
        retained.evict(Instant::now() + MAX_EVENT_AGE);
        assert_eq!(retained.first_sequence(), 21);
        assert_eq!(retained.bytes, 0);
        assert_eq!(retained.start_after(Some(20)), (20, true));
        assert_eq!(retained.start_after(Some(19)), (20, false));
    }

    #[test]
    fn a_skipped_message_is_no_gap_and_a_missing_sequence_is() {
        let owner = SubjectOwner::User(UserId::new());
        let mut retained = Retained::default();
        // Nothing seen yet: wherever the stream begins is no gap.
        assert!(!retained.gap_before(7));
        retained.push(event(7, owner, None));
        assert!(!retained.gap_before(8));
        retained.skip(8);
        assert!(!retained.gap_before(9));
        retained.push(event(9, owner, None));
        assert!(retained.gap_before(11));
        // A stream made again restarts its sequence.
        assert!(retained.gap_before(1));
        // What was skipped is not retained, and a resume from it or after it stands.
        let held: Vec<Arc<FeedEvent>> = retained.since(owner, 0).cloned().collect();
        assert_eq!(sequences(&held), vec![7, 9]);
        assert_eq!(retained.start_after(Some(8)), (8, true));
    }

    #[test]
    fn past_its_byte_cap_the_oldest_retained_go_early() {
        let owner = SubjectOwner::User(UserId::new());
        // Each payload, `{"n":N}` for one digit, is seven bytes.
        let mut retained = Retained::with_cap(20);
        for sequence in 1..=5 {
            retained.push(event(sequence, owner, None));
        }
        assert_eq!(retained.first_sequence(), 4);
        assert_eq!(retained.bytes, 14);
        assert_eq!(retained.start_after(Some(3)), (3, true));
        assert_eq!(retained.start_after(Some(2)), (3, false));
        retained.clear();
        assert_eq!(retained.cap, 20);
    }

    #[test]
    fn a_shards_snapshot_catches_up_as_the_whole_window_does() {
        let user = UserId::new();
        let (kept, joined, left, other) = (
            CommunityId::new(),
            CommunityId::new(),
            CommunityId::new(),
            CommunityId::new(),
        );
        let own = SubjectOwner::User(user);
        let mut retained = Retained::default();
        for e in [
            event(1, SubjectOwner::Community(joined), None),
            event(2, SubjectOwner::Community(kept), None),
            event(3, own, Some((joined, true))),
            event(4, SubjectOwner::Community(joined), None),
            event(5, SubjectOwner::Community(left), None),
            event(6, own, Some((left, false))),
            event(7, SubjectOwner::Community(left), None),
            event(8, SubjectOwner::Community(other), None),
        ] {
            retained.push(e);
        }
        let none = HashMap::new();
        let initial = Reading {
            communities: HashSet::from([kept, left]),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        for after in [0, 2, 4, 6] {
            let (whole, whole_reading, whole_complete) = retained
                .catch_up(user, &SignIn::default(), initial.clone(), after, &none)
                .unwrap();
            // As the dispatcher takes it.
            let own_events: Vec<Arc<FeedEvent>> = retained.since(own, 0).cloned().collect();
            assert_eq!(ended_by(&own_events, &SignIn::default(), after), None);
            let mut passed = initial.communities.clone();
            passed.extend(
                own_events
                    .iter()
                    .filter_map(|e| e.membership)
                    .map(|(c, _)| c),
            );
            let snapshot = Snapshot {
                user,
                communities: passed
                    .iter()
                    .map(|c| {
                        let events = retained
                            .since(SubjectOwner::Community(*c), after)
                            .cloned()
                            .collect();
                        (*c, events)
                    })
                    .collect(),
                own: own_events.clone(),
                profiles: HashMap::new(),
            };
            let (part, part_reading, part_complete) = catch_up(
                &snapshot,
                user,
                &SignIn::default(),
                initial.clone(),
                after,
                &none,
            )
            .unwrap();
            assert_eq!(sequences(&part), sequences(&whole), "after {after}");
            assert_eq!(part_reading.communities, whole_reading.communities);
            assert_eq!(part_complete, whole_complete);
            assert_eq!(
                reading_after(&initial, &own_events, user).communities,
                whole_reading.communities
            );
        }
    }

    #[test]
    fn routing_drops_full_queues_and_follows_memberships() {
        let user = UserId::new();
        let community = CommunityId::new();
        let mut routes = Routes::default();
        let (tx, mut rx) = mpsc::channel(1);
        routes.add(
            1,
            Connection {
                user,
                sign_in: SignIn::default(),
                communities: HashSet::new(),
                roles: HashMap::new(),
                moderator: false,
                following: Following::default(),
                deliveries: tx,
                viewing: HashSet::new(),
            },
        );
        let in_community = event(2, SubjectOwner::Community(community), None);
        assert!(routes.route(&in_community).is_empty());
        assert!(rx.try_recv().is_err());
        assert!(
            routes
                .route(&event(1, SubjectOwner::User(user), Some((community, true))))
                .is_empty()
        );
        assert!(matches!(rx.try_recv(), Ok(Delivery::Live(_))));
        assert!(routes.route(&in_community).is_empty());
        assert_eq!(routes.route(&in_community), vec![1]);
        routes.remove(1);
        assert!(routes.by_user.is_empty() && routes.by_community.is_empty());
    }

    /// A model where everyone may view `open` and only `moderator` may view `hidden`.
    fn two_channels(
        community: CommunityId,
        open: ChannelId,
        hidden: ChannelId,
        moderator: RoleId,
    ) -> CommunityModel {
        two_channels_with(community, open, hidden, moderator, RoleId::new())
    }

    /// `two_channels`, with `everyone` as everyone's role.
    fn two_channels_with(
        community: CommunityId,
        open: ChannelId,
        hidden: ChannelId,
        moderator: RoleId,
        everyone: RoleId,
    ) -> CommunityModel {
        use crate::permissions::Permissions;
        let mut model = CommunityModel::new(community);
        for change in [
            ModelChange::Role {
                id: everyone,
                permissions: Some(Permissions::MEMBER_TEMPLATE),
                everyone: Some(true),
            },
            ModelChange::Role {
                id: moderator,
                permissions: Some(Permissions::empty()),
                everyone: Some(false),
            },
            ModelChange::ChannelCategory {
                channel: open,
                category: None,
            },
            ModelChange::ChannelCategory {
                channel: hidden,
                category: None,
            },
            ModelChange::ChannelOverride {
                channel: hidden,
                role: everyone,
                set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
            },
            ModelChange::ChannelOverride {
                channel: hidden,
                role: moderator,
                set: Some((Permissions::VIEW_CHANNEL, Permissions::empty())),
            },
        ] {
            model.apply(&change);
        }
        model
    }

    #[test]
    fn an_end_of_sign_ins_reaches_and_ends_only_theirs() {
        let user = UserId::new();
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        for (id, sign_in) in [(1, "a"), (2, "b"), (3, "c")] {
            let (tx, rx) = mpsc::channel(8);
            routes.add(
                id,
                Connection {
                    user,
                    sign_in: named(sign_in),
                    communities: HashSet::new(),
                    roles: HashMap::new(),
                    moderator: false,
                    following: Following::default(),
                    deliveries: tx,
                    viewing: HashSet::new(),
                },
            );
            receivers.push(rx);
        }
        let received = |receivers: &mut Vec<mpsc::Receiver<Delivery>>| -> Vec<bool> {
            receivers
                .iter_mut()
                .map(|rx| match rx.try_recv() {
                    Ok(Delivery::Live(Delivered { event: e, .. })) => {
                        e.ends() == Some(StreamEnd::SignedOut)
                    }
                    _ => false,
                })
                .collect()
        };
        let ended = |sequence, ended: Option<&str>, kept: Option<&str>| {
            let mut e = plain(sequence, SubjectOwner::User(user), None);
            e.sign_ins = Some(EndedSignIns {
                ended: ended.map(str::to_string),
                kept: kept.map(str::to_string),
            });
            e.ends = Some(StreamEnd::SignedOut);
            Arc::new(e)
        };
        // Signing out of one ends its streams alone.
        routes.route(&ended(1, Some("b"), None));
        assert_eq!(received(&mut receivers), vec![false, true, false]);
        // Changing the password ends every other.
        routes.route(&ended(2, None, Some("a")));
        assert_eq!(received(&mut receivers), vec![false, true, true]);
    }

    #[test]
    fn resuming_past_an_end_of_the_sign_in_or_a_ban_is_refused() {
        let user = UserId::new();
        let own = SubjectOwner::User(user);
        let mut retained = Retained::default();
        retained.push(event(1, own, None));
        let mut signed_out = plain(2, own, None);
        signed_out.sign_ins = Some(EndedSignIns {
            ended: Some("b".to_string()),
            kept: None,
        });
        signed_out.ends = Some(StreamEnd::SignedOut);
        retained.push(Arc::new(signed_out));
        retained.push(event(3, own, None));
        let none = HashMap::new();
        let reading = || Reading {
            communities: HashSet::new(),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let refused =
            |sign_in, after| retained.catch_up(user, &named(sign_in), reading(), after, &none);
        assert_eq!(refused("b", 2).err(), Some(StreamEnd::SignedOut));
        assert_eq!(refused("b", 3).err(), Some(StreamEnd::SignedOut));
        // Before it, the end is in the catch-up, which closes the connection.
        let (missed, _, _) = refused("b", 1).unwrap();
        assert_eq!(sequences(&missed), vec![2, 3]);
        // Another sign-in's end does not concern this one.
        let (missed, _, _) = refused("a", 2).unwrap();
        assert_eq!(sequences(&missed), vec![3]);
        let mut banned = plain(4, own, None);
        banned.ends = Some(StreamEnd::Banned);
        retained.push(Arc::new(banned));
        assert_eq!(
            retained
                .catch_up(user, &named("a"), reading(), 4, &none)
                .err(),
            Some(StreamEnd::Banned)
        );
    }

    /// A sign-in named `id`, of unknown beginning.
    fn named(id: &str) -> SignIn {
        SignIn {
            id: id.to_string(),
            began: None,
        }
    }

    #[test]
    fn an_end_or_a_ban_made_before_a_sign_in_began_does_not_end_it() {
        let user = UserId::new();
        let own = SubjectOwner::User(user);
        let at = Utc::now();
        let mut retained = Retained::default();
        let mut others_ended = plain(1, own, None);
        others_ended.sign_ins = Some(EndedSignIns {
            ended: None,
            kept: Some("a".to_string()),
        });
        others_ended.ends = Some(StreamEnd::SignedOut);
        others_ended.ends_at = Some(at);
        retained.push(Arc::new(others_ended));
        let mut banned = plain(2, own, None);
        banned.ends = Some(StreamEnd::Banned);
        banned.ends_at = Some(at);
        retained.push(Arc::new(banned));
        retained.push(event(3, own, None));
        let none = HashMap::new();
        let reading = || Reading {
            communities: HashSet::new(),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let since = |began, after| {
            let sign_in = SignIn {
                id: "b".to_string(),
                began,
            };
            retained.catch_up(user, &sign_in, reading(), after, &none)
        };
        // A sign-in begun after them replays neither, whether resuming past them or not.
        let later = Some(at + chrono::Duration::seconds(1));
        assert_eq!(sequences(&since(later, 0).unwrap().0), vec![3]);
        assert_eq!(sequences(&since(later, 2).unwrap().0), vec![3]);
        // One begun before, or not known to have begun after, is ended by them.
        let earlier = Some(at - chrono::Duration::seconds(1));
        assert_eq!(since(earlier, 2).err(), Some(StreamEnd::SignedOut));
        assert_eq!(since(None, 2).err(), Some(StreamEnd::SignedOut));
        assert_eq!(sequences(&since(earlier, 0).unwrap().0), vec![1, 2, 3]);
    }

    #[test]
    fn a_resync_drops_the_model_and_its_readers() {
        let community = CommunityId::new();
        let other = CommunityId::new();
        let mut models = Models::default();
        models
            .models
            .insert(community, Arc::new(CommunityModel::new(community)));
        models
            .models
            .insert(other, Arc::new(CommunityModel::new(other)));
        models.register(1, UserId::new(), HashSet::from([community, other]));
        models.register(2, UserId::new(), HashSet::from([other]));
        let mut resync = plain(1, SubjectOwner::Community(community), None);
        resync.resync = true;
        assert_eq!(models.follow(&mut resync), vec![1]);
        assert!(!models.models.contains(community));
        // The other community is still read, by the connection that stays.
        assert!(models.models.contains(other));
        assert_eq!(models.readers.get(&other), Some(&1));
    }

    #[test]
    fn a_users_resync_drops_their_connections_alone() {
        let community = CommunityId::new();
        let user = UserId::new();
        let mut models = Models::default();
        models
            .models
            .insert(community, Arc::new(CommunityModel::new(community)));
        models.register(1, user, HashSet::from([community]));
        models.register(2, user, HashSet::new());
        models.register(3, UserId::new(), HashSet::from([community]));
        let mut resync = plain(1, SubjectOwner::User(user), None);
        resync.resync = true;
        let mut dropped = models.follow(&mut resync);
        dropped.sort();
        assert_eq!(dropped, vec![1, 2]);
        // The community is still read, by the other user's connection.
        assert!(models.models.contains(community));
        assert_eq!(models.readers.get(&community), Some(&1));
    }

    fn resync(sequence: u64, owner: SubjectOwner) -> Arc<FeedEvent> {
        let mut e = plain(sequence, owner, None);
        e.resync = true;
        Arc::new(e)
    }

    #[test]
    fn what_a_users_events_said_before_their_resync_is_not_laid_over_the_database() {
        let user = UserId::new();
        let (kept, rolled_back, later) =
            (CommunityId::new(), CommunityId::new(), CommunityId::new());
        let role = RoleId::new();
        let own = SubjectOwner::User(user);
        let mut granted = plain(3, own, None);
        granted.roles = Some((kept, vec![role].into()));
        let mut promoted = plain(4, own, None);
        promoted.moderator = Some(true);
        let mut retained = Retained::default();
        for e in [
            event(1, SubjectOwner::Community(kept), None),
            // A join, a role, and a deployment role that were rolled back, and a leave.
            event(2, own, Some((rolled_back, true))),
            Arc::new(granted),
            Arc::new(promoted),
            event(5, own, Some((kept, false))),
            event(6, SubjectOwner::Community(rolled_back), None),
            resync(7, own),
            event(8, SubjectOwner::Community(kept), None),
            event(9, own, Some((later, true))),
            event(10, SubjectOwner::Community(later), None),
        ] {
            retained.push(e);
        }
        // The database, read after the resync: a member of `kept` alone, with no roles.
        let initial = Reading {
            communities: HashSet::from([kept]),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let own_events: Vec<Arc<FeedEvent>> = retained.since(own, 0).cloned().collect();
        let reads = reading_after(&initial, &own_events, user);
        assert_eq!(reads.communities, HashSet::from([kept, later]));
        assert!(reads.roles.is_empty());
        assert!(!reads.moderator);

        let none = HashMap::new();
        // From the start of the window: the user's own events are all delivered, nothing of
        // a community from before the resync is, and the client is told to read again.
        let (missed, caught_up, complete) = retained
            .catch_up(user, &SignIn::default(), initial.clone(), 0, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![2, 3, 4, 5, 7, 8, 9, 10]);
        assert_eq!(caught_up.communities, reads.communities);
        assert!(caught_up.roles.is_empty());
        assert!(!caught_up.moderator);
        assert!(!complete);
        // Resumed from after the resync, it misses nothing.
        let (missed, caught_up, complete) = retained
            .catch_up(user, &SignIn::default(), initial.clone(), 7, &none)
            .unwrap();
        assert_eq!(sequences(&missed), vec![8, 9, 10]);
        assert_eq!(caught_up.communities, reads.communities);
        assert!(complete);
    }

    #[test]
    fn an_end_before_a_resync_still_refuses() {
        let user = UserId::new();
        let own = SubjectOwner::User(user);
        let mut banned = plain(1, own, None);
        banned.ends = Some(StreamEnd::Banned);
        let mut retained = Retained::default();
        retained.push(Arc::new(banned));
        retained.push(resync(2, own));
        let reading = Reading {
            communities: HashSet::new(),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let none = HashMap::new();
        assert!(matches!(
            retained.catch_up(user, &SignIn::default(), reading, 2, &none),
            Err(StreamEnd::Banned)
        ));
        let own_events: Vec<Arc<FeedEvent>> = retained.since(own, 0).cloned().collect();
        assert_eq!(
            ended_by(&own_events, &SignIn::default(), 2),
            Some(StreamEnd::Banned)
        );
    }

    #[test]
    fn a_model_adopted_after_a_resync_is_not_given_what_came_before_it() {
        use crate::permissions::Permissions;
        let community = CommunityId::new();
        let (open, hidden, moderator, everyone) = (
            ChannelId::new(),
            ChannelId::new(),
            RoleId::new(),
            RoleId::new(),
        );
        let member = UserId::new();
        let hide = |channel| ModelChange::ChannelOverride {
            channel,
            role: everyone,
            set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
        };
        let change = |sequence: u64, channel: ChannelId| {
            let mut e = plain(sequence, SubjectOwner::Community(community), None);
            e.channel = Some(channel);
            e.change = Some(hide(channel));
            Arc::new(e)
        };
        let owner = SubjectOwner::Community(community);
        let mut retained = Retained::default();
        // An override hiding `open` that was rolled back, and one made after the resync.
        let rolled_back = change(1, open);
        retained.push(rolled_back.clone());
        retained.push(resync(2, owner));
        let other = ChannelId::new();
        retained.push(change(3, other));

        let mut models = Models::default();
        let snapshot = two_channels_with(community, open, hidden, moderator, everyone);
        models.adopt(&retained, community, snapshot);
        let model = models.models.get(community).unwrap();
        assert!(model.can_view(member, &[], open));
        // What follows the resync is applied as ever.
        assert!(!model.can_view(member, &[], other));
        // The rolled-back event is judged by the model as read, on either side of it, and a
        // catch-up from before it is told it is incomplete.
        let attached = rolled_back.access.get().unwrap();
        assert!(attached.can_view(member, &[], open));
        assert!(
            rolled_back
                .before
                .get()
                .unwrap()
                .can_view(member, &[], open)
        );
        assert_eq!(models.adopted_over.get(&community), Some(&1));
    }

    #[test]
    fn a_registration_reads_again_after_a_resync_it_may_not_have_read_after() {
        let user = UserId::new();
        let (held, brought, unrelated) =
            (CommunityId::new(), CommunityId::new(), CommunityId::new());
        let mut retained = Retained::default();
        for e in [
            resync(3, SubjectOwner::Community(held)),
            resync(5, SubjectOwner::User(user)),
            resync(8, SubjectOwner::Community(brought)),
            resync(9, SubjectOwner::Community(unrelated)),
            resync(10, SubjectOwner::User(UserId::new())),
            // A resync of the user's is announced on their own subject, not their profile's.
            event(11, SubjectOwner::Profile(user), None),
        ] {
            retained.push(e);
        }
        // Read before either: told of the newest, so one reading answers both.
        assert_eq!(retained.unvouched_resync(user, [brought], 0), Some(8));
        assert_eq!(retained.unvouched_resync(user, [brought], 7), Some(8));
        assert_eq!(retained.unvouched_resync(user, [brought], 8), None);
        assert_eq!(retained.unvouched_resync(user, [brought], 11), None);
        // A community whose model the dispatcher holds is not adopted, so its resync is not
        // the registration's to answer.
        assert_eq!(retained.unvouched_resync(user, [], 0), Some(5));
        assert_eq!(retained.unvouched_resync(user, [], 5), None);
        assert_eq!(retained.unvouched_resync(UserId::new(), [], 0), None);
    }

    #[test]
    fn a_change_to_who_may_view_reaches_those_on_either_side_of_it() {
        let member = UserId::new();
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let everyone = RoleId::new();
        let mut models = Models::default();
        models.models.insert(
            community,
            Arc::new(two_channels_with(
                community, open, hidden, moderator, everyone,
            )),
        );
        models.readers.insert(community, 1);
        let mut routes = Routes::default();
        let (tx, mut rx) = mpsc::channel(8);
        routes.add(
            1,
            Connection {
                user: member,
                sign_in: SignIn::default(),
                communities: HashSet::from([community]),
                roles: HashMap::new(),
                moderator: false,
                following: Following::default(),
                deliveries: tx,
                viewing: HashSet::new(),
            },
        );
        let mut followed = |sequence: u64, channel: ChannelId, change: Option<ModelChange>| {
            let mut e = plain(sequence, SubjectOwner::Community(community), None);
            e.channel = Some(channel);
            e.change = change;
            models.follow(&mut e);
            Arc::new(e)
        };
        let hide = |channel| ModelChange::ChannelOverride {
            channel,
            role: everyone,
            set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
        };
        // Hiding the open channel reaches the member, who could view it until then, and then
        // nothing more of it does.
        let hiding = followed(1, open, Some(hide(open)));
        let after = followed(2, open, None);
        // Moving the hidden one into no category changes nothing for them and is not sent.
        let moved = followed(
            3,
            hidden,
            Some(ModelChange::ChannelCategory {
                channel: hidden,
                category: None,
            }),
        );
        // A channel made hidden: its override, published ahead of its creation and again after
        // it (`app::channel::insert_channel`), never reaches them, and nor does the creation,
        // though the model did not know the channel before.
        let new = ChannelId::new();
        let override_first = followed(4, new, Some(hide(new)));
        let created = followed(
            5,
            new,
            Some(ModelChange::ChannelCreated {
                channel: new,
                category: None,
            }),
        );
        let override_again = followed(6, new, Some(hide(new)));
        // Clearing the override on the hidden channel lets them view it, and they receive it.
        let shown = followed(
            7,
            hidden,
            Some(ModelChange::ChannelOverride {
                channel: hidden,
                role: everyone,
                set: None,
            }),
        );
        // Deleting a channel reaches only those who could view it.
        let deleted = followed(8, new, Some(ModelChange::ChannelDeleted(new)));
        // A channel they may view, made with an override that keeps everyone from sending: the
        // override's first copy reaches nobody, since no model knew the channel; the creation
        // and the second copy reach them.
        let open_new = ChannelId::new();
        let quiet = |channel| ModelChange::ChannelOverride {
            channel,
            role: everyone,
            set: Some((Permissions::empty(), Permissions::SEND_MESSAGES)),
        };
        let quiet_first = followed(9, open_new, Some(quiet(open_new)));
        let open_created = followed(
            10,
            open_new,
            Some(ModelChange::ChannelCreated {
                channel: open_new,
                category: None,
            }),
        );
        let quiet_again = followed(11, open_new, Some(quiet(open_new)));
        for e in [
            hiding,
            after,
            moved,
            override_first,
            created,
            override_again,
            shown,
            deleted,
            quiet_first,
            open_created,
            quiet_again,
        ] {
            routes.route(&e);
        }
        let mut sequences = Vec::new();
        let mut widening = Vec::new();
        while let Ok(Delivery::Live(Delivered { event: e, widens })) = rx.try_recv() {
            sequences.push(e.sequence);
            if widens {
                widening.push(e.sequence);
            }
        }
        assert_eq!(sequences, vec![1, 7, 10, 11]);
        // Only the channel shown to them widens their access; a creation brings its channel.
        assert_eq!(widening, vec![7]);
    }

    #[test]
    fn what_widens_a_readers_access_is_said_to_them_alone() {
        let (member, other) = (UserId::new(), UserId::new());
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let everyone = RoleId::new();
        let mut models = Models::default();
        models.models.insert(
            community,
            Arc::new(two_channels_with(
                community, open, hidden, moderator, everyone,
            )),
        );
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        for (id, user) in [(1, member), (2, other)] {
            let (tx, rx) = mpsc::channel(16);
            receivers.push(rx);
            routes.add(
                id,
                Connection {
                    user,
                    sign_in: SignIn::default(),
                    communities: HashSet::from([community]),
                    roles: HashMap::new(),
                    moderator: false,
                    following: Following::default(),
                    deliveries: tx,
                    viewing: HashSet::new(),
                },
            );
        }
        let mut followed = |sequence: u64, owner: SubjectOwner, change: Option<ModelChange>| {
            let mut e = plain(sequence, owner, None);
            e.change = change;
            models.follow(&mut e);
            Arc::new(e)
        };
        let all = SubjectOwner::Community(community);
        let staff = RoleId::new();
        let mut given = plain(3, SubjectOwner::User(member), None);
        given.roles = Some((community, vec![moderator].into()));
        let mut given_again = plain(4, SubjectOwner::User(member), None);
        given_again.roles = Some((community, vec![moderator].into()));
        let mut taken = plain(5, SubjectOwner::User(member), None);
        taken.roles = Some((community, HeldRoles::default()));
        let joined = plain(9, SubjectOwner::User(member), Some((community, true)));
        let events = [
            // A role made, with no permissions, and given permissions nobody holds it for.
            followed(
                1,
                all,
                Some(ModelChange::Role {
                    id: staff,
                    permissions: Some(Permissions::empty()),
                    everyone: Some(false),
                }),
            ),
            followed(
                2,
                all,
                Some(ModelChange::Role {
                    id: staff,
                    permissions: Some(Permissions::MANAGE_INVITES),
                    everyone: None,
                }),
            ),
            // The member given the role that lets them view the hidden channel, then the same
            // again, which gives them nothing, then taken.
            Arc::new(given),
            Arc::new(given_again),
            Arc::new(taken),
            // Everyone's role given a permission, which widens everyone's access...
            followed(
                6,
                all,
                Some(ModelChange::Role {
                    id: everyone,
                    permissions: Some(Permissions::MEMBER_TEMPLATE | Permissions::MANAGE_INVITES),
                    everyone: None,
                }),
            ),
            // ...and taking it away widens nobody's.
            followed(
                7,
                all,
                Some(ModelChange::Role {
                    id: everyone,
                    permissions: Some(Permissions::MEMBER_TEMPLATE),
                    everyone: None,
                }),
            ),
            // The other made owner.
            followed(8, all, Some(ModelChange::Owner(Some(other)))),
            Arc::new(joined),
        ];
        for e in &events {
            routes.route(e);
        }
        let widened = |rx: &mut mpsc::Receiver<Delivery>| {
            let mut widened = Vec::new();
            while let Ok(Delivery::Live(Delivered { event, widens })) = rx.try_recv() {
                if widens {
                    widened.push(event.sequence);
                }
            }
            widened
        };
        assert_eq!(widened(&mut receivers[0]), vec![3, 6, 9]);
        assert_eq!(widened(&mut receivers[1]), vec![6, 8]);
        // A catch-up says the same of what it replays: here of what follows the roles' change,
        // since what came before it is not replayed, and short of the join, before which
        // nothing of the community would be.
        let reading = Reading {
            communities: HashSet::from([community]),
            roles: HashMap::new(),
            moderator: false,
            following: Following::default(),
        };
        let mut retained = Retained::default();
        for e in &events[..events.len() - 1] {
            retained.push(e.clone());
        }
        let (missed, _, _) = retained
            .catch_up(member, &SignIn::default(), reading, 0, &HashMap::new())
            .unwrap();
        let replayed: Vec<u64> = missed
            .iter()
            .filter(|d| d.widens)
            .map(|d| d.event.sequence)
            .collect();
        assert_eq!(replayed, vec![3, 6]);
    }

    #[test]
    fn a_categorys_events_reach_those_its_own_overrides_let_view_it() {
        let member = UserId::new();
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let everyone = RoleId::new();
        let mut models = Models::default();
        models.models.insert(
            community,
            Arc::new(two_channels_with(
                community, open, hidden, moderator, everyone,
            )),
        );
        models.readers.insert(community, 1);
        let mut routes = Routes::default();
        let (tx, mut rx) = mpsc::channel(16);
        routes.add(
            1,
            Connection {
                user: member,
                sign_in: SignIn::default(),
                communities: HashSet::from([community]),
                roles: HashMap::new(),
                moderator: false,
                following: Following::default(),
                deliveries: tx,
                viewing: HashSet::new(),
            },
        );
        let mut followed = |sequence: u64, category: CategoryId, change: Option<ModelChange>| {
            let mut e = plain(sequence, SubjectOwner::Community(community), None);
            e.category = Some(category);
            e.change = change;
            models.follow(&mut e);
            Arc::new(e)
        };
        let set = |category, set| ModelChange::CategoryOverride {
            category,
            role: everyone,
            set,
        };
        let hide = Some((Permissions::empty(), Permissions::VIEW_CHANNEL));
        let (kept, other) = (CategoryId::new(), CategoryId::new());
        let events = [
            // Made with no overrides, everyone may learn of it.
            followed(1, kept, None),
            // Hiding it reaches those who could view it, and then nothing more of it does.
            followed(2, kept, Some(set(kept, hide))),
            followed(3, kept, None),
            // Showing it again reaches them, about a category they did not have.
            followed(4, kept, Some(set(kept, None))),
            followed(5, kept, Some(set(kept, hide))),
            // Deleting a hidden category, whose overrides go with it, does not show it.
            followed(6, kept, Some(ModelChange::CategoryDeleted(kept))),
            // Deleting one they could view reaches them.
            followed(7, other, Some(ModelChange::CategoryDeleted(other))),
        ];
        for e in &events {
            routes.route(e);
        }
        let mut sequences = Vec::new();
        while let Ok(Delivery::Live(Delivered { event: e, .. })) = rx.try_recv() {
            sequences.push(e.sequence);
        }
        assert_eq!(sequences, vec![1, 2, 4, 5, 7]);
    }

    #[test]
    fn routing_leaves_out_channels_a_reader_may_not_view() {
        let (member, moderator_user) = (UserId::new(), UserId::new());
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let model = Arc::new(two_channels(community, open, hidden, moderator));
        let mut routes = Routes::default();
        let (member_tx, mut member_rx) = mpsc::channel(8);
        let (moderator_tx, mut moderator_rx) = mpsc::channel(8);
        routes.add(
            1,
            Connection {
                user: member,
                sign_in: SignIn::default(),
                communities: HashSet::from([community]),
                roles: HashMap::new(),
                moderator: false,
                following: Following::default(),
                deliveries: member_tx,
                viewing: HashSet::new(),
            },
        );
        routes.add(
            2,
            Connection {
                user: moderator_user,
                sign_in: SignIn::default(),
                communities: HashSet::from([community]),
                roles: HashMap::from([(community, vec![moderator].into())]),
                moderator: false,
                following: Following::default(),
                deliveries: moderator_tx,
                viewing: HashSet::new(),
            },
        );
        routes.route(&in_channel(1, community, open, &model));
        routes.route(&in_channel(2, community, hidden, &model));
        let received = |rx: &mut mpsc::Receiver<Delivery>| {
            let mut sequences = Vec::new();
            while let Ok(Delivery::Live(Delivered { event: e, .. })) = rx.try_recv() {
                sequences.push(e.sequence);
            }
            sequences
        };
        assert_eq!(received(&mut member_rx), vec![1]);
        assert_eq!(received(&mut moderator_rx), vec![1, 2]);
        // Losing the role, by their own event, ends what it showed them.
        let mut demoted = plain(3, SubjectOwner::User(moderator_user), None);
        demoted.roles = Some((community, Vec::new().into()));
        routes.route(&Arc::new(demoted));
        routes.route(&in_channel(4, community, hidden, &model));
        assert_eq!(received(&mut moderator_rx), vec![3]);
        // Moderating the deployment, by their own event, shows every channel whatever the
        // roles.
        let mut promoted = plain(5, SubjectOwner::User(moderator_user), None);
        promoted.moderator = Some(true);
        routes.route(&Arc::new(promoted));
        routes.route(&in_channel(6, community, hidden, &model));
        assert_eq!(received(&mut moderator_rx), vec![5, 6]);
    }

    #[test]
    fn typing_reaches_who_may_view_but_the_typist_and_whom_they_block() {
        let (typist, member, blocked, moderator_user, elsewhere) = (
            UserId::new(),
            UserId::new(),
            UserId::new(),
            UserId::new(),
            UserId::new(),
        );
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let model = Arc::new(two_channels(community, open, hidden, moderator));
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        let both = HashSet::from([open, hidden]);
        for (id, user, roles, queue, viewing) in [
            (1, typist, HashMap::new(), 8, both.clone()),
            (2, member, HashMap::new(), 8, both.clone()),
            (3, blocked, HashMap::new(), 8, both.clone()),
            (
                4,
                moderator_user,
                HashMap::from([(community, vec![moderator].into())]),
                1,
                both.clone(),
            ),
            // A member with neither channel open hears nobody typing in them.
            (5, elsewhere, HashMap::new(), 8, HashSet::new()),
        ] {
            let (tx, rx) = mpsc::channel(queue);
            routes.add(
                id,
                Connection {
                    user,
                    sign_in: SignIn::default(),
                    communities: HashSet::from([community]),
                    roles,
                    moderator: false,
                    following: Following::default(),
                    deliveries: tx,
                    viewing,
                },
            );
            receivers.push(rx);
        }
        let relay = |channel: ChannelId| Relay {
            event: crate::typing::EphemeralEvent::Typing {
                channel_id: channel,
                user_id: typist,
                typing: true,
            },
            audience: Audience::Community {
                community,
                governing: channel,
            },
            unseen_by: vec![typist, blocked],
        };
        let mut models = Models::default();
        models.models.insert(community, model);
        let made = |channel| {
            let mut events = relayed_events(&serde_json::to_vec(&relay(channel)).unwrap(), &models);
            assert_eq!(events.len(), 1);
            Arc::new(events.remove(0))
        };
        assert!(routes.route(&made(open)).is_empty());
        assert!(routes.route(&made(hidden)).is_empty());
        // The moderator's queue of one is full by now; what is never kept is skipped, not
        // worth their connection.
        assert!(routes.route(&made(hidden)).is_empty());
        let received: Vec<usize> = receivers
            .iter_mut()
            .map(|rx| {
                let mut n = 0;
                while let Ok(delivery) = rx.try_recv() {
                    assert!(matches!(delivery, Delivery::Ephemeral(_)));
                    n += 1;
                }
                n
            })
            .collect();
        assert_eq!(received, vec![0, 1, 0, 1, 0]);
        // Nobody here reads a DM whose people read elsewhere.
        let direct = Relay {
            audience: Audience::Direct {
                recipients: vec![typist, member],
            },
            ..relay(open)
        };
        let payload = serde_json::to_vec(&direct).unwrap();
        assert!(relayed_events(&payload, &models).is_empty());
        models.register(9, member, HashSet::new());
        let events = relayed_events(&payload, &models);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].owner, SubjectOwner::User(member));
    }

    #[test]
    fn the_dispatcher_attaches_each_events_model_and_resyncs_unmodelled_joins() {
        let user = UserId::new();
        let (community, unmodelled) = (CommunityId::new(), CommunityId::new());
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let retained = Retained::default();
        let mut models = Models::default();
        models.adopt(
            &retained,
            community,
            two_channels(community, open, hidden, moderator),
        );
        models.register(7, user, HashSet::from([community]));
        // Showing the hidden channel to everyone changes the model the next event carries.
        let everyone_view = ModelChange::ChannelOverride {
            channel: hidden,
            role: moderator,
            set: None,
        };
        let mut change = plain(1, SubjectOwner::Community(community), None);
        change.change = Some(everyone_view);
        assert!(models.follow(&mut change).is_empty());
        let attached = change.access.get().cloned().expect("a model");
        assert!(!attached.can_view(UserId::new(), &[moderator], hidden));
        let mut join = plain(2, SubjectOwner::User(user), Some((unmodelled, true)));
        assert_eq!(models.follow(&mut join), vec![7]);
        // The resynced connection no longer counts as a reader, so its model goes.
        assert!(models.models.by_community.is_empty());
    }

    #[test]
    fn a_restricting_header_that_cannot_be_read_is_not_taken_for_none() {
        let mut headers = aspen_bus::Headers::new();
        let channel = ChannelId::new();
        headers.insert(CHANNEL_HEADER, channel.0.to_string());
        headers.insert(CATEGORY_HEADER, "not an id");
        headers.insert(REQUIRES_HEADER, "aPermissionOfALaterVersion");
        assert!(matches!(
            restricting::<uuid::Uuid>(&headers, CHANNEL_HEADER),
            Ok(Some(id)) if id == channel.0
        ));
        assert!(restricting::<uuid::Uuid>(&headers, CATEGORY_HEADER).is_err());
        assert!(restricting::<Permission>(&headers, REQUIRES_HEADER).is_err());
        assert!(matches!(
            restricting::<Permission>(&headers, CREATOR_HEADER),
            Ok(None)
        ));
        assert!(matches!(
            restricting::<Permission>(&aspen_bus::Headers::new(), REQUIRES_HEADER),
            Ok(None)
        ));
        let mut known = aspen_bus::Headers::new();
        known.insert(REQUIRES_HEADER, Permission::ManageInvites.to_string());
        assert!(matches!(
            restricting::<Permission>(&known, REQUIRES_HEADER),
            Ok(Some(Permission::ManageInvites))
        ));
    }

    #[test]
    fn an_event_whose_restriction_cannot_be_read_reaches_moderators_alone() {
        let community = CommunityId::new();
        let (owner, member, moderator) = (UserId::new(), UserId::new(), UserId::new());
        let mut model = CommunityModel::new(community);
        model.apply(&ModelChange::Owner(Some(owner)));
        let model = Arc::new(model);
        let mut unreadable = plain(1, SubjectOwner::Community(community), None);
        unreadable.unreadable = true;
        let _ = unreadable.access.set(model.clone());
        let unreadable = Arc::new(unreadable);
        for user in [owner, member] {
            assert!(!may_read(&unreadable, Some(&model), user, None, false));
        }
        assert!(may_read(&unreadable, Some(&model), moderator, None, true));

        // The owner comes first, so a decision shared with the moderator's would show.
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        for (id, user, moderates) in [(1, owner, false), (2, moderator, true), (3, member, false)] {
            let (tx, rx) = mpsc::channel(8);
            routes.add(
                id,
                Connection {
                    user,
                    sign_in: SignIn::default(),
                    communities: HashSet::from([community]),
                    roles: HashMap::new(),
                    moderator: moderates,
                    following: Following::default(),
                    deliveries: tx,
                    viewing: HashSet::new(),
                },
            );
            receivers.push(rx);
        }
        routes.route(&unreadable);
        let got: Vec<bool> = receivers
            .iter_mut()
            .map(|rx| rx.try_recv().is_ok())
            .collect();
        assert_eq!(got, vec![false, true, false]);
    }

    #[test]
    fn invite_events_reach_their_creator_and_whoever_manages_invites() {
        use crate::permissions::Permissions;
        let community = CommunityId::new();
        let (everyone, keeper) = (RoleId::new(), RoleId::new());
        let mut model = CommunityModel::new(community);
        for change in [
            ModelChange::Role {
                id: everyone,
                permissions: Some(Permissions::MEMBER_TEMPLATE),
                everyone: Some(true),
            },
            ModelChange::Role {
                id: keeper,
                permissions: Some(Permissions::MANAGE_INVITES),
                everyone: Some(false),
            },
        ] {
            model.apply(&change);
        }
        let model = Arc::new(model);
        let (creator, manager, bystander) = (UserId::new(), UserId::new(), UserId::new());
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        for (id, user, roles) in [
            (1, creator, vec![]),
            (2, manager, vec![keeper]),
            (3, bystander, vec![]),
        ] {
            let (tx, rx) = mpsc::channel(8);
            routes.add(
                id,
                Connection {
                    user,
                    sign_in: SignIn::default(),
                    communities: HashSet::from([community]),
                    roles: HashMap::from([(community, roles.into())]),
                    moderator: false,
                    following: Following::default(),
                    deliveries: tx,
                    viewing: HashSet::new(),
                },
            );
            receivers.push(rx);
        }
        let mut invite = plain(1, SubjectOwner::Community(community), None);
        invite.requires = Some(Permissions::MANAGE_INVITES);
        invite.creator = Some(creator);
        let _ = invite.access.set(model);
        routes.route(&Arc::new(invite));
        let got: Vec<bool> = receivers
            .iter_mut()
            .map(|rx| rx.try_recv().is_ok())
            .collect();
        assert_eq!(got, vec![true, true, false]);
    }

    /// A connection of `user`'s following `following`, with its deliveries.
    fn following_connection(
        routes: &mut Routes,
        id: u64,
        user: UserId,
        following: Following,
    ) -> mpsc::Receiver<Delivery> {
        let (tx, rx) = mpsc::channel(16);
        routes.add(
            id,
            Connection {
                user,
                sign_in: SignIn::default(),
                communities: HashSet::new(),
                roles: HashMap::new(),
                moderator: false,
                following,
                deliveries: tx,
                viewing: HashSet::new(),
            },
        );
        rx
    }

    fn received(rx: &mut mpsc::Receiver<Delivery>) -> Vec<u64> {
        let mut sequences = Vec::new();
        while let Ok(Delivery::Live(Delivered { event: e, .. })) = rx.try_recv() {
            sequences.push(e.sequence);
        }
        sequences
    }

    #[test]
    fn following_keeps_the_partners_of_the_most_recent_dms_within_its_cap() {
        let me = UserId::new();
        let (a, b, c, d) = (UserId::new(), UserId::new(), UserId::new(), UserId::new());
        let (dm_ab, dm_a, dm_c, dm_d) = (
            ChannelId::new(),
            ChannelId::new(),
            ChannelId::new(),
            ChannelId::new(),
        );
        let mut following = Following::new(3);
        let changed = following.follow(me, dm_ab, &[me, a, b]);
        assert_eq!(
            changed.started.iter().copied().collect::<HashSet<_>>(),
            HashSet::from([a, b])
        );
        assert!(changed.stopped.is_empty());
        // `a` is followed already, through `dm_ab`.
        assert_eq!(following.follow(me, dm_a, &[a, me]), Followed::default());
        assert_eq!(following.follow(me, dm_c, &[me, c]).started, vec![c]);
        assert!(following.follows(a) && following.follows(b) && !following.follows(me));
        // A fourth partner is one past the cap, so the oldest DM goes: `b` with it, while `a`
        // stays, followed through `dm_a`.
        let changed = following.follow(me, dm_d, &[me, d]);
        assert_eq!(changed.started, vec![d]);
        assert_eq!(changed.stopped, vec![b]);
        assert_eq!(
            following.partners().collect::<HashSet<_>>(),
            HashSet::from([a, c, d])
        );
        // Leaving `dm_a` lets go of `a`, since `dm_ab` is gone.
        let changed = following.apply(
            me,
            &DmChange {
                channel: dm_a,
                recipients: vec![a],
            },
        );
        assert_eq!(changed.stopped, vec![a]);
        assert!(changed.started.is_empty());
        // Someone else leaving `dm_c` changes nothing followed; someone joining it is followed.
        assert_eq!(
            following.apply(
                me,
                &DmChange {
                    channel: dm_c,
                    recipients: vec![me],
                },
            ),
            Followed {
                started: Vec::new(),
                stopped: vec![c],
            }
        );
        let changed = following.apply(
            me,
            &DmChange {
                channel: dm_c,
                recipients: vec![me, c, b],
            },
        );
        assert_eq!(
            changed.started.iter().copied().collect::<HashSet<_>>(),
            HashSet::from([b, c])
        );
        assert_eq!(
            following.partners().collect::<HashSet<_>>(),
            HashSet::from([b, c, d])
        );
        // A cap of nothing follows nobody.
        let mut none = Following::new(0);
        none.follow(me, dm_a, &[me, a]);
        assert_eq!(none.partners().count(), 0);
    }

    #[test]
    fn own_dm_events_say_whom_to_follow() {
        use crate::channel::ChannelType;
        let (dm, me, other) = (ChannelId::new(), UserId::new(), UserId::new());
        let own = SubjectOwner::User(me);
        let channel = |ty, community, recipients| {
            ServerEvent::Channel(ChannelEvent::Create(aspen_wire::message_enum::Channel {
                id: dm,
                parent_category: None,
                community,
                name: String::new(),
                ty,
                sort_index: 0,
                parent_channel: None,
                starter_message: None,
                reply_count: 0,
                last_reply_at: None,
                recipients,
                plugin_type: None,
                mana_recharge: None,
                mana_max: None,
            }))
        };
        let update = |name: Option<String>, recipients| {
            ServerEvent::Channel(ChannelEvent::Update {
                id: dm,
                parent_category: None,
                name,
                sort_index: None,
                reply_count: None,
                last_reply_at: None,
                recipients,
                mana_recharge: None,
                mana_max: None,
            })
        };
        for ty in [ChannelType::Dm, ChannelType::GroupDm] {
            assert_eq!(
                glanced(own, &channel(ty, None, vec![me, other])).dm,
                Some(DmChange {
                    channel: dm,
                    recipients: vec![me, other],
                })
            );
        }
        assert_eq!(
            glanced(own, &update(None, Some(vec![other]))).dm,
            Some(DmChange {
                channel: dm,
                recipients: vec![other],
            })
        );
        let text = channel(ChannelType::Text, Some(CommunityId::new()), Vec::new());
        assert_eq!(glanced(own, &text).dm, None);
        assert_eq!(glanced(own, &update(Some("n".into()), None)).dm, None);
    }

    #[test]
    fn profile_events_reach_those_following_the_profile_and_follow_their_dms() {
        let (me, partner, newcomer, stranger) =
            (UserId::new(), UserId::new(), UserId::new(), UserId::new());
        let mut routes = Routes::default();
        let mut following = Following::new(10);
        let dm = ChannelId::new();
        following.follow(me, dm, &[me, partner]);
        let mut rx = following_connection(&mut routes, 1, me, following);
        let mut other_rx = following_connection(&mut routes, 2, stranger, Following::new(10));
        // The partner's profile reaches the follower; a stranger's and the user's own
        // profile copy reach nobody here.
        routes.route(&event(1, SubjectOwner::Profile(partner), None));
        routes.route(&event(2, SubjectOwner::Profile(stranger), None));
        routes.route(&event(3, SubjectOwner::Profile(me), None));
        assert_eq!(received(&mut rx), vec![1]);
        assert_eq!(received(&mut other_rx), Vec::<u64>::new());
        // A group DM made with a newcomer, told on the user's own subject, follows them.
        let group = ChannelId::new();
        let mut made = plain(4, SubjectOwner::User(me), None);
        made.dm = Some(DmChange {
            channel: group,
            recipients: vec![me, partner, newcomer],
        });
        routes.route(&Arc::new(made));
        routes.route(&event(5, SubjectOwner::Profile(newcomer), None));
        assert_eq!(received(&mut rx), vec![4, 5]);
        assert_eq!(routes.by_profile.get(&newcomer), Some(&vec![1]));
        // Leaving the group lets go of the newcomer; the partner stays through the DM.
        let mut left = plain(6, SubjectOwner::User(me), None);
        left.dm = Some(DmChange {
            channel: group,
            recipients: vec![partner, newcomer],
        });
        routes.route(&Arc::new(left));
        routes.route(&event(7, SubjectOwner::Profile(newcomer), None));
        routes.route(&event(8, SubjectOwner::Profile(partner), None));
        assert_eq!(received(&mut rx), vec![6, 8]);
        assert!(!routes.by_profile.contains_key(&newcomer));
        routes.remove(1);
        assert!(routes.by_profile.is_empty());
    }

    #[test]
    fn catch_up_delivers_followed_profiles_from_where_each_is_followed() {
        let (me, partner, newcomer) = (UserId::new(), UserId::new(), UserId::new());
        let own = SubjectOwner::User(me);
        let group = ChannelId::new();
        let mut retained = Retained::default();
        let mut made = plain(3, own, None);
        made.dm = Some(DmChange {
            channel: group,
            recipients: vec![me, newcomer],
        });
        let mut left = plain(5, own, None);
        left.dm = Some(DmChange {
            channel: group,
            recipients: vec![newcomer],
        });
        for e in [
            event(1, SubjectOwner::Profile(partner), None),
            event(2, SubjectOwner::Profile(newcomer), None),
            Arc::new(made),
            event(4, SubjectOwner::Profile(newcomer), None),
            Arc::new(left),
            event(6, SubjectOwner::Profile(newcomer), None),
            event(7, SubjectOwner::Profile(partner), None),
        ] {
            retained.push(e);
        }
        let mut following = Following::new(10);
        following.follow(me, ChannelId::new(), &[me, partner]);
        let initial = Reading {
            communities: HashSet::new(),
            roles: HashMap::new(),
            moderator: false,
            following,
        };
        let none = HashMap::new();
        let (missed, caught_up, complete) = retained
            .catch_up(me, &SignIn::default(), initial.clone(), 0, &none)
            .unwrap();
        // The newcomer's events from before the DM and after leaving it are not read.
        assert_eq!(sequences(&missed), vec![1, 3, 4, 5, 7]);
        assert!(complete);
        assert!(caught_up.following.follows(partner) && !caught_up.following.follows(newcomer));
        // A shard's snapshot, taken as the dispatcher takes it, reads the same.
        let own_events: Vec<Arc<FeedEvent>> = retained.since(own, 0).cloned().collect();
        let profiles = [partner, newcomer]
            .into_iter()
            .map(|p| {
                (
                    p,
                    retained
                        .since(SubjectOwner::Profile(p), 2)
                        .cloned()
                        .collect(),
                )
            })
            .collect();
        let snapshot = Snapshot {
            user: me,
            own: own_events.clone(),
            communities: HashMap::new(),
            profiles,
        };
        let (part, _, _) =
            catch_up(&snapshot, me, &SignIn::default(), initial.clone(), 2, &none).unwrap();
        let (whole, _, _) = retained
            .catch_up(me, &SignIn::default(), initial.clone(), 2, &none)
            .unwrap();
        assert_eq!(sequences(&part), sequences(&whole));
        assert_eq!(sequences(&whole), vec![3, 4, 5, 7]);
        // A resumed connection whose database read already showed the DM left follows as the
        // events leave it.
        assert!(
            !reading_after(&initial, &own_events, me)
                .following
                .follows(newcomer)
        );
    }

    #[test]
    fn a_model_adopted_after_a_change_to_who_views_makes_the_window_incomplete() {
        let community = CommunityId::new();
        let (open, hidden, moderator) = (ChannelId::new(), ChannelId::new(), RoleId::new());
        let everyone = RoleId::new();
        let mut retained = Retained::default();
        let in_window = |sequence: u64, channel: ChannelId, change: ModelChange| {
            let mut e = plain(sequence, SubjectOwner::Community(community), None);
            e.channel = Some(channel);
            e.change = Some(change);
            Arc::new(e)
        };
        let new = ChannelId::new();
        retained.push(in_window(
            1,
            new,
            ModelChange::ChannelCreated {
                channel: new,
                category: None,
            },
        ));
        retained.push(in_window(
            2,
            open,
            ModelChange::ChannelOverride {
                channel: open,
                role: everyone,
                set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
            },
        ));
        retained.push(event(3, SubjectOwner::Community(community), None));
        // The database, read after both, already shows the channel and the override.
        let mut snapshot = two_channels_with(community, open, hidden, moderator, everyone);
        snapshot.apply(&ModelChange::ChannelCreated {
            channel: new,
            category: None,
        });
        snapshot.apply(&ModelChange::ChannelOverride {
            channel: open,
            role: everyone,
            set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
        });
        let mut models = Models::default();
        models.adopt(&retained, community, snapshot);
        models.readers.insert(community, 1);
        // The creation it already reflects costs nobody a view; the override does.
        assert_eq!(models.adopted_over.get(&community), Some(&2));
        let passed = HashSet::from([community]);
        assert!(!models.vouch_for(&passed, 0));
        assert!(!models.vouch_for(&passed, 1));
        assert!(models.vouch_for(&passed, 2));
        assert!(models.vouch_for(&HashSet::from([CommunityId::new()]), 0));
        // A model read before the change, brought up to date by it, vouches for the window.
        let mut fresh = Models::default();
        fresh.adopt(
            &retained,
            community,
            two_channels_with(community, open, hidden, moderator, everyone),
        );
        assert!(fresh.vouch_for(&passed, 0));
        // The note goes with the model.
        models.unread(community);
        assert!(models.adopted_over.is_empty());
    }

    #[test]
    fn the_window_covers_from_what_it_holds_since_up_to_the_streams_minute() {
        let now = Instant::now();
        let mut retained = Retained {
            holds_since: now - Duration::from_secs(20),
            ..Retained::default()
        };
        assert_eq!(retained.coverage(now), Duration::from_secs(20));
        retained.vouch_since(now - MAX_EVENT_AGE * 2);
        assert_eq!(retained.coverage(now), MAX_EVENT_AGE);
    }

    #[test]
    fn a_short_window_says_where_it_begins() {
        let mut retained = Retained::default();
        let now = Instant::now();
        // Nothing before the process started reading is vouched for, so just started the
        // window is short, and a minute on it is whole.
        assert!(retained.replayed_since(now).is_some());
        assert!(retained.replayed_since(now + MAX_EVENT_AGE).is_none());
        retained.vouch_since(now - MAX_EVENT_AGE);
        assert!(retained.replayed_since(now).is_none());
        // Letting an event go early for the cap moves the start to it.
        let mut capped = Retained::with_cap(1);
        capped.vouch_since(now - MAX_EVENT_AGE);
        let old = plain(1, SubjectOwner::User(UserId::new()), None);
        let old_published = old.published;
        capped.push(Arc::new(old));
        capped.push(event(2, SubjectOwner::User(UserId::new()), None));
        assert_eq!(capped.holds_since, old_published);
        assert!(capped.replayed_since(Instant::now()).is_some());
        // A gap vouches for nothing before it.
        let mut cleared = Retained::default();
        cleared.vouch_since(now - MAX_EVENT_AGE);
        cleared.clear();
        assert!(cleared.replayed_since(Instant::now()).is_some());
    }

    #[test]
    fn a_notice_reaches_every_connection_and_skips_a_full_queue() {
        let mut routes = Routes::default();
        let mut first = following_connection(&mut routes, 1, UserId::new(), Following::default());
        let (full_tx, mut full_rx) = mpsc::channel(1);
        routes.add(
            2,
            Connection {
                user: UserId::new(),
                sign_in: SignIn::default(),
                communities: HashSet::new(),
                roles: HashMap::new(),
                moderator: false,
                following: Following::default(),
                deliveries: full_tx,
                viewing: HashSet::new(),
            },
        );
        let payload: Arc<RawValue> = Arc::from(
            serde_json::value::to_raw_value(&EphemeralEvent::PluginCatalogueChanged).unwrap(),
        );
        routes.tell_everyone(&payload);
        routes.tell_everyone(&payload);
        let notices = |rx: &mut mpsc::Receiver<Delivery>| {
            let mut n = 0;
            while let Ok(Delivery::Notice(got)) = rx.try_recv() {
                assert_eq!(got.get(), r#"{"type":"pluginCatalogueChanged"}"#);
                n += 1;
            }
            n
        };
        assert_eq!(notices(&mut first), 2);
        assert_eq!(notices(&mut full_rx), 1);
        assert_eq!(routes.connections.len(), 2);
    }

    #[test]
    fn an_events_kind_is_its_own_tag_not_one_it_carries() {
        let event = ServerEvent::PluginEvent {
            plugin: "example".into(),
            kind: "anything".into(),
            channel: None,
            community: None,
            payload: serde_json::json!({ "serverEvent": "communityResync" }),
        };
        let payload = serde_json::to_string(&event).unwrap();
        assert!(payload.contains(r#""serverEvent":"communityResync""#));
        assert_eq!(
            crate::events::kind_of(&payload),
            Some(ServerEventKind::PluginEvent)
        );
    }

    /// Registers a connection of `user`'s reading `communities` with the dispatcher, bringing
    /// `models`, as `subscribe` does after reading the database.
    async fn register(
        feed: &EventFeed,
        id: u64,
        user: UserId,
        communities: Vec<CommunityId>,
        models: HashMap<CommunityId, CommunityModel>,
    ) -> (Outcome, mpsc::Receiver<Delivery>) {
        let (deliveries, received) = mpsc::channel(8);
        let (outcome, answer) = oneshot::channel();
        feed.registrations
            .send(Register {
                id,
                user,
                sign_in: SignIn::default(),
                communities,
                roles: HashMap::new(),
                moderator: false,
                following: Following::default(),
                models,
                read_after: AtomicU64::load(&feed.seen, Ordering::Acquire),
                resume_after: None,
                deliveries,
                outcome,
            })
            .await
            .unwrap();
        (answer.await.unwrap(), received)
    }

    #[tokio::test]
    async fn a_second_registration_reading_the_same_community_loads_no_model() {
        let bus = Bus::Memory(aspen_bus::Memory::new(None));
        bus.create_or_update_stream(stream_config(1 << 20))
            .await
            .unwrap();
        let feed = EventFeed::start(
            bus,
            8,
            2,
            0,
            StreamCaps::new(&Default::default()),
            Arc::default(),
        );
        let community = CommunityId::new();
        assert_eq!(feed.held.lacking(&[community]), vec![community]);
        let (first, _first_rx) = register(
            &feed,
            1,
            UserId::new(),
            vec![community],
            HashMap::from([(community, CommunityModel::new(community))]),
        )
        .await;
        assert!(matches!(first, Outcome::Registered { .. }));
        // What `Read::of` loads for the next connection reading it: nothing.
        assert!(feed.held.lacking(&[community]).is_empty());
        let (second, _second_rx) =
            register(&feed, 2, UserId::new(), vec![community], HashMap::new()).await;
        assert!(matches!(second, Outcome::Registered { .. }));
        // Once nobody reads it the model goes, and a registration bringing none is asked for it.
        feed.unregister.send(1).unwrap();
        feed.unregister.send(2).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while feed.held.lacking(&[community]).is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the model let go of within five seconds");
        let (third, _third_rx) =
            register(&feed, 3, UserId::new(), vec![community], HashMap::new()).await;
        assert!(matches!(third, Outcome::Load(missing) if missing == vec![community]));
    }

    /// A stream message of `event` on `subject`, with its kind in `EVENT_HEADER` as
    /// `publish_event` names it when `kind` is given.
    fn delivered(
        subject: String,
        event: &ServerEvent,
        kind: Option<&str>,
    ) -> aspen_bus::StreamMessage {
        let mut headers = aspen_bus::Headers::new();
        if let Some(kind) = kind {
            headers.insert(EVENT_HEADER, kind);
        }
        aspen_bus::StreamMessage {
            subject,
            headers,
            payload: serde_json::to_vec(event).unwrap().into(),
            sequence: 1,
            published: time::OffsetDateTime::now_utc(),
            pending: 0,
            delivered: 1,
        }
    }

    #[test]
    fn an_events_kind_is_read_from_its_header_or_without_one_from_its_payload() {
        let user = UserId::new();
        let community = CommunityId::new();
        let leave = ServerEvent::UserCommunity(UserCommunityEvent::Delete { community, user });
        let subject = crate::events::user_subject(user);
        for kind in [Some("userCommunity"), None] {
            let (event, _) = read(&delivered(subject.clone(), &leave, kind))
                .ok()
                .unwrap();
            assert_eq!(event.membership, Some((community, false)));
        }
        // The header decides which kinds are parsed: one naming another kind is not read as a
        // membership, whatever its payload holds.
        let (event, _) = read(&delivered(subject.clone(), &leave, Some("message")))
            .ok()
            .unwrap();
        assert_eq!(event.membership, None);
        // Nor is a plugin's event carrying a membership's words in its payload.
        let carried = ServerEvent::PluginEvent {
            plugin: "example".into(),
            kind: "anything".into(),
            channel: None,
            community: None,
            payload: serde_json::to_value(&leave).unwrap(),
        };
        let (event, _) = read(&delivered(subject, &carried, None)).ok().unwrap();
        assert_eq!(event.membership, None);
    }

    #[test]
    fn online_counts_move_with_access_and_dm_people_alone() {
        let community = CommunityId::new();
        let user = UserId::new();
        let channel = ChannelId::new();
        let moved = |event: FeedEvent| moves_online_counts(&event);

        let mut hidden = plain(1, SubjectOwner::Community(community), None);
        hidden.change = Some(ModelChange::ChannelOverride {
            channel,
            role: RoleId::new(),
            set: Some((Permissions::empty(), Permissions::VIEW_CHANNEL)),
        });
        assert_eq!(moved(hidden), Some(Moved::Community(community)));
        let mut resync = plain(2, SubjectOwner::Community(community), None);
        resync.resync = true;
        assert_eq!(moved(resync), Some(Moved::Community(community)));
        // A message, a reaction, or anything else that changes no access moves no count.
        assert_eq!(
            moved(plain(3, SubjectOwner::Community(community), None)),
            None
        );

        let joined = plain(4, SubjectOwner::User(user), Some((community, true)));
        assert_eq!(moved(joined), Some(Moved::Community(community)));
        let mut promoted = plain(5, SubjectOwner::User(user), None);
        promoted.roles = Some((community, vec![RoleId::new()].into()));
        assert_eq!(moved(promoted), Some(Moved::Community(community)));
        let recipients = vec![user, UserId::new()];
        let mut dm = plain(6, SubjectOwner::User(user), None);
        dm.dm = Some(DmChange {
            channel,
            recipients: recipients.clone(),
        });
        assert_eq!(
            moved(dm),
            Some(Moved::Direct {
                dm: channel,
                recipients
            })
        );
        assert_eq!(moved(plain(7, SubjectOwner::User(user), None)), None);
        assert_eq!(moved(plain(8, SubjectOwner::Profile(user), None)), None);
    }
}
