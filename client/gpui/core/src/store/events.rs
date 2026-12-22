//! Applying the event stream's server events to what the store holds.

use super::plugins::CommandsChange;
use super::topic::{Topic, Touched};
use super::{ChosenPresence, RecordStore, WindowRecency};
use crate::notify_rules::is_dm;
use aspen_client_api::{CategoryMute, ChannelMute, ReadState};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::server_event::{
    CategoryEvent, CategoryOverrideEvent, ChannelEvent, ChannelOverrideEvent, CommunityEvent,
    CustomEmojiEvent, MessageEvent, ReactEvent, RoleEvent, ServerEvent, UserCommunityEvent,
    UserEvent,
};
use aspen_wire::message_enum::{
    CategoryOverride, ChannelOverride, MessageIncluded, User, UserCommunity,
};
use aspen_wire::permissions::Permissions;

impl RecordStore {
    /// Applies one event from the stream. Every event is decided by name here: one this store
    /// holds nothing of is said to be so. One that may change which bots see a channel
    /// (`CommandsChange`) drops every channel's commands, to be read again where shown.
    pub fn apply_event(&mut self, event: ServerEvent) {
        self.batch(|store| {
            let commands = if store.commands.is_empty() {
                CommandsChange::No
            } else {
                CommandsChange::of(&event)
            };
            store.apply(event);
            let forget = match commands {
                CommandsChange::No => false,
                CommandsChange::Yes => true,
                CommandsChange::IfBot(user) => store.user(user).is_some_and(|user| user.bot),
            };
            if forget {
                store.forget_commands();
            }
        });
    }

