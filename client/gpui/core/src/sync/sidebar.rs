//! What the community rail and the channel list ask of the deployment: icons they draw,
//! arranging communities and channels, folding categories, and marking channels read or unread.

use super::Sync;
use crate::net::Error;
use crate::store::Missing;
use aspen_client_api::operations as ops;
use aspen_client_api::{ProblemCode, ReadPosition, ReadState, ReadStateUpdate, ReadStatesUpdate};
use aspen_wire::message_enum::request::{ChannelUpdateRequest, UserCommunityUpdateRequest};
use aspen_wire::message_enum::server_event::{ChannelEvent, ServerEvent};
use aspen_wire::{CategoryId, ChannelId, CommunityId, IconId, MessageId};
use std::future::Future;

/// The position just before `message`, so that `message` itself is unread.
fn position_before(message: MessageId) -> MessageId {
    MessageId(uuid::Uuid::from_u128(message.0.as_u128().saturating_sub(1)))
}

impl Sync {
    /// Fetches an icon record the store lacks, once, for a user or community that names it. One
    /// the deployment does not have is marked missing, which ends the wait of whoever draws it;
    /// any other failure is passing, and the next view that needs it asks again.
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
        let sync = self.clone();
        let generation = self.0.state.borrow().generation;
        self.spawn(async move {
            let read = sync.0.client.call(ops::get_icon(&icon)).await;
            sync.0.state.borrow_mut().icon_loads.remove(&icon);
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(found) => sync.write(|store| store.put_icon(found)),
                Err(error) if error.is(ProblemCode::NotFound) => {
                    sync.write(|store| store.mark_missing(Missing::Icon(icon)))
                }
                Err(error) => log::debug!("reading icon {} failed: {error}", icon.0),
            }
        });
    }

    /// Arranges the caller's communities on this deployment in `ordered`'s order. Each whose
    /// position changed is renumbered to it and patched; the store is arranged at once, so the
    /// membership update events that follow change nothing. One whose patch fails is put back
    /// where it was ([`Sync::patch_each`]).
    pub async fn reorder_communities(&self, ordered: &[CommunityId]) -> Result<(), Error> {
        let changed: Vec<(CommunityId, i32, i32)> = {
            let store = self.store();
            ordered
                .iter()
                .zip(0..)
                .filter_map(|(&id, index)| {
                    let was = store.community_order(id);
                    (was != index).then_some((id, index, was))
                })
                .collect()
        };
        self.write(|store| {
            for &(id, index, _) in &changed {
                store.set_community_order(id, index);
            }
        });
        self.patch_each(
            &changed,
            |&(id, index, _)| {
                let call = ops::update_membership(
                    &id,
                    &UserCommunityUpdateRequest {
                        sort_index: Some(Some(index)),
                        ..Default::default()
                    },
                );
                let client = self.0.client.clone();
                async move { client.call(call).await.map(drop) }
            },
            |&(id, index, was)| {
                self.write(|store| {
                    if store.community_order(id) == index {
                        store.set_community_order(id, was);
                    }
                });
            },
        )
        .await
    }

    /// Arranges the channels of one group, a category's or a community's top-level ones
    /// (`None`), in `ordered`'s order; a channel in it that belongs elsewhere moves into the
    /// group. Positions are sort indexes, so each group numbers its own and only the order
    /// within it means anything. Each channel whose index or category changed is patched; the
    /// store is arranged at once, so the channel update events that follow change nothing. One
    /// whose patch fails is put back where it was ([`Sync::patch_each`]).
    pub async fn arrange_channels(
        &self,
        ordered: &[ChannelId],
        parent_category: Option<CategoryId>,
    ) -> Result<(), Error> {
        struct Change {
            id: ChannelId,
            index: i32,
            moved: bool,
            was_index: i32,
            was_category: Option<CategoryId>,
        }
        let changed: Vec<Change> = {
            let store = self.store();
            ordered
                .iter()
                .zip(0..)
                .filter_map(|(&id, index)| {
                    let channel = store.channel(id)?;
                    let moved = channel.parent_category != parent_category;
                    (channel.sort_index != index || moved).then_some(Change {
                        id,
                        index,
                        moved,
                        was_index: channel.sort_index,
                        was_category: channel.parent_category,
                    })
                })
                .collect()
        };
        let placed = |id, index, category: Option<Option<CategoryId>>| {
            ServerEvent::Channel(ChannelEvent::Update {
                id,
                parent_category: category,
                name: None,
                sort_index: Some(index),
                reply_count: None,
                last_reply_at: None,
                recipients: None,
                mana_recharge: None,
                mana_max: None,
            })
        };
        self.write(|store| {
            store.batch(|store| {
                for change in &changed {
                    store.apply_event(placed(
                        change.id,
                        change.index,
                        change.moved.then_some(parent_category),
                    ));
                }
            })
        });
        self.patch_each(
            &changed,
            |change| {
                let call = ops::update_channel(
                    &change.id,
                    &ChannelUpdateRequest {
                        sort_index: Some(change.index),
                        parent_category: change.moved.then_some(parent_category),
                        ..Default::default()
                    },
                );
                let client = self.0.client.clone();
                async move { client.call(call).await.map(drop) }
            },
            |change| {
                self.write(|store| {
                    let arranged = store.channel(change.id).is_some_and(|channel| {
                        channel.sort_index == change.index
                            && channel.parent_category
                                == if change.moved {
                                    parent_category
                                } else {
                                    change.was_category
                                }
                    });
                    if arranged {
                        store.apply_event(placed(
                            change.id,
                            change.was_index,
                            change.moved.then_some(change.was_category),
                        ));
                    }
                });
            },
        )
        .await
    }

    /// Sends one patch for each of `changed`, records the store was already arranged for, and
    /// waits for them all. The deployment changed nothing for a patch that failed and sends no
    /// event of it, so `restore` puts each such record back where the store still holds what the
    /// arrangement wrote: the store then shows the deployment's order, and arranging again finds
    /// the difference to send. Answers the first failure once every patch has settled.
    async fn patch_each<T, F>(
        &self,
        changed: &[T],
        patch: impl Fn(&T) -> F,
        restore: impl Fn(&T),
    ) -> Result<(), Error>
    where
        F: Future<Output = Result<(), Error>>,
    {
        let results = futures::future::join_all(changed.iter().map(&patch)).await;
        let mut first = None;
        for (item, result) in changed.iter().zip(results) {
            if let Err(error) = result {
                restore(item);
                first.get_or_insert(error);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Folds a category away in the caller's channel list, or opens it, on every device of
    /// theirs. The store follows the event.
    pub async fn set_category_collapsed(
        &self,
        category: CategoryId,
        collapsed: bool,
    ) -> Result<(), Error> {
        if collapsed {
            self.0
                .client
                .call(ops::collapse_category(&category))
                .await?;
        } else {
            self.0.client.call(ops::expand_category(&category)).await?;
        }
        Ok(())
    }

    /// Folds away, or opens, every category of a community the caller may see, at once. The
    /// store follows the event.
    pub async fn set_all_categories_collapsed(
        &self,
        community: CommunityId,
        collapsed: bool,
    ) -> Result<(), Error> {
        if collapsed {
            self.0
                .client
                .call(ops::collapse_all_categories(&community))
                .await?;
        } else {
            self.0
                .client
                .call(ops::expand_all_categories(&community))
                .await?;
        }
        Ok(())
    }

    /// Marks a channel, DM, or thread unread from `message` on, a message of it by someone else,
    /// or, given none, from its newest message by someone else, which only the deployment knows.
    /// The store moves back at once when the message is named, and holds it unread
    /// (`RecordStore::unread_held`) so the list showing it does not mark it read again; the
    /// deployment's `channelMarkedUnread` then brings the state it counted. A read of it not yet
    /// reported is dropped, as it would undo the marking. A refusal releases the hold, reads
    /// the state back, and is answered.
    pub async fn mark_unread(
        &self,
        channel: ChannelId,
        message: Option<MessageId>,
    ) -> Result<(), Error> {
        self.0.state.borrow_mut().unreported.remove(&channel);
        let held = self.store().read_state(channel).cloned();
        match (message, &held) {
            (Some(message), _) => {
                let state = ReadState {
                    channel,
                    last_read: position_before(message),
                    last_message: Some(
                        held.as_ref()
                            .and_then(|held| held.last_message)
                            .map_or(message, |newest| newest.max(message)),
                    ),
                    mentions: held.as_ref().map_or(0, |held| held.mentions),
                };
                self.write(|store| store.mark_unread(state));
            }
            (None, Some(held)) => {
                let held = held.clone();
                self.write(|store| store.mark_unread(held));
            }
            (None, None) => {}
        }
        let update = match message {
            Some(message) => ReadStateUpdate {
                unread_from: Some(message),
                ..Default::default()
            },
            None => ReadStateUpdate {
                unread_newest: Some(true),
                ..Default::default()
            },
        };
        if let Err(error) = self
            .0
            .client
            .call(ops::put_read_state(&channel, &update))
            .await
        {
            self.write(|store| store.release_unread_hold(channel));
            // A thread's position is not among the read states a channel's read brings back.
            if held.is_some() {
                self.reload_read_state(channel);
            }
            return Err(error);
        }
        Ok(())
    }

    /// Marks each of `channels` that is unread read to its newest message: a category's from
    /// its menu. The store moves at once; the positions are reported together, as many to a
    /// request as the deployment takes.
    pub async fn mark_channels_read(&self, channels: &[ChannelId]) -> Result<(), Error> {
        let positions: Vec<ReadPosition> = {
            let store = self.store();
            channels
                .iter()
                .filter_map(|&channel| {
                    let newest = store.read_state(channel)?.last_message?;
                    store.unread(channel).then_some(ReadPosition {
                        channel,
                        last_read: newest,
                    })
                })
                .collect()
        };
        self.mark_many_read(positions).await
    }

    async fn mark_many_read(&self, positions: Vec<ReadPosition>) -> Result<(), Error> {
        let moved: Vec<ReadPosition> = self.write(|store| {
            store.batch(|store| {
                for position in &positions {
                    store.release_unread_hold(position.channel);
                }
                positions
                    .into_iter()
                    .filter(|position| {
                        let before = store.read_state(position.channel).map(|s| s.last_read);
                        store.set_last_read(position.channel, position.last_read);
                        before.is_some_and(|before| before < position.last_read)
                    })
                    .collect()
            })
        });
        let per_request = self.limits().await?.read_positions_per_request as usize;
        for group in moved.chunks(per_request.max(1)) {
            self.0
                .client
                .call(ops::put_read_states(&ReadStatesUpdate {
                    positions: group.to_vec(),
                }))
                .await?;
            for position in group {
                self.recount_tags(position.channel);
            }
        }
        Ok(())
    }
}
