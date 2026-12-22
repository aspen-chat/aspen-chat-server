//! The plugins the deployment runs, what they say about messages and people, each community's
//! use of them, and the commands bots offer in each channel.

use super::RecordStore;
use super::topic::Topic;
use aspen_client_api::{BotCommands, PluginChannelType, PluginInfo};
use aspen_wire::message_enum::server_event::{
    CategoryEvent, ChannelEvent, CommunityPluginEvent, MessageAnnotationEvent, ServerEvent,
    UserAnnotationEvent, UserCommunityEvent,
};
use aspen_wire::message_enum::{CommunityPlugin, MessageAnnotation, UserAnnotation};
use aspen_wire::{AnnotationId, ChannelId, CommunityId, MessageId, UserId};
use indexmap::IndexMap;

/// Whether an event may change which commands a channel offers.
pub(super) enum CommandsChange {
    No,
    Yes,
    /// A membership's roles, which matter when the member is a bot, as known once the event is
    /// applied.
    IfBot(UserId),
}

impl CommandsChange {
    /// Which bots can see a channel follows memberships, roles, and overrides, which the server
    /// resolves; a change to any of them is rare enough that reading the commands again beats
    /// resolving it here.
    pub(super) fn of(event: &ServerEvent) -> CommandsChange {
        match event {
            ServerEvent::BotCommandsChanged { .. }
            | ServerEvent::Role(_)
            | ServerEvent::ChannelOverride(_)
            | ServerEvent::CategoryOverride(_) => CommandsChange::Yes,
            ServerEvent::UserCommunity(membership) => match membership {
                UserCommunityEvent::Update { roles: None, .. } => CommandsChange::No,
                UserCommunityEvent::Create(membership) => CommandsChange::IfBot(membership.user),
                UserCommunityEvent::Update { user, .. }
                | UserCommunityEvent::Delete { user, .. } => CommandsChange::IfBot(*user),
            },
            // A group DM's recipients, or a move, which puts the channel under another
            // category's overrides (`null` moves it out of one).
            ServerEvent::Channel(channel) => match channel {
                ChannelEvent::Update {
                    recipients,
                    parent_category,
                    ..
                } if recipients.is_some() || parent_category.is_some() => CommandsChange::Yes,
                ChannelEvent::Create(_)
                | ChannelEvent::Update { .. }
                | ChannelEvent::Delete { .. } => CommandsChange::No,
            },
            // Its channels are no longer under its overrides.
            ServerEvent::Category(category) => match category {
                CategoryEvent::Delete { .. } => CommandsChange::Yes,
                CategoryEvent::Create(_) | CategoryEvent::Update { .. } => CommandsChange::No,
            },
            // Something announced did not happen, and what did is not known.
            ServerEvent::CommunityResync { .. } | ServerEvent::UserResync { .. } => {
                CommandsChange::Yes
            }
            // Every other event is named, so that a new one is decided here before it compiles.
            ServerEvent::AccountBanned { .. }
            | ServerEvent::AttachmentChanged { .. }
            | ServerEvent::AttachmentPreviewed { .. }
            | ServerEvent::BotCommandInvoked { .. }
            | ServerEvent::BulkBanChanged { .. }
            | ServerEvent::CategoryCollapseChanged { .. }
            | ServerEvent::CategoryMuteChanged { .. }
            | ServerEvent::ChannelMarkedUnread { .. }
            | ServerEvent::ChannelMuteChanged { .. }
            | ServerEvent::ChannelRead { .. }
            | ServerEvent::Community(_)
            | ServerEvent::CommunityBan(_)
            | ServerEvent::CommunityPlugin(_)
            | ServerEvent::CustomEmoji(_)
            | ServerEvent::DeploymentAccessChanged { .. }
            | ServerEvent::EmailAccountChanged { .. }
            | ServerEvent::ForeignDeploymentsChanged { .. }
            | ServerEvent::ForeignDmJoined { .. }
            | ServerEvent::HeldMessageCancelled { .. }
            | ServerEvent::HeldMessageChanged { .. }
            | ServerEvent::HeldMessageFailed { .. }
            | ServerEvent::HeldMessagePosted { .. }
            | ServerEvent::Invite(_)
            | ServerEvent::Message(_)
            | ServerEvent::MessageAnnotation(_)
            | ServerEvent::NotificationSettingChanged { .. }
            | ServerEvent::Pin(_)
            | ServerEvent::PluginEvent { .. }
            | ServerEvent::PluginNotice { .. }
            | ServerEvent::Poll(_)
            | ServerEvent::PollVotesChanged { .. }
            | ServerEvent::PresenceOverrideChanged { .. }
            | ServerEvent::React(_)
            | ServerEvent::ReportsChanged { .. }
            | ServerEvent::SavedMessageChanged { .. }
            | ServerEvent::ScheduledMessageChanged { .. }
            | ServerEvent::SecurityChanged { .. }
            | ServerEvent::SignInsEnded { .. }
            | ServerEvent::ThreadFollowChanged { .. }
            | ServerEvent::User(_)
            | ServerEvent::UserAnnotation(_)
            | ServerEvent::UserBlockChanged { .. }
            | ServerEvent::UserPreferencesChanged { .. }
            | ServerEvent::VoiceMute(_)
            | ServerEvent::VoiceParticipant(_)
            | ServerEvent::VoiceRing(_)
            | ServerEvent::VoiceSession(_)
            | ServerEvent::VoiceSessionEnded { .. }
            | ServerEvent::VoiceSpeaking { .. } => CommandsChange::No,
        }
    }
}

