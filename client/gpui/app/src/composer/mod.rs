//! The message box (`Composer.tsx`) and what sits around it: the line of who else is typing,
//! with the channel's mana over it, the caller's messages the deployment holds, the reply bar,
//! completions for tags, and the note on the text's length. The conversation's message list is
//! above it (`conversation`).
//!
//! Enter sends and Shift+Enter writes a new line. The box keeps its text with what was picked in
//! it (`PickedText`): each edit of the box's is carried to the picks by where it fell, and edits
//! the box makes itself (a pick, an emoticon becoming its emoji) are written to `written` first
//! and then to the input, whose change then finds nothing new. What is written is kept as a
//! draft per account and channel (`Drafts`), noted on every change and kept a moment later and
//! when the box goes. Words after `@` and `:` complete to tags and emoji in one list
//! (`completions`), and a text beginning with `/` to bots' commands and their arguments, which
//! sending invokes (`commands`). Others hear the caller is typing as the text changes, and that
//! they stopped once it is empty, sent, or the box goes; a draft the box opens with is not typing.
//! Sending posts the text as the server reads it (picks as references, an emoticon left at its
//! end as its emoji), with the files in the tray above the box (`attaching`), and empties the box
//! once the deployment has the message, posted or held. Where the caller may not post, the box
//! gives way to a note saying so, or in a DM with someone the caller blocked, to a note offering
//! to unblock them, or in the system account's DM, to a note that its notices are not answered;
//! the typing line stays.
//!
//! In a thread, a checkbox offers to show the reply in the parent channel too. A box made with
//! [`Composer::new_thread`] writes the first reply of a thread not made yet, which sending makes:
//! it is kept as a draft of its own (`thread-of:{message}`), tells no one the caller is typing,
//! since there is nowhere yet for them to be typing in, and holds what the deployment holds of it
//! under the message ([`HeldPlace::ThreadOf`]).

mod attaching;
mod closed;
mod commands;
mod completions;
pub(crate) mod describe;
mod emoji_completion;
mod emoticons;
mod held;
mod keyboard;
mod mana;
mod reply_bar;
mod scheduled;
pub(crate) use scheduled::line_of;
mod scheduling;
mod tagging;
mod typing;

use crate::failure::failure_text;
use crate::foot::{CONTROL, FORM_PAD_BOTTOM, FORM_PAD_TOP};
use crate::gallery::Gallery;
use crate::icons::Icon;
use crate::media::{Arrived, Media};
use crate::message_text::{self, MessageText};
use aspen_client_api::ScheduledMessageCreateRequestContent;
use aspen_client_core::composer::drafts::{Draft, Drafts};
use aspen_client_core::composer::picks::{PickedText, encode_picked, trim_picked};
use aspen_client_core::composer::{LengthNote, message_length};
use aspen_client_core::dms::dm_title_of;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Runtime as _;
use aspen_client_core::notify_rules::is_dm;
use aspen_client_core::preferences::EMOTICON_EMOJI;
use aspen_client_core::store::{HeldPlace, RecordStore, Topic};
use aspen_client_core::sync::{Reply, Sync, UploadKey, Viewing};
use aspen_client_core::threads::echo_target;
use aspen_client_io::Io;
use aspen_client_markup::reply_preview::encode_custom_emoji;
use aspen_wire::permissions::Permissions;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use chrono::{DateTime, Utc};
use emoji_completion::EmojiCompleting;
use emoticons::Emoticons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as Glyph, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;
use tagging::Tagging;

/// How long typing pauses before the draft is kept.
const DRAFT_SAVE_DELAY: Duration = Duration::from_millis(400);
/// The box's own padding and border on either side, which its placeholder is set within.
const BOX_INSET: Pixels = px(11.);

