//! What managing a community asks of the deployment: making, renaming, deleting, and arranging
//! its channels and categories, who may use them (overrides), the caller's own mutes and
//! notification levels, the community's own settings, its roles, its members' roles, and its
//! custom emoji.
//!
//! A write the caller's own events will tell of leaves the store to that event. A moderator of
//! the deployment acting in a community they are not in reads no events of it, so such a write
//! applies its change to the store itself (`reads_events_of`).

use super::Sync;
use crate::community_settings::{PresetPlan, names_keeping};
use crate::net::Error;
use aspen_client_api::operations as ops;
use aspen_client_api::{
    CategoryMuteRequest, ChannelMuteRequest, NotificationSettingRequest, OwnerRequest,
    RoleOrderRequest,
};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::request::{
    CategoryCreateRequest, CategoryOverrideCreateRequest, CategoryUpdateRequest,
    ChannelCreateRequest, ChannelOverrideCreateRequest, ChannelUpdateRequest,
    CommunityUpdateRequest, CustomEmojiCreateRequest, CustomEmojiUpdateRequest, RoleCreateRequest,
    RoleUpdateRequest,
};
use aspen_wire::message_enum::server_event::{
    CategoryEvent, ChannelEvent, ChannelOverrideEvent, CommunityEvent, CustomEmojiEvent, RoleEvent,
    ServerEvent, UserCommunityEvent,
};
use aspen_wire::message_enum::{Category, Channel, ChannelOverride, Community, CustomEmoji, Role};
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::permissions::{Override, Permissions, to_names};
use aspen_wire::role::RoleOverride;
use aspen_wire::{CategoryId, ChannelId, CommunityId, CustomEmojiId, RoleId, UserId};

/// Whose overrides a write sets: a channel's or a category's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverrideTarget {
    Channel(ChannelId),
    Category(CategoryId),
}

impl Sync {
    /// Whether the event stream brings what happens in `community`: it does for one the caller
    /// belongs to. A deployment moderator acting in one they are not in reads no events of it.
    pub(super) fn reads_events_of(&self, community: Option<CommunityId>) -> bool {
        community.is_some_and(|community| self.store().is_member(community))
    }

    /// Whether the event stream brings what happens in `channel`: a community's channel by its
    /// community ([`Sync::reads_events_of`]), a DM by whether the caller is one of its people.
    /// A channel the store does not hold is read as one whose events do not come.
    pub(super) fn reads_events_in(&self, channel: ChannelId) -> bool {
        let (community, in_dm) = {
            let store = self.store();
            let Some(held) = store.channel(channel) else {
                return false;
            };
            let in_dm = store
                .my_user_id()
                .is_some_and(|me| held.recipients.contains(&me));
            (held.community, in_dm)
        };
        match community {
            Some(_) => self.reads_events_of(community),
            None => in_dm,
        }
    }

    /// Makes a channel at the end of its community's order, filed under `parent_category` when
    /// given and starting with `overrides`. It is kept at once, and its overrides applied as
    /// their events would be, so a channel its maker has shut themselves out of leaves the store
    /// again at once, whichever of the answer and the events comes first.
    pub async fn create_channel(
        &self,
        community: CommunityId,
        name: String,
        ty: ChannelType,
        parent_category: Option<CategoryId>,
        overrides: Vec<Override>,
        plugin_type: Option<String>,
    ) -> Result<Channel, Error> {
        let sort_index = self
            .store()
            .channels(community)
            .iter()
            .map(|channel| channel.sort_index + 1)
            .max()
            .unwrap_or(0);
        let request = ChannelCreateRequest {
            community: Some(community),
            name,
            ty,
            parent_category,
            sort_index,
            overrides: (!overrides.is_empty()).then(|| {
                overrides
                    .iter()
                    .map(|o| RoleOverride {
                        role: o.role,
                        allow: to_names(o.allow),
                        deny: to_names(o.deny),
                    })
                    .collect()
            }),
            plugin_type,
            mana_recharge: None,
            mana_max: None,
        };
        let channel = self.0.client.call(ops::create_channel(&request)).await?;
        self.write(|store| {
            store.batch(|store| {
                store.apply_event(ServerEvent::Channel(ChannelEvent::Create(channel.clone())));
                for o in &overrides {
                    store.apply_event(ServerEvent::ChannelOverride(ChannelOverrideEvent::Create(
                        ChannelOverride {
                            channel: channel.id,
                            role: o.role,
                            allow: to_names(o.allow),
                            deny: to_names(o.deny),
                        },
                    )));
                }
            })
        });
        Ok(channel)
    }

