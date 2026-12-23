//! Telling event stream connections how many are online in the channels they view (`viewing`)
//! as it changes, in `channelOnline` frames, so a count shown stays current without being read
//! again.
//!
//! One router task per API server keeps which of its connections view which channels. What
//! moves a count reaches it two ways:
//!
//! - the presence hints every server publishes (`app::presence_feed`): every [`WINDOW`] it finds
//!   the communities viewed here that a hinted user belongs to, in one query, and the DMs viewed
//!   here that one is a recipient of;
//! - the event feed (`app::event_feed`), which tells it of each change to who may view what in a
//!   community (a role's permissions, an override, a channel moved, the owner), each membership
//!   made or ended and each member's roles changed, and each DM whose people changed
//!   ([`OnlineFeed::moved`]). Such an event is published before its change commits, so what it
//!   moves is counted at once and again one [`TOLD_EVERY`] later, by when the change is
//!   committed.
//!
//! Each such community's online members are read again (`CommunityOnline`, which the counts read
//! over REST then reuse) and counted for every connection viewing one of its channels, so a
//! community is read at most once each [`TOLD_EVERY`] on each server where someone views it,
//! however many view it and however often its members change.
//!
//! A connection is told a channel's count at most once each [`TOLD_EVERY`]: a count that changes
//! within it waits, the latest replacing the last, and is told as it ends, unless it came back to
//! what was told. A channel the connection begins to view is counted for it at once, and told at
//! once: from what this server last read of its community when that reading was begun while the
//! community's hints were followed here ([`Source::KeptSince`]), otherwise from a reading made
//! then.
//!
//! Each counting checks again that every reader may view what they are told of, in one query
//! per community, so one who loses access is told nothing more of it.

use super::{CommunityOnline, community_online_since, hidden_with, renew_community_online};
use crate::context::GlobalServerContext;
use crate::events::{ChannelHome, channel_home, dm_recipients};
use crate::presence_feed::{Heard, HintFeed};
use crate::{ChannelId, CommunityId, UserId};
use aspen_schema::{community_user, dm_recipient, user_block};
use aspen_wire::ephemeral::EphemeralEvent;
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use futures_util::StreamExt;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{error, warn};

/// How long hints are gathered before the communities they may change are looked for.
const WINDOW: Duration = Duration::from_secs(2);

/// The least time between two counts of one channel told to one connection, and between two
/// countings of one community or of one connection's DMs: the owner's rule of one
/// `channelOnline` per channel each ten seconds.
pub const TOLD_EVERY: Duration = Duration::from_secs(10);

/// How often the router tells what waited out [`TOLD_EVERY`], and counts what is due.
const TICK: Duration = Duration::from_secs(1);

/// How many changes from the event feed may wait for the router; past it every community and DM
/// viewed here is counted again.
const MOVES_QUEUE: usize = 4_096;

/// The most hinted users held between countings; past it every community viewed here is
/// counted at the next, as though each had a hinted member.
const MAX_HINTED: usize = 65_536;

/// How many hinted users one query looks for among the members of the communities viewed here.
const MEMBERSHIP_BATCH: usize = 5_000;

/// The most communities counted in one window; the rest are counted in the next.
const COMMUNITIES_PER_WINDOW: usize = 500;

/// How many communities are counted at once, each holding a database connection meanwhile.
const AT_ONCE: usize = 4;

/// How many viewer and recipient pairs one visibility query decides.
const PAIR_BATCH: usize = 5_000;

/// How many frames may wait for one connection; past it the connection is told at the next
/// change.
const DELIVERY_QUEUE: usize = 4;

/// How long a channel a connection looked up is not looked up again. The connection takes at
/// most one `viewing` list a second (`api::event_stream`), so a client switching between lists
/// costs at most `event_feed::MAX_VIEWING` lookups in this time.
const LOOKED_UP_FOR: Duration = Duration::from_secs(5);

/// The server's end of telling online counts; its router starts with the first connection.
#[derive(Default)]
pub struct OnlineFeed {
    router: OnceLock<RouterHandle>,
}

#[derive(Clone)]
struct RouterHandle {
    registrations: mpsc::UnboundedSender<Registration>,
    next_id: Arc<AtomicU64>,
    moves: mpsc::Sender<Moved>,
    /// That a change from the event feed found the queue full and was dropped.
    moves_lost: Arc<AtomicBool>,
}

/// A change in the event stream that may move the online counts of channels viewed here,
/// though nobody's presence changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    /// Who may view which of its channels changed, or who belongs to it.
    Community(CommunityId),
    /// A DM's people changed, to `recipients`.
    Direct {
        dm: ChannelId,
        recipients: Vec<UserId>,
    },
}

enum Registration {
    Add {
        id: u64,
        reader: UserId,
        deliveries: mpsc::Sender<EphemeralEvent>,
    },
    /// What the connection views now, replacing what it viewed.
    View {
        id: u64,
        viewed: Vec<Viewed>,
    },
    Remove(u64),
}

/// A channel a connection views, and where its count comes from.
#[derive(Clone)]
struct Viewed {
    channel: ChannelId,
    place: Place,
}

#[derive(Clone)]
enum Place {
    /// A community channel, or a thread of one, counted as `governing`.
    Community {
        community: CommunityId,
        governing: ChannelId,
    },
    /// A DM or group DM, or a thread of one, and its recipients as it was looked up, by which
    /// hints find it; its count reads them again.
    Direct {
        dm: ChannelId,
        recipients: Vec<UserId>,
    },
}

