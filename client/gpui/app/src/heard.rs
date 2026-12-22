//! A message as a screen reader says it where focus lands on it: one string holding what a
//! sighted reader takes from it at a glance. Who wrote it comes first and what it answers next,
//! then its text, what it carries (pictures by their descriptions, files, a poll, a card, link
//! cards, the messages it links to), what has become of it (edited, pinned, reactions, replies),
//! and when it was sent. A row of a conversation is a control of its own to a screen reader, which
//! says a control's name and nothing within it, so whatever the name leaves out is never spoken.
//!
//! Everything is read from the records, never from what is drawn, so a row out of view is said as
//! one on screen. What a spoiler hides is said only once the reader reveals it.

use crate::announce::author_of;
use crate::markdown::{SpoilerKey, vouched, words};
use crate::replies::{Original, person_name};
use aspen_client_core::emoji::custom_id_of;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::media::{Shown, Sorted};
use aspen_client_core::plugins::plugin_text;
use aspen_client_core::polls::{self, choice_name};
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_client_markup::{Document, KnownHosts};
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{AttachmentId, ChannelId, CommunityId, CustomEmojiId, MessageId, PollId};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

/// How many of a message's emoji reactions are said, the most used first; the rest are counted.
const SAID_REACTIONS: usize = 5;

/// What a message is read with, for saying it.
pub(crate) struct Teller<'a> {
    pub store: &'a RecordStore,
    /// Asked for whom tags name and what links lead to, where the store lacks them.
    pub sync: &'a Sync,
    /// The community whose nicknames, roles, and emoji the message is read by; `None` in a DM.
    pub community: Option<CommunityId>,
    pub hosts: &'a KnownHosts,
    /// The spoilers the reader has revealed, in texts and on the message's files.
    pub revealed: &'a HashSet<SpoilerKey>,
    pub revealed_files: Option<&'a HashSet<AttachmentId>>,
    /// Whether the deployment's files may be read over plain HTTP (`media_url`).
    pub loopback: bool,
    /// Writes a moment, in milliseconds since the epoch, as the reader's clock shows it.
    pub time: &'a dyn Fn(i64) -> String,
    /// A message's text as it was parsed.
    pub document: &'a dyn Fn(&Message) -> Rc<Document>,
}

/// A message as it is said, in the parts it is said in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Heard {
    /// Who wrote it; `None` for a notice, whose text names whom it is about.
    author: Option<String>,
    /// What it says and carries, which only its author's edit changes.
    content: Vec<String>,
    /// What has become of it, which other people change as they please.
    since: Vec<String>,
    /// When it was sent.
    sent: String,
    /// The other messages it was read from: the one it answers or echoes, and those it links to.
    pub from: Vec<MessageId>,
    /// The thread whose replies it counts.
    pub thread: Option<ChannelId>,
    /// When what it says next changes with time alone, as a poll's time left does; it is read
    /// again then.
    pub until: Option<Instant>,
}

impl Heard {
    /// A row told of before its message could be read: who wrote it, and when.
    pub fn unread(author: String, sent: String) -> Heard {
        Heard {
            author: Some(author),
            sent,
            ..Heard::default()
        }
    }

    #[cfg(test)]
    pub fn of(author: &str, content: &[&str], since: &[&str], sent: &str) -> Heard {
        let owned = |parts: &[&str]| parts.iter().map(|part| (*part).to_owned()).collect();
        Heard {
            author: Some(author.to_owned()),
            content: owned(content),
            since: owned(since),
            sent: sent.to_owned(),
            ..Heard::default()
        }
    }

    /// The whole of it, as a row is named.
    pub fn whole(&self) -> String {
        joined(
            self.author
                .iter()
                .chain(&self.content)
                .chain(&self.since)
                .chain([&self.sent])
                .cloned(),
        )
    }

    /// What it says and carries, without who wrote it, what became of it, or when.
    pub fn body(&self) -> String {
        joined(self.content.iter().cloned())
    }

    /// Who wrote it and what it says, as it is read out arriving.
    pub fn announced(&self) -> String {
        match &self.author {
            Some(author) => tr::notifications::announced(author, self.body()),
            None => self.body(),
        }
    }

    /// Whether `other` says the same thing by the same person: they differ at most in what has
    /// become of the message.
    pub fn says_the_same(&self, other: &Heard) -> bool {
        self.author == other.author && self.content == other.content
    }
}

