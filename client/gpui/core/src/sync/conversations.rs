//! The conversations beside a community's channels: DMs and group DMs (opening one, its people,
//! leaving it, the list's later pages), threads (starting one with its first reply, opening one,
//! following it, echoing a reply into its parent), who reacted to a message, and blocking.

use super::{Abort, DM_PAGE, Sent, Sync};
use crate::net::Error;
use crate::net::server_delay;
use crate::net::stream::reconnect_delay;
use crate::store::{Missing, Topic};
use aspen_client_api::operations::{
    self as ops, EchoReplyAnswer, ListDmsQuery, ListReactorsQuery, ReplyInThreadAnswer,
};
use aspen_client_api::{DmCreateRequest, DmInclude, Included, PageUser, ProblemCode};
use aspen_wire::message_enum::server_event::{ReactEvent, ServerEvent};
use aspen_wire::message_enum::{Channel, Message};
use aspen_wire::{AttachmentId, ChannelId, MessageId, UserId};
use futures::future::{AbortHandle, Abortable};
use std::rc::Rc;

/// How many people one read of those who reacted with an emoji asks for.
pub const REACTORS_PAGE: i32 = 50;

/// What became of a reply echoed into its thread's parent channel.
#[derive(Debug, Clone)]
pub enum Echoed {
    Echoed(Box<Message>),
    /// The deployment holds the echo until the parent channel's mana allows it.
    Held(aspen_client_api::HeldMessage),
}

impl Sync {
    /// Opens a DM with `recipients`: with one person their one-to-one DM, which the deployment
    /// answers as it stands when it exists; with more, a new group DM. It is held at once, at
    /// the top of the DM list, as a DM the listing lacked is.
    pub async fn open_dm(&self, recipients: Vec<UserId>) -> Result<Channel, Error> {
        let since = self.0.runtime.now_ms();
        let dm = self
            .0
            .client
            .call(ops::open_dm(&DmCreateRequest { recipients }))
            .await?;
        self.write(|store| {
            store.ingest(
                Included {
                    channels: Some(vec![dm.clone()]),
                    ..Default::default()
                },
                Some(since),
            )
        });
        Ok(dm)
    }

