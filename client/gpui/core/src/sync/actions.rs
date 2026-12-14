//! What the caller does to a message already posted: rewriting it and deleting it. Replying is
//! sending (`Sync::send_message` with a `Reply`).

use super::Sync;
use crate::net::Error;
use aspen_client_api::HeldMessage;
use aspen_client_api::operations::{self as ops, UpdateMessageAnswer};
use aspen_wire::MessageId;
use aspen_wire::message_enum::Message;
use aspen_wire::message_enum::request::MessageUpdateRequest;
use aspen_wire::message_enum::server_event::{MessageEvent, ServerEvent};

/// What became of an edit.
#[derive(Debug, Clone)]
pub enum Edited {
    /// The message as rewritten. Its `update` event is what changes the message held, as for
    /// every other reader.
    Edited(Box<Message>),
    /// The new text waits for the channel's mana; the message keeps its old text until then.
    Held(HeldMessage),
}

impl Sync {
    /// Rewrites one of the caller's messages to `content`.
    pub async fn edit_message(&self, message: MessageId, content: String) -> Result<Edited, Error> {
        let request = MessageUpdateRequest {
            content: Some(content),
        };
        match self
            .0
            .client
            .call(ops::update_message(&message, &request))
            .await?
        {
            UpdateMessageAnswer::Status200(message) => Ok(Edited::Edited(Box::new(message))),
            UpdateMessageAnswer::Status202(held) => {
                self.write(|store| store.put_held_message(held.clone()));
                Ok(Edited::Held(held))
            }
        }
    }

    /// Deletes a message, dropping it from the store at once; its `delete` event then changes
    /// nothing.
    pub async fn delete_message(&self, message: MessageId) -> Result<(), Error> {
        self.0.client.call(ops::delete_message(&message)).await?;
        self.write(|store| {
            store.apply_event(ServerEvent::Message(MessageEvent::Delete { id: message }))
        });
        Ok(())
    }
}
