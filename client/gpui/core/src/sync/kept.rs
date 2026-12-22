//! What the caller keeps beside the conversation, read when a view needs it and changed by
//! what the caller does: the plugins the deployment runs, a channel's pins and bot commands,
//! saves, held and scheduled messages, polls and the caller's votes, and the emoji they react
//! with most.

use super::reads::ingest_message_read;
use super::{State, Sync, not_found};
use crate::net::Error;
use crate::store::Missing;
use aspen_client_api::operations::{
    self as ops, CreatePollAnswer, GetPollQuery, ListFrequentEmojiQuery, ListVotersQuery,
    ReadSavedMessagesQuery,
};
use aspen_client_api::{
    HeldMessage, HeldMessageId, Included, MessageInclude, PageUser, PollCreateRequest, PollInclude,
    ScheduledMessageCreateRequest, ScheduledMessageCreateRequestContent, ScheduledMessageInclude,
    ScheduledMessageUpdateRequest, WriteInRequest, WriteInRequestLabel, WriteInResult,
};
use aspen_wire::channel::ChannelType;
use aspen_wire::held::ScheduledMessage;
use aspen_wire::message_enum::Attachment;
use aspen_wire::message_enum::server_event::{
    ChannelEvent, MessageAnnotationEvent, MessageEvent, ServerEvent, UserAnnotationEvent,
};
use aspen_wire::message_enum::{Message, Poll};
use aspen_wire::{AttachmentId, ChannelId, CommunityId, MessageId, PollId};
use chrono::{DateTime, Utc};
use futures::FutureExt;
use futures::future::{LocalBoxFuture, Shared};
use std::collections::HashMap;
use std::hash::Hash;

/// A read that everyone asking for it while it is on its way shares, and that runs whether or
/// not anyone waits on it.
pub type Load = Shared<LocalBoxFuture<'static, Result<(), Error>>>;

/// How many messages one page of saved messages holds.
pub const SAVED_PAGE: i32 = 50;

/// How many people one page of an answer's voters holds (`VOTERS_PAGE`).
pub const VOTERS_PAGE: i32 = 50;

/// What opening a poll came to.
#[derive(Debug, Clone)]
pub enum PollMade {
    /// The poll, held at once; the message showing it arrives on the stream.
    Posted(Box<Poll>),
    /// The poll waits for the channel's mana, shown waiting with the caller's held messages
    /// until it is posted.
    Held(HeldMessage),
}

/// What a read of listed messages (saved messages) brings with each, so it renders as in a
/// channel.
pub(super) const LISTED_INCLUDES: [MessageInclude; 7] = [
    MessageInclude::Authors,
    MessageInclude::Memberships,
    MessageInclude::Attachments,
    MessageInclude::Polls,
    MessageInclude::Channels,
    MessageInclude::Reactions,
    MessageInclude::ReadStates,
];

/// A page of a list of messages, and the cursor of the page after it; `None` on the last.
#[derive(Debug, Clone)]
pub struct MessagePage {
    pub messages: Vec<Message>,
    pub next_cursor: Option<String>,
}

impl Sync {
    /// Runs `work` now, as a [`Load`] its askers share.
    pub(super) fn driven(&self, work: impl Future<Output = Result<(), Error>> + 'static) -> Load {
        let load = work.boxed_local().shared();
        let driving = load.clone();
        self.spawn(async move {
            let _ = driving.await;
        });
        load
    }

