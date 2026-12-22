//! Messages: each channel's window of its history, messages no window holds, arrivals and
//! departures, attachments, and reactions.

use super::topic::{Missing, Topic, Touched};
use super::{
    KEPT_WINDOWS_MAX, LIVE_WINDOW_MAX_MESSAGES, LOOSE_MESSAGES_MAX, MAX_ARRIVALS,
    REACTION_SUMMARY_USERS, RecordStore, WINDOW_MAX_MESSAGES, remember,
};
use aspen_client_api::ReactionSummary;
use aspen_wire::channel::ChannelType;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::{Attachment, Message};
use aspen_wire::{AttachmentId, ChannelId, MessageId, UserId};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// The loaded stretch of a channel's history, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageWindow {
    /// Message ids, ascending, which for UUIDv7 ids is the order they were sent in.
    pub ids: Vec<MessageId>,
    /// Whether there are older messages before the window's oldest.
    pub has_older: bool,
    /// Whether the window reaches the channel's latest message, so that messages arriving live
    /// are appended to it.
    pub at_latest: bool,
}

/// Where a window held without a read stands among those trimmed past `KEPT_WINDOWS_MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowRecency {
    /// As the window shown most recently: a view is opening it.
    Shown,
    /// As the window shown longest ago: no view asked for it, so it is the first to go.
    Unshown,
}

/// Who reacted to a message with one emoji.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmojiReactions {
    pub count: i32,
    /// Whether the caller is among them.
    pub me: bool,
    /// Up to `REACTION_SUMMARY_USERS` of them, the first to react first.
    pub users: Vec<UserId>,
}

/// A message's reactions by emoji, in the order each emoji was first used.
pub type Reactions = IndexMap<String, EmojiReactions>;

impl RecordStore {
    /// Topic `Message(id)`.
    pub fn message(&self, id: MessageId) -> Option<&Message> {
        self.messages.get(&id)
    }

    /// Topic `Attachment(id)`.
    pub fn attachment(&self, id: AttachmentId) -> Option<&Attachment> {
        self.attachments.get(&id)
    }

    /// Whether a message the store holds names `attachment`, which is then the caller's to read
    /// once that message is committed. Walks every message held, which the store bounds.
    pub fn names_attachment(&self, attachment: AttachmentId) -> bool {
        self.messages
            .values()
            .any(|message| message.attachments.contains(&attachment))
    }

    /// Topic `Messages(channel)`; `None` until a window has been loaded.
    pub fn messages(&self, channel: ChannelId) -> Option<&MessageWindow> {
        self.windows.get(&channel)
    }

    /// The channels whose message windows are held, the one shown longest ago first.
    pub fn held_windows(&self) -> Vec<ChannelId> {
        self.windows.keys().copied().collect()
    }

    /// Topic `Reactions(message)`: the message's reactions, emoji in the order first used;
    /// `None` when it has none.
    pub fn reactions(&self, message: MessageId) -> Option<&Reactions> {
        self.reactions.get(&message)
    }

    /// When a message arrived, by the store's clock, if it came while the app was open, by the
    /// stream or as the caller sent it, rather than with a read of history; for drawing it
    /// arriving.
    pub fn arrived_at(&self, message: MessageId) -> Option<i64> {
        self.arrivals.get(&message).copied()
    }

    /// Whether a message arrived (`arrived_at`) no more than `within` milliseconds ago, by the
    /// store's clock, which stamped it.
    pub fn arrived_within(&self, message: MessageId, within: i64) -> bool {
        self.arrived_at(message)
            .is_some_and(|at| (self.now)() - at <= within)
    }

    /// When a message was deleted, by the store's clock, if that happened while the app was
    /// open; for drawing it going.
    pub fn departed_at(&self, message: MessageId) -> Option<i64> {
        self.departures.get(&message).copied()
    }

    /// Whether a message was deleted (`departed_at`) no more than `within` milliseconds ago, by
    /// the store's clock, which stamped it.
    pub fn departed_within(&self, message: MessageId, within: i64) -> bool {
        self.departed_at(message)
            .is_some_and(|at| (self.now)() - at <= within)
    }

    // Windows

