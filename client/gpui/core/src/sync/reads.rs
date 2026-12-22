//! What the views ask the sync for: a channel's messages a window at a time, people the store
//! lacks, a community read again, read positions reported, and messages sent.

use super::{Load, Status, Sync, WindowLoad, not_found};
use crate::net::stream::reconnect_delay;
use crate::net::{Error, server_delay};
use crate::store::{MessageWindow, RecordStore, WindowRecency};
use aspen_client_api::operations::{
    self as ops, GetCommunityQuery, ListChannelMessagesQuery, ReadUsersQuery,
};
use aspen_client_api::{CommunityInclude, HeldMessage, Included, MessageInclude, ReadStateUpdate};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::request::MessageCreateRequest;
use aspen_wire::message_enum::server_event::{ReactEvent, ServerEvent};
use aspen_wire::message_enum::{Channel, Message, User};
use aspen_wire::{AttachmentId, ChannelId, CommunityId, MessageId, UserId};
use futures::FutureExt;
use futures::future::LocalBoxFuture;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// How many messages a channel opens with.
pub const MESSAGE_PAGE_SIZE: i32 = 50;
/// How many messages each page of history adds.
pub const HISTORY_PAGE_SIZE: i32 = 50;
/// How many messages a window around one message holds on each side of it.
pub const MESSAGE_AROUND_RADIUS: i32 = 25;

/// The most channels a bootstrap reads the windows of for views yet to open
/// ([`Sync::expect_place`]): the place a restart opens at, and links handed to it as it starts.
pub const EXPECTED_PLACES_MAX: usize = 4;

/// How long read positions gather before they are reported, so reading down a busy channel
/// sends one request rather than one per message.
pub const READ_REPORT: Duration = Duration::from_secs(1);
/// Across how long the reads of a community's access, asked for by events many members receive
/// at once, are spread, so they do not all reach the deployment together.
pub const ACCESS_RELOAD_SPREAD: Duration = Duration::from_secs(2);
/// How long after an event a read it asks for is sent. The deployment announces a change just
/// before committing it, so a read sent as the event arrives may answer with what stood before
/// the change, or that a community just joined is not there, and nothing would ask again.
pub const COMMIT_ALLOWANCE: Duration = Duration::from_millis(500);
/// How many times what an event told of is read before it is given up, where an answer shows
/// that the change was not yet committed: that may take longer than [`COMMIT_ALLOWANCE`].
pub(super) const ANNOUNCED_READ_ATTEMPTS: u32 = 6;
/// How long a read that found nothing of a record an event just named waits to be made again,
/// doubling with each wait up to [`UNCOMMITTED_READ_CAP`] (`Sync::read_announced`). Far shorter
/// than [`COMMIT_ALLOWANCE`], since a reader is looking at what the event brought, and only those
/// who are read it.
pub(super) const UNCOMMITTED_READ_BASE: Duration = Duration::from_millis(50);
pub(super) const UNCOMMITTED_READ_CAP: Duration = Duration::from_secs(2);
/// How many times such a read is made before its failure is told, some five seconds in all.
pub(super) const UNCOMMITTED_READ_ATTEMPTS: u32 = 8;

/// The newest message the reader of a channel's window can see, which the view drawing it keeps
/// current; a page read above the window never drops it (`RecordStore::prepend_window`), however
/// the view has moved, or the window grown, since the page was asked for.
pub type Watched = Rc<Cell<Option<MessageId>>>;

/// A message replied to, kept with a draft as the TypeScript client keeps it (`{to, tag}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reply {
    pub to: MessageId,
    /// Whether the reply tags the one replied to.
    pub tag: bool,
}

/// What became of a message sent.
#[derive(Debug, Clone)]
pub enum Sent {
    Posted(Box<Message>),
    /// The deployment holds it until what it waits for (its files, the channel's mana) comes.
    Held(HeldMessage),
}

/// A page of a channel's messages as it was read, with everything shown with them.
pub(super) struct WindowRead {
    channel: ChannelId,
    messages: Vec<Message>,
    included: Included,
    /// When the read was sent, by the device's clock: what the store keeps when an event has
    /// changed a record since. `None` for one installed with a bootstrap, which it stands whole
    /// beside: events wait for both, and what the bootstrap let go is not gone since.
    since: Option<i64>,
    /// Whether the channel holds messages older than the page, and newer, as the deployment
    /// said; `None` from one whose window reads do not say ([`more_beyond`]).
    more_before: Option<bool>,
    more_after: Option<bool>,
}

