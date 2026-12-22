//! What only a live connection tells, and what this client tells it back: who is typing,
//! people's presence and whose to follow, channels' mana and online counts, the channels shown,
//! and the ends of what ends by the server's clock (timed mutes, a timed chosen presence).
//! `client/docs/architecture/presence.md` describes the presence half.

use super::{Status, Sync};
use crate::mana::ChannelMana;
use crate::net::{Error, limits_of};
use crate::preferences::TYPING_NOTICES;
use crate::store::ChosenPresence;
use aspen_client_api::PresenceOverrideRequest;
use aspen_client_api::operations::{self as ops, GetStatusesQuery};
use aspen_wire::ephemeral::{EphemeralEvent, TYPING_EXPIRY_SECONDS, TYPING_REFRESH_SECONDS};
use aspen_wire::limits::Limits;
use aspen_wire::user::PresenceOverride;
use aspen_wire::{ChannelId, CommunityId, UserId};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How often, at most, the caller says they are typing in a channel while they go on: the
/// server's `TYPING_REFRESH_SECONDS`.
pub const TYPING_REFRESH_MS: i64 = TYPING_REFRESH_SECONDS as i64 * 1000;
/// How long someone is shown typing after they last said so: the server's
/// `TYPING_EXPIRY_SECONDS`.
pub const TYPING_EXPIRY_MS: i64 = TYPING_EXPIRY_SECONDS as i64 * 1000;
/// How often the online counts of the channels shown are read while the sync is live.
pub const PRESENCE_POLL: Duration = Duration::from_secs(30);
/// How often, at most, the presence of everyone shown is read whole. The stream tells of
/// changes to those watched as they happen (`watchPresence`); this read catches what it could
/// not: a change lost on the way, and those beyond what one connection may watch.
pub const PRESENCE_READ_MS: i64 = 120_000;
/// How long changes to whom to watch settle before the server is told.
pub(super) const WATCH_SETTLE: Duration = Duration::from_millis(250);
/// How long a connection's first whole read of presence waits for the server to say it took up
/// the connection's first `watchPresence` (`presenceWatching`). Past it the list is taken to be
/// lost to a busy server: it is sent again, and everyone shown is read anyway.
pub const WATCH_ACK_TIMEOUT_MS: i64 = 10_000;
/// The longest one wait for a time on the server's clock lasts; a later time is waited for in
/// steps, so a device that slept past it ends what was due within this of waking.
pub(super) const LONGEST_CLOCK_WAIT: Duration = Duration::from_secs(60);

/// Keeps the server sending what it tells only of the channels shown (who is typing, mana,
/// online counts) for one channel, until dropped; see [`Sync::watch_typing`].
#[must_use = "the channel stops being shown when this is dropped"]
pub struct Viewing {
    sync: Weak<super::Inner>,
    channel: ChannelId,
}

impl Drop for Viewing {
    fn drop(&mut self) {
        if let Some(inner) = self.sync.upgrade() {
            Sync(inner).unview(self.channel);
        }
    }
}

/// Keeps a channel's online count current until dropped; see [`Sync::watch_channel_presence`].
#[must_use = "the count stops being kept when this is dropped"]
pub struct PresenceWatch {
    _viewing: Viewing,
    sync: Weak<super::Inner>,
    channel: ChannelId,
}

impl Drop for PresenceWatch {
    fn drop(&mut self) {
        if let Some(inner) = self.sync.upgrade() {
            let mut state = inner.state.borrow_mut();
            let left = state
                .presence_channels
                .get(&self.channel)
                .map_or(0, |watchers| watchers.saturating_sub(1));
            if left > 0 {
                state.presence_channels.insert(self.channel, left);
            } else {
                state.presence_channels.shift_remove(&self.channel);
            }
        }
    }
}