    /// Replaces a channel's window with a read of its history. `since` is as `ingest`'s. A read
    /// at the latest also takes in the messages held that are newer than its newest: those that
    /// came while it was in flight.
    pub fn replace_window(
        &mut self,
        channel: ChannelId,
        messages: Vec<Message>,
        has_older: bool,
        at_latest: bool,
        since: Option<i64>,
    ) {
        self.batch(|store| {
            let mut ids = store.install_read(messages, since);
            ids.sort();
            if at_latest {
                let newest = ids.last().copied().unwrap_or(MessageId(uuid::Uuid::nil()));
                ids.extend(store.held_after(channel, newest));
            }
            // Last, as the window shown most recently.
            let replaced = store.windows.shift_remove(&channel);
            let kept: HashSet<MessageId> = ids.iter().copied().collect();
            store.windows.insert(
                channel,
                MessageWindow {
                    ids,
                    has_older,
                    at_latest,
                },
            );
            for id in replaced.map(|window| window.ids).unwrap_or_default() {
                if !kept.contains(&id) {
                    store.note_loose(id);
                }
            }
            store.touch(Topic::Messages(channel));
            store.trim_windows();
        });
    }

    /// Holds an empty window at the latest for `channel` when it is a thread whose record says it
    /// has no replies and no window is held, and answers whether it did: a thread's `replyCount`
    /// counts its replies in the transaction that posts or deletes each, so one of 0 has none to
    /// read, and what comes after arrives by event, which a window at the latest takes in. The
    /// held messages of the thread that came before it are taken in too. `recency` says where it
    /// stands among the windows trimmed past `KEPT_WINDOWS_MAX`.
    pub fn hold_unreplied_thread(&mut self, channel: ChannelId, recency: WindowRecency) -> bool {
        let unreplied = self
            .channels
            .get(&channel)
            .is_some_and(|held| held.ty == ChannelType::Thread && held.reply_count == 0);
        if !unreplied || self.windows.contains_key(&channel) {
            return false;
        }
        self.batch(|store| {
            let ids = store.held_after(channel, MessageId(uuid::Uuid::nil()));
            let window = MessageWindow {
                ids,
                has_older: false,
                at_latest: true,
            };
            match recency {
                WindowRecency::Shown => {
                    store.windows.insert(channel, window);
                }
                WindowRecency::Unshown => {
                    store.windows.shift_insert(0, channel, window);
                }
            }
            store.touch(Topic::Messages(channel));
            store.trim_windows();
        });
        true
    }

    /// Answers whether a window reaching the latest is held for `channel`, moving it last among
    /// those trimmed past `KEPT_WINDOWS_MAX`, as the window shown most recently: a view is
    /// opening it as held.
    pub fn show_latest_window(&mut self, channel: ChannelId) -> bool {
        let Some(index) = self.windows.get_index_of(&channel) else {
            return false;
        };
        if !self.windows[index].at_latest {
            return false;
        }
        let last = self.windows.len() - 1;
        self.windows.move_index(index, last);
        true
    }

    /// Adds messages older than the window's oldest, as a `before` read returns them. Past
    /// `WINDOW_MAX_MESSAGES`, the newest messages are dropped and the window is no longer at
    /// the latest, unless that would drop `watched`, the newest message its reader can see
    /// (`sync::Watched`): then the page gives up its oldest instead. A page is asked for while
    /// what it drops is well out of view, but the view can move, and a window at the latest
    /// grow, before it lands.
    pub fn prepend_window(
        &mut self,
        channel: ChannelId,
        messages: Vec<Message>,
        has_older: bool,
        since: Option<i64>,
        watched: Option<MessageId>,
    ) {
        self.batch(|store| {
            if !store.windows.contains_key(&channel) {
                return;
            }
            let mut older = store.install_read(messages, since);
            older.sort();
            let read: HashSet<MessageId> = older.iter().copied().collect();
            let window = &store.windows[&channel];
            let mut at_latest = window.at_latest;
            let mut has_older = has_older;
            let page = older.len();
            let mut ids = older;
            ids.extend(window.ids.iter().filter(|id| !read.contains(id)));
            let drops_watched = watched.is_some_and(|watched| {
                ids.get(WINDOW_MAX_MESSAGES)
                    .is_some_and(|first_dropped| *first_dropped <= watched)
            });
            if drops_watched {
                let excess = (ids.len() - WINDOW_MAX_MESSAGES).min(page);
                for id in ids.drain(..excess).collect::<Vec<_>>() {
                    store.evict_message(id);
                }
                has_older |= excess > 0;
            } else if ids.len() > WINDOW_MAX_MESSAGES {
                for id in ids.split_off(WINDOW_MAX_MESSAGES) {
                    store.evict_message(id);
                }
                at_latest = false;
            }
            store.windows.insert(
                channel,
                MessageWindow {
                    ids,
                    has_older,
                    at_latest,
                },
            );
            store.touch(Topic::Messages(channel));
        });
    }

