//! The message box (`Composer.tsx`) and what sits around it: the line of who else is typing,
//! with the channel's mana over it, the caller's messages the deployment holds, the reply bar,
//! completions for tags, and the note on the text's length. The conversation's message list is
//! above it (`conversation`).
//!
//! Enter sends and Shift+Enter writes a new line, but on a touch screen, whose keyboard has no easy
//! Shift+Enter, Enter writes the line and only the button sends. The text is written in a
//! [`field::Field`], which the message editor (`editor`) shares: what was picked in it, completions
//! of tags, emoji, and, here alone, bots' commands and their arguments, which sending invokes
//! (`commands`), emoticons becoming emoji, and the emoji keyboard. What is written is kept as a
//! draft per account and channel (`Drafts`), noted on every change and kept a moment later, and at
//! once when the box goes, the window is put away, or the app quits. Others hear the caller is
//! typing as the text changes, and that they stopped once it is empty, sent, or the box goes; a
//! draft the box opens with is not typing.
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
pub(crate) mod editor;
mod emoji_completion;
mod emoticons;
mod field;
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
use crate::foot::{CONTROL, FORM_PAD_BOTTOM, FORM_PAD_TOP, FORM_RULE};
use crate::gallery::Gallery;
use crate::icons::Icon;
use crate::media::{Arrived, Media};
use crate::message_text::{self, MessageText};
use crate::theme::ActiveTokens as _;
use aspen_client_api::ScheduledMessageCreateRequestContent;
use aspen_client_core::composer::drafts::{Draft, Drafts};
use aspen_client_core::composer::{LengthNote, message_length};
use aspen_client_core::deployments::{Deployments, DeploymentsSubscription};
use aspen_client_core::dms::dm_title_of;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Runtime as _;
use aspen_client_core::notify_rules::is_dm;
use aspen_client_core::store::{HeldPlace, RecordStore, Topic};
use aspen_client_core::sync::{Reply, Sync, UploadKey, Viewing};
use aspen_client_core::threads::echo_target;
use aspen_client_io::Io;
use aspen_wire::permissions::Permissions;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use chrono::{DateTime, Utc};
use field::{Field, Writes};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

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
    field: Field,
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
    _arrivals: Subscription,
    _release: Subscription,
    _hidden: Subscription,
    _quitting: Subscription,
    _text_size: [Subscription; 2],
    /// The account's other deployments, followed so a command's deployment arguments offered
    /// while the list is open change with them.
    _deployments: (DeploymentsSubscription<Sync>, Task<()>),
}

impl Composer {
    /// The box writing in `channel`, where a bot command's deployment arguments are picked from
    /// the account's other `deployments`.
    pub fn new(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(sync, io, drafts, deployments, channel, None, window, cx)
    }

