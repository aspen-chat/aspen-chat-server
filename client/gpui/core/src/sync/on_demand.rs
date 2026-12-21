//! Records read one at a time, when a view needs one the store lacks: the message a reply
//! answers, outside the window read with it, what links find, a file's record, an icon's.

use super::Sync;
use super::reads::ingest_message_read;
use crate::net::Error;
use crate::store::{Missing, REACTION_SUMMARY_USERS};
use aspen_client_api::operations::{self as ops, GetMessageQuery};
use aspen_client_api::{Included, MessageInclude, ProblemCode};
use aspen_wire::{AttachmentId, IconId, MessageId};

impl Sync {
    /// Reads one message into the store when it is not there yet, with its author, files,
    /// poll, thread, reactions, links, and what plugins say of it. A message the caller may not
    /// read, or that is gone, is marked missing, which ends the wait of whoever shows it; any
    /// other failure is answered, and the view asks again when next it needs the message.
    pub async fn load_message(&self, message: MessageId) -> Result<(), Error> {
        if self.store().message(message).is_some() {
            return Ok(());
        }
        self.read_message(message).await
    }

    /// Reads `message` into the store whether or not it is there, as [`Sync::load_message`]
    /// reads one it lacks.
    async fn read_message(&self, message: MessageId) -> Result<(), Error> {
        let generation = self.0.state.borrow().generation;
        let since = self.0.runtime.now_ms();
        let query = GetMessageQuery {
            include: Some(vec![
                MessageInclude::Authors,
                MessageInclude::Memberships,
                MessageInclude::Attachments,
                MessageInclude::Polls,
                MessageInclude::Threads,
                MessageInclude::Reactions,
                MessageInclude::Linked,
                MessageInclude::Warnings,
                MessageInclude::Annotations,
            ]),
        };
        let read = self.0.client.call(ops::get_message(&message, &query)).await;
        if !self.current(generation) {
            return Ok(());
        }
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                if error.is(ProblemCode::NotFound) || error.is(ProblemCode::Forbidden) {
                    self.write(|store| store.mark_missing(Missing::Message(message)));
                }
                return Err(error);
            }
        };
        let mut included = read.included;
        let reactions = included.reactions.take().unwrap_or_default();
        let annotations = included.message_annotations.take().unwrap_or_default();
        included
            .messages
            .get_or_insert_with(Vec::new)
            .push(read.data);
        self.write(|store| {
            store.batch(|store| {
                ingest_message_read(store, included, Some(since));
                store.set_reactions(&[message], reactions, Some(since));
                store.set_annotations(&[message], annotations);
            })
        });
        Ok(())
    }
}

impl Sync {
    /// Reads `message`'s reactions again when one of the few its summary of `emoji` names left
    /// while others who reacted go unnamed: who reacted next only the deployment knows
    /// (`AspenSync.reloadReactions`). A failed read leaves the summary naming fewer, logged.
    pub(super) fn name_next_reactor(&self, message: MessageId, emoji: &str) {
        let unnamed = self
            .store()
            .reactions(message)
            .and_then(|reactions| reactions.get(emoji))
            .is_some_and(|summary| {
                let count = usize::try_from(summary.count).unwrap_or(0);
                summary.users.len() < count.min(REACTION_SUMMARY_USERS)
            });
        if !unnamed {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            sync.committed().await;
            if !sync.current(generation) {
                return;
            }
            let since = sync.0.runtime.now_ms();
            let query = GetMessageQuery {
                include: Some(vec![MessageInclude::Reactions]),
            };
            let read = sync.0.client.call(ops::get_message(&message, &query)).await;
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(read) => {
                    let reactions = read.included.reactions.unwrap_or_default();
                    sync.write(|store| store.set_reactions(&[message], reactions, Some(since)));
                }
                Err(error) => {
                    log::warn!("reading the reactions of {message} again failed: {error}");
                }
            }
        });
    }
}

impl Sync {
    /// The deployment's wording of `message` for a notification (`included.notificationTexts`,
    /// `spec/push.md`): its text with its tags and emoji as names and each spoiler as a word for
    /// one, or what a message with no text records, in the reader's language. `None` from a
    /// deployment of a version that writes none. Read for a notification that will be shown
    /// alone, since each is a request of the user's on that deployment. The message's own event
    /// asks for it, before the message may be committed, so it is read again while the store
    /// holds the message ([`Sync::read_announced`]).
    pub async fn notification_text(&self, message: MessageId) -> Result<Option<String>, Error> {
        let query = GetMessageQuery {
            include: Some(vec![MessageInclude::NotificationTexts]),
        };
        let read = self
            .read_announced(
                |store| store.message(message).is_some(),
                async || self.0.client.call(ops::get_message(&message, &query)).await,
            )
            .await?;
        Ok(read
            .included
            .notification_texts
            .unwrap_or_default()
            .into_iter()
            .find(|text| text.message == message)
            .map(|text| text.text))
    }
}