    /// Adds messages newer than the window's newest, as an `after` read returns them. Past
    /// `WINDOW_MAX_MESSAGES`, the oldest messages are dropped and there are older ones to read.
    /// A read that reaches the latest brings the held messages newer than its newest into the
    /// window too, as `replace_window` does.
    pub fn append_window(
        &mut self,
        channel: ChannelId,
        messages: Vec<Message>,
        at_latest: bool,
        since: Option<i64>,
    ) {
        self.batch(|store| {
            if !store.windows.contains_key(&channel) {
                return;
            }
            let mut newer = store.install_read(messages, since);
            newer.sort();
            if at_latest {
                let newest = newer
                    .last()
                    .or(store.windows[&channel].ids.last())
                    .copied()
                    .unwrap_or(MessageId(uuid::Uuid::nil()));
                newer.extend(store.held_after(channel, newest));
            }
            let read: HashSet<MessageId> = newer.iter().copied().collect();
            let window = &store.windows[&channel];
            let mut has_older = window.has_older;
            let mut ids: Vec<MessageId> = window
                .ids
                .iter()
                .copied()
                .filter(|id| !read.contains(id))
                .collect();
            ids.extend(newer);
            if ids.len() > WINDOW_MAX_MESSAGES {
                let excess = ids.len() - WINDOW_MAX_MESSAGES;
                for id in ids.drain(..excess).collect::<Vec<_>>() {
                    store.evict_message(id);
                }
                has_older = true;
            }
            store.windows.insert(
                channel,
                MessageWindow {
                    ids,
                    has_older,
                    at_latest,
                },
            );
            store.touch(Topic::Messages(channel));
        });
    }

    /// Holds a message the caller just created, appending it to the channel's window when that
    /// window is at the latest. If the event stream delivered the message first, the copy held
    /// is kept: events published while the request was in flight (a link preview fetched before
    /// the response returned, for instance) are newer than the response.
    pub fn add_message(&mut self, message: Message) {
        self.batch(|store| {
            let (id, channel) = (message.id, message.channel_id);
            if !store.messages.contains_key(&id) {
                store.note_arrival(id);
                store.put_message(message);
            }
            if !store.append_to_window(id, channel) {
                store.note_loose(id);
            }
            store.note_dm_activity(channel, id);
        });
    }

    /// Notes that `message` starts `thread`, as its `update` event says once it comes: the
    /// caller's own first reply, or their opening of the thread, made it. Nothing when the
    /// message is not held.
    pub fn note_thread_of(&mut self, message: MessageId, thread: ChannelId) {
        self.change_message(message, |held| held.thread = Some(thread));
    }

    /// Notes that the thread reply `reply` is shown in its parent channel as `echo`, as its
    /// `update` event says once it comes. Nothing when the reply is not held.
    pub fn note_echo_of(&mut self, reply: MessageId, echo: MessageId) {
        self.change_message(reply, |held| held.echo = Some(echo));
    }

    /// Changes a held message as an event would, so a read in flight does not undo it.
    fn change_message(&mut self, id: MessageId, change: impl FnOnce(&mut Message)) {
        let Some(mut message) = self.messages.get(&id).cloned() else {
            return;
        };
        change(&mut message);
        self.batch(|store| {
            store.touch_record(Touched::Message(id));
            store.put_message(message);
        });
    }

    pub(super) fn put_message(&mut self, message: Message) {
        let (id, channel) = (message.id, message.channel_id);
        let unread_tag = Some(message.author) != self.my_user_id
            && id > self.last_read_of(channel)
            && self.mentions_me(&message);
        self.messages.insert(id, message);
        self.missing.shift_remove(&Missing::Message(id));
        if unread_tag {
            self.unread_tags.put_last(id, channel);
            self.trim_unread_tags();
        } else {
            self.unread_tags.remove(&id);
        }
        self.touch(Topic::Message(id));
        self.link_arrived(id);
    }