impl RecordStore {
    // Annotations

    /// Topic `Annotations(message)`: what the plugins the deployment runs say about a message,
    /// oldest first. An annotation of a plugin it no longer runs is passed over.
    pub fn annotations(&self, message: MessageId) -> Vec<&MessageAnnotation> {
        let Some(held) = self.annotations.get(&message) else {
            return Vec::new();
        };
        let mut annotations: Vec<&MessageAnnotation> = held
            .values()
            .filter(|annotation| self.plugin(&annotation.plugin).is_some())
            .collect();
        annotations.sort_by_key(|annotation| annotation.id);
        annotations
    }

    /// Topic `UserAnnotations(user)`: what the plugins the deployment runs say about a person,
    /// oldest first; `None` until read.
    pub fn user_annotations(&self, user: UserId) -> Option<Vec<&UserAnnotation>> {
        let held = self.user_annotations.get(&user)?;
        let mut annotations: Vec<&UserAnnotation> = held
            .values()
            .filter(|annotation| self.plugin(&annotation.plugin).is_some())
            .collect();
        annotations.sort_by_key(|annotation| annotation.id);
        Some(annotations)
    }

    /// Installs what plugins say about `messages`, as a read that asked for annotations returned
    /// them: every message it read has exactly the annotations listed for it.
    pub fn set_annotations(&mut self, messages: &[MessageId], annotations: Vec<MessageAnnotation>) {
        self.batch(|store| {
            for message in messages {
                store.clear_annotations(*message);
            }
            for annotation in annotations {
                store.put_annotation(annotation);
            }
        });
    }

    /// Installs what plugins say about a person, as a read of their annotations answered.
    pub fn set_user_annotations(&mut self, user: UserId, annotations: Vec<UserAnnotation>) {
        self.batch(|store| {
            store.user_annotations.insert(
                user,
                annotations
                    .into_iter()
                    .map(|annotation| (annotation.id, annotation))
                    .collect(),
            );
            store.touch(Topic::UserAnnotations(user));
        });
    }

    fn put_annotation(&mut self, annotation: MessageAnnotation) {
        let (id, message) = (annotation.id, annotation.message);
        self.annotations
            .entry(message)
            .or_default()
            .insert(id, annotation);
        self.annotated.insert(id, message);
        self.touch(Topic::Annotations(message));
    }

    pub(super) fn clear_annotations(&mut self, message: MessageId) {
        if let Some(held) = self.annotations.remove(&message) {
            for id in held.keys() {
                self.annotated.remove(id);
            }
            self.touch(Topic::Annotations(message));
        }
    }

    pub(super) fn apply_message_annotation(&mut self, event: MessageAnnotationEvent) {
        match event {
            // What plugins say of a message not held comes with it when it is read.
            MessageAnnotationEvent::Create(annotation) => {
                if self.messages.contains_key(&annotation.message) {
                    self.put_annotation(annotation);
                }
            }
            MessageAnnotationEvent::Update { id, .. } => {
                let Some(message) = self.annotated.get(&id).copied() else {
                    return;
                };
                if let Some(annotation) = self
                    .annotations
                    .get_mut(&message)
                    .and_then(|held| held.get_mut(&id))
                {
                    annotation.merge(event);
                    self.touch(Topic::Annotations(message));
                }
            }
            MessageAnnotationEvent::Delete { id } => {
                let Some(message) = self.annotated.remove(&id) else {
                    return;
                };
                if let Some(held) = self.annotations.get_mut(&message) {
                    held.shift_remove(&id);
                    self.touch(Topic::Annotations(message));
                }
            }
        }
    }