impl WindowRead {
    /// Puts what came with the messages in the store, and the messages in the channel's window
    /// with `window`.
    fn install(
        self,
        store: &mut RecordStore,
        window: impl FnOnce(&mut RecordStore, ChannelId, Vec<Message>, Option<i64>),
    ) {
        let WindowRead {
            channel,
            messages,
            mut included,
            since,
            more_before: _,
            more_after: _,
        } = self;
        let ids: Vec<MessageId> = messages.iter().map(|message| message.id).collect();
        let reactions = included.reactions.take().unwrap_or_default();
        // What plugins say comes for the messages read and for those the read names (an echo's
        // reply), each of which has exactly what is listed for it.
        let annotated: Vec<MessageId> = ids
            .iter()
            .copied()
            .chain(included.messages.iter().flatten().map(|message| message.id))
            .collect();
        let annotations = included.message_annotations.take().unwrap_or_default();
        store.batch(|store| {
            ingest_message_read(store, included, since);
            store.set_reactions(&ids, reactions, since);
            store.set_annotations(&annotated, annotations);
            window(store, channel, messages, since);
        });
    }
}

/// Which messages of a channel a window is read afresh with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Latest,
    Around(MessageId),
}

impl Place {
    fn query(self) -> ListChannelMessagesQuery {
        match self {
            Place::Latest => ListChannelMessagesQuery {
                limit: Some(MESSAGE_PAGE_SIZE),
                ..Default::default()
            },
            Place::Around(message) => ListChannelMessagesQuery {
                around: Some(message),
                limit: Some(MESSAGE_AROUND_RADIUS),
                ..Default::default()
            },
        }
    }

    /// Where the reader of `window` is, by the newest message they can see: at the latest while
    /// the page read there holds as much above that message as one around it would.
    fn of(window: &MessageWindow, watched: Option<MessageId>) -> Option<Place> {
        let Some(watched) = watched else {
            return window.at_latest.then_some(Place::Latest);
        };
        let newer = window.ids.iter().rev().take_while(|id| **id > watched);
        let near_end = newer.count() < (MESSAGE_PAGE_SIZE - MESSAGE_AROUND_RADIUS) as usize;
        Some(if window.at_latest && near_end {
            Place::Latest
        } else {
            Place::Around(watched)
        })
    }
}

/// A channel's window read afresh at a [`Place`], to be installed in place of the one held.
pub(super) struct PlacedRead {
    place: Place,
    read: WindowRead,
    /// A thread's own record, which a bootstrap lets go of with its messages.
    thread: Option<Channel>,
}

impl PlacedRead {
    pub(super) fn install(self, store: &mut RecordStore) {
        let PlacedRead {
            place,
            read,
            thread,
        } = self;
        let (has_older, at_latest) = match place {
            Place::Latest => (
                more_beyond(read.more_before, read.messages.len(), MESSAGE_PAGE_SIZE),
                true,
            ),
            Place::Around(message) => {
                // How many came back on each side, which only `more_beyond`'s guess goes by.
                let older = read.messages.iter().filter(|m| m.id < message).count();
                let newer = read.messages.iter().filter(|m| m.id > message).count();
                (
                    more_beyond(read.more_before, older, MESSAGE_AROUND_RADIUS),
                    !more_beyond(read.more_after, newer, MESSAGE_AROUND_RADIUS),
                )
            }
        };
        store.batch(|store| {
            if let Some(thread) = thread {
                store.ingest(
                    Included {
                        channels: Some(vec![thread]),
                        ..Default::default()
                    },
                    read.since,
                );
            }
            read.install(store, |store, channel, messages, since| {
                store.replace_window(channel, messages, has_older, at_latest, since);
            });
        });
    }
}

/// Whether a channel holds messages beyond one end of a window read: what the deployment said,
/// or, from one whose window reads do not say, whether that side came back with as many
/// messages as were asked for (`moreBeyond` in the TypeScript client's `sync.ts`). That guess is
/// wrong where the side held exactly as many, which costs one more read, of nothing.
fn more_beyond(said: Option<bool>, read: usize, asked: i32) -> bool {
    said.unwrap_or_else(|| usize::try_from(asked).is_ok_and(|asked| read >= asked))
}

/// What a read of a community sideloads: everything its screens show. Joining or making one
/// asks for the same (`joining::JOIN_SIDELOADS`, `Sync::create_community`).
pub(super) const COMMUNITY_SIDELOADS: [CommunityInclude; 10] = [
    CommunityInclude::Channels,
    CommunityInclude::Categories,
    CommunityInclude::Members,
    CommunityInclude::Voice,
    CommunityInclude::ReadStates,
    CommunityInclude::Mutes,
    CommunityInclude::Collapses,
    CommunityInclude::Roles,
    CommunityInclude::Notifications,
    CommunityInclude::Emoji,
];