impl Sync {
    /// Takes what only a live connection tells. Every kind is decided here by name; one a newer
    /// deployment sends that this build lacks never reaches this, since the stream cannot read
    /// it.
    pub(super) fn on_ephemeral(&self, event: EphemeralEvent) {
        let now = self.0.runtime.now_ms();
        match event {
            EphemeralEvent::Typing {
                channel_id,
                user_id,
                typing,
            } => {
                let until = typing.then_some(now + TYPING_EXPIRY_MS);
                self.write(|store| store.note_typing(channel_id, user_id, until));
                self.expire_typing();
            }
            EphemeralEvent::Presence { statuses } => {
                self.write(|store| store.note_statuses(&statuses));
            }
            EphemeralEvent::PresenceWatching => self.on_watching(),
            EphemeralEvent::Mana {
                channel_id,
                level,
                max,
                recharge,
                at,
                queued,
            } => self.write(|store| {
                store.note_mana(
                    channel_id,
                    ChannelMana {
                        level,
                        max,
                        recharge,
                        at: now,
                        server_at: at.timestamp_millis(),
                        queued,
                    },
                )
            }),
            EphemeralEvent::ChannelOnline { channel_id, online } => {
                self.write(|store| store.note_channel_online(channel_id, online, now));
            }
            // What the deployment runs changed: installed, removed, turned on or off, or
            // upgraded.
            EphemeralEvent::PluginCatalogueChanged => drop(self.reload_plugins()),
        }
    }

    /// Lets go of those whose typing ran out, and waits for the next to.
    fn expire_typing(&self) {
        let now = self.0.runtime.now_ms();
        let next = self.write(|store| store.expire_typing(now));
        let timer = next.map(|next| self.after(millis(next - now), |sync| sync.expire_typing()));
        self.0.state.borrow_mut().typing_timer = timer;
    }

    /// Forgets who is typing, here and as told to the server, once the connection that carried
    /// it is gone: nobody will say when those shown stop, and the server let go of what it said.
    pub(super) fn forget_typing(&self) {
        {
            let mut state = self.0.state.borrow_mut();
            state.typing_timer = None;
            state.typing_sent.clear();
        }
        self.write(|store| store.forget_typing());
    }

    /// Shows who is typing in a channel, its mana while it is busy, and changes to how many are
    /// online in it, while the [`Viewing`] answered is held: the server sends them only for
    /// channels the app says it shows (`viewing`), at most the deployment's
    /// `Limits::viewing_channels`, the latest shown first. A channel shown in several places
    /// is shown until the last lets go.
    pub fn watch_typing(&self, channel: ChannelId) -> Viewing {
        *self
            .0
            .state
            .borrow_mut()
            .viewing
            .entry(channel)
            .or_insert(0) += 1;
        self.tell_viewing();
        Viewing {
            sync: Rc::downgrade(&self.0),
            channel,
        }
    }

    fn unview(&self, channel: ChannelId) {
        {
            let mut state = self.0.state.borrow_mut();
            let left = state
                .viewing
                .get(&channel)
                .map_or(0, |viewers| viewers.saturating_sub(1));
            if left > 0 {
                state.viewing.insert(channel, left);
            } else {
                state.viewing.shift_remove(&channel);
            }
        }
        self.tell_viewing();
    }

    /// Tells the server which channels are shown, the latest first when there are too many. The
    /// stream opens only after a bootstrap, which reads the limits; before then this says
    /// nothing, and the connection's `ready` says it.
    fn tell_viewing(&self) {
        let Some(limits) = self.0.client.known_limits() else {
            return;
        };
        let channels: Vec<ChannelId> = self
            .0
            .state
            .borrow()
            .viewing
            .keys()
            .rev()
            .take(limits.viewing_channels as usize)
            .copied()
            .collect();
        self.0.stream.send_viewing(channels);
    }

    /// Says the caller stopped wherever they were typing, as their typing notices preference
    /// (`TYPING_NOTICES`) is turned off.
    pub(super) fn stop_all_typing(&self) {
        let typing: Vec<ChannelId> = self.0.state.borrow().typing_sent.keys().copied().collect();
        for channel in typing {
            self.stop_typing(channel);
        }
    }

    /// The caller wrote in a channel's message box. The server hears that they are typing
    /// there at most every `TYPING_REFRESH_MS`, and not at all while the caller's typing notices
    /// preference (`TYPING_NOTICES`, the home's on a sync of another deployment) is off.
    pub fn note_typing(&self, channel: ChannelId) {
        let now = self.0.runtime.now_ms();
        if !self.preferences().account(&TYPING_NOTICES) {
            return;
        }
        {
            let state = self.0.state.borrow();
            if state
                .typing_sent
                .get(&channel)
                .is_some_and(|sent| now - sent < TYPING_REFRESH_MS)
            {
                return;
            }
        }
        if self.0.stream.send_typing(channel, true) {
            self.0.state.borrow_mut().typing_sent.insert(channel, now);
        }
    }

