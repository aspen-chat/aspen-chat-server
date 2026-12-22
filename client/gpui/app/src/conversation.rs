//! One channel's conversation: its loaded window of messages, newest at the bottom, and the
//! message box beneath (`composer`). A thread's conversation ([`Conversation::thread`]) reads
//! down from the top, as a short thread beside its channel does. A message that starts a thread
//! shows the thread's summary under it, and asks the view holding the conversation to open the
//! thread ([`OpenThread`]) when it or the message's Reply in thread is pressed.

mod hearing;
mod linked;
mod plugins;
#[cfg(test)]
mod tests;
mod unsent;

use crate::announce::Arrivals;
use crate::attachments::{self, MediaAction, MediaDrawing, MessageMenu, OnMedia};
use crate::bottom_sheet;
use crate::composer::Composer;
use crate::composer::editor::{Done as EditorDone, MessageEditor};
use crate::contained::{self, contained};
use crate::embed::{self, BrowserView};
use crate::failure::failure_text;
use crate::gallery::Gallery;
use crate::heard::{Heard, Teller};
use crate::hold::{self, Hold};
use crate::home::rows::{RowKey, Within, row_key};
use crate::icons::Icon;
use crate::link_cards::{self, CardDrawing, OnPlayCard, OnRevealCard};
use crate::listed::Asked;
use crate::markdown::{self, Clicked, Drawing, GroupTime, OnClick, Pointed, SpoilerKey};
use crate::media::{Arrived, Media, Waits};
use crate::message_actions::{
    self, ActionsFocus, BarButton, Chosen, OnChosen, Pointer, Target, Under,
};
use crate::message_end::{Ending, Tail, Trail};
use crate::message_text::{self, MessageText};
use crate::motion;
use crate::named_menu::NamedContextMenu as _;
use crate::navigate::{self, Navigate};
use crate::person_chip::{name_on_the_way, on_the_way};
use crate::reactions::Chips;
use crate::replies::{self, OnJump};
use crate::scroll_diagnostics;
use crate::theme::ActiveTokens as _;
use crate::threads::{summary_link, view_thread_link};
use crate::waiting;
use aspen_client_core::blocked_runs::Runs;
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::deployments::Deployments;
use aspen_client_core::groups::{self, Candidate, Contents, GROUP_HEIGHT_SHARE, TextMetrics};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::media::Picture;
use aspen_client_core::message_actions::{MessageActions, Reader};
use aspen_client_core::net::Error;
use aspen_client_core::new_messages::{LineAt, NewMessagesLine, Reading, line_at};
use aspen_client_core::paging::{self, Ends, Heading, Place};
use aspen_client_core::route;
use aspen_client_core::store::{Missing, RecordStore, Topic};
use aspen_client_core::sync::UploadKey;
use aspen_client_core::sync::{Reply, ShownSet, Status, Sync, Watched};
use aspen_client_core::threads::echo_target;
use aspen_client_io::Io;
use aspen_client_markup::links::message_url;
use aspen_client_markup::{Document, KnownHosts, LinkTarget};
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::permissions::Permissions;
use aspen_wire::{AttachmentId, ChannelId, CommunityId, HeldMessageId, MessageId};
use gpui_kit::base::ElementExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle};
use gpui_kit::component::{ActiveTheme, Sizable as _, StyledExt, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hearing::Hearing;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use web_time::Instant;

/// How far past the visible rows the list lays messages out, so a scroll shows them at once.
const OVERDRAW: Pixels = px(800.);
/// What the list keeps clear on either side of its rows (`MessageList`'s `px-4`).
const LIST_SIDES: Rems = rems(1.);
/// What stands between one row and the next, above each row (`in_the_list`), which centring a
/// row leaves out.
const ROW_GAP: Rems = rems(0.25);
/// What a row's ground reaches past what it holds, at its sides, above and below a group of an
/// author's messages, and above and below each message within one (`MessageItem`).
const ROW_SIDES: Rems = rems(0.5);
const GROUP_ENDS: Rems = rems(0.375);
const WITHIN_GROUP: Rems = rems(0.125);
/// The picture of a message's author, and the gap between it and what they wrote.
const AVATAR: Rems = rems(2.75);
const BESIDE_AVATAR: Rems = rems(0.75);
/// What a notice, which has no author, leaves empty where a picture would be (`NoticeRow`).
const NOTICE_COLUMN: Rems = rems(2.5);
/// From the list's edge to the column a message's text sets in.
const BESIDE_COLUMN: Rems = rems(LIST_SIDES.0 + ROW_SIDES.0 + AVATAR.0 + BESIDE_AVATAR.0);
/// From the end of the column a message's body is drawn in to the list's edge.
const ROW_END: Rems = rems(LIST_SIDES.0 + ROW_SIDES.0);
/// What the list keeps clear above its first row and below its last.
const LIST_ENDS: Rems = rems(0.75);

/// What a message's row is called where it fails to draw.
const A_MESSAGE: &str = "a message";
/// How long after a message arrives its row, drawn for the first time, rises into place
/// (`MessageItem`'s `ARRIVING_MS`): long enough for the frame after the arrival, so history
/// read in later is never taken for an arrival.
const ARRIVING_MS: i64 = 1000;

/// How long after a message is deleted its leaving may still be drawn (`departing.ts`'s
/// `RECENT_MS`): a message that leaves the window later went with the window, not with a deletion.
const DEPARTING_MS: i64 = 1000;

/// A message deleted while shown, drawn for a moment as an empty space of its height that closes
/// (`DepartingSpace`), so what was below it moves up into its place rather than jumping.
struct Departing {
    /// The message still in the window that it came after, whose row draws the space under it;
    /// `None` when it was first, and the first row draws it above its message.
    after: Option<MessageId>,
    height: Pixels,
    /// When the list left it out, after which a space never drawn is forgotten.
    left: Instant,
    /// When its space was first drawn, from which it closes; a slow frame drawing the list without
    /// it does not use the closing up unseen.
    started: Cell<Option<Instant>>,
}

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

/// Tells the view holding a conversation that the reader scrolled on from the message a link
/// led to ([`Conversation::linked`]), which the page's address names until then.
pub struct LeftLinked;

pub struct Conversation {
    this: WeakEntity<Conversation>,
    sync: Sync,
    io: Io,
    channel: ChannelId,
    /// The window's messages as the list holds them, oldest first.
    ids: Vec<MessageId>,
    arrivals: Arrivals,
    list: ListState,
    composer: Entity<Composer>,
    /// What went wrong with the last read, shown until the next succeeds.
    failure: Option<String>,
    /// A read that places the window afresh: the latest, or around a message jumped to.
    loading: Option<Task<()>>,
    /// Whether the store may have let the window go since it was last read, or the read failed
    /// for want of a connection: to be read again, if the store lacks it, once the sync is live
    /// (`read_again_if_let_go`).
    let_go: bool,
    /// The page being read at each end of the window (`paging`).
    older: Option<Task<()>>,
    newer: Option<Task<()>>,
    /// Which way the reader last moved through the list; `None` until they do, and again after
    /// the window is placed afresh.
    heading: Option<Heading>,
    /// What the list shows, which the store keeps while it does (`settle_shown`).
    shown: ShownSet,
    /// Whether the window the list holds reaches the latest message, as last taken in.
    held_at_latest: bool,
    /// The newest message on screen or focused, which no page read above drops.
    watched: Watched,
    /// Whether the view was a screen or more above the newest message the list holds when it
    /// last scrolled.
    far_back: bool,
    /// Whether the jump to the latest messages was pressed and the list is on its way there.
    jumping: bool,
    /// The runs of messages by people the reader blocked in the window (`blocked_runs`).
    runs: Runs,
    /// The runs the reader opened, each by its oldest message, as the TypeScript client's
    /// `BlockedRun` keys its own: a run that gains an older message (a page read above) is
    /// closed again.
    open_runs: HashSet<MessageId>,
    /// The message a link or a jump led to while the window lacks it, until it arrives and opens
    /// the run it is in, once: closing the run again keeps it closed, as the TypeScript client's
    /// `BlockedRun` opens for each link followed.
    unopened_link: Option<MessageId>,
    /// The thread starters by people the reader blocked that they opened here, to read at the
    /// head of their threads.
    open_starters: HashSet<MessageId>,
    /// How each row was last laid out as far as runs go, so a change to the runs lays out again
    /// only the rows whose shape it changed.
    shapes: HashMap<MessageId, Shape>,
    /// The metrics the groups were worked out under; `None` until the list is laid out.
    metrics: Option<ListMetrics>,
    /// The size and spacing the reader chose for messages, which the rows are drawn at.
    text: MessageText,
    /// What each message in the window was decided to be, a continuation of the group above it
    /// or not, kept while it stays in the window (`groups::continuations`).
    decided: HashMap<MessageId, bool>,
    continuing: HashSet<MessageId>,
    /// The oldest and the newest messages of the window where nothing lies beyond them: the row of
    /// each keeps the list's end clear, and the oldest's says that the channel begins there.
    ends: (Option<MessageId>, Option<MessageId>),
    line: NewMessagesLine,
    /// The message the "New Messages" line goes under, as `line` last placed it.
    line_after: Option<MessageId>,
    /// Whether what is on screen is to be marked read after the next frame.
    seen_soon: bool,
    /// Whether a page or a video was full screen over the list as it was last drawn.
    under_full_screen: bool,
    /// Whether the list has been drawn without one since, and where focus came back to is yet to be
    /// looked for.
    uncovered: bool,
    /// The deployment's addresses, which tell its own links from others'.
    hosts: KnownHosts,
    /// Opens a link to the app where it leads.
    navigate: Navigate,
    /// The message a link or a jump led to, flashed as it comes into view and held out until
    /// the reader scrolls (`highlightId` in `MessageList.tsx`).
    linked: Option<MessageId>,
    /// Set when the scrollbar moves the list, which only the reader does (`SteeredList`).
    steered_by_bar: Rc<Cell<bool>>,
    /// The record of what the list does with its offset, in a debug build that keeps one.
    scroll_watch: scroll_diagnostics::Watch,
    /// When each message that arrived while the reader was here began rising into place
    /// (`arriving_since`), kept for the messages in the window.
    arriving: RefCell<HashMap<MessageId, Instant>>,
    /// The messages deleted while shown whose spaces are closing (`note_departures`).
    departing: Vec<Departing>,
    /// Whether the store's window changed while a space was closing, to be taken in once every
    /// space has closed (`useShownWindow`): laying the list out afresh meanwhile would use the
    /// closing up unseen.
    window_held: bool,
    /// Each drawn message's height as last laid out, without the head or the lines drawn with it,
    /// which a deletion's space starts from; kept for the messages in the window.
    heights: Rc<RefCell<HashMap<MessageId, Pixels>>>,
    /// Each message's text as read, with the content it was read from; kept for the messages
    /// in the window.
    documents: RefCell<HashMap<MessageId, (String, Rc<Document>)>>,
    /// What assistive technology is told of the messages out of view.
    hearing: Hearing,
    /// The messages whose rows failed to draw, shown as they were written until they change.
    plain: HashSet<MessageId>,
    revealed: HashSet<SpoilerKey>,
    on_click: OnClick,
    /// Where the pointer is, which decides whose actions show at its corner.
    pointer: Pointer,
    /// The link in a message's text the last right click landed on, for that message's menu.
    pointed: Pointed,
    /// Each row's focus handle, kept while its message is in the window.
    row_focus: HashMap<MessageId, FocusHandle>,
    /// The row focus last went into, which the Tab key stops at while the window holds it.
    chosen_row: Option<MessageId>,
    /// The chosen row that last left the window, while focus may yet be on it: what a dialog or a
    /// menu gives focus back to is a button of the row it was opened from, gone or not.
    left_row: Option<LeftRow>,
    /// The row focus is in, itself or one of its controls, as of the last render: its actions
    /// show as they do under the pointer.
    focus_in: Option<MessageId>,
    /// The focus of the starter's row this draws at the head of its thread's panel
    /// ([`Conversation::starter_row`]) and of that row's actions, apart from those of the same
    /// message's row in the list, and whether focus was in that row as of the last render.
    starter_focus: FocusHandle,
    starter_actions: Rc<ActionsFocus>,
    in_starter: bool,
    /// Whether focus was in what heads this thread's replies as of the last render.
    in_head: bool,
    /// The one row of the list that is a stop of the Tab key (`settle_stop`).
    stop: Option<MessageId>,
    /// The message whose actions' menu is open, whose actions stay while it is.
    menu_open: Option<MessageId>,
    /// The focus of each drawn row's one button standing in for its actions while they are not
    /// drawn (`ActionsStandIn`), made as the row is first drawn and kept while its message is in
    /// the window.
    stand_ins: RefCell<HashMap<MessageId, FocusHandle>>,
    /// The focus of each row's actions, made as they are first drawn or given focus, and kept
    /// while its message is in the window, so what they opened gives focus back to its button
    /// though the row was put away meanwhile.
    actions_focus: RefCell<HashMap<MessageId, Rc<ActionsFocus>>>,
    /// Where each row whose actions are drawn last had them, the block its time and saved mark
    /// trail, and those, by which they are dropped clear of the actions (`trailingDrop`).
    trails: RefCell<HashMap<MessageId, Rc<Trail>>>,
    editing: Option<Editing>,
    /// The messages replies answer that were read on their own, so each is asked for once.
    asked: RefCell<Asked>,
    on_chosen: OnChosen,
    on_jump: OnJump,
    /// The files rows are waiting on, each row laid out again as one arrives.
    waits: Waits,
    /// The spoilered attachments, and the cards of links in spoilers, revealed in each message
    /// of the window.
    revealed_files: HashMap<MessageId, HashSet<AttachmentId>>,
    revealed_cards: HashMap<MessageId, HashSet<String>>,
    /// The reader's presses of plugins' cards' buttons.
    card_presses: plugins::Presses,
    /// The video players the reader has started in each message of the window, by the address
    /// of their card's link. A player goes with its message when the window lets it go.
    players: HashMap<MessageId, HashMap<String, Entity<BrowserView>>>,
    /// The pictures open over the conversation.
    gallery: Option<Entity<Gallery>>,
    /// What heads a thread's replies, drawn above its first once the window reaches it, and the
    /// message it draws.
    head: Option<(MessageId, Head)>,
    /// Whether the list stands from its top, as a thread's does, rather than its bottom.
    from_top: bool,
    /// Whether the deployment's files may be read over plain HTTP (`Client::loopback_plain_text`).
    loopback: bool,
    /// The requests of the caller's messages waiting under the newest for their files.
    unsent: HashMap<HeldMessageId, unsent::Request>,
    /// Where `Media` holds the pictures of those messages' files still uploading from here.
    unsent_pictures: RefCell<HashMap<UploadKey, String>>,
    _activation: Subscription,
    _arrivals: Subscription,
    _focus_lost: Subscription,
    _release: Subscription,
    _text_size: [Subscription; 2],
}

/// What heads a thread's replies in its list: the starter, drawn by its channel's conversation
/// ([`Conversation::starter_row`]).
#[derive(Clone)]
pub struct Head {
    pub draw: Rc<dyn Fn(&App) -> AnyElement>,
    /// The focus of its row, while that conversation is open.
    pub focus: Option<FocusHandle>,
}

impl Conversation {
    /// A channel's or a DM's messages, at the newest or, for a link to one, around `linked`.
    /// `deployments`, the account's other deployments, are what the box's bot commands pick
    /// deployments from.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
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
            deployments,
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
    #[allow(clippy::too_many_arguments)]
    pub fn thread(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
        navigate: Navigate,
        thread: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut conversation = Self::build(
            sync,
            io,
            drafts,
            deployments,
            navigate,
            thread,
            ListAlignment::Top,
            window,
            cx,
        );
        // One held at the latest, as one made when the thread was announced is, is shown as held:
        // reading it again could come before the thread's first reply is committed.
        conversation.load_latest(cx);
        conversation
    }

    /// The box beneath the messages, where a tag from a person's menu is written.
    pub fn composer(&self) -> (ChannelId, &Entity<Composer>) {
        (self.channel, &self.composer)
    }

    /// Heads the list with `head`, which draws `starter`, the first row of one scrolling list
    /// with the replies (`ThreadPanel.tsx`).
    pub fn set_head(&mut self, starter: MessageId, head: Head, cx: &mut Context<Self>) {
        self.head = Some((starter, head));
        self.remeasure_head();
        cx.notify();
    }

    /// Lays out the head again, whose height follows what its conversation shows of it.
    pub fn remeasure_head(&self) {
        if self.head.is_some() && !self.ids.is_empty() {
            self.list.remeasure_items(0..1);
        }
    }

    /// The head, while the window reaches the thread's beginning, or has not been read: a
    /// thread is read from its newest, and the head stands above its oldest reply.
    fn head_row(&self, cx: &App) -> Option<AnyElement> {
        let (_, head) = self.head.as_ref().filter(|_| self.at_the_beginning())?;
        Some((head.draw)(cx))
    }

    /// Whether the window reaches the conversation's first message, or has not been read.
    fn at_the_beginning(&self) -> bool {
        self.sync
            .store()
            .messages(self.channel)
            .is_none_or(|window| !window.has_older)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
        navigate: Navigate,
        channel: ChannelId,
        alignment: ListAlignment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            Composer::new(
                sync.clone(),
                io.clone(),
                drafts,
                deployments,
                channel,
                window,
                cx,
            )
        });
        let list = ListState::new(0, alignment, OVERDRAW)
            .shrinking_keeps_bottom_edge()
            .overscroll(crate::overscroll::here(cx));
        let weak = cx.entity().downgrade();
        // Only the reader's own scrolls are told, so what follows from where the view is (what
        // is read, pages, the jump to the latest) is worked out after each frame drawn
        // (`note_seen_soon`) rather than here.
        list.set_scroll_handler(move |_, window, cx| {
            let _ = weak.update(cx, |conversation, cx| {
                conversation.note_seen_soon(window, cx);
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
        let hosts = sync.known_hosts();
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
        let focus_lost = cx.on_focus_lost(window, Conversation::focus_lost);
        let shown = ShownSet::new(sync.clone());
        let text = MessageText::current(cx);
        let mut conversation = Conversation {
            this: cx.entity().downgrade(),
            sync,
            io,
            channel,
            ids: Vec::new(),
            arrivals: Arrivals::default(),
            list,
            composer,
            failure: None,
            loading: None,
            let_go: false,
            older: None,
            newer: None,
            heading: None,
            shown,
            held_at_latest: false,
            watched: Watched::default(),
            far_back: false,
            jumping: false,
            runs: Runs::default(),
            open_runs: HashSet::new(),
            unopened_link: None,
            open_starters: HashSet::new(),
            shapes: HashMap::new(),
            metrics: None,
            text,
            decided: HashMap::new(),
            continuing: HashSet::new(),
            ends: (None, None),
            line: NewMessagesLine::default(),
            line_after: None,
            seen_soon: false,
            under_full_screen: false,
            uncovered: false,
            hosts,
            navigate,
            linked: None,
            steered_by_bar: Rc::default(),
            scroll_watch: scroll_diagnostics::Watch::new(cx),
            head: None,
            from_top: matches!(alignment, ListAlignment::Top),
            arriving: RefCell::default(),
            departing: Vec::new(),
            window_held: false,
            heights: Rc::default(),
            documents: RefCell::default(),
            hearing: Hearing::default(),
            plain: HashSet::new(),
            revealed: HashSet::new(),
            on_click,
            pointer: Pointer::default(),
            pointed: Pointed::default(),
            row_focus: HashMap::new(),
            chosen_row: None,
            left_row: None,
            focus_in: None,
            starter_focus: cx.focus_handle(),
            starter_actions: Rc::default(),
            in_starter: false,
            in_head: false,
            stop: None,
            menu_open: None,
            stand_ins: RefCell::default(),
            trails: RefCell::default(),
            actions_focus: RefCell::default(),
            editing: None,
            asked: RefCell::default(),
            on_chosen,
            on_jump,
            waits: Waits::default(),
            revealed_files: HashMap::new(),
            revealed_cards: HashMap::new(),
            card_presses: plugins::Presses::default(),
            players: HashMap::new(),
            gallery: None,
            loopback,
            unsent: HashMap::new(),
            unsent_pictures: RefCell::default(),
            _activation: activation,
            _arrivals: arrivals,
            _focus_lost: focus_lost,
            _release: release,
            _text_size: message_text::observe(cx, Conversation::text_size_changed),
        };
        conversation.follow_line();
        conversation.settle_shown();
        conversation
            .sync
            .keep_place(conversation.channel, &conversation.watched);
        conversation.refresh(cx);
        conversation
    }

    /// Every row is drawn afresh at the message text size now in force; the list keeps the row
    /// at the top of the view where it was, and the groups are worked out again under the
    /// metrics it gives (`measure`).
    fn text_size_changed(&mut self, cx: &mut Context<Self>) {
        let text = MessageText::current(cx);
        if text != self.text {
            self.text = text;
            self.list.remeasure();
            cx.notify();
        }
    }

    /// Follows what the store changed: the window grown or replaced, and messages edited, whose
    /// rows are laid out again.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        if topics.contains(&Topic::Messages(self.channel)) {
            if self.departing.is_empty() {
                self.refresh(cx);
            } else {
                self.window_held = true;
            }
        }
        self.read_again_if_let_go(topics, cx);
        self.hearing.changed(topics);
        let mut regroup = false;
        let mut foot = false;
        // A block made or lifted, here or on another deployment, collapses or opens its person's
        // messages, and hides or shows what other rows quote of them.
        if topics.contains(&Topic::Silenced) {
            self.reshape();
            self.remeasure_quoting();
            regroup = true;
        }
        for topic in topics {
            if let Topic::Message(id) = topic {
                self.plain.remove(id);
            }
            if let Topic::Message(id) | Topic::Reactions(id) | Topic::Annotations(id) = topic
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
        // Plugins' cards, notes, and marks are drawn from the catalogue.
        if topics.contains(&Topic::Plugins) {
            self.list.remeasure();
        }
        // The head is drawn from records of every kind, and is one row.
        self.remeasure_head();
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

    /// Notes each message that leaves the list for `ids` because it was deleted just now, while
    /// it was drawn, to be drawn as a space of its height that closes. Messages that leave because
    /// the window moved go at once, as every one does with animations off or where the device
    /// reduces motion.
    fn note_departures(&mut self, ids: &[MessageId], cx: &App) {
        if !motion::Motion::of(cx).travels() {
            return;
        }
        let present: HashSet<MessageId> = ids.iter().copied().collect();
        let store = self.sync.store();
        let heights = self.heights.borrow();
        let left = cx.background_executor().now();
        let mut after = None;
        for id in &self.ids {
            if present.contains(id) {
                after = Some(*id);
                continue;
            }
            let Some(height) = heights.get(id).copied().filter(|height| *height > px(0.)) else {
                continue;
            };
            if store.departed_within(*id, DEPARTING_MS) {
                self.departing.push(Departing {
                    after,
                    height,
                    left,
                    started: Cell::new(None),
                });
            }
        }
    }

    /// The spaces closing under the row of `after` (above the first row's message for `None`),
    /// each as tall as it still is, starting each one's closing as it is first drawn.
    fn departing_spaces(&self, after: Option<MessageId>, cx: &App) -> Vec<AnyElement> {
        let now = cx.background_executor().now();
        self.departing
            .iter()
            .filter(|gone| gone.after == after)
            .filter_map(|gone| {
                let started = gone.started.get().unwrap_or(now);
                gone.started.set(Some(started));
                motion::closing(started, gone.height, cx)
            })
            .map(|height| div().w_full().h(height).into_any_element())
            .collect()
    }

    /// Forgets the spaces that have closed, or were never drawn, and has the rows drawing the
    /// rest laid out again on the next frame, until all have closed; then takes in the window's
    /// change held meanwhile.
    fn close_departing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.departing.is_empty() {
            return;
        }
        let now = cx.background_executor().now();
        let mut hosts = Vec::new();
        self.departing.retain(|gone| {
            let host = match gone.after {
                Some(after) => self.ids.iter().position(|id| *id == after),
                None => (!self.ids.is_empty()).then_some(0),
            };
            hosts.extend(host);
            match gone.started.get() {
                Some(started) => motion::closing(started, gone.height, cx).is_some(),
                None => now.saturating_duration_since(gone.left).as_millis() < DEPARTING_MS as u128,
            }
        });
        for host in hosts {
            self.list.remeasure_items(host..host + 1);
        }
        if !self.departing.is_empty() {
            window.request_animation_frame();
        } else if std::mem::take(&mut self.window_held) {
            cx.defer_in(window, |conversation, _, cx| conversation.refresh(cx));
        }
    }

    /// Takes the store's window into the list, keeping what is in view where it is: each run of
    /// messages that came or went (a page read at either end, the end a full window dropped, an
    /// arrival, a deletion) is spliced in or out, so the list keeps its place by the rows that
    /// stayed (`paging::splices`).
    ///
    /// A store that reads everything again, after a connection that missed more than it could
    /// replay, takes in this channel's window in the same step (`Sync::keep_place`). Where that
    /// read failed it holds none until the conversation's own is in (`let_go`). The list is empty
    /// meanwhile, but nothing the reader left in its messages is given up before a window says
    /// which are gone: an edit half written, a video playing, a spoiler opened.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let window = self
            .sync
            .store()
            .messages(self.channel)
            .map(|window| (window.ids.clone(), window.at_latest));
        let read = window.is_some();
        let (ids, at_latest) = window.unwrap_or((Vec::new(), true));
        if ids == self.ids {
            self.held_at_latest = at_latest;
            self.settle_ends();
            // Read again and found empty: what was kept for it is of messages since deleted.
            if read && ids.is_empty() {
                self.forget_gone();
            }
            return;
        }
        self.note_departures(&ids, cx);
        // At the end of a window short of the latest, a page read below comes below the view;
        // only at the latest do arrivals carry a view at the end along with them.
        if !self.held_at_latest {
            self.list.hold_end();
        }
        self.held_at_latest = at_latest;
        for id in &ids {
            self.row_focus
                .entry(*id)
                .or_insert_with(|| cx.focus_handle());
        }
        // Each row is spliced in with its focus handle, so the list draws a focused row wherever
        // it has scrolled to and focus is never lost to a row the list left undrawn.
        let handles = |range: Range<usize>| {
            ids[range]
                .iter()
                .map(|id| self.row_focus.get(id).cloned())
                .collect::<Vec<_>>()
        };
        match paging::splices(&self.ids, &ids) {
            Some(splices) => {
                for splice in splices {
                    self.list.splice_focusable(
                        splice.at..splice.at + splice.removed,
                        handles(splice.at..splice.at + splice.inserted),
                    );
                }
            }
            None => {
                self.list.reset(0);
                self.list.splice_focusable(0..0, handles(0..ids.len()));
            }
        }
        if read {
            self.note_left_row(&ids);
        }
        self.ids = ids;
        let community = self
            .sync
            .store()
            .channel(self.channel)
            .and_then(|channel| channel.community);
        self.arrivals.hear(&self.ids, community, &self.sync, cx);
        self.settle_shown();
        if read {
            self.forget_gone();
        }
        self.reshape();
        self.regroup();
        self.settle_ends();
        cx.notify();
    }

    /// Notes the chosen row as it leaves the window, which goes on to hold `ids`, with the row that
    /// comes after it, or before it where none does.
    fn note_left_row(&mut self, ids: &[MessageId]) {
        let Some((id, at)) = self
            .chosen_row
            .and_then(|id| Some((id, self.ids.iter().position(|held| *held == id)?)))
        else {
            return;
        };
        let staying: HashSet<MessageId> = ids.iter().copied().collect();
        if staying.contains(&id) {
            return;
        }
        let stays = |id: &&MessageId| staying.contains(id);
        let next = self.ids[at..]
            .iter()
            .find(stays)
            .or_else(|| self.ids[..at].iter().rev().find(stays))
            .copied();
        self.left_row = Some(LeftRow {
            row: self.row_focus[&id].clone(),
            actions: self.actions_focus_of(id, false),
            next,
        });
    }

    /// Finds afresh which rows stand at the ends of the conversation, and lays out again those
    /// that came to or went from one.
    fn settle_ends(&mut self) {
        let ends = {
            let store = self.sync.store();
            let window = store.messages(self.channel);
            (
                window
                    .filter(|window| !window.has_older)
                    .and_then(|_| self.ids.first().copied()),
                window
                    .filter(|window| window.at_latest)
                    .and_then(|_| self.ids.last().copied()),
            )
        };
        let before = std::mem::replace(&mut self.ends, ends);
        for (was, is) in [(before.0, ends.0), (before.1, ends.1)] {
            if was != is {
                for id in was.into_iter().chain(is) {
                    self.remeasure(id);
                }
            }
        }
    }

    /// Drops what is kept of each message that is no longer in the window, nor linked to from it.
    fn forget_gone(&mut self) {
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
        self.hearing.retain(&held);
        self.plain.retain(|id| held.contains(id));
        self.arriving.get_mut().retain(|id, _| held.contains(id));
        self.heights.borrow_mut().retain(|id, _| held.contains(id));
        self.revealed.retain(|key| held.contains(&key.message));
        self.revealed_files.retain(|id, _| held.contains(id));
        self.revealed_cards.retain(|id, _| held.contains(id));
        self.players.retain(|id, _| held.contains(id));
        self.waits.retain(|id| held.contains(id));
        if self
            .editing
            .as_ref()
            .is_some_and(|editing| !held.contains(&editing.message))
        {
            self.editing = None;
        }
        self.pointer.retain(|message| held.contains(&message));
        self.row_focus.retain(|id, _| held.contains(id));
        self.stand_ins.get_mut().retain(|id, _| held.contains(id));
        self.actions_focus
            .get_mut()
            .retain(|id, _| held.contains(id));
        self.trails.get_mut().retain(|id, _| held.contains(id));
    }

    /// Finds the runs of messages by people the reader blocked afresh, opening the one a link
    /// led into, and lays out again the rows whose shape that changed. A block made on any
    /// deployment the account uses collapses its person's messages on all of them, where the
    /// TypeScript client's collapses them on its own alone (`useBlockedUsers`).
    fn reshape(&mut self) {
        self.runs = {
            let store = self.sync.store();
            Runs::of(&self.ids, |id| {
                store
                    .message(*id)
                    .is_some_and(|message| store.silenced(message.author))
            })
        };
        // Nothing to judge by while the messages are read again (`refresh`).
        if self.ids.is_empty() {
            return;
        }
        let starts: HashSet<MessageId> = self.runs.iter().map(|run| self.ids[run.start]).collect();
        self.open_runs.retain(|start| starts.contains(start));
        if let Some(at) = self
            .unopened_link
            .and_then(|linked| self.ids.iter().position(|id| *id == linked))
        {
            self.unopened_link = None;
            if let Some(run) = self.runs.run_of(at) {
                self.open_runs.insert(self.ids[run.start]);
            }
        }
        for (at, id) in self.ids.iter().enumerate() {
            let shape = self.shape_at(at);
            if self
                .shapes
                .insert(*id, shape)
                .is_some_and(|was| was != shape)
            {
                self.list.remeasure_items(at..at + 1);
            }
        }
        let ids: HashSet<MessageId> = self.ids.iter().copied().collect();
        self.shapes.retain(|id, _| ids.contains(id));
    }

    /// What the row at `at` is drawn as, as far as runs of blocked messages go.
    fn shape_at(&self, at: usize) -> Shape {
        let Some(run) = self.runs.run_of(at) else {
            return Shape::Plain;
        };
        let count = run.len();
        if self.open_runs.contains(&self.ids[run.start]) {
            if at == run.start {
                Shape::OpenFirst { count }
            } else {
                Shape::Open
            }
        } else if at + 1 == run.end {
            Shape::Closed { count }
        } else {
            Shape::Folded
        }
    }

    /// The indexes of the rows drawn, oldest first: a closed run's newest stands for the run.
    fn drawn_rows(&self) -> Vec<usize> {
        self.runs.rows(self.ids.len(), |run| {
            self.open_runs.contains(&self.ids[run.start])
        })
    }

    /// The row standing for the message at `at`: its own, or its closed run's.
    fn row_standing_for(&self, at: usize) -> usize {
        match self.shape_at(at) {
            Shape::Folded => self.runs.run_of(at).map_or(at, |run| run.end - 1),
            Shape::Plain | Shape::Closed { .. } | Shape::OpenFirst { .. } | Shape::Open => at,
        }
    }

    /// Opens or closes the run of blocked messages that begins with `start`, focus going to the
    /// row the run's control was drawn in as it moves: the run's oldest when it opens, the run's
    /// own row when it closes.
    fn toggle_run(&mut self, start: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self
            .ids
            .iter()
            .position(|id| *id == start)
            .and_then(|at| self.runs.run_of(at))
        else {
            return;
        };
        let opening = self.open_runs.insert(start);
        if !opening {
            self.open_runs.remove(&start);
        }
        self.reshape();
        self.regroup();
        let row = if opening { run.start } else { run.end - 1 };
        if let Some(focus) = self.row_focus.get(&self.ids[row]) {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn clicked(&mut self, clicked: Clicked, window: &mut Window, cx: &mut Context<Self>) {
        match clicked {
            Clicked::Reveal(key) => {
                self.hearing.revealed(key.message);
                self.revealed.insert(key);
                cx.notify();
            }
            Clicked::Open { target, href } => {
                let homes = self.sync.home_names();
                let navigate = self.navigate.clone();
                // The view holding this one may replace it, which it cannot while this is
                // borrowed.
                window.defer(cx, move |window, cx| {
                    navigate::follow(target, &href, &homes, &navigate, window, cx)
                });
            }
        }
    }

    /// The message a link led to, until the reader scrolls on from it.
    pub fn linked(&self) -> Option<MessageId> {
        self.linked
    }

    /// The reader moved the list themselves: by the wheel, a finger, the scrollbar, a key, or
    /// assistive technology's scrolling, which moves them on from a linked message
    /// (`steered` in `listScroller.ts`). Nothing else does: layout, files arriving, and the
    /// list's own moves leave it.
    fn steered(&mut self, cx: &mut Context<Self>) {
        if self.linked.take().is_some() {
            cx.emit(LeftLinked);
            cx.notify();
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

    /// Opens the message's editor in place of its body (`composer::editor`).
    fn start_editing(&mut self, message: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = MessageEditor::open(self.sync.clone(), message, window, cx) else {
            return;
        };
        let done = cx.subscribe_in(
            &editor,
            window,
            |conversation, _, _: &EditorDone, window, cx| conversation.stop_editing(window, cx),
        );
        // The editor grows and shrinks with its text, its notes, and its keyboard.
        let resized = cx.observe(&editor, move |conversation, _, _| {
            conversation.remeasure(message)
        });
        if let Some(previous) = self.editing.replace(Editing {
            message,
            editor,
            by_keyboard: window.last_input_was_keyboard(),
            _done: done,
            _resized: resized,
        }) {
            self.remeasure(previous.message);
        }
        self.remeasure(message);
    }

    /// Closes the editor. Focus in it goes to the message for whoever opened it by the keyboard,
    /// and to the message box for whoever pressed Edit with a pointer.
    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.take() {
            self.remeasure(editing.message);
            if editing.editor.read(cx).holds_focus(window, cx) {
                let row = self.row_focus.get(&editing.message).cloned();
                self.give_focus(row.filter(|_| editing.by_keyboard), window, cx);
            }
            cx.notify();
        }
    }

    /// Brings `message` of this conversation into view, reading the history around it when the
    /// window lacks it, and holds it in the middle of the view (or its beginning at the top,
    /// when it is taller) whatever loads around or inside it, until the reader scrolls, and
    /// flashes it. The one way a conversation is opened at a message: a reply's line, a link, a
    /// jump from elsewhere. A read around it replaces any read of the latest still on its way.
    pub fn jump_to(&mut self, message: MessageId, cx: &mut Context<Self>) {
        self.linked = Some(message);
        self.unopened_link = Some(message);
        if let Some(at) = self.ids.iter().position(|id| *id == message) {
            // A message in a run of blocked ones opens the run to be shown.
            self.reshape();
            self.regroup();
            self.list.scroll_to_center_item_below(at, ROW_GAP);
            cx.notify();
            return;
        }
        let load = self.sync.load_around(self.channel, message);
        self.await_load(load, Some(message), cx);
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

    /// Lays out again the rows that quote another person: the messages answering or linking to one,
    /// and the polls, whose answers voters write in.
    fn remeasure_quoting(&self) {
        let store = self.sync.store();
        for (at, id) in self.ids.iter().enumerate() {
            if store.message(*id).is_some_and(|row| {
                row.reply_to.is_some() || row.poll.is_some() || !row.linked_messages.is_empty()
            }) {
                self.list.remeasure_items(at..at + 1);
            }
        }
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
                // A row whose text has not been read was never laid out, so draws no chip: reading
                // a page's hundred messages here, as it lands, would hold up the frame showing it.
                let Some(document) = self.read_document(message) else {
                    return false;
                };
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
                self.hearing.revealed(message);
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
        if !self.asked.borrow_mut().first(message, &self.sync.store()) {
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
        if let Some(document) = self.read_document(message) {
            return document;
        }
        let document = Rc::new(aspen_client_markup::parse(&message.content));
        self.documents
            .borrow_mut()
            .insert(message.id, (message.content.clone(), document.clone()));
        document
    }

    /// [`Conversation::document`] where `message`'s text has been read already.
    fn read_document(&self, message: &Message) -> Option<Rc<Document>> {
        self.documents
            .borrow()
            .get(&message.id)
            .filter(|(content, _)| *content == message.content)
            .map(|(_, document)| document.clone())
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
        self.regroup();
    }

    /// Once the frame being drawn is laid out, marks what is on screen read, reads the next page
    /// where the view has come near an end, and settles the Tab stop: a deferred call runs when
    /// the effects of the draw are done.
    fn note_seen_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.seen_soon {
            self.seen_soon = true;
            cx.defer_in(window, |conversation, window, cx| {
                conversation.seen_soon = false;
                conversation.note_seen(window);
                conversation.load_near_ends(cx);
                // Which rows are on screen is known only once the list is laid out, so the Tab
                // stop is settled here and the list drawn again when it moves.
                if let Some(id) = conversation.stand_in_focused(window) {
                    conversation.reach_actions(id, window, cx);
                }
                conversation.leave_row_that_left(window, cx);
                let place = |conversation: &Conversation| {
                    let head = (conversation.in_starter, conversation.in_head);
                    (conversation.focus_in, conversation.stop, head)
                };
                let settled = place(conversation);
                // A page or a video full screen has the focus it will give its row back, which leaves
                // the row the one focus is in, not one moved into on its return. What held the
                // focus before is found in its row again once the row is drawn with it.
                if !conversation.under_full_screen {
                    conversation.settle_stop(window, cx);
                }
                let uncovered = std::mem::take(&mut conversation.uncovered);
                if place(conversation) != settled {
                    // A row the keyboard moved focus into is brought into view, as a browser
                    // brings what it focuses, but not one given focus as Escape leaves full
                    // screen: the list is as it was before.
                    let brought = !uncovered && window.last_input_was_keyboard();
                    let (_, was_in_head) = settled.2;
                    if brought && conversation.in_head && !was_in_head {
                        conversation.reveal_head(cx);
                    }
                    if brought
                        && conversation.focus_in != settled.0
                        && let Some(at) = conversation
                            .focus_in
                            .and_then(|row| conversation.ids.iter().position(|id| *id == row))
                    {
                        conversation.reveal_by_key(at, cx);
                    }
                    cx.notify();
                }
                let moved_to = conversation
                    .focus_in
                    .filter(|focus| Some(*focus) != settled.0);
                conversation.note_watched(moved_to);
                let far_back = conversation.view_far_back();
                if far_back != conversation.far_back {
                    conversation.far_back = far_back;
                    cx.notify();
                }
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

    /// The index of the newest row with any part on screen, as the list was last laid out: down
    /// from the row at the top of the view, each laid out, while they begin above its bottom. A
    /// closed run of blocked messages stands for its newest.
    fn newest_on_screen(&self) -> Option<usize> {
        let count = self.ids.len().min(self.list.item_count());
        let view = self.list.viewport_bounds();
        let top = self.list.laid_out_scroll_top().item_ix;
        (top..count)
            .map_while(|at| {
                self.list
                    .bounds_for_item(at)
                    .filter(|row| row.top() < view.bottom())
                    .map(|_| at)
            })
            .last()
            .map(|at| self.row_standing_for(at))
    }

    /// Notes the newest message the reader can see: the newest on screen, or the row focus just
    /// moved to when that is newer, as it is until the list has scrolled to it. A row focus rests
    /// in while the reader scrolls away is not seen, and counting it would end the history there:
    /// each page read above would drop it, and so be given up.
    fn note_watched(&self, moved_to: Option<MessageId>) {
        let on_screen = self.newest_on_screen().map(|at| self.ids[at]);
        self.watched.set(on_screen.max(moved_to));
    }

    /// Notes the row focus is in, and settles the list's one Tab stop: the row focus is in, else
    /// the row it last went into, else the newest on screen, else the newest held. The list draws it
    /// wherever it is, so Tab comes back to it though the reader has scrolled away.
    fn settle_stop(&mut self, window: &Window, cx: &App) {
        // The actions' buttons count before they are drawn: focus is handed to one ahead of the
        // frame drawing it (`reach_actions`), and given back to one by what it opened.
        let actions_focus = self.actions_focus.borrow();
        let focus_in = window.focused(cx).and_then(|_| {
            self.ids.iter().copied().find(|id| {
                self.row_focus
                    .get(id)
                    .is_some_and(|focus| focus.contains_focused(window, cx))
                    || actions_focus
                        .get(id)
                        .is_some_and(|focus| focus.holds_focus(window))
            })
        });
        drop(actions_focus);
        self.in_starter = self.starter_focus.contains_focused(window, cx)
            || self.starter_actions.holds_focus(window);
        self.in_head = self
            .head_focus()
            .is_some_and(|head| head.contains_focused(window, cx));
        if focus_in.is_some() {
            self.chosen_row = focus_in;
            self.left_row = None;
        }
        self.focus_in = focus_in;
        let chosen = self
            .chosen_row
            .and_then(|chosen| self.ids.iter().position(|id| *id == chosen))
            .map(|at| self.row_standing_for(at));
        self.stop = focus_in.or_else(|| {
            chosen
                .or_else(|| self.newest_on_screen())
                .or(self.ids.len().checked_sub(1))
                .map(|at| self.ids[at])
        });
        // What heads the replies is drawn with the first of them.
        let drawn = self.ids.first().filter(|_| self.in_head);
        self.list.keep_drawn(
            drawn
                .or(self.stop.as_ref())
                .and_then(|id| self.row_focus.get(id).cloned()),
        );
    }

    /// The focus of the row heading this thread's replies.
    fn head_focus(&self) -> Option<&FocusHandle> {
        self.head.as_ref()?.1.focus.as_ref()
    }

    /// Focus is no longer on anything drawn. Where what had it was in a row and went from it (a
    /// spoiler revealed, a control its message no longer offers) it goes to the row, and where the
    /// row itself left, to the one that took its place.
    fn focus_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let elsewhere = window
            .focused(cx)
            .is_some_and(|focus| focus.is_rendered(window));
        if elsewhere || !window.focus_lost_with_its_element() {
            return;
        }
        let kept = window.focus_lost_restore_target(cx).filter(|kept| {
            let mut rows = self.row_focus.values().chain([&self.starter_focus]);
            rows.any(|row| row.contains(kept, window))
        });
        if let Some(kept) = kept {
            self.give_focus(Some(kept), window, cx);
        } else if let Some(left) = self
            .left_row
            .take_if(|left| window.focus_lost_from(&left.row))
        {
            self.go_on_to(left.next, window, cx);
        }
    }

    /// Goes on from the row that left the window where focus is on a button of it, as a dialog or
    /// a menu opened from it has just given it back, and nothing draws that button.
    fn leave_row_that_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(left) = self
            .left_row
            .take_if(|left| left.row.is_focused(window) || left.actions.holds_focus(window))
        {
            self.go_on_to(left.next, window, cx);
        }
    }

    /// Moves focus to the row of `next`, after the one it was in left.
    fn go_on_to(&mut self, next: Option<MessageId>, window: &mut Window, cx: &mut Context<Self>) {
        let row = next
            .and_then(|next| self.ids.iter().position(|id| *id == next))
            .map(|at| self.row_standing_for(at))
            .and_then(|at| self.row_focus.get(&self.ids[at]).cloned());
        self.give_focus(row, window, cx);
    }

    /// Takes the focus back from the thread `starter` starts, which was closed from within: to the
    /// starter's row, brought into view, where the window holds it and the keyboard closed the
    /// thread, and else where [`Self::give_focus`] says.
    pub(crate) fn come_back_to(
        &mut self,
        starter: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self
            .ids
            .iter()
            .position(|id| *id == starter)
            .map(|at| self.row_standing_for(at))
            .filter(|_| window.last_input_was_keyboard());
        match row {
            Some(at) => self.move_to_row(at, at, true, window, cx),
            None => self.give_focus(None, window, cx),
        }
    }

    /// Gives the focus, which is on nothing that stays drawn, to `row`; or to the message box where
    /// there is no row, or the reader last used a pointer and would see a row they had left shaded
    /// as if they were in it. A finger is given nothing, as the message box would bring up the
    /// keyboard.
    fn give_focus(
        &mut self,
        row: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match row.filter(|_| window.last_input_was_keyboard()) {
            Some(row) => window.focus(&row, cx),
            None if crate::layout::touch_only() => return,
            None => self
                .composer
                .update(cx, |composer, cx| composer.focus(window, cx)),
        }
        // Nothing is drawn again for focus moved as it is lost.
        window.defer(cx, |window, _| window.refresh());
    }

    /// A key pressed in the list. Up and Down move focus to the row before or after the one it is
    /// in, from a control in it too unless the control has them do something of its own, as the
    /// message box rewriting a message does; on a row itself Home and End go to the first and last
    /// the window holds. The way of travel reads history ahead as a scroll would. What heads a
    /// thread's replies comes before the first. The Menu key opens the menu of the row focus is in,
    /// as Shift+F10 does. Page Up and Page Down scroll the list by a screen.
    fn rows_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let on_row = self.ids.iter().position(|id| {
            self.row_focus
                .get(id)
                .is_some_and(|focus| focus.contains_focused(window, cx))
        });
        let in_control = on_row.is_some_and(|at| !self.row_focus[&self.ids[at]].is_focused(window));
        let rewriting = on_row.is_some_and(|at| {
            let editing = self.editing.as_ref();
            in_control && editing.is_some_and(|editing| editing.message == self.ids[at])
        });
        // A closed run of blocked messages is one row, under its newest.
        let rows = self.drawn_rows();
        let head = self
            .head_focus()
            .filter(|head| head.is_rendered(window))
            .cloned();
        let plain_key = !keystroke.modifiers.modified();
        if let Some(head) = head {
            if plain_key && keystroke.key == "down" && head.contains_focused(window, cx) {
                if let Some(first) = rows.first() {
                    self.move_to_row(*first, *first, true, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            let on_first = on_row.is_some() && on_row == rows.first().copied();
            if plain_key && keystroke.key == "up" && on_first && !rewriting {
                head.focus(window, cx);
                self.reveal_head(cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
        let within = match in_control {
            true => Within::Control,
            false => Within::Row,
        };
        if let Some(at) = on_row
            && !keystroke.modifiers.alt
            && !rewriting
            && let Some(place) = rows.iter().position(|row| *row == at)
            && let Some(RowKey::Focus(to)) = row_key(keystroke, place, rows.len(), false, within)
        {
            self.move_to_row(rows[to], at, true, window, cx);
            cx.stop_propagation();
            return;
        }
        // Fn is left out: on a keyboard without Page keys, Fn with an arrow is how they are typed.
        let modifiers = &keystroke.modifiers;
        let plain = !(modifiers.control || modifiers.alt || modifiers.shift || modifiers.platform);
        match keystroke.key.as_str() {
            "pageup" if plain => self.scroll_page(Heading::Older, window, cx),
            "pagedown" if plain => self.scroll_page(Heading::Newer, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Brings the row at `to` into view for the reader, who was at the row at `from`, with focus
    /// on it where `focus` asks.
    fn move_to_row(
        &mut self,
        to: usize,
        from: usize,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if focus && let Some(focus) = self.row_focus.get(&self.ids[to]) {
            focus.focus(window, cx);
        }
        self.reveal_by_key(to, cx);
        // Watched at once, before a page already on its way can land.
        self.watched.set(self.watched.get().max(Some(self.ids[to])));
        if to != from {
            self.heading = Some(if to < from {
                Heading::Older
            } else {
                Heading::Newer
            });
        }
        cx.notify();
    }

    /// Moves to the row at `at` as assistive technology asks of a row: onto it, with focus, or
    /// only to where it is seen. The reader was at what they see, as a scroll would leave it.
    fn reach_row(&mut self, at: usize, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if at >= self.ids.len() {
            return;
        }
        let top = self.list.laid_out_scroll_top().item_ix;
        let from = match self.newest_on_screen() {
            Some(newest) if at > newest => newest,
            Some(_) if at >= top => at,
            Some(_) | None => top,
        };
        self.move_to_row(at, from, focus, window, cx);
        self.note_seen_soon(window, cx);
    }

    /// Has this frame tell assistive technology of more of the rows out of view, outward from those
    /// on screen ([`Hearing::tell_more`]). Whether it then tells of them all.
    fn tell_more(&self) -> bool {
        let count = self.ids.len();
        // Before the list was first laid out, the newest are nearest.
        let drawn = match self.newest_on_screen() {
            Some(newest) => self.list.laid_out_scroll_top().item_ix..newest + 1,
            None => count..count,
        };
        let outward = (1..=count).flat_map(|away| {
            let above = drawn.start.checked_sub(away);
            let below = Some(drawn.end + away - 1).filter(|at| *at < count);
            [above, below].into_iter().flatten()
        });
        let id = |at| self.ids[at];
        self.hearing
            .tell_more(drawn.clone().map(id), outward.map(id))
    }

    /// The row at `at`, out of view and so not drawn, as assistive technology reads it: who wrote
    /// the message, when, and what it says, or of a closed run how many messages it holds. With
    /// the first row goes what heads a thread. Says too whether all of it was read in time
    /// ([`Hearing::of`]).
    fn unseen_row(&self, at: usize) -> (Vec<UnseenItem>, bool) {
        let Some(id) = self.ids.get(at).copied() else {
            return (Vec::new(), true);
        };
        if !self.hearing.tells(id) {
            // Told of by a frame after this one, which `Self::tell_more` has drawn.
            return (Vec::new(), true);
        }
        let mut whole = true;
        let mut message = |id: MessageId| {
            let (item, read) = self.unseen_message(id)?;
            whole &= read;
            Some(item)
        };
        let run = |id: MessageId, count: usize| {
            let mut node = accesskit::Node::new(Role::Article);
            node.set_label(tr::blocking::blocked_messages(count));
            UnseenItem {
                id: row_id(id),
                node,
                children: Vec::new(),
            }
        };
        let mut rows = Vec::new();
        if at == 0
            && let Some((starter, _)) = self.head
            && self.at_the_beginning()
        {
            let store = self.sync.store();
            let silenced = store
                .message(starter)
                .is_some_and(|message| store.silenced(message.author));
            rows.extend(if silenced {
                Some(run(starter, 1))
            } else {
                message(starter)
            });
        }
        match self.shape_at(at) {
            Shape::Folded => {}
            Shape::Closed { count } => rows.push(run(id, count)),
            Shape::Plain | Shape::OpenFirst { .. } | Shape::Open => {
                rows.extend(message(id));
            }
        }
        (rows, whole)
    }

    /// When `message` was sent, whole.
    fn sent(&self, message: &Message) -> String {
        i18n::date_time(self.io.local_time(message.timestamp.timestamp_millis()))
    }

    fn unseen_message(&self, id: MessageId) -> Option<(UnseenItem, bool)> {
        let store = self.sync.store();
        let message = store.message(id)?;
        let community = store
            .channel(self.channel)
            .and_then(|channel| channel.community);
        let (told, whole) = self.hearing.out_of_view(
            id,
            || {
                let author = crate::announce::author_of(message, community, &store);
                Heard::unread(author, self.sent(message))
            },
            || self.heard(message, community, &store),
        );
        let mut node = accesskit::Node::new(Role::Article);
        let name = self
            .hearing
            .name((id, false), &told, self.focused_in(id, false));
        node.set_label(name.as_ref());
        // Within the row too, for a screen reader that reads a page's text rather than names.
        let mut body = accesskit::Node::new(Role::Label);
        body.set_value(told.heard.body());
        let item = UnseenItem {
            id: row_id(id),
            node,
            children: vec![body],
        };
        Some((item, whole))
    }

    /// `message` as assistive technology is told it (`crate::heard`).
    fn heard(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        store: &RecordStore,
    ) -> Heard {
        Teller {
            store,
            sync: &self.sync,
            community,
            hosts: &self.hosts,
            revealed: &self.revealed,
            revealed_files: self.revealed_files.get(&message.id),
            loopback: self.loopback,
            time: &|at| i18n::date_time(self.io.local_time(at)),
            document: &|message| self.document(message),
        }
        .heard(message)
    }

    /// What the row of `message`, on screen, is named.
    fn row_name(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        starter: bool,
        store: &RecordStore,
    ) -> SharedString {
        let told = self
            .hearing
            .on_screen(message.id, || self.heard(message, community, store));
        self.hearing.name(
            (message.id, starter),
            &told,
            self.focused_in(message.id, starter),
        )
    }

    /// Brings the row at `at`, which the reader moved focus to, into view: the reader's own move
    /// where the list had to scroll for it.
    fn reveal_by_key(&mut self, at: usize, cx: &mut Context<Self>) {
        let before = self.list.scroll_px_offset_for_scrollbar();
        self.scroll_watch
            .moving("key", &self.list, || self.list.scroll_to_reveal_item(at));
        if self.list.scroll_px_offset_for_scrollbar() != before {
            self.steered(cx);
        }
    }

    /// Brings what heads the thread into view from its beginning, which the reader moved focus to.
    fn reveal_head(&mut self, cx: &mut Context<Self>) {
        self.scroll_watch.moving("key", &self.list, || {
            self.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            })
        });
        self.steered(cx);
    }

    /// Scrolls the list a screen `way`, as Page Up and Page Down, and assistive technology's
    /// scrolling, ask.
    fn scroll_page(&mut self, way: Heading, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.list.viewport_bounds().size.height - px(paging::PAGE_OVERLAP_PX);
        self.scroll_watch.moving("page", &self.list, || {
            self.list.scroll_by(match way {
                Heading::Older => -page,
                Heading::Newer => page,
            })
        });
        self.heading = Some(way);
        self.steered(cx);
        self.note_seen_soon(window, cx);
        cx.notify();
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
        // The size messages are set in, at the reader's size and spacing; an average
        // character of the sans faces is about half the text's size.
        let font = f32::from(self.text.sized(message_text::BODY).to_pixels(rem));
        let body =
            (width - f32::from(BESIDE_COLUMN.to_pixels(rem)) - f32::from(ROW_END.to_pixels(rem)))
                .max(1.);
        let metrics = ListMetrics {
            text: TextMetrics {
                column: (width - f32::from(BESIDE_COLUMN.to_pixels(rem))).max(1.),
                line_height: f32::from(self.text.line_height(message_text::BODY).to_pixels(rem)),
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
            // The row the New Messages line stands above, which begins a group of its own.
            let after_line = store
                .messages(self.channel)
                .and_then(|window| line_at(window, self.line_after))
                .and_then(|line| match line {
                    LineAt::Top => self.ids.first(),
                    LineAt::Under(at) => self.ids.get(at + 1),
                })
                .copied();
            // A run of blocked messages, open or closed, stands between the messages either
            // side of it, and its own are never grouped.
            let mut after_run = false;
            let mut candidates = Vec::with_capacity(self.ids.len());
            for (at, id) in self.ids.iter().enumerate() {
                if self.runs.run_of(at).is_some() {
                    after_run = true;
                    continue;
                }
                let Some(message) = store.message(*id) else {
                    continue;
                };
                candidates.push(Candidate {
                    id: message.id,
                    author: message.author,
                    at: message.timestamp.timestamp_millis(),
                    alone: groups::stands_alone(message.kind),
                    height: groups::estimate_height(
                        &contents_of(message, &store, self.loopback),
                        metrics.text,
                    ),
                    // A reply's line stands above it, between it and the message before, as
                    // the New Messages line does above its row.
                    break_before: after_run
                        || message.reply_to.is_some()
                        || after_line == Some(message.id),
                });
                after_run = false;
            }
            candidates
        };
        let io = self.io.clone();
        let day = move |at: i64| io.local_time(at).day();
        let continuing = groups::continuations(
            &candidates,
            metrics.height * GROUP_HEIGHT_SHARE,
            &mut self.decided,
            &day,
        );
        // A row that gained or lost its head changed height, as did the one before it, which ends
        // its group or not.
        for (at, id) in self.ids.iter().enumerate() {
            if continuing.contains(id) != self.continuing.contains(id) {
                self.list.remeasure_items(at.saturating_sub(1)..at + 1);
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
        self.steered(cx);
        cx.notify();
        cx.defer_in(window, |conversation, _, cx| {
            let list = &conversation.list;
            conversation
                .scroll_watch
                .moving_at_layout("latest", || list.scroll_to_end());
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
                    let list = &conversation.list;
                    conversation
                        .scroll_watch
                        .moving_at_layout("latest", || list.scroll_to_end());
                    conversation.read_again_if_let_go(&[], cx);
                    cx.notify();
                });
            }));
        });
    }

    /// The pill that brings the conversation back to its newest messages (`JumpToLatest`),
    /// rising into place as it appears.
    fn jump_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let jumping = self.jumping;
        let pill = Button::new("jump-to-latest")
            .primary()
            .rounded(px(9999.))
            .shadow_md()
            .loading(jumping)
            .label(if jumping {
                tr::jumping_to_latest()
            } else {
                tr::jump_to_latest()
            })
            .on_click(
                cx.listener(|conversation, _, window, cx| conversation.jump_to_latest(window, cx)),
            );
        h_flex()
            .absolute()
            .bottom_3()
            .left_0()
            .right_0()
            .justify_center()
            .child(motion::appear(
                "jump-to-latest-appearing",
                motion::Appear::Rise,
                // A button's press goes on to what lies under it, here a picture or a link.
                div().block_mouse_except_scroll().child(pill),
                cx,
            ))
    }

    /// Shows the newest messages: the window held, where the stream keeps it current, and
    /// otherwise a read of it (`Sync::open_latest`).
    fn load_latest(&mut self, cx: &mut Context<Self>) {
        let load = self.sync.open_latest(self.channel);
        self.await_load(load, None, cx);
    }

    /// Reads the window again where the store let it go, as each bootstrap does: after the
    /// first, whenever the event stream cannot vouch for everything missed. It waits for the
    /// sync to be live, and asks once each time the window goes or the connection comes back, so
    /// a read the deployment refuses is not asked for over and over. A linked message the reader
    /// has not scrolled away from is read around, and otherwise the latest (`ChannelScreen.tsx`,
    /// `ThreadPanel.tsx`).
    fn read_again_if_let_go(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        let live = self.sync.status() == Status::Live;
        let held = self.sync.store().messages(self.channel).is_some();
        if !live || (!held && topics.contains(&Topic::Messages(self.channel))) {
            self.let_go = true;
        }
        if !live || !self.let_go || self.loading.is_some() {
            return;
        }
        self.let_go = false;
        if held {
            return;
        }
        self.refresh(cx);
        let (sync, channel, linked) = (self.sync.clone(), self.channel, self.linked);
        let load = async move {
            // A bootstrap lets a thread's record go with the messages.
            if sync.store().channel(channel).is_none() {
                sync.read_channel(channel).await?;
                if sync.store().channel(channel).is_none() {
                    return Ok(());
                }
            }
            match linked {
                Some(message) => sync.load_around(channel, message).await,
                None => sync.load_latest(channel).await,
            }
        };
        self.await_load(load, linked, cx);
    }

    /// Reads the next page at each end of the window the view has come near, ahead of the
    /// reader in the way they are heading (`paging::ends_to_read`), unless the page would drop
    /// messages near the view (`paging::room_for`). Nothing while the window is being placed
    /// afresh, whose read replaces it.
    fn load_near_ends(&mut self, cx: &mut Context<Self>) {
        let view = self.list.viewport_bounds();
        if self.loading.is_some() || self.jumping || view.size.height <= px(0.) {
            return;
        }
        let more = match self.sync.store().messages(self.channel) {
            // What is near the view is judged on the rows the list holds, so a window the list
            // has yet to take in waits for the refresh it brings.
            Some(window) if window.ids == self.ids => Ends {
                older: window.has_older,
                newer: !window.at_latest,
            },
            _ => return,
        };
        let Some(place) = self.place() else {
            return;
        };
        let ends = paging::ends_to_read(place, self.heading, more);
        if ends.older && self.older.is_none() && self.room_for(Heading::Older) {
            let load = self
                .sync
                .load_older(self.channel, Some(self.watched.clone()));
            self.older = Some(self.await_page(Heading::Older, load, cx));
            cx.notify();
        }
        if ends.newer && self.newer.is_none() && self.room_for(Heading::Newer) {
            let load = self.sync.load_newer(self.channel);
            self.newer = Some(self.await_page(Heading::Newer, load, cx));
            cx.notify();
        }
    }

    /// A page on its way at the window's `way` end (`LoadingEdge`): told to assistive technology
    /// wherever the view is, and a skeleton seen while that end is on screen. It lies over the
    /// list's edge rather than in a row, so its coming and going changes no row's height and
    /// draws none of them differently.
    fn loading_edge(&self, way: Heading, cx: &App) -> Option<AnyElement> {
        let reading = match way {
            Heading::Older => &self.older,
            Heading::Newer => &self.newer,
        };
        reading.as_ref()?;
        let on_screen = match way {
            Heading::Older => self.list.laid_out_scroll_top().item_ix == 0,
            Heading::Newer => self
                .ids
                .len()
                .checked_sub(1)
                .and_then(|last| self.list.bounds_for_item(last))
                .is_some_and(|row| row.top() < self.list.viewport_bounds().bottom()),
        };
        let edge = waiting::loading(match way {
            Heading::Older => "older-loading",
            Heading::Newer => "newer-loading",
        })
        .absolute()
        .left_0()
        .right_0()
        .items_center()
        .py_2()
        .when(on_screen, |edge| {
            edge.child(
                div()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(cx.theme().background)
                    .child(waiting::skeleton().h_3().w_24()),
            )
        });
        Some(match way {
            Heading::Older => edge.top_0().into_any_element(),
            Heading::Newer => edge.bottom_0().into_any_element(),
        })
    }

    /// How far the rows the list holds reach above and below the view. The list measures only
    /// the rows it has laid out, so each of the others counts as one line of text, the least a
    /// row takes: the list reads ahead no later than it would knowing every height. `None`
    /// before the list is first laid out.
    fn place(&self) -> Option<Place> {
        let line = self.metrics?.text.line_height;
        let view = self.list.viewport_bounds();
        let top = self.list.laid_out_scroll_top().item_ix;
        let (mut above, mut below) = (0., 0.);
        for at in 0..self.ids.len().min(self.list.item_count()) {
            match self.list.bounds_for_item(at) {
                Some(row) => {
                    above += f32::from((view.top() - row.top()).clamp(px(0.), row.size.height));
                    below +=
                        f32::from((row.bottom() - view.bottom()).clamp(px(0.), row.size.height));
                }
                None if at < top => above += line,
                None => below += line,
            }
        }
        Some(Place {
            above,
            below,
            view: f32::from(view.size.height),
        })
    }

    /// Whether a page read `way` leaves the messages it drops well out of view: none of them on
    /// screen, and the nearest at least `LOAD_UNSURE_SCREENS` past it when the list has laid it
    /// out. A window can hold more than a page leaves room for (the stream adds to a window at
    /// the latest past its bound), so what would go can be on screen.
    fn room_for(&self, way: Heading) -> bool {
        let Some(nearest) = paging::nearest_dropped(way, self.ids.len()) else {
            return true;
        };
        let on_screen = match way {
            Heading::Older => self
                .newest_on_screen()
                .is_none_or(|newest| newest >= nearest),
            Heading::Newer => self.list.laid_out_scroll_top().item_ix <= nearest,
        };
        if on_screen {
            return false;
        }
        let view = self.list.viewport_bounds();
        let distance = self.list.bounds_for_item(nearest).map(|row| {
            f32::from(match way {
                Heading::Older => row.top() - view.bottom(),
                Heading::Newer => view.top() - row.bottom(),
            })
        });
        paging::room_for(distance, f32::from(view.size.height))
    }

    fn await_page(
        &mut self,
        way: Heading,
        load: aspen_client_core::sync::WindowLoad,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |conversation, cx| {
            let result = load.await;
            let _ = conversation.update(cx, |conversation, cx| {
                match way {
                    Heading::Older => conversation.older = None,
                    Heading::Newer => conversation.newer = None,
                }
                conversation.failure = result
                    .err()
                    .map(|error| failure_text(&error, conversation.sync.client().base_url()));
                cx.notify();
            });
        })
    }

    /// Tells the store what the list shows: its window, and the messages its rows draw by id
    /// outside it (what a reply answers, the reply an echo repeats), which the store would
    /// otherwise let go of past its bounds while they are drawn.
    fn settle_shown(&mut self) {
        let topics: Vec<Topic> = {
            let store = self.sync.store();
            let drawn = self.ids.iter().filter_map(|id| store.message(*id));
            let mut topics = vec![Topic::Messages(self.channel)];
            for message in drawn {
                if let Some(original) = message.reply_to {
                    topics.extend([Topic::Message(original), Topic::Link(original)]);
                }
                if let Some(reply) = message.echo_of {
                    topics.push(Topic::Message(reply));
                }
                for linked in &message.linked_messages {
                    topics.extend([Topic::Message(*linked), Topic::Link(*linked)]);
                }
            }
            topics
        };
        self.shown.settle(topics);
    }

    /// Waits for `load`, a read that places the window afresh, and brings `message`, the one it
    /// was read around, to the middle of the view.
    fn await_load(
        &mut self,
        load: impl Future<Output = Result<(), Error>> + 'static,
        message: Option<MessageId>,
        cx: &mut Context<Self>,
    ) {
        self.loading = Some(cx.spawn(async move |conversation, cx| {
            let result = load.await;
            let _ = conversation.update(cx, |conversation, cx| {
                conversation.loading = None;
                if let (Ok(()), Some(message)) = (&result, message) {
                    conversation.refresh(cx);
                    // Placed afresh, the window is read on at both ends until the reader shows
                    // which way they are going.
                    conversation.heading = None;
                    if let Some(at) = conversation.ids.iter().position(|id| *id == message) {
                        conversation.list.scroll_to_center_item_below(at, ROW_GAP);
                    }
                }
                conversation.failure = result
                    .err()
                    .map(|error| failure_text(&error, conversation.sync.client().base_url()));
                conversation.read_again_if_let_go(&[], cx);
                cx.notify();
            });
        }));
    }

    #[cfg(feature = "automation")]
    pub(crate) fn state(&self) -> crate::automation::ConversationState {
        let store = self.sync.store();
        let held = store.messages(self.channel);
        let top = self.list.logical_scroll_top();
        crate::automation::ConversationState {
            viewport: self.list.viewport_bounds(),
            held: self.ids.len(),
            has_older: held.is_some_and(|window| window.has_older),
            at_latest: held.is_none_or(|window| window.at_latest),
            loading: self.loading.is_some(),
            at_top: top.item_ix == 0 && top.offset_in_item <= px(0.),
            // A list anchored to its foot holds no anchor of its own while it shows its end.
            at_bottom: top.item_ix >= self.ids.len(),
        }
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
        let message = self.measured(at, self.shaped_row(at, cx));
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
        let row = match line {
            Some(LineAt::Top) if at == 0 => v_flex()
                .w_full()
                .child(new_messages_line(cx))
                .child(message)
                .into_any_element(),
            // Under a closed run's row, wherever in the run the line falls.
            Some(LineAt::Under(under)) if self.row_standing_for(under) == at => v_flex()
                .w_full()
                .child(message)
                .child(new_messages_line(cx))
                .into_any_element(),
            _ => message,
        };
        let id = self.ids.get(at).copied();
        let above = if at == 0 {
            self.departing_spaces(None, cx)
        } else {
            Vec::new()
        };
        let below = match id {
            Some(id) => self.departing_spaces(Some(id), cx),
            None => Vec::new(),
        };
        let row = if above.is_empty() && below.is_empty() {
            row
        } else {
            v_flex()
                .w_full()
                .children(above)
                .child(row)
                .children(below)
                .into_any_element()
        };
        let head = (at == 0).then(|| self.head_row(cx)).flatten();
        let begins = id.is_some() && self.ends.0 == id;
        let latest = id.is_some() && self.ends.1 == id;
        v_flex()
            .w_full()
            .when(begins, |rows| rows.pt(LIST_ENDS))
            .when(latest, |rows| rows.pb(LIST_ENDS))
            .map(|rows| match head {
                Some(head) => rows.child(head),
                None => rows.when(begins, |rows| rows.child(channel_start(cx))),
            })
            .child(row)
            .into_any_element()
    }

    /// Whether the message after `id` runs on from it, in its author's group.
    fn continued(&self, id: MessageId) -> bool {
        self.ids
            .iter()
            .position(|held| *held == id)
            .and_then(|at| self.ids.get(at + 1))
            .is_some_and(|next| self.continuing.contains(next))
    }

    /// The message at `at` drawn as `message`, its height noted as it is laid out, for the space
    /// it leaves if it is deleted while shown.
    fn measured(&self, at: usize, message: AnyElement) -> AnyElement {
        let Some(id) = self.ids.get(at).copied() else {
            return message;
        };
        let heights = self.heights.clone();
        div()
            .w_full()
            .child(message)
            .on_prepaint(move |bounds, _, _| {
                heights.borrow_mut().insert(id, bounds.size.height);
            })
            .into_any_element()
    }

    /// The message at `at` as its run, if it is in one, has it drawn: as itself, as nothing in a
    /// closed run but under its newest, which draws the run's row, or within an open run.
    fn shaped_row(&self, at: usize, cx: &App) -> AnyElement {
        let Some(id) = self.ids.get(at).copied() else {
            return div().into_any_element();
        };
        let start = self.runs.run_of(at).map_or(id, |run| self.ids[run.start]);
        match self.shape_at(at) {
            Shape::Plain => self.message_row_of(id, false, cx),
            Shape::Folded => div().into_any_element(),
            Shape::Closed { count } => in_the_list(
                self.row_frame(id, false, cx)
                    .aria_label(tr::blocking::blocked_messages(count))
                    .child(self.run_line(RunOf::Window(start), count, false, cx)),
            ),
            Shape::OpenFirst { count } => v_flex()
                .w_full()
                .child(
                    div()
                        .w_full()
                        .tab_stops_while_focused(&self.row_focus[&id])
                        .child(in_open_run(
                            in_the_list(self.run_line(RunOf::Window(start), count, true, cx)),
                            cx,
                        )),
                )
                .child(in_open_run(self.message_row_of(id, false, cx), cx))
                .into_any_element(),
            Shape::Open => in_open_run(self.message_row_of(id, false, cx), cx),
        }
    }

    /// `message`, which starts a thread, drawn at the head of the thread's panel as a row of
    /// this, its channel's, conversation: headed, and without its thread's summary or a way to
    /// open the thread it heads; collapsed as a run of one when its author is blocked, here or
    /// on another deployment (`ThreadStarter`). `None` while the store lacks it.
    pub fn starter_row(&self, message: MessageId, cx: &App) -> Option<AnyElement> {
        let blocked = {
            let store = self.sync.store();
            store.silenced(store.message(message)?.author)
        };
        if !blocked {
            return Some(self.message_row_of(message, true, cx));
        }
        let open = self.open_starters.contains(&message);
        let line = self.run_line(RunOf::Starter(message), 1, open, cx);
        Some(if open {
            v_flex()
                .w_full()
                .child(in_open_run(in_the_list(line), cx))
                .child(in_open_run(self.message_row_of(message, true, cx), cx))
                .into_any_element()
        } else {
            in_the_list(line)
        })
    }

    /// The line a run of blocked messages is told by: how many, and the control that opens or
    /// closes it (`BlockedRun`).
    fn run_line(&self, run: RunOf, count: usize, open: bool, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let start = match run {
            RunOf::Window(start) | RunOf::Starter(start) => start,
        };
        let this = self.this.clone();
        let toggle = Button::new(SharedString::from(format!("blocked-run-{start}")))
            .link()
            .small()
            .label(if open {
                tr::blocking::hide()
            } else {
                tr::blocking::show()
            })
            .aria_expanded(open)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |conversation, cx| match run {
                    RunOf::Window(start) => conversation.toggle_run(start, window, cx),
                    RunOf::Starter(starter) => {
                        if !conversation.open_starters.remove(&starter) {
                            conversation.open_starters.insert(starter);
                        }
                        cx.notify();
                    }
                });
            });
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .gap_2()
            .px(ROW_SIDES)
            .when(open, |line| line.py_1())
            .when(!open, |line| line.py_1p5())
            .text_sm()
            .text_color(tokens.ink_faint)
            .child(KitIcon::new(Icon::Prohibit).size(px(16.)).flex_none())
            .child(tr::blocking::blocked_messages(count))
            .child(toggle)
            .into_any_element()
    }

    /// The row of message `id`; `starter` when it is drawn as the head of its thread's panel
    /// ([`Conversation::starter_row`]). A message whose row fails to draw, as it is built or as it
    /// is laid out and painted, shows its text alone, as it was written, rather than taking the
    /// list down with it (`MessageBody`'s boundary), until it changes.
    fn message_row_of(&self, id: MessageId, starter: bool, cx: &App) -> AnyElement {
        if self.plain.contains(&id) {
            return self.plain_row(id, starter, cx);
        }
        let row = contained(
            A_MESSAGE,
            || self.drawn_message_row(id, starter, cx),
            || self.plain_row(id, starter, cx),
        );
        let plain = self.this.clone();
        let failed = self.this.clone();
        contained::drawn(
            A_MESSAGE,
            row,
            move |cx| match plain.upgrade() {
                Some(conversation) => conversation.read(cx).plain_row(id, starter, cx),
                None => div().into_any_element(),
            },
            move |cx| {
                let _ = failed.update(cx, |conversation, cx| {
                    conversation.plain.insert(id);
                    conversation.list.remeasure();
                    cx.notify();
                });
            },
        )
    }

    /// Message `id`'s text as it was written.
    fn plain_row(&self, id: MessageId, starter: bool, cx: &App) -> AnyElement {
        let store = self.sync.store();
        let community = store
            .channel(self.channel)
            .and_then(|channel| channel.community);
        let (content, name) = store
            .message(id)
            .map(|message| {
                let name = self.row_name(message, community, starter, &store);
                (message.content.clone(), name)
            })
            .unwrap_or_default();
        in_the_list(
            self.row_frame(id, starter, cx)
                .aria_label(name)
                .px(ROW_SIDES)
                .ps(ROW_SIDES + AVATAR + BESIDE_AVATAR, cx)
                .py(GROUP_ENDS)
                .text_size(message_text::BODY)
                .child(content),
        )
    }

    fn drawn_message_row(&self, id: MessageId, starter: bool, cx: &App) -> AnyElement {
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
            return in_the_list(
                self.row_frame(id, starter, cx)
                    .aria_label(self.row_name(message, community, starter, &store))
                    .px(ROW_SIDES)
                    .ps(ROW_SIDES + NOTICE_COLUMN + BESIDE_AVATAR, cx)
                    .py(GROUP_ENDS)
                    .on_hover(self.on_pointer(Under::Row, id))
                    .child(notice),
            );
        }
        let permissions = store.channel_access(self.channel);
        let editing = self
            .editing
            .as_ref()
            .filter(|editing| editing.message == id);
        let target = self.target(message, community, starter, &store);
        let media = attachments::contents(message, &store, Some(&self.sync), self.loopback);
        let after = self.after_marks(message, &store);
        let column = self.metrics.map_or(f32::MAX, |metrics| metrics.body);
        let this = self.this.clone();
        let on_media: OnMedia = Rc::new(move |action, window, cx| {
            let _ = this.update(cx, |conversation, cx| {
                conversation.media(id, action, window, cx)
            });
        });
        let (menu_target, on_chosen, sync) =
            (target.clone(), self.on_chosen.clone(), self.sync.clone());
        let message_menu: MessageMenu = Rc::new(move |popup| {
            message_actions::menu(popup, &menu_target, &on_chosen, &sync, None)
        });
        let opening = self.this.clone();
        let more_actions: attachments::MoreActions = Rc::new(move |window, cx| {
            let _ = opening.update(cx, |conversation, cx| {
                conversation.open_actions(id, starter, window, cx)
            });
        });
        let (no_files, no_cards, no_players) = (HashSet::new(), HashSet::new(), HashMap::new());
        let files = attachments::draw(
            &MediaDrawing {
                message,
                io: &self.io,
                column,
                revealed: self.revealed_files.get(&id).unwrap_or(&no_files),
                may_remove: target.actions.delete,
                on_media,
                message_menu,
                more_actions: crate::layout::touch_only().then_some(more_actions),
                waits: &self.waits,
                ids: crate::copy_id::on(&self.sync),
                #[cfg(calls)]
                owner: self.this.clone().into(),
                #[cfg(calls)]
                output: crate::sounds::media_output(&self.sync),
            },
            &media,
            cx,
        );
        let (on_reveal, on_play) = self.card_callbacks(id);
        let cards = link_cards::cards(
            &CardDrawing {
                message: id,
                column,
                revealed: self.revealed_cards.get(&id).unwrap_or(&no_cards),
                on_reveal,
                playing: self.players.get(&id).unwrap_or(&no_players),
                on_play,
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
        let card = self.plugin_card(message, &store, community, cx);
        // The saved mark follows whatever the message ends with, its text's last word or the
        // block after it, except on a touch screen, where a message with a header carries it
        // after the header's time (`MessageItem`'s `savedMark`).
        let grouped = self.continuing.contains(&id) && !starter;
        let saved = store.is_saved(id);
        let touch = crate::layout::touch_only();
        let ending = Ending::of(
            !cards.is_empty(),
            files.is_some(),
            card.is_some(),
            poll.is_some(),
        );
        let focused_in = self.focused_in(id, starter);
        // A finger held on the message opens them in a sheet instead (`open_actions`).
        let shows_actions =
            (self.pointer.over() == Some(id) || self.menu_open == Some(id) || focused_in)
                && editing.is_none()
                && !touch;
        let sent_at = self.io.local_time(message.timestamp.timestamp_millis());
        // A continuation's time, which its header would show, follows what it ends with on a
        // computer (`MessageItem`'s `trailing`), seen while the pointer is over it or focus is in
        // it, and keeping its room otherwise, so showing it moves nothing.
        let time = (grouped && !touch).then(|| GroupTime {
            shown: i18n::time_of_day(sent_at),
            full: i18n::date_time(sent_at),
            visible: self.pointer.over() == Some(id) || focused_in,
        });
        let tail = Tail::new(id, ending)
            .saved(saved && (grouped || !touch))
            .time(time);
        // Where the actions are drawn, what trails the block the message ends with is placed
        // against them, and dropped clear of them where it would reach under them.
        let trail = (shows_actions && tail.trails_a_block())
            .then(|| self.trails.borrow_mut().entry(id).or_default().clone());
        let tail = tail.measured_by(trail.clone());
        let mut after = after;
        after.extend(tail.after_text());
        let echoed = message
            .echo_of
            .filter(|_| message.kind == MessageKind::ThreadEcho);
        let text = match (editing, echoed) {
            (Some(editing), _) => Some(editing.editor.clone().into_any_element()),
            (None, Some(reply)) => Some(self.echoed(reply, community, &store, cx)),
            // A message that is only links to pictures shows the pictures alone, and its marks.
            (None, None) if media.picture_only => (!after.is_empty()).then(|| {
                markdown::after_line(
                    SharedString::from(format!("after-pictures-{id}")),
                    id,
                    &after,
                    cx,
                )
                .into_any_element()
            }),
            (None, None) => {
                let drawing = Drawing {
                    message: id,
                    store: &store,
                    community,
                    hosts: &self.hosts,
                    revealed: &self.revealed,
                    on_click: self.on_click.clone(),
                    sync: Some(&self.sync),
                    loopback: self.loopback,
                    text: self.text,
                    mentions: &message.mentions,
                    channel: Some(self.channel),
                    pointed: Some(self.pointed.clone()),
                    selectable: !crate::layout::touch_only(),
                    links: markdown::vouched(&store, message.author),
                };
                let body = div()
                    .w_full()
                    .text_size(message_text::BODY)
                    .child(markdown::body_after(
                        &self.document(message),
                        &message.content,
                        &drawing,
                        &after,
                        cx,
                    ))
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
        let poll = poll.map(|poll| tail.place(Ending::Poll, poll.into_any_element(), true, cx));
        let card = card.map(|card| tail.place(Ending::PluginCard, card, true, cx));
        let files = files.map(|files| tail.place(Ending::Media, files, false, cx));
        let mut cards = cards;
        if let Some(last) = cards.pop() {
            cards.push(tail.place(Ending::Cards, last, true, cx));
        }
        let body = v_flex()
            .w_full()
            .min_w_0()
            .children(text)
            .children(poll)
            .children(card)
            .children(files)
            .when(!cards.is_empty(), |body| {
                body.child(v_flex().mt_1().gap_1().children(cards))
            })
            .when(editing.is_none(), |body| {
                body.children(self.linked_messages(message, &store, cx))
                    .children(crate::plugins::drawn::message_notes(message, &store, cx))
            })
            .child(
                Chips {
                    message: id,
                    store: &store,
                    community,
                    can_react: permissions.contains(Permissions::ADD_REACTIONS),
                    sync: &self.sync,
                    loopback: self.loopback,
                    text: self.text,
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
        let author = author_name(message, community, &store);
        let sent = i18n::date_time(sent_at);
        let contents = if grouped {
            div()
                .relative()
                .ps(AVATAR + BESIDE_AVATAR, cx)
                .child(body)
                .into_any_element()
        } else {
            self.headed(message, community, &author, &sent, body, &store, cx)
        };
        let row_name = self.row_name(message, community, starter, &store);
        let tags_me = store.mentions_me(message);
        let arriving = self.arriving_since(id, store.arrived_within(id, ARRIVING_MS), cx);
        drop(store);
        let menu = self.this.clone();
        // A row whose actions are not drawn keeps one unseen button in their place, so a screen
        // reader moving through the messages without moving focus comes upon them in every row
        // (`ActionsStandIn`). Pressed or given focus, it draws them and goes on to the first of them
        // (`reach_actions`), as does Tab from the row in the frame before they are drawn. The pointer
        // never meets it, as hovering draws the actions. On a touch screen it opens the sheet of
        // them when pressed, for whoever cannot hold a finger on the message.
        let stand_in = (!shows_actions && editing.is_none() && !starter).then(|| {
            let focus = self
                .stand_ins
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| cx.focus_handle())
                .clone()
                .tab_stop(true);
            let this = self.this.clone();
            div()
                .id(SharedString::from(format!("actions-stand-in-{id}")))
                .test_support()
                .track_focus(&focus)
                .role(Role::Button)
                .aria_label(tr::show_message_actions())
                .absolute()
                .top_0()
                .right_0()
                .size(px(1.))
                .not_by_touch()
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |conversation, cx| {
                        if touch {
                            conversation.open_actions(id, starter, window, cx);
                        } else {
                            conversation.reach_actions(id, window, cx);
                        }
                    });
                })
        });
        let row = self
            .row_frame(id, starter, cx)
            .aria_label(row_name)
            .px(ROW_SIDES)
            .pt(if grouped { WITHIN_GROUP } else { GROUP_ENDS })
            .pb(if !starter && self.continued(id) {
                WITHIN_GROUP
            } else {
                GROUP_ENDS
            })
            .when(!touch, |row| row.on_hover(self.on_pointer(Under::Row, id)))
            .when(touch && editing.is_none(), |row| {
                row.aria_description(tr::long_press_for_actions())
                    .child(self.hold(id, starter, &target))
            })
            .when(tags_me, |row| row.child(tagged_mark(cx)))
            .when(self.linked == Some(id), |row| row.child(flash(id, cx)))
            .child(contents)
            .children(stand_in)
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
                row.child(
                    message_actions::bar(
                        &target,
                        &self.on_chosen,
                        &self.sync,
                        &self.actions_focus_of(id, starter),
                        on_menu,
                        self.on_pointer(Under::Bar, id),
                        cx,
                    )
                    .children(trail.map(|trail| trail.measure_bar(self.this.clone()))),
                )
            });
        // A message being rewritten offers no menu, as it offers no actions.
        let row = if editing.is_some() {
            row.into_any_element()
        } else {
            let (menu_target, on_chosen, sync) =
                (target.clone(), self.on_chosen.clone(), self.sync.clone());
            let (pointed, on_click) = (self.pointed.clone(), self.on_click.clone());
            row.named_context_menu(tr::message_actions_label(), move |popup, _, _| {
                let link = pointed.take().map(|link| (link, on_click.clone()));
                message_actions::menu(popup, &menu_target, &on_chosen, &sync, link)
            })
            .into_any_element()
        };
        in_the_list(match arriving.filter(|_| !starter) {
            Some(started) => {
                motion::appearing_since(started, motion::Appear::Rise, row, cx).into_any_element()
            }
            None => row,
        })
    }

    /// What has a finger held on message `id`'s row, and on nothing in it that a press opens
    /// something of its own on, open the message's actions. The reader's most used emoji are read
    /// as the finger goes down, so the quick reactions have them by the time they show.
    fn hold(&self, id: MessageId, starter: bool, target: &Target) -> impl IntoElement + use<> {
        let frequent = target
            .actions
            .react
            .then(|| (self.sync.clone(), target.community));
        let this = self.this.clone();
        hold::listening(Hold {
            began: move |_: &mut Window, _: &mut App| {
                if let Some((sync, community)) = &frequent
                    && sync.store().frequent_emoji(*community).is_none()
                {
                    // The read runs on its own.
                    drop(sync.load_frequent_emoji(*community));
                }
            },
            held: move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |conversation, cx| {
                    conversation.open_actions(id, starter, window, cx)
                });
            },
        })
    }

    /// Opens message `id`'s actions in a sheet (`message_actions::sheet`), drawn afresh as the
    /// store changes and put away once the message is gone.
    fn open_actions(
        &mut self,
        id: MessageId,
        starter: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let opened: Rc<Cell<Option<DialogId>>> = Rc::default();
        let sheet = opened.clone();
        let opening = bottom_sheet::open(
            window,
            cx,
            tr::message_actions_label(),
            move |dialog, window, cx| {
                let held = this
                    .upgrade()
                    .and_then(|conversation| conversation.read(cx).actions_sheet(id, starter, cx));
                match held {
                    Some(actions) => dialog.children(actions),
                    None => {
                        let sheet = sheet.clone();
                        window.defer(cx, move |window, cx| {
                            if let Some(sheet) = sheet.get() {
                                window.close_dialog_by_id(sheet, cx);
                            }
                        });
                        dialog
                    }
                }
            },
        );
        opened.set(Some(opening));
    }

    /// What the sheet of message `id`'s actions holds; `None` once the message is gone.
    fn actions_sheet(&self, id: MessageId, starter: bool, cx: &App) -> Option<Vec<AnyElement>> {
        let store = self.sync.store();
        let message = store.message(id)?;
        let community = store
            .channel(self.channel)
            .and_then(|channel| channel.community);
        let target = self.target(message, community, starter, &store);
        let sent_at = self.sent(message);
        drop(store);
        Some(message_actions::sheet(
            &target,
            &sent_at,
            &self.on_chosen,
            &self.sync,
            cx,
        ))
    }

    /// What `message`'s actions are offered for, in this conversation, drawn in its row or, for
    /// a `starter`, at the head of its thread's panel.
    fn target(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        starter: bool,
        store: &RecordStore,
    ) -> Target {
        let id = message.id;
        let in_thread = store
            .channel(self.channel)
            .is_some_and(|channel| channel.parent_channel.is_some());
        let permissions = store.channel_access(self.channel);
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
            .map(|parent| echo_target(store, parent));
        Target {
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
        }
    }

    /// When the row of `id` began rising into place, while it still is: a message that came
    /// while the reader was here (`arrived`) rises from the first frame its row is drawn, and
    /// history arrives still (`MessageItem`'s `arriving`). Kept by the message rather than by its
    /// row, which the list does not draw while it is out of view, so a row scrolled away and back
    /// does not rise again.
    fn arriving_since(&self, id: MessageId, arrived: bool, cx: &App) -> Option<Instant> {
        let now = cx.background_executor().now();
        let mut arriving = self.arriving.borrow_mut();
        let started = match arriving.get(&id) {
            Some(started) => *started,
            None if arrived => *arriving.entry(id).or_insert(now),
            None => return None,
        };
        (!motion::appeared(started, motion::Appear::Rise, now, cx)).then_some(started)
    }

    /// A row of the list as the keyboard and assistive technology reach it: an article, one of
    /// the rows the keyboard moves through, on a ground of its own while the pointer is over it or
    /// focus is in it, whose controls are stops of the Tab key only while it is. A message that tags
    /// the reader keeps the ground it has (`tagged_mark`).
    fn row_frame(&self, id: MessageId, starter: bool, cx: &App) -> ObservedElement<Stateful<Div>> {
        let ground = Hsla::from(cx.tokens().surface_hover).opacity(0.6);
        let tags_me = {
            let store = self.sync.store();
            store
                .message(id)
                .is_some_and(|message| store.mentions_me(message))
        };
        let pointed = self.pointer.over() == Some(id) && !crate::layout::touch_only();
        div()
            .id(row_id(id))
            .test_support()
            .role(Role::Article)
            .relative()
            .w_full()
            .rounded_md()
            .when(!starter, |row| {
                let this = self.this.clone();
                row.on_a11y_action(AccessibleAction::ScrollIntoView, move |_, window, cx| {
                    let _ = this.update(cx, |conversation, cx| {
                        if let Some(at) = conversation.ids.iter().position(|row| *row == id) {
                            conversation.reach_row(at, false, window, cx);
                        }
                    });
                })
            })
            .when_some(self.row_focus_of(id, starter), |row, focus| {
                let stop = starter || self.stop == Some(id);
                row.track_focus(&focus.clone().tab_stop(stop))
                    .tab_stops_while_focused(focus)
                    .when(!tags_me, |row| row.focus_visible(|row| row.bg(ground)))
            })
            .when(
                !tags_me && (pointed || self.focused_in(id, starter)),
                |row| row.bg(ground),
            )
    }

    /// The focus of `id`'s row, in the list or, for a `starter`, at the head of its thread's
    /// panel.
    fn row_focus_of(&self, id: MessageId, starter: bool) -> Option<&FocusHandle> {
        match starter {
            true => Some(&self.starter_focus),
            false => self.row_focus.get(&id),
        }
    }

    /// Whether focus is in `id`'s row, or in a control inside it.
    fn focused_in(&self, id: MessageId, starter: bool) -> bool {
        match starter {
            true => self.in_starter,
            false => self.focus_in == Some(id),
        }
    }

    /// The focus of the starter's row ([`Conversation::starter_row`]).
    pub fn starter_focus(&self) -> &FocusHandle {
        &self.starter_focus
    }

    /// The focus of the actions of `id`'s row.
    fn actions_focus_of(&self, id: MessageId, starter: bool) -> Rc<ActionsFocus> {
        if starter {
            return self.starter_actions.clone();
        }
        self.actions_focus
            .borrow_mut()
            .entry(id)
            .or_default()
            .clone()
    }

    /// The message whose stand-in for its actions holds focus, to hand on to them: none on a
    /// touch screen, whose stand-in opens them itself.
    fn stand_in_focused(&self, window: &Window) -> Option<MessageId> {
        if crate::layout::touch_only() {
            return None;
        }
        self.stand_ins
            .borrow()
            .iter()
            .find(|(_, focus)| focus.is_focused(window))
            .map(|(id, _)| *id)
    }

    /// Hands focus from `id`'s stand-in to the first of its actions, drawn from the next frame
    /// as focus in the row draws them (`ActionsStandIn`'s `onReach`). A row focus arrives in this
    /// way is brought into view, as a browser brings the button it focuses.
    fn reach_actions(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let button = {
            let store = self.sync.store();
            let Some(message) = store.message(id) else {
                return;
            };
            let community = store
                .channel(self.channel)
                .and_then(|channel| channel.community);
            let target = self.target(message, community, false, &store);
            message_actions::offered(&target, &self.sync)
                .first()
                .copied()
                .unwrap_or(BarButton::More)
        };
        self.actions_focus_of(id, false)
            .of(button, cx)
            .focus(window, cx);
        if self.focus_in != Some(id)
            && let Some(at) = self.ids.iter().position(|row| *row == id)
        {
            self.reveal_by_key(at, cx);
        }
        self.focus_in = Some(id);
        self.chosen_row = Some(id);
        cx.notify();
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
        let Some(held) = store.message(reply) else {
            if store.missing(Missing::Message(reply)) {
                return div()
                    .text_sm()
                    .italic()
                    .text_color(cx.tokens().ink_faint)
                    .child(tr::threads::reply_deleted())
                    .into_any_element();
            }
            self.ask_for(reply, cx);
            return waiting::loading(SharedString::from(format!("reply-loading-{reply}")))
                .gap_1p5()
                .py_0p5()
                .child(waiting::skeleton().h(px(14.)).w(relative(0.75)))
                .child(waiting::skeleton().h(px(12.)).w(px(80.)))
                .into_any_element();
        };
        let drawing = Drawing {
            message: reply,
            store,
            community,
            hosts: &self.hosts,
            revealed: &self.revealed,
            on_click: self.on_click.clone(),
            sync: Some(&self.sync),
            loopback: self.loopback,
            text: self.text,
            mentions: &held.mentions,
            channel: Some(held.channel_id),
            pointed: None,
            selectable: !crate::layout::touch_only(),
            links: markdown::vouched(store, held.author),
        };
        let this = self.this.clone();
        v_flex()
            .w_full()
            .gap_1()
            .child(
                div()
                    .w_full()
                    .text_size(message_text::BODY)
                    .child(markdown::body(
                        &self.document(held),
                        &held.content,
                        &drawing,
                        cx,
                    )),
            )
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

    /// What a message's cards do when a spoilered one is revealed, and when a video's play
    /// control is pressed: each keeps its answer for message `id` while the window holds it.
    fn card_callbacks(&self, id: MessageId) -> (OnRevealCard, OnPlayCard) {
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
        let this = self.this.clone();
        let on_play: OnPlayCard = Rc::new(move |play, _, cx| {
            let _ = this.update(cx, |conversation, cx| {
                let player = embed::player(play.src, play.title, play.outside, cx);
                conversation
                    .players
                    .entry(id)
                    .or_default()
                    .insert(play.url, player);
                cx.notify();
            });
        });
        (on_reveal, on_play)
    }

    /// A message that begins its author's group: the line of what it replies to, then its
    /// author's picture, name, and when it was sent, beside its body.
    #[allow(
        clippy::too_many_arguments,
        reason = "each is a part of the row the header is drawn from"
    )]
    fn headed(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        author: &SharedString,
        sent: &str,
        body: AnyElement,
        store: &RecordStore,
        cx: &App,
    ) -> AnyElement {
        let held = store.user(message.author);
        let coming = on_the_way(message.author, store);
        if coming {
            self.sync.ensure_user(message.author);
        }
        let icon = held.and_then(|user| user.icon);
        let (bot, system) = held.map_or((false, false), |user| (user.bot, user.system));
        let command_bot = message
            .command_bot
            .filter(|_| message.kind == MessageKind::Command);
        let place = crate::profile_card::Place {
            community,
            channel: Some(self.channel),
        };
        let reply_line = message.reply_to.map(|original| {
            if store.message(original).is_none()
                && store.linked_message(original).is_none()
                && !store.missing(Missing::Message(original))
            {
                self.ask_for(original, cx);
            }
            replies::line(
                message,
                original,
                community,
                store,
                &self.sync,
                &self.on_jump,
                cx,
            )
        });
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_0p5()
            .children(reply_line)
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .items_start()
                    .gap_3()
                    .child(if coming {
                        waiting::skeleton()
                            .size(AVATAR)
                            .flex_none()
                            .rounded_full()
                            .into_any_element()
                    } else {
                        crate::profile_card::picture_button(
                            ElementId::Name(format!("author-picture-{}", message.id.0).into()),
                            &self.sync,
                            message.author,
                            author,
                            icon,
                            place,
                            cx,
                        )
                        .flex_none()
                        .size(AVATAR)
                        .into_any_element()
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .flex_row_dir(cx)
                                    .flex_wrap()
                                    .gap_x_2()
                                    .items_baseline()
                                    .child(if coming {
                                        name_on_the_way(ElementId::Name(
                                            format!("author-loading-{}", message.id.0).into(),
                                        ))
                                    } else {
                                        crate::profile_card::name_button(
                                            ElementId::Name(
                                                format!("author-name-{}", message.id.0).into(),
                                            ),
                                            &self.sync,
                                            message.author,
                                            author.to_string(),
                                            place,
                                        )
                                        .text_size(message_text::BODY)
                                        .font_medium()
                                        .when_some(
                                            crate::manage::colors::name_color(
                                                &self.sync,
                                                message.author,
                                                community,
                                                cx,
                                            ),
                                            |name, color| name.text_color(color),
                                        )
                                        .into_any_element()
                                    })
                                    .when(bot, |line| {
                                        line.child(crate::profile_card::badge(
                                            ElementId::Name(format!("bot-{}", message.id.0).into()),
                                            tr::bots::badge(),
                                            cx,
                                        ))
                                    })
                                    .when(system, |line| {
                                        line.child(crate::profile_card::badge(
                                            ElementId::Name(
                                                format!("system-{}", message.id.0).into(),
                                            ),
                                            tr::system::badge(),
                                            cx,
                                        ))
                                    })
                                    .children(
                                        command_bot.map(|bot| {
                                            sent_to(message.id, bot, place, &self.sync, cx)
                                        }),
                                    )
                                    .when(message.kind == MessageKind::ThreadEcho, |line| {
                                        line.child(
                                            h_flex()
                                                .flex_row_dir(cx)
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
                                            .text_color(cx.tokens().ink_faint)
                                            .child(sent.to_owned()),
                                    )
                                    // On a touch screen alone; elsewhere the mark
                                    // follows the message's end (`message_row_of`'s `tail`).
                                    .when(
                                        store.is_saved(message.id) && crate::layout::touch_only(),
                                        |line| {
                                            line.child(message_actions::saved_mark(
                                                ElementId::Name(
                                                    format!("saved-{}", message.id.0).into(),
                                                ),
                                                cx,
                                            ))
                                        },
                                    ),
                            )
                            .child(body),
                    ),
            )
            .into_any_element()
    }
}

/// The message list as its scrollbar moves it. Every move the scrollbar makes is the reader's
/// (a drag, a press on the track, the wheel over the bar), and each is noted in `steered` for
/// the next draw, which the scrollbar asks for, to act on.
#[derive(Clone)]
struct SteeredList {
    list: ListState,
    steered: Rc<Cell<bool>>,
    watch: scroll_diagnostics::Watch,
}

impl ScrollbarHandle for SteeredList {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        ScrollbarHandle::viewport_bounds(&self.list)
    }

    fn offset(&self) -> Point<Pixels> {
        ScrollbarHandle::offset(&self.list)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.steered.set(true);
        self.watch.moving("scrollbar", &self.list, || {
            ScrollbarHandle::set_offset(&self.list, offset)
        });
    }

    fn content_size(&self) -> Size<Pixels> {
        ScrollbarHandle::content_size(&self.list)
    }

    fn start_drag(&self) {
        ScrollbarHandle::start_drag(&self.list);
    }

    fn end_drag(&self) {
        ScrollbarHandle::end_drag(&self.list);
    }
}

/// A row focus was in, or was last in, whose message has left the window.
struct LeftRow {
    row: FocusHandle,
    actions: Rc<ActionsFocus>,
    /// The row that took its place.
    next: Option<MessageId>,
}

/// Who a command message was sent to, beside its author (`MessageHeader`'s `commandBot`): the
/// words of `commands.sentTo` with the bot as a chip in its `{bot}`.
fn sent_to(
    message: MessageId,
    bot: aspen_wire::UserId,
    place: crate::profile_card::Place,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let pieces = i18n::parts(tr::commands::SENT_TO, &[("bot", i18n::Value::Slot)])
        .into_iter()
        .enumerate()
        .map(|(at, part)| match part {
            i18n::Part::Text(text) => div().child(text).into_any_element(),
            i18n::Part::Slot(_) => crate::person_chip::person_chip(
                ElementId::Name(format!("sent-to-{}-{at}", message.0).into()),
                bot,
                place,
                sync,
                cx,
            ),
        });
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.tokens().ink_muted)
        .child(KitIcon::new(Icon::Robot).size(px(12.)))
        .child(
            div()
                .flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .items_baseline()
                .whitespace_normal()
                .children(pieces),
        )
        .into_any_element()
}

/// The name `message`'s author goes by where it was sent: their nickname in `community`, else
/// the name they show; "Unknown user" while the store lacks them.
fn author_name(
    message: &Message,
    community: Option<CommunityId>,
    store: &RecordStore,
) -> SharedString {
    store
        .user(message.author)
        .map(|user| {
            community
                .and_then(|community| store.nickname(community, user.id))
                .unwrap_or_else(|| shown_name(user))
                .to_owned()
        })
        .unwrap_or_else(tr::unknown_user)
        .into()
}

/// The id of the element `id`'s row is drawn as, and of its node while it is out of view.
fn row_id(id: MessageId) -> ElementId {
    ElementId::Name(format!("message-{id}").into())
}

/// What a row is drawn as, as far as runs of messages by blocked people go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A message outside every run.
    Plain,
    /// In a closed run, drawn as nothing: the run's newest stands for it.
    Folded,
    /// A closed run's newest, drawn as the run's row.
    Closed { count: usize },
    /// The oldest of an open run, under the line that closes it.
    OpenFirst { count: usize },
    /// Any other of an open run.
    Open,
}