    /// Adds someone to a group DM; the DM's event says so to everyone in it, this device too.
    pub async fn add_dm_recipient(&self, channel: ChannelId, user: UserId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::add_recipient(&channel, &user))
            .await?;
        Ok(())
    }

    /// Leaves a group DM. Its event, naming its people without the caller, is what takes it out
    /// of the store.
    pub async fn leave_dm(&self, channel: ChannelId) -> Result<(), Error> {
        self.0.client.call(ops::leave_dm(&channel)).await?;
        Ok(())
    }

    /// Reads the page of DMs after those listed, by the cursor the page before gave, when the
    /// deployment has more; their mutes and notification settings came whole with the first.
    pub async fn load_more_dms(&self) -> Result<(), Error> {
        let Some(cursor) = self.store().dms_cursor().map(str::to_owned) else {
            return Ok(());
        };
        if !self
            .0
            .state
            .borrow_mut()
            .dm_page_loading
            .insert(cursor.clone())
        {
            return Ok(());
        }
        let generation = self.0.state.borrow().generation;
        let since = self.0.runtime.now_ms();
        let page = self
            .0
            .client
            .call(ops::list_dms(&ListDmsQuery {
                include: Some(vec![
                    DmInclude::Users,
                    DmInclude::ReadStates,
                    DmInclude::Voice,
                ]),
                cursor: Some(cursor.clone()),
                limit: Some(DM_PAGE),
            }))
            .await;
        self.0.state.borrow_mut().dm_page_loading.remove(&cursor);
        let page = page?;
        // A page asked for before a bootstrap began again belongs to the list it replaced.
        if self.current(generation) && self.store().dms_cursor() == Some(cursor.as_str()) {
            self.write(|store| {
                store.ingest(page.included, Some(since));
                store.append_dms(page.data, page.next_cursor);
            });
        }
        Ok(())
    }

    /// Reads one channel the store lacks in the background, once: a DM from before the last
    /// listing, or a thread a message names, whose summary it shows. One the caller may not
    /// see, or that is gone, is marked missing. One whose read fails otherwise is asked for
    /// again once the connection comes back or the store is read again, and not before: a view
    /// asks whenever it is drawn, and is drawn again as the read ends.
    pub fn ensure_channel(&self, channel: ChannelId) {
        {
            let store = self.store();
            if store.channel(channel).is_some() || store.missing(Missing::Channel(channel)) {
                return;
            }
        }
        {
            let mut state = self.0.state.borrow_mut();
            if state.channels_unanswered.contains(&channel) || !state.channel_loads.insert(channel)
            {
                return;
            }
        }
        let sync = self.clone();
        self.spawn(async move {
            let read = sync.read_channel(channel).await;
            {
                let mut state = sync.0.state.borrow_mut();
                state.channel_loads.remove(&channel);
                if read.is_err() {
                    state.channels_unanswered.insert(channel);
                }
            }
            // What shows the read under way ([`Sync::channel_loading`]) is drawn again, as a
            // read that failed writes nothing that would.
            sync.tell(&[Topic::Channel(channel)]);
        });
    }

    /// Whether [`Sync::ensure_channel`]'s read of `channel` is under way (`useChannelLoading`).
    pub fn channel_loading(&self, channel: ChannelId) -> bool {
        self.0.state.borrow().channel_loads.contains(&channel)
    }

    /// Reads the channel `channel` into the store, or marks it missing where the deployment
    /// says it is gone or not the caller's to see: either is an answer, `Ok`. `Err` for a read
    /// that failed otherwise, which says nothing of the channel. A read that ends after the
    /// session's sync started over writes nothing.
    pub async fn read_channel(&self, channel: ChannelId) -> Result<(), Error> {
        let generation = self.0.state.borrow().generation;
        let since = self.0.runtime.now_ms();
        let read = self.0.client.call(ops::get_channel(&channel)).await;
        if !self.current(generation) {
            return Ok(());
        }
        match read {
            Ok(found) => {
                self.write(|store| {
                    store.ingest(
                        Included {
                            channels: Some(vec![found]),
                            ..Default::default()
                        },
                        Some(since),
                    )
                });
                Ok(())
            }
            Err(error) if error.is(ProblemCode::NotFound) || error.is(ProblemCode::Forbidden) => {
                self.write(|store| store.mark_missing(Missing::Channel(channel)));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// Posts `content` with the files `attachments` names in the thread `thread`, as
    /// [`Sync::send_message`] does; `echo` also shows it in the thread's parent channel.
    pub async fn send_in_thread(
        &self,
        thread: ChannelId,
        content: String,
        attachments: Vec<AttachmentId>,
        reply: Option<super::Reply>,
        echo: bool,
    ) -> Result<Sent, Error> {
        let request = self.message_request(content, attachments, reply, echo);
        self.post_message(thread, &request).await
    }

    /// Posts a reply, with the files `attachments` names, to the thread `starter` starts, which
    /// the deployment makes with its first reply, posted or held as [`Sync::send_message`] says;
    /// the reply's channel is the thread. The starter learns its thread at once, as the events
    /// that follow say. `echo` also shows the reply in the parent channel.
    pub async fn reply_in_thread(
        &self,
        starter: MessageId,
        content: String,
        attachments: Vec<AttachmentId>,
        echo: bool,
    ) -> Result<Sent, Error> {
        let request = self.message_request(content, attachments, None, echo);
        let sent = match self
            .0
            .client
            .call(ops::reply_in_thread(&starter, &request))
            .await?
        {
            ReplyInThreadAnswer::Status201(message) => Sent::Posted(Box::new(message)),
            ReplyInThreadAnswer::Status202(held) => Sent::Held(held),
        };
        self.write(|store| {
            let thread = match &sent {
                Sent::Posted(message) => {
                    store.add_message((**message).clone());
                    message.channel_id
                }
                Sent::Held(held) => {
                    store.put_held_message(held.clone());
                    held.channel_id
                }
            };
            store.note_thread_of(starter, thread);
        });
        Ok(sent)
    }

    /// Opens the thread `message` started, which the deployment makes the first time. The thread
    /// is held at once and the message learns its thread, as the events that follow say.
    pub async fn open_thread(&self, message: MessageId) -> Result<Channel, Error> {
        let since = self.0.runtime.now_ms();
        let thread = self.0.client.call(ops::open_thread(&message)).await?;
        self.write(|store| {
            store.ingest(
                Included {
                    channels: Some(vec![thread.clone()]),
                    ..Default::default()
                },
                Some(since),
            );
            store.note_thread_of(message, thread.id);
        });
        Ok(thread)
    }

    /// Shows a thread reply of the caller's, posted without an echo, in the thread's parent
    /// channel too. The echo is held at once and the reply learns it, as the events that follow
    /// say.
    pub async fn echo_reply(&self, reply: MessageId) -> Result<Echoed, Error> {
        match self.0.client.call(ops::echo_reply(&reply)).await? {
            EchoReplyAnswer::Status200(echo) | EchoReplyAnswer::Status201(echo) => {
                self.write(|store| {
                    let id = echo.id;
                    store.add_message(echo.clone());
                    store.note_echo_of(reply, id);
                });
                Ok(Echoed::Echoed(Box::new(echo)))
            }
            EchoReplyAnswer::Status202(held) => {
                self.write(|store| store.put_held_message(held.clone()));
                Ok(Echoed::Held(held))
            }
        }
    }

    /// Follows a thread for the caller, or stops following it. The store follows at once, and
    /// the event to the caller's other devices then changes nothing here.
    pub async fn set_following(&self, thread: ChannelId, following: bool) -> Result<(), Error> {
        if following {
            self.0.client.call(ops::follow_thread(&thread)).await?;
        } else {
            self.0.client.call(ops::unfollow_thread(&thread)).await?;
        }
        self.write(|store| {
            store.apply_event(ServerEvent::ThreadFollowChanged { thread, following })
        });
        Ok(())
    }

    /// Everyone who reacted to `message` with `emoji`, earliest first, a page at a time: the
    /// page `cursor` asks for (the `next_cursor` of the page before), or the first. The people
    /// are held as they come.
    pub async fn load_reactors(
        &self,
        message: MessageId,
        emoji: String,
        cursor: Option<String>,
    ) -> Result<PageUser, Error> {
        let since = self.0.runtime.now_ms();
        let page = self
            .0
            .client
            .call(ops::list_reactors(
                &message,
                &emoji,
                &ListReactorsQuery {
                    cursor,
                    limit: Some(REACTORS_PAGE),
                },
            ))
            .await?;
        self.write(|store| {
            store.ingest(
                Included {
                    users: Some(page.data.clone()),
                    ..Default::default()
                },
                Some(since),
            )
        });
        Ok(page)
    }

    /// Takes someone else's reaction off a message, which a holder of Manage messages may. Where
    /// the caller reads the channel's events the store drops it when the stream says so, and
    /// not before: a summary names only a few of those who reacted, so it cannot tell another
    /// person's removal told twice from two removals, and would count the one out twice. A
    /// moderator in a community or DM they are not in reads no event of it, so the store drops
    /// it at once, as that event would (`#readsEventsOf`).
    pub async fn remove_users_reaction(
        &self,
        message: MessageId,
        emoji: String,
        user: UserId,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::remove_users_reaction(&message, &emoji, &user))
            .await?;
        let channel = self.store().message(message).map(|held| held.channel_id);
        if channel.is_some_and(|channel| !self.reads_events_in(channel)) {
            self.write(|store| {
                store.apply_event(ServerEvent::React(ReactEvent::Delete {
                    message_id: message,
                    emoji,
                    user_id: user,
                }))
            });
        }
        Ok(())
    }

    /// Blocks someone for the caller, or lifts the block: their messages collapse and their
    /// reactions go, and neither may write in their one-to-one DM. The store follows the answer
    /// at once, and then reads again what the deployment counts without them, even when the
    /// event told of it first: the answer proves the change committed, which the event's read,
    /// made once [`Sync::committed`] allows, may have come before.
    pub async fn set_blocked(&self, user: UserId, blocked: bool) -> Result<(), Error> {
        if blocked {
            self.0.client.call(ops::block_user(&user)).await?;
        } else {
            self.0.client.call(ops::unblock_user(&user)).await?;
        }
        self.write(|store| store.set_blocked(user, blocked));
        self.block_changed(futures::future::ready(()));
        Ok(())
    }
}

impl Sync {
    /// Follows a block made or lifted, here or on another device: what the deployment counts for
    /// the caller alone, leaving blocked people out, is read again
    /// ([`Sync::reread_blocked_counts`]). A read that fails for a reason that passes is tried
    /// again, the whole of it, after a spread and growing wait; any other failure reads
    /// everything held again, as a gap in the stream does, which says so itself when it fails.
    ///
    /// It is read once `ready` ends: at once where the deployment answered the change, and once
    /// it is committed where an event told of it ([`Sync::committed`]). Each call ends the one
    /// before, wherever it is (waiting, reading, or waiting to try again), so a read made before
    /// a slow commit installs nothing once a later one is asked for.
    pub(super) fn block_changed(&self, ready: impl Future<Output = ()> + 'static) {
        let (handle, registration) = AbortHandle::new_pair();
        let generation = {
            let mut state = self.0.state.borrow_mut();
            state.block_reread = Some(Abort(handle));
            state.generation
        };
        let sync = self.clone();
        self.spawn(async move {
            let reread = async move {
                ready.await;
                if sync.current(generation) {
                    sync.reread_after_block(generation).await;
                }
            };
            // Ended by the next block's read, or by `stop`.
            let _ = Abortable::new(reread, registration).await;
        });
    }

    async fn reread_after_block(self, generation: u64) {
        let mut sync = self;
        let mut attempt: u32 = 0;
        loop {
            let Err(error) = sync.reread_blocked_counts(generation).await else {
                return;
            };
            if !sync.current(generation) {
                return;
            }
            log::warn!("reading again what a block changed failed: {error}");
            if !error.passes() {
                sync.resync();
                return;
            }
            let random = sync.0.runtime.random();
            let mut wait = reconnect_delay(attempt, random);
            if let Some(asked) = error.retry_after() {
                wait = wait.max(server_delay(asked, random));
            }
            // The wait holds the sync only weakly, as every timer of its does.
            let sleep = sync.0.runtime.sleep(wait);
            let weak = Rc::downgrade(&sync.0);
            drop(sync);
            sleep.await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            sync = Sync(inner);
            if !sync.current(generation) {
                return;
            }
            attempt = attempt.saturating_add(1);
        }
    }

    /// Reads again what the deployment leaves blocked people out of: every read state of the
    /// caller's communities and of the DMs held, a page at a time for as many pages as the DM
    /// list holds, and the reactions of each window a view shows ([`Sync::reread_reactions`]);
    /// a window held that none shows is marked, and read again once one does
    /// ([`Sync::show`]). Fails as the first read that fails does, after keeping what the others
    /// read.
    async fn reread_blocked_counts(&self, generation: u64) -> Result<(), Error> {
        let me = "@me".to_owned();
        let communities = self
            .0
            .client
            .call(ops::list_user_communities(
                &me,
                &ops::ListUserCommunitiesQuery {
                    include: Some(vec![aspen_client_api::CommunityInclude::ReadStates]),
                },
            ))
            .await?;
        let mut states = communities.included.read_states.unwrap_or_default();
        let held_dms = self.store().dms().len();
        let (mut read_dms, mut cursor) = (0, None);
        loop {
            let page = self
                .0
                .client
                .call(ops::list_dms(&ListDmsQuery {
                    include: Some(vec![DmInclude::ReadStates]),
                    cursor: cursor.take(),
                    limit: Some(DM_PAGE),
                }))
                .await?;
            read_dms += page.data.len();
            states.extend(page.included.read_states.unwrap_or_default());
            match page.next_cursor {
                Some(next) if read_dms < held_dms => cursor = Some(next),
                _ => break,
            }
        }
        if !self.current(generation) {
            return Ok(());
        }
        self.write(|store| {
            for state in states {
                store.put_read_state(state);
            }
        });
        let (shown, unshown): (Vec<ChannelId>, Vec<ChannelId>) = {
            let store = self.store();
            store
                .held_windows()
                .into_iter()
                .partition(|channel| store.shown(&Topic::Messages(*channel)))
        };
        self.0.state.borrow_mut().stale_reactions.extend(unshown);
        let reads = shown
            .into_iter()
            .map(|channel| self.reread_reactions(channel, generation));
        for read in futures::future::join_all(reads).await {
            read?;
        }
        Ok(())
    }

    /// Follows a view's showing `channel`'s window: reactions a block changed while nothing
    /// showed it are read again, and marked again if that read fails.
    pub(super) fn window_shown(&self, channel: ChannelId) {
        if !self.0.state.borrow_mut().stale_reactions.remove(&channel) {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            if let Err(error) = sync.reread_reactions(channel, generation).await {
                log::warn!("reading again the reactions a block changed failed: {error}");
                if sync.current(generation) {
                    sync.0.state.borrow_mut().stale_reactions.insert(channel);
                }
            }
        });
    }

    /// Reads again the reactions of `channel`'s held window, in reads `around` its messages
    /// that each cover at most what one read returns; only the messages a read returned take
    /// its reactions, since a message read without a summary has none. A window whose channel
    /// is gone or refused has none to read: the events that took it say so.
    async fn reread_reactions(&self, channel: ChannelId, generation: u64) -> Result<(), Error> {
        let limits = self.limits().await?;
        // A read `around` a message returns at most half a read's on each side of it.
        let run = (limits.messages_per_read as usize / 2) * 2 + 1;
        let Some(ids) = self
            .store()
            .messages(channel)
            .map(|window| window.ids.clone())
        else {
            return Ok(());
        };
        let reads = ids
            .chunks(run)
            .map(|run| self.refresh_reactions(channel, run.to_vec(), generation));
        for read in futures::future::join_all(reads).await {
            match read {
                Ok(()) => {}
                Err(error)
                    if error.is(ProblemCode::NotFound) || error.is(ProblemCode::Forbidden) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Reads again the reactions of `ids`, consecutive messages of `channel`'s window, no more
    /// than one read returns.
    async fn refresh_reactions(
        &self,
        channel: ChannelId,
        ids: Vec<MessageId>,
        generation: u64,
    ) -> Result<(), Error> {
        let radius = ids.len() / 2;
        let Some(middle) = ids.get(radius).copied() else {
            return Ok(());
        };
        let since = self.0.runtime.now_ms();
        let read = self
            .0
            .client
            .call(ops::list_channel_messages(
                &channel,
                &ops::ListChannelMessagesQuery {
                    around: Some(middle),
                    // A lone message is read with the least the deployment takes.
                    limit: Some((radius as i32).max(1)),
                    include: Some(vec![aspen_client_api::MessageInclude::Reactions]),
                    ..Default::default()
                },
            ))
            .await?;
        if !self.current(generation) {
            return Ok(());
        }
        let returned: std::collections::HashSet<MessageId> =
            read.data.iter().map(|message| message.id).collect();
        let kept: Vec<MessageId> = ids.into_iter().filter(|id| returned.contains(id)).collect();
        self.write(|store| {
            store.set_reactions(
                &kept,
                read.included.reactions.unwrap_or_default(),
                Some(since),
            )
        });
        Ok(())
    }
}