impl Sync {
    /// Loads the newest page of a channel, replacing whatever window is loaded. A thread with no
    /// replies and no window is held empty without a read (`RecordStore::hold_unreplied_thread`).
    pub fn load_latest(&self, channel: ChannelId) -> WindowLoad {
        if let Some((_, load)) = self.0.state.borrow().latest_loads.get(&channel) {
            return load.clone();
        }
        if self.write(|store| store.hold_unreplied_thread(channel, WindowRecency::Shown)) {
            return futures::future::ready(Ok(())).boxed_local().shared();
        }
        let sync = self.clone();
        let id = self.next_load_id();
        let load = async move {
            let reading = sync.clone();
            let result = sync
                .load_window_after(
                    channel,
                    Box::new(move || {
                        async move {
                            let read = reading.read_window(channel, Place::Latest).await?;
                            reading.write(|store| read.install(store));
                            Ok(())
                        }
                        .boxed_local()
                    }),
                )
                .await;
            let mut state = sync.0.state.borrow_mut();
            if state
                .latest_loads
                .get(&channel)
                .is_some_and(|(held, _)| *held == id)
            {
                state.latest_loads.remove(&channel);
            }
            result
        }
        .boxed_local()
        .shared();
        self.0
            .state
            .borrow_mut()
            .latest_loads
            .insert(channel, (id, load.clone()));
        load
    }

    /// [`Sync::load_latest`] for a view opening `channel`, unless the window held reaches the
    /// latest and the sync [`shows`](Sync::shows): then the view shows it as held, with no read.
    /// Such a window has taken in every event since it was read, or holds them back to take in
    /// once the replay is in, or, while a resync reads everything again, is shown as the views
    /// open already show theirs until its bootstrap lets it go: every way of missing an event
    /// lets the windows go, as a bootstrap clears them, a connection's gap that its replay cannot
    /// fill is read again by one (`resync`), and a sync that stopped or whose bootstrap failed is
    /// not one that shows.
    pub fn open_latest(&self, channel: ChannelId) -> WindowLoad {
        let loading = self.0.state.borrow().latest_loads.contains_key(&channel);
        if !loading && self.shows() && self.write(|store| store.show_latest_window(channel)) {
            return futures::future::ready(Ok(())).boxed_local().shared();
        }
        self.load_latest(channel)
    }

    /// Extends the loaded window backwards by one page. Nothing without a window or older
    /// messages.
    pub fn load_older(&self, channel: ChannelId, watched: Option<Watched>) -> WindowLoad {
        let reading = self.clone();
        self.load_window(
            channel,
            Box::new(move || {
                async move {
                    let (oldest, bootstraps) = {
                        let store = reading.store();
                        let oldest = match store.messages(channel) {
                            Some(window) if window.has_older => window.ids.first().copied(),
                            _ => None,
                        };
                        (oldest, store.bootstraps())
                    };
                    let Some(oldest) = oldest else {
                        return Ok(());
                    };
                    let read = reading
                        .read_messages(
                            channel,
                            ListChannelMessagesQuery {
                                before: Some(oldest),
                                limit: Some(HISTORY_PAGE_SIZE),
                                ..Default::default()
                            },
                        )
                        .await?;
                    if reading.store().bootstraps() != bootstraps {
                        // The window was read afresh meanwhile, and the page may not meet it.
                        return Ok(());
                    }
                    let has_older =
                        more_beyond(read.more_before, read.messages.len(), HISTORY_PAGE_SIZE);
                    reading.write(|store| {
                        let watched = watched.and_then(|watched| watched.get());
                        read.install(store, |store, channel, messages, since| {
                            store.prepend_window(channel, messages, has_older, since, watched)
                        })
                    });
                    Ok(())
                }
                .boxed_local()
            }),
        )
    }

    /// Extends the loaded window forwards by one page, for a window that is not at the latest.
    pub fn load_newer(&self, channel: ChannelId) -> WindowLoad {
        let reading = self.clone();
        self.load_window(
            channel,
            Box::new(move || {
                async move {
                    let (newest, bootstraps) = {
                        let store = reading.store();
                        let newest = match store.messages(channel) {
                            Some(window) if !window.at_latest => window.ids.last().copied(),
                            _ => None,
                        };
                        (newest, store.bootstraps())
                    };
                    let Some(newest) = newest else {
                        return Ok(());
                    };
                    let read = reading
                        .read_messages(
                            channel,
                            ListChannelMessagesQuery {
                                after: Some(newest),
                                limit: Some(HISTORY_PAGE_SIZE),
                                ..Default::default()
                            },
                        )
                        .await?;
                    if reading.store().bootstraps() != bootstraps {
                        // The window was read afresh meanwhile, and the page may not meet it.
                        return Ok(());
                    }
                    let at_latest =
                        !more_beyond(read.more_after, read.messages.len(), HISTORY_PAGE_SIZE);
                    reading.write(|store| {
                        read.install(store, |store, channel, messages, since| {
                            store.append_window(channel, messages, at_latest, since)
                        })
                    });
                    Ok(())
                }
                .boxed_local()
            }),
        )
    }