/// Which run a run's control opens and closes.
#[derive(Debug, Clone, Copy)]
enum RunOf {
    /// A run of the window, by its oldest message.
    Window(MessageId),
    /// A thread's starter, at the head of its panel.
    Starter(MessageId),
}

/// Part of an open run of blocked messages, which a rule along its start edge holds together
/// (`BlockedRun`'s open frame).
fn in_open_run(row: AnyElement, cx: &App) -> AnyElement {
    const RULE: Pixels = px(2.);
    div()
        .relative()
        .w_full()
        // The row keeps the list's sides clear itself (`in_the_list`).
        .ps(RULE, cx)
        .child(div().w_full().ps(rems(0.5), cx).child(row))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .inset_s(LIST_SIDES, cx)
                .w(RULE)
                .bg(cx.tokens().line),
        )
        .into_any_element()
}

/// `row` where the list draws it: clear of the list's sides, and of the row above it.
fn in_the_list(row: impl IntoElement) -> AnyElement {
    div()
        .w_full()
        .px(LIST_SIDES)
        .pt(ROW_GAP)
        .child(row)
        .into_any_element()
}

/// Above a channel's first message, that there is nothing older (`MessageList`'s `channelStart`).
fn channel_start(cx: &App) -> AnyElement {
    div()
        .w_full()
        .px(LIST_SIDES)
        .py_2()
        .text_sm()
        .text_center()
        .text_color(cx.tokens().ink_faint)
        .child(tr::channel_start())
        .into_any_element()
}