    /// Holds a read's messages, each but one the stream changed since the read began, whose
    /// record the stream's stays (unless it was let go of meanwhile, when the read's is as new),
    /// and leaving out each the stream deleted since. Answers the ids of those held, in the
    /// read's order; none is loose any longer.
    pub(super) fn install_read(
        &mut self,
        messages: Vec<Message>,
        since: Option<i64>,
    ) -> Vec<MessageId> {
        let mut ids = Vec::with_capacity(messages.len());
        for message in messages {
            let id = message.id;
            if self.removed_since(id, since) {
                continue;
            }
            if self.fresh(Touched::Message(id), since) || !self.messages.contains_key(&id) {
                self.put_message(message);
            }
            self.loose.remove(&id);
            ids.push(id);
        }
        ids
    }

    /// The held messages of `channel` with ids after `newest`, ascending: after a read that
    /// showed nothing newer than `newest`, those that came since its snapshot, by event or as
    /// the caller's own send, which the window at the latest keeps.
    fn held_after(&mut self, channel: ChannelId, newest: MessageId) -> Vec<MessageId> {
        let mut ids: Vec<MessageId> = self
            .messages
            .values()
            .filter(|message| message.channel_id == channel && message.id > newest)
            .map(|message| message.id)
            .collect();
        for id in &ids {
            self.loose.remove(id);
        }
        ids.sort();
        ids
    }

    /// Adds a message that just came to its channel's window, when that window is at the latest,
    /// and answers whether the window holds it. One older than a window that has older messages to
    /// read is left out, as the stream's replay may tell of it: what lies between is not known,
    /// and a page on its way, of those before the window's oldest, would land on the wrong side
    /// of it.
    pub(super) fn append_to_window(&mut self, id: MessageId, channel: ChannelId) -> bool {
        let Some(window) = self.windows.get(&channel) else {
            return false;
        };
        let at = match window.ids.binary_search(&id) {
            Ok(_) => return true,
            Err(at) => at,
        };
        let before_window = at == 0 && !window.ids.is_empty();
        if !window.at_latest || (before_window && window.has_older) {
            return false;
        }
        let mut ids = window.ids.clone();
        let mut has_older = window.has_older;
        ids.insert(at, id);
        // A window followed live for long enough would otherwise grow without bound; the oldest
        // go only once it is well past the cap (`LIVE_WINDOW_MAX_MESSAGES`), never from under a
        // reader.
        if ids.len() > LIVE_WINDOW_MAX_MESSAGES {
            let excess = ids.len() - WINDOW_MAX_MESSAGES;
            for old in ids.drain(..excess).collect::<Vec<_>>() {
                self.evict_message(old);
            }
            has_older = true;
        }
        if let Some(window) = self.windows.get_mut(&channel) {
            window.ids = ids;
            window.has_older = has_older;
        }
        self.touch(Topic::Messages(channel));
        true
    }

    /// Forgets a message that fell out of its window, or that no window held, with its reactions
    /// and attachments (`forget_unnamed_attachments`). This says nothing about the server, as a
    /// deletion does: the message is read again when the window returns to it, or by whoever
    /// shows it next. A link that found it readable is forgotten with it, to be read again too.
    pub(super) fn evict_message(&mut self, id: MessageId) {
        self.loose.remove(&id);
        let message = self.messages.remove(&id);
        if let Some(message) = &message {
            self.touch(Topic::Message(id));
            self.let_go.extend(message.attachments.iter().copied());
        }
        if self.reactions.remove(&id).is_some() {
            self.touch(Topic::Reactions(id));
        }
        self.clear_annotations(id);
        // What was worked out for it, though there was nothing to say.
        self.touch(Topic::Annotations(id));
        self.touch(Topic::HeldThreadOf(id));
        self.link_evicted(id);
        // Its poll, unless shown apart from it, which reads it again with the caller's votes.
        if let Some(poll) = message.and_then(|message| message.poll)
            && !self.shown(&Topic::Poll(poll))
        {
            self.forget_poll(poll);
        }
    }