    pub(super) fn apply_user_annotation(&mut self, event: UserAnnotationEvent) {
        match event {
            UserAnnotationEvent::Create(annotation) => {
                let user = annotation.user;
                // Only a person whose annotations were read is followed.
                if let Some(held) = self.user_annotations.get_mut(&user) {
                    held.insert(annotation.id, annotation);
                    self.touch(Topic::UserAnnotations(user));
                }
            }
            UserAnnotationEvent::Update { id, .. } => {
                let found = self
                    .user_annotations
                    .iter_mut()
                    .find_map(|(user, held)| held.get_mut(&id).map(|current| (*user, current)));
                if let Some((user, annotation)) = found {
                    annotation.merge(event);
                    self.touch(Topic::UserAnnotations(user));
                }
            }
            UserAnnotationEvent::Delete { id } => {
                let found: Vec<UserId> = self
                    .user_annotations
                    .iter_mut()
                    .filter_map(|(user, held)| held.shift_remove(&id).map(|_| *user))
                    .collect();
                for user in found {
                    self.touch(Topic::UserAnnotations(user));
                }
            }
        }
    }

    /// Forgets what plugins say about people let go of.
    pub(super) fn forget_user_annotations(&mut self, users: &[UserId]) {
        for user in users {
            if self.user_annotations.remove(user).is_some() {
                self.touch(Topic::UserAnnotations(*user));
            }
        }
    }

    // Plugins

    /// Topic `Plugins`: the plugins the deployment runs, in its order.
    pub fn plugins(&self) -> &[PluginInfo] {
        &self.plugins
    }

    pub fn plugin(&self, id: &str) -> Option<&PluginInfo> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    /// The plugin that adds the kind of channel named `plugin_type` (`Channel.plugin_type`), and
    /// the kind; `None` when no plugin the deployment runs does.
    pub fn plugin_kind(&self, plugin_type: &str) -> Option<(&PluginInfo, &PluginChannelType)> {
        self.plugins.iter().find_map(|plugin| {
            plugin
                .channel_types
                .iter()
                .find(|kind| kind.plugin_type == plugin_type)
                .map(|kind| (plugin, kind))
        })
    }

    /// Installs the plugins the deployment runs, as its catalogue answered. What was held of a
    /// plugin the catalogue no longer lists goes with it: its annotations of messages and
    /// people, and each community's use of it; and so do its annotations of people where it
    /// lists one no longer granted to note them, whose notes the deployment no longer answers.
    /// Nothing says when a plugin is removed or its grant changes but the catalogue.
    pub fn set_plugins(&mut self, plugins: Vec<PluginInfo>) {
        self.batch(|store| {
            store.plugins = plugins;
            store.touch(Topic::Plugins);
            let runs: std::collections::HashSet<String> = store
                .plugins
                .iter()
                .map(|plugin| plugin.id.clone())
                .collect();
            let notes_people: std::collections::HashSet<String> = store
                .plugins
                .iter()
                .filter(|plugin| notes_people(plugin))
                .map(|plugin| plugin.id.clone())
                .collect();
            let messages: Vec<MessageId> = store.annotations.keys().copied().collect();
            for message in messages {
                let gone: Vec<AnnotationId> = store.annotations[&message]
                    .values()
                    .filter(|annotation| !runs.contains(&annotation.plugin))
                    .map(|annotation| annotation.id)
                    .collect();
                for id in gone {
                    if let Some(held) = store.annotations.get_mut(&message) {
                        held.shift_remove(&id);
                    }
                    store.annotated.remove(&id);
                }
                // Shown only for plugins the deployment runs, so a new catalogue changes what is
                // shown.
                store.touch(Topic::Annotations(message));
            }
            let users: Vec<UserId> = store.user_annotations.keys().copied().collect();
            for user in users {
                if let Some(held) = store.user_annotations.get_mut(&user) {
                    held.retain(|_, annotation| notes_people.contains(&annotation.plugin));
                }
                store.touch(Topic::UserAnnotations(user));
            }
            let communities: Vec<CommunityId> = store.community_plugins.keys().copied().collect();
            for community in communities {
                let Some(held) = store.community_plugins.get_mut(&community) else {
                    continue;
                };
                let before = held.len();
                held.retain(|plugin, _| runs.contains(plugin));
                if held.len() != before {
                    store.touch(Topic::CommunityPlugins(community));
                }
            }
        });
    }