/// A message being rewritten in place of its body.
struct Editing {
    message: MessageId,
    editor: Entity<MessageEditor>,
    /// Whether it was opened by the keyboard.
    by_keyboard: bool,
    _done: Subscription,
    _resized: Subscription,
}

/// Behind the row of a message that tags the reader (`RecordStore::mentions_me`), the accent's
/// soft tint at half strength with a bar of the accent at its start edge, as the TypeScript client
/// marks one (`data-mentions-me`). The bar lies over the row's padding, moving nothing.
fn tagged_mark(cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    div()
        .id("tagged-mark")
        .test_support()
        .absolute()
        .inset_0()
        .rounded_md()
        .bg(Hsla::from(tokens.accent_soft).opacity(0.5))
        .border_s(px(2.), cx)
        .border_color(tokens.accent)
        .into_any_element()
}

/// Behind the row of the message a link led to, the accent's soft tint, fading as `motion-flash`
/// fades it over `--motion-highlight`, or held while animations are off, as the TypeScript
/// client holds it.
fn flash(message: MessageId, cx: &App) -> AnyElement {
    let tint = cx.tokens().accent_soft;
    let ground = div().absolute().inset_0().rounded_md().bg(tint);
    if cx.reduce_motion() {
        return ground.into_any_element();
    }
    ground
        .with_animation(
            SharedString::from(format!("flash-{message}")),
            // `--motion-ease-in` starts slowly and ends at speed, as a square does.
            Animation::new(motion::Token::Highlight.written()).with_easing(quadratic),
            move |ground, delta| ground.bg(tint.opacity(1. - delta)),
        )
        .into_any_element()
}