    /// The caller stopped typing in a channel: they sent the message, emptied the box, or left
    /// it. Said only where the server was told they were typing.
    pub fn stop_typing(&self, channel: ChannelId) {
        let was = self
            .0
            .state
            .borrow_mut()
            .typing_sent
            .remove(&channel)
            .is_some();
        if was {
            self.0.stream.send_typing(channel, false);
        }
    }

    /// Keeps a channel's online count current while the [`PresenceWatch`] answered is held:
    /// read at once when the sync is live, told by the stream as it changes while the channel
    /// is shown (it holds a [`Viewing`]), and read again with every presence poll for what the
    /// stream does not tell. Its community's members come first among those whose presence is
    /// followed.
    pub fn watch_channel_presence(&self, channel: ChannelId) -> PresenceWatch {
        let viewing = self.watch_typing(channel);
        let first = {
            let mut state = self.0.state.borrow_mut();
            let watchers = state.presence_channels.entry(channel).or_insert(0);
            *watchers += 1;
            *watchers == 1
        };
        self.schedule_watching();
        if first && self.status() == Status::Live {
            let sync = self.clone();
            self.spawn(async move { sync.load_channel_presence(channel).await });
        }
        PresenceWatch {
            _viewing: viewing,
            sync: Rc::downgrade(&self.0),
            channel,
        }
    }

    /// Tells the stream whom to watch once changes to it settle (`tell_watching`).
    pub(super) fn schedule_watching(&self) {
        if self.0.state.borrow().watch_timer.is_some() {
            return;
        }
        let timer = self.after(WATCH_SETTLE, |sync| {
            sync.0.state.borrow_mut().watch_timer = None;
            sync.tell_watching();
        });
        self.0.state.borrow_mut().watch_timer = Some(timer);
    }

    /// Tells the stream whose presence to watch, those of the communities with a channel shown
    /// first (`RecordStore::presence_watch_list`), when that differs from what it was last told.
    fn tell_watching(&self) {
        // Every bootstrap reads the limits before the stream opens, which watching waits for.
        let Some(limits) = self.0.client.known_limits() else {
            return;
        };
        let watched = {
            let state = self.0.state.borrow();
            let store = self.0.store.borrow();
            let mut focus: Vec<CommunityId> = Vec::new();
            for channel in state.presence_channels.keys() {
                if let Some(community) = store.channel(*channel).and_then(|held| held.community)
                    && !focus.contains(&community)
                {
                    focus.push(community);
                }
            }
            store.presence_watch_list(&focus, limits.watched_presence as usize)
        };
        if watched == self.0.state.borrow().watch_sent {
            return;
        }
        if self.0.stream.send_watch_presence(watched.clone()) {
            self.0.state.borrow_mut().watch_sent = watched;
        }
    }

    /// A connection opened: it shows nothing and watches nobody until told, and what it missed
    /// meanwhile is read whole once the server says it took up whom it watches (`on_watching`).
    pub(super) fn on_connected(&self) {
        self.tell_viewing();
        self.0.state.borrow_mut().watch_sent.clear();
        self.tell_watching();
        let now = self.0.runtime.now_ms();
        let mut state = self.0.state.borrow_mut();
        state.first_watch_at = (!state.watch_sent.is_empty()).then_some(now);
        state.presence_read_at = None;
    }

    /// The server took up a watch list of this connection's: the first whole read, waiting for
    /// it, can be made now, since every change from here on is told.
    fn on_watching(&self) {
        if self.0.state.borrow_mut().first_watch_at.take().is_none() {
            return;
        }
        if self.status() == Status::Live {
            self.poll_presence_soon();
        }
    }

    /// Whether the app is in the reader's sight: a page's `visibilityState`, a window's
    /// visibility. Out of it, presence polls keep their time but read nothing, since nobody would
    /// see what they read; back in it, a live sync reads at once rather than at the next poll. A
    /// sync starts in sight, and one made abroad as its home stands.
    pub fn set_shown(&self, shown: bool) {
        let was_hidden = std::mem::replace(&mut self.0.state.borrow_mut().hidden, !shown);
        if shown && was_hidden && self.status() == Status::Live {
            self.poll_presence_soon();
        }
    }

