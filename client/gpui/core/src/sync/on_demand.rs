//! Messages read one at a time, when a view needs one the store lacks: the message a reply
//! answers, outside the window read with it.

use super::Sync;
use super::reads::ingest_message_read;
use crate::net::Error;
use crate::store::Missing;
use aspen_client_api::operations::{self as ops, GetMessageQuery};
use aspen_client_api::{MessageInclude, ProblemCode};
use aspen_wire::MessageId;

impl Sync {
    /// Reads one message into the store when it is not there yet, with its author, files,
    /// poll, thread, reactions, links, and what plugins say of it. A message the caller may not
    /// read, or that is gone, is marked missing, which ends the wait of whoever shows it; any
    /// other failure is answered, and the view asks again when next it needs the message.
    pub async fn load_message(&self, message: MessageId) -> Result<(), Error> {
        if self.store().message(message).is_some() {
            return Ok(());
        }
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
                ingest_message_read(store, included, since);
                store.set_reactions(&[message], reactions, Some(since));
                store.set_annotations(&[message], annotations);
            })
        });
        Ok(())
    }
}
