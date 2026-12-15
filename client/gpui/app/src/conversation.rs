//! One channel's conversation: its loaded window of messages, newest at the bottom, and the
//! message box beneath (`composer`). A thread's conversation ([`Conversation::thread`]) reads
//! down from the top, as a short thread beside its channel does. A message that starts a thread
//! shows the thread's summary under it, and asks the view holding the conversation to open the
//! thread ([`OpenThread`]) when it or the message's Reply in thread is pressed.

mod linked;
mod unsent;

use crate::attachments::{self, MediaAction, MediaDrawing, MessageMenu, OnMedia};
use crate::composer::Composer;
use crate::failure::failure_text;
use crate::gallery::Gallery;
use crate::icons::Icon;
use crate::link_cards::{self, CardDrawing, OnRevealCard};
use crate::markdown::{self, Clicked, Drawing, OnClick, SpoilerKey};
use crate::media::{Arrived, Media, Waits};
use crate::message_actions::{self, Chosen, OnChosen, Pointer, Target, Under};
use crate::navigate::{self, Navigate};
use crate::reactions::Chips;
use crate::replies::{self, OnJump};
use crate::theme::ActiveTokens as _;
use crate::threads::{summary_link, view_thread_link};
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::groups::{self, Candidate, Contents, GROUP_HEIGHT_SHARE, TextMetrics};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::media::Picture;
use aspen_client_core::message_actions::{MessageActions, Reader};
use aspen_client_core::new_messages::{LineAt, NewMessagesLine, Reading, line_at};
use aspen_client_core::route;
use aspen_client_core::store::{Missing, RecordStore, Topic};
use aspen_client_core::sync::UploadKey;
use aspen_client_core::sync::{Edited, Reply, Sync};
use aspen_client_core::threads::echo_target;
use aspen_client_io::Io;
use aspen_client_markup::links::message_url;
use aspen_client_markup::{Document, KnownHosts, LinkTarget};
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::permissions::Permissions;
use aspen_wire::{AttachmentId, ChannelId, CommunityId, HeldMessageId, MessageId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

/// How many messages above the top of the view a scroll may come within before the page above
/// is read, so it is usually in place by the time it is scrolled to.
const OLDER_WITHIN: usize = 10;
/// How far past the visible rows the list lays messages out, so a scroll shows them at once.
const OVERDRAW: Pixels = px(800.);
/// What a message's picture, and the gaps beside it, take of a row's width: the column its
/// text sets in begins after them.
const BESIDE_COLUMN: Rems = rems(4.);
const AVATAR: Rems = rems(2.25);
/// What a row keeps clear at its end, after the column its body is drawn in.
const ROW_END: Rems = rems(1.);

/// How the list was measured when its groups were last worked out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ListMetrics {
    text: TextMetrics,
    /// The width a message's body is drawn in, which its pictures and cards fit within.
    body: f32,
    /// The width a message linked to draws its pictures and cards within (`linked::column`).
    embedded: f32,
    /// From the list's top to the window's foot, past the message box, so a draft growing
    /// taller regroups nothing.
    height: f32,
}

/// Asks the view holding a conversation to open the thread a message starts, or to start one
/// from it.
pub struct OpenThread(pub MessageId);

pub struct Conversation {
    this: WeakEntity<Conversation>,
    sync: Sync,
    io: Io,
    channel: ChannelId,
    /// The window's messages as the list holds them, oldest first.
    ids: Vec<MessageId>,
    list: ListState,
    composer: Entity<Composer>,
    /// What went wrong with the last read, shown until the next succeeds.
    failure: Option<String>,
    loading: Option<Task<()>>,
    /// Whether the view was a screen or more above the newest message the list holds when it
    /// last scrolled.
    far_back: bool,
    /// Whether the jump to the latest messages was pressed and the list is on its way there.
    jumping: bool,
    /// The metrics the groups were worked out under; `None` until the list is laid out.
    metrics: Option<ListMetrics>,
    /// What each message in the window was decided to be, a continuation of the group above it
    /// or not, kept while it stays in the window (`groups::continuations`).
    decided: HashMap<MessageId, bool>,
    continuing: HashSet<MessageId>,
    line: NewMessagesLine,
    /// The message the "New Messages" line goes under, as `line` last placed it.
    line_after: Option<MessageId>,
    /// Whether what is on screen is to be marked read after the next frame.
    seen_soon: bool,
    /// The deployment's addresses, which tell its own links from others'.
    hosts: KnownHosts,
    /// Opens a link to the app where it leads.
    navigate: Navigate,
    /// The message a link or a jump led to, flashed as it comes into view and held out until
    /// the reader scrolls (`highlightId` in `MessageList.tsx`).
    linked: Option<MessageId>,
    /// Each message's text as read, with the content it was read from; kept for the messages
    /// in the window.
    documents: RefCell<HashMap<MessageId, (String, Rc<Document>)>>,
    revealed: HashSet<SpoilerKey>,
    on_click: OnClick,
    /// Where the pointer is, which decides whose actions show at its corner.
    pointer: Pointer,
    /// The message whose actions' menu is open, whose actions stay while it is.
    menu_open: Option<MessageId>,
    editing: Option<Editing>,
    /// The messages replies answer that were read on their own, so each is asked for once.
    asked: RefCell<HashSet<MessageId>>,
    on_chosen: OnChosen,
    on_jump: OnJump,
    /// The files rows are waiting on, each row laid out again as one arrives.
    waits: Waits,
    /// The spoilered attachments, and the cards of links in spoilers, revealed in each message
    /// of the window.
    revealed_files: HashMap<MessageId, HashSet<AttachmentId>>,
    revealed_cards: HashMap<MessageId, HashSet<String>>,
    /// The pictures open over the conversation.
    gallery: Option<Entity<Gallery>>,
    /// Whether the deployment's files may be read over plain HTTP (`Client::loopback_plain_text`).
    loopback: bool,
    /// The deployment's host, as a player that must name the page framing it is told.
    hostname: String,
    /// The requests of the caller's messages waiting under the newest for their files.
    unsent: HashMap<HeldMessageId, unsent::Request>,
    /// Where `Media` holds the pictures of those messages' files still uploading from here.
    unsent_pictures: RefCell<HashMap<UploadKey, String>>,
    _activation: Subscription,
    _arrivals: Subscription,
    _release: Subscription,
}