    pub async fn rename_channel(&self, channel: ChannelId, name: String) -> Result<(), Error> {
        let request = ChannelUpdateRequest {
            name: Some(name.clone()),
            ..Default::default()
        };
        let updated = self
            .0
            .client
            .call(ops::update_channel(&channel, &request))
            .await?;
        if !self.reads_events_of(updated.community) {
            self.write(|store| {
                store.apply_event(ServerEvent::Channel(ChannelEvent::Update {
                    id: channel,
                    parent_category: None,
                    name: Some(updated.name),
                    sort_index: None,
                    reply_count: None,
                    last_reply_at: None,
                    recipients: None,
                    mana_recharge: None,
                    mana_max: None,
                }))
            });
        }
        Ok(())
    }

    /// Sets a community channel's mana (`ChannelManaDialog`): how much it recharges a second
    /// and how much it holds, each `None` to follow the deployment's.
    pub async fn set_channel_mana(
        &self,
        channel: ChannelId,
        recharge: Option<u32>,
        max: Option<u32>,
    ) -> Result<(), Error> {
        let request = ChannelUpdateRequest {
            mana_recharge: Some(recharge),
            mana_max: Some(max),
            ..Default::default()
        };
        let updated = self
            .0
            .client
            .call(ops::update_channel(&channel, &request))
            .await?;
        if !self.reads_events_of(updated.community) {
            self.write(|store| {
                store.apply_event(ServerEvent::Channel(ChannelEvent::Update {
                    id: channel,
                    parent_category: None,
                    name: None,
                    sort_index: None,
                    reply_count: None,
                    last_reply_at: None,
                    recipients: None,
                    mana_recharge: Some(updated.mana_recharge),
                    mana_max: Some(updated.mana_max),
                }))
            });
        }
        Ok(())
    }

    pub async fn delete_channel(&self, channel: ChannelId) -> Result<(), Error> {
        let community = self
            .store()
            .channel(channel)
            .and_then(|held| held.community);
        self.0.client.call(ops::delete_channel(&channel)).await?;
        if !self.reads_events_of(community) {
            self.write(|store| {
                store.apply_event(ServerEvent::Channel(ChannelEvent::Delete { id: channel }))
            });
        }
        Ok(())
    }

    /// Makes a category at the end of its community's order. It is kept at once; its event then
    /// changes nothing.
    pub async fn create_category(
        &self,
        community: CommunityId,
        name: String,
    ) -> Result<Category, Error> {
        let sort_index = self
            .store()
            .categories(community)
            .iter()
            .map(|category| category.sort_index + 1)
            .max()
            .unwrap_or(0);
        let request = CategoryCreateRequest { name, sort_index };
        let category = self
            .0
            .client
            .call(ops::create_category(&community, &request))
            .await?;
        self.write(|store| {
            store.apply_event(ServerEvent::Category(CategoryEvent::Create(
                category.clone(),
            )))
        });
        Ok(category)
    }

    pub async fn rename_category(&self, category: CategoryId, name: String) -> Result<(), Error> {
        let request = CategoryUpdateRequest {
            name: Some(name),
            ..Default::default()
        };
        self.0
            .client
            .call(ops::update_category(&category, &request))
            .await?;
        Ok(())
    }

    /// Deletes a category. Its channels stay, at the top level, as the server's events say.
    pub async fn delete_category(&self, category: CategoryId) -> Result<(), Error> {
        self.0.client.call(ops::delete_category(&category)).await?;
        Ok(())
    }

    /// Arranges a community's categories in `ordered`'s order. Each whose position changed is
    /// renumbered and patched; the store is arranged at once, so the events that follow change
    /// nothing, and one whose patch fails is put back where it was.
    pub async fn arrange_categories(&self, ordered: &[CategoryId]) -> Result<(), Error> {
        let changed: Vec<(CategoryId, i32, i32)> = {
            let store = self.store();
            ordered
                .iter()
                .zip(0..)
                .filter_map(|(&id, index)| {
                    let was = store.category(id)?.sort_index;
                    (was != index).then_some((id, index, was))
                })
                .collect()
        };
        let placed = |id, index| {
            ServerEvent::Category(CategoryEvent::Update {
                id,
                name: None,
                sort_index: Some(index),
            })
        };
        self.write(|store| {
            store.batch(|store| {
                for &(id, index, _) in &changed {
                    store.apply_event(placed(id, index));
                }
            })
        });
        self.patch_each(
            &changed,
            |&(id, index, _)| {
                let call = ops::update_category(
                    &id,
                    &CategoryUpdateRequest {
                        sort_index: Some(index),
                        ..Default::default()
                    },
                );
                let client = self.0.client.clone();
                async move { client.call(call).await.map(drop) }
            },
            |&(id, index, was)| {
                self.write(|store| {
                    if store
                        .category(id)
                        .is_some_and(|held| held.sort_index == index)
                    {
                        store.apply_event(placed(id, was));
                    }
                });
            },
        )
        .await
    }