/// The accent line under the last message read, with "New Messages" at its centre.
fn new_messages_line(cx: &App) -> impl IntoElement {
    let accent = cx.theme().primary;
    let rule = || div().h(px(1.)).flex_1().bg(accent);
    h_flex()
        .id("new-messages")
        .role(Role::Splitter)
        .aria_label(tr::new_messages())
        .items_center()
        .gap_2()
        .px(LIST_SIDES)
        .pt(ROW_GAP + rems(0.25))
        .pb_1()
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

impl EventEmitter<LeftLinked> for Conversation {}

/// Line widths, as fractions of a message's column, that a run of skeleton messages cycles
/// through so they read as messages rather than bars (`MessageSkeleton`'s).
const SKELETON_LINES: [&[f32]; 5] = [
    &[0.75],
    &[11. / 12., 0.4],
    &[0.5],
    &[5. / 6., 0.75, 1. / 3.],
    &[2. / 3.],
];
/// How many skeleton messages stand in for a history on its way (`HistorySkeleton`'s).
const SKELETON_MESSAGES: usize = 8;

/// A history on its way (`HistorySkeleton`): messages shaped like a row, their author's picture,
/// name, and a line or three, filling the list from its top or its bottom as the history will.
fn history_skeleton(from_top: bool) -> AnyElement {
    let line = rems(0.875);
    waiting::loading("history-loading")
        .absolute()
        .inset_0()
        .overflow_hidden()
        .gap_1()
        .px_4()
        .py_3()
        .when(!from_top, |region| region.justify_end())
        .children((0..SKELETON_MESSAGES).map(|at| {
            let name = if at % 2 == 0 { rems(7.) } else { rems(5.) };
            h_flex()
                .flex_none()
                .items_start()
                .gap_3()
                .px_2()
                .py_1p5()
                .child(waiting::skeleton().size(AVATAR).flex_none().rounded_full())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1p5()
                        .pt_0p5()
                        .child(waiting::skeleton().h(line).w(name))
                        .children(
                            SKELETON_LINES[at % SKELETON_LINES.len()]
                                .iter()
                                .map(|width| waiting::skeleton().h(line).w(relative(*width))),
                        ),
                )
        }))
        .into_any_element()
}