    pub(super) fn apply(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::User(event) => self.apply_user(event),
            ServerEvent::Community(event) => self.apply_community(event),
            ServerEvent::CustomEmoji(event) => match event {
                CustomEmojiEvent::Create(emoji) => self.put_custom_emoji(emoji),
                update @ CustomEmojiEvent::Update { id, .. } => {
                    if let Some(mut emoji) = self.custom_emoji.get(&id).cloned() {
                        emoji.merge(update);
                        self.put_custom_emoji(emoji);
                    }
                }
                CustomEmojiEvent::Delete { id } => self.remove_custom_emoji(id),
            },
            ServerEvent::Role(event) => match event {
                RoleEvent::Create(role) => self.put_role(role),
                update @ RoleEvent::Update { id, .. } => {
                    if let Some(mut role) = self.roles.get(&id).cloned() {
                        role.merge(update);
                        self.put_role(role);
                    }
                }
                RoleEvent::Delete { id } => self.remove_role(id),
            },
            ServerEvent::ChannelOverride(event) => match event {
                ChannelOverrideEvent::Create(o) => self.put_channel_override(o),
                update @ ChannelOverrideEvent::Update { channel, role, .. } => {
                    let mut o = self
                        .channel_overrides
                        .get(&(channel, role))
                        .cloned()
                        .unwrap_or(ChannelOverride {
                            channel,
                            role,
                            allow: Vec::new(),
                            deny: Vec::new(),
                        });
                    o.merge(update);
                    self.put_channel_override(o);
                }
                ChannelOverrideEvent::Delete { channel, role } => {
                    self.remove_channel_override(channel, role)
                }
            },
            ServerEvent::CategoryOverride(event) => match event {
                CategoryOverrideEvent::Create(o) => self.put_category_override(o),
                update @ CategoryOverrideEvent::Update { category, role, .. } => {
                    let mut o = self
                        .category_overrides
                        .get(&(category, role))
                        .cloned()
                        .unwrap_or(CategoryOverride {
                            category,
                            role,
                            allow: Vec::new(),
                            deny: Vec::new(),
                        });
                    o.merge(update);
                    self.put_category_override(o);
                }
                CategoryOverrideEvent::Delete { category, role } => {
                    self.remove_category_override(category, role)
                }
            },
            ServerEvent::UserCommunity(event) => self.apply_membership(event),
            ServerEvent::Channel(event) => self.apply_channel(event),
            ServerEvent::Category(event) => match event {
                CategoryEvent::Create(category) => {
                    self.touch_record(Touched::Category(category.id));
                    self.put_category(category);
                }
                update @ CategoryEvent::Update { id, .. } => {
                    if let Some(mut category) = self.categories.get(&id).cloned() {
                        self.touch_record(Touched::Category(id));
                        category.merge(update);
                        self.put_category(category);
                    } else {
                        self.touch_unheld(Touched::Category(id), ServerEvent::Category(update));
                    }
                }
                CategoryEvent::Delete { id } => {
                    self.touch_removed(Touched::Category(id));
                    self.remove_category(id);
                }
            },
            ServerEvent::Message(event) => self.apply_message(event),
            ServerEvent::React(event) => {
                let (message, emoji, user, added) = match event {
                    ReactEvent::Create(react) => {
                        (react.message_id, react.emoji, react.user_id, true)
                    }
                    ReactEvent::Delete {
                        message_id,
                        emoji,
                        user_id,
                    } => (message_id, emoji, user_id, false),
                };
                self.apply_reaction(message, emoji, user, added);
                if Some(user) == self.my_user_id {
                    self.stale_frequent_emoji();
                }
            }
            ServerEvent::DeploymentAccessChanged { permissions } => {
                self.put_deployment_permissions(&permissions)
            }
            ServerEvent::ReportsChanged { case: _, open } => {
                self.open_reports = Some(open);
                self.reports_changes += 1;
                self.touch(Topic::Reports);
            }
            ServerEvent::EmailAccountChanged { .. } => {
                // The address stays out of the stream; whoever shows it reads it again.
                self.email_changes += 1;
                self.touch(Topic::Email);
            }
            ServerEvent::SecurityChanged { .. } => {
                // What changed stays out of the stream; whoever shows the settings reads them
                // again.
                self.security_changes += 1;
                self.touch(Topic::Security);
            }
            ServerEvent::AccountBanned { .. } => {
                // The stream closes after this, and the sign-in with it; nothing here to keep.
            }
            ServerEvent::UserBlockChanged { user, blocked } => {
                self.put_blocked(user, blocked);
            }
            ServerEvent::CategoryCollapseChanged {
                categories,
                collapsed,
            } => {
                for category in categories {
                    self.set_collapsed(category, collapsed);
                }
            }
            ServerEvent::NotificationSettingChanged {
                community,
                category,
                channel,
                level,
            } => self.put_notification_setting(community, category, channel, level),
            ServerEvent::ChannelMuteChanged {
                channel,
                muted,
                until,
            } => match muted {
                None => self.remove_mute(channel),
                Some(muted) => self.put_mute(ChannelMute {
                    channel,
                    muted,
                    until,
                }),
            },
            ServerEvent::CategoryMuteChanged {
                category,
                muted,
                until,
            } => {
                if muted {
                    self.put_category_mute(CategoryMute { category, until });
                } else {
                    self.remove_category_mute(category);
                }
            }
            ServerEvent::ThreadFollowChanged { thread, following } => {
                self.set_following(thread, following)
            }
            ServerEvent::ChannelRead {
                channel,
                last_read,
                mentions,
            } => {
                let thread = self.thread_reads.contains_key(&channel)
                    || self
                        .channels
                        .get(&channel)
                        .is_some_and(|held| held.ty == ChannelType::Thread);
                if thread {
                    self.move_thread_read(channel, last_read);
                } else if let Some(state) = self.read_states.get(&channel)
                    && last_read >= state.last_read
                {
                    // The tags it counts are those past `last_read` as it was made: they hold for
                    // a position it moves this device on to, and for one this device moved to
                    // itself and awaits the count of, but not for one held from a later read,
                    // which tags made since may have added to.
                    let awaited = self
                        .counts_awaited
                        .get(&channel)
                        .is_some_and(|at| *at <= last_read);
                    if awaited {
                        self.counts_awaited.remove(&channel);
                    }
                    let mentions = mentions
                        .filter(|_| last_read > state.last_read || awaited)
                        .map(|count| i32::try_from(count).unwrap_or(i32::MAX));
                    if last_read > state.last_read
                        || mentions.is_some_and(|count| count != state.mentions)
                    {
                        let mut state = state.clone();
                        state.last_read = last_read;
                        if let Some(count) = mentions {
                            state.mentions = count;
                        }
                        self.touch_record(Touched::Read(channel));
                        self.store_read_state(state);
                    }
                }
            }
            ServerEvent::ChannelMarkedUnread {
                channel,
                last_read,
                last_message,
                mentions,
            } => {
                self.touch_record(Touched::Read(channel));
                self.put_unread_mark(ReadState {
                    channel,
                    last_read,
                    last_message,
                    mentions: i32::try_from(mentions).unwrap_or(i32::MAX),
                });
            }
            ServerEvent::AttachmentPreviewed {
                attachment,
                message: _,
                preview,
            } => {
                if let Some(held) = self.attachments.get_mut(&attachment) {
                    held.preview = Some(preview);
                    self.touch(Topic::Attachment(attachment));
                }
            }
            ServerEvent::AttachmentChanged {
                attachment,
                message: _,
                description,
                spoiler,
            } => {
                if let Some(held) = self.attachments.get_mut(&attachment) {
                    held.description = description;
                    held.spoiler = spoiler;
                    self.touch(Topic::Attachment(attachment));
                }
            }
            ServerEvent::Poll(event) => self.apply_poll(event),
            ServerEvent::PollVotesChanged {
                poll,
                options,
                write_ins,
            } => self.put_own_votes(poll, options, write_ins),
            ServerEvent::Pin(event) => self.apply_pin(event),
            ServerEvent::HeldMessagePosted { held, .. }
            | ServerEvent::HeldMessageCancelled { held, .. } => self.held_message_settled(held),
            ServerEvent::HeldMessageChanged { held } => self.held_message_changed(held),
            ServerEvent::HeldMessageFailed { held, detail, .. } => {
                self.held_message_failed(held, detail)
            }
            ServerEvent::ScheduledMessageChanged { scheduled } => {
                self.put_scheduled_message(scheduled)
            }
            ServerEvent::SavedMessageChanged { message, saved } => self.set_saved(message, saved),
            ServerEvent::PresenceOverrideChanged {
                presence_override,
                until,
            } => self.put_chosen_presence(presence_override.map(|presence_override| {
                ChosenPresence {
                    presence_override,
                    until,
                }
            })),
            ServerEvent::Invite(event) => self.apply_invite(event),
            ServerEvent::CommunityBan(event) => self.apply_community_ban(event),
            ServerEvent::VoiceMute(event) => self.apply_voice_mute(event),
            ServerEvent::BulkBanChanged { bulk_ban } => self.put_bulk_ban(bulk_ban),
            ServerEvent::MessageAnnotation(event) => self.apply_message_annotation(event),
            ServerEvent::UserAnnotation(event) => self.apply_user_annotation(event),
            ServerEvent::CommunityPlugin(event) => self.apply_community_plugin(event),
            ServerEvent::BotCommandsChanged { .. } => {
                // `apply_event` drops every channel's commands, to be read again where shown.
            }
            ServerEvent::VoiceSession(event) => self.apply_voice_session(event),
            ServerEvent::VoiceParticipant(event) => self.apply_voice_participant(event),
            ServerEvent::VoiceRing(event) => self.apply_voice_ring(event),
            ServerEvent::VoiceSpeaking {
                channel,
                user,
                speaking,
            } => self.voice_speaking(channel, user, speaking),
            ServerEvent::VoiceSessionEnded { .. } => {
                // The reason is for whoever was in the call; the session's own delete follows.
            }
            ServerEvent::BotCommandInvoked { .. } => {
                // A bot's own stream hears of invocations; there is nothing here to keep.
            }
            ServerEvent::PluginEvent { .. } => {
                // A plugin's own events are for its views, which the sync hands them to
                // (`Sync::on_plugin_event`); there is nothing here to keep.
            }
            ServerEvent::CommunityResync { .. }
            | ServerEvent::UserResync { .. }
            | ServerEvent::UserPreferencesChanged { .. }
            | ServerEvent::ForeignDeploymentsChanged { .. }
            | ServerEvent::ForeignDmJoined { .. }
            | ServerEvent::PluginNotice { .. } => {
                // Whoever reads the stream acts on these itself: it reads again, or tells the
                // app.
            }
            ServerEvent::SignInsEnded { .. } => {
                // The stream closes after it, and the session's end is told from there.
            }
        }
    }

    fn apply_user(&mut self, event: UserEvent) {
        match event {
            UserEvent::Create(user) => {
                self.touch_record(Touched::User(user.id));
                self.put_user(user);
            }
            update @ UserEvent::Update { id, .. } => {
                if let Some(mut user) = self.users.get(&id).cloned() {
                    self.touch_record(Touched::User(id));
                    user.merge(update);
                    self.put_user(user);
                } else {
                    self.touch_unheld(Touched::User(id), ServerEvent::User(update));
                }
            }
            UserEvent::Delete { id } => {
                self.touch_removed(Touched::User(id));
                self.remove_user(id);
            }
        }
    }

    fn apply_community(&mut self, event: CommunityEvent) {
        match event {
            CommunityEvent::Create(community) => {
                self.touch_record(Touched::Community(community.id));
                self.put_community(community);
            }
            update @ CommunityEvent::Update { id, .. } => {
                if let Some(mut community) = self.communities.get(&id).cloned() {
                    self.touch_record(Touched::Community(id));
                    community.merge(update);
                    self.put_community(community);
                } else {
                    self.touch_unheld(Touched::Community(id), ServerEvent::Community(update));
                }
            }
            CommunityEvent::Delete { id } => self.remove_community(id),
        }
    }

    fn apply_membership(&mut self, event: UserCommunityEvent) {
        let (community, user) = match &event {
            UserCommunityEvent::Create(membership) => (membership.community, membership.user),
            UserCommunityEvent::Update {
                community, user, ..
            }
            | UserCommunityEvent::Delete { community, user } => (*community, *user),
        };
        let mine = Some(user) == self.my_user_id;
        self.touch_record(Touched::Member(community, user));
        match event {
            UserCommunityEvent::Create(membership) => {
                self.add_member(community, user);
                self.set_member_roles(community, user, Some(membership.roles));
                self.set_nickname(community, user, membership.nickname);
                if mine {
                    self.my_communities.insert(community);
                    if let Some(sort_index) = membership.sort_index {
                        self.set_my_order(community, sort_index);
                    }
                    self.touch(Topic::Communities);
                }
            }
            UserCommunityEvent::Update {
                sort_index,
                nickname,
                roles,
                ..
            } => {
                if mine && let Some(Some(sort_index)) = sort_index {
                    self.set_my_order(community, sort_index);
                }
                if let Some(roles) = roles {
                    self.set_member_roles(community, user, Some(roles));
                }
                if let Some(nickname) = nickname {
                    self.set_nickname(community, user, nickname);
                }
            }
            UserCommunityEvent::Delete { .. } => {
                self.remove_member(community, user);
                self.set_member_roles(community, user, None);
                self.set_nickname(community, user, None);
                // Leaving, being removed, or being banned takes the whole community away:
                // nothing of it reaches the caller any more, so nothing held of it stays.
                if mine {
                    self.remove_community(community);
                }
            }
        }
    }

    /// Takes a new message's author and their membership from its `create` where the store holds
    /// neither, so it shows someone it has never seen without reading them. What the store holds
    /// already, the stream keeps current, so it is kept. A person's record is installed as a read
    /// older than every event is, so the updates the stream told of them meanwhile are applied
    /// over it (`install`): the post may have read them before such an update committed. A
    /// membership the stream touched is left for a read, since its update may not say every
    /// field. The record's presence is `offline`, which the deployment cannot tell each reader
    /// apart; the views that show presence read it (`Sync::read_presence`).
    fn take_announced_authors(&mut self, users: Vec<User>, memberships: Vec<UserCommunity>) {
        for user in users {
            let id = user.id;
            if !self.users.contains_key(&id) {
                self.install(Touched::User(id), Some(i64::MIN), false, |store| {
                    store.put_user(user)
                });
            }
        }
        for membership in memberships {
            let UserCommunity {
                community,
                user,
                sort_index: _,
                roles,
                nickname,
            } = membership;
            if self.member_roles(community, user).is_none()
                && self.fresh(Touched::Member(community, user), Some(i64::MIN))
            {
                self.set_member_roles(community, user, Some(roles));
                self.set_nickname(community, user, nickname);
            }
        }
    }

    fn apply_channel(&mut self, event: ChannelEvent) {
        match event {
            ChannelEvent::Create(channel) => {
                let id = channel.id;
                self.touch_record(Touched::Channel(id));
                self.put_channel(channel);
                // A thread is announced as it is made, before its first reply, which the window
                // then takes in as it comes: opening it needs no read, which could come before
                // the thread is committed. One the replay tells of comes with every reply since.
                self.hold_unreplied_thread(id, WindowRecency::Unshown);
            }
            update @ ChannelEvent::Update { id, .. } => {
                let Some(mut channel) = self.channels.get(&id).cloned() else {
                    self.touch_unheld(Touched::Channel(id), ServerEvent::Channel(update));
                    return;
                };
                self.touch_record(Touched::Channel(id));
                let moved = matches!(
                    update,
                    ChannelEvent::Update {
                        parent_category: Some(_),
                        ..
                    }
                );
                channel.merge(update);
                // A DM whose recipients no longer include the caller is one they left.
                let left = is_dm(&channel)
                    && self
                        .my_user_id
                        .is_some_and(|me| !channel.recipients.contains(&me));
                if left {
                    self.remove_channel(id);
                    return;
                }
                let community = channel.community;
                self.put_channel(channel);
                // A move into another category may hide it: the server tells those who could
                // view it before the move, and then nothing more.
                if moved
                    && let Some(community) = community
                    && self.decided(community)
                    && !self.channel_access(id).contains(Permissions::VIEW_CHANNEL)
                {
                    self.remove_channel(id);
                }
            }
            ChannelEvent::Delete { id } => self.remove_channel(id),
        }
    }

    fn apply_message(&mut self, event: MessageEvent) {
        let id = match &event {
            MessageEvent::Create(message) => message.id,
            MessageEvent::Update { id, .. } | MessageEvent::Delete { id } => *id,
        };
        self.touch_record(Touched::Message(id));
        match event {
            MessageEvent::Create(created) => {
                let aspen_wire::Created {
                    record: message,
                    included:
                        MessageIncluded {
                            attachments,
                            users,
                            user_communities,
                        },
                } = created;
                // Its files come with it, so whatever shows it finds them held rather than reading
                // them, which could come before the post is committed and find nothing.
                for attachment in attachments {
                    self.put_attachment(attachment);
                }
                self.take_announced_authors(users, user_communities);
                if !self.messages.contains_key(&id) {
                    self.note_arrival(id);
                }
                let channel = message.channel_id;
                self.put_message(message.clone());
                if !self.append_to_window(id, channel) {
                    self.note_loose(id);
                }
                self.note_dm_activity(channel, id);
                self.note_new_message(&message);
                // Whoever posted has stopped typing it, whether or not they said so first.
                self.put_typing(channel, message.author, None);
            }
            update @ MessageEvent::Update { .. } => {
                let Some(mut message) = self.messages.get(&id).cloned() else {
                    return;
                };
                let tags_changed = matches!(
                    update,
                    MessageEvent::Update {
                        mentions: Some(_),
                        ..
                    }
                );
                message.merge(update);
                self.put_message(message.clone());
                if tags_changed {
                    self.recount_unread(&message, false);
                }
            }
            MessageEvent::Delete { .. } => {
                let message = self.messages.get(&id).cloned();
                if message.is_some() {
                    self.note_departure(id);
                }
                self.remove_message(id);
                if let Some(message) = message {
                    self.recount_unread(&message, true);
                }
            }
        }
    }
}