impl OnlineFeed {
    /// Registers an event stream connection of `reader`'s, which then says what it views.
    pub fn watch(&self, state: &GlobalServerContext, reader: UserId) -> OnlineWatch {
        let router = self.router.get_or_init(|| {
            let (registrations, registered) = mpsc::unbounded_channel();
            let (moves, moved) = mpsc::channel(MOVES_QUEUE);
            let moves_lost = Arc::new(AtomicBool::new(false));
            tokio::spawn(route(state.clone(), registered, moved, moves_lost.clone()));
            RouterHandle {
                registrations,
                next_id: Arc::new(AtomicU64::new(0)),
                moves,
                moves_lost,
            }
        });
        let id = router.next_id.fetch_add(1, Ordering::Relaxed);
        let (deliveries, received) = mpsc::channel(DELIVERY_QUEUE);
        let _ = router.registrations.send(Registration::Add {
            id,
            reader,
            deliveries,
        });
        // A list waiting is replaced by the next; a client sends one as its view changes.
        let (lists, incoming) = mpsc::channel(2);
        tokio::spawn(look_up(
            state.clone(),
            reader,
            id,
            router.registrations.clone(),
            incoming,
        ));
        OnlineWatch {
            id,
            lists,
            received,
            registrations: router.registrations.clone(),
        }
    }
}

impl OnlineFeed {
    /// Says that `moved` may have moved the counts of channels viewed here, from the event feed
    /// as it follows the stream. Nothing is done before a connection here has watched: none
    /// views anything.
    pub fn moved(&self, moved: Moved) {
        if let Some(router) = self.router.get()
            && router.moves.try_send(moved).is_err()
        {
            router.moves_lost.store(true, Ordering::Release);
        }
    }
}

/// One event stream connection's watch on the counts of what it views. Dropping it ends the
/// watch.
pub struct OnlineWatch {
    id: u64,
    lists: mpsc::Sender<Vec<ChannelId>>,
    received: mpsc::Receiver<EphemeralEvent>,
    registrations: mpsc::UnboundedSender<Registration>,
}

impl OnlineWatch {
    /// The channels the connection's client views now (its `viewing` frame), cut as the event
    /// feed cuts them.
    pub fn viewing(&self, channels: Vec<ChannelId>) {
        let _ = self.lists.try_send(channels);
    }

    /// The next `channelOnline` to tell the connection of.
    pub async fn next(&mut self) -> Option<EphemeralEvent> {
        self.received.recv().await
    }
}

impl Drop for OnlineWatch {
    fn drop(&mut self) {
        let _ = self.registrations.send(Registration::Remove(self.id));
    }
}

/// One connection's task finding where each channel it views is counted from, among those its
/// reader may view, and handing that to the router.
async fn look_up(
    state: GlobalServerContext,
    reader: UserId,
    id: u64,
    registrations: mpsc::UnboundedSender<Registration>,
    mut lists: mpsc::Receiver<Vec<ChannelId>>,
) {
    let mut known: HashMap<ChannelId, (Instant, Option<Place>)> = HashMap::new();
    while let Some(list) = lists.recv().await {
        let at = Instant::now();
        known.retain(|_, (when, _)| at.duration_since(*when) < LOOKED_UP_FOR);
        let mut viewed = Vec::new();
        for channel in list {
            let place = match known.get(&channel) {
                Some((_, place)) => place.clone(),
                None => {
                    let place = place_of(&state, reader, channel).await;
                    known.insert(channel, (at, place.clone()));
                    place
                }
            };
            if let Some(place) = place {
                viewed.push(Viewed { channel, place });
            }
        }
        if registrations
            .send(Registration::View { id, viewed })
            .is_err()
        {
            return;
        }
    }
}

/// Where `channel`'s count comes from, when `reader` may view it.
async fn place_of(
    state: &GlobalServerContext,
    reader: UserId,
    channel: ChannelId,
) -> Option<Place> {
    let mut conn = state.connection_pool.get().await.ok()?;
    crate::permissions::channel_access(state, conn.as_mut(), reader, channel)
        .await
        .ok()?;
    match channel_home(state, conn.as_mut(), channel).await.ok()? {
        ChannelHome::Community {
            community,
            governing,
        } => Some(Place::Community {
            community,
            governing,
        }),
        ChannelHome::Direct(dm) => Some(Place::Direct {
            dm,
            recipients: dm_recipients(conn.as_mut(), dm).await.ok()?,
        }),
    }
}

struct Connection {
    reader: UserId,
    deliveries: mpsc::Sender<EphemeralEvent>,
    viewed: Vec<Viewed>,
    /// What each channel it views was last told as, and when.
    told: HashMap<ChannelId, Said>,
    /// Counts waiting to be told: changed within [`TOLD_EVERY`] of the last told, or found its
    /// queue full.
    held: HashMap<ChannelId, u32>,
    /// When its DMs were last counted.
    direct_counted: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Said {
    online: u32,
    at: Instant,
}

/// A count to tell one connection of a channel it views.
struct Told {
    connection: u64,
    channel: ChannelId,
    online: u32,
}

/// One connection's view of a community channel, to count.
struct Reading {
    connection: u64,
    reader: UserId,
    channel: ChannelId,
    governing: ChannelId,
}

/// One connection's view of a DM, to count.
struct DirectReading {
    connection: u64,
    reader: UserId,
    channel: ChannelId,
    dm: ChannelId,
}

/// One community to count, and for whom.
struct CommunityCounting {
    community: CommunityId,
    source: Source,
    readings: Vec<Reading>,
}

/// Which reading of who is online in a community a counting counts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// One read anew: a hint or an event says who is online there may have changed.
    Anew,
    /// One this server began reading at or after this instant, when it began following the
    /// community's presence hints ([`Followed::since`]), or else one read anew. Every change
    /// since is hinted, and a hinted change is counted [`Anew`](Source::Anew) for every
    /// viewer; one before, while nobody here viewed the community, was not followed, and a
    /// reading taken then may hold it still.
    KeptSince(std::time::Instant),
}

/// The connections viewing a community's channels, and when the first of them began to, from
/// which this server has followed the community's presence hints.
struct Followed {
    since: std::time::Instant,
    viewers: HashSet<u64>,
}

/// What a counting reads and counts.
struct Counting {
    communities: Vec<CommunityCounting>,
    direct: Vec<DirectReading>,
}

/// What the router's task in flight found.
enum Outcome {
    /// The communities viewed here that a hinted user belongs to.
    Found(HashSet<CommunityId>),
    Counted(Vec<Told>),
}