    /// Mutes a channel or DM for `seconds`, or with `None` until unmuted. The store follows the
    /// event, which every device of the caller's reads.
    pub async fn mute_channel(
        &self,
        channel: ChannelId,
        seconds: Option<i32>,
    ) -> Result<(), Error> {
        let request = ChannelMuteRequest {
            duration_seconds: seconds,
            muted: None,
        };
        self.0
            .client
            .call(ops::mute_channel(&channel, &request))
            .await?;
        Ok(())
    }

    /// Keeps a channel unmuted while its category is muted.
    pub async fn keep_channel_unmuted(&self, channel: ChannelId) -> Result<(), Error> {
        let request = ChannelMuteRequest {
            duration_seconds: None,
            muted: Some(false),
        };
        self.0
            .client
            .call(ops::mute_channel(&channel, &request))
            .await?;
        Ok(())
    }

    /// Removes a channel's own setting, so it follows its category.
    pub async fn unmute_channel(&self, channel: ChannelId) -> Result<(), Error> {
        self.0.client.call(ops::unmute_channel(&channel)).await?;
        Ok(())
    }

    pub async fn mute_category(
        &self,
        category: CategoryId,
        seconds: Option<i32>,
    ) -> Result<(), Error> {
        let request = CategoryMuteRequest {
            duration_seconds: seconds,
        };
        self.0
            .client
            .call(ops::mute_category(&category, &request))
            .await?;
        Ok(())
    }

    pub async fn unmute_category(&self, category: CategoryId) -> Result<(), Error> {
        self.0.client.call(ops::unmute_category(&category)).await?;
        Ok(())
    }

    /// Sets how much of a channel the caller is told of, or with `None` returns it to what its
    /// category or community says. The store follows at once; the event that follows changes
    /// nothing more.
    pub async fn set_channel_notifications(
        &self,
        channel: ChannelId,
        level: Option<NotificationLevel>,
    ) -> Result<(), Error> {
        match level {
            Some(level) => {
                self.0
                    .client
                    .call(ops::set_channel_notifications(
                        &channel,
                        &NotificationSettingRequest { level },
                    ))
                    .await?;
            }
            None => {
                self.0
                    .client
                    .call(ops::reset_channel_notifications(&channel))
                    .await?;
            }
        }
        self.write(|store| {
            store.apply_event(ServerEvent::NotificationSettingChanged {
                community: None,
                category: None,
                channel: Some(channel),
                level,
            })
        });
        Ok(())
    }

    /// Sets how much of a category's channels without a level of their own the caller is told
    /// of, or with `None` returns them to the community's. The store follows at once.
    pub async fn set_category_notifications(
        &self,
        category: CategoryId,
        level: Option<NotificationLevel>,
    ) -> Result<(), Error> {
        match level {
            Some(level) => {
                self.0
                    .client
                    .call(ops::set_category_notifications(
                        &category,
                        &NotificationSettingRequest { level },
                    ))
                    .await?;
            }
            None => {
                self.0
                    .client
                    .call(ops::reset_category_notifications(&category))
                    .await?;
            }
        }
        self.write(|store| {
            store.apply_event(ServerEvent::NotificationSettingChanged {
                community: None,
                category: Some(category),
                channel: None,
                level,
            })
        });
        Ok(())
    }