impl Teller<'_> {
    /// `message` as it is said.
    pub fn heard(&self, message: &Message) -> Heard {
        let sent = (self.time)(message.timestamp.timestamp_millis());
        if let Some(notice) = crate::notices::words(message, self.community, self.store) {
            return Heard {
                content: vec![notice],
                sent,
                ..Heard::default()
            };
        }
        let mut content = Vec::new();
        content.extend(message.reply_to.and_then(|to| self.reply(to)));
        self.contents(message, &mut content);
        Heard {
            author: Some(self.author(message)),
            content,
            since: self.since(message),
            until: self
                .changes_in(message)
                .map(|left| Instant::now() + Duration::from_millis(left.unsigned_abs())),
            sent,
            from: message
                .reply_to
                .into_iter()
                .chain(message.echo_of)
                .chain(message.linked_messages.iter().copied())
                .collect(),
            thread: message.thread,
        }
    }

    /// `message` as it is said outside its own conversation: of one by someone the reader blocked,
    /// only who wrote it, that it is blocked, and when it was sent.
    pub fn quoted(&self, message: &Message) -> Heard {
        if !self.store.silenced(message.author) {
            return self.heard(message);
        }
        Heard {
            author: Some(self.author(message)),
            content: vec![tr::blocking::blocked_messages(1)],
            sent: (self.time)(message.timestamp.timestamp_millis()),
            ..Heard::default()
        }
    }

    /// Who wrote `message`, with what their header shows beside their name.
    fn author(&self, message: &Message) -> String {
        let name = author_of(message, self.community, self.store);
        let badge = self.store.user(message.author).and_then(|author| {
            if author.bot {
                Some(tr::bots::badge())
            } else if author.system {
                Some(tr::system::badge())
            } else {
                None
            }
        });
        let sent_to = message
            .command_bot
            .filter(|_| message.kind == MessageKind::Command)
            .and_then(|bot| person_name(bot, self.community, self.store))
            .map(tr::commands::sent_to);
        let echoed = (message.kind == MessageKind::ThreadEcho).then(tr::threads::replied_in_thread);
        joined([Some(name), badge, sent_to, echoed].into_iter().flatten())
    }

    /// Whom a reply answers; `None` while the message it answers is on its way.
    fn reply(&self, original: MessageId) -> Option<String> {
        match Original::of(original, self.store) {
            Original::Shown(original) | Original::Blocked(original) => Some(
                tr::replies::replying_to_name(author_of(original, self.community, self.store)),
            ),
            Original::Deleted => Some(tr::replies::deleted()),
            Original::Unavailable => Some(tr::replies::unavailable()),
            Original::Loading => None,
        }
    }

    fn contents(&self, message: &Message, said: &mut Vec<String>) {
        let media =
            crate::attachments::contents(message, self.store, Some(self.sync), self.loopback);
        if let Some(warning) = message
            .warning
            .as_ref()
            .filter(|_| message.kind == MessageKind::Warning)
        {
            said.push(tr::reports::warning_label());
            said.push(crate::manage::warning::about_what(warning, self.store));
        }
        let echoed = message
            .echo_of
            .filter(|_| message.kind == MessageKind::ThreadEcho);
        match echoed {
            Some(reply) => said.extend(match self.store.message(reply) {
                Some(reply) => Some(self.text(reply)),
                None => self
                    .store
                    .missing(aspen_client_core::store::Missing::Message(reply))
                    .then(tr::threads::reply_deleted),
            }),
            None if media.picture_only => {}
            None => said.push(self.text(message)),
        }
        if message.kind == MessageKind::Poll {
            said.extend(message.poll.and_then(|poll| self.poll(poll)));
        }
        said.extend(self.card(message));
        self.files(&media.sorted, said);
        said.extend(
            media
                .cards
                .iter()
                .filter(|(_, covered)| !covered)
                .filter_map(|(preview, _)| preview.title.as_deref())
                .map(|title| tr::heard::preview(on_one_line(title))),
        );
        said.extend(
            message
                .linked_messages
                .iter()
                .filter_map(|id| self.linked(*id)),
        );
        said.retain(|part| !part.is_empty());
    }

    /// The text of `message`.
    pub fn text(&self, message: &Message) -> String {
        words(
            &(self.document)(message),
            message.id,
            vouched(self.store, message.author),
            self,
        )
    }

    /// What a poll's card says of it beneath its choices, as it says it: the votes cast, how it
    /// is answered, and how long it stays open.
    fn poll_state(&self, message: &Message) -> Vec<String> {
        let poll = message
            .poll
            .filter(|_| message.kind == MessageKind::Poll)
            .and_then(|poll| self.store.poll(poll));
        let Some(poll) = poll else {
            return Vec::new();
        };
        let now = self.sync.client().server_now_ms();
        let when = if polls::is_open(poll, now) {
            tr::poll::closes_in(polls::remaining_text(
                poll.closes_at.timestamp_millis(),
                now,
            ))
        } else {
            tr::poll::closed()
        };
        [
            Some(tr::poll::votes_total(polls::total_votes(poll))),
            poll.multiple_choice.then(tr::poll::multiple_tag),
            poll.anonymous.then(tr::poll::anonymous_tag),
            Some(when),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// How many milliseconds until what `message` says changes with time alone: a poll's time
    /// left, while it is open.
    fn changes_in(&self, message: &Message) -> Option<i64> {
        let poll = message
            .poll
            .filter(|_| message.kind == MessageKind::Poll)
            .and_then(|poll| self.store.poll(poll))
            .filter(|poll| poll.closed_at.is_none())?;
        let now = self.sync.client().server_now_ms();
        polls::remaining_text_changes_in(poll.closes_at.timestamp_millis(), now)
    }

    fn poll(&self, poll: PollId) -> Option<String> {
        let poll = self.store.poll(poll)?;
        let answers = poll.options.len() + poll.write_ins.len();
        let options = (0..answers as u32)
            .filter_map(|index| choice_name(poll, index, |writer| self.store.silenced(writer)));
        Some(joined(
            std::iter::once(tr::poll::label(&poll.question)).chain(options),
        ))
    }

    fn card(&self, message: &Message) -> Option<String> {
        let card = message.card.as_ref()?;
        let plugin = self.store.plugin(&card.plugin)?;
        let title = card
            .title
            .as_ref()
            .map_or_else(|| plugin.name.clone(), |title| plugin_text(plugin, title));
        let fields = card.fields.iter().map(|field| {
            tr::heard::field(
                plugin_text(plugin, &field.label),
                crate::plugins::drawn::value_words(
                    &field.value,
                    plugin,
                    self.community,
                    self.store,
                    self.time,
                ),
            )
        });
        Some(joined(std::iter::once(title).chain(fields)))
    }

    fn files(&self, sorted: &Sorted, said: &mut Vec<String>) {
        let Sorted {
            pictures,
            files,
            texts,
            videos,
            sounds,
            unavailable,
            coming: _,
        } = sorted;
        let hidden = |id: AttachmentId| {
            !self
                .revealed_files
                .is_some_and(|revealed| revealed.contains(&id))
        };
        said.extend(pictures.iter().map(|picture| {
            if picture.spoiler && picture.attachment.is_none_or(hidden) {
                tr::heard::hidden_image()
            } else {
                tr::image_alt(on_one_line(
                    picture.description.as_deref().unwrap_or(&picture.name),
                ))
            }
        }));
        let named = |file: &Shown, name: fn(String) -> String| {
            if file.spoiler && hidden(file.id) {
                tr::heard::hidden_file()
            } else {
                name(on_one_line(
                    file.description.as_deref().unwrap_or(&file.file_name),
                ))
            }
        };
        said.extend(videos.iter().map(|file| named(file, tr::heard::video)));
        said.extend(sounds.iter().map(|file| named(file, tr::heard::audio)));
        said.extend(
            texts
                .iter()
                .map(|text| &text.file)
                .chain(files)
                .map(|file| named(file, tr::heard::file)),
        );
        said.extend(unavailable.iter().map(|_| tr::attachment_unavailable()));
    }

    /// A message `linked` to beneath another: its author, text, and files, as its frame shows them,
    /// its spoilered files always covered; or that it is blocked where the reader blocked its
    /// author.
    fn linked(&self, linked: MessageId) -> Option<String> {
        use aspen_client_api::LinkedState;
        let link = self.store.linked_message(linked)?;
        match (link.state, self.store.message(linked)) {
            (LinkedState::Available, Some(found)) => {
                let teller = Teller {
                    community: link.community,
                    revealed_files: None,
                    ..*self
                };
                let media =
                    crate::attachments::contents(found, self.store, Some(self.sync), self.loopback);
                let mut said = Vec::new();
                if self.store.silenced(found.author) {
                    said.push(tr::blocking::blocked_messages(1));
                } else {
                    if !media.picture_only {
                        said.push(teller.text(found));
                    }
                    teller.files(&media.sorted, &mut said);
                }
                said.retain(|part| !part.is_empty());
                Some(tr::heard::quoting(
                    author_of(found, link.community, self.store),
                    joined(said),
                ))
            }
            (LinkedState::Deleted, _) | (LinkedState::Available, None) => {
                Some(tr::reports::embed_deleted())
            }
            // A state this build cannot read is taken as one the reader cannot follow.
            (LinkedState::Unavailable | LinkedState::Unrecognized, _) => {
                Some(tr::reports::embed_unavailable())
            }
        }
    }

    /// What has become of `message` since it was sent.
    fn since(&self, message: &Message) -> Vec<String> {
        let store = self.store;
        let mut said = Vec::new();
        said.extend(self.poll_state(message));
        if store.mentions_me(message) {
            said.push(tr::heard::tags_you());
        }
        if message.edited_at.is_some() {
            said.push(tr::heard::edited());
        }
        said.extend(crate::plugins::drawn::altered_words(message, store));
        if store
            .pins(message.channel_id)
            .is_some_and(|pins| pins.iter().any(|pin| pin.message_id == message.id))
        {
            said.push(tr::heard::pinned());
        }
        if store.is_saved(message.id) {
            said.push(tr::saved::marker());
        }
        said.extend(crate::plugins::drawn::note_words(message, store));
        said.extend(self.reactions(message.id));
        said.extend(
            message
                .thread
                .and_then(|thread| store.channel(thread))
                .map(|thread| thread.reply_count)
                .filter(|count| *count > 0)
                .map(|count| tr::threads::replies(u64::from(count.unsigned_abs()))),
        );
        said
    }

    fn reactions(&self, message: MessageId) -> Option<String> {
        let reactions = self
            .store
            .reactions(message)
            .filter(|reactions| !reactions.is_empty())?;
        let mut entries: Vec<_> = reactions.iter().collect();
        entries.sort_by_key(|(_, reactions)| Reverse(reactions.count));
        let more = entries.len().saturating_sub(SAID_REACTIONS);
        let mut said: Vec<String> = entries
            .into_iter()
            .take(SAID_REACTIONS)
            .map(|(emoji, reactions)| {
                let named = match custom_id_of(emoji) {
                    Some(id) => self.custom_emoji(id),
                    None => emoji.clone(),
                };
                tr::heard::reaction(named, reactions.count)
            })
            .collect();
        if more > 0 {
            said.push(tr::more_reactions(more as u64));
        }
        Some(tr::heard::reactions(said.join(", ")))
    }

    /// A custom emoji by its name, as its picture is read out.
    pub fn custom_emoji(&self, id: CustomEmojiId) -> String {
        self.store
            .custom_emoji_by_id(id)
            .filter(|emoji| Some(emoji.community) == self.community)
            .map_or_else(tr::emoji::unknown, |emoji| format!(":{}:", emoji.name))
    }
}

/// `parts` said one after another, those with nothing to say left out: parted by a comma, for the
/// pause a voice makes at one, but where a part ends with a mark a voice pauses at already. The
/// direction marks of the catalogue's strings, which a screen reader may name, are left out.
pub(crate) fn joined(parts: impl IntoIterator<Item = String>) -> String {
    let mut whole = String::new();
    for part in parts.into_iter().filter(|part| !part.trim().is_empty()) {
        if let Some(last) = whole.chars().next_back() {
            whole.push_str(if pauses(last) { " " } else { ", " });
        }
        whole.push_str(i18n::inside(part).trim());
    }
    whole
}

/// Whether a voice pauses at `mark`: the marks that end a sentence or a clause in the scripts
/// that have their own.
fn pauses(mark: char) -> bool {
    matches!(
        mark,
        '.' | ','
            | ':'
            | ';'
            | '!'
            | '?'
            | '…'
            | '،'
            | '؛'
            | '؟'
            | '۔'
            | '।'
            | '॥'
            | '。'
            | '、'
            | '，'
            | '！'
            | '？'
            | '：'
            | '；'
            | '։'
            | '።'
            | '។'
            | '။'
    )
}

/// `text` with each stretch of white space, its line breaks among them, one space: a name read
/// out has no lines.
pub(crate) fn on_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{Heard, joined};

    #[test]
    fn parts_are_parted_where_a_voice_would_not_pause() {
        let said = |parts: &[&str]| joined(parts.iter().map(|part| (*part).to_owned()));
        assert_eq!(said(&["Ada", "Hello", "today"]), "Ada, Hello, today");
        assert_eq!(
            said(&["Ada", "Really?", "Yes.", "today"]),
            "Ada, Really? Yes. today"
        );
        assert_eq!(
            said(&["سلمى", "كيف حالك؟", "اليوم"]),
            "سلمى, كيف حالك؟ اليوم"
        );
        assert_eq!(said(&["", "Ada", "  ", "today"]), "Ada, today");
    }

    #[test]
    fn what_becomes_of_a_message_does_not_change_what_it_says() {
        let heard = Heard::of("Ada", &["Hello"], &[], "today");
        assert!(heard.says_the_same(&Heard::of("Ada", &["Hello"], &["Pinned"], "today")));
        assert!(!heard.says_the_same(&Heard::of("Ada", &["Hello!"], &[], "today")));
        assert_eq!(heard.announced(), "Ada: Hello");
    }
}
