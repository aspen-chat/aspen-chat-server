//! What plugins ask of the deployment beyond their catalogue (`kept`): a community's use of each
//! plugin and turning one on, off, or configuring it there, what plugins say about a person,
//! pressing a card's button, and the dashboard's installed plugins.
//!
//! A community's use of a plugin is read only by holders of Manage plugins, and `communityPlugin`
//! events, which only they receive, keep it current; a write installs its answer at once, as the
//! TypeScript client's `AspenSync` does, and its event arrives after.

use super::Sync;
use super::kept::Load;
use crate::net::Error;
use crate::store::notes_people;
use aspen_client_api::operations as ops;
use aspen_client_api::{
    AdminPlugin, AdminPluginUpdateRequest, CommunityPluginEnableRequest, PluginOrderRequest,
};
use aspen_wire::message_enum::CommunityPlugin;
use aspen_wire::permissions::Permission;
use aspen_wire::{CommunityId, MessageId, UserId};
use futures::FutureExt;
use serde_json::{Map, Value};

impl Sync {
    /// Reads `community`'s use of each plugin, which takes Manage plugins, when it is not held.
    /// Several asks share a read.
    pub fn ensure_community_plugins(&self, community: CommunityId) -> Option<Load> {
        if self.store().community_plugins(community).is_some() {
            return None;
        }
        Some(self.read_once(
            community,
            |state| &mut state.community_plugin_loads,
            move |sync, generation| {
                async move {
                    let read = sync
                        .0
                        .client
                        .call(ops::list_community_plugins(&community))
                        .await?;
                    if sync.current(generation) {
                        sync.write(|store| store.set_community_plugins(community, read.data));
                    }
                    Ok(())
                }
                .boxed_local()
            },
        ))
    }

    /// Turns `plugin` on in `community`, with `settings` laid over any it had, bringing in its
    /// account holding `grant`; for a plugin that runs everywhere, brings its account in.
    pub async fn enable_community_plugin(
        &self,
        community: CommunityId,
        plugin: &str,
        settings: Map<String, Value>,
        grant: Vec<Permission>,
    ) -> Result<CommunityPlugin, Error> {
        let request = CommunityPluginEnableRequest {
            grant: Some(grant),
            settings,
        };
        let record = self
            .0
            .client
            .call(ops::enable_community_plugin(
                &community,
                &plugin.to_owned(),
                &request,
            ))
            .await?;
        self.write(|store| store.put_community_plugin(record.clone()));
        Ok(record)
    }

    /// Changes `plugin`'s settings in `community`, as a JSON Merge Patch over them: `null`
    /// restores a setting's default.
    pub async fn configure_community_plugin(
        &self,
        community: CommunityId,
        plugin: &str,
        patch: Map<String, Value>,
    ) -> Result<CommunityPlugin, Error> {
        let record = self
            .0
            .client
            .call(ops::configure_community_plugin(
                &community,
                &plugin.to_owned(),
                &Value::Object(patch),
            ))
            .await?;
        self.write(|store| store.put_community_plugin(record.clone()));
        Ok(record)
    }

    /// Turns `plugin` off in `community`, taking its account out; its settings are kept.
    pub async fn disable_community_plugin(
        &self,
        community: CommunityId,
        plugin: &str,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::disable_community_plugin(
                &community,
                &plugin.to_owned(),
            ))
            .await?;
        let held = self
            .store()
            .community_plugins(community)
            .and_then(|used| used.into_iter().find(|used| used.plugin == plugin).cloned());
        if let Some(mut held) = held {
            held.enabled = false;
            self.write(|store| store.put_community_plugin(held));
        }
        Ok(())
    }

    /// Reads what plugins say about `user`, each time a view of them opens: what changes while
    /// one is open, `userAnnotation` events keep current, but a plugin a community turns off
    /// takes its notes away without one. Nothing is read where the catalogue held, as its read
    /// named it, lists no plugin that may note people ([`notes_people`]), so none whose notes
    /// the read would answer.
    pub fn load_user_annotations(&self, user: UserId) -> Load {
        let none_note = self.0.state.borrow().plugin_revision.is_some()
            && !self.store().plugins().iter().any(notes_people);
        if none_note {
            return futures::future::ready(Ok(())).boxed_local().shared();
        }
        self.read_once(
            user,
            |state| &mut state.user_annotation_loads,
            move |sync, generation| {
                async move {
                    let read = sync
                        .0
                        .client
                        .call(ops::list_user_annotations(&user))
                        .await?;
                    if sync.current(generation) {
                        sync.write(|store| store.set_user_annotations(user, read.data));
                    }
                    Ok(())
                }
                .boxed_local()
            },
        )
    }

    /// Presses `button` of `message`'s card, which calls its plugin as the caller; answers
    /// whether the press worked. The answer is the plugin's to choose, so nothing more is read
    /// of it: the card's change arrives as the message's update.
    pub async fn press_card_button(&self, message: MessageId, button: &str) -> bool {
        self.0
            .client
            .press_card_button(message, button)
            .await
            .is_ok_and(|status| status < 400)
    }

    /// Every installed plugin, on or off, in the order they decide messages in, as the dashboard
    /// shows them. Takes View dashboard or Manage plugins.
    pub async fn admin_plugins(&self) -> Result<Vec<AdminPlugin>, Error> {
        Ok(self.0.client.call(ops::list_admin_plugins()).await?.data)
    }

    /// Turns an installed plugin on or off, chooses where it runs, or lays settings over its
    /// own. Takes Manage plugins.
    pub async fn update_admin_plugin(
        &self,
        plugin: &str,
        request: &AdminPluginUpdateRequest,
    ) -> Result<AdminPlugin, Error> {
        self.0
            .client
            .call(ops::update_admin_plugin(&plugin.to_owned(), request))
            .await
    }

    /// Puts the installed plugins in `order`, first to decide first. Takes Manage plugins.
    pub async fn order_plugins(&self, order: Vec<String>) -> Result<(), Error> {
        self.0
            .client
            .call(ops::order_plugins(&PluginOrderRequest { plugins: order }))
            .await
    }
}