    /// Removes a message the server deleted, remembering that it did (`removed_since`).
    pub(super) fn remove_message(&mut self, id: MessageId) {
        self.unread_tags.remove(&id);
        self.held_target_removed(id);
        self.link_deleted(id);
        let now = (self.now)();
        remember(&mut self.tombstones, id, now, now, |at| *at);
        let Some(message) = self.messages.remove(&id) else {
            return;
        };
        self.loose.remove(&id);
        self.touch(Topic::Message(id));
        self.let_go.extend(message.attachments.iter().copied());
        if self.reactions.remove(&id).is_some() {
            self.touch(Topic::Reactions(id));
        }
        self.clear_annotations(id);
        // Deleting the message a poll is shown in ends the poll on the server too.
        if message.kind == MessageKind::Poll
            && let Some(poll) = message.poll
        {
            self.remove_poll(poll);
        }
        if let Some(window) = self.windows.get_mut(&message.channel_id)
            && let Some(at) = window.ids.iter().position(|held| *held == id)
        {
            window.ids.remove(at);
            self.touch(Topic::Messages(message.channel_id));
        }
    }

    /// A window's subscriber came: the channel is shown, most recently of all.
    pub(super) fn note_window_shown(&mut self, channel: ChannelId) {
        if let Some(window) = self.windows.shift_remove(&channel) {
            self.windows.insert(channel, window);
        }
    }

    /// Drops the windows shown longest ago past `KEPT_WINDOWS_MAX`, leaving any that something
    /// shows. Their messages are loose from then on.
    fn trim_windows(&mut self) {
        let mut over = self.windows.len().saturating_sub(KEPT_WINDOWS_MAX);
        let oldest_first: Vec<ChannelId> = self.windows.keys().copied().collect();
        for channel in oldest_first {
            if over == 0 {
                break;
            }
            if self.shown(&Topic::Messages(channel)) {
                continue;
            }
            over -= 1;
            if let Some(window) = self.windows.shift_remove(&channel) {
                self.touch(Topic::Messages(channel));
                for id in window.ids {
                    self.note_loose(id);
                }
            }
        }
    }

    /// Notes that a held message may be in no window, as the newest such.
    pub(super) fn note_loose(&mut self, id: MessageId) {
        self.loose.put_last(id, ());
        self.trim_loose();
    }

    /// Forgets the loose messages longest so past `LOOSE_MESSAGES_MAX`. One a window holds after
    /// all is loose no longer; one something shows takes its turn again as the newest.
    fn trim_loose(&mut self) {
        let over = self.loose.len().saturating_sub(LOOSE_MESSAGES_MAX);
        for _ in 0..over {
            let Some((id, ())) = self.loose.pop_oldest() else {
                break;
            };
            let Some(message) = self.messages.get(&id) else {
                continue;
            };
            let windowed = self
                .windows
                .get(&message.channel_id)
                .is_some_and(|window| window.ids.binary_search(&id).is_ok());
            if windowed {
                continue;
            }
            if self.shown(&Topic::Message(id)) {
                self.loose.put_last(id, ());
            } else {
                self.evict_message(id);
            }
        }
    }

    // Arrivals and departures

    pub(super) fn note_arrival(&mut self, id: MessageId) {
        let now = (self.now)();
        self.arrivals.insert(id, now);
        trim_arrivals(&mut self.arrivals);
    }

    pub(super) fn note_departure(&mut self, id: MessageId) {
        let now = (self.now)();
        self.departures.insert(id, now);
        trim_arrivals(&mut self.departures);
    }

    // Attachments

    pub(super) fn put_attachment(&mut self, mut attachment: Attachment) {
        let id = attachment.id;
        if attachment.preview.is_none() {
            attachment.preview = self
                .attachments
                .get(&id)
                .and_then(|held| held.preview.clone());
        }
        self.attachments.insert(id, attachment);
        self.missing.shift_remove(&Missing::Attachment(id));
        self.touch(Topic::Attachment(id));
    }