    /// Loads the window around one message, for a link to it. It is not at the latest unless
    /// the read shows nothing newer, so new messages are not appended to it; `load_latest`
    /// brings the channel back to the present.
    pub fn load_around(&self, channel: ChannelId, message: MessageId) -> WindowLoad {
        let sync = self.clone();
        async move {
            let reading = sync.clone();
            sync.load_window_after(
                channel,
                Box::new(move || {
                    async move {
                        let read = reading.read_window(channel, Place::Around(message)).await?;
                        reading.write(|store| read.install(store));
                        Ok(())
                    }
                    .boxed_local()
                }),
            )
            .await
        }
        .boxed_local()
        .shared()
    }

    fn next_load_id(&self) -> u64 {
        let mut state = self.0.state.borrow_mut();
        state.load_ids += 1;
        state.load_ids
    }

    /// Waits for every read of the channel's window on its way, then reads with `load`: a link
    /// opened while history was loading would otherwise go nowhere.
    async fn load_window_after(
        &self,
        channel: ChannelId,
        load: Box<dyn FnOnce() -> LocalBoxFuture<'static, Result<(), Error>>>,
    ) -> Result<(), Error> {
        loop {
            let pending = self
                .0
                .state
                .borrow()
                .window_loads
                .get(&channel)
                .map(|(_, load)| load.clone());
            match pending {
                Some(pending) => {
                    let _ = pending.await;
                }
                None => break,
            }
        }
        self.load_window(channel, load).await
    }

    /// Runs `load`, a read of the channel's window, unless one is on its way, which is handed
    /// back in its place: pages asked for twice are read once.
    fn load_window(
        &self,
        channel: ChannelId,
        load: Box<dyn FnOnce() -> LocalBoxFuture<'static, Result<(), Error>>>,
    ) -> WindowLoad {
        if let Some((_, pending)) = self.0.state.borrow().window_loads.get(&channel) {
            return pending.clone();
        }
        let generation = self.0.state.borrow().generation;
        let id = self.next_load_id();
        let sync = self.clone();
        let promise = async move {
            // A read sent while the connection's replay is still arriving would be installed
            // over events that predate it; the replay is applied first.
            sync.when_caught_up().await;
            let result = if sync.current(generation) {
                // A read `stop` left behind fails no one.
                load().await.or_else(|error| {
                    if sync.current(generation) {
                        Err(error)
                    } else {
                        Ok(())
                    }
                })
            } else {
                Ok(())
            };
            let mut state = sync.0.state.borrow_mut();
            if state
                .window_loads
                .get(&channel)
                .is_some_and(|(held, _)| *held == id)
            {
                state.window_loads.remove(&channel);
            }
            result
        }
        .boxed_local()
        .shared();
        self.0
            .state
            .borrow_mut()
            .window_loads
            .insert(channel, (id, promise.clone()));
        promise
    }

    /// Keeps a place for the view of `channel`, which keeps `watched` at the newest message its
    /// reader can see: whenever everything is read again, the window is read again around there
    /// with it, and the view goes on showing messages throughout. Until `watched` is dropped.
    pub fn keep_place(&self, channel: ChannelId, watched: &Watched) {
        let places = &mut self.0.state.borrow_mut().places;
        places.retain(|(_, watched)| watched.strong_count() > 0);
        places.push((channel, Rc::downgrade(watched)));
    }

    /// Has the bootstrap under way read the newest of `channel`'s window with the rest, for a view
    /// that opens it once the store holds it, as a restart's first screen does: its window is
    /// then held at the latest when the view opens ([`Sync::open_latest`]), rather than read
    /// after everything else. Nothing once the bootstrap has begun reading its windows, or while
    /// none is under way, and nothing past `EXPECTED_PLACES_MAX` channels.
    pub fn expect_place(&self, channel: ChannelId) {
        if let Some(expected) = &mut self.0.state.borrow_mut().expected_places
            && expected.len() < EXPECTED_PLACES_MAX
            && !expected.contains(&channel)
        {
            expected.push(channel);
        }
    }