pub struct Composer {
    this: WeakEntity<Composer>,
    sync: Sync,
    io: Io,
    drafts: Drafts,
    /// Where the box posts: the channel or thread, or, for a thread not made yet, the channel it
    /// is made in, whose permissions are the thread's.
    channel: ChannelId,
    /// The message whose thread the box starts with its first reply; `None` for a box that
    /// posts in `channel` itself.
    starts_thread_of: Option<MessageId>,
    /// The account the draft is kept for; `None` while the caller's record is not known, when
    /// nothing is kept.
    me: Option<String>,
    input: Entity<TextareaState>,
    /// The box's text and what was picked in it, as last seen or written.
    written: PickedText,
    /// Where the caret stands in the box, in bytes.
    caret: usize,
    /// What the text replies to, shown over the box until it is sent or cancelled.
    reply: Option<Reply>,
    /// Whether a reply in a thread is shown in the parent channel too; carried in the draft, and
    /// offered only in a thread.
    echo: bool,
    /// The draft's scheduled time, carried while the box does not offer it.
    scheduled_for: Option<i64>,
    /// The files the next message carries, in the order attached.
    files: Vec<attaching::Pending>,
    next_file: u64,
    /// The box's pictures open over the window.
    gallery: Option<Entity<Gallery>>,
    sending: bool,
    /// Whether sending was asked for while a file's picture was measured, before its upload
    /// began; it goes once every file has begun.
    send_waiting: bool,
    /// Why the last send failed, shown until the next, or until the last of this place's held
    /// messages that failed is dealt with.
    error: Option<String>,
    /// How many of this place's held messages had failed when the box last looked.
    failures_seen: usize,
    /// The text others were last told of: typing while it is not blank.
    typed: String,
    emoticons: Emoticons,
    tagging: Tagging,
    emoji_completing: EmojiCompleting,
    commanding: commands::Commanding,
    keyboard: Option<keyboard::Keyboard>,
    /// The list of what is scheduled here, while it is open, which follows the store.
    scheduled_list: Option<WeakEntity<scheduled::ScheduledList>>,
    held: held::Rows,
    mana: mana::Bar,
    keep_soon: Option<Task<()>>,
    /// The size and spacing the reader chose for messages, which the box is drawn at.
    text: MessageText,
    /// What the box says while empty, where the place it stands in says it otherwise
    /// ([`Composer::set_placeholder`]).
    placeholder: Option<String>,
    /// Who else is typing here; `None` in a thread not made yet.
    _typing: Option<Viewing>,
    _input_events: Subscription,
    _caret: Subscription,
    _arrivals: Subscription,
    _release: Subscription,
    _text_size: [Subscription; 2],
}

impl Composer {
    pub fn new(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(sync, io, drafts, channel, None, window, cx)
    }

    /// The box writing the first reply of `starter`'s thread, which is made in `channel`.
    pub fn new_thread(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        channel: ChannelId,
        starter: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(sync, io, drafts, channel, Some(starter), window, cx)
    }