    /// Forgets the attachments let go of during the batch ending (`let_go`), but those a record
    /// still held names or something shows. One file may be named by several records: its
    /// uploader may post it again, and a held or scheduled message names its files until it is
    /// posted. One forgotten is read again on demand by whatever shows it next.
    pub(super) fn forget_unnamed_attachments(&mut self) {
        if self.let_go.is_empty() {
            return;
        }
        let named: HashSet<AttachmentId> = self
            .messages
            .values()
            .flat_map(|message| &message.attachments)
            .chain(
                self.held_messages
                    .values()
                    .flat_map(|entry| &entry.message.attachments),
            )
            .chain(
                self.scheduled_messages
                    .values()
                    .flat_map(|scheduled| &scheduled.attachments),
            )
            .chain(
                self.warned
                    .values()
                    .flat_map(|kept| kept.message.attachments.iter().chain(kept.removed())),
            )
            .copied()
            .collect();
        for id in std::mem::take(&mut self.let_go) {
            if !named.contains(&id)
                && !self.shown(&Topic::Attachment(id))
                && self.attachments.remove(&id).is_some()
            {
                self.touch(Topic::Attachment(id));
            }
        }
    }

    // Reactions

    /// Installs the reactions a message read brought for `messages`, replacing what was held for
    /// each; a message the read brought no summary for has none. `since` is as `ingest`'s.
    pub fn set_reactions(
        &mut self,
        messages: &[MessageId],
        summaries: Vec<ReactionSummary>,
        since: Option<i64>,
    ) {
        self.batch(|store| {
            let mut by_message: HashMap<MessageId, Reactions> = HashMap::new();
            for summary in summaries {
                by_message.entry(summary.message_id).or_default().insert(
                    summary.emoji,
                    EmojiReactions {
                        count: summary.count,
                        me: summary.me,
                        users: summary.users,
                    },
                );
            }
            for id in messages {
                if !store.fresh(Touched::Reactions(*id), since) {
                    continue;
                }
                match by_message.remove(id) {
                    None => {
                        if store.reactions.remove(id).is_none() {
                            continue;
                        }
                    }
                    Some(reactions) => {
                        store.reactions.insert(*id, reactions);
                    }
                }
                store.touch(Topic::Reactions(*id));
            }
        });
    }

    /// Counts one person's reaction in or out. The caller's own reaction is applied from the
    /// request's answer and again from its event, so a second telling of it changes nothing;
    /// anyone else's arrives once, as an event.
    pub(super) fn apply_reaction(
        &mut self,
        message: MessageId,
        emoji: String,
        user: UserId,
        added: bool,
    ) {
        // The server leaves out the reactions of those the caller blocked, and so does the
        // stream.
        if self.blocked.contains(&user) {
            return;
        }
        // A message not held has no summary to count in or out of: the read that brings the
        // message brings its reactions whole (`set_reactions`), and nothing drops a summary kept
        // for a message that never comes.
        if !self.messages.contains_key(&message) {
            return;
        }
        let mine = Some(user) == self.my_user_id;
        let reactions = self.reactions.entry(message).or_default();
        let summary = reactions.get(&emoji);
        let counted = summary.is_some_and(|summary| {
            if mine {
                summary.me
            } else {
                summary.users.contains(&user)
            }
        });
        // Told twice. Whether someone else beyond the named few already reacted cannot be told,
        // but their events arrive once.
        let unchanged = (added && counted)
            // The caller's own reaction, already gone.
            || (!added && mine && !counted)
            || (!added && summary.is_none());
        if !unchanged {
            if added {
                let summary = reactions.entry(emoji).or_insert(EmojiReactions {
                    count: 0,
                    me: false,
                    users: Vec::new(),
                });
                summary.count += 1;
                summary.me |= mine;
                if summary.users.len() < REACTION_SUMMARY_USERS {
                    summary.users.push(user);
                }
            } else if let Some(summary) = reactions.get_mut(&emoji) {
                if summary.count <= 1 {
                    reactions.shift_remove(&emoji);
                } else {
                    summary.count -= 1;
                    summary.me &= !mine;
                    summary.users.retain(|id| *id != user);
                }
            }
        }
        if reactions.is_empty() {
            self.reactions.remove(&message);
        }
        if unchanged {
            return;
        }
        self.touch_record(Touched::Reactions(message));
        self.touch(Topic::Reactions(message));
    }
}

/// Forgets the oldest of `times` past `MAX_ARRIVALS`.
fn trim_arrivals(times: &mut IndexMap<MessageId, i64>) {
    if times.len() > MAX_ARRIVALS {
        times.shift_remove_index(0);
    }
}