    fn poll_presence_soon(&self) {
        let sync = self.clone();
        self.spawn(async move { sync.poll_presence().await });
    }

    /// Reads the online count of each channel shown and, at most every `PRESENCE_READ_MS`, the
    /// presence of everyone shown, then again after `PRESENCE_POLL` for as long as the sync
    /// stays live. A round while the app is hidden (`set_shown`), or whose limits cannot be read,
    /// reads nothing and is tried again at the next.
    pub(super) async fn poll_presence(&self) {
        self.0.state.borrow_mut().presence_timer = None;
        if self.status() != Status::Live {
            return;
        }
        let now = self.0.runtime.now_ms();
        let (read_due, first_watch_at, generation) = {
            let state = self.0.state.borrow();
            let due = state
                .presence_read_at
                .is_none_or(|at| now - at >= PRESENCE_READ_MS);
            (due, state.first_watch_at, state.generation)
        };
        if read_due && let Some(first) = first_watch_at {
            let waited = now - first;
            if waited < WATCH_ACK_TIMEOUT_MS {
                // Before the server takes up the watch, a change would be in neither the read nor
                // a frame; `presenceWatching` polls again at once.
                let timer = self.after(millis(WATCH_ACK_TIMEOUT_MS - waited), |sync| {
                    sync.poll_presence_soon()
                });
                self.0.state.borrow_mut().presence_timer = Some(timer);
                return;
            }
            {
                let mut state = self.0.state.borrow_mut();
                state.first_watch_at = None;
                state.watch_sent.clear();
            }
            self.tell_watching();
        }
        if self.0.state.borrow().hidden {
            self.poll_presence_later();
            return;
        }
        let ids = if read_due {
            self.0.state.borrow_mut().presence_read_at = Some(now);
            self.store().presence_candidates()
        } else {
            Vec::new()
        };
        match self.limits().await {
            Ok(limits) => {
                let batch = limits.statuses_per_read.max(1) as usize;
                let channels: Vec<ChannelId> = self
                    .0
                    .state
                    .borrow()
                    .presence_channels
                    .keys()
                    .copied()
                    .collect();
                let statuses = ids.chunks(batch).map(|batch| self.read_statuses(batch));
                let counts = channels
                    .into_iter()
                    .map(|channel| self.load_channel_presence(channel));
                futures::join!(
                    futures::future::join_all(statuses),
                    futures::future::join_all(counts),
                );
            }
            Err(error) => log::info!("presence poll skipped, its limits unread: {error}"),
        }
        if self.current(generation) && self.status() == Status::Live {
            self.poll_presence_later();
        }
    }

    /// Polls again after `PRESENCE_POLL`, unless a poll is already due.
    fn poll_presence_later(&self) {
        if self.0.state.borrow().presence_timer.is_none() {
            let timer = self.after(PRESENCE_POLL, |sync| sync.poll_presence_soon());
            self.0.state.borrow_mut().presence_timer = Some(timer);
        }
    }

    /// The deployment's limits: as last read, or read now.
    pub(super) async fn limits(&self) -> Result<Limits, Error> {
        match self.0.client.known_limits() {
            Some(limits) => Ok(limits),
            None => Ok(limits_of(&self.0.client.deployment_profile().await?)),
        }
    }

    /// Reads the presence of `user` for a view about to show it, when the reads of everyone shown
    /// (`presence_candidates`) leave them out: someone held from a message's `create`, which
    /// carries no presence, or from a read long ago.
    pub fn read_presence(&self, user: UserId) {
        if self.store().presence_candidates().contains(&user) {
            return;
        }
        let sync = self.clone();
        self.spawn(async move { sync.read_statuses(&[user]).await });
    }