    /// Reads the windows of the views that keep a place ([`Sync::keep_place`]) afresh, for a
    /// bootstrap, which lets go of every window, and the newest of those a view is to open
    /// ([`Sync::expect_place`]). One that cannot be read is left out: its view finds no window
    /// and reads it itself, telling its reader what went wrong.
    pub(super) async fn read_places(&self) -> Vec<PlacedRead> {
        let mut places: Vec<(ChannelId, Place, bool)> = Vec::new();
        {
            let store = self.store();
            let expected = self
                .0
                .state
                .borrow_mut()
                .expected_places
                .take()
                .unwrap_or_default();
            for (channel, watched) in &self.0.state.borrow().places {
                let Some(watched) = watched.upgrade() else {
                    continue;
                };
                let place = store
                    .messages(*channel)
                    .and_then(|window| Place::of(window, watched.get()));
                if let Some(place) = place
                    && places.iter().all(|(read, ..)| read != channel)
                {
                    let thread = store
                        .channel(*channel)
                        .is_some_and(|held| held.ty == ChannelType::Thread);
                    places.push((*channel, place, thread));
                }
            }
            for channel in expected {
                if places.iter().all(|(read, ..)| *read != channel) {
                    places.push((channel, Place::Latest, false));
                }
            }
        }
        let reads = places
            .into_iter()
            .map(|(channel, place, thread)| async move {
                let record = async {
                    if thread {
                        self.0
                            .client
                            .call(ops::get_channel(&channel))
                            .await
                            .map(Some)
                    } else {
                        Ok(None)
                    }
                };
                let (read, thread) = futures::try_join!(self.read_placed(channel, place), record)?;
                let read = WindowRead {
                    since: None,
                    ..read.read
                };
                Ok::<_, Error>(PlacedRead {
                    place,
                    read,
                    thread,
                })
            });
        futures::future::join_all(reads)
            .await
            .into_iter()
            .filter_map(Result::ok)
            .collect()
    }

    /// Makes `read` again while the deployment answers that what it reads is not there though
    /// `announced` still holds of the store: an event named it, and the deployment announces a
    /// change just before committing it, so a read sent as the event arrives may come first.
    /// Each caller says what holding it because of an event means for what it reads. Whatever
    /// takes it away (a deletion, access lost) comes by an event too, which ends `announced`; so
    /// does a sync started over. Every other answer, and the last not found, is the read's.
    pub(super) async fn read_announced<T>(
        &self,
        announced: impl Fn(&RecordStore) -> bool,
        mut read: impl AsyncFnMut() -> Result<T, Error>,
    ) -> Result<T, Error> {
        let generation = self.0.state.borrow().generation;
        let mut wait = UNCOMMITTED_READ_BASE;
        for _ in 1..UNCOMMITTED_READ_ATTEMPTS {
            let error = match read().await {
                Err(error) if not_found(&error) => error,
                answered => return answered,
            };
            if !announced(&self.store()) {
                return Err(error);
            }
            self.0.runtime.sleep(wait).await;
            if !self.current(generation) || !announced(&self.store()) {
                return Err(error);
            }
            wait = (wait * 2).min(UNCOMMITTED_READ_CAP);
        }
        read().await
    }

    /// [`Sync::read_placed`] of a channel the store holds, which an event may have announced
    /// before its commit, as a thread's is when its first reply makes it and a group DM's when
    /// the caller is added to it ([`Sync::read_announced`]).
    async fn read_window(&self, channel: ChannelId, place: Place) -> Result<PlacedRead, Error> {
        self.read_announced(
            |store| store.channel(channel).is_some(),
            async || self.read_placed(channel, place).await,
        )
        .await
    }

    async fn read_placed(&self, channel: ChannelId, place: Place) -> Result<PlacedRead, Error> {
        Ok(PlacedRead {
            place,
            read: self.read_messages(channel, place.query()).await?,
            thread: None,
        })
    }

    /// Reads a page of a channel's messages with everything shown with them.
    async fn read_messages(
        &self,
        channel: ChannelId,
        mut query: ListChannelMessagesQuery,
    ) -> Result<WindowRead, Error> {
        query.include = Some(vec![
            MessageInclude::Authors,
            MessageInclude::Memberships,
            MessageInclude::Attachments,
            MessageInclude::Polls,
            MessageInclude::Threads,
            MessageInclude::Echoes,
            MessageInclude::Reactions,
            MessageInclude::Linked,
            MessageInclude::Warnings,
            MessageInclude::Annotations,
        ]);
        let since = self.0.runtime.now_ms();
        let read = self
            .0
            .client
            .call(ops::list_channel_messages(&channel, &query))
            .await?;
        Ok(WindowRead {
            channel,
            messages: read.data,
            included: read.included,
            since: Some(since),
            more_before: read.more_before,
            more_after: read.more_after,
        })
    }

    /// Fetches a person the store lacks, once. A message that arrives by event may be by someone
    /// no member sample holds. A read that fails is passing: the next view that needs them asks
    /// again.
    pub fn ensure_user(&self, user: UserId) {
        drop(self.user_load(user));
    }