#[derive(Default)]
struct Router {
    connections: HashMap<u64, Connection>,
    /// The communities viewed here: who views a channel of each, and since when.
    by_community: HashMap<CommunityId, Followed>,
    /// The connections viewing a DM each user is a recipient of.
    by_recipient: HashMap<UserId, HashSet<u64>>,
    /// The connections viewing each DM.
    by_dm: HashMap<ChannelId, HashSet<u64>>,
    /// Users hinted since the communities they belong to were last looked for.
    hinted: HashSet<UserId>,
    /// More users were hinted than `MAX_HINTED`: every community viewed here is to be counted.
    overflowed: bool,
    /// When hinted users were last looked for.
    found_at: Option<Instant>,
    /// Communities to count, found, moved, or waiting out [`TOLD_EVERY`].
    due: HashSet<CommunityId>,
    /// When each community viewed here was last counted.
    counted: HashMap<CommunityId, Instant>,
    /// Communities moved by an event, to be counted again one [`TOLD_EVERY`] after they are
    /// next counted, by when the change it announced has committed.
    again: HashSet<CommunityId>,
    /// Connections whose DMs are to be counted.
    due_direct: HashSet<u64>,
    /// Connections whose DMs are to be counted again after their next counting, as `again`.
    again_direct: HashSet<u64>,
    /// Channels connections began to view, to count for them at once.
    fresh: Vec<(u64, ChannelId)>,
    /// Connections holding counts to tell.
    holding: HashSet<u64>,
}

impl Router {
    fn register(&mut self, registration: Registration) {
        match registration {
            Registration::Add {
                id,
                reader,
                deliveries,
            } => {
                self.connections.insert(
                    id,
                    Connection {
                        reader,
                        deliveries,
                        viewed: Vec::new(),
                        told: HashMap::new(),
                        held: HashMap::new(),
                        direct_counted: None,
                    },
                );
            }
            Registration::View { id, viewed } => {
                if !self.connections.contains_key(&id) {
                    return;
                }
                let left = self.unindex(id);
                let connection = self.connections.get_mut(&id).expect("checked above");
                let was: HashSet<ChannelId> = connection.viewed.iter().map(|v| v.channel).collect();
                let channels: HashSet<ChannelId> = viewed.iter().map(|v| v.channel).collect();
                connection
                    .told
                    .retain(|channel, _| channels.contains(channel));
                connection
                    .held
                    .retain(|channel, _| channels.contains(channel));
                self.fresh.extend(
                    viewed
                        .iter()
                        .filter(|v| !was.contains(&v.channel))
                        .map(|v| (id, v.channel)),
                );
                connection.viewed = viewed;
                self.index(id);
                self.forget_unviewed(left);
            }
            Registration::Remove(id) => {
                let left = self.unindex(id);
                self.forget_unviewed(left);
                self.connections.remove(&id);
                self.due_direct.remove(&id);
                self.again_direct.remove(&id);
                self.holding.remove(&id);
            }
        }
    }

    fn index(&mut self, id: u64) {
        let Some(connection) = self.connections.get(&id) else {
            return;
        };
        for viewed in &connection.viewed {
            match &viewed.place {
                Place::Community { community, .. } => {
                    self.by_community
                        .entry(*community)
                        .or_insert_with(|| Followed {
                            since: std::time::Instant::now(),
                            viewers: HashSet::new(),
                        })
                        .viewers
                        .insert(id);
                }
                Place::Direct { dm, recipients } => {
                    self.by_dm.entry(*dm).or_default().insert(id);
                    for recipient in recipients {
                        self.by_recipient.entry(*recipient).or_default().insert(id);
                    }
                }
            }
        }
    }

    /// Takes connection `id` out of the indexes, and answers the communities it viewed, which
    /// stay followed, perhaps by nobody, until [`forget_unviewed`](Self::forget_unviewed), so a
    /// connection moving between channels of one community leaves it followed throughout.
    fn unindex(&mut self, id: u64) -> Vec<CommunityId> {
        let Some(connection) = self.connections.get(&id) else {
            return Vec::new();
        };
        let mut left = Vec::new();
        for viewed in &connection.viewed {
            match &viewed.place {
                Place::Community { community, .. } => {
                    if let Some(followed) = self.by_community.get_mut(community) {
                        followed.viewers.remove(&id);
                        left.push(*community);
                    }
                }
                Place::Direct { dm, recipients } => {
                    if let Some(ids) = self.by_dm.get_mut(dm) {
                        ids.remove(&id);
                        if ids.is_empty() {
                            self.by_dm.remove(dm);
                        }
                    }
                    for recipient in recipients {
                        if let Some(ids) = self.by_recipient.get_mut(recipient) {
                            ids.remove(&id);
                            if ids.is_empty() {
                                self.by_recipient.remove(recipient);
                            }
                        }
                    }
                }
            }
        }
        left
    }

    /// Stops following those of `communities` nobody here views any longer. Their hints are
    /// dropped from now on, so whoever views one next is counted from a reading taken after.
    fn forget_unviewed(&mut self, communities: Vec<CommunityId>) {
        for community in communities {
            if self
                .by_community
                .get(&community)
                .is_some_and(|followed| followed.viewers.is_empty())
            {
                self.by_community.remove(&community);
                self.counted.remove(&community);
                self.again.remove(&community);
            }
        }
    }

    fn hint(&mut self, users: Vec<UserId>) {
        for user in users {
            if let Some(ids) = self.by_recipient.get(&user) {
                self.due_direct.extend(ids);
            }
            if self.overflowed {
                continue;
            }
            if self.hinted.len() >= MAX_HINTED {
                self.overflowed = true;
                self.hinted.clear();
                continue;
            }
            self.hinted.insert(user);
        }
    }

