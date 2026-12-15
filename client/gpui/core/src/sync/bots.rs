//! Bots the caller owns, as the TypeScript client's `AspenSync` asks for them: listing, making,
//! a new token, public or private, their profiles, offering one to someone else and taking one
//! offered, deleting, and adding one to a community. A bot's own update event reaches only those
//! who share a community with it, so each write that answers the bot puts the answer in the store.

use super::Sync;
use crate::net::Error;
use aspen_client_api::operations as ops;
use aspen_client_api::{
    BotAddRequest, BotCreateRequest, BotCreated, BotOwnerRequest, BotTransfer, BotUpdateRequest,
    Included, ProblemCode,
};
use aspen_wire::message_enum::User;
use aspen_wire::message_enum::request::UserUpdateRequest;
use aspen_wire::permissions::Permission;
use aspen_wire::{CommunityId, UserId};

impl Sync {
    fn put_users(&self, users: Vec<User>, since: Option<i64>) {
        self.write(|store| {
            store.ingest(
                Included {
                    users: Some(users),
                    ..Default::default()
                },
                since,
            )
        });
    }

    /// Reads the bots the caller owns. A bot held as theirs that the list lacks (given away, or
    /// deleted from another device) is read again: kept as it now is, or let go when it is gone.
    pub async fn load_bots(&self) -> Result<(), Error> {
        let since = self.0.runtime.now_ms();
        let owned = self.0.client.call(ops::list_bots()).await?.data;
        let stale: Vec<UserId> = {
            let store = self.store();
            store
                .owned_bots()
                .into_iter()
                .map(|bot| bot.id)
                .filter(|bot| !owned.iter().any(|owned| owned.id == *bot))
                .collect()
        };
        self.put_users(owned, Some(since));
        for bot in stale {
            let since = self.0.runtime.now_ms();
            match self.0.client.call(ops::get_user(&bot.0.to_string())).await {
                Ok(user) => self.put_users(vec![user], Some(since)),
                Err(error) if error.is(ProblemCode::NotFound) => {
                    self.write(|store| store.forget_user(bot))
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Makes a bot the caller owns ([`crate::bots::create_request`]). Answers the bot and its
    /// token, which the deployment shows only this once.
    pub async fn create_bot(&self, request: &BotCreateRequest) -> Result<BotCreated, Error> {
        let created = self.0.client.call(ops::create_bot(request)).await?;
        self.put_users(vec![created.bot.clone()], None);
        Ok(created)
    }

    /// Issues a new token for a bot the caller owns; the old one stops working.
    pub async fn rotate_bot_token(&self, bot: UserId) -> Result<String, Error> {
        Ok(self.0.client.call(ops::rotate_bot_token(&bot)).await?.token)
    }

    /// Makes a bot the caller owns public, so anyone allowed may add it, or private.
    pub async fn set_bot_public(&self, bot: UserId, public: bool) -> Result<(), Error> {
        let request = BotUpdateRequest {
            public: Some(public),
        };
        let user = self.0.client.call(ops::update_bot(&bot, &request)).await?;
        self.put_users(vec![user], None);
        Ok(())
    }

    /// Changes the profile of a bot the caller owns, as `update_profile` changes their own.
    pub async fn update_bot_profile(
        &self,
        bot: UserId,
        patch: &UserUpdateRequest,
    ) -> Result<(), Error> {
        let user = self
            .0
            .client
            .call(ops::update_user(&bot.0.to_string(), patch))
            .await?;
        self.put_users(vec![user], None);
        Ok(())
    }

    /// The offers of bots made to the caller or by them that still stand, the newest first.
    pub async fn load_bot_transfers(&self) -> Result<Vec<BotTransfer>, Error> {
        let transfers = self.0.client.call(ops::list_bot_transfers()).await?.data;
        self.put_users(
            transfers
                .iter()
                .map(|transfer| transfer.bot.clone())
                .collect(),
            None,
        );
        Ok(transfers)
    }

    /// Offers a bot the caller owns to someone else, who owns it once they accept; offering it
    /// again replaces the offer. Needs a recently verified sign-in (`reauthenticationRequired`).
    pub async fn offer_bot_transfer(
        &self,
        bot: UserId,
        owner: UserId,
    ) -> Result<BotTransfer, Error> {
        let request = BotOwnerRequest { owner };
        self.0
            .client
            .call(ops::offer_bot_transfer(&bot, &request))
            .await
    }

    /// Withdraws the offer of a bot the caller made, or declines one made to them.
    pub async fn end_bot_transfer(&self, bot: UserId) -> Result<(), Error> {
        self.0.client.call(ops::end_bot_transfer(&bot)).await
    }

    /// Accepts a bot offered to the caller: it becomes theirs, with a new token the deployment
    /// shows only this once, and the old token stops working.
    pub async fn accept_bot_transfer(&self, bot: UserId) -> Result<BotCreated, Error> {
        let accepted = self.0.client.call(ops::accept_bot_transfer(&bot)).await?;
        self.put_users(vec![accepted.bot.clone()], None);
        Ok(accepted)
    }

    /// Deletes a bot: the caller's own, or, with Manage deployment settings, one whose owner is
    /// gone.
    pub async fn delete_bot(&self, bot: UserId) -> Result<(), Error> {
        self.0.client.call(ops::delete_bot(&bot)).await?;
        self.write(|store| store.forget_user(bot));
        Ok(())
    }

    /// Adds a bot to a community, as its link offers, giving it `permissions` on a role of its
    /// own. The membership and the role arrive as the community's events.
    pub async fn add_bot(
        &self,
        community: CommunityId,
        bot: UserId,
        permissions: Vec<Permission>,
    ) -> Result<(), Error> {
        let request = BotAddRequest {
            permissions: Some(permissions),
        };
        self.0
            .client
            .call(ops::add_bot(&community, &bot, &request))
            .await?;
        Ok(())
    }
}