    /// The people of `ids`, in order, each as the store holds them or as read now; `None` for
    /// one the deployment does not have. Reads of several share what is on its way, and fail
    /// when one fails for any other reason.
    pub async fn load_users(&self, ids: &[UserId]) -> Result<Vec<Option<User>>, Error> {
        let loads: Vec<Load> = ids.iter().filter_map(|id| self.user_load(*id)).collect();
        for read in futures::future::join_all(loads).await {
            read?;
        }
        let store = self.store();
        Ok(ids.iter().map(|id| store.user(*id).cloned()).collect())
    }

    /// The read of a person the store lacks, shared with any on its way; `None` when the store
    /// holds them, or knows the deployment does not. Everyone asked for before the read is sent
    /// is read with them (`read_user_batch`).
    fn user_load(&self, user: UserId) -> Option<Load> {
        {
            let store = self.store();
            if store.user(user).is_some() || store.missing(crate::store::Missing::User(user)) {
                return None;
            }
        }
        if let Some(load) = self.0.state.borrow().user_loads.get(&user) {
            return Some(load.clone());
        }
        // Joined now rather than when the load is first polled, which awaiting the first of
        // several would do before the rest were asked for.
        let batch = self.join_user_batch(user);
        Some(self.read_once(
            user,
            |state| &mut state.user_loads,
            move |_, _| batch.boxed_local(),
        ))
    }

    /// The read of the people asked for since the last was sent, `user` among them.
    fn join_user_batch(&self, user: UserId) -> Load {
        let mut state = self.0.state.borrow_mut();
        if let Some((users, load)) = &mut state.user_batch {
            users.push(user);
            return load.clone();
        }
        let generation = state.generation;
        drop(state);
        let sync = self.clone();
        let load = self.driven(async move {
            // Begun once the code that asked has returned to the executor, so everyone it asked
            // for in the same turn is in this read.
            let users = match sync.0.state.borrow_mut().user_batch.take() {
                Some((users, _)) => users,
                None => Vec::new(),
            };
            sync.read_user_batch(generation, &users).await
        });
        self.0.state.borrow_mut().user_batch = Some((vec![user], load.clone()));
        load
    }

    /// Reads `users`, `Limits::users_per_read` at a time, the reads at once, into the store, and
    /// marks those the deployment does not have.
    async fn read_user_batch(&self, generation: u64, users: &[UserId]) -> Result<(), Error> {
        let per_read = self.limits().await?.users_per_read.max(1) as usize;
        let reads = users.chunks(per_read).map(|chunk| async move {
            let since = self.0.runtime.now_ms();
            let read = self
                .0
                .client
                .call(ops::read_users(&ReadUsersQuery {
                    filter_id: Some(chunk.to_vec()),
                }))
                .await?;
            if self.current(generation) {
                self.write(|store| {
                    // A person asked for and not answered is one the deployment does not have.
                    let found: std::collections::HashSet<UserId> =
                        read.data.iter().map(|user| user.id).collect();
                    for user in chunk.iter().filter(|user| !found.contains(user)) {
                        store.mark_missing(crate::store::Missing::User(*user));
                    }
                    store.ingest(
                        Included {
                            users: Some(read.data),
                            ..Default::default()
                        },
                        Some(since),
                    );
                });
            }
            Ok::<(), Error>(())
        });
        for read in futures::future::join_all(reads).await {
            read?;
        }
        Ok(())
    }

    /// Reads a community again, with everything its bootstrap reads.
    pub async fn load_community(&self, community: CommunityId) -> Result<(), Error> {
        let since = self.0.runtime.now_ms();
        self.note_community_read(community);
        let read = self
            .0
            .client
            .call(ops::get_community(
                &community,
                &GetCommunityQuery {
                    include: Some(COMMUNITY_SIDELOADS.to_vec()),
                },
            ))
            .await?;
        let mut included = read.included;
        included
            .communities
            .get_or_insert_with(Vec::new)
            .push(read.data);
        self.write(|store| store.ingest(included, Some(since)));
        Ok(())
    }

    /// Notes a read of `community` with everything it shows as sent, which a reload of its
    /// access scheduled before it need not repeat.
    pub(super) fn note_community_read(&self, community: CommunityId) {
        let mut state = self.0.state.borrow_mut();
        state.community_reads_sent += 1;
        let sent = state.community_reads_sent;
        state.community_reads.insert(community, sent);
    }