    /// Sets how much of a community's channels without a level of their own or their
    /// category's the caller is told of (`setCommunityNotifications`), or with `None` returns
    /// them to the community's default, which follows its size. The store follows at once.
    pub async fn set_community_notifications(
        &self,
        community: CommunityId,
        level: Option<NotificationLevel>,
    ) -> Result<(), Error> {
        match level {
            Some(level) => {
                self.0
                    .client
                    .call(ops::set_community_notifications(
                        &community,
                        &NotificationSettingRequest { level },
                    ))
                    .await?;
            }
            None => {
                self.0
                    .client
                    .call(ops::reset_community_notifications(&community))
                    .await?;
            }
        }
        self.write(|store| {
            store.apply_event(ServerEvent::NotificationSettingChanged {
                community: Some(community),
                category: None,
                channel: None,
                level,
            })
        });
        Ok(())
    }

    /// Sets a role's override of a channel or category, or with `None` clears it; whatever is
    /// neither allowed nor denied is inherited. The permissions the held override names that
    /// this build does not know stay as they were (`names_keeping`). The store follows the event.
    pub async fn set_override(
        &self,
        target: OverrideTarget,
        role: RoleId,
        set: Option<(Permissions, Permissions)>,
    ) -> Result<(), Error> {
        match (target, set) {
            (OverrideTarget::Channel(channel), Some((allow, deny))) => {
                let (held_allow, held_deny) = self
                    .store()
                    .channel_overrides(channel)
                    .into_iter()
                    .find(|o| o.role == role)
                    .map(|o| (o.allow.clone(), o.deny.clone()))
                    .unwrap_or_default();
                let request = ChannelOverrideCreateRequest {
                    allow: names_keeping(allow, &held_allow),
                    deny: names_keeping(deny, &held_deny),
                };
                self.0
                    .client
                    .call(ops::set_channel_override(&channel, &role, &request))
                    .await
                    .map(drop)
            }
            (OverrideTarget::Channel(channel), None) => {
                self.0
                    .client
                    .call(ops::clear_channel_override(&channel, &role))
                    .await
            }
            (OverrideTarget::Category(category), Some((allow, deny))) => {
                let (held_allow, held_deny) = self
                    .store()
                    .category_overrides(category)
                    .into_iter()
                    .find(|o| o.role == role)
                    .map(|o| (o.allow.clone(), o.deny.clone()))
                    .unwrap_or_default();
                let request = CategoryOverrideCreateRequest {
                    allow: names_keeping(allow, &held_allow),
                    deny: names_keeping(deny, &held_deny),
                };
                self.0
                    .client
                    .call(ops::set_category_override(&category, &role, &request))
                    .await
                    .map(drop)
            }
            (OverrideTarget::Category(category), None) => {
                self.0
                    .client
                    .call(ops::clear_category_override(&category, &role))
                    .await
            }
        }
    }

    /// Applies a preset's plan in its order: its overrides set, the roles it lets in before
    /// everyone else is shut out, and then those it does not hold cleared. The first refusal
    /// stops it, leaving what was set.
    pub async fn apply_preset(
        &self,
        target: OverrideTarget,
        plan: PresetPlan,
    ) -> Result<(), Error> {
        for Override { role, allow, deny } in plan.set {
            self.set_override(target, role, Some((allow, deny))).await?;
        }
        for role in plan.clear {
            self.set_override(target, role, None).await?;
        }
        Ok(())
    }

    /// Changes a community's own settings (its name, icon, default channel, join messages).
    /// The store follows the event, or at once where the caller reads none of it.
    pub async fn update_community(
        &self,
        community: CommunityId,
        request: CommunityUpdateRequest,
    ) -> Result<Community, Error> {
        let updated = self
            .0
            .client
            .call(ops::update_community(&community, &request))
            .await?;
        if !self.reads_events_of(Some(community)) {
            let held = updated.clone();
            self.write(|store| {
                store.apply_event(ServerEvent::Community(CommunityEvent::Create(held)))
            });
        }
        Ok(updated)
    }

    /// Leaves a community, which drops it from the caller's list at once.
    pub async fn leave_community(&self, community: CommunityId) -> Result<(), Error> {
        self.0.client.call(ops::leave_community(&community)).await?;
        let me = self.store().my_user_id();
        if let Some(user) = me {
            self.write(|store| {
                store.apply_event(ServerEvent::UserCommunity(UserCommunityEvent::Delete {
                    community,
                    user,
                }))
            });
        }
        Ok(())
    }

