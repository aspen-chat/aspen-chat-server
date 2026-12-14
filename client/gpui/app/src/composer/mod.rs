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
//! when the box goes. Others hear the caller is typing as the text changes, and that they
//! stopped once it is empty, sent, or the box goes; a draft the box opens with is not typing.
//! Sending posts the text as the server reads it (picks as references, an emoticon left at its
//! end as its emoji), and empties the box once the deployment has the message, posted or held.
//! Where the caller may not post, the box gives way to a note saying so, or in a DM with someone
//! the caller blocked, to a note offering to unblock them, or in the system account's DM, to a
//! note that its notices are not answered; the typing line stays.
//!
//! In a thread, a checkbox offers to show the reply in the parent channel too. A box made with
//! [`Composer::new_thread`] writes the first reply of a thread not made yet, which sending makes:
//! it is kept as a draft of its own (`thread-of:{message}`), tells no one the caller is typing,
//! since there is nowhere yet for them to be typing in, and holds what the deployment holds of it
//! under the message ([`HeldPlace::ThreadOf`]).

mod closed;
mod emoticons;
mod held;
mod mana;
mod reply_bar;
mod tagging;
mod typing;

use crate::failure::failure_text;
use crate::foot::{CONTROL, FORM_PAD_BOTTOM, FORM_PAD_TOP};
use crate::icons::Icon;
use aspen_client_core::composer::drafts::{Draft, Drafts};
use aspen_client_core::composer::picks::{PickedText, encode_picked, trim_picked};
use aspen_client_core::composer::{LengthNote, message_length};
use aspen_client_core::dms::dm_title_of;
use aspen_client_core::i18n::{self, Direction, tr};
use aspen_client_core::net::Runtime as _;
use aspen_client_core::notify_rules::is_dm;
use aspen_client_core::preferences::EMOTICON_EMOJI;
use aspen_client_core::store::{HeldPlace, RecordStore, Topic};
use aspen_client_core::sync::{Reply, Sent, Sync, Viewing};
use aspen_client_core::threads::echo_target;
use aspen_client_io::Io;
use aspen_client_markup::reply_preview::encode_custom_emoji;
use aspen_wire::permissions::Permissions;
use aspen_wire::{ChannelId, CommunityId, MessageId};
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
    sending: bool,
    /// Why the last send failed, shown until the next, or until the last of this place's held
    /// messages that failed is dealt with.
    error: Option<String>,
    /// How many of this place's held messages had failed when the box last looked.
    failures_seen: usize,
    /// The text others were last told of: typing while it is not blank.
    typed: String,
    emoticons: Emoticons,
    tagging: Tagging,
    held: held::Rows,
    mana: mana::Bar,
    keep_soon: Option<Task<()>>,
    /// Who else is typing here; `None` in a thread not made yet.
    _typing: Option<Viewing>,
    _input_events: Subscription,
    _caret: Subscription,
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
        Composer {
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
            sending: false,
            error: None,
            failures_seen,
            tagging: Tagging::default(),
            held: held::Rows::default(),
            mana: mana::Bar::default(),
            keep_soon: None,
            _typing: typing,
            _input_events: input_events,
            _caret: caret_watch,
        }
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
    fn may_post(&self, store: &RecordStore) -> bool {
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
        if self.in_thread(store) {
            return tr::threads::placeholder();
        }
        match store.channel(self.channel) {
            Some(channel) if is_dm(channel) => tr::dms::placeholder(dm_title_of(store, channel)),
            Some(channel) => tr::message_placeholder(&channel.name),
            None => tr::message_placeholder(""),
        }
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
            attachments: Vec::new(),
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

    /// Whether typed emoticons become emoji: the account's "emoticons to emoji" preference.
    fn converts(&self) -> bool {
        self.sync.preferences().account(&EMOTICON_EMOJI)
    }

    /// The text as it is sent: trimmed, an emoticon left at its end as its emoji, each pick as
    /// its reference, and a custom emoji's `:name:` typed by hand looked up among the
    /// community's.
    fn encoded(&self, store: &RecordStore) -> String {
        let custom: Vec<(String, String)> = self
            .community(store)
            .map(|community| {
                store
                    .custom_emoji(community)
                    .into_iter()
                    .map(|emoji| (emoji.name.clone(), emoji.id.0.to_string()))
                    .collect()
            })
            .unwrap_or_default();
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
        if self.sending || self.written.text.trim().is_empty() {
            return;
        }
        let content = self.encoded(&self.sync.store());
        if self
            .max_length()
            .is_some_and(|max| message_length(&content) > max)
        {
            return;
        }
        self.sending = true;
        self.error = None;
        cx.notify();
        let (sync, channel, reply) = (self.sync.clone(), self.channel, self.reply);
        let echo = self.echo;
        let posting = match self.starts_thread_of {
            Some(starter) => Posting::StartThread(starter),
            None if self.in_thread(&self.sync.store()) => Posting::InThread,
            None => Posting::InChannel,
        };
        cx.spawn_in(window, async move |composer, cx| {
            let sent: Result<Sent, _> = match posting {
                Posting::StartThread(starter) => sync.reply_in_thread(starter, content, echo).await,
                Posting::InThread => sync.send_in_thread(channel, content, reply, echo).await,
                Posting::InChannel => sync.send_message(channel, content, reply).await,
            };
            let _ = composer.update_in(cx, |composer, window, cx| {
                composer.sending = false;
                match sent {
                    Ok(_) => composer.clear(window, cx),
                    Err(error) => {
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
        self.emoticons.clear();
        self.reply = None;
        self.echo = false;
        self.scheduled_for = None;
        self.keep_soon = None;
        if let Some(me) = self.me.as_deref() {
            self.drafts.write(me, &self.place(), None, self.io.now_ms());
        }
        self.typed.clear();
        if self.starts_thread_of.is_none() {
            self.sync.stop_typing(self.channel);
        }
    }

    /// Escape in the box closes the completions first, and then stops replying; whether it was
    /// taken.
    fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_completions(cx) {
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
        let mana_bar = self.mana.draw(mana, now, self.channel, &self.sync, cx);
        div()
            .relative()
            .child(typing::line(store, self.channel, community, cx))
            .children(mana_bar)
            .into_any_element()
    }

    /// The Send button: a paper plane, pointing the way the text runs.
    fn send_button(&self, can_send: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let right_to_left = i18n::shown().direction == Direction::RightToLeft;
        let plane = Glyph::new(Icon::PaperPlaneRight).when(right_to_left, |plane| {
            plane.transform(Transformation::scale(size(-1., 1.)))
        });
        Button::new("send")
            .primary()
            .size(CONTROL)
            .flex_none()
            .icon(plane)
            .accessibility_label(tr::send())
            .tooltip(tr::send())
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

/// Where sending posts.
#[derive(Clone, Copy)]
enum Posting {
    InChannel,
    InThread,
    /// The first reply of the thread this message starts, which makes it.
    StartThread(MessageId),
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync = self.sync.clone();
        let store = sync.store();
        let typing_line = self.typing_line(&store, cx);
        if !self.may_post(&store) {
            let note = self.closed_note(&store, cx);
            drop(store);
            return v_flex().child(typing_line).child(note).into_any_element();
        }
        let placeholder = self.placeholder(&store);
        let echo_target = self.echo_target(&store);
        let length = message_length(&self.encoded(&store));
        let note = LengthNote::of(length, self.max_length());
        let can_send = !self.sending
            && !self.written.text.trim().is_empty()
            && !matches!(note, LengthNote::Over { .. });
        let reply_bar = self.reply_bar(&store, cx);
        let held = self.held_rows(&store, cx);
        let completions = self.completions(&store);
        drop(store);
        let suggestions = completions
            .as_ref()
            .map(|completions| self.suggestion_list(completions, cx));
        let announcement = completions
            .as_ref()
            .map(|completions| tr::tagging::suggestions_announcement(completions.shown.len()))
            .unwrap_or_default();
        let open = completions.is_some();
        let empty = self.written.text.is_empty() && !self.input.read(cx).is_composing();
        let theme = cx.theme();
        let form = v_flex()
            .px_4()
            .pt(FORM_PAD_TOP)
            .pb(FORM_PAD_BOTTOM)
            .gap_2()
            .children(held)
            .children(reply_bar)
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
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
                    .test_support()
            }))
            // The tray of files the next message carries goes here, above the box.
            .child(
                h_flex()
                    .items_end()
                    .gap_2()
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
                            .capture_action(cx.listener(|composer, _: &Escape, _, cx| {
                                if composer.escape(cx) {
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
                                    .id("tagging-status")
                                    .role(Role::Status)
                                    .absolute()
                                    .size_0()
                                    .overflow_hidden()
                                    .aria_label(announcement)
                                    .test_support(),
                            )
                            .child(
                                Textarea::new(&self.input)
                                    .min_h(CONTROL)
                                    .aria_label(placeholder.clone()),
                            )
                            .when(empty, |field| {
                                // The box's own placeholder would run past its end where it is too
                                // long for one line; this one is cut short with an ellipsis.
                                field.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(BOX_INSET)
                                        .right(BOX_INSET)
                                        .flex()
                                        .items_center()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child(div().min_w_0().truncate().child(placeholder)),
                                )
                            }),
                    )
                    .child(self.send_button(can_send, cx)),
            )
            .children(Self::length_note(note, cx));
        v_flex().child(typing_line).child(form).into_any_element()
    }
}

impl Drop for Composer {
    /// The box going keeps its draft at once, and tells others the caller stopped typing.
    fn drop(&mut self) {
        if self.keep_soon.take().is_some() {
            self.keep();
        }
        if self.starts_thread_of.is_none() {
            self.sync.stop_typing(self.channel);
        }
    }
}
