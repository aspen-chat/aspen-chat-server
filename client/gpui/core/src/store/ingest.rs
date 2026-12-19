//! Installing reads: the bootstrap, which the store is rebuilt from, and the records any
//! sideloading read brings under `included`.

use super::RecordStore;
use super::topic::{Topic, Touched};
use aspen_client_api::Included;
use aspen_wire::channel::ChannelType;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::{Community, User};
use aspen_wire::{CategoryId, ChannelId, CommunityId, MessageId, PollId, UserId};
use indexmap::{IndexMap, IndexSet};
use std::collections::HashSet;

impl RecordStore {
    /// Installs the result of the bootstrap read (the caller's own record and their communities,
    /// with channels, categories, and members included) and reconciles the store against it.
    /// Communities, channels, categories, and member samples that the bootstrap did not mention
    /// are dropped, because the bootstrap is complete for those types. Message windows are
    /// discarded, since a resync means history may have gaps, and with them their messages'
    /// attachments but those still named or shown (`forget_unnamed_attachments`); users are
    /// kept, since a stale one is harmless and later reads and events patch it.
    ///
    /// `deployment` is what the caller may do across the deployment, as the same bootstrap read
    /// it. It is installed with the rest, so that what they may no longer see is decided once,
    /// by the bootstrap's roles, memberships, and deployment permissions together.
    pub fn bootstrap(
        &mut self,
        me: User,
        communities: Vec<Community>,
        included: Included,
        deployment: Option<Vec<DeploymentPermission>>,
    ) {
        self.batch(|store| {
            store.settling_access(|store| {
                if let Some(deployment) = deployment {
                    store.put_deployment_permissions(&deployment);
                }
                store.install_bootstrap(me, communities, included);
            });
        });
    }

    fn install_bootstrap(&mut self, me: User, communities: Vec<Community>, included: Included) {
        self.bootstraps += 1;
        self.my_user_id = Some(me.id);
        self.put_user(me);
        self.touch(Topic::Me);
        // Pins and bans are kept current by events, some of which may have been missed; they
        // are read afresh when next shown.
        for channel in std::mem::take(&mut self.pins).into_keys() {
            self.touch(Topic::Pins(channel));
        }
        self.forget_moderation_lists();
        // The emoji the caller reacts with most are counted from their own reactions, which may
        // have come or gone in what the stream missed; the lists stay shown while read again.
        self.stale_frequent_emoji();
        let listed: IndexSet<CommunityId> = communities.iter().map(|c| c.id).collect();
        let gone: Vec<CommunityId> = self
            .my_communities
            .iter()
            .copied()
            .filter(|id| !listed.contains(id))
            .collect();
        for id in gone {
            self.remove_community(id);
        }
        self.my_communities.clear();
        for community in communities {
            self.my_communities.insert(community.id);
            self.put_community(community);
        }
        self.touch(Topic::Communities);

        let keep_channels: HashSet<ChannelId> =
            included.channels.iter().flatten().map(|c| c.id).collect();
        let dropped: Vec<ChannelId> = self
            .channels
            .values()
            .filter(|channel| {
                channel
                    .community
                    .is_some_and(|community| listed.contains(&community))
                    && !keep_channels.contains(&channel.id)
            })
            .map(|channel| channel.id)
            .collect();
        for channel in dropped {
            self.remove_channel(channel);
        }
        let keep_categories: HashSet<CategoryId> =
            included.categories.iter().flatten().map(|c| c.id).collect();
        let dropped: Vec<CategoryId> = self
            .categories
            .values()
            .filter(|category| {
                listed.contains(&category.community) && !keep_categories.contains(&category.id)
            })
            .map(|category| category.id)
            .collect();
        for category in dropped {
            self.remove_category(category);
        }
        if included.user_communities.is_some() {
            for id in &listed {
                self.replace_members(*id, &[]);
            }
        }
        // Calls are read with the communities: any the bootstrap does not bring is over.
        let calls = (
            included.voice_sessions.clone().unwrap_or_default(),
            included.voice_participants.clone().unwrap_or_default(),
        );
        self.ingest_included(included, None, true, Some(listed));

        let windows: Vec<ChannelId> = self.windows.keys().copied().collect();
        for channel in windows {
            self.touch(Topic::Messages(channel));
        }
        self.windows.clear();
        let messages: Vec<MessageId> = self.messages.keys().copied().collect();
        for id in messages {
            self.touch(Topic::Message(id));
        }
        for message in std::mem::take(&mut self.messages).into_values() {
            self.let_go.extend(message.attachments);
        }
        self.loose.clear();
        let reacted: Vec<MessageId> = self.reactions.keys().copied().collect();
        for id in reacted {
            self.touch(Topic::Reactions(id));
        }
        self.reactions.clear();
        for id in std::mem::take(&mut self.links).into_keys() {
            self.touch(Topic::Link(id));
        }
        for (id, kept) in std::mem::take(&mut self.warned) {
            self.touch(Topic::Warned(id));
            self.let_go_of_warned(kept);
        }
        let polls: Vec<PollId> = self.polls.keys().copied().collect();
        for id in polls {
            self.touch(Topic::Poll(id));
        }
        self.polls.clear();
        self.my_votes.clear();
        self.my_write_ins.clear();
        let annotated: Vec<MessageId> = self.annotations.keys().copied().collect();
        for message in annotated {
            self.clear_annotations(message);
        }
        for user in std::mem::take(&mut self.user_annotations).into_keys() {
            self.touch(Topic::UserAnnotations(user));
        }
        for community in std::mem::take(&mut self.community_plugins).into_keys() {
            self.touch(Topic::CommunityPlugins(community));
        }
        self.forget_voice();
        let (sessions, participants) = calls;
        self.install_voice(Some(sessions), Some(participants), None, None);
    }