    /// Reads the presence of `ids`, at most `Limits::statuses_per_read`, into the store. A
    /// failed read leaves what is shown for the next round to correct.
    async fn read_statuses(&self, ids: &[UserId]) {
        let generation = self.0.state.borrow().generation;
        let since = self.0.runtime.now_ms();
        let query = GetStatusesQuery {
            ids: ids
                .iter()
                .map(|id| id.0.to_string())
                .collect::<Vec<_>>()
                .join(","),
        };
        match self.0.client.call(ops::get_statuses(&query)).await {
            Ok(read) if self.current(generation) => {
                self.write(|store| store.apply_statuses(&read.data, Some(since)));
            }
            Ok(_) => {}
            Err(error) => log::info!("reading presence failed: {error}"),
        }
    }

    async fn load_channel_presence(&self, channel: ChannelId) {
        let generation = self.0.state.borrow().generation;
        let since = self.0.runtime.now_ms();
        match self
            .0
            .client
            .call(ops::get_channel_presence(&channel))
            .await
        {
            Ok(read) if self.current(generation) => {
                let online = read.online.max(0).unsigned_abs();
                self.write(|store| store.set_channel_online(channel, online, since));
            }
            Ok(_) => {}
            Err(error) => log::info!("reading a channel's online count failed: {error}"),
        }
    }

    /// Shows the caller as invisible, away, or in do not disturb for `duration` (in whole
    /// seconds, from one to thirty days' worth) or, with `None`, until they change it; with
    /// `chosen` `None`, ends the override instead. The store follows at once; the
    /// `presenceOverrideChanged` event that follows changes nothing more.
    pub async fn set_chosen_presence(
        &self,
        chosen: Option<PresenceOverride>,
        duration: Option<Duration>,
    ) -> Result<(), Error> {
        match chosen {
            None => {
                self.0.client.call(ops::delete_presence_override()).await?;
                self.write(|store| store.set_chosen_presence(None));
            }
            Some(presence_override) => {
                let request = PresenceOverrideRequest {
                    // A length past what the deployment takes is refused by it, as too long.
                    duration_seconds: duration
                        .map(|duration| i32::try_from(duration.as_secs()).unwrap_or(i32::MAX)),
                    presence_override,
                };
                let answer = self
                    .0
                    .client
                    .call(ops::put_presence_override(&request))
                    .await?;
                self.write(|store| {
                    store.set_chosen_presence(Some(ChosenPresence {
                        presence_override,
                        until: answer.until,
                    }))
                });
            }
        }
        self.schedule_chosen_presence_end();
        Ok(())
    }

    /// Ends the caller's timed presence override when its time comes, by the server's clock and
    /// not before a `ready` has said what that is, then reads what their own status is without
    /// it: whether they are online or away is their connections' to say, not this device's.
    pub(super) fn schedule_chosen_presence_end(&self) {
        let end = self.store().chosen_presence_end();
        let timer = end.filter(|_| self.0.client.clock().heard()).map(|end| {
            self.after(self.until_server_time(end), |sync| {
                sync.end_chosen_presence()
            })
        });
        self.0.state.borrow_mut().chosen_presence_timer = timer;
    }

    fn end_chosen_presence(&self) {
        let now = self.0.client.server_now_ms();
        if self.write(|store| store.expire_chosen_presence(now))
            && let Some(me) = self.store().my_user_id()
        {
            let sync = self.clone();
            self.spawn(async move { sync.read_statuses(&[me]).await });
        }
        self.schedule_chosen_presence_end();
    }

    /// Ends each timed mute when its time comes, by the server's clock as this device reckons
    /// it (`ServerClock`), since the server announces no end it did not make. None ends before a
    /// `ready` has said what that clock is: a mute dropped by a wrong clock stays dropped until
    /// the next read.
    pub(super) fn schedule_mute_end(&self) {
        let next = self.store().next_mute_end();
        let timer = next
            .filter(|_| self.0.client.clock().heard())
            .map(|next| self.after(self.until_server_time(next), |sync| sync.end_mutes()));
        self.0.state.borrow_mut().mute_timer = timer;
    }

    fn end_mutes(&self) {
        let now = self.0.client.server_now_ms();
        self.write(|store| store.expire_mutes(now));
        self.schedule_mute_end();
    }

    /// How long until `at` on the server's clock, at most `LONGEST_CLOCK_WAIT`.
    fn until_server_time(&self, at: i64) -> Duration {
        millis(at - self.0.client.server_now_ms()).min(LONGEST_CLOCK_WAIT)
    }
}

/// A wait of `ms` milliseconds, none for a time already past.
fn millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}
