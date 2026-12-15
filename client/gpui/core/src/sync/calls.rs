//! What calls ask of the deployment beside the call itself, which the call engine joins and
//! holds: declining a DM call that rings the caller, a moderator's server mute and removal of
//! someone in a call, and a community's standing server mutes, a page at a time or one person's.
//! Each change shows once its event arrives, as the TypeScript client's `AspenSync` has it; a
//! lifted mute is applied at once too.

use super::{LIST_PAGE, Sync};
use crate::net::Error;
use crate::store::PagedList;
use aspen_client_api::operations::{self as ops, ReadVoiceMutesQuery};
use aspen_client_api::{ProblemCode, VoiceParticipantModerationRequest};
use aspen_wire::message_enum::server_event::{ServerEvent, VoiceMuteEvent};
use aspen_wire::{ChannelId, CommunityId, UserId};

impl Sync {
    /// Declines the DM call ringing the caller: it stops ringing them on every device, which
    /// their ring's delete event tells.
    pub async fn decline_call(&self, channel: ChannelId) -> Result<(), Error> {
        self.0.client.call(ops::decline_call(&channel)).await
    }

    /// Server-mutes or unmutes someone in a channel's call, for a holder of Manage calls; their
    /// participant's update event, and the community's `voiceMute`, confirm it.
    pub async fn mute_voice_participant(
        &self,
        channel: ChannelId,
        user: UserId,
        muted: bool,
    ) -> Result<(), Error> {
        let request = VoiceParticipantModerationRequest { muted };
        self.0
            .client
            .call(ops::moderate_voice_participant(&channel, &user, &request))
            .await
            .map(drop)
    }

    /// Removes someone from a channel's call, for a holder of Manage calls; their participant's
    /// delete event confirms it.
    pub async fn kick_voice_participant(
        &self,
        channel: ChannelId,
        user: UserId,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::kick_voice_participant(&channel, &user))
            .await
    }

    /// Reads the first page of a community's standing server mutes into the store, for a holder
    /// of Manage calls, or, with `more`, the page after those held, by the cursor the last page
    /// gave; nothing when it gave none.
    pub async fn load_voice_mutes(&self, community: CommunityId, more: bool) -> Result<(), Error> {
        let cursor = if more {
            match self.store().list_cursor(PagedList::VoiceMutes(community)) {
                Some(cursor) => Some(cursor.to_owned()),
                None => return Ok(()),
            }
        } else {
            None
        };
        let query = ReadVoiceMutesQuery {
            cursor,
            limit: Some(LIST_PAGE),
        };
        let page = self
            .0
            .client
            .call(ops::read_voice_mutes(&community, &query))
            .await?;
        self.write(|store| {
            if more {
                store.append_voice_mutes(community, page.data, page.next_cursor);
            } else {
                store.replace_voice_mutes(community, page.data, page.next_cursor);
            }
        });
        Ok(())
    }

    /// Reads whether a moderator's mute of one person stands in a community, for a holder of
    /// Manage calls.
    pub async fn load_voice_mute(&self, community: CommunityId, user: UserId) -> Result<(), Error> {
        let muted = match self
            .0
            .client
            .call(ops::read_voice_mute(&community, &user))
            .await
        {
            Ok(_) => true,
            Err(error) if error.is(ProblemCode::NotFound) => false,
            Err(error) => return Err(error),
        };
        self.write(|store| store.set_voice_muted(community, user, muted));
        Ok(())
    }

    /// Lifts someone's server mute in a community; its deletion is applied at once.
    pub async fn lift_voice_mute(&self, community: CommunityId, user: UserId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::delete_voice_mute(&community, &user))
            .await?;
        self.write(|store| {
            store.apply_event(ServerEvent::VoiceMute(VoiceMuteEvent::Delete {
                community,
                user,
            }))
        });
        Ok(())
    }
}
