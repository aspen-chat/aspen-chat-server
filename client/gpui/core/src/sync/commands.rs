//! Bots' commands, as the TypeScript client's `AspenSync` asks for them: invoking one in a
//! channel, and reading the list a bot publishes. The commands a channel offers are read into
//! the store by `load_commands` (`kept`), which the store drops when they may have changed.

use super::{Sent, Sync};
use crate::net::Error;
use aspen_client_api::operations::{self as ops, InvokeCommandAnswer};
use aspen_client_api::{Command, Invocation, InvocationRequest};
use aspen_wire::{ChannelId, UserId};

impl Sync {
    /// Sends a bot a command in `channel` (`invokeCommand`). The deployment checks its
    /// arguments and posts it there as the caller's message of kind `command`, which arrives as
    /// any other message does, by its event: the store keeps nothing of the answer, so the bot's
    /// reply, which may come first, and anything else the stream says of the message meanwhile
    /// stand as told. In a busy channel, or while files it names are still on their way, it holds
    /// it instead (`Sent::Held`), shown waiting until it is posted.
    pub async fn invoke_command(
        &self,
        channel: ChannelId,
        invocation: Invocation,
    ) -> Result<Sent, Error> {
        let Invocation {
            arguments,
            attachments,
            bot,
            name,
        } = invocation;
        let request = InvocationRequest {
            await_uploads: self.awaits_uploads(attachments.as_deref().unwrap_or_default()),
            arguments,
            attachments,
            bot,
            name,
        };
        match self
            .0
            .client
            .call(ops::invoke_command(&channel, &request))
            .await?
        {
            InvokeCommandAnswer::Status201(message) => Ok(Sent::Posted(Box::new(message))),
            InvokeCommandAnswer::Status202(held) => {
                self.write(|store| store.put_held_message(held.clone()));
                Ok(Sent::Held(held))
            }
        }
    }

    /// The commands `bot` publishes; none when it has published none.
    pub async fn read_bot_commands(&self, bot: UserId) -> Result<Vec<Command>, Error> {
        Ok(self
            .0
            .client
            .call(ops::read_bot_commands(&bot))
            .await?
            .commands)
    }
}
