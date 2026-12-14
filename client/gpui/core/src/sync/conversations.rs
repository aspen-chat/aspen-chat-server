//! The conversations beside a community's channels: DMs and group DMs (opening one, its people,
//! leaving it, the list's later pages), threads (starting one with its first reply, opening one,
//! following it, echoing a reply into its parent), who reacted to a message, and blocking.

use super::{DM_PAGE, Sent, Sync};
use crate::net::Error;
use crate::store::Missing;
use aspen_client_api::operations::{
    self as ops, EchoReplyAnswer, ListDmsQuery, ListReactorsQuery, ReplyInThreadAnswer,
};
use aspen_client_api::{DmCreateRequest, DmInclude, Included, PageUser, ProblemCode};
use aspen_wire::message_enum::request::MessageCreateRequest;
use aspen_wire::message_enum::server_event::ServerEvent;
use aspen_wire::message_enum::{Channel, Message};
use aspen_wire::{ChannelId, MessageId, UserId};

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
    /// see, or that is gone, is marked missing.
    pub fn ensure_channel(&self, channel: ChannelId) {
        {
            let store = self.store();
            if store.channel(channel).is_some() || store.missing(Missing::Channel(channel)) {
                return;
            }
        }
        if !self.0.state.borrow_mut().channel_loads.insert(channel) {
            return;
        }
        let sync = self.clone();
        let generation = self.0.state.borrow().generation;
        self.spawn(async move {
            let since = sync.0.runtime.now_ms();
            let read = sync.0.client.call(ops::get_channel(&channel)).await;
            sync.0.state.borrow_mut().channel_loads.remove(&channel);
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(found) => sync.write(|store| {
                    store.ingest(
                        Included {
                            channels: Some(vec![found]),
                            ..Default::default()
                        },
                        Some(since),
                    )
                }),
                Err(error)
                    if error.is(ProblemCode::NotFound) || error.is(ProblemCode::Forbidden) =>
                {
                    sync.write(|store| store.mark_missing(Missing::Channel(channel)))
                }
                // Passing; the next view that needs it asks again.
                Err(_) => {}
            }
        });
    }

    /// Posts `content` in the thread `thread`, as [`Sync::send_message`] does; `echo` also shows
    /// it in the thread's parent channel.
    pub async fn send_in_thread(
        &self,
        thread: ChannelId,
        content: String,
        reply: Option<super::Reply>,
        echo: bool,
    ) -> Result<Sent, Error> {
        let request = MessageCreateRequest {
            content,
            attachments: Vec::new(),
            reply_to: reply.map(|reply| reply.to),
            tag_replied: reply.map(|reply| reply.tag),
            echo_to_parent: echo.then_some(true),
            may_hold: Some(true),
            await_uploads: None,
        };
        self.post_message(thread, &request).await
    }

    /// Posts a reply to the thread `starter` starts, which the deployment makes with its first
    /// reply, posted or held as [`Sync::send_message`] says; the reply's channel is the thread.
    /// The starter learns its thread at once, as the events that follow say. `echo` also shows
    /// the reply in the parent channel.
    pub async fn reply_in_thread(
        &self,
        starter: MessageId,
        content: String,
        echo: bool,
    ) -> Result<Sent, Error> {
        let request = MessageCreateRequest {
            content,
            attachments: Vec::new(),
            reply_to: None,
            tag_replied: None,
            echo_to_parent: echo.then_some(true),
            may_hold: Some(true),
            await_uploads: None,
        };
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

    /// Takes someone else's reaction off a message, which a holder of Manage messages may. The
    /// store drops it when the stream says so, and not before: a summary names only a few of
    /// those who reacted, so it cannot tell another person's removal told twice from two
    /// removals, and would count the one out twice.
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
        Ok(())
    }

    /// Blocks someone for the caller, or lifts the block: their messages collapse and their
    /// reactions go, and neither may write in their one-to-one DM. The store follows the answer
    /// at once, and then reads again what the deployment counts without them.
    pub async fn set_blocked(&self, user: UserId, blocked: bool) -> Result<(), Error> {
        if blocked {
            self.0.client.call(ops::block_user(&user)).await?;
        } else {
            self.0.client.call(ops::unblock_user(&user)).await?;
        }
        if self.write(|store| store.set_blocked(user, blocked)) {
            self.block_changed();
        }
        Ok(())
    }
}

impl Sync {
    /// Follows a block made or lifted, here or on another device: what the deployment counts for
    /// the caller alone, leaving blocked people out, is read again. That is every read state,
    /// and the reactions of each held window, in reads `around` its messages that each cover
    /// at most what one read returns; only the messages a read returned take its reactions,
    /// since a message read without a summary has none.
    pub(super) fn block_changed(&self) {
        let sync = self.clone();
        let generation = self.0.state.borrow().generation;
        self.spawn(async move {
            let Ok(profile) = sync.0.client.deployment_profile().await else {
                return;
            };
            let me = "@me".to_owned();
            let (communities, dms) = futures::join!(
                sync.0.client.call(ops::list_user_communities(
                    &me,
                    &ops::ListUserCommunitiesQuery {
                        include: Some(vec![aspen_client_api::CommunityInclude::ReadStates]),
                    },
                )),
                sync.0.client.call(ops::list_dms(&ListDmsQuery {
                    include: Some(vec![DmInclude::ReadStates]),
                    cursor: None,
                    limit: Some(DM_PAGE),
                })),
            );
            if !sync.current(generation) {
                return;
            }
            let states = communities
                .ok()
                .and_then(|read| read.included.read_states)
                .into_iter()
                .flatten()
                .chain(
                    dms.ok()
                        .and_then(|read| read.included.read_states)
                        .into_iter()
                        .flatten(),
                )
                .collect::<Vec<_>>();
            sync.write(|store| {
                for state in states {
                    store.put_read_state(state);
                }
            });
            // A read `around` a message returns at most half a read's on each side of it.
            let run = (profile.limits.messages_per_read as usize / 2) * 2 + 1;
            let windows: Vec<(ChannelId, Vec<MessageId>)> = {
                let store = sync.store();
                store
                    .held_windows()
                    .into_iter()
                    .filter_map(|channel| {
                        store
                            .messages(channel)
                            .map(|window| (channel, window.ids.clone()))
                    })
                    .collect()
            };
            for (channel, ids) in windows {
                for run in ids.chunks(run) {
                    sync.refresh_reactions(channel, run.to_vec(), generation);
                }
            }
        });
    }

    /// Reads again the reactions of `ids`, consecutive messages of `channel`'s window, no more
    /// than one read returns.
    fn refresh_reactions(&self, channel: ChannelId, ids: Vec<MessageId>, generation: u64) {
        let radius = ids.len() / 2;
        let Some(middle) = ids.get(radius).copied() else {
            return;
        };
        let sync = self.clone();
        self.spawn(async move {
            let since = sync.0.runtime.now_ms();
            let read = sync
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
                .await;
            let Ok(read) = read else {
                return;
            };
            if !sync.current(generation) {
                return;
            }
            let returned: std::collections::HashSet<MessageId> =
                read.data.iter().map(|message| message.id).collect();
            let kept: Vec<MessageId> = ids.into_iter().filter(|id| returned.contains(id)).collect();
            sync.write(|store| {
                store.set_reactions(
                    &kept,
                    read.included.reactions.unwrap_or_default(),
                    Some(since),
                )
            });
        });
    }
}