    /// The read of `key` that `loads` holds while it is on its way, or a new one made by `read`
    /// (given the sync and its generation, against which it checks before writing), held there
    /// until it ends.
    pub(super) fn read_once<K: Eq + Hash + Copy + 'static>(
        &self,
        key: K,
        loads: fn(&mut State) -> &mut HashMap<K, Load>,
        read: impl FnOnce(Sync, u64) -> LocalBoxFuture<'static, Result<(), Error>> + 'static,
    ) -> Load {
        if let Some(load) = loads(&mut self.0.state.borrow_mut()).get(&key) {
            return load.clone();
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        let load = self.driven(async move {
            let result = read(sync.clone(), generation).await;
            if sync.current(generation) {
                loads(&mut sync.0.state.borrow_mut()).remove(&key);
            }
            result
        });
        loads(&mut self.0.state.borrow_mut()).insert(key, load.clone());
        load
    }

    /// Reads the plugins the deployment runs, as when an event names one this client does not
    /// know of. Several asks share a read.
    pub fn load_plugins(&self) -> Load {
        if let Some(load) = self.0.state.borrow().plugin_load.clone() {
            return load;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        let load = self.driven(async move {
            let read = sync.0.client.call(ops::list_plugins()).await;
            if !sync.current(generation) {
                return Ok(());
            }
            let mut state = sync.0.state.borrow_mut();
            state.plugin_load = None;
            // What a failed read leaves held is of no known revision, so the next `ready` reads
            // the catalogue again.
            state.plugin_revision = None;
            drop(state);
            let plugins = read?;
            sync.0.state.borrow_mut().plugin_revision = plugins.revision;
            sync.write(|store| store.set_plugins(plugins.data));
            Ok(())
        });
        self.0.state.borrow_mut().plugin_load = Some(load.clone());
        load
    }

    /// Reads the plugins the deployment runs as they stand now, for word that they changed: a
    /// read already on its way may have been answered before the change, so one is sent after
    /// it. Every ask while one is on its way shares the read that follows it.
    pub(super) fn reload_plugins(&self) -> Load {
        let (pending, reload) = {
            let state = self.0.state.borrow();
            (state.plugin_load.clone(), state.plugin_reload.clone())
        };
        let Some(pending) = pending else {
            return self.load_plugins();
        };
        if let Some(reload) = reload {
            return reload;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        let reload = self.driven(async move {
            let _ = pending.await;
            if !sync.current(generation) {
                return Ok(());
            }
            sync.0.state.borrow_mut().plugin_reload = None;
            sync.load_plugins().await
        });
        self.0.state.borrow_mut().plugin_reload = Some(reload.clone());
        reload
    }

    /// Whether `event` names a plugin the catalogue does not hold, or a kind of channel no
    /// plugin in it adds: an annotation's, a card's, a plugin's own event's or notice's, one in
    /// a message's `altered_by`, or a plugin channel's kind.
    pub(super) fn names_unknown_plugin(&self, event: &ServerEvent) -> bool {
        let store = self.store();
        let unknown = |plugin: &String| store.plugin(plugin).is_none();
        match event {
            ServerEvent::MessageAnnotation(MessageAnnotationEvent::Create(annotation)) => {
                unknown(&annotation.plugin)
            }
            ServerEvent::UserAnnotation(UserAnnotationEvent::Create(annotation)) => {
                unknown(&annotation.plugin)
            }
            ServerEvent::MessageAnnotation(
                MessageAnnotationEvent::Update { .. } | MessageAnnotationEvent::Delete { .. },
            )
            | ServerEvent::UserAnnotation(
                UserAnnotationEvent::Update { .. } | UserAnnotationEvent::Delete { .. },
            ) => false,
            ServerEvent::PluginEvent { plugin, .. } | ServerEvent::PluginNotice { plugin, .. } => {
                unknown(plugin)
            }
            ServerEvent::Message(MessageEvent::Create(message)) => {
                message.altered_by.iter().any(unknown)
                    || message
                        .card
                        .as_ref()
                        .is_some_and(|card| unknown(&card.plugin))
            }
            ServerEvent::Message(MessageEvent::Update {
                altered_by, card, ..
            }) => {
                altered_by.iter().flatten().any(unknown)
                    || card
                        .as_ref()
                        .and_then(Option::as_ref)
                        .is_some_and(|card| unknown(&card.plugin))
            }
            ServerEvent::Message(MessageEvent::Delete { .. }) => false,
            ServerEvent::Channel(ChannelEvent::Create(channel)) => {
                channel.ty == ChannelType::Plugin
                    && channel
                        .plugin_type
                        .as_deref()
                        .is_some_and(|kind| store.plugin_kind(kind).is_none())
            }
            ServerEvent::Channel(ChannelEvent::Update { .. } | ChannelEvent::Delete { .. }) => {
                false
            }
            ServerEvent::AccountBanned { .. }
            | ServerEvent::AttachmentChanged { .. }
            | ServerEvent::AttachmentPreviewed { .. }
            | ServerEvent::BotCommandInvoked { .. }
            | ServerEvent::BotCommandsChanged { .. }
            | ServerEvent::BulkBanChanged { .. }
            | ServerEvent::Category(_)
            | ServerEvent::CategoryCollapseChanged { .. }
            | ServerEvent::CategoryMuteChanged { .. }
            | ServerEvent::CategoryOverride(_)
            | ServerEvent::ChannelMarkedUnread { .. }
            | ServerEvent::ChannelMuteChanged { .. }
            | ServerEvent::ChannelOverride(_)
            | ServerEvent::ChannelRead { .. }
            | ServerEvent::Community(_)
            | ServerEvent::CommunityBan(_)
            | ServerEvent::CommunityPlugin(_)
            | ServerEvent::CommunityResync { .. }
            | ServerEvent::CustomEmoji(_)
            | ServerEvent::DeploymentAccessChanged { .. }
            | ServerEvent::EmailAccountChanged { .. }
            | ServerEvent::ForeignDeploymentsChanged { .. }
            | ServerEvent::ForeignDmJoined { .. }
            | ServerEvent::HeldMessageCancelled { .. }
            | ServerEvent::HeldMessageChanged { .. }
            | ServerEvent::HeldMessageFailed { .. }
            | ServerEvent::HeldMessagePosted { .. }
            | ServerEvent::Invite(_)
            | ServerEvent::NotificationSettingChanged { .. }
            | ServerEvent::Pin(_)
            | ServerEvent::Poll(_)
            | ServerEvent::PollVotesChanged { .. }
            | ServerEvent::PresenceOverrideChanged { .. }
            | ServerEvent::React(_)
            | ServerEvent::ReportsChanged { .. }
            | ServerEvent::Role(_)
            | ServerEvent::SavedMessageChanged { .. }
            | ServerEvent::ScheduledMessageChanged { .. }
            | ServerEvent::SecurityChanged { .. }
            | ServerEvent::SignInsEnded { .. }
            | ServerEvent::ThreadFollowChanged { .. }
            | ServerEvent::User(_)
            | ServerEvent::UserBlockChanged { .. }
            | ServerEvent::UserCommunity(_)
            | ServerEvent::UserPreferencesChanged { .. }
            | ServerEvent::UserResync { .. }
            | ServerEvent::VoiceMute(_)
            | ServerEvent::VoiceParticipant(_)
            | ServerEvent::VoiceRing(_)
            | ServerEvent::VoiceSession(_)
            | ServerEvent::VoiceSessionEnded { .. }
            | ServerEvent::VoiceSpeaking { .. } => false,
        }
    }

    /// Reads a channel's pins into the store, once however many ask at the same time; pin
    /// events keep them current after.
    pub fn load_pins(&self, channel: ChannelId) -> Load {
        self.read_once(
            channel,
            |state| &mut state.pin_loads,
            move |sync, generation| {
                async move {
                    let pins = sync.0.client.call(ops::list_channel_pins(&channel)).await?;
                    if sync.current(generation) {
                        sync.write(|store| store.set_pins(channel, pins.data));
                    }
                    Ok(())
                }
                .boxed_local()
            },
        )
    }

    /// Pins a message to its channel, or unpins it. The pin's event changes what is held.
    pub async fn set_pinned(&self, message: MessageId, pinned: bool) -> Result<(), Error> {
        if pinned {
            self.0.client.call(ops::pin_message(&message)).await?;
        } else {
            self.0.client.call(ops::unpin_message(&message)).await?;
        }
        Ok(())
    }

    /// Saves a message for the caller, or stops saving it. The store follows at once; the
    /// `savedMessageChanged` event that follows changes nothing more.
    pub async fn set_saved(&self, message: MessageId, saved: bool) -> Result<(), Error> {
        let saved = if saved {
            Some(self.0.client.call(ops::save_message(&message)).await?.id)
        } else {
            self.0.client.call(ops::unsave_message(&message)).await?;
            None
        };
        self.write(|store| store.apply_event(ServerEvent::SavedMessageChanged { message, saved }));
        Ok(())
    }

    /// The messages the caller saved, newest save first: the page of up to `SAVED_PAGE` that
    /// `cursor` asks for (the `next_cursor` of the page before), or the first. Their authors,
    /// channels, attachments, polls, reactions, and read positions are stored.
    pub async fn load_saved_messages(&self, cursor: Option<String>) -> Result<MessagePage, Error> {
        let since = self.0.runtime.now_ms();
        let read = self
            .0
            .client
            .call(ops::read_saved_messages(&ReadSavedMessagesQuery {
                cursor,
                limit: Some(SAVED_PAGE),
                include: Some(LISTED_INCLUDES.to_vec()),
            }))
            .await?;
        self.ingest_listed(&read.data, read.included, since);
        Ok(MessagePage {
            messages: read.data,
            next_cursor: read.next_cursor,
        })
    }

    /// Stores a list of messages read at `since` and what came with them.
    pub(super) fn ingest_listed(&self, messages: &[Message], mut included: Included, since: i64) {
        let ids: Vec<MessageId> = messages.iter().map(|message| message.id).collect();
        let reactions = included.reactions.take().unwrap_or_default();
        included
            .messages
            .get_or_insert_with(Vec::new)
            .extend(messages.iter().cloned());
        self.write(|store| {
            store.batch(|store| {
                ingest_message_read(store, included, Some(since));
                store.set_reactions(&ids, reactions, Some(since));
            })
        });
    }

    /// Cancels one of the caller's held messages that has not been posted, whatever it waits
    /// for. It is let go at once; `heldMessageCancelled` tells the caller's other apps. One the
    /// deployment no longer holds was posted, or dropped, meanwhile, which its own event tells.
    pub async fn cancel_held(&self, held: HeldMessageId) -> Result<(), Error> {
        self.cancelling(held);
        match self.0.client.call(ops::cancel_held_message(&held)).await {
            Ok(()) => {}
            Err(error) if not_found(&error) => {}
            Err(error) => return Err(error),
        }
        self.write(|store| store.forget_held_message(held));
        Ok(())
    }

    /// Schedules a message to be posted in `channel` at `send_at`, as `send_message` would post
    /// it now: the deployment checks it then and again when it posts it, and until then only the
    /// caller's apps know of it. It is kept at once unless the stream told of it first.
    /// `content`'s type holds the length the deployment takes.
    pub async fn schedule_message(
        &self,
        channel: ChannelId,
        content: ScheduledMessageCreateRequestContent,
        attachments: Vec<AttachmentId>,
        send_at: DateTime<Utc>,
        reply: Option<super::Reply>,
    ) -> Result<ScheduledMessage, Error> {
        let request = ScheduledMessageCreateRequest {
            await_uploads: self.awaits_uploads(&attachments),
            attachments: Some(attachments),
            content: Some(content),
            reply_to: reply.map(|reply| reply.to),
            send_at,
            tag_replied: reply.map(|reply| reply.tag),
        };
        let scheduled = self
            .0
            .client
            .call(ops::schedule_message(&channel, &request))
            .await?;
        self.write(|store| store.fill_scheduled_message(scheduled.clone()));
        Ok(scheduled)
    }

    /// Takes one of the caller's scheduled messages back to be changed: reads it as the
    /// deployment holds it, with its files' records, and deletes it there, so it will not be
    /// posted. The caller puts what this answers in the message box; the deployment keeps the
    /// files a day for it to be sent or scheduled again. Not found on the delete means it was
    /// posted between the two requests, and nothing is left to change.
    pub async fn unschedule(
        &self,
        scheduled: HeldMessageId,
    ) -> Result<(ScheduledMessage, Vec<Attachment>), Error> {
        let read = self
            .0
            .client
            .call(ops::get_scheduled_message(
                &scheduled,
                &ops::GetScheduledMessageQuery {
                    include: Some(vec![ScheduledMessageInclude::Attachments]),
                },
            ))
            .await?;
        // Its files still on their way are taken back with it, not let go when its cancellation
        // is heard.
        self.cancelling(scheduled);
        self.0
            .client
            .call(ops::delete_scheduled_message(&scheduled))
            .await?;
        self.write(|store| store.forget_scheduled_message(scheduled));
        let records = read.included.attachments.unwrap_or_default();
        let attachments = read
            .data
            .attachments
            .iter()
            .filter_map(|id| records.iter().find(|record| record.id == *id).cloned())
            .collect();
        Ok((read.data, attachments))
    }

    /// Deletes one of the caller's scheduled messages before it is posted. It is let go at once;
    /// `heldMessageCancelled` tells the caller's other apps. One the deployment no longer holds
    /// was posted, or dropped, meanwhile, which its own event tells.
    pub async fn delete_scheduled(&self, scheduled: HeldMessageId) -> Result<(), Error> {
        self.cancelling(scheduled);
        match self
            .0
            .client
            .call(ops::delete_scheduled_message(&scheduled))
            .await
        {
            Ok(()) => {}
            Err(error) if not_found(&error) => {}
            Err(error) => return Err(error),
        }
        self.write(|store| store.forget_scheduled_message(scheduled));
        Ok(())
    }

    /// Gives one of the caller's scheduled messages another time, a failed one among them,
    /// which is tried again then. The change reaches the store by `scheduledMessageChanged`.
    pub async fn reschedule(
        &self,
        scheduled: HeldMessageId,
        send_at: DateTime<Utc>,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::update_scheduled_message(
                &scheduled,
                &ScheduledMessageUpdateRequest {
                    send_at: Some(send_at),
                },
            ))
            .await?;
        Ok(())
    }

    /// Posts one of the caller's scheduled messages now, a failed one among them. The
    /// deployment posts it moments later as it would have at its time; the stream tells what
    /// became of it.
    pub async fn send_scheduled_now(&self, scheduled: HeldMessageId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::send_scheduled_message(&scheduled))
            .await?;
        Ok(())
    }

    /// Casts the caller's vote for `option`. Only their own choice is recorded here; the tally
    /// comes by event, which the deployment publishes before answering.
    pub async fn vote(&self, poll: PollId, option: u32) -> Result<(), Error> {
        self.0
            .client
            .call(ops::add_vote(&poll, &option_index(option)))
            .await?;
        self.write(|store| store.set_my_vote(poll, option, true));
        Ok(())
    }

    /// Withdraws the caller's vote for `option`.
    pub async fn unvote(&self, poll: PollId, option: u32) -> Result<(), Error> {
        self.0
            .client
            .call(ops::remove_vote(&poll, &option_index(option)))
            .await?;
        self.write(|store| store.set_my_vote(poll, option, false));
        Ok(())
    }

    /// Adds the caller's own answer to a poll that allows write-ins, which also votes for it for
    /// them. An answer the poll already has is voted for instead of added, and is not theirs.
    /// Answers the option the vote went to; the poll's new answers and tally come by event.
    /// `label`'s type holds the length the deployment takes.
    pub async fn write_in(&self, poll: PollId, label: WriteInRequestLabel) -> Result<u32, Error> {
        let call = ops::add_write_in(&poll, &WriteInRequest { label });
        // `201` added the answer and `200` found it already there, which only the status says.
        let call = aspen_client_api::Call::new(
            call.method,
            call.operation,
            call.path,
            call.query,
            call.headers,
            call.body,
            |status, body| {
                serde_json::from_slice::<WriteInResult>(body).map(|result| (status, result))
            },
        );
        let (status, result) = self.0.client.call(call).await?;
        let option = u32::try_from(result.option).map_err(|_| Error::Malformed {
            operation: "add_write_in",
            cause: format!("option {} is no option", result.option),
        })?;
        self.write(|store| {
            store.batch(|store| {
                store.set_my_vote(poll, option, true);
                if status == 201 {
                    store.set_my_write_in(poll, option, true);
                }
            })
        });
        Ok(option)
    }

    /// Removes a written-in answer, and every vote for it.
    pub async fn remove_write_in(&self, poll: PollId, option: u32) -> Result<(), Error> {
        self.0
            .client
            .call(ops::remove_write_in(&poll, &option_index(option)))
            .await?;
        self.write(|store| {
            store.batch(|store| {
                store.set_my_write_in(poll, option, false);
                store.set_my_vote(poll, option, false);
            })
        });
        Ok(())
    }

    /// Opens a poll in `channel`, as a holder of Create polls there may.
    pub async fn create_poll(
        &self,
        channel: ChannelId,
        request: &PollCreateRequest,
    ) -> Result<PollMade, Error> {
        match self
            .0
            .client
            .call(ops::create_poll(&channel, request))
            .await?
        {
            CreatePollAnswer::Status201(poll) => {
                self.write(|store| store.add_poll(poll.clone()));
                Ok(PollMade::Posted(Box::new(poll)))
            }
            CreatePollAnswer::Status202(held) => {
                self.write(|store| store.put_held_message(held.clone()));
                Ok(PollMade::Held(held))
            }
        }
    }

    /// One page of who voted for `option`, earliest first, after the page `cursor` names; their
    /// records are kept, so each is named as anywhere else.
    pub async fn load_voters(
        &self,
        poll: PollId,
        option: u32,
        cursor: Option<String>,
    ) -> Result<PageUser, Error> {
        let since = self.0.runtime.now_ms();
        let page = self
            .0
            .client
            .call(ops::list_voters(
                &poll,
                &option_index(option),
                &ListVotersQuery {
                    cursor,
                    limit: Some(VOTERS_PAGE),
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

    /// Closes a poll before its deadline, as its creator or a holder of Manage messages; the
    /// final tally and the announcement come as events, and the answer is applied meanwhile.
    pub async fn close_poll(&self, poll: PollId) -> Result<(), Error> {
        let closed = self.0.client.call(ops::close_poll(&poll)).await?;
        self.write(|store| store.update_poll(closed));
        Ok(())
    }

    /// Fetches a poll the store lacks, with the caller's votes on it, once; one the deployment
    /// says is not there is marked missing.
    pub fn ensure_poll(&self, poll: PollId) {
        {
            let store = self.store();
            if store.poll(poll).is_some() || store.missing(Missing::Poll(poll)) {
                return;
            }
        }
        if !self.0.state.borrow_mut().poll_loads.insert(poll) {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            let since = sync.0.runtime.now_ms();
            let read = sync
                .0
                .client
                .call(ops::get_poll(
                    &poll,
                    &GetPollQuery {
                        include: Some(vec![PollInclude::Votes]),
                    },
                ))
                .await;
            if !sync.current(generation) {
                return;
            }
            sync.0.state.borrow_mut().poll_loads.remove(&poll);
            match read {
                Ok(read) => {
                    let mut included = read.included;
                    included.polls.get_or_insert_with(Vec::new).push(read.data);
                    sync.write(|store| store.ingest(included, Some(since)));
                }
                Err(error) if error.is(aspen_client_api::ProblemCode::NotFound) => {
                    sync.write(|store| store.mark_missing(Missing::Poll(poll)))
                }
                // Passing; the next view that needs the poll asks again.
                Err(error) => log::info!("reading poll {} failed: {error}", poll.0),
            }
        });
    }

    /// Reads the commands of the bots that can see a channel into the store, once however many
    /// ask at the same time; the store drops them when something that may change them happens.
    pub fn load_commands(&self, channel: ChannelId) -> Load {
        self.read_once(
            channel,
            |state| &mut state.command_loads,
            move |sync, generation| {
                async move {
                    let commands = sync.0.client.call(ops::channel_commands(&channel)).await?;
                    if sync.current(generation) {
                        sync.write(|store| store.set_commands(channel, commands.data));
                    }
                    Ok(())
                }
                .boxed_local()
            },
        )
    }

    /// Reads the emoji the caller reacts with most in `community` (`None`: a DM) into the
    /// store, once however many ask at the same time; the store marks them to be read again
    /// when one of the caller's own reactions comes or goes.
    pub fn load_frequent_emoji(&self, community: Option<CommunityId>) -> Load {
        self.read_once(
            community,
            |state| &mut state.frequent_emoji_loads,
            move |sync, generation| {
                async move {
                    let as_of = sync.store().reaction_changes();
                    let read = sync
                        .0
                        .client
                        .call(ops::list_frequent_emoji(
                            &String::from("@me"),
                            &ListFrequentEmojiQuery {
                                community,
                                limit: None,
                            },
                        ))
                        .await?;
                    if sync.current(generation) {
                        let emoji = read.data.into_iter().map(|used| used.emoji).collect();
                        sync.write(|store| store.set_frequent_emoji(community, emoji, as_of));
                    }
                    Ok(())
                }
                .boxed_local()
            },
        )
    }
}

/// A poll option's index as the API names it. Polls hold far fewer options than `i32` counts;
/// one past it is named as `i32::MAX`, which the deployment answers as no such option.
fn option_index(option: u32) -> i32 {
    i32::try_from(option).unwrap_or(i32::MAX)
}