    // Communities' use of plugins

    /// Topic `CommunityPlugins(community)`: a community's use of each plugin, for its plugins'
    /// managers; `None` until read.
    pub fn community_plugins(&self, community: CommunityId) -> Option<Vec<&CommunityPlugin>> {
        Some(self.community_plugins.get(&community)?.values().collect())
    }

    /// Installs a community's use of each plugin, as its plugins' managers read it.
    pub fn set_community_plugins(&mut self, community: CommunityId, plugins: Vec<CommunityPlugin>) {
        self.batch(|store| {
            store.community_plugins.insert(
                community,
                plugins
                    .into_iter()
                    .map(|plugin| (plugin.plugin.clone(), plugin))
                    .collect(),
            );
            store.touch(Topic::CommunityPlugins(community));
        });
    }

    /// Holds one community's use of one plugin, as a write answered it.
    pub fn put_community_plugin(&mut self, record: CommunityPlugin) {
        self.batch(|store| {
            let community = record.community;
            store
                .community_plugins
                .entry(community)
                .or_default()
                .insert(record.plugin.clone(), record);
            store.touch(Topic::CommunityPlugins(community));
        });
    }

    pub(super) fn apply_community_plugin(&mut self, event: CommunityPluginEvent) {
        let community = match &event {
            CommunityPluginEvent::Create(record) => record.community,
            CommunityPluginEvent::Update { community, .. }
            | CommunityPluginEvent::Delete { community, .. } => *community,
        };
        // Only a community whose use of plugins was read is followed.
        let Some(held) = self.community_plugins.get_mut(&community) else {
            return;
        };
        match event {
            CommunityPluginEvent::Create(record) => {
                held.insert(record.plugin.clone(), record);
            }
            CommunityPluginEvent::Update { ref plugin, .. } => {
                if let Some(current) = held.get_mut(plugin) {
                    current.merge(event);
                }
            }
            CommunityPluginEvent::Delete { plugin, .. } => {
                held.shift_remove(&plugin);
            }
        }
        self.touch(Topic::CommunityPlugins(community));
    }

    /// Lets go of a community's use of plugins, with the community.
    pub(super) fn forget_community_plugins(&mut self, community: CommunityId) {
        if self.community_plugins.remove(&community).is_some() {
            self.touch(Topic::CommunityPlugins(community));
        }
    }

    // Commands

    /// Topic `Commands(channel)`: each bot that can see the channel and has commands, with
    /// them, or `None` until read or once something that may change them has happened.
    pub fn commands(&self, channel: ChannelId) -> Option<&[BotCommands]> {
        self.commands.get(&channel).map(Vec::as_slice)
    }

    /// Installs a channel's commands as read.
    pub fn set_commands(&mut self, channel: ChannelId, commands: Vec<BotCommands>) {
        self.batch(|store| {
            store.commands.insert(channel, commands);
            store.touch(Topic::Commands(channel));
        });
    }

    /// Whether any channel's commands are held.
    pub fn holds_commands(&self) -> bool {
        !self.commands.is_empty()
    }

    /// Drops every channel's commands, to be read again where they are shown.
    pub(crate) fn forget_commands(&mut self) {
        for channel in std::mem::take(&mut self.commands).into_keys() {
            self.touch(Topic::Commands(channel));
        }
    }

    /// Drops a channel's commands, with the channel.
    pub(super) fn forget_channel_commands(&mut self, channel: ChannelId) {
        if self.commands.remove(&channel).is_some() {
            self.touch(Topic::Commands(channel));
        }
    }
}

/// What plugins say about each message held, by message and then by annotation id.
pub(super) type Annotations = IndexMap<AnnotationId, MessageAnnotation>;

/// Whether `plugin` may note things on people's profiles, so a read of someone's annotations
/// may answer its notes: as its catalogue entry says, and so where a deployment that predates
/// saying so does not.
pub fn notes_people(plugin: &PluginInfo) -> bool {
    plugin.annotates_users != Some(false)
}