    /// Holds the records a sideloading read returned under `included`, each but those the stream
    /// changed since the read began. `since` is the store's clock when the read was sent, and
    /// `None` installs every record, as for a read whose events are held back until it is in.
    /// Read states move a position only forward, as `put_read_state` does.
    pub fn ingest(&mut self, included: Included, since: Option<i64>) {
        self.batch(|store| {
            store.settling_access(|store| store.ingest_included(included, since, false, None));
        });
    }

    /// `ingest`, with `replace_read_states` for a bootstrap, whose read states stand whole: it
    /// is what the store is rebuilt from, and the events held back meanwhile are applied after
    /// it. Its callers run it inside `settling_access`. `communities` are the ones the read was
    /// of, whose lists it brings whole: the communities it carries, unless the caller names
    /// them.
    fn ingest_included(
        &mut self,
        included: Included,
        since: Option<i64>,
        replace_read_states: bool,
        communities: Option<IndexSet<CommunityId>>,
    ) {
        let Included {
            attachments,
            categories,
            category_collapses,
            category_mutes,
            category_overrides,
            channel_mutes,
            channel_overrides,
            channels,
            communities: included_communities,
            custom_emoji,
            linked_messages,
            // The reader installs what plugins say about the messages it read with
            // `set_annotations`, which knows which messages it asked of.
            message_annotations: _,
            messages,
            notification_settings,
            // The text a notification shows is read for that notification, from the response;
            // the store holds none.
            notification_texts: _,
            own_write_ins,
            poll_votes,
            polls,
            // Reactions come by `set_reactions`, which knows which messages the read was of.
            reactions: _,
            read_states,
            roles,
            user_communities,
            users,
            voice_participants,
            voice_rings,
            voice_sessions,
            warned_messages,
        } = included;
        let communities = communities.unwrap_or_else(|| {
            included_communities
                .iter()
                .flatten()
                .map(|community| community.id)
                .collect()
        });
        for community in included_communities.into_iter().flatten() {
            let id = community.id;
            let held = self.communities.contains_key(&id);
            self.install(Touched::Community(id), since, held, |store| {
                store.put_community(community)
            });
        }
        for user in users.into_iter().flatten() {
            let id = user.id;
            let held = self.users.contains_key(&id);
            self.install(Touched::User(id), since, held, |store| store.put_user(user));
        }
        for channel in channels.into_iter().flatten() {
            let id = channel.id;
            let held = self.channels.contains_key(&id);
            self.install(Touched::Channel(id), since, held, |store| {
                store.put_channel(channel)
            });
        }
        // Messages outside any loaded window, such as the thread replies echoes show.
        for id in self.install_read(messages.unwrap_or_default(), since) {
            self.note_loose(id);
        }
        self.put_links(linked_messages.unwrap_or_default());
        self.put_warned(warned_messages.unwrap_or_default());
        for category in categories.into_iter().flatten() {
            let id = category.id;
            let held = self.categories.contains_key(&id);
            self.install(Touched::Category(id), since, held, |store| {
                store.put_category(category)
            });
        }
        for attachment in attachments.into_iter().flatten() {
            self.put_attachment(attachment);
        }
        self.install_polls(polls, poll_votes, own_write_ins, since);
        for state in read_states.into_iter().flatten() {
            let thread = self
                .channels
                .get(&state.channel)
                .is_some_and(|channel| channel.ty == ChannelType::Thread);
            if thread {
                self.move_thread_read(state.channel, state.last_read);
            } else if replace_read_states {
                self.store_read_state(state);
            } else if self.fresh(Touched::Read(state.channel), since) {
                self.merge_read_state(state);
            }
        }
        for mute in channel_mutes.into_iter().flatten() {
            self.put_mute(mute);
        }
        for mute in category_mutes.into_iter().flatten() {
            self.put_category_mute(mute);
        }
        for setting in notification_settings.into_iter().flatten() {
            self.put_notification_setting(
                setting.community,
                setting.category,
                setting.channel,
                Some(setting.level),
            );
        }
        for collapse in category_collapses.into_iter().flatten() {
            self.set_collapsed(collapse.category, true);
        }
        if let Some(roles) = roles {
            self.replace_roles(
                roles,
                channel_overrides.unwrap_or_default(),
                category_overrides.unwrap_or_default(),
            );
        }
        if let Some(emoji) = custom_emoji {
            self.replace_custom_emoji(emoji, communities);
        }
        self.install_voice(voice_sessions, voice_participants, voice_rings, since);
        if let Some(memberships) = user_communities {
            let mut by_community: IndexMap<CommunityId, Vec<UserId>> = IndexMap::new();
            for membership in memberships {
                let (community, user) = (membership.community, membership.user);
                by_community.entry(community).or_default().push(user);
                if !self.fresh(Touched::Member(community, user), since) {
                    continue;
                }
                self.set_member_roles(community, user, Some(membership.roles));
                self.set_nickname(community, user, membership.nickname);
                // Only the caller's own membership says where it sits in their list.
                if Some(user) == self.my_user_id
                    && let Some(sort_index) = membership.sort_index
                {
                    self.set_my_order(community, sort_index);
                }
            }
            for (community, users) in by_community {
                self.replace_members(community, &users);
            }
        }
    }
}