/// A channel on its way (`ChannelSkeleton`): its header, then its history.
pub(crate) fn channel_skeleton(window: &Window, cx: &App) -> AnyElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .child(
            h_flex()
                .flex_none()
                .h(crate::home::head_height(window))
                .gap_2()
                .px_4()
                .border_b_1()
                .border_color(cx.tokens().line)
                .child(waiting::skeleton().size(px(16.)).rounded(px(4.)))
                .child(waiting::skeleton().h(px(16.)).w(px(144.))),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(history_skeleton(false)),
        )
        .into_any_element()
}

impl Conversation {
    /// What stands where a conversation's messages would be while it has none: that a thread has
    /// no replies, or that the channel begins here.
    fn nothing_said(&self, cx: &App) -> Option<AnyElement> {
        let store = self.sync.store();
        let channel = store.channel(self.channel)?;
        let empty = store
            .messages(self.channel)
            .is_some_and(|window| window.ids.is_empty() && !window.has_older);
        empty.then(|| match channel.parent_channel {
            Some(_) => div()
                .px_4()
                .py_3()
                .text_sm()
                .text_color(cx.tokens().ink_faint)
                .child(tr::threads::no_replies())
                .into_any_element(),
            None => div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .pb(LIST_ENDS)
                .child(channel_start(cx))
                .into_any_element(),
        })
    }
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.close_departing(window, cx);
        // The scrollbar draws the list again after each move it makes.
        if self.steered_by_bar.take() {
            self.steered(cx);
        }
        if !self.measure(window) {
            // Nothing is grouped until the list has been laid out once.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        #[cfg(calls)]
        let video = crate::players::full_screen_shown(window, cx);
        #[cfg(not(calls))]
        let video = false;
        let covered = video || embed::full_screen_shown(window, cx);
        self.uncovered |= std::mem::replace(&mut self.under_full_screen, covered) && !covered;
        // What is on screen changes with every change drawn.
        self.note_seen_soon(window, cx);
        let entity = cx.entity();
        self.hearing.begin();
        if !window.is_a11y_active() {
            self.hearing.stop_telling();
        } else if !self.tell_more() {
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        let messages = self.text.scaled(
            list(self.list.clone(), {
                let entity = entity.clone();
                move |at, _, cx| entity.read(cx).row(at, cx)
            })
            .unseen_items(
                {
                    let entity = entity.clone();
                    let behind = Cell::new(false);
                    move |at, cx| {
                        let (rows, whole) = entity.read(cx).unseen_row(at);
                        // What this frame had no time to read, the next goes on with.
                        if !whole && !behind.replace(true) {
                            let entity = entity.clone();
                            cx.defer(move |cx| entity.update(cx, |_, cx| cx.notify()));
                        }
                        rows
                    }
                },
                move |at, action, window, cx| {
                    entity.update(cx, |conversation, cx| {
                        conversation.reach_row(at, action == AccessibleAction::Focus, window, cx)
                    })
                },
            )
            .flex_1()
            .size_full(),
        );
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
                    .test_support()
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
                    .role(Role::ScrollView)
                    // Said as focus comes into the list, and not again from one row to another.
                    .aria_label(tr::heard::messages())
                    .aria_description(tr::heard::moving())
                    .on_key_down(
                        cx.listener(|conversation, event: &KeyDownEvent, window, cx| {
                            conversation.rows_key_down(event, window, cx)
                        }),
                    )
                    .on_a11y_action(AccessibleAction::ScrollUp, {
                        let this = self.this.clone();
                        move |_, window, cx| {
                            let _ = this.update(cx, |conversation, cx| {
                                conversation.scroll_page(Heading::Older, window, cx)
                            });
                        }
                    })
                    .on_a11y_action(AccessibleAction::ScrollDown, {
                        let this = self.this.clone();
                        move |_, window, cx| {
                            let _ = this.update(cx, |conversation, cx| {
                                conversation.scroll_page(Heading::Newer, window, cx)
                            });
                        }
                    })
                    // Seen before the list takes it: which way the reader's wheel moved them.
                    .on_scroll(
                        cx.listener(|conversation, event: &ScrollEvent, window, cx| {
                            conversation.steered(cx);
                            let dragged = event.source == ScrollSource::Touch
                                && event.touch_phase == TouchPhase::Started;
                            if dragged && cx.platform_info().os == OperatingSystem::Ios {
                                crate::soft_keyboard::dismiss(window, cx);
                            }
                            let moved = event.delta.pixel_delta(px(20.)).y;
                            if moved != px(0.) {
                                conversation.heading = Some(if moved > px(0.) {
                                    Heading::Older
                                } else {
                                    Heading::Newer
                                });
                            }
                        }),
                    )
                    // Until the history is first read a skeleton stands in for all of it, the
                    // head too (`MessageList`); with no reply to draw it above, the head stands
                    // alone over the note.
                    .when(self.ids.is_empty(), |list| {
                        if self.sync.store().messages(self.channel).is_none() {
                            return list.child(history_skeleton(self.from_top));
                        }
                        list.child(
                            v_flex()
                                .w_full()
                                .children(self.head_row(cx))
                                .children(self.nothing_said(cx)),
                        )
                    })
                    .children(self.scroll_watch.before_list(&self.list))
                    .child(messages)
                    .children(
                        self.scroll_watch
                            .after_list(&self.list, &self.ids, cx.entity_id()),
                    )
                    .child(Scrollbar::vertical(&SteeredList {
                        list: self.list.clone(),
                        steered: self.steered_by_bar.clone(),
                        watch: self.scroll_watch.clone(),
                    }))
                    .children(self.loading_edge(Heading::Older, cx))
                    .children(self.loading_edge(Heading::Newer, cx))
                    .when(self.offers_jump(), |list| list.child(self.jump_pill(cx)))
                    // Toasts drop in over the top of a channel's messages (`Toasts` in
                    // `ChannelScreen`); a thread beside it leaves them to the channel.
                    .when(self.head.is_none(), |list| {
                        list.child(gpui_kit::component::notification::ToastRegion::new())
                    })
                    .children(self.scroll_watch.panel(cx)),
            )
            // With no message to draw them under, unsent messages are drawn under the list.
            .when(self.ids.is_empty(), |conversation| {
                conversation.children(self.unsent_rows(cx).map(|rows| self.text.scaled(rows)))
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