    /// What the event feed says may have moved counts viewed here: counted as soon as
    /// [`TOLD_EVERY`] allows, and again one later.
    fn moved(&mut self, moved: Moved) {
        match moved {
            Moved::Community(community) => {
                if self.by_community.contains_key(&community) {
                    self.due.insert(community);
                    self.again.insert(community);
                }
            }
            Moved::Direct { dm, recipients } => {
                let Some(ids) = self.by_dm.get(&dm).cloned() else {
                    return;
                };
                for id in ids {
                    // Its new people's presence makes it due from now on. The connection's
                    // communities are indexed again at once, so none is left unviewed.
                    self.unindex(id);
                    if let Some(connection) = self.connections.get_mut(&id) {
                        for viewed in &mut connection.viewed {
                            if let Place::Direct {
                                dm: of,
                                recipients: held,
                            } = &mut viewed.place
                                && *of == dm
                            {
                                held.clone_from(&recipients);
                            }
                        }
                    }
                    self.index(id);
                    self.due_direct.insert(id);
                    self.again_direct.insert(id);
                }
            }
        }
    }

    /// Presence hints were lost on their way here: everything viewed here is counted again.
    /// Presence is read from Valkey, which a hint never runs ahead of, so once is enough.
    fn hints_lost(&mut self) {
        self.due.extend(self.by_community.keys());
        self.due_direct.extend(self.connections.keys());
    }

    /// Changes from the event feed were dropped: everything viewed here is counted again.
    fn moves_lost(&mut self) {
        self.due.extend(self.by_community.keys());
        self.again.extend(self.by_community.keys());
        self.due_direct.extend(self.connections.keys());
        self.again_direct.extend(self.connections.keys());
    }

    /// The hinted users and the communities viewed here to look for them in, when any were
    /// hinted and the last look was a [`WINDOW`] ago; every community viewed here is due at
    /// once when too many were.
    fn take_hinted(&mut self, now: Instant) -> Option<(Vec<UserId>, Vec<CommunityId>)> {
        if self.overflowed {
            self.overflowed = false;
            self.due.extend(self.by_community.keys());
            return None;
        }
        if self.hinted.is_empty() || self.by_community.is_empty() {
            self.hinted.clear();
            return None;
        }
        if self
            .found_at
            .is_some_and(|at| now.duration_since(at) < WINDOW)
        {
            return None;
        }
        self.found_at = Some(now);
        Some((
            self.hinted.drain().collect(),
            self.by_community.keys().copied().collect(),
        ))
    }

    /// What is due now: the channels connections began to view; at most
    /// `COMMUNITIES_PER_WINDOW` due communities not counted in the last [`TOLD_EVERY`], the rest
    /// left due; and the DMs of due connections not counted in it.
    fn take_counting(&mut self, now: Instant) -> Option<Counting> {
        let rested =
            |at: Option<&Instant>| at.is_none_or(|at| now.duration_since(*at) >= TOLD_EVERY);
        self.due
            .retain(|community| self.by_community.contains_key(community));
        let ready: Vec<CommunityId> = self
            .due
            .iter()
            .filter(|community| rested(self.counted.get(community)))
            .copied()
            .take(COMMUNITIES_PER_WINDOW)
            .collect();
        for community in &ready {
            self.counted.insert(*community, now);
            // One moved is counted once more, a while after.
            if !self.again.remove(community) {
                self.due.remove(community);
            }
        }
        let mut communities: Vec<CommunityCounting> = ready
            .into_iter()
            .map(|community| CommunityCounting {
                community,
                source: Source::Anew,
                readings: self.by_community[&community]
                    .viewers
                    .iter()
                    .flat_map(|id| self.community_readings(*id, community, None))
                    .collect(),
            })
            .collect();
        let mut direct: Vec<DirectReading> = Vec::new();
        let ready_direct: Vec<u64> = self
            .due_direct
            .iter()
            .filter(|id| {
                self.connections
                    .get(id)
                    .is_some_and(|connection| rested(connection.direct_counted.as_ref()))
            })
            .copied()
            .collect();
        for id in ready_direct {
            if !self.again_direct.remove(&id) {
                self.due_direct.remove(&id);
            }
            let connection = self.connections.get_mut(&id).expect("filtered above");
            connection.direct_counted = Some(now);
            direct.extend(Self::direct_readings(id, connection, None));
        }
        self.due_direct
            .retain(|id| self.connections.contains_key(id));
        for (id, channel) in std::mem::take(&mut self.fresh) {
            let Some(connection) = self.connections.get(&id) else {
                continue;
            };
            let Some(viewed) = connection.viewed.iter().find(|v| v.channel == channel) else {
                continue;
            };
            match &viewed.place {
                Place::Community { community, .. } => {
                    let readings = self.community_readings(id, *community, Some(channel));
                    match communities.iter_mut().find(|c| c.community == *community) {
                        // Counted anew for everyone viewing it, this connection among them.
                        Some(counting) if counting.source == Source::Anew => {}
                        Some(counting) => counting.readings.extend(readings),
                        None => communities.push(CommunityCounting {
                            community: *community,
                            // A change hinted and not yet counted, waiting out `TOLD_EVERY`,
                            // is in no reading kept from before it.
                            source: if self.due.contains(community) {
                                Source::Anew
                            } else {
                                Source::KeptSince(self.by_community[community].since)
                            },
                            readings,
                        }),
                    }
                }
                Place::Direct { .. } => {
                    direct.extend(Self::direct_readings(id, connection, Some(channel)));
                }
            }
        }
        (!communities.is_empty() || !direct.is_empty()).then_some(Counting {
            communities,
            direct,
        })
    }

    /// Connection `id`'s readings of `community`'s channels it views, or of `only` among them.
    fn community_readings(
        &self,
        id: u64,
        community: CommunityId,
        only: Option<ChannelId>,
    ) -> Vec<Reading> {
        let Some(connection) = self.connections.get(&id) else {
            return Vec::new();
        };
        connection
            .viewed
            .iter()
            .filter(|viewed| only.is_none_or(|channel| channel == viewed.channel))
            .filter_map(|viewed| match viewed.place {
                Place::Community {
                    community: of,
                    governing,
                } if of == community => Some(Reading {
                    connection: id,
                    reader: connection.reader,
                    channel: viewed.channel,
                    governing,
                }),
                Place::Community { .. } | Place::Direct { .. } => None,
            })
            .collect()
    }