impl Sync {
    /// Reads what the links in `message` find when the store lacks it, once at a time: for a
    /// message that arrived by event or was edited, whose links no read has brought
    /// (`AspenSync.loadLinks`). A link the read does not answer, or every link of a message gone
    /// or not the caller's to read, is marked missing, which a view shows as unavailable; any
    /// other failure passes, and the next view that needs the links asks again. The message is
    /// read again while the store holds it and the deployment finds none: the event that brought
    /// it may come before its commit ([`Sync::read_announced`]).
    pub fn ensure_links(&self, message: MessageId) {
        let wanted: Vec<MessageId> = {
            let store = self.store();
            let Some(linking) = store.message(message) else {
                return;
            };
            linking
                .linked_messages
                .iter()
                .copied()
                .filter(|id| {
                    store.linked_message(*id).is_none() && !store.missing(Missing::Link(*id))
                })
                .collect()
        };
        if wanted.is_empty() || !self.0.state.borrow_mut().link_loads.insert(message) {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            let since = sync.0.runtime.now_ms();
            let query = GetMessageQuery {
                include: Some(vec![
                    MessageInclude::Linked,
                    MessageInclude::Warnings,
                    MessageInclude::Authors,
                    MessageInclude::Memberships,
                    MessageInclude::Attachments,
                ]),
            };
            let read = sync
                .read_announced(
                    |store| store.message(message).is_some(),
                    async || sync.0.client.call(ops::get_message(&message, &query)).await,
                )
                .await;
            sync.0.state.borrow_mut().link_loads.remove(&message);
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(read) => sync.write(|store| {
                    store.batch(|store| {
                        ingest_message_read(store, read.included, Some(since));
                        for id in &wanted {
                            if store.linked_message(*id).is_none() {
                                store.mark_missing(Missing::Link(*id));
                            }
                        }
                    })
                }),
                Err(error)
                    if error.is(ProblemCode::NotFound) || error.is(ProblemCode::Forbidden) =>
                {
                    sync.write(|store| {
                        store.batch(|store| {
                            for id in &wanted {
                                store.mark_missing(Missing::Link(*id));
                            }
                        })
                    })
                }
                Err(error) => log::info!("reading the links of {} failed: {error}", message.0),
            }
        });
    }

    /// Fetches an attachment's record the store lacks, once: a message that arrives by event
    /// names its files by id alone. One the deployment says is not there is marked missing,
    /// which a view shows as unavailable; any other failure passes, and the next view that
    /// needs the record asks again. Whoever is not its uploader may read it only once a message
    /// holding it is committed, so it is read again while a message the store holds names it
    /// ([`Sync::read_announced`]).
    pub fn ensure_attachment(&self, attachment: AttachmentId) {
        {
            let store = self.store();
            if store.attachment(attachment).is_some()
                || store.missing(Missing::Attachment(attachment))
            {
                return;
            }
        }
        if !self
            .0
            .state
            .borrow_mut()
            .attachment_loads
            .insert(attachment)
        {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            let since = sync.0.runtime.now_ms();
            let read = sync
                .read_announced(
                    |store| store.names_attachment(attachment),
                    async || sync.0.client.call(ops::get_attachment(&attachment)).await,
                )
                .await;
            sync.0
                .state
                .borrow_mut()
                .attachment_loads
                .remove(&attachment);
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(record) => sync.write(|store| {
                    store.ingest(
                        Included {
                            attachments: Some(vec![record]),
                            ..Default::default()
                        },
                        Some(since),
                    )
                }),
                Err(error) if error.is(ProblemCode::NotFound) => {
                    sync.write(|store| store.mark_missing(Missing::Attachment(attachment)))
                }
                Err(error) => log::info!("reading attachment {} failed: {error}", attachment.0),
            }
        });
    }

    /// Fetches an icon's record the store lacks, once, for a custom emoji or anyone else that
    /// names it; as [`Sync::ensure_attachment`] for what fails.
    pub fn ensure_icon(&self, icon: IconId) {
        {
            let store = self.store();
            if store.icon(icon).is_some() || store.missing(Missing::Icon(icon)) {
                return;
            }
        }
        if !self.0.state.borrow_mut().icon_loads.insert(icon) {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            let read = sync.0.client.call(ops::get_icon(&icon)).await;
            sync.0.state.borrow_mut().icon_loads.remove(&icon);
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(record) => sync.write(|store| store.put_icon(record)),
                Err(error) if error.is(ProblemCode::NotFound) => {
                    sync.write(|store| store.mark_missing(Missing::Icon(icon)))
                }
                Err(error) => log::info!("reading icon {} failed: {error}", icon.0),
            }
        });
    }

    /// Takes a file off a message, as its author or a holder of Manage messages; the message's
    /// update event brings what is left. A moderator in a community or DM they are not in reads
    /// no event of it, so the message is read again instead (`#readsEventsOf`).
    pub async fn remove_attachment(
        &self,
        message: MessageId,
        attachment: AttachmentId,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::remove_attachment(&message, &attachment))
            .await?;
        let channel = self.store().message(message).map(|held| held.channel_id);
        if channel.is_some_and(|channel| !self.reads_events_in(channel)) {
            self.read_message(message).await?;
        }
        Ok(())
    }
}