impl Conversation {
    /// A channel's or a DM's messages, at the newest or, for a link to one, around `linked`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        navigate: Navigate,
        channel: ChannelId,
        linked: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut conversation = Self::build(
            sync,
            io,
            drafts,
            navigate,
            channel,
            ListAlignment::Bottom,
            window,
            cx,
        );
        match linked {
            Some(message) => conversation.show_linked(message, cx),
            None => conversation.load_latest(cx),
        }
        conversation
    }

    /// A thread's replies, read down from the top, with the box that replies there.
    pub fn thread(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        navigate: Navigate,
        thread: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut conversation = Self::build(
            sync,
            io,
            drafts,
            navigate,
            thread,
            ListAlignment::Top,
            window,
            cx,
        );
        conversation.load_latest(cx);
        conversation
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        navigate: Navigate,
        channel: ChannelId,
        alignment: ListAlignment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer =
            cx.new(|cx| Composer::new(sync.clone(), io.clone(), drafts, channel, window, cx));
        let list = ListState::new(0, alignment, OVERDRAW);
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |event, window, cx| {
            let _ = weak.update(cx, |conversation, cx| {
                if event.visible_range.start < OLDER_WITHIN {
                    conversation.load_older(cx);
                }
                conversation.note_seen_soon(window, cx);
            });
            // The list is borrowed while it tells of a scroll, so how far back it is read after.
            let weak = weak.clone();
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |conversation, cx| {
                    let far_back = conversation.view_far_back();
                    if far_back != conversation.far_back {
                        conversation.far_back = far_back;
                        cx.notify();
                    }
                });
            });
        });
        // Seen when the window is looked at again; what was read is reported when it is left.
        let activation = cx.observe_window_activation(window, |conversation, window, cx| {
            if window.is_window_active() {
                conversation.note_seen_soon(window, cx);
            } else {
                conversation.sync.flush_reads();
            }
        });
        // Opening the channel reads it again though it was marked unread.
        sync.release_unread_hold(channel);
        Media::install(&io, cx);
        let arrivals = Media::global(cx).arrivals().clone();
        let arrivals = cx.subscribe(&arrivals, |conversation, _, Arrived(url), cx| {
            conversation.arrived(url, cx)
        });
        // Leaving lets go of the pictures of unsent messages' files; dropping has no `App` to do
        // so with.
        let release = cx.on_release(|conversation, cx| {
            for (_, url) in conversation.unsent_pictures.get_mut().drain() {
                Media::release_local(&url, cx);
            }
        });
        let loopback = sync.client().loopback_plain_text();
        let hostname = url::Url::parse(sync.client().base_url())
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let hosts = KnownHosts {
            home: home_host(sync.client().base_url()).into_iter().collect(),
            foreign: Vec::new(),
        };
        let weak = cx.entity().downgrade();
        let on_click: OnClick = Rc::new(move |clicked, window, cx| {
            let _ = weak.update(cx, |conversation, cx| {
                conversation.clicked(clicked, window, cx)
            });
        });
        let weak = cx.entity().downgrade();
        let on_chosen: OnChosen = Rc::new(move |message, chosen, window, cx| {
            let _ = weak.update(cx, |conversation, cx| {
                conversation.chosen(message, chosen, window, cx)
            });
        });
        let weak = cx.entity().downgrade();
        let on_jump: OnJump = Rc::new(move |message, _, cx| {
            let _ = weak.update(cx, |conversation, cx| conversation.jump_to(message, cx));
        });
        let mut conversation = Conversation {
            this: cx.entity().downgrade(),
            sync,
            io,
            channel,
            ids: Vec::new(),
            list,
            composer,
            failure: None,
            loading: None,
            far_back: false,
            jumping: false,
            metrics: None,
            decided: HashMap::new(),
            continuing: HashSet::new(),
            line: NewMessagesLine::default(),
            line_after: None,
            seen_soon: false,
            hosts,
            navigate,
            linked: None,
            documents: RefCell::default(),
            revealed: HashSet::new(),
            on_click,
            pointer: Pointer::default(),
            menu_open: None,
            editing: None,
            asked: RefCell::default(),
            on_chosen,
            on_jump,
            waits: Waits::default(),
            revealed_files: HashMap::new(),
            revealed_cards: HashMap::new(),
            gallery: None,
            loopback,
            hostname,
            unsent: HashMap::new(),
            unsent_pictures: RefCell::default(),
            _activation: activation,
            _arrivals: arrivals,
            _release: release,
        };
        conversation.follow_line();
        conversation.refresh(cx);
        conversation
    }

    /// Follows what the store changed: the window grown or replaced, and messages edited, whose
    /// rows are laid out again.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        if topics.contains(&Topic::Messages(self.channel)) {
            self.refresh(cx);
        }
        let mut regroup = false;
        let mut foot = false;
        for topic in topics {
            if let Topic::Message(id) | Topic::Reactions(id) = topic
                && let Some(at) = self.ids.iter().position(|held| held == id)
            {
                self.list.remeasure_items(at..at + 1);
                regroup = true;
            }
            // A reply's line, an echo, and what a link finds show the message they name.
            if let Topic::Message(id) | Topic::Link(id) = topic {
                for at in self.showing(*id) {
                    self.list.remeasure_items(at..at + 1);
                }
            }
            // The caller's messages waiting for their files, under the newest, and their files.
            if *topic == Topic::Held(self.channel)
                || *topic == Topic::Scheduled(self.channel)
                || matches!(topic, Topic::Uploads | Topic::Attachment(_))
            {
                foot = true;
            }
            // The message a warning is about arrived, or was found gone.
            if let Topic::Warned(warned) = topic {
                let store = self.sync.store();
                for (at, id) in self.ids.iter().enumerate() {
                    if store.message(*id).is_some_and(|message| {
                        message
                            .warning
                            .as_ref()
                            .is_some_and(|warning| warning.message == Some(*warned))
                    }) {
                        self.list.remeasure_items(at..at + 1);
                    }
                }
            }
            // A poll's tally, write-ins, or closing changed, or it arrived or was found gone, for
            // the message holding it and the one announcing its close.
            if let Topic::Poll(poll) = topic {
                let store = self.sync.store();
                for (at, id) in self.ids.iter().enumerate() {
                    if store
                        .message(*id)
                        .is_some_and(|message| message.poll == Some(*poll))
                    {
                        self.list.remeasure_items(at..at + 1);
                    }
                }
            }
            // An attachment's record arrived, or was found gone, for the messages naming it, and
            // those linking to one that does.
            if let Topic::Attachment(attachment) = topic {
                let store = self.sync.store();
                let names = |message: &Message| message.attachments.contains(attachment);
                for (at, id) in self.ids.iter().enumerate() {
                    if store.message(*id).is_some_and(|message| {
                        names(message)
                            || message
                                .linked_messages
                                .iter()
                                .any(|linked| store.message(*linked).is_some_and(names))
                    }) {
                        self.list.remeasure_items(at..at + 1);
                        regroup = true;
                    }
                }
            }
        }
        for at in self.naming(topics) {
            self.list.remeasure_items(at..at + 1);
        }
        if regroup {
            self.regroup();
        }
        if foot {
            self.retain_unsent(cx);
            self.remeasure_foot();
        }
        self.follow_line();
        self.composer
            .update(cx, |composer, cx| composer.changed(topics, cx));
        cx.notify();
    }

    /// Takes the store's window into the list, keeping the scroll where it is: a page read above
    /// or messages arriving below are spliced in, and anything else replaces the list.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let ids = self
            .sync
            .store()
            .messages(self.channel)
            .map(|window| window.ids.clone())
            .unwrap_or_default();
        if ids == self.ids {
            return;
        }
        let old = self.ids.len();
        if old > 0 && ids.ends_with(&self.ids) {
            self.list.splice(0..0, ids.len() - old);
        } else if old > 0 && ids.starts_with(&self.ids) {
            self.list.splice(old..old, ids.len() - old);
        } else {
            self.list.reset(ids.len());
        }
        self.ids = ids;
        // What the rows draw: their messages, and those the messages link to.
        let held: HashSet<MessageId> = {
            let store = self.sync.store();
            self.ids
                .iter()
                .flat_map(|id| {
                    let linked = store
                        .message(*id)
                        .map(|message| message.linked_messages.clone())
                        .unwrap_or_default();
                    std::iter::once(*id).chain(linked)
                })
                .collect()
        };
        self.documents.get_mut().retain(|id, _| held.contains(id));
        self.revealed.retain(|key| held.contains(&key.message));
        self.revealed_files.retain(|id, _| held.contains(id));
        self.revealed_cards.retain(|id, _| held.contains(id));
        self.waits.retain(|id| held.contains(id));
        if self
            .editing
            .as_ref()
            .is_some_and(|editing| !held.contains(&editing.message))
        {
            self.editing = None;
        }
        self.pointer.retain(|message| held.contains(&message));
        self.regroup();
        cx.notify();
    }

    fn clicked(&mut self, clicked: Clicked, window: &mut Window, cx: &mut Context<Self>) {
        match clicked {
            Clicked::Reveal(key) => {
                self.revealed.insert(key);
                cx.notify();
            }
            Clicked::Open { target, href } => {
                let home = self.hosts.home.first().cloned().unwrap_or_default();
                let navigate = self.navigate.clone();
                // The view holding this one may replace it, which it cannot while this is
                // borrowed.
                window.defer(cx, move |window, cx| {
                    navigate::follow(target, &href, &home, &navigate, window, cx)
                });
            }
        }
    }

    /// Brings `message`, which a link to it names, into view and flashes it.
    pub fn show_linked(&mut self, message: MessageId, cx: &mut Context<Self>) {
        self.jump_to(message, cx);
    }

    fn chosen(
        &mut self,
        message: MessageId,
        chosen: Chosen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match chosen {
            Chosen::Reply => {
                // Replying tags the author unless the writer turns it off.
                let reply = Reply {
                    to: message,
                    tag: true,
                };
                self.composer
                    .update(cx, |composer, cx| composer.reply_to(reply, window, cx));
            }
            Chosen::Edit => {
                // The editor takes the bar's place before the pointer can leave it.
                self.pointer.bar_gone();
                self.start_editing(message, window, cx);
            }
            Chosen::Thread => cx.emit(OpenThread(message)),
        }
        cx.notify();
    }

    /// Opens the message's editor in place of its body, holding its text as it was written.
    fn start_editing(&mut self, message: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(content) = self
            .sync
            .store()
            .message(message)
            .map(|message| message.content.clone())
        else {
            return;
        };
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true);
            let end = content.len();
            input.set_value(content, window, cx);
            // The caret starts after the text, as a browser's does when a box's text is set.
            input.set_selected_range(end..end, cx);
            input
        });
        let events = cx.subscribe_in(&input, window, move |conversation, _, event, window, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => conversation.save_edit(window, cx),
                // The editor grows and shrinks with its text.
                InputEvent::Change => conversation.remeasure(message),
                InputEvent::PressEnter { shift: true, .. }
                | InputEvent::Focus
                | InputEvent::Blur => {}
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        if let Some(previous) = self.editing.replace(Editing {
            message,
            input,
            saving: false,
            error: None,
            _events: events,
        }) {
            self.remeasure(previous.message);
        }
        self.remeasure(message);
    }

    fn stop_editing(&mut self, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.take() {
            self.remeasure(editing.message);
            cx.notify();
        }
    }

    /// Saves the editor's text, closing it once saved; text unchanged closes it at once, and
    /// text emptied saves nothing, since a message is deleted, not emptied.
    fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_mut() else {
            return;
        };
        let content = editing.input.read(cx).value().trim().to_owned();
        if content.is_empty() || editing.saving {
            return;
        }
        let message = editing.message;
        let unchanged = self
            .sync
            .store()
            .message(message)
            .is_some_and(|held| held.content == content);
        if unchanged {
            self.stop_editing(cx);
            return;
        }
        editing.saving = true;
        editing.error = None;
        cx.notify();
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |conversation, cx| {
            let edited = sync.edit_message(message, content).await;
            let _ = conversation.update(cx, |conversation, cx| {
                let Some(editing) = conversation
                    .editing
                    .as_mut()
                    .filter(|editing| editing.message == message)
                else {
                    return;
                };
                match edited {
                    Ok(Edited::Edited(_) | Edited::Held(_)) => conversation.stop_editing(cx),
                    Err(error) => {
                        editing.saving = false;
                        editing.error =
                            Some(failure_text(&error, conversation.sync.client().base_url()));
                        conversation.remeasure(message);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Brings `message` into view, reading the history around it when the window lacks it,
    /// and flashes it.
    fn jump_to(&mut self, message: MessageId, cx: &mut Context<Self>) {
        self.linked = Some(message);
        if let Some(at) = self.ids.iter().position(|id| *id == message) {
            self.list.scroll_to_reveal_item(at);
            cx.notify();
            return;
        }
        let load = self.sync.load_around(self.channel, message);
        self.loading = Some(cx.spawn(async move |conversation, cx| {
            let result = load.await;
            let _ = conversation.update(cx, |conversation, cx| {
                conversation.loading = None;
                match result {
                    Ok(()) => {
                        conversation.failure = None;
                        conversation.refresh(cx);
                        if let Some(at) = conversation.ids.iter().position(|id| *id == message) {
                            conversation.list.scroll_to_reveal_item(at);
                        }
                    }
                    Err(error) => {
                        conversation.failure =
                            Some(failure_text(&error, conversation.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// The rows that draw something of `message` besides its own: the replies quoting it, its
    /// echo, drawn from it, and the messages linking to it.
    fn showing(&self, message: MessageId) -> Vec<usize> {
        let store = self.sync.store();
        self.ids
            .iter()
            .enumerate()
            .filter(|(_, id)| {
                store.message(**id).is_some_and(|row| {
                    row.reply_to == Some(message)
                        || row.echo_of == Some(message)
                        || linked::links_to(row, message)
                })
            })
            .map(|(at, _)| at)
            .collect()
    }

    /// The rows with a link whose chip is named by a record of `topics` (`route::link_topics`),
    /// which a rename or an arrival lays out anew.
    fn naming(&self, topics: &[Topic]) -> Vec<usize> {
        // Every kind of topic `link_topics` answers, so that a change of none of them, which
        // most are, reads no row's links.
        let names_by = |topic: &Topic| {
            matches!(
                topic,
                Topic::Community(_)
                    | Topic::Channel(_)
                    | Topic::Message(_)
                    | Topic::Link(_)
                    | Topic::User(_)
            )
        };
        if !topics.iter().any(names_by) {
            return Vec::new();
        }
        let store = self.sync.store();
        self.ids
            .iter()
            .enumerate()
            .filter(|(_, id)| {
                let Some(message) = store.message(**id) else {
                    return false;
                };
                let document = self.document(message);
                document.hrefs().into_iter().any(|href| {
                    match aspen_client_markup::link_target(href, &self.hosts) {
                        LinkTarget::SelfLink(target) => route::link_topics(&target)
                            .iter()
                            .any(|topic| topics.contains(topic)),
                        LinkTarget::Invite { .. } | LinkTarget::External(_) | LinkTarget::Text => {
                            false
                        }
                    }
                })
            })
            .map(|(at, _)| at)
            .collect()
    }

    fn remeasure(&self, message: MessageId) {
        if let Some(at) = self.ids.iter().position(|id| *id == message) {
            self.list.remeasure_items(at..at + 1);
        }
    }

    /// Lays out again the rows that were waiting on the file at `url`, as their own or a linked
    /// message's; any row may draw it, an emoji's picture among them, so the list is drawn again
    /// whatever waited.
    fn arrived(&mut self, url: &str, cx: &mut Context<Self>) {
        for message in self.waits.arrived(url) {
            self.remeasure(message);
            for at in self.showing(message) {
                self.list.remeasure_items(at..at + 1);
            }
        }
        cx.notify();
    }

    /// Does what one of `message`'s files asked.
    fn media(
        &mut self,
        message: MessageId,
        action: MediaAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            MediaAction::Reveal(attachment) => {
                self.revealed_files
                    .entry(message)
                    .or_default()
                    .insert(attachment);
                cx.notify();
            }
            MediaAction::View { pictures, at } => {
                self.open_gallery(message, pictures, at, window, cx)
            }
            MediaAction::Remove { attachment, name } => {
                attachments::confirm_remove(message, attachment, name, &self.sync, window, cx)
            }
        }
    }

    fn open_gallery(
        &mut self,
        message: MessageId,
        pictures: Rc<Vec<Picture>>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revealed = self
            .revealed_files
            .get(&message)
            .cloned()
            .unwrap_or_default();
        let (on_close, on_reveal) = (self.this.clone(), self.this.clone());
        // Focus goes back where it was when the gallery closes.
        let before = window.focused(cx);
        let gallery = cx.new(|cx| {
            Gallery::new(
                pictures,
                at,
                revealed,
                Rc::new(move |window, cx| {
                    let _ = on_close.update(cx, |conversation, cx| {
                        conversation.gallery = None;
                        cx.notify();
                    });
                    if let Some(before) = &before {
                        window.focus(before, cx);
                    }
                }),
                Rc::new(move |attachment, _, cx| {
                    let _ = on_reveal.update(cx, |conversation, cx| {
                        conversation
                            .revealed_files
                            .entry(message)
                            .or_default()
                            .insert(attachment);
                        cx.notify();
                    });
                }),
                cx,
            )
        });
        let focus = gallery.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        self.gallery = Some(gallery);
        cx.notify();
    }

    /// Reads the message a reply answers when the store lacks it, once.
    fn ask_for(&self, message: MessageId, cx: &App) {
        if !self.asked.borrow_mut().insert(message) {
            return;
        }
        let sync = self.sync.clone();
        cx.spawn(async move |_| {
            if let Err(error) = sync.load_message(message).await {
                log::warn!("reading the message a reply answers failed: {error}");
            }
        })
        .detach();
    }

    /// `message`'s text as read, read again only when its content changed.
    fn document(&self, message: &Message) -> Rc<Document> {
        let mut documents = self.documents.borrow_mut();
        if let Some((content, document)) = documents.get(&message.id)
            && *content == message.content
        {
            return document.clone();
        }
        let document = Rc::new(aspen_client_markup::parse(&message.content));
        documents.insert(message.id, (message.content.clone(), document.clone()));
        document
    }

    /// Places the "New Messages" line afresh from the store, remeasuring the rows it leaves and
    /// joins.
    fn follow_line(&mut self) {
        let after = self
            .line
            .follow(Reading::of(&self.sync.store(), self.channel));
        if after == self.line_after {
            return;
        }
        let rows: Vec<usize> = {
            let store = self.sync.store();
            let Some(window) = store.messages(self.channel) else {
                self.line_after = after;
                return;
            };
            [line_at(window, self.line_after), line_at(window, after)]
                .into_iter()
                .flatten()
                .map(|line| match line {
                    LineAt::Top => 0,
                    LineAt::Under(at) => at,
                })
                .filter(|at| *at < self.ids.len())
                .collect()
        };
        self.line_after = after;
        for at in rows {
            self.list.remeasure_items(at..at + 1);
        }
    }

    /// Marks what is on screen read once the frame being drawn is laid out: a deferred call
    /// runs when the effects of the draw are done.
    fn note_seen_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.seen_soon {
            self.seen_soon = true;
            cx.defer_in(window, |conversation, window, _| {
                conversation.seen_soon = false;
                conversation.note_seen(window);
            });
        }
    }

    /// Marks the newest message with any part on screen as read, when the reader is looking at
    /// the window and has not marked the channel unread since opening it. A channel the caller
    /// keeps no read position in (one they do not belong to) is not marked.
    fn note_seen(&self, window: &Window) {
        if !window.is_window_active() {
            return;
        }
        let tracked = {
            let store = self.sync.store();
            let tracked = store.read_state(self.channel).is_some()
                || store
                    .channel(self.channel)
                    .is_some_and(|channel| channel.parent_channel.is_some());
            tracked && !store.unread_held(self.channel)
        };
        if !tracked {
            return;
        }
        if let Some(at) = self.newest_on_screen() {
            self.sync.mark_read(self.channel, self.ids[at]);
        }
    }

    /// The index of the newest row with any part on screen, as the list was last laid out.
    fn newest_on_screen(&self) -> Option<usize> {
        let count = self.ids.len().min(self.list.item_count());
        // Pinned to its end, the list shows its last row. GPUI's per-row bounds read every row
        // as above the view then, since they measure from the logical scroll top, which a list
        // aligned to its bottom puts past its last row.
        if self.list.logical_scroll_top().item_ix >= count {
            return count.checked_sub(1);
        }
        // Rows below the view are skipped from the newest up; a row not yet measured ends the
        // search, since where it lies is unknown.
        for at in (0..count).rev() {
            match self.list.item_is_below_viewport(at) {
                Some(true) => continue,
                Some(false) => {
                    return (self.list.item_is_above_viewport(at) == Some(false)).then_some(at);
                }
                None => return None,
            }
        }
        None
    }

    /// Takes the list's size as it was last laid out, working the groups out afresh under new
    /// metrics. Whether the list has been laid out yet.
    fn measure(&mut self, window: &Window) -> bool {
        let bounds = self.list.viewport_bounds();
        if bounds.size.width <= px(0.) {
            return false;
        }
        let rem = window.rem_size();
        let width = f32::from(bounds.size.width);
        // The `text_sm` messages are set in, and the line height the TypeScript client falls
        // back on; an average character of the sans faces is about half the text's size.
        let font = f32::from(rem) * 0.875;
        let body =
            (width - f32::from(BESIDE_COLUMN.to_pixels(rem)) - f32::from(ROW_END.to_pixels(rem)))
                .max(1.);
        let metrics = ListMetrics {
            text: TextMetrics {
                column: (width - f32::from(BESIDE_COLUMN.to_pixels(rem))).max(1.),
                line_height: font * 1.5,
                char_width: font / 2.,
            },
            body,
            embedded: linked::column(body, rem),
            height: f32::from(window.viewport_size().height - bounds.origin.y),
        };
        if self.metrics != Some(metrics) {
            self.metrics = Some(metrics);
            self.decided.clear();
            self.regroup();
        }
        true
    }

    /// Works out which messages continue the group above them.
    fn regroup(&mut self) {
        let Some(metrics) = self.metrics else {
            return;
        };
        let candidates: Vec<Candidate> = {
            let store = self.sync.store();
            self.ids
                .iter()
                .filter_map(|id| store.message(*id))
                .map(|message| Candidate {
                    id: message.id,
                    author: message.author,
                    at: message.timestamp.timestamp_millis(),
                    alone: groups::stands_alone(message.kind),
                    height: groups::estimate_height(
                        &contents_of(message, &store, self.loopback),
                        metrics.text,
                    ),
                    // A reply's line stands above it, between it and the message before.
                    break_before: message.reply_to.is_some(),
                })
                .collect()
        };
        let io = self.io.clone();
        let day = move |at: i64| io.local_time(at).day();
        let continuing = groups::continuations(
            &candidates,
            metrics.height * GROUP_HEIGHT_SHARE,
            &mut self.decided,
            &day,
        );
        // A row that gained or lost its head changed height.
        for (at, id) in self.ids.iter().enumerate() {
            if continuing.contains(id) != self.continuing.contains(id) {
                self.list.remeasure_items(at..at + 1);
            }
        }
        self.continuing = continuing;
        // A message that left the window is decided afresh if it returns.
        let kept: HashSet<MessageId> = candidates.iter().map(|c| c.id).collect();
        self.decided.retain(|id, _| kept.contains(id));
    }

    /// Whether the view is a screen or more above the newest message the list holds, as far as
    /// the rows measured so far say.
    fn view_far_back(&self) -> bool {
        let height = self.list.viewport_bounds().size.height;
        if height <= px(0.) {
            return false;
        }
        let max = self.list.max_offset_for_scrollbar().y;
        let at = -self.list.scroll_px_offset_for_scrollbar().y;
        max - at >= height
    }

    /// Whether the jump to the latest messages is offered: while the window lacks the newest
    /// messages, or while the view is a screen or more above the newest it holds.
    fn offers_jump(&self) -> bool {
        self.jumping
            || self.far_back
            || self
                .sync
                .store()
                .messages(self.channel)
                .is_some_and(|window| !window.at_latest)
    }

    /// Brings the list to the newest messages: to the end of what it holds at once, and, where
    /// that is not the latest, to the newest page once read, following it rather than any page
    /// already being read. The pill says the newest are on their way meanwhile.
    fn jump_to_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.jumping {
            return;
        }
        self.jumping = true;
        cx.notify();
        cx.defer_in(window, |conversation, _, cx| {
            conversation.list.scroll_to_end();
            let at_latest = conversation
                .sync
                .store()
                .messages(conversation.channel)
                .is_some_and(|window| window.at_latest);
            if at_latest {
                conversation.jumping = false;
                conversation.far_back = false;
                cx.notify();
                return;
            }
            let load = conversation.sync.load_latest(conversation.channel);
            conversation.loading = Some(cx.spawn(async move |conversation, cx| {
                let result = load.await;
                let _ = conversation.update(cx, |conversation, cx| {
                    conversation.loading = None;
                    conversation.jumping = false;
                    conversation.far_back = false;
                    conversation.failure = result
                        .err()
                        .map(|error| failure_text(&error, conversation.sync.client().base_url()));
                    conversation.refresh(cx);
                    conversation.list.scroll_to_end();
                    cx.notify();
                });
            }));
        });
    }

    /// The pill that brings the conversation back to its newest messages (`JumpToLatest`).
    fn jump_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let jumping = self.jumping;
        h_flex()
            .absolute()
            .bottom_3()
            .left_0()
            .right_0()
            .justify_center()
            .child(
                Button::new("jump-to-latest")
                    .primary()
                    .rounded(px(9999.))
                    .shadow_md()
                    .loading(jumping)
                    .label(if jumping {
                        tr::jumping_to_latest()
                    } else {
                        tr::jump_to_latest()
                    })
                    .on_click(cx.listener(|conversation, _, window, cx| {
                        conversation.jump_to_latest(window, cx)
                    })),
            )
    }

    fn load_latest(&mut self, cx: &mut Context<Self>) {
        let load = self.sync.load_latest(self.channel);
        self.await_load(load, cx);
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        let has_older = self
            .sync
            .store()
            .messages(self.channel)
            .is_some_and(|window| window.has_older);
        if has_older {
            let load = self.sync.load_older(self.channel);
            self.await_load(load, cx);
        }
    }

    fn await_load(&mut self, load: aspen_client_core::sync::WindowLoad, cx: &mut Context<Self>) {
        self.loading = Some(cx.spawn(async move |conversation, cx| {
            let result = load.await;
            let _ = conversation.update(cx, |conversation, cx| {
                conversation.loading = None;
                conversation.failure = result
                    .err()
                    .map(|error| failure_text(&error, conversation.sync.client().base_url()));
                cx.notify();
            });
        }));
    }

    /// Lays the newest row out again, under which the caller's unsent messages are drawn.
    fn remeasure_foot(&self) {
        if let Some(last) = self.ids.len().checked_sub(1) {
            self.list.remeasure_items(last..last + 1);
        }
    }

    /// Whether the list reaches the channel's newest message, under which the caller's unsent
    /// messages are drawn.
    fn at_latest(&self) -> bool {
        self.sync
            .store()
            .messages(self.channel)
            .is_none_or(|window| window.at_latest)
    }

    fn row(&self, at: usize, cx: &App) -> AnyElement {
        let message = self.message_row(at, cx);
        let message = match (at + 1 == self.ids.len() && self.at_latest())
            .then(|| self.unsent_rows(cx))
            .flatten()
        {
            Some(unsent) => v_flex()
                .w_full()
                .child(message)
                .child(unsent)
                .into_any_element(),
            None => message,
        };
        let line = self
            .sync
            .store()
            .messages(self.channel)
            .and_then(|window| line_at(window, self.line_after));
        match line {
            Some(LineAt::Top) if at == 0 => v_flex()
                .w_full()
                .child(new_messages_line(cx))
                .child(message)
                .into_any_element(),
            Some(LineAt::Under(under)) if under == at => v_flex()
                .w_full()
                .child(message)
                .child(new_messages_line(cx))
                .into_any_element(),
            _ => message,
        }
    }

    fn message_row(&self, at: usize, cx: &App) -> AnyElement {
        match self.ids.get(at) {
            Some(id) => self.message_row_of(*id, false, cx),
            None => div().into_any_element(),
        }
    }

    /// `message`, which starts a thread, drawn at the head of the thread's panel as a row of
    /// this, its channel's, conversation: headed, and without its thread's summary or a way to
    /// open the thread it heads. `None` while the store lacks it.
    pub fn starter_row(&self, message: MessageId, cx: &App) -> Option<AnyElement> {
        self.sync.store().message(message)?;
        Some(self.message_row_of(message, true, cx))
    }

    /// The row of message `id`; `starter` when it is drawn as the head of its thread's panel
    /// ([`Conversation::starter_row`]).
    fn message_row_of(&self, id: MessageId, starter: bool, cx: &App) -> AnyElement {
        let store = self.sync.store();
        let Some(message) = store.message(id) else {
            return div().into_any_element();
        };
        let community = store
            .channel(self.channel)
            .and_then(|channel| channel.community);
        // A system notice stands alone, under no header, with nothing to do to it.
        if let Some(notice) =
            crate::notices::notice(message, community, &self.sync, &self.on_jump, cx)
        {
            return div()
                .id(SharedString::from(format!("message-{id}")))
                .w_full()
                .pl(BESIDE_COLUMN)
                .pr(ROW_END)
                .py_1p5()
                .child(notice)
                .into_any_element();
        }
        let in_thread = store
            .channel(self.channel)
            .is_some_and(|channel| channel.parent_channel.is_some());
        let permissions = store.channel_access(self.channel);
        let editing = self
            .editing
            .as_ref()
            .filter(|editing| editing.message == id);
        let actions = MessageActions::of(
            message,
            Reader {
                me: store.my_user_id(),
                permissions,
                in_thread,
                threads_offered: !starter,
            },
            store
                .user(message.author)
                .is_some_and(|author| author.system),
        );
        let echo_target = store
            .channel(self.channel)
            .and_then(|thread| thread.parent_channel)
            .filter(|_| actions.echo)
            .map(|parent| echo_target(&store, parent));
        let target = Target {
            message: id,
            actions,
            can_reply: permissions.contains(if in_thread {
                Permissions::SEND_IN_THREADS
            } else {
                Permissions::SEND_MESSAGES
            }),
            text: message.content.clone().into(),
            link: message_url(
                self.sync.client().base_url(),
                community
                    .map(|community| community.0.to_string())
                    .as_deref(),
                &self.channel.0.to_string(),
                &id.0.to_string(),
            )
            .unwrap_or_default()
            .into(),
            community,
            has_reactions: store
                .reactions(id)
                .is_some_and(|reactions| !reactions.is_empty()),
            echo_target,
        };
        let media = attachments::contents(message, &store, Some(&self.sync), self.loopback);
        let echoed = message
            .echo_of
            .filter(|_| message.kind == MessageKind::ThreadEcho);
        let text = match (editing, echoed) {
            (Some(editing), _) => Some(self.editor(editing, cx)),
            (None, Some(reply)) => Some(self.echoed(reply, community, &store, cx)),
            // A message that is only links to pictures shows the pictures alone.
            (None, None) if media.picture_only => None,
            (None, None) => {
                let drawing = Drawing {
                    message: id,
                    store: &store,
                    community,
                    hosts: &self.hosts,
                    revealed: &self.revealed,
                    on_click: self.on_click.clone(),
                    sync: &self.sync,
                    loopback: self.loopback,
                };
                let body = div()
                    .w_full()
                    .text_sm()
                    .child(markdown::body(&self.document(message), &drawing, cx))
                    .into_any_element();
                Some(match message.kind {
                    MessageKind::Warning => {
                        crate::manage::warning::framed(message, &self.sync, body, cx)
                    }
                    MessageKind::Standard
                    | MessageKind::Poll
                    | MessageKind::PollClosed
                    | MessageKind::Command
                    | MessageKind::ThreadEcho
                    | MessageKind::Call
                    | MessageKind::MissedCall
                    | MessageKind::MemberJoined
                    | MessageKind::CommunityGrew
                    | MessageKind::Unrecognized => body,
                })
            }
        };
        let column = self.metrics.map_or(f32::MAX, |metrics| metrics.body);
        let this = self.this.clone();
        let on_media: OnMedia = Rc::new(move |action, window, cx| {
            let _ = this.update(cx, |conversation, cx| {
                conversation.media(id, action, window, cx)
            });
        });
        let (menu_target, on_chosen, sync) =
            (target.clone(), self.on_chosen.clone(), self.sync.clone());
        let message_menu: MessageMenu =
            Rc::new(move |popup| message_actions::menu(popup, &menu_target, &on_chosen, &sync));
        let (no_files, no_cards) = (HashSet::new(), HashSet::new());
        let files = attachments::draw(
            &MediaDrawing {
                message,
                io: &self.io,
                column,
                revealed: self.revealed_files.get(&id).unwrap_or(&no_files),
                may_remove: target.actions.delete,
                on_media,
                message_menu,
                waits: &self.waits,
            },
            &media,
            cx,
        );
        let this = self.this.clone();
        let on_reveal: OnRevealCard = Rc::new(move |url, _, cx| {
            let _ = this.update(cx, |conversation, cx| {
                conversation
                    .revealed_cards
                    .entry(id)
                    .or_default()
                    .insert(url);
                cx.notify();
            });
        });
        let cards = link_cards::cards(
            &CardDrawing {
                message: id,
                hostname: &self.hostname,
                column,
                revealed: self.revealed_cards.get(&id).unwrap_or(&no_cards),
                on_reveal,
                waits: &self.waits,
            },
            &media.cards,
            cx,
        );
        let poll = message
            .poll
            .filter(|_| message.kind == MessageKind::Poll)
            .map(|poll| {
                let this = self.this.clone();
                crate::polls::card(
                    poll,
                    &self.sync,
                    Rc::new(move |cx| {
                        let _ = this.update(cx, |conversation, cx| {
                            conversation.remeasure(id);
                            cx.notify();
                        });
                    }),
                )
            });
        let body = v_flex()
            .w_full()
            .min_w_0()
            .children(text)
            .children(poll)
            .children(files)
            .when(!cards.is_empty(), |body| {
                body.child(v_flex().mt_1().gap_1().children(cards))
            })
            .when(editing.is_none(), |body| {
                body.children(self.linked_messages(message, &store, cx))
            })
            .children(
                Chips {
                    message: id,
                    store: &store,
                    community,
                    can_react: permissions.contains(Permissions::ADD_REACTIONS),
                    sync: &self.sync,
                    loopback: self.loopback,
                }
                .draw(cx),
            )
            .children(message.thread.filter(|_| !starter).map(|thread| {
                let this = self.this.clone();
                summary_link(
                    thread,
                    &store,
                    &self.sync,
                    &self.io,
                    move |_, cx| {
                        let _ = this.update(cx, |_, cx| cx.emit(OpenThread(id)));
                    },
                    cx,
                )
            }))
            .into_any_element();
        let contents = if self.continuing.contains(&id) && !starter {
            div()
                .pl(BESIDE_COLUMN)
                .pr_4()
                .py_0p5()
                .child(body)
                .into_any_element()
        } else {
            self.headed(message, community, body, &store, cx)
        };
        drop(store);
        let shows_actions =
            (self.pointer.over() == Some(id) || self.menu_open == Some(id)) && editing.is_none();
        let menu = self.this.clone();
        let (menu_target, on_chosen, sync) =
            (target.clone(), self.on_chosen.clone(), self.sync.clone());
        div()
            .id(SharedString::from(format!("message-{id}")))
            .relative()
            .w_full()
            .on_hover(self.on_pointer(Under::Row, id))
            .when(self.linked == Some(id), |row| row.child(flash(id, cx)))
            .child(contents)
            .when(shows_actions, |row| {
                let on_menu = move |open: &bool, _: &mut Window, cx: &mut App| {
                    let open = *open;
                    let _ = menu.update(cx, |conversation, cx| {
                        if open {
                            conversation.menu_open = Some(id);
                        } else if conversation.menu_open == Some(id) {
                            conversation.menu_open = None;
                        }
                        cx.notify();
                    });
                };
                row.child(message_actions::bar(
                    &target,
                    &self.on_chosen,
                    &self.sync,
                    on_menu,
                    self.on_pointer(Under::Bar, id),
                    cx,
                ))
            })
            .context_menu(move |popup, _, _| {
                message_actions::menu(popup, &menu_target, &on_chosen, &sync)
            })
            .into_any_element()
    }

    /// An echo's text, which is its thread reply's, drawn from the reply so the reply's edits
    /// show, then the way to the thread; the reply is read when it is not held, and said deleted
    /// when it is gone (`EchoedReply`).
    fn echoed(
        &self,
        reply: MessageId,
        community: Option<CommunityId>,
        store: &RecordStore,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let Some(held) = store.message(reply) else {
            if store.missing(Missing::Message(reply)) {
                return div()
                    .text_sm()
                    .italic()
                    .text_color(theme.muted_foreground)
                    .child(tr::threads::reply_deleted())
                    .into_any_element();
            }
            self.ask_for(reply, cx);
            return v_flex()
                .gap_1p5()
                .py_0p5()
                .child(Skeleton::new().h(px(14.)).w(relative(0.75)))
                .child(Skeleton::new().h(px(12.)).w(px(80.)))
                .into_any_element();
        };
        let drawing = Drawing {
            message: reply,
            store,
            community,
            hosts: &self.hosts,
            revealed: &self.revealed,
            on_click: self.on_click.clone(),
            sync: &self.sync,
            loopback: self.loopback,
        };
        let this = self.this.clone();
        v_flex()
            .w_full()
            .gap_1()
            .child(div().w_full().text_sm().child(markdown::body(
                &self.document(held),
                &drawing,
                cx,
            )))
            .children(view_thread_link(
                held.channel_id,
                store,
                &self.sync,
                move |starter, _, cx| {
                    let _ = this.update(cx, |_, cx| cx.emit(OpenThread(starter)));
                },
                cx,
            ))
            .into_any_element()
    }

    /// Tells the pointer entering and leaving `message`'s row or bar.
    fn on_pointer(
        &self,
        under: Under,
        message: MessageId,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let this = self.this.clone();
        move |entered, _, cx| {
            let _ = this.update(cx, |conversation, cx| {
                if conversation.pointer.moved(under, message, *entered) {
                    cx.notify();
                }
            });
        }
    }

    /// A message that begins its author's group: the line of what it replies to, then its
    /// author's picture, name, and when it was sent, beside its body.
    fn headed(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        body: AnyElement,
        store: &RecordStore,
        cx: &App,
    ) -> AnyElement {
        let author: SharedString = store
            .user(message.author)
            .map(|user| {
                community
                    .and_then(|community| store.nickname(community, user.id))
                    .unwrap_or_else(|| shown_name(user))
                    .to_owned()
            })
            .unwrap_or_default()
            .into();
        let icon = store.user(message.author).and_then(|user| user.icon);
        let place = crate::profile_card::Place {
            community,
            channel: Some(self.channel),
        };
        let sent = i18n::date_time(self.io.local_time(message.timestamp.timestamp_millis()));
        let reply_line = message.reply_to.map(|original| {
            if store.message(original).is_none()
                && store.linked_message(original).is_none()
                && !store.missing(Missing::Message(original))
            {
                self.ask_for(original, cx);
            }
            replies::line(message, original, community, store, &self.on_jump, cx)
        });
        let theme = cx.theme();
        v_flex()
            .w_full()
            .px_4()
            .pt_3()
            .pb_0p5()
            .gap_0p5()
            .children(reply_line)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_3()
                    .child(
                        crate::profile_card::picture_button(
                            ElementId::Name(format!("author-picture-{}", message.id.0).into()),
                            &self.sync,
                            message.author,
                            &author,
                            icon,
                            place,
                            cx,
                        )
                        .flex_none()
                        .size(AVATAR)
                        .mt_0p5(),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_x_2()
                                    .items_baseline()
                                    .child(
                                        crate::profile_card::name_button(
                                            ElementId::Name(
                                                format!("author-name-{}", message.id.0).into(),
                                            ),
                                            &self.sync,
                                            message.author,
                                            author.to_string(),
                                            place,
                                        )
                                        .text_sm()
                                        .font_semibold()
                                        .when_some(
                                            crate::manage::colors::name_color(
                                                &self.sync,
                                                message.author,
                                                community,
                                                cx,
                                            ),
                                            |name, color| name.text_color(color),
                                        ),
                                    )
                                    .when(message.kind == MessageKind::ThreadEcho, |line| {
                                        line.child(
                                            h_flex()
                                                .gap_1()
                                                .whitespace_nowrap()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(
                                                    Icon::ArrowBendDownRight
                                                        .along_text()
                                                        .size(px(12.)),
                                                )
                                                .child(tr::threads::replied_in_thread()),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(sent),
                                    ),
                            )
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    /// The editor a message's body gives way to while it is rewritten: Enter saves, Shift+Enter
    /// starts a new line, and Escape leaves it as it was.
    fn editor(&self, editing: &Editing, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (cancel, save, escape) = (self.this.clone(), self.this.clone(), self.this.clone());
        v_flex()
            .w_full()
            .mt_1()
            .gap_1()
            .on_action(move |_: &Escape, _, cx| {
                let _ = escape.update(cx, |conversation, cx| conversation.stop_editing(cx));
            })
            .child(Textarea::new(&editing.input).aria_label(tr::edit_message_label()))
            .children(editing.error.clone().map(|error| {
                div()
                    .id("edit-failed")
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().child(tr::editing_hint()))
                    .child(
                        Button::new("edit-cancel")
                            .ghost()
                            .xsmall()
                            .label(tr::cancel())
                            .on_click(move |_, _, cx| {
                                let _ = cancel
                                    .update(cx, |conversation, cx| conversation.stop_editing(cx));
                            }),
                    )
                    .child(
                        Button::new("edit-save")
                            .ghost()
                            .xsmall()
                            .label(tr::save())
                            .disabled(editing.saving)
                            .on_click(move |_, window, cx| {
                                let _ = save.update(cx, |conversation, cx| {
                                    conversation.save_edit(window, cx)
                                });
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// A message being rewritten in place of its body.
struct Editing {
    message: MessageId,
    input: Entity<TextareaState>,
    saving: bool,
    /// Why the last save failed, shown until the next try.
    error: Option<String>,
    _events: Subscription,
}

/// The accent line under the last message read, with "New Messages" at its centre.
/// How long a linked message's flash fades over (`--motion-highlight`).
const FLASH: Duration = Duration::from_millis(1600);

/// Behind the row of the message a link led to, the accent's soft tint, fading as `motion-flash`
/// fades it, or held while motion is reduced, as the TypeScript client holds it.
fn flash(message: MessageId, cx: &App) -> AnyElement {
    let tint = cx.tokens().accent_soft;
    let ground = div().absolute().inset_0().bg(tint);
    if cx.reduce_motion() {
        return ground.into_any_element();
    }
    ground
        .with_animation(
            SharedString::from(format!("flash-{message}")),
            // `--motion-ease-in` starts slowly and ends at speed, as a square does.
            Animation::new(FLASH).with_easing(quadratic),
            move |ground, delta| ground.bg(tint.opacity(1. - delta)),
        )
        .into_any_element()
}

fn new_messages_line(cx: &App) -> impl IntoElement {
    let accent = cx.theme().primary;
    let rule = || div().h(px(1.)).flex_1().bg(accent);
    h_flex()
        .id("new-messages")
        .role(Role::Splitter)
        .aria_label(tr::new_messages())
        .items_center()
        .gap_2()
        .px_4()
        .py_1()
        .text_xs()
        .font_semibold()
        .text_color(accent)
        .child(rule())
        .child(tr::new_messages())
        .child(rule())
}

/// What `message` holds, as far as its height goes.
fn contents_of<'a>(message: &'a Message, store: &RecordStore, loopback: bool) -> Contents<'a> {
    let media = attachments::contents(message, store, None, loopback);
    let (pictures, files) = attachments::measured(&media);
    Contents {
        content: if media.picture_only {
            ""
        } else {
            &message.content
        },
        pictures,
        files,
        cards: media.cards.len(),
        poll: message.poll.is_some(),
        reactions: store.reactions(message.id).is_some(),
        thread: message.thread.is_some(),
        reply: message.reply_to.is_some(),
    }
}

impl EventEmitter<OpenThread> for Conversation {}

impl Conversation {
    /// The note a thread with no replies shows where they would be.
    fn no_replies(&self, cx: &App) -> Option<AnyElement> {
        let store = self.sync.store();
        let thread = store.channel(self.channel)?;
        let empty = thread.parent_channel.is_some()
            && store
                .messages(self.channel)
                .is_some_and(|window| window.ids.is_empty() && !window.has_older);
        empty.then(|| {
            div()
                .px_4()
                .py_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr::threads::no_replies())
                .into_any_element()
        })
    }
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.measure(window) {
            // Nothing is grouped until the list has been laid out once.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        // What is on screen changes with every change drawn.
        self.note_seen_soon(window, cx);
        let entity = cx.entity();
        let messages = list(self.list.clone(), move |at, _, cx| {
            entity.read(cx).row(at, cx)
        })
        .flex_1()
        .size_full();
        v_flex()
            .id("conversation")
            .relative()
            .flex_1()
            .size_full()
            .min_h_0()
            // Files dropped anywhere on the conversation are attached, as a paste's are.
            .on_drop(
                cx.listener(|conversation, paths: &ExternalPaths, window, cx| {
                    conversation
                        .composer
                        .update(cx, |composer, cx| composer.dropped(paths, window, cx));
                }),
            )
            .child(
                div()
                    .id("messages")
                    .relative()
                    .flex_1()
                    .size_full()
                    .min_h_0()
                    // A row's actions show while the pointer is over it, or while a menu they
                    // opened is open; leaving the list puts them away.
                    .on_hover(cx.listener(|conversation, hovered: &bool, _, cx| {
                        if !*hovered && conversation.pointer.over().is_some() {
                            conversation.pointer = Pointer::default();
                            cx.notify();
                        }
                    }))
                    // The reader's own scroll moves on from a linked message.
                    .on_scroll(cx.listener(|conversation, _: &ScrollEvent, _, cx| {
                        if conversation.linked.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .children(self.no_replies(cx))
                    .child(messages)
                    .when(self.offers_jump(), |list| list.child(self.jump_pill(cx))),
            )
            // With no message to draw them under, unsent messages are drawn under the list.
            .when(self.ids.is_empty(), |conversation| {
                conversation.children(self.unsent_rows(cx))
            })
            .children(self.failure.clone().map(|failure| {
                div()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(failure)
            }))
            .child(self.composer.clone())
            .child(drop_veil(cx))
            // The gallery lies over the whole window, drawn after everything else.
            .children(self.gallery.clone().map(|gallery| {
                deferred(anchored().position(point(px(0.), px(0.))).child(gallery)).with_priority(1)
            }))
    }
}

impl Drop for Conversation {
    /// Leaving the channel lets it be read again though it was marked unread, and reports what
    /// was read in it straight away.
    fn drop(&mut self) {
        self.sync.release_unread_hold(self.channel);
        self.sync.flush_reads();
    }
}

/// What lies over the conversation while files are dragged over it (`DropZone`): that they
/// will be attached. Hidden otherwise, and from assistive technology always, since the drop says
/// what it did.
fn drop_veil(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut veil = div()
        .absolute()
        .inset_2()
        .flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .border_2()
        .border_dashed()
        .border_color(theme.primary)
        .bg(theme.background.opacity(0.85))
        .text_lg()
        .font_semibold()
        .text_color(theme.primary)
        .child(tr::drop_to_attach())
        .drag_over::<ExternalPaths>(|mut style, _, _, _| {
            style.visibility = Some(Visibility::Visible);
            style
        });
    veil.style().visibility = Some(Visibility::Hidden);
    veil
}

/// The home deployment's address as a link names it: host and port, the port left out where it
/// is the scheme's own, in lower case (`KnownHosts`).
pub(crate) fn home_host(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url).ok()?;
    let host = url.host_str()?.to_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}