    /// Connection `id`'s readings of the DMs it views, or of `only` among them.
    fn direct_readings(
        id: u64,
        connection: &Connection,
        only: Option<ChannelId>,
    ) -> Vec<DirectReading> {
        connection
            .viewed
            .iter()
            .filter(|viewed| only.is_none_or(|channel| channel == viewed.channel))
            .filter_map(|viewed| match viewed.place {
                Place::Direct { dm, .. } => Some(DirectReading {
                    connection: id,
                    reader: connection.reader,
                    channel: viewed.channel,
                    dm,
                }),
                Place::Community { .. } => None,
            })
            .collect()
    }

    /// Tells each connection still viewing the channel its count, where it differs from what
    /// it was last told and [`TOLD_EVERY`] has passed since; otherwise holds it, the latest
    /// replacing the last, to tell when it has.
    fn tell(&mut self, counts: Vec<Told>, now: Instant) {
        for Told {
            connection: id,
            channel,
            online,
        } in counts
        {
            let Some(connection) = self.connections.get_mut(&id) else {
                continue;
            };
            if !connection.viewed.iter().any(|v| v.channel == channel) {
                continue;
            }
            connection.held.insert(channel, online);
            if Self::tell_held(connection, channel, now) {
                self.holding.insert(id);
            }
        }
    }

    /// Tells what connections hold that has waited out [`TOLD_EVERY`], or found a full queue.
    fn tell_waiting(&mut self, now: Instant) {
        let holding: Vec<u64> = self.holding.drain().collect();
        for id in holding {
            let Some(connection) = self.connections.get_mut(&id) else {
                continue;
            };
            let channels: Vec<ChannelId> = connection.held.keys().copied().collect();
            let mut still = false;
            for channel in channels {
                still |= Self::tell_held(connection, channel, now);
            }
            if still {
                self.holding.insert(id);
            }
        }
    }

    /// Tells `connection` the count it holds of `channel` if it may now, and answers whether it
    /// still holds one.
    fn tell_held(connection: &mut Connection, channel: ChannelId, now: Instant) -> bool {
        let Some(&online) = connection.held.get(&channel) else {
            return false;
        };
        match connection.told.get(&channel) {
            Some(said) if said.online == online => {
                connection.held.remove(&channel);
                return false;
            }
            Some(said) if now.duration_since(said.at) < TOLD_EVERY => return true,
            Some(_) | None => {}
        }
        let event = EphemeralEvent::ChannelOnline {
            channel_id: channel,
            online,
        };
        if connection.deliveries.try_send(event).is_err() {
            return true;
        }
        connection.held.remove(&channel);
        connection.told.insert(channel, Said { online, at: now });
        false
    }
}

async fn route(
    state: GlobalServerContext,
    mut registrations: mpsc::UnboundedReceiver<Registration>,
    mut moves: mpsc::Receiver<Moved>,
    moves_lost: Arc<AtomicBool>,
) {
    let mut hints = HintFeed::subscribe(&state.bus).await;
    let mut router = Router::default();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut working: Option<tokio::task::JoinHandle<crate::Result<Outcome>>> = None;
    // Starts counting what is due, when nothing is in flight.
    let count_due =
        |router: &mut Router,
         working: &mut Option<tokio::task::JoinHandle<crate::Result<Outcome>>>| {
            if working.is_none()
                && let Some(counting) = router.take_counting(Instant::now())
            {
                let state = state.clone();
                *working = Some(tokio::spawn(async move {
                    Ok(Outcome::Counted(count(&state, counting).await))
                }));
            }
        };
    loop {
        tokio::select! {
            registration = registrations.recv() => {
                // The feed is gone: the server is stopping.
                let Some(registration) = registration else {
                    return;
                };
                router.register(registration);
                // A channel only now viewed is counted at once.
                if !router.fresh.is_empty() {
                    count_due(&mut router, &mut working);
                }
            },
            moved = moves.recv() => {
                let Some(moved) = moved else {
                    return;
                };
                router.moved(moved);
            },
            heard = hints.next() => match heard {
                Heard::Hinted(users) => router.hint(users),
                Heard::Lost(_) => router.hints_lost(),
            },
            _ = tick.tick() => {
                let now = Instant::now();
                if moves_lost.swap(false, Ordering::AcqRel) {
                    router.moves_lost();
                }
                router.tell_waiting(now);
                if working.is_none() {
                    if let Some((users, communities)) = router.take_hinted(now) {
                        let state = state.clone();
                        working = Some(tokio::spawn(async move {
                            find(&state, users, communities).await.map(Outcome::Found)
                        }));
                    } else {
                        count_due(&mut router, &mut working);
                    }
                }
            },
            done = async { working.as_mut().expect("guarded").await }, if working.is_some() => {
                working = None;
                match done {
                    Ok(Ok(Outcome::Found(communities))) => router.due.extend(communities),
                    Ok(Ok(Outcome::Counted(counts))) => router.tell(counts, Instant::now()),
                    Ok(Err(e)) => warn!(error = %e, "could not find the communities of presence hints"),
                    Err(e) => error!("counting who is online in viewed channels failed: {e}"),
                }
                // What came due meanwhile is counted at once rather than a tick later.
                count_due(&mut router, &mut working);
            },
        }
    }
}

/// Which of `communities` any of `users` belongs to.
async fn find(
    state: &GlobalServerContext,
    users: Vec<UserId>,
    communities: Vec<CommunityId>,
) -> crate::Result<HashSet<CommunityId>> {
    let mut conn = state.connection_pool.get().await?;
    let mut found = HashSet::new();
    for batch in users.chunks(MEMBERSHIP_BATCH) {
        let of: Vec<CommunityId> = community_user::table
            .select(community_user::community)
            .distinct()
            .filter(community_user::community.eq_any(&communities))
            .filter(community_user::user.eq_any(batch))
            .load(conn.as_mut())
            .await?;
        found.extend(of);
    }
    Ok(found)
}