    /// The box writing the first reply of `starter`'s thread, which is made in `channel`.
    #[allow(clippy::too_many_arguments)]
    pub fn new_thread(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
        channel: ChannelId,
        starter: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(
            sync,
            io,
            drafts,
            deployments,
            channel,
            Some(starter),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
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
        let deployments_followed = follow_deployments(&deployments, cx);
        let field = Field::new(
            sync.clone(),
            channel,
            Some(deployments),
            draft.held.clone(),
            "",
            window,
            cx,
        );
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
        // A draft is kept at once when the window is put away or the app quits, which may end
        // the app before a pause would.
        let hidden = cx.observe_window_activation(window, |composer, window, _| {
            if !window.is_window_active() {
                composer.keep_now();
            }
        });
        let quitting = cx.on_app_quit(|composer, _| {
            composer.keep_now();
            async {}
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
            field,
            typed: draft.held.text.clone(),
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
            scheduled_list: None,
            held: held::Rows::default(),
            mana: mana::Bar::default(),
            keep_soon: None,
            text,
            placeholder: None,
            _typing: typing,
            _arrivals: arrivals,
            _release: release,
            _hidden: hidden,
            _quitting: quitting,
            _text_size: message_text::observe(cx, |composer: &mut Composer, cx| {
                composer.text = MessageText::current(cx);
                cx.notify();
            }),
            _deployments: deployments_followed,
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
            self.field.load_commands_if_needed();
        }
        if topics.contains(&Topic::Scheduled(self.channel))
            && let Some(list) = self.scheduled_list.as_ref().and_then(WeakEntity::upgrade)
        {
            list.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    /// Makes what is written here reply to `message`, tagging its author unless the writer
    /// turns that off, and puts the keyboard in the box once whatever the reply was chosen from
    /// (a menu, which gives the focus back to where it was as it closes) has gone.
    pub fn reply_to(&mut self, reply: Reply, window: &mut Window, cx: &mut Context<Self>) {
        self.reply = Some(reply);
        self.note_draft(cx);
        let this = self.this.clone();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |composer, cx| composer.focus(window, cx));
        });
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.field.focus(window, cx);
    }

    /// Puts a tag of `user` at the end of what is written (`Field::insert_tag`): Mention, from a
    /// person's menu.
    pub fn insert_tag(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        self.field.insert_tag(user, window, cx);
    }

    /// The community whose people and roles the box names: the channel's, or for a thread its
    /// parent's; `None` in a DM.
    fn community(&self, store: &RecordStore) -> Option<CommunityId> {
        self.field.community(store)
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

    fn place(&self) -> String {
        draft_place(self.channel, self.starts_thread_of)
    }

    fn draft(&self) -> Draft {
        Draft {
            held: self.field.written.clone(),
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

    /// Keeps the draft now, rather than once typing pauses, where one is waiting to be kept.
    fn keep_now(&mut self) {
        if self.keep_soon.take().is_some() {
            self.keep();
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending || (self.field.written.text.trim().is_empty() && !self.has_files_to_send())
        {
            return;
        }
        let content = self.field.encoded(&self.sync.store());
        if self
            .field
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
            // arrived. Where one could not be reserved nothing is sent: the box keeps the message,
            // and the file shows why it failed, so its author may send without it.
            let mut attachments = Vec::new();
            let mut awaiting: Vec<UploadKey> = Vec::new();
            for file in named {
                match file {
                    attaching::Named::Arrived(attachment) => attachments.push(attachment),
                    attaching::Named::Uploading(upload, reserved) => {
                        let Some(attachment) = reserved.await else {
                            let _ = composer.update(cx, |composer, cx| {
                                composer.sending = false;
                                composer.uploads_changed(cx);
                                cx.notify();
                            });
                            return;
                        };
                        attachments.push(attachment);
                        awaiting.push(upload);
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
        self.field.clear(window, cx);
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
                        composer.field.focus(window, cx);
                        cx.notify();
                    });
                }),
            }
            .draw(cx),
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
            None => (Icon::PaperPlaneRight.along_text().size(px(20.)), tr::send()),
            Some(_) => (Icon::Clock.sized(20.), tr::scheduled::schedule()),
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

impl Writes for Composer {
    fn field(&self) -> &Field {
        &self.field
    }

    fn field_mut(&mut self) -> &mut Field {
        &mut self.field
    }

    /// Others told whether the caller is typing, and the draft noted.
    fn after_edit(&mut self, cx: &mut Context<Self>) {
        let written = &self.field.written.text;
        if *written != self.typed && self.starts_thread_of.is_none() {
            self.typed.clone_from(written);
            if self.typed.trim().is_empty() {
                self.sync.stop_typing(self.channel);
            } else {
                self.sync.note_typing(self.channel);
            }
        }
        self.note_draft(cx);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(window, cx);
    }

    /// Escape the field leaves stops replying.
    fn escape(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.reply.take().is_none() {
            return false;
        }
        self.note_draft(cx);
        cx.notify();
        true
    }
}

/// Redraws the box when the account's other deployments change while it holds a command line,
/// whose deployment arguments are offered from them.
fn follow_deployments(
    deployments: &Deployments<Sync>,
    cx: &mut Context<Composer>,
) -> (DeploymentsSubscription<Sync>, Task<()>) {
    let (changed, mut heard) = futures::channel::mpsc::unbounded();
    let subscription = deployments.subscribe(Rc::new(move || {
        let _ = changed.unbounded_send(());
    }));
    let redraw = cx.spawn(async move |composer, cx| {
        use futures::StreamExt as _;
        while heard.next().await.is_some() {
            let followed = composer.update(cx, |composer, cx| {
                if composer.field.command_line() {
                    cx.notify();
                }
            });
            if followed.is_err() {
                break;
            }
        }
    });
    (subscription, redraw)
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
        let note = self.field.length_note(&self.field.encoded(&store));
        let can_send = !self.sending
            && (!self.field.written.text.trim().is_empty() || self.has_files_to_send())
            && !matches!(note, LengthNote::Over { .. });
        let reply_bar = self.reply_bar(&store, cx);
        let schedule_bar = self.schedule_bar(cx);
        let tools = if crate::layout::medium_window(window) {
            self.tool_buttons(cx)
        } else {
            vec![self.tools_menu(cx)]
        };
        let held = self.held_rows(&store, cx);
        let strip = self.scheduled_strip(&store, cx);
        let acting_as = cx
            .try_global::<crate::root::ActingAs>()
            .is_some_and(|several| several.0)
            .then(|| store.me().cloned())
            .flatten();
        drop(store);
        let acting_as = acting_as.map(|me| crate::home::acting_as(&me, &sync, cx));
        let empty = self.field.written.text.is_empty() && !self.field.input.read(cx).is_composing();
        let tray = self.tray(cx);
        let paste = self.this.clone();
        let frame = self.field.frame("message-box", cx);
        let smiley = field::smiley(&self.field, 20., CONTROL, cx.tokens().ink_muted, cx).outline();
        let note_ink = cx.theme().muted_foreground;
        let theme = cx.theme();
        let form = v_flex()
            .px_4()
            .border_t(FORM_RULE)
            .border_color(theme.border)
            .pt(FORM_PAD_TOP)
            .pb(FORM_PAD_BOTTOM)
            .gap_2()
            .children(strip)
            .children(held)
            .children(reply_bar)
            .children(schedule_bar)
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
                        frame
                            .flex_1()
                            .min_w_0()
                            .child(
                                self.text.field(
                                    Textarea::new(&self.field.input)
                                        .min_h(CONTROL)
                                        .aria_label(tr::message_label())
                                        .aria_placeholder(placeholder.clone())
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
                                // long for one line; this one is cut short with an ellipsis, and
                                // left to the box's to say.
                                field.child(
                                    self.text.field(
                                        div()
                                            .id("placeholder")
                                            .aria_hidden(true)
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
                    .child(smiley)
                    .child(self.send_button(can_send, cx)),
            )
            .children(field::length_note(note, cx))
            // Below the box, in the muted ink of a note on it.
            .children(echo_target.map(|target| {
                Checkbox::new("echo-to-parent")
                    .label(tr::threads::echo_to_parent(target))
                    .checked(self.echo)
                    .small()
                    .text_color(note_ink)
                    .on_click(cx.listener(|composer, checked: &bool, _, cx| {
                        composer.echo = *checked;
                        composer.note_draft(cx);
                        cx.notify();
                    }))
            }));
        // The keyboard is beside the form, not in it, so Enter in its search reaches no box.
        v_flex()
            .child(typing_line)
            .child(form)
            .children(self.field.keyboard_panel(window, cx))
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
    use aspen_client_core::composer::drafts::Drafts;
    use aspen_client_core::deployments::{Deployments, DeploymentsOptions};
    use aspen_client_core::net::{
        Client, ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, MemoryStorage,
        Spawn, ThreadSolver, UnrecordedSession,
    };
    use aspen_client_core::sync::Sync;
    use aspen_client_io::Io;
    use aspen_wire::ChannelId;
    use gpui_kit::component::input::{Textarea, TextareaState};
    use gpui_kit::test::TestEventExt as _;
    use gpui_kit::*;
    use std::cell::Cell;
    use std::rc::Rc;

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

    /// A deployment that answers nothing.
    const NOWHERE: &str = "http://127.0.0.1:1";

    fn client(io: &Io) -> Client {
        Client::new(ClientOptions {
            base_url: NOWHERE.into(),
            loopback_plain_text: true,
            transport: Rc::new(io.clone()),
            runtime: Rc::new(io.clone()),
            sessions: Box::new(MemorySessionStore::default()),
            unrecorded_session: UnrecordedSession::Adopt,
            devices: Box::new(MemoryDeviceCredentialStore::default()),
            clock: None,
            solver: Rc::new(ThreadSolver),
        })
        .unwrap()
    }

    /// The box itself redraws when the account gains another deployment while it holds a command
    /// line, whose arguments may be offered from them, and is left alone while it holds a
    /// message. What else redraws the window then is not the box's to count on.
    #[::core::prelude::v1::test]
    fn a_command_line_is_redrawn_as_the_deployments_change() {
        let mut cx = headless();
        cx.allow_parking();
        let io = Io::new().unwrap();
        let mut made = None;
        cx.open_window(size(px(600.), px(200.)), |window, cx| {
            let executor = cx.foreground_executor().clone();
            let spawn: Spawn = Rc::new(move |future| executor.spawn(future).detach());
            let sync = Sync::new(
                client(&io),
                Rc::new(io.clone()),
                Rc::new(io.clone()),
                spawn.clone(),
                Rc::new(MemoryStorage::default()),
            )
            .unwrap();
            let (abroad, home) = (io.clone(), sync.clone());
            let deployments = Deployments::new(DeploymentsOptions {
                home: sync.client().clone(),
                client: Box::new(move |_| client(&abroad)),
                sync: Box::new(move |_| home.clone()),
                sync_stopped: Box::new(|_| {}),
                runtime: Rc::new(io.clone()),
                spawn,
            });
            let composer = cx.new(|cx| {
                super::Composer::new(
                    sync,
                    io.clone(),
                    Drafts::new(Rc::new(MemoryStorage::default())),
                    deployments.clone(),
                    ChannelId(uuid::Uuid::nil()),
                    window,
                    cx,
                )
            });
            made = Some((composer, deployments));
            let input = cx.new(|cx| TextareaState::new(window, cx));
            cx.new(|_| MessageBox { input })
        })
        .unwrap();
        let (composer, deployments) = made.unwrap();
        cx.run_until_parked();
        for (text, redrawn) in [("hello", false), ("/visit ", true)] {
            let told = Rc::new(Cell::new(false));
            let _told = cx.update(|cx| {
                composer.update(cx, |composer, _| composer.field.written.text = text.into());
                let told = told.clone();
                cx.observe(&composer, move |_, _| told.set(true))
            });
            deployments.follow(&format!("{}.example", text.len()), true);
            cx.run_until_parked();
            assert_eq!(told.get(), redrawn, "while the box holds {text:?}");
        }
    }
}