    /// Deletes a community, which its owner or a deployment moderator may.
    pub async fn delete_community(&self, community: CommunityId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::delete_community(&community))
            .await?;
        if !self.reads_events_of(Some(community)) {
            self.write(|store| {
                store.apply_event(ServerEvent::Community(CommunityEvent::Delete {
                    id: community,
                }))
            });
        }
        Ok(())
    }

    /// Hands the community to another member; only its owner may. The store follows the event.
    pub async fn transfer_ownership(
        &self,
        community: CommunityId,
        user: UserId,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::transfer_ownership(&community, &OwnerRequest { user }))
            .await?;
        Ok(())
    }

    /// Makes a role, just above everyone's. It is kept at once, so it can be edited before its
    /// event arrives; the event then changes nothing.
    pub async fn create_role(
        &self,
        community: CommunityId,
        name: String,
        permissions: Permissions,
    ) -> Result<Role, Error> {
        let request = RoleCreateRequest {
            name,
            permissions: to_names(permissions),
            hue: None,
            hoist: false,
        };
        let role = self
            .0
            .client
            .call(ops::create_role(&community, &request))
            .await?;
        if self.store().role(role.id).is_none() {
            self.write(|store| {
                store.apply_event(ServerEvent::Role(RoleEvent::Create(role.clone())))
            });
        }
        Ok(role)
    }

    /// Changes a role's name, permissions, colour, or whether it is shown apart. The store
    /// follows the event.
    pub async fn update_role(&self, role: RoleId, request: RoleUpdateRequest) -> Result<(), Error> {
        self.0
            .client
            .call(ops::update_role(&role, &request))
            .await?;
        Ok(())
    }

    pub async fn delete_role(&self, role: RoleId) -> Result<(), Error> {
        self.0.client.call(ops::delete_role(&role)).await?;
        Ok(())
    }

    /// Adds a custom emoji to a community: the picture, already prepared within the deployment's
    /// limits, is uploaded as an icon, then named. The store holds the emoji on return, ahead of
    /// its event.
    pub async fn create_custom_emoji(
        &self,
        community: CommunityId,
        name: String,
        picture: Vec<u8>,
        mime_type: &str,
    ) -> Result<CustomEmoji, Error> {
        let icon = self.upload_icon(picture, mime_type).await?;
        let request = CustomEmojiCreateRequest {
            name,
            icon: icon.id,
        };
        let emoji = self
            .0
            .client
            .call(ops::create_emoji(&community, &request))
            .await?;
        if self.store().custom_emoji_by_id(emoji.id).is_none() {
            self.write(|store| {
                store.apply_event(ServerEvent::CustomEmoji(CustomEmojiEvent::Create(
                    emoji.clone(),
                )))
            });
        }
        Ok(emoji)
    }

    /// Renames a custom emoji. The store follows the event.
    pub async fn rename_custom_emoji(
        &self,
        emoji: CustomEmojiId,
        name: String,
    ) -> Result<(), Error> {
        let request = CustomEmojiUpdateRequest { name: Some(name) };
        self.0
            .client
            .call(ops::update_emoji(&emoji, &request))
            .await?;
        Ok(())
    }

    /// Removes a custom emoji, and with it every reaction made of it. The store follows the
    /// event.
    pub async fn delete_custom_emoji(&self, emoji: CustomEmojiId) -> Result<(), Error> {
        self.0.client.call(ops::delete_emoji(&emoji)).await?;
        Ok(())
    }

    /// Orders a community's roles, lowest first, everyone's left out. The store follows the
    /// events.
    pub async fn reorder_roles(
        &self,
        community: CommunityId,
        roles: Vec<RoleId>,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::reorder_roles(&community, &RoleOrderRequest { roles }))
            .await?;
        Ok(())
    }

    /// Gives a member a role, or with `held` false takes it away. The store follows the event.
    pub async fn set_member_role(
        &self,
        community: CommunityId,
        user: UserId,
        role: RoleId,
        held: bool,
    ) -> Result<(), Error> {
        if held {
            self.0
                .client
                .call(ops::add_member_role(&community, &user, &role))
                .await?;
        } else {
            self.0
                .client
                .call(ops::remove_member_role(&community, &user, &role))
                .await?;
        }
        Ok(())
    }

    /// Removes someone from a community; they may come back with an invite.
    pub async fn remove_member(&self, community: CommunityId, user: UserId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::remove_member(&community, &user))
            .await?;
        Ok(())
    }

    /// Clears a member's nickname: anyone's own, or, with Manage nicknames, that of someone
    /// ranked below the caller. The store follows the membership's event.
    pub async fn clear_nickname(&self, community: CommunityId, user: UserId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::clear_nickname(&community, &user.0.to_string()))
            .await?;
        Ok(())
    }
}
