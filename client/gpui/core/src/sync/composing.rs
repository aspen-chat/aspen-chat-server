//! What the message box asks of the deployment beyond sending: posting a held message again,
//! finding members to tag, and who spent a busy channel's mana.

use super::{Echoed, Edited, Reply, Sent, Sync};
use crate::net::Error;
use crate::store::HeldEntry;
use aspen_client_api::operations::{
    self as ops, CreateMessageAnswer, ListCommunityMembersQuery, ListManaSendersQuery,
};
use aspen_client_api::{Included, ManaSender, ManaSenderInclude};
use aspen_wire::held::HeldKind;
use aspen_wire::message_enum::User;
use aspen_wire::message_enum::request::MessageCreateRequest;
use aspen_wire::{ChannelId, CommunityId, HeldMessageId};

/// How many members one search for a tag reads (`MEMBER_SEARCH_PAGE`).
pub const MEMBER_SEARCH_PAGE: i64 = 20;

/// Whether a held message the deployment dropped can be sent again from what its record keeps
/// (`canSendHeldAgain`): a message, a first reply whose thread went with it among them, which
/// makes the thread anew, and an edit or an echo, which are asked for again. A command's or
/// poll's request is not kept whole, so those are only let go.
pub fn can_send_held_again(entry: &HeldEntry) -> bool {
    match entry.message.kind {
        HeldKind::Message | HeldKind::Edit | HeldKind::Echo => true,
        // What a newer deployment holds that this build cannot read, it cannot send again.
        HeldKind::Command | HeldKind::Poll | HeldKind::Unrecognized => false,
    }
}

impl Sync {
    /// Posts `request` to `channel`, keeping what the deployment answers: the message posted,
    /// or held until what it waits for (its files, the channel's mana) comes.
    pub(super) async fn post_message(
        &self,
        channel: ChannelId,
        request: &MessageCreateRequest,
    ) -> Result<Sent, Error> {
        match self
            .0
            .client
            .call(ops::create_message(&channel, request))
            .await?
        {
            CreateMessageAnswer::Status201(message) => {
                self.write(|store| store.add_message(message.clone()));
                Ok(Sent::Posted(Box::new(message)))
            }
            // Shown at the foot of the channel until it is posted; its events settle it.
            CreateMessageAnswer::Status202(held) => {
                self.write(|store| store.put_held_message(held.clone()));
                Ok(Sent::Held(held))
            }
        }
    }

    /// Sends one of the caller's dropped held messages again, as it was first sent, and lets
    /// the dropped one go once the deployment has it (`sendHeldAgain`): a first reply whose
    /// thread went with it makes the thread anew, and an edit or an echo is asked for again.
    /// `None` when the store no longer holds it, for an edit or an echo, which post nothing new,
    /// and for one `can_send_held_again` refuses, which is left as it was.
    pub async fn send_held_again(&self, held: HeldMessageId) -> Result<Option<Sent>, Error> {
        let Some(entry) = self.store().held_message(held).cloned() else {
            return Ok(None);
        };
        let message = entry.message;
        let sent = match message.kind {
            HeldKind::Message => Some(match entry.starts_thread_of {
                None => {
                    let reply = message.reply_to.map(|to| Reply {
                        to,
                        tag: message.tag_replied,
                    });
                    let request = self.message_request(
                        message.content,
                        message.attachments,
                        reply,
                        message.echo_to_parent,
                    );
                    self.post_message(message.channel_id, &request).await?
                }
                Some(starter) => {
                    self.reply_in_thread(
                        starter,
                        message.content,
                        message.attachments,
                        message.echo_to_parent,
                    )
                    .await?
                }
            }),
            HeldKind::Edit => {
                if let Some(target) = message.target {
                    match self.edit_message(target, message.content).await? {
                        Edited::Edited(_) | Edited::Held(_) => {}
                    }
                }
                None
            }
            HeldKind::Echo => {
                if let Some(target) = message.target {
                    match self.echo_reply(target).await? {
                        Echoed::Echoed(_) | Echoed::Held(_) => {}
                    }
                }
                None
            }
            HeldKind::Command | HeldKind::Poll | HeldKind::Unrecognized => return Ok(None),
        };
        self.write(|store| store.forget_held_message(held));
        Ok(sent)
    }

    /// Lets one of the caller's dropped held messages go without sending it; the deployment
    /// keeps nothing of one it dropped.
    pub fn discard_held(&self, held: HeldMessageId) {
        self.write(|store| store.forget_held_message(held));
    }

    /// Members of `community` whose names contain `name`, the first page of a search by name,
    /// kept in the store with their memberships. Refused where the caller may not search the
    /// community (an ordinary member of a large one), which the caller tells by the error.
    pub async fn search_members(
        &self,
        community: CommunityId,
        name: &str,
    ) -> Result<Vec<User>, Error> {
        let since = self.0.runtime.now_ms();
        let query = ListCommunityMembersQuery {
            filter_name: Some(name.to_owned()),
            cursor: None,
            limit: Some(MEMBER_SEARCH_PAGE),
        };
        let mut page = self
            .0
            .client
            .call(ops::list_community_members(&community, &query))
            .await?;
        let memberships = page.included.user_communities.take().unwrap_or_default();
        self.write(|store| {
            store.batch(|store| {
                store.ingest(
                    Included {
                        users: Some(page.data.clone()),
                        ..Default::default()
                    },
                    Some(since),
                );
                store.note_memberships(memberships, Some(since));
            })
        });
        Ok(page.data)
    }

    /// Who spent most of `channel`'s mana in the past hour, the most first, their records kept
    /// in the store. The deployment reads it afresh at most every five seconds.
    pub async fn top_mana_senders(&self, channel: ChannelId) -> Result<Vec<ManaSender>, Error> {
        let since = self.0.runtime.now_ms();
        let query = ListManaSendersQuery {
            include: Some(vec![ManaSenderInclude::Users]),
        };
        let read = self
            .0
            .client
            .call(ops::list_mana_senders(&channel, &query))
            .await?;
        self.write(|store| store.ingest(read.included, Some(since)));
        Ok(read.data)
    }
}