    fn build(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        channel: ChannelId,
        starts_thread_of: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = sync.store().my_user_id().map(|me| me.0.to_string());
        let draft = me
            .as_deref()
            .and_then(|me| drafts.read(me, &draft_place(channel, starts_thread_of)))
            .unwrap_or_default();
        let text = draft.held.text.clone();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true);
            if !text.is_empty() {
                let end = text.len();
                input.set_value(text, window, cx);
                input.set_selected_range(end..end, cx);
            }
            input
        });
        let input_events =
            cx.subscribe_in(
                &input,
                window,
                |composer, _, event, window, cx| match event {
                    InputEvent::Change => composer.edited(window, cx),
                    InputEvent::PressEnter { shift: false, .. } => composer.send(window, cx),
                    InputEvent::Blur => composer.emoticons.forget(),
                    InputEvent::PressEnter { shift: true, .. } | InputEvent::Focus => {}
                },
            );
        // The caret moves with no change of text too; completions follow it.
        let caret_watch = cx.observe(&input, |composer, input, cx| {
            let caret = input.read(cx).cursor();
            if caret != composer.caret {
                composer.caret = caret;
                cx.notify();
            }
        });
        if sync.client().known_limits().is_none() {
            let client = sync.client().clone();
            cx.spawn(async move |composer, cx| {
                if client.deployment_profile().await.is_ok() {
                    let _ = composer.update(cx, |_, cx| cx.notify());
                }
            })
            .detach();
        }
        let failures_seen = failures(&sync.store(), held_place(channel, starts_thread_of));
        let typing = starts_thread_of
            .is_none()
            .then(|| sync.watch_typing(channel));
        let caret = draft.held.text.len();
        Media::install(&io, cx);
        let arrivals = Media::global(cx).arrivals().clone();
        let arrivals = cx.subscribe(&arrivals, |composer, _, Arrived(url), cx| {
            if composer.shows_picture(url) {
                cx.notify();
            }
        });
        // A box that goes keeps its draft at once, its arrived files in it, and then lets go of
        // its uploads; dropping it has no `App` to do so with.
        let release = cx.on_release(|composer, cx| {
            if composer.keep_soon.take().is_some() {
                composer.keep();
            }
            composer.let_go_of_files(cx);
        });
        let text = MessageText::current(cx);
        let mut composer = Composer {
            this: cx.entity().downgrade(),
            sync,
            io,
            drafts,
            channel,
            starts_thread_of,
            me,
            input,
            typed: draft.held.text.clone(),
            emoticons: Emoticons::default(),
            written: draft.held,
            caret,
            reply: draft.reply,
            echo: draft.echo,
            scheduled_for: draft.scheduled_for,
            files: Vec::new(),
            next_file: 0,
            gallery: None,
            sending: false,
            send_waiting: false,
            error: None,
            failures_seen,
            tagging: Tagging::default(),
            emoji_completing: EmojiCompleting::default(),
            commanding: commands::Commanding::default(),
            keyboard: None,
            scheduled_list: None,
            held: held::Rows::default(),
            mana: mana::Bar::default(),
            keep_soon: None,
            text,
            placeholder: None,
            _typing: typing,
            _input_events: input_events,
            _caret: caret_watch,
            _arrivals: arrivals,
            _release: release,
            _text_size: message_text::observe(cx, |composer: &mut Composer, cx| {
                composer.text = MessageText::current(cx);
                cx.notify();
            }),
        };
        composer.files_of_draft(draft.attachments);
        composer
    }

    /// Follows what the store changed: a refusal shown goes once the last of this place's held
    /// messages that failed is dealt with.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        let place = self.held_place();
        if topics.contains(&place.topic()) {
            let failures = failures(&self.sync.store(), place);
            if failures != self.failures_seen {
                self.failures_seen = failures;
                if failures == 0 {
                    self.error = None;
                }
            }
            self.held.retain(&self.sync.store(), place);
        }
        if topics.contains(&Topic::Uploads) {
            self.uploads_changed(cx);
        }
        if topics.contains(&Topic::Commands(self.channel)) {
            self.load_commands_if_needed();
        }
        if topics.contains(&Topic::Scheduled(self.channel))
            && let Some(list) = self.scheduled_list.as_ref().and_then(WeakEntity::upgrade)
        {
            list.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    /// Makes what is written here reply to `message`, tagging its author unless the writer
    /// turns that off, and puts the keyboard in the box.
    pub fn reply_to(&mut self, reply: Reply, window: &mut Window, cx: &mut Context<Self>) {
        self.reply = Some(reply);
        self.note_draft(cx);
        self.focus(window, cx);
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// The community whose people and roles the box names: the channel's, or for a thread its
    /// parent's; `None` in a DM.
    fn community(&self, store: &RecordStore) -> Option<CommunityId> {
        let channel = store.channel(self.channel)?;
        match channel.parent_channel {
            Some(parent) => store.channel(parent)?.community,
            None => channel.community,
        }
    }

    /// Whether the box writes in a thread, made or not.
    fn in_thread(&self, store: &RecordStore) -> bool {
        self.starts_thread_of.is_some()
            || store
                .channel(self.channel)
                .is_some_and(|channel| channel.parent_channel.is_some())
    }

    /// Whether the caller may post here: send messages, or in a thread, send in threads, and
    /// to start one, start threads too.
    pub fn may_post(&self, store: &RecordStore) -> bool {
        let needs = match self.starts_thread_of {
            Some(_) => Permissions::SEND_IN_THREADS | Permissions::START_THREADS,
            None if self.in_thread(store) => Permissions::SEND_IN_THREADS,
            None => Permissions::SEND_MESSAGES,
        };
        store.channel_access(self.channel).contains(needs)
    }

    fn held_place(&self) -> HeldPlace {
        held_place(self.channel, self.starts_thread_of)
    }

    /// How the channel the reply also shows in is named, `#name` or this conversation, while the
    /// box writes in a thread; `None` elsewhere.
    fn echo_target(&self, store: &RecordStore) -> Option<String> {
        let parent = match self.starts_thread_of {
            Some(_) => self.channel,
            None => store.channel(self.channel)?.parent_channel?,
        };
        Some(echo_target(store, parent))
    }

    /// What the box says while empty: Reply… in a thread, Message and the people in a DM, and
    /// Message and the channel's name elsewhere.
    fn placeholder(&self, store: &RecordStore) -> String {
        if let Some(placeholder) = &self.placeholder {
            return placeholder.clone();
        }
        if self.in_thread(store) {
            return tr::threads::placeholder();
        }
        match store.channel(self.channel) {
            Some(channel) if is_dm(channel) => tr::dms::placeholder(dm_title_of(store, channel)),
            Some(channel) => tr::message_placeholder(&channel.name),
            None => tr::message_placeholder(""),
        }
    }

    /// Says `placeholder` while empty, in place of what its channel's box says: a thread's box
    /// in the activity feed says it replies in the thread.
    pub fn set_placeholder(&mut self, placeholder: String) {
        self.placeholder = Some(placeholder);
    }

    /// The box's edit, taken in: the picks carried to the new text, and an emoticon just ended
    /// turned into its emoji, which the box is then made to show.
    fn edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (value, caret, composing) = {
            let input = self.input.read(cx);
            (
                input.value().to_string(),
                input.cursor(),
                input.is_composing(),
            )
        };
        self.caret = caret;
        if value != self.written.text {
            let (written, conversion) =
                self.emoticons
                    .typed(&self.written, &value, caret, !composing && self.converts());
            self.written = written;
            if let Some(conversion) = conversion {
                self.caret = conversion.caret;
                let emoji =
                    conversion.held.text[conversion.emoji.start..conversion.emoji.end].to_owned();
                self.input.update(cx, |input, cx| {
                    input
                        .set_selected_range(conversion.emoticon.start..conversion.emoticon.end, cx);
                    input.replace(emoji, window, cx);
                    input.set_selected_range(conversion.caret..conversion.caret, cx);
                });
            }
        }
        self.after_edit(cx);
    }

    /// Backspace straight after an emoticon became its emoji puts the emoticon back as it was
    /// typed, deleting nothing; whether it did.
    fn take_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (text, selected) = {
            let input = self.input.read(cx);
            (input.value().to_string(), input.selected_range())
        };
        let Some(conversion) = self.emoticons.take_back(&text, selected) else {
            return false;
        };
        let emoticon =
            conversion.typed.text[conversion.emoticon.start..conversion.emoticon.end].to_owned();
        self.written = conversion.typed.clone();
        self.caret = conversion.typed_caret;
        self.input.update(cx, |input, cx| {
            input.set_selected_range(conversion.emoji.start..conversion.emoji.end, cx);
            input.replace(emoticon, window, cx);
            input.set_selected_range(conversion.typed_caret..conversion.typed_caret, cx);
        });
        true
    }

    /// What follows any change of what is written: others told whether the caller is typing,
    /// completions searched for, and the draft noted.
    fn after_edit(&mut self, cx: &mut Context<Self>) {
        if self.written.text != self.typed && self.starts_thread_of.is_none() {
            self.typed.clone_from(&self.written.text);
            if self.typed.trim().is_empty() {
                self.sync.stop_typing(self.channel);
            } else {
                self.sync.note_typing(self.channel);
            }
        }
        self.load_commands_if_needed();
        self.search_members(cx);
        self.note_draft(cx);
        cx.notify();
    }

    fn place(&self) -> String {
        draft_place(self.channel, self.starts_thread_of)
    }

    fn draft(&self) -> Draft {
        Draft {
            held: self.written.clone(),
            attachments: self.arrived_files(),
            echo: self.echo,
            reply: self.reply,
            scheduled_for: self.scheduled_for,
        }
    }

    /// Notes the draft as it stands, and keeps it once typing pauses.
    fn note_draft(&mut self, cx: &mut Context<Self>) {
        let Some(me) = self.me.as_deref() else {
            return;
        };
        self.drafts.note(me, &self.place(), Some(&self.draft()));
        self.keep_soon = Some(cx.spawn(async move |composer, cx| {
            cx.background_executor().timer(DRAFT_SAVE_DELAY).await;
            let _ = composer.update(cx, |composer, _| composer.keep());
        }));
    }

    fn keep(&self) {
        if let Some(me) = self.me.as_deref() {
            self.drafts
                .write(me, &self.place(), Some(&self.draft()), self.io.now_ms());
        }
    }

    /// Whether typed emoticons become emoji: the account's "emoticons to emoji" preference,
    /// outside a command line.
    fn converts(&self) -> bool {
        !self.command_line() && self.sync.preferences().account(&EMOTICON_EMOJI)
    }

    /// The text as it is sent: trimmed, an emoticon left at its end as its emoji, each pick as
    /// its reference, and a custom emoji's `:name:` typed by hand looked up among the
    /// community's.
    fn encoded(&self, store: &RecordStore) -> String {
        let custom: Vec<(String, String)> = self
            .custom_emoji(store)
            .into_iter()
            .map(|emoji| (emoji.name.clone(), emoji.id.0.to_string()))
            .collect();
        encode_picked(
            &trim_picked(&if self.converts() {
                self.emoticons.outgoing(&self.written)
            } else {
                self.written.clone()
            }),
            |text| encode_custom_emoji(text, &custom),
        )
    }

    /// The deployment's limit on a message's characters, once known.
    fn max_length(&self) -> Option<usize> {
        self.sync
            .client()
            .known_limits()
            .and_then(|limits| usize::try_from(limits.message_chars).ok())
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending || (self.written.text.trim().is_empty() && !self.has_files_to_send()) {
            return;
        }
        let content = self.encoded(&self.sync.store());
        if self
            .max_length()
            .is_some_and(|max| message_length(&content) > max)
        {
            return;
        }
        if self.files_starting() {
            self.send_waiting = true;
            return;
        }
        let command = match self.command_to_send(window, cx) {
            commands::Sending::Message => None,
            commands::Sending::Command(command) => Some(command),
            commands::Sending::Stop => return,
        };
        let posting = match (command, self.starts_thread_of, self.scheduled_for) {
            (Some(command), starter, _) => Posting::Command(command, starter),
            // A thread not made yet is offered no time (`tools`), so its box holds none.
            (None, Some(starter), _) => Posting::StartThread(starter),
            // A time held schedules the message, files and all, rather than sending it now.
            (None, None, Some(at)) => match self.schedule_request(content.clone(), at, cx) {
                Some((content, send_at)) => Posting::Scheduled(content, send_at),
                None => return,
            },
            (None, None, None) if self.in_thread(&self.sync.store()) => Posting::InThread,
            (None, None, None) => Posting::InChannel,
        };
        self.sending = true;
        self.error = None;
        cx.notify();
        let (sync, channel, reply, echo) = (self.sync.clone(), self.channel, self.reply, self.echo);
        let named = self.files_named();
        let changes = self.unsaved_file_changes();
        cx.spawn_in(window, async move |composer, cx| {
            // Files still on their way go with the message all the same, named by the
            // attachments the deployment reserved for them: it holds the message until each has
            // arrived. One that could not be reserved is left out, and shows as failed.
            let mut attachments = Vec::new();
            let mut awaiting: Vec<UploadKey> = Vec::new();
            for file in named {
                match file {
                    attaching::Named::Arrived(attachment) => attachments.push(attachment),
                    attaching::Named::Uploading(upload) => {
                        if let Some(attachment) = sync.upload_reserved(upload).await {
                            attachments.push(attachment);
                            awaiting.push(upload);
                        }
                    }
                }
            }
            // Handed over before the message is sent, not once it has been: the box may be gone
            // by the time the deployment answers, and would let go of the uploads it still held.
            let _ = composer.update(cx, |composer, _| composer.hand_over(&awaiting));
            let mut sent = Ok(());
            for (attachment, change) in changes {
                if let Err(error) = sync.update_attachment(attachment, change).await {
                    sent = Err(error);
                    break;
                }
            }
            let sent = match (sent, posting) {
                (Err(error), _) => Err(error),
                (Ok(()), Posting::Scheduled(content, send_at)) => sync
                    .schedule_message(channel, content, attachments, send_at, reply)
                    .await
                    .map(|_| ()),
                (Ok(()), Posting::StartThread(starter)) => sync
                    .reply_in_thread(starter, content, attachments, echo)
                    .await
                    .map(|_| ()),
                (Ok(()), Posting::InThread) => sync
                    .send_in_thread(channel, content, attachments, reply, echo)
                    .await
                    .map(|_| ()),
                (Ok(()), Posting::InChannel) => sync
                    .send_message(channel, content, attachments, reply)
                    .await
                    .map(|_| ()),
                (Ok(()), Posting::Command(command, starter)) => {
                    commands::invoke(&sync, channel, starter, *command, attachments)
                        .await
                        .map(|_| ())
                }
            };
            let _ = composer.update_in(cx, |composer, window, cx| {
                composer.sending = false;
                match sent {
                    Ok(()) => composer.clear(window, cx),
                    Err(error) => {
                        composer.take_over(&awaiting, cx);
                        composer.error =
                            Some(failure_text(&error, composer.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Empties the box once what it held is sent, and forgets its draft.
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.written = PickedText::default();
        self.caret = 0;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tagging.reset();
        self.emoji_completing.reset();
        self.commanding.reset();
        self.emoticons.clear();
        self.reply = None;
        self.echo = false;
        self.scheduled_for = None;
        self.clear_files(cx);
        self.keep_soon = None;
        if let Some(me) = self.me.as_deref() {
            self.drafts.write(me, &self.place(), None, self.io.now_ms());
        }
        self.typed.clear();
        if self.starts_thread_of.is_none() {
            self.sync.stop_typing(self.channel);
        }
    }

    /// Escape in the box closes the completions first, then puts the emoji keyboard away, and
    /// then stops replying; whether it was taken.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.dismiss_completions(cx) {
            return true;
        }
        if self.keyboard_open() {
            self.close_keyboard(window, cx);
            return true;
        }
        if self.reply.take().is_some() {
            self.note_draft(cx);
            cx.notify();
            return true;
        }
        false
    }

    fn reply_bar(&self, store: &RecordStore, cx: &App) -> Option<AnyElement> {
        let reply = self.reply?;
        let (on_tag, on_cancel) = (self.this.clone(), self.this.clone());
        Some(
            reply_bar::Bar {
                reply,
                community: self.community(store),
                store,
                may_tag: store
                    .channel_access(self.channel)
                    .contains(Permissions::MENTION_MEMBERS),
                on_tag: Rc::new(move |tag, _, cx| {
                    let _ = on_tag.update(cx, |composer, cx| {
                        if let Some(reply) = composer.reply.as_mut() {
                            reply.tag = tag;
                            composer.note_draft(cx);
                            cx.notify();
                        }
                    });
                }),
                on_cancel: Rc::new(move |window, cx| {
                    let _ = on_cancel.update(cx, |composer, cx| {
                        composer.reply = None;
                        composer.note_draft(cx);
                        composer.focus(window, cx);
                        cx.notify();
                    });
                }),
            }
            .draw(cx),
        )
    }

    /// Beneath the box: nothing while the text is well within the deployment's limit, or while
    /// that is not known; a count of its characters once it nears it, and once over it, how far,
    /// while sending waits.
    fn length_note(note: LengthNote, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let (length, max, over) = match note {
            LengthNote::Quiet => return None,
            LengthNote::Count { length, max } => (length, max, false),
            LengthNote::Over { length, max } => (length, max, true),
        };
        Some(
            h_flex()
                .gap_2()
                .text_xs()
                .text_color(if over {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .when(over, |note| {
                    note.child(
                        div()
                            .id("message-too-long")
                            .role(Role::Alert)
                            .flex_1()
                            .child(tr::message_too_long(max, length - max))
                            .test_support(),
                    )
                })
                .child(div().ml_auto().child(tr::message_length_count(length, max)))
                .into_any_element(),
        )
    }

    /// The line of who else is typing, with the channel's mana lying over its top; nothing in a
    /// thread not made yet.
    fn typing_line(&mut self, store: &RecordStore, cx: &mut Context<Self>) -> AnyElement {
        if self.starts_thread_of.is_some() {
            return div().into_any_element();
        }
        let community = self.community(store);
        let now = self.io.now_ms();
        let mana = store.mana(self.channel).copied();
        let mana_bar = self
            .mana
            .draw(mana, now, self.channel, &self.sync, &self.io, cx);
        div()
            .relative()
            .child(typing::line(store, self.channel, community, cx))
            .children(mana_bar)
            .into_any_element()
    }

    /// The Send button: a paper plane, pointing the way the text runs, or while a time is held,
    /// Schedule, with a clock.
    fn send_button(&self, can_send: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, label) = match self.scheduled_for {
            None => (Icon::PaperPlaneRight.along_text(), tr::send()),
            Some(_) => (Glyph::new(Icon::Clock), tr::scheduled::schedule()),
        };
        Button::new("send")
            .primary()
            .size(CONTROL)
            .flex_none()
            .icon(icon)
            .accessibility_label(label.clone())
            .tooltip(label)
            .disabled(!can_send)
            .on_click(cx.listener(|composer, _, window, cx| composer.send(window, cx)))
    }
}

/// Where a box's posts wait while the deployment holds them.
fn held_place(channel: ChannelId, starts_thread_of: Option<MessageId>) -> HeldPlace {
    match starts_thread_of {
        Some(starter) => HeldPlace::ThreadOf(starter),
        None => HeldPlace::Channel(channel),
    }
}

/// What a box's draft is kept under: its channel, or the message whose thread it starts.
fn draft_place(channel: ChannelId, starts_thread_of: Option<MessageId>) -> String {
    match starts_thread_of {
        Some(starter) => format!("thread-of:{}", starter.0),
        None => channel.0.to_string(),
    }
}

/// Where sending posts, or when.
enum Posting {
    InChannel,
    InThread,
    /// The first reply of the thread this message starts, which makes it.
    StartThread(MessageId),
    /// Scheduled in the box's channel or thread, its content as the deployment takes it.
    Scheduled(ScheduledMessageCreateRequestContent, DateTime<Utc>),
    /// A bot's command, invoked in the box's channel or thread, or in the thread the message
    /// starts, which is made first.
    Command(Box<commands::ToInvoke>, Option<MessageId>),
}

/// How many of the held messages of a box's place failed.
fn failures(store: &RecordStore, place: HeldPlace) -> usize {
    store
        .held_messages(place)
        .iter()
        .filter(|entry| entry.failure.is_some())
        .count()
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync = self.sync.clone();
        let store = sync.store();
        let typing_line = self.typing_line(&store, cx);
        if !self.may_post(&store) {
            // What was scheduled here while the caller could post is still theirs to delete.
            let strip = self.scheduled_strip(&store, cx).map(|strip| {
                div()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(strip)
            });
            let note = self.closed_note(&store, cx);
            drop(store);
            return v_flex()
                .child(typing_line)
                .children(strip)
                .child(note)
                .into_any_element();
        }
        let placeholder = self.placeholder(&store);
        let echo_target = self.echo_target(&store);
        let length = message_length(&self.encoded(&store));
        let note = LengthNote::of(length, self.max_length());
        let can_send = !self.sending
            && (!self.written.text.trim().is_empty() || self.has_files_to_send())
            && !matches!(note, LengthNote::Over { .. });
        let reply_bar = self.reply_bar(&store, cx);
        let schedule_bar = self.schedule_bar(cx);
        let tools = if crate::layout::medium_window(window) {
            self.tool_buttons(cx)
        } else {
            vec![self.tools_menu()]
        };
        let held = self.held_rows(&store, cx);
        let strip = self.scheduled_strip(&store, cx);
        let offered = self.offered(&store);
        let acting_as = cx
            .try_global::<crate::root::ActingAs>()
            .is_some_and(|several| several.0)
            .then(|| store.me().cloned())
            .flatten();
        drop(store);
        let acting_as = acting_as.map(|me| crate::home::acting_as(&me, &sync, cx));
        let suggestions = offered
            .as_ref()
            .map(|offered| self.suggestion_list(offered, cx));
        let announcement = offered
            .as_ref()
            .map(completions::Offered::announcement)
            .unwrap_or_default();
        let open = offered.as_ref().is_some_and(|offered| offered.len() > 0);
        let empty = self.written.text.is_empty() && !self.input.read(cx).is_composing();
        let tray = self.tray(cx);
        let paste = self.this.clone();
        let theme = cx.theme();
        let form = v_flex()
            .px_4()
            .pt(FORM_PAD_TOP)
            .pb(FORM_PAD_BOTTOM)
            .gap_2()
            .children(strip)
            .children(held)
            .children(reply_bar)
            .children(schedule_bar)
            .children(echo_target.map(|target| {
                Checkbox::new("echo-to-parent")
                    .label(tr::threads::echo_to_parent(target))
                    .checked(self.echo)
                    .small()
                    .on_click(cx.listener(|composer, checked: &bool, _, cx| {
                        composer.echo = *checked;
                        composer.note_draft(cx);
                        cx.notify();
                    }))
            }))
            .children(self.error.clone().map(|error| {
                div()
                    .id("composer-failed")
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
                    .test_support()
            }))
            .children(tray)
            .child(
                h_flex()
                    .items_end()
                    .gap_2()
                    .children(tools)
                    .child(
                        div()
                            .id("message-box")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .capture_action(cx.listener(move |composer, _: &MoveUp, _, cx| {
                                if open {
                                    composer.step_completions(-1, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(move |composer, _: &MoveDown, _, cx| {
                                if open {
                                    composer.step_completions(1, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(move |composer, _: &Enter, window, cx| {
                                if open && composer.pick_current(window, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(
                                move |composer, _: &IndentInline, window, cx| {
                                    if open && composer.pick_current(window, cx) {
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .capture_action(cx.listener(|composer, _: &Escape, window, cx| {
                                if composer.escape(window, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|composer, _: &Backspace, window, cx| {
                                if composer.take_back(window, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            // Anything else pressed, or a press in the box, gives up taking the
                            // last emoticon back.
                            .capture_key_down(cx.listener(
                                |composer, event: &KeyDownEvent, _, _| {
                                    if event.keystroke.key != "backspace" {
                                        composer.emoticons.forget();
                                    }
                                },
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|composer, _, _, _| composer.emoticons.forget()),
                            )
                            .children(suggestions)
                            .child(
                                div()
                                    .id("completion-status")
                                    .role(Role::Status)
                                    .absolute()
                                    .size_0()
                                    .overflow_hidden()
                                    .aria_label(announcement)
                                    .test_support(),
                            )
                            .child(
                                self.text.field(
                                    Textarea::new(&self.input)
                                        .min_h(CONTROL)
                                        .aria_label(placeholder.clone())
                                        .on_paste(move |item, window, cx| {
                                            paste
                                                .update(cx, |composer, cx| {
                                                    composer.pasted(item, window, cx)
                                                })
                                                .unwrap_or(false)
                                        }),
                                ),
                            )
                            .when(empty, |field| {
                                // The box's own placeholder would run past its end where it is too
                                // long for one line; this one is cut short with an ellipsis.
                                field.child(
                                    self.text.field(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(BOX_INSET)
                                            .right(BOX_INSET)
                                            .flex()
                                            .items_center()
                                            .text_color(theme.muted_foreground)
                                            .child(div().min_w_0().truncate().child(placeholder)),
                                    ),
                                )
                            })
                            // Over the box's corner, drawn after it.
                            .children(acting_as),
                    )
                    .child(self.smiley_button(cx))
                    .child(self.send_button(can_send, cx)),
            )
            .children(Self::length_note(note, cx));
        // The keyboard is beside the form, not in it, so Enter in its search reaches no box.
        v_flex()
            .child(typing_line)
            .child(form)
            .children(self.keyboard_panel(window, cx))
            // The gallery lies over the whole window, drawn after everything else.
            .children(self.gallery.clone().map(|gallery| {
                deferred(anchored().position(point(px(0.), px(0.))).child(gallery)).with_priority(1)
            }))
            .into_any_element()
    }
}

impl Drop for Composer {
    /// The box going tells others the caller stopped typing.
    fn drop(&mut self) {
        if self.keep_soon.take().is_some() {
            self.keep();
        }
        if self.starts_thread_of.is_none() {
            self.sync.stop_typing(self.channel);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::fonts::TEXT_FAMILY;
    use crate::selectable::tests::headless;
    use gpui_kit::component::input::{Textarea, TextareaState};
    use gpui_kit::test::TestEventExt as _;
    use gpui_kit::*;

    struct MessageBox {
        input: Entity<TextareaState>,
    }

    impl Render for MessageBox {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .font_family(TEXT_FAMILY)
                .text_size(px(16.))
                .child(Textarea::new(&self.input))
        }
    }

    /// The arrow keys move through a right-to-left paragraph as Chromium moves them in a line
    /// whose direction is `auto` (`spec/text/caret_vectors.json`), whatever the app's own
    /// direction: Right towards the paragraph's start, which is drawn at the right.
    #[::core::prelude::v1::test]
    fn the_arrows_follow_the_paragraphs_direction() {
        let text = "שלום abc";
        let mut cx = headless();
        let window = cx
            .open_window(size(px(600.), px(200.)), |window, cx| {
                let input = cx.new(|cx| {
                    let mut input = TextareaState::new(window, cx);
                    input.set_value(text, window, cx);
                    input
                });
                window.focus(&input.read(cx).focus_handle(cx), cx);
                cx.new(|_| MessageBox { input })
            })
            .unwrap();
        let cursors = cx
            .update_window(window.into(), |_, window, cx| {
                let _ = window.draw(cx);
                let input = window
                    .root::<MessageBox>()
                    .flatten()
                    .unwrap()
                    .read(cx)
                    .input
                    .clone();
                let mut cursors = Vec::new();
                for (at, key) in [(4, "right"), (4, "left"), (text.len(), "right")] {
                    input.update(cx, |input, cx| input.set_selected_range(at..at, cx));
                    window.key_down(key, false, cx);
                    cursors.push(input.read(cx).selected_range().start);
                }
                cursors
            })
            .unwrap();
        // Right from after "של" is after "ש"; Left is after "שלו"; Right from the end, after
        // "abc", moves back into it.
        assert_eq!(cursors, [2, 6, text.len() - 1]);
    }

    /// A selection in the message box across a change of direction is drawn over the clusters it
    /// holds, in as many boxes as they fall in, as Chromium draws a textarea's: in
    /// "abc אבג def", the text from after "ab" to after "א" is "c", the space, and "א", which is
    /// drawn at the right of "אבג", apart from the rest. The boxes are the input's own report of
    /// what it draws ([`EntityInputHandler::selection_bounds_for_range`]).
    #[::core::prelude::v1::test]
    fn a_selection_across_directions_is_drawn_over_what_it_holds() {
        let text = "abc אבג def";
        let alef = text.find('א').unwrap();
        let mut cx = headless();
        let window = cx
            .open_window(size(px(600.), px(200.)), |window, cx| {
                let input = cx.new(|cx| {
                    let mut input = TextareaState::new(window, cx);
                    input.set_value(text, window, cx);
                    input
                });
                window.focus(&input.read(cx).focus_handle(cx), cx);
                cx.new(|_| MessageBox { input })
            })
            .unwrap();
        let boxes = cx
            .update_window(window.into(), |_, window, cx| {
                let _ = window.draw(cx);
                let input = window
                    .root::<MessageBox>()
                    .flatten()
                    .unwrap()
                    .read(cx)
                    .input
                    .clone();
                let bounds = Bounds::new(point(px(0.), px(0.)), size(px(600.), px(200.)));
                input.update(cx, |input, cx| {
                    // The ranges are in UTF-16, in which each letter here is one unit.
                    let length = text.encode_utf16().count();
                    let whole = input.selection_bounds_for_range(0..length, bounds, window, cx);
                    let part = input.selection_bounds_for_range(2..alef + 1, bounds, window, cx);
                    (whole, part)
                })
            })
            .unwrap();
        let (whole, part) = boxes;
        assert_eq!(whole.len(), 1, "the whole line is one box: {whole:?}");
        assert_eq!(
            part.len(),
            2,
            "c, the space, and alef are two boxes: {part:?}"
        );
        let (left, right) = (whole[0].left(), whole[0].right());
        // "c " ends where the right-to-left run starts; alef ends the line's right-to-left run,
        // at its right, before " def".
        assert!(
            part[0].left() > left && part[1].right() < right,
            "{part:?} in {whole:?}"
        );
        let gap = part[1].left() - part[0].right();
        assert!(gap > px(4.), "bet and gimel lie between them: {part:?}");
    }
}