/// Each reading's count; a community or the DMs that cannot be counted are left out, to be
/// counted at the next change.
async fn count(state: &GlobalServerContext, counting: Counting) -> Vec<Told> {
    let mut told: Vec<Told> = futures_util::stream::iter(counting.communities)
        .map(|counting| async move {
            count_community(state, counting).await.unwrap_or_else(|e| {
                warn!(error = %e, "could not count who is online in a community's channels");
                Vec::new()
            })
        })
        .buffer_unordered(AT_ONCE)
        .flat_map(futures_util::stream::iter)
        .collect()
        .await;
    match count_direct(state, counting.direct).await {
        Ok(direct) => told.extend(direct),
        Err(e) => warn!(error = %e, "could not count who is online in DMs"),
    }
    told
}

async fn count_community(
    state: &GlobalServerContext,
    CommunityCounting {
        community,
        source,
        readings,
    }: CommunityCounting,
) -> crate::Result<Vec<Told>> {
    let online: Arc<CommunityOnline> = match source {
        Source::Anew => renew_community_online(state, community).await?,
        Source::KeptSince(since) => community_online_since(state, community, since).await?,
    };
    let mut conn = state.connection_pool.get().await?;
    let pairs: Vec<(UserId, ChannelId)> = readings
        .iter()
        .map(|reading| (reading.reader, reading.governing))
        .collect();
    let allowed = crate::visibility::may_view(conn.as_mut(), community, &pairs).await?;
    let readers: Vec<UserId> = pairs.iter().map(|(reader, _)| *reader).collect();
    let listed: Vec<UserId> = online.online.iter().copied().collect();
    let mut blockers: HashMap<UserId, HashSet<UserId>> = HashMap::new();
    if !listed.is_empty() {
        for (blocked, blocker) in user_block::table
            .select((user_block::blocked, user_block::blocker))
            .filter(user_block::blocked.eq_any(&readers))
            .filter(user_block::blocker.eq_any(&listed))
            .load::<(UserId, UserId)>(conn.as_mut())
            .await?
        {
            if blocked != blocker {
                blockers.entry(blocked).or_default().insert(blocker);
            }
        }
    }
    let mut told = Vec::with_capacity(readings.len());
    for reading in readings {
        if !allowed.contains(&(reading.reader, reading.governing)) {
            continue;
        }
        let hidden = match blockers.get(&reading.reader) {
            Some(theirs) => {
                hidden_with(conn.as_mut(), community, reading.governing, theirs).await?
            }
            None => 0,
        };
        told.push(Told {
            connection: reading.connection,
            channel: reading.channel,
            online: online.count_for(reading.reader, reading.governing, hidden),
        });
    }
    Ok(told)
}