    /// Ends once the change an event just told of has had time to be committed
    /// ([`COMMIT_ALLOWANCE`]). A read made because of an event waits for this first.
    pub fn committed(&self) -> LocalBoxFuture<'static, ()> {
        self.0.runtime.sleep(COMMIT_ALLOWANCE)
    }

    /// Reads a community's access again, a little later and at a random point, unless it is
    /// read meanwhile for another reason. A read that fails in a way that passes, or that finds
    /// no community though the caller is a member of it, is made again.
    pub(super) fn schedule_access_reload(&self, community: CommunityId) {
        let (generation, heard) = {
            let mut state = self.0.state.borrow_mut();
            if state.access_reloads.contains_key(&community) {
                return;
            }
            let heard = state.community_reads_sent;
            state.access_reloads.insert(community, heard);
            (state.generation, heard)
        };
        let sync = self.clone();
        let wait = COMMIT_ALLOWANCE + ACCESS_RELOAD_SPREAD.mul_f64(self.0.runtime.random());
        let sleep = self.0.runtime.sleep(wait);
        self.spawn(async move {
            sleep.await;
            // The event that widened the access may be one of a replay's, held until its end.
            sync.when_caught_up().await;
            sync.0.state.borrow_mut().access_reloads.remove(&community);
            if !sync.current(generation) {
                return;
            }
            sync.write(|store| store.forget_refusals());
            let read_since = sync
                .0
                .state
                .borrow()
                .community_reads
                .get(&community)
                .is_some_and(|sent| *sent > heard);
            if !read_since {
                sync.read_access(community, generation).await;
            }
        });
    }

    /// Reads a community, again while the answer shows it came too early or failed in a way that
    /// passes: one just joined has no name, roles, or place in the rail until a read succeeds.
    async fn read_access(&self, community: CommunityId, generation: u64) {
        for attempt in 0..ANNOUNCED_READ_ATTEMPTS {
            // Taken away meanwhile, by an event later in the same replay or since: there is
            // nothing left to read.
            if self.store().community_taken_away(community) {
                return;
            }
            let Err(error) = self.load_community(community).await else {
                return;
            };
            log::warn!("reading community {} again failed: {error}", community.0);
            let uncommitted = not_found(&error) && self.store().is_member(community);
            let last = attempt + 1 == ANNOUNCED_READ_ATTEMPTS;
            if last || !uncommitted && !error.passes() {
                return;
            }
            let random = self.0.runtime.random();
            let mut wait = COMMIT_ALLOWANCE + reconnect_delay(attempt, random);
            if let Some(asked) = error.retry_after() {
                wait = wait.max(server_delay(asked, random));
            }
            let sent = self.community_read(community);
            self.0.runtime.sleep(wait).await;
            // A read sent meanwhile, or a bootstrap, answers for this one.
            if !self.current(generation) || self.community_read(community) != sent {
                return;
            }
        }
    }

    /// Which read of `community` was the last sent, by the count of all such reads.
    fn community_read(&self, community: CommunityId) -> Option<u64> {
        self.0
            .state
            .borrow()
            .community_reads
            .get(&community)
            .copied()
    }

    /// Reads a channel's read state again, which only the deployment can work out.
    pub(super) fn reload_read_state(&self, channel: ChannelId) {
        self.reload_read_state_after(channel, futures::future::ready(()));
    }

    /// [`Sync::reload_read_state`], because of an event.
    pub(super) fn reload_announced_read_state(&self, channel: ChannelId) {
        self.reload_read_state_after(channel, self.committed());
    }

    fn reload_read_state_after(
        &self,
        channel: ChannelId,
        ready: impl Future<Output = ()> + 'static,
    ) {
        let sync = self.clone();
        let generation = self.0.state.borrow().generation;
        self.spawn(async move {
            ready.await;
            if !sync.current(generation) {
                return;
            }
            let read = sync.0.client.call(ops::get_read_state(&channel)).await;
            if let Ok(state) = read
                && sync.current(generation)
            {
                sync.write(|store| store.put_read_state(state));
            }
        });
    }

    /// Records that the caller has seen `channel` up to `message`: in the store at once, and to
    /// the deployment after `READ_REPORT`, together with the others read meanwhile.
    pub fn mark_read(&self, channel: ChannelId, message: MessageId) {
        let moved = self.write(|store| {
            store.release_unread_hold(channel);
            read_in_store(store, channel, message)
        });
        if !moved {
            return;
        }
        let start_timer = {
            let mut state = self.0.state.borrow_mut();
            state.unreported.insert(channel, message);
            state.read_report.is_none()
        };
        if start_timer {
            let timer = self.after(READ_REPORT, |sync| sync.flush_reads());
            self.0.state.borrow_mut().read_report = Some(timer);
        }
    }

    /// Adds the caller's reaction. The store takes it at once, so the chip answers without
    /// waiting for the event, which then changes nothing.
    pub async fn add_reaction(&self, message: MessageId, emoji: String) -> Result<(), Error> {
        let react = self
            .0
            .client
            .call(ops::add_reaction(&message, &emoji))
            .await?;
        self.write(|store| store.apply_event(ServerEvent::React(ReactEvent::Create(react))));
        Ok(())
    }

    /// Takes the caller's reaction off, dropping it from the store at once.
    pub async fn remove_reaction(&self, message: MessageId, emoji: String) -> Result<(), Error> {
        let me = self.store().my_user_id();
        self.0
            .client
            .call(ops::remove_reaction(&message, &emoji))
            .await?;
        if let Some(user_id) = me {
            self.write(|store| {
                store.apply_event(ServerEvent::React(ReactEvent::Delete {
                    message_id: message,
                    emoji,
                    user_id,
                }))
            });
        }
        Ok(())
    }

    /// Lets `channel` be read again though it was marked unread: a view showing it calls this
    /// on opening it and on leaving it (`RecordStore::release_unread_hold`).
    pub fn release_unread_hold(&self, channel: ChannelId) {
        self.write(|store| store.release_unread_hold(channel));
    }

    /// Reports the read positions gathered, now.
    pub fn flush_reads(&self) {
        let reports = {
            let mut state = self.0.state.borrow_mut();
            state.read_report = None;
            std::mem::take(&mut state.unreported)
        };
        for (channel, message) in reports {
            let sync = self.clone();
            self.spawn(async move {
                // A failed report is not tried again: the next message read reports a later
                // position. The tags left past it come in its `channelRead`, which reaches this
                // device as it does the user's others.
                let reported = sync
                    .0
                    .client
                    .call(ops::put_read_state(
                        &channel,
                        &ReadStateUpdate {
                            last_read: Some(message),
                            ..Default::default()
                        },
                    ))
                    .await;
                if let Err(error) = reported {
                    log::warn!("reporting channel {} read failed: {error}", channel.0);
                }
            });
        }
    }

    /// Posts a message with the files `attachments` names, which may still be uploading. The
    /// deployment may hold it rather than post it (`Sent::Held`).
    pub async fn send_message(
        &self,
        channel: ChannelId,
        content: String,
        attachments: Vec<AttachmentId>,
        reply: Option<Reply>,
    ) -> Result<Sent, Error> {
        let request = self.message_request(content, attachments, reply, false);
        self.post_message(channel, &request).await
    }

    /// The request that posts `content` with the files `attachments` names, replying as `reply`
    /// says, and shown in a thread's parent channel too when `echo`; every way a message is
    /// posted (`send_message`, `send_in_thread`, `reply_in_thread`) asks with one.
    pub(super) fn message_request(
        &self,
        content: String,
        attachments: Vec<AttachmentId>,
        reply: Option<Reply>,
        echo: bool,
    ) -> MessageCreateRequest {
        MessageCreateRequest {
            await_uploads: self.awaits_uploads(&attachments),
            content,
            attachments,
            reply_to: reply.map(|reply| reply.to),
            tag_replied: reply.map(|reply| reply.tag),
            echo_to_parent: echo.then_some(true),
            may_hold: Some(true),
        }
    }

    /// `awaitUploads` for a message naming `attachments`, posted now or scheduled. Files still
    /// on their way (`uploads`) are waited for: the deployment holds the message until each has
    /// arrived. Only a message that names one says so, which a deployment that predates waiting
    /// does not know.
    pub(super) fn awaits_uploads(&self, attachments: &[AttachmentId]) -> Option<bool> {
        attachments
            .iter()
            .any(|attachment| self.upload_of(*attachment).is_some())
            .then_some(true)
    }

    /// Whether the sync may be read from: what it holds is current, or being caught up.
    pub fn shows(&self) -> bool {
        matches!(
            self.status(),
            Status::Connecting | Status::Live | Status::Reconnecting | Status::Resyncing
        )
    }
}

/// Takes in what a message read sideloaded. Its memberships say which roles the authors hold and
/// what they are called there, for drawing their names; they are not the community's member
/// sample, which they leave alone.
pub(super) fn ingest_message_read(
    store: &mut crate::store::RecordStore,
    mut included: Included,
    since: Option<i64>,
) {
    let memberships = included.user_communities.take().unwrap_or_default();
    store.ingest(included, since);
    store.note_memberships(memberships, since);
}

/// Moves the caller's position in `channel` up to `message` in the store, a thread's apart from
/// a channel's, answering whether it moved: a position only moves forward, and a channel whose
/// read state is not held has none to move.
pub(super) fn read_in_store(
    store: &mut RecordStore,
    channel: ChannelId,
    message: MessageId,
) -> bool {
    let thread = store
        .channel(channel)
        .is_some_and(|channel| channel.ty == ChannelType::Thread);
    if thread {
        if store
            .thread_read(channel)
            .is_some_and(|read| message <= read)
        {
            return false;
        }
        store.set_thread_read(channel, message);
        return true;
    }
    match store.read_state(channel) {
        Some(state) if message > state.last_read => {
            store.set_last_read(channel, message);
            true
        }
        _ => false,
    }
}