/// Each DM reading's count, from its recipients read again: a reader no longer among them is
/// told nothing.
async fn count_direct(
    state: &GlobalServerContext,
    readings: Vec<DirectReading>,
) -> crate::Result<Vec<Told>> {
    if readings.is_empty() {
        return Ok(Vec::new());
    }
    let dms: Vec<ChannelId> = readings
        .iter()
        .map(|r| r.dm)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut conn = state.connection_pool.get().await?;
    let mut recipients: HashMap<ChannelId, Vec<UserId>> = HashMap::new();
    for (dm, user) in dm_recipient::table
        .select((dm_recipient::channel, dm_recipient::user))
        .filter(dm_recipient::channel.eq_any(&dms))
        .load::<(ChannelId, UserId)>(conn.as_mut())
        .await?
    {
        recipients.entry(dm).or_default().push(user);
    }
    let readings: Vec<(DirectReading, &Vec<UserId>)> = readings
        .into_iter()
        .filter_map(|reading| {
            let of = recipients.get(&reading.dm)?;
            of.contains(&reading.reader).then_some((reading, of))
        })
        .collect();
    let pairs: Vec<(UserId, UserId)> = readings
        .iter()
        .flat_map(|(reading, of)| {
            of.iter()
                .filter(|user| **user != reading.reader)
                .map(|user| (reading.reader, *user))
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut visible = HashSet::new();
    for batch in pairs.chunks(PAIR_BATCH) {
        visible.extend(crate::user_status::presence_visible_pairs(conn.as_mut(), batch).await?);
    }
    drop(conn);
    let asked: Vec<UserId> = visible
        .iter()
        .map(|(_, user)| *user)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let online = crate::user_status::online_among(state, asked).await?;
    Ok(readings
        .into_iter()
        .map(|(reading, of)| {
            let others = of
                .iter()
                .filter(|user| {
                    **user != reading.reader
                        && visible.contains(&(reading.reader, **user))
                        && online.contains(user)
                })
                .count() as u32;
            Told {
                connection: reading.connection,
                channel: reading.channel,
                online: others + 1,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn user(n: u128) -> UserId {
        UserId(Uuid::from_u128(n))
    }

    fn channel(n: u128) -> ChannelId {
        ChannelId(Uuid::from_u128(n))
    }

    fn community(n: u128) -> CommunityId {
        CommunityId(Uuid::from_u128(n))
    }

    fn connected(router: &mut Router, id: u64, reader: UserId) -> mpsc::Receiver<EphemeralEvent> {
        connected_with(router, id, reader, DELIVERY_QUEUE)
    }

    fn connected_with(
        router: &mut Router,
        id: u64,
        reader: UserId,
        queue: usize,
    ) -> mpsc::Receiver<EphemeralEvent> {
        let (deliveries, received) = mpsc::channel(queue);
        router.register(Registration::Add {
            id,
            reader,
            deliveries,
        });
        received
    }

    fn in_community(n: u128) -> Viewed {
        Viewed {
            channel: channel(n),
            place: Place::Community {
                community: community(n),
                governing: channel(n),
            },
        }
    }

    fn view(router: &mut Router, id: u64, viewed: Vec<Viewed>) {
        router.register(Registration::View { id, viewed });
    }

    fn told(online: u32) -> Told {
        Told {
            connection: 1,
            channel: channel(10),
            online,
        }
    }

    fn counts(received: &mut mpsc::Receiver<EphemeralEvent>) -> Vec<u32> {
        let mut counts = Vec::new();
        while let Ok(event) = received.try_recv() {
            let EphemeralEvent::ChannelOnline { online, .. } = event else {
                panic!("not a count: {event:?}");
            };
            counts.push(online);
        }
        counts
    }

    fn seconds(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_hinted_recipient_makes_their_dms_viewed_here_due() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(
            &mut router,
            1,
            vec![Viewed {
                channel: channel(10),
                place: Place::Direct {
                    dm: channel(10),
                    recipients: vec![user(1), user(2)],
                },
            }],
        );
        let first = router.take_counting(now).expect("counted as it is viewed");
        assert_eq!(first.direct.len(), 1);
        router.hint(vec![user(3)]);
        assert!(router.due_direct.is_empty());
        router.hint(vec![user(2)]);
        let counting = router
            .take_counting(now)
            .expect("the DM is due: it was never counted but for its first viewing");
        assert_eq!(counting.direct.len(), 1);
        assert_eq!(counting.direct[0].dm, channel(10));
    }

    #[test]
    fn a_view_replaced_leaves_nothing_of_the_last_indexed() {
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        view(
            &mut router,
            1,
            vec![
                in_community(20),
                Viewed {
                    channel: channel(30),
                    place: Place::Direct {
                        dm: channel(30),
                        recipients: vec![user(1), user(2)],
                    },
                },
            ],
        );
        assert!(!router.by_community.contains_key(&community(10)));
        assert!(router.by_community.contains_key(&community(20)));
        assert!(router.by_dm.contains_key(&channel(30)));
        router.register(Registration::Remove(1));
        assert!(router.by_community.is_empty());
        assert!(router.by_dm.is_empty());
        assert!(router.by_recipient.is_empty());
        assert!(router.connections.is_empty());
    }

    #[test]
    fn too_many_hints_make_every_viewed_community_due() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.fresh.clear();
        router.hint((0..=MAX_HINTED as u128).map(|n| user(1_000 + n)).collect());
        assert!(router.take_hinted(now).is_none());
        let counting = router.take_counting(now).expect("the community is due");
        assert_eq!(counting.communities.len(), 1);
        assert_eq!(counting.communities[0].readings.len(), 1);
    }

    #[test]
    fn hints_are_looked_for_once_a_window() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.hint(vec![user(2)]);
        assert!(router.take_hinted(now).is_some());
        router.hint(vec![user(3)]);
        assert!(router.take_hinted(now + WINDOW / 2).is_none());
        assert!(router.take_hinted(now + WINDOW).is_some());
    }

    #[test]
    fn a_burst_is_told_once_then_its_latest_as_the_window_ends() {
        let now = Instant::now();
        let mut router = Router::default();
        let mut received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.tell(vec![told(3)], now);
        router.tell(vec![told(4)], now + seconds(1));
        router.tell(vec![told(5)], now + seconds(2));
        router.tell_waiting(now + TOLD_EVERY - seconds(1));
        assert_eq!(counts(&mut received), [3]);
        router.tell_waiting(now + TOLD_EVERY);
        assert_eq!(counts(&mut received), [5]);
        assert!(router.holding.is_empty());
    }

    #[test]
    fn a_count_back_to_what_was_told_is_not_told_again() {
        let now = Instant::now();
        let mut router = Router::default();
        let mut received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.tell(vec![told(3)], now);
        router.tell(vec![told(4)], now + seconds(1));
        router.tell(vec![told(3)], now + seconds(2));
        router.tell_waiting(now + TOLD_EVERY * 2);
        assert_eq!(counts(&mut received), [3]);
        // Nor is the same count told twice, however far apart.
        router.tell(vec![told(3)], now + TOLD_EVERY * 3);
        assert_eq!(counts(&mut received), Vec::<u32>::new());
    }

    #[test]
    fn a_change_once_the_window_has_passed_is_told_at_once() {
        let now = Instant::now();
        let mut router = Router::default();
        let mut received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.tell(vec![told(3)], now);
        router.tell(vec![told(4)], now + TOLD_EVERY);
        assert_eq!(counts(&mut received), [3, 4]);
        // A channel no longer viewed is told nothing.
        view(&mut router, 1, Vec::new());
        router.tell(vec![told(5)], now + TOLD_EVERY * 3);
        assert_eq!(counts(&mut received), Vec::<u32>::new());
    }

    #[test]
    fn a_count_that_finds_the_queue_full_is_told_at_the_next_tick() {
        let now = Instant::now();
        let mut router = Router::default();
        let mut received = connected_with(&mut router, 1, user(1), 1);
        view(&mut router, 1, vec![in_community(10), in_community(20)]);
        router.tell(
            vec![
                told(3),
                Told {
                    connection: 1,
                    channel: channel(20),
                    online: 7,
                },
            ],
            now,
        );
        assert_eq!(counts(&mut received), [3]);
        router.tell_waiting(now + TICK);
        assert_eq!(counts(&mut received), [7]);
    }

    /// Viewing `channel(n)`, a channel of `community(of)` governed by itself.
    fn in_community_of(n: u128, of: u128) -> Viewed {
        Viewed {
            channel: channel(n),
            place: Place::Community {
                community: community(of),
                governing: channel(n),
            },
        }
    }

    fn only_community(counting: &Counting) -> &CommunityCounting {
        let [only] = counting.communities.as_slice() else {
            panic!("one community");
        };
        only
    }

    #[test]
    fn a_channel_begun_viewing_is_counted_at_once_from_a_reading_since_it_was_followed() {
        let now = Instant::now();
        let mut router = Router::default();
        let mut first = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        let since = router.by_community[&community(10)].since;
        let counting = router.take_counting(now).expect("its first viewing");
        assert_eq!(only_community(&counting).source, Source::KeptSince(since));
        // Moving to another of its channels leaves the community followed throughout.
        view(&mut router, 1, vec![in_community_of(11, 10)]);
        let counting = router.take_counting(now).expect("its other channel");
        assert_eq!(only_community(&counting).source, Source::KeptSince(since));
        view(&mut router, 1, vec![in_community(10)]);
        router.take_counting(now).expect("back");
        // A second viewer is counted at once and alone, from the same.
        let mut second = connected(&mut router, 2, user(2));
        view(&mut router, 2, vec![in_community(10)]);
        let counting = router
            .take_counting(now + seconds(1))
            .expect("counted as it is viewed");
        let only = only_community(&counting);
        assert_eq!(only.source, Source::KeptSince(since));
        assert_eq!(only.readings.len(), 1);
        assert_eq!(only.readings[0].connection, 2);
        router.tell(
            vec![Told {
                connection: 2,
                channel: channel(10),
                online: 4,
            }],
            now + seconds(1),
        );
        assert_eq!(counts(&mut second), [4]);
        assert_eq!(counts(&mut first), Vec::<u32>::new());
    }

    /// While nobody here views a community its presence hints are dropped, so a reading taken
    /// then (a count read over REST, or for a viewer since gone) may hold someone online whose
    /// presence has since run out. Whoever views it next is counted, at once, from a reading
    /// taken after it was followed again.
    #[test]
    fn a_community_viewed_again_is_counted_from_a_reading_taken_after() {
        let now = Instant::now();
        let mut router = Router::default();
        let _first = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.take_counting(now).expect("its first viewing");
        view(&mut router, 1, vec![in_community(20)]);
        router.take_counting(now).expect("the other community");
        assert!(!router.by_community.contains_key(&community(10)));
        // Unfollowed: a hint of its member's presence running out is dropped.
        router.hint(vec![user(3)]);
        assert_eq!(
            router.take_hinted(now + WINDOW),
            Some((vec![user(3)], vec![community(20)]))
        );
        let read_unfollowed = std::time::Instant::now();
        std::thread::sleep(Duration::from_millis(1));
        let _second = connected(&mut router, 2, user(2));
        view(&mut router, 2, vec![in_community(10)]);
        let counting = router
            .take_counting(now + seconds(1))
            .expect("counted as it is viewed, without waiting out a window");
        let only = only_community(&counting);
        assert_eq!(only.readings.len(), 1);
        assert_eq!(only.readings[0].connection, 2);
        let Source::KeptSince(since) = only.source else {
            panic!("counted from a kept reading only when one is new enough");
        };
        assert!(
            since > read_unfollowed,
            "a reading taken while the community was unfollowed is not reused"
        );
    }

    /// A change hinted while a community is viewed and not yet counted, waiting out
    /// `TOLD_EVERY`, is in no reading kept from before it.
    #[test]
    fn a_channel_begun_viewing_in_a_due_community_is_read_anew() {
        let now = Instant::now();
        let mut router = Router::default();
        let _first = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.take_counting(now).expect("its first viewing");
        router.due.insert(community(10));
        router.take_counting(now).expect("due");
        router.due.insert(community(10));
        assert!(router.take_counting(now + seconds(1)).is_none());
        let _second = connected(&mut router, 2, user(2));
        view(&mut router, 2, vec![in_community(10)]);
        let counting = router
            .take_counting(now + seconds(1))
            .expect("counted as it is viewed");
        let only = only_community(&counting);
        assert_eq!(only.source, Source::Anew);
        assert_eq!(only.readings.len(), 1);
        assert!(
            router.due.contains(&community(10)),
            "still due for everyone"
        );
    }

    #[test]
    fn a_due_community_waits_out_the_window_it_was_counted_in() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.fresh.clear();
        router.due.insert(community(10));
        assert!(router.take_counting(now).is_some());
        router.due.insert(community(10));
        assert!(router.take_counting(now + seconds(3)).is_none());
        let counting = router.take_counting(now + TOLD_EVERY).expect("rested");
        assert!(counting.communities[0].source == Source::Anew);
        assert!(router.take_counting(now + TOLD_EVERY * 3).is_none());
    }

    #[test]
    fn a_moved_community_is_counted_now_and_again_a_window_later() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.fresh.clear();
        router.moved(Moved::Community(community(20)));
        assert!(router.take_counting(now).is_none(), "not viewed here");
        router.moved(Moved::Community(community(10)));
        assert!(router.take_counting(now).is_some());
        assert!(router.take_counting(now + seconds(5)).is_none());
        assert!(router.take_counting(now + TOLD_EVERY).is_some());
        assert!(router.take_counting(now + TOLD_EVERY * 3).is_none());
    }

    #[test]
    fn a_dm_whose_people_changed_follows_its_new_ones() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(
            &mut router,
            1,
            vec![Viewed {
                channel: channel(10),
                place: Place::Direct {
                    dm: channel(10),
                    recipients: vec![user(1), user(2)],
                },
            }],
        );
        router.fresh.clear();
        router.moved(Moved::Direct {
            dm: channel(10),
            recipients: vec![user(1), user(3)],
        });
        assert_eq!(router.take_counting(now).expect("moved").direct.len(), 1);
        assert!(!router.by_recipient.contains_key(&user(2)));
        router.hint(vec![user(3)]);
        assert!(router.due_direct.contains(&1));
        assert!(router.take_counting(now + seconds(1)).is_none());
        assert!(router.take_counting(now + TOLD_EVERY).is_some());
    }

    #[test]
    fn lost_moves_count_everything_viewed_here() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.fresh.clear();
        router.moves_lost();
        assert_eq!(
            router.take_counting(now).expect("lost").communities.len(),
            1
        );
    }

    #[test]
    fn lost_hints_count_everything_viewed_here_once_from_presence_read_again() {
        let now = Instant::now();
        let mut router = Router::default();
        let _received = connected(&mut router, 1, user(1));
        view(&mut router, 1, vec![in_community(10)]);
        router.fresh.clear();
        router.hints_lost();
        let counting = router.take_counting(now).expect("lost");
        assert_eq!(counting.communities.len(), 1);
        assert!(counting.communities[0].source == Source::Anew);
        assert!(
            router
                .take_counting(now + TOLD_EVERY + TICK)
                .is_none_or(|again| again.communities.is_empty()),
            "presence runs ahead of no commit, so once is enough"
        );
    }
}
