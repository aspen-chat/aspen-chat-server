//! A signed-in deployment: the caller's communities down the side (`rail`), the channels of the
//! one chosen (`channels`) in a pane the reader sizes (`pane`), and the channel open beside them.
//! The rail's first entry shows the caller's DMs in place of a community's channels (`dms`).
//! A thread opened from the conversation shows in a panel beside it ([`ThreadPanel`]), until it
//! is closed or another channel opens.
//!
//! The account's home is one deployment of several it may use (`deployments.md`): it signs in to
//! the others it names ([`Deployments`]), whose communities stand on the same rail, and choosing
//! one shows that deployment in place of the home (`sync`), until the home or a community of
//! another is chosen. What belongs to the account (its profile, Settings, and signing out) acts
//! on the home whichever deployment is shown (`home_sync`).

mod abroad;
mod accounts;
mod carried;
mod channels;
mod dms;
mod drawer_swipe;
mod foreign;
mod going;
mod header;
pub(crate) mod marks;
mod members;
mod pane;
mod rail;
mod room;
pub(crate) mod rows;
mod telling;
mod user_bar;

use crate::admin::Dashboard;
use crate::contained::{self, Boundary, Kept};
use crate::conversation::{Conversation, LeftLinked, OpenThread};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::joining::{JoinForm, bootstrapped, empty_home};
use crate::manage::add::Opened;
use crate::media::{Arrived, Media};
use crate::named_menu::NamedContextMenu as _;
use crate::navigate::Navigate;
use crate::personal::{Page, Personal};
use crate::plugin_channel::{PluginChannel, PluginChannelEvent, plugin_channel};
use crate::theme::ActiveTokens as _;
use crate::threads::{CloseThread, ThreadPanel};
pub(crate) use abroad::{Source, Sources};
use abroad::{everywhere, sources_of};
pub(crate) use accounts::{AccountSummary, acting_as, switcher};
use aspen_client_core::admin::AdminTab;
use aspen_client_core::channel_list::landing_channel;
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::deployments::{Deployments, DeploymentsOptions, DeploymentsSubscription};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, Spawn, Storage};
use aspen_client_core::notify_rules::is_dm;
use aspen_client_core::preferences::{
    ADMIN_RAIL, CHANNEL_LIST, LANGUAGE, MEMBER_LIST, MOTION_SPEED, THREAD_PANEL,
};
use aspen_client_core::route::Destination;
use aspen_client_core::store::{RecordStore, Topic};
use aspen_client_core::sync::{
    ForeignNotice, PluginNotice, PresenceWatch, Status, Sync, SyncListener, WeakSync,
};
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
pub use carried::CarriedRow;
use channels::ListState;
use futures::StreamExt;
use futures::channel::mpsc;
use going::Absent;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
pub(crate) use header::head_height;
use pane::{Edge, EdgeDrag, Pane};
use rail::RailState;
use std::cell::Cell;
use std::rc::Rc;

/// What a sync told, carried to the window's thread. A sync tells its listener while it writes
/// the store, when no view may be updated, so each note waits for the window's turn. Every
/// deployment's sync tells the same notes; topics name records by ids no two deployments share,
/// and what is told of one deployment alone names the sync that told it.
enum Note {
    Changed(Vec<Topic>),
    Status(Status, WeakSync),
    /// A message arrived live, which the activity feed may take in, and which is told of
    /// (`telling`) where it `notifies`.
    Arrived {
        message: Box<Message>,
        notifies: bool,
        from: WeakSync,
    },
    /// A plugin told the user of something, live.
    PluginNotice(Box<PluginNotice>, WeakSync),
    /// What the home said of the account's other deployments.
    Foreign(ForeignNotice),
    /// One of the other deployments was signed in to, failed, or was let go of.
    Deployments,
}

/// One sync's listener: the notes, and the sync, held weakly as the sync holds its listener.
struct Notes(mpsc::UnboundedSender<Note>, WeakSync);

impl Notes {
    fn of(sync: &Sync, notes: &mpsc::UnboundedSender<Note>) -> Rc<Notes> {
        Rc::new(Notes(notes.clone(), sync.downgrade()))
    }
}

impl SyncListener for Notes {
    fn changed(&self, topics: &[Topic]) {
        let _ = self.0.unbounded_send(Note::Changed(topics.to_vec()));
    }

    fn status(&self, status: Status) {
        let _ = self.0.unbounded_send(Note::Status(status, self.1.clone()));
    }

    fn arrived(&self, message: &Message, notifies: bool) {
        let _ = self.0.unbounded_send(Note::Arrived {
            message: Box::new(message.clone()),
            notifies,
            from: self.1.clone(),
        });
    }

    fn plugin_notice(&self, notice: &PluginNotice) {
        let _ = self
            .0
            .unbounded_send(Note::PluginNotice(Box::new(notice.clone()), self.1.clone()));
    }
}

/// Where the reader is, as far as what failed to draw there is concerned ([`Home::place`]).
#[derive(Clone, PartialEq)]
struct Place {
    /// The other deployment shown, by its domain.
    deployment: Option<String>,
    /// The community whose channels the sidebar lists.
    community: Option<CommunityId>,
    destination: Option<Destination>,
    /// The screen a link opened in place of a channel, which has no destination of its own.
    screen: Option<EntityId>,
    /// The dashboard's tab.
    tab: Option<AdminTab>,
}

/// What the sidebar lists, of a [`Place`]: it fails and is drawn again by that alone, whichever
/// channel is open beside it.
#[derive(Clone, PartialEq)]
enum Listed {
    /// A community's channels, or a deployment's DMs where no community is named.
    Channels(Option<String>, Option<CommunityId>),
    Activity,
    Saved,
    Admin,
}

impl Place {
    fn sidebar(&self) -> Listed {
        match &self.destination {
            Some(Destination::Activity) => Listed::Activity,
            Some(Destination::Saved) => Listed::Saved,
            Some(Destination::Admin(_)) => Listed::Admin,
            _ => Listed::Channels(self.deployment.clone(), self.community),
        }
    }
}

/// Where [`Home`] keeps whether its screen, or its sidebar, failed to draw.
const SCREEN: Kept<Home, Place> = Kept {
    what: "the screen beside the sidebar",
    of: |home| &mut home.screen_boundary,
};
const SIDEBAR: Kept<Home, Listed> = Kept {
    what: "the sidebar",
    of: |home| &mut home.sidebar_boundary,
};

pub struct Home {
    /// The deployment shown: the home's sync, or another deployment's while one of its
    /// communities is shown.
    sync: Sync,
    /// The account's home, which account-wide things act on.
    home_sync: Sync,
    /// The domain of the deployment shown; `None` while it is the home.
    shown: Option<String>,
    deployments: Deployments<Sync>,
    _deployments: DeploymentsSubscription<Sync>,
    /// The window's accounts, which the switcher and Settings act on.
    accounts: crate::root::AccountsHandle,
    /// Whether this account is the one the window shows ([`Home::set_front`]).
    in_front: Rc<Cell<bool>>,
    /// Every deployment the account is signed in to, the home first.
    sources: Sources,
    /// The syncs of `sources`.
    everywhere: crate::activity::Syncs,
    io: Io,
    /// What the caller wrote in each channel's box and did not send, kept on this device.
    drafts: Drafts,
    /// The community shown; `None` before the bootstrap names any, or when the caller belongs
    /// to none.
    community: Option<CommunityId>,
    /// Whether the DMs are shown in place of `community`'s channels.
    dms: bool,
    /// The channel open: its header shows, and a text channel's or a DM's conversation beneath
    /// it.
    channel: Option<ChannelId>,
    conversation: Option<Entity<Conversation>>,
    /// The plugin's view of the open channel, when it is of a plugin's kind, and the subscription
    /// to what its page asks.
    plugin: Option<(Entity<PluginChannel>, Subscription)>,
    /// The thread open beside the conversation, and what it and the conversation ask.
    thread: Option<Entity<ThreadPanel>>,
    /// The thread panel's width.
    thread_pane: Pane,
    /// The member list's pane, drawn while `members_open` where it stands beside the channel
    /// ([`room`]), and its width.
    members: Option<Entity<crate::members::MemberList>>,
    members_open: bool,
    members_pane: Pane,
    /// The member list in the drawer over the channel on a smaller window, while it is open.
    members_drawer: Option<Entity<crate::members::MemberList>>,
    drawer_swipe: drawer_swipe::DrawerSwipe,
    /// The activity feed or the saved messages, shown in place of the channels and the
    /// conversation while open.
    personal: Option<Entity<Personal>>,
    /// The page `personal` shows.
    personal_page: Page,
    /// The open channel's pins, listed by the header's pin control.
    pins: Entity<crate::pins::Pins>,
    _conversation_events: Vec<Subscription>,
    _thread_events: Option<Subscription>,
    /// Opens a link to the app where it leads ([`Home::go`]).
    navigate: Navigate,
    /// Where a link leads while what it names is read.
    going: Option<Destination>,
    /// Reading the channel `going` names, which the store lacks.
    reading: Option<(ChannelId, Task<()>)>,
    /// Reading, for a moderator of the deployment, the community `going` names, which they are
    /// not in ([`Home::reach`]).
    reading_community: Option<(CommunityId, Task<()>)>,
    /// What a link led to that is not there, said in place of a channel.
    missing: Option<Absent>,
    /// The screen `missing` is said in place of, where one was being gone to.
    missing_at: Option<Destination>,
    /// The group DM this home asked to leave: removed while open, it gives way to the DMs with
    /// none open, as `DmHeader`'s Leave goes to them, rather than to a note that it is gone. The
    /// leave's request sets it as it is sent and clears it when refused.
    leaving_dm: Rc<Cell<Option<ChannelId>>>,
    /// The screen a link opened in place of a channel: an invite's
    /// ([`crate::joining::invite::InviteScreen`]), a bot's add screen
    /// ([`crate::bots::add::BotAddScreen`]), a sign-in code's
    /// ([`crate::device_link::LinkPage`]), or another deployment's, waiting to be signed in to
    /// ([`foreign::ForeignScope`]).
    invite: Option<AnyView>,
    /// The route of the screen `invite` is; `None` for a sign-in code's, whose code is spent by
    /// being opened.
    invite_at: Option<Destination>,
    /// The join form the home shows while the caller belongs to no community.
    join: Option<Entity<JoinForm>>,
    /// The message the channel being opened opens around.
    linked: Option<MessageId>,
    /// Keeps the open channel's online count current.
    presence: Option<PresenceWatch>,
    rail: RailState,
    /// The rail's DMs entry.
    dms_focus: FocusHandle,
    /// The rail's activity entry.
    personal_focus: FocusHandle,
    /// The rail's way to the dashboard.
    admin_focus: FocusHandle,
    list: ListState,
    /// Reading the page of DMs after those listed.
    older_dms: Option<Task<()>>,
    /// Whether the last read of older DMs failed for some deployment: the list's end then reads
    /// the next page only when pressed, not again each time it is drawn in view.
    older_dms_failed: bool,
    /// The channel list's width.
    pane: Pane,
    /// Whether the screen beside the sidebar failed to draw, and whether the sidebar did.
    screen_boundary: Boundary<Place>,
    sidebar_boundary: Boundary<Listed>,
    /// Opens a channel just made from a dialog of `manage`.
    opened: Opened,
    _notes: Task<()>,
    /// Redraws the rail as its communities' pictures arrive.
    _arrivals: Subscription,
    /// Tells the sync when the window gains and loses focus ([`crate::activity`]).
    _focus: Subscription,
    /// Tells every sync whether the window is in sight ([`crate::activity::follow_sight`]).
    _sight: Subscription,
    /// The calls of the deployment shown, one of `every_call`.
    #[cfg(calls)]
    calls: Entity<crate::calls::live::Calls>,
    /// The home's calls, which Settings lists devices through.
    #[cfg(calls)]
    home_calls: Entity<crate::calls::live::Calls>,
    /// The user bar's button for Settings, which has the focus again once they close.
    settings_button: FocusHandle,
    /// Each deployment's calls, by domain (`None` for the home), made as each is first shown,
    /// with the redraw [`Home::make_calls`] subscribes.
    #[cfg(calls)]
    every_call: Vec<(
        Option<String>,
        Entity<crate::calls::live::Calls>,
        Subscription,
    )>,
    #[cfg(calls)]
    full_screen: crate::calls::full_screen::FullScreen,
    /// Whether the account's language has been shown since its preferences were first read;
    /// until then each change is checked for their arrival, which announces no key when the
    /// account has never chosen.
    language_followed: bool,
    /// DM calls' rings: the incoming call, the ringtone and dial tone, and when the next runs
    /// out.
    pub(crate) rings: crate::calls::rings::Rings,
    /// The Administration Dashboard, shown in place of the channel list and the channel while
    /// open, and the redraw each of its changes asks for.
    admin: Option<(Entity<Dashboard>, Subscription)>,
    /// The dashboard's rail of tabs' width.
    admin_pane: Pane,
    /// What is told of the messages and notices that arrive, and of each deployment's
    /// connection (`telling`).
    telling: telling::Telling,
    /// Whether what is shown since the window's root last asked was settled by the app rather than
    /// gone to by the reader ([`crate::page_address`]).
    settled: Cell<bool>,
}

impl Home {
    /// The signed-in screen of the account `client` is signed in to; `abroad` makes its
    /// clients of other deployments.
    pub fn new(
        io: Io,
        storage: Rc<dyn Storage>,
        client: Client,
        abroad: crate::saved::Abroad,
        accounts: crate::root::AccountsHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let executor = cx.foreground_executor().clone();
        let spawn: Spawn = Rc::new(move |future| executor.spawn(future).detach());
        let sync = Sync::new(
            client,
            Rc::new(io.clone()),
            Rc::new(io.clone()),
            spawn.clone(),
            storage.clone(),
        )
        .expect("a deployment signed in to has an http or https origin");
        let (sender, mut notes) = mpsc::unbounded();
        sync.listen(Notes::of(&sync, &sender));
        let foreign = sender.clone();
        sync.on_foreign(Rc::new(move |notice| {
            let _ = foreign.unbounded_send(Note::Foreign(notice));
        }));
        let deployments = {
            let (home, made_io, made_spawn) = (sync.clone(), io.clone(), spawn.clone());
            let made_sender = sender.clone();
            Deployments::new(DeploymentsOptions {
                home: sync.client().clone(),
                client: Box::new(move |domain| abroad(domain)),
                sync: Box::new(move |client| {
                    let sync = Sync::abroad(
                        client.clone(),
                        Rc::new(made_io.clone()),
                        Rc::new(made_io.clone()),
                        made_spawn.clone(),
                        &home,
                    )
                    .expect("another deployment is reached over https");
                    sync.listen(Notes::of(&sync, &made_sender));
                    sync
                }),
                sync_stopped: Box::new(|_| {}),
                runtime: Rc::new(io.clone()),
                spawn: spawn.clone(),
            })
        };
        let changed = sender.clone();
        let deployments_changed = deployments.subscribe(Rc::new(move || {
            let _ = changed.unbounded_send(Note::Deployments);
        }));
        let notes = cx.spawn_in(window, async move |home, cx| {
            while let Some(first) = notes.next().await {
                // Everything told since the window last ran is taken together.
                let mut batch = vec![first];
                while let Ok(note) = notes.try_recv() {
                    batch.push(note);
                }
                if home
                    .update_in(cx, |home, window, cx| home.noted(batch, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        sync.start();
        let starting = deployments.clone();
        spawn(Box::pin(async move { starting.start().await }));
        let in_front = Rc::new(Cell::new(false));
        let sources = sources_of(&sync, &deployments);
        let everywhere = everywhere(&sources);
        // An account behind reports no activity, so it shows as away and its phones may be woken.
        let attended: crate::activity::Syncs = {
            let (in_front, everywhere) = (in_front.clone(), everywhere.clone());
            Rc::new(move || {
                if in_front.get() {
                    everywhere()
                } else {
                    Vec::new()
                }
            })
        };
        let sight = crate::activity::follow_sight(everywhere.clone(), attended.clone(), window);
        let focus = crate::activity::follow_focus(attended, window, cx);
        Media::install(&io, cx);
        let arrivals = Media::global(cx).arrivals().clone();
        let arrivals = cx.subscribe(&arrivals, |_, _, _: &Arrived, cx| cx.notify());
        #[cfg(calls)]
        let (calls, calls_changed) = Self::make_calls(&sync, &io, window, cx);
        // Followed once it is made, for the sending guard and the tray.
        let made = cx.entity();
        cx.defer(move |cx| crate::background::follow(&made, cx));
        let home = cx.entity().downgrade();
        let opened: Opened = Rc::new(move |channel, window, cx| {
            let _ = home.update(cx, |home, cx| home.open(Some(channel), window, cx));
        });
        let home = cx.entity().downgrade();
        let navigate: Navigate = Rc::new(move |destination, window, cx| {
            let _ = home.update(cx, |home, cx| home.go(destination, window, cx));
        });
        let pins =
            cx.new(|cx| crate::pins::Pins::new(sync.clone(), io.clone(), navigate.clone(), cx));
        Home {
            sync: sync.clone(),
            home_sync: sync,
            shown: None,
            settled: Cell::new(false),
            deployments,
            _deployments: deployments_changed,
            accounts,
            in_front,
            sources,
            everywhere,
            io,
            drafts: Drafts::new(storage),
            community: None,
            dms: false,
            channel: None,
            conversation: None,
            plugin: None,
            thread: None,
            personal: None,
            personal_page: Page::Activity,
            pins,
            _conversation_events: Vec::new(),
            _thread_events: None,
            navigate,
            going: None,
            reading: None,
            reading_community: None,
            missing: None,
            missing_at: None,
            leaving_dm: Rc::default(),
            invite: None,
            invite_at: None,
            join: None,
            linked: None,
            presence: None,
            rail: RailState::default(),
            dms_focus: cx.focus_handle(),
            personal_focus: cx.focus_handle(),
            admin_focus: cx.focus_handle(),
            list: ListState::default(),
            older_dms: None,
            older_dms_failed: false,
            pane: Pane::new(CHANNEL_LIST, Edge::End, cx),
            screen_boundary: Boundary::default(),
            sidebar_boundary: Boundary::default(),
            thread_pane: Pane::new(THREAD_PANEL, Edge::Start, cx),
            members: None,
            members_open: true,
            members_pane: Pane::new(MEMBER_LIST, Edge::Start, cx),
            members_drawer: None,
            drawer_swipe: drawer_swipe::DrawerSwipe::default(),
            opened,
            _notes: notes,
            _arrivals: arrivals,
            _focus: focus,
            _sight: sight,
            #[cfg(calls)]
            calls: calls.clone(),
            #[cfg(calls)]
            home_calls: calls.clone(),
            settings_button: cx.focus_handle(),
            #[cfg(calls)]
            every_call: vec![(None, calls, calls_changed)],
            #[cfg(calls)]
            full_screen: Default::default(),
            language_followed: false,
            rings: crate::calls::rings::Rings::default(),
            admin: None,
            admin_pane: Pane::new(ADMIN_RAIL, Edge::End, cx),
            telling: telling::Telling::default(),
        }
    }

    /// The sync of every deployment the account is signed in to, the home's first, whose uploads
    /// the sending guard asks after ([`crate::background`]).
    pub(crate) fn every_sync(&self) -> Vec<Sync> {
        std::iter::once(self.home_sync.clone())
            .chain(
                self.deployments
                    .list()
                    .into_iter()
                    .filter_map(|deployment| deployment.sync),
            )
            .collect()
    }

    /// Each deployment's calls made so far, whichever the tray's menu mutes is in
    /// ([`crate::background`]).
    #[cfg(calls)]
    pub(crate) fn every_calls(&self) -> impl Iterator<Item = &Entity<crate::calls::live::Calls>> {
        self.every_call.iter().map(|(_, calls, _)| calls)
    }

    fn noted(&mut self, notes: Vec<Note>, window: &mut Window, cx: &mut Context<Self>) {
        let mut topics = Vec::new();
        let mut arrivals = Vec::new();
        let mut told = Vec::new();
        let mut deployments = false;
        let mut status = false;
        for note in notes {
            match note {
                Note::Changed(changed) => topics.extend(changed),
                Note::Status(now, from) => {
                    status = true;
                    self.follow_connection(now, &from, cx);
                }
                Note::Arrived {
                    message,
                    notifies,
                    from,
                } => {
                    if notifies {
                        told.push(telling::Told::Message(message.clone(), from.clone()));
                    }
                    arrivals.push((message, from));
                }
                Note::PluginNotice(notice, from) => told.push(telling::Told::Notice(notice, from)),
                Note::Foreign(ForeignNotice::Deployments { domain, used }) => {
                    self.deployments.follow(&domain, used);
                }
                Note::Foreign(ForeignNotice::Dm { domain, channel }) => {
                    self.read_foreign_dm(domain, channel, cx);
                }
                Note::Deployments => deployments = true,
            }
        }
        if deployments {
            self.follow_deployments(window, cx);
        }
        // The home's name among deployments, which other deployments' links name it by and
        // blocks are shared under, is read with its bootstrap.
        if deployments || status {
            self.share_deployments();
        }
        if deployments || status || self.blocks_changed(&topics) {
            self.share_blocks();
        }
        if let Some(personal) = &self.personal {
            personal.update(cx, |personal, cx| {
                for (message, from) in &arrivals {
                    if let Some(from) = from.upgrade() {
                        personal.arrived(message, &from, cx);
                    }
                }
                personal.changed(&topics, cx);
            });
        }
        self.arrive(window, cx);
        // Account preferences are the front account's.
        if self.in_front.get()
            && (!self.language_followed
                || topics.contains(&Topic::Preference(LANGUAGE.key.to_string()))
                || topics.contains(&Topic::Preference(MOTION_SPEED.key.to_string()))
                || crate::message_text::MessageText::changed(&topics))
        {
            self.language_followed = crate::language::follow_account(&self.home_sync, cx);
            crate::motion::follow_account(&self.home_sync, cx);
            crate::message_text::follow_account(&self.home_sync, cx);
        }
        self.settle(window, cx);
        if let Some(conversation) = &self.conversation {
            conversation.update(cx, |conversation, cx| conversation.changed(&topics, cx));
        }
        if let Some(thread) = &self.thread {
            thread.update(cx, |thread, cx| thread.changed(&topics, window, cx));
        }
        if let Some((plugin, _)) = &self.plugin {
            plugin.update(cx, |plugin, cx| plugin.changed(&topics, cx));
        }
        self.pins.update(cx, |pins, cx| pins.changed(&topics, cx));
        self.members_changed(&topics, cx);
        if let Some((admin, _)) = &self.admin {
            admin.update(cx, |admin, cx| admin.changed(&topics, cx));
        }
        // A volume, a device chosen, a mute for this user, or a block may have changed.
        #[cfg(calls)]
        for (_, calls, ..) in &self.every_call {
            calls.update(cx, |calls, cx| calls.preferences_changed(cx));
        }
        self.follow_rings(window, cx);
        if topics.contains(&Topic::Uploads) {
            self.tell_upload_failures(window, cx);
        }
        for told in told {
            self.tell(told, window, cx);
        }
        cx.notify();
    }

    /// Whether `topics` touch who is blocked on some deployment, or the record of someone
    /// blocked, which names who they are.
    fn blocks_changed(&self, topics: &[Topic]) -> bool {
        let users: Vec<UserId> = topics
            .iter()
            .filter_map(|topic| match topic {
                Topic::User(user) => Some(*user),
                _ => None,
            })
            .collect();
        topics.contains(&Topic::Blocks)
            || (!users.is_empty()
                && self.every_sync().iter().any(|sync| {
                    let store = sync.store();
                    users.iter().any(|user| store.blocked(*user))
                }))
    }

    /// Decides again what DM calls' rings show (`calls::rings`), as a store or a call changes
    /// and as a ring runs out: the rings of every deployment the account is signed in to, the
    /// home's first.
    pub(crate) fn follow_rings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sources: Vec<crate::calls::rings::RingSource> = (self.sources)()
            .into_iter()
            .map(|Source { domain, sync }| {
                #[cfg(calls)]
                let calls = self
                    .every_call
                    .iter()
                    .find(|(at, ..)| *at == domain)
                    .map(|(_, calls, ..)| calls.clone());
                #[cfg(calls)]
                let joined = calls.as_ref().and_then(|calls| calls.read(cx).channel());
                #[cfg(not(calls))]
                let joined = None;
                let open_dm = self.channel.filter(|_| self.dms && self.shown == domain);
                crate::calls::rings::RingSource {
                    channels: open_dm.into_iter().chain(joined).collect(),
                    domain,
                    sync,
                    #[cfg(calls)]
                    calls,
                }
            })
            .collect();
        #[cfg(calls)]
        let quiet = self.home_sync.store().do_not_disturb();
        #[cfg(calls)]
        let answered: crate::calls::rings::incoming::Answered = {
            let home = cx.entity().downgrade();
            let accounts = self.accounts.clone();
            std::rc::Rc::new(move |accepted, window, cx| {
                // Answering a ring of an account behind brings it to the front.
                if accepted.is_some() {
                    accounts.bring_forward(window, cx);
                }
                let _ = home.update(cx, |home, cx| {
                    if let Some((domain, channel)) = accepted {
                        home.show_deployment(domain.as_deref(), window, cx);
                        home.show_dm(channel, window, cx);
                        let calls = home.calls_at(domain, window, cx);
                        calls.update(cx, |calls, cx| calls.join(channel, cx));
                    }
                    home.follow_rings(window, cx);
                });
            })
        };
        // While several accounts are held, the dialog says which account is rung.
        #[cfg(calls)]
        let account = cx
            .try_global::<crate::root::ActingAs>()
            .is_some_and(|several| several.0)
            .then(|| {
                self.home_sync
                    .store()
                    .me()
                    .map(|me| aspen_client_core::identity::shown_name(me).to_owned())
            })
            .flatten();
        let ringing = crate::calls::rings::Ringing {
            sources: &sources,
            #[cfg(calls)]
            quiet,
            #[cfg(calls)]
            sounds: self.home_calls.clone(),
            #[cfg(calls)]
            answered,
            #[cfg(calls)]
            account,
            #[cfg(calls)]
            account_key: self.accounts.account().to_owned(),
            #[cfg(calls)]
            notifications: crate::notify::shows(&self.home_sync),
        };
        self.rings.follow(ringing, window, cx);
    }

    /// Keeps what is shown among what the caller holds: the first community when the one shown
    /// is gone or none was chosen, and where it lands when the open channel is gone from it. Among
    /// the DMs, a DM removed while open says it is gone in its place, as the TypeScript client's
    /// `ChannelScreen` does, unless it is the group this home left, which leaves none open.
    /// Where a link led stays while it is read, or while it says it is not there.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.going.is_some()
            || self.missing.is_some()
            || self.invite.is_some()
            || self.personal.is_some()
        {
            return;
        }
        let removed = self
            .channel
            .filter(|channel| self.dms && self.sync.store().channel_removed(*channel));
        if let Some(removed) = removed {
            if self.leaving_dm.get() == Some(removed) {
                self.leaving_dm.set(None);
            } else {
                self.show_missing(Absent::Dm, window, cx);
                return;
            }
        }
        let (community, channel) = {
            let store = self.sync.store();
            // A community a moderator of the deployment opened without being in it stays open
            // while they moderate and it is held.
            let community = self
                .community
                .filter(|id| {
                    store.is_member(*id) || (store.moderator() && store.community(*id).is_some())
                })
                .or_else(|| store.communities().first().map(|community| community.id));
            let channel = if self.dms {
                self.channel
                    .filter(|channel| store.channel(*channel).is_some_and(is_dm))
            } else {
                let open = self.channel.filter(|channel| {
                    store
                        .channel(*channel)
                        .is_some_and(|held| held.community.is_some() && held.community == community)
                });
                open.or_else(|| community.and_then(|c| landing_in(&store, c, window)))
            };
            (community, channel)
        };
        if self.community != community || self.channel != channel {
            self.settled.set(true);
        }
        self.community = community;
        self.open(channel, window, cx);
    }

    fn choose_community(
        &mut self,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let closed = self.close_admin();
        if self.community == Some(community)
            && !self.dms
            && self.missing.is_none()
            && self.invite.is_none()
            && self.personal.is_none()
            && !closed
        {
            return;
        }
        self.personal = None;
        self.dms = false;
        self.community = Some(community);
        let channel = landing_in(&self.sync.store(), community, window);
        self.open(channel, window, cx);
        cx.notify();
    }

    /// Opens `channel`: its header, and beneath it a text channel's or a DM's conversation, a
    /// plugin's view of a channel of its kind, or a voice channel's screen (drawn as the window
    /// renders).
    fn open(&mut self, channel: Option<ChannelId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.personal.take().is_some() {
            cx.notify();
        }
        self.going = None;
        self.reading = None;
        if self.missing.take().is_some() | self.invite.take().is_some() {
            cx.notify();
        }
        if self.channel == channel {
            return;
        }
        self.channel = channel;
        let text = channel.filter(|channel| {
            self.sync.store().channel(*channel).is_some_and(|held| {
                matches!(
                    held.ty,
                    ChannelType::Text | ChannelType::Dm | ChannelType::GroupDm
                )
            })
        });
        self.conversation = text.map(|channel| {
            let sync = self.sync.clone();
            let (io, drafts) = (self.io.clone(), self.drafts.clone());
            let (deployments, navigate, linked) =
                (self.deployments.clone(), self.navigate.clone(), self.linked);
            cx.new(|cx| {
                Conversation::new(
                    sync,
                    io,
                    drafts,
                    deployments,
                    navigate,
                    channel,
                    linked,
                    window,
                    cx,
                )
            })
        });
        self._conversation_events = match &self.conversation {
            Some(conversation) => vec![
                cx.subscribe_in(
                    conversation,
                    window,
                    |home, _, OpenThread(starter), window, cx| {
                        home.open_thread(*starter, window, cx)
                    },
                ),
                // The page's address follows (`Root::follow_address`, as the window draws).
                cx.subscribe(conversation, |_, _, _: &LeftLinked, cx| cx.notify()),
            ],
            None => Vec::new(),
        };
        let plugin = channel.filter(|channel| {
            self.sync
                .store()
                .channel(*channel)
                .is_some_and(|held| held.ty == ChannelType::Plugin)
        });
        self.plugin = plugin.map(|channel| {
            let view = plugin_channel(self.sync.clone(), channel, cx);
            let asked = cx.subscribe_in(&view, window, |home, _, event, window, cx| match event {
                PluginChannelEvent::Open {
                    channel,
                    community,
                    message,
                } => home.go(
                    Destination::Channel {
                        community: *community,
                        channel: *channel,
                        message: *message,
                        thread: None,
                    },
                    window,
                    cx,
                ),
            });
            (view, asked)
        });
        self.close_thread(cx);
        self.presence = channel.map(|channel| self.sync.watch_channel_presence(channel));
        #[cfg(calls)]
        {
            let stage = self.stage();
            self.calls
                .update(cx, |calls, cx| calls.show_stage(stage, cx));
        }
        self.follow_rings(window, cx);
        cx.notify();
    }

    /// The open channel, when it shows a call: a voice channel's screen, or a DM's call above
    /// its messages.
    #[cfg(calls)]
    fn stage(&self) -> Option<ChannelId> {
        self.channel.filter(|channel| {
            self.sync
                .store()
                .channel(*channel)
                .is_some_and(|held| match held.ty {
                    ChannelType::Voice | ChannelType::Dm | ChannelType::GroupDm => true,
                    ChannelType::Text
                    | ChannelType::Thread
                    | ChannelType::Plugin
                    | ChannelType::Unrecognized => false,
                })
        })
    }

    /// The open channel, when it is a voice channel.
    fn voice_channel(&self) -> Option<ChannelId> {
        self.channel.filter(|channel| {
            self.sync
                .store()
                .channel(*channel)
                .is_some_and(|held| held.ty == ChannelType::Voice)
        })
    }

    /// Opens `channel` where it is: among its community's channels, or among the DMs, as the
    /// call bar's place does.
    #[cfg(calls)]
    fn open_channel(&mut self, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let community = self
            .sync
            .store()
            .channel(channel)
            .and_then(|held| held.community);
        self.close_admin();
        self.dms = community.is_none();
        if community.is_some() {
            self.community = community;
        }
        self.open(Some(channel), window, cx);
        cx.notify();
    }

    /// Opens a channel pressed in the list; a voice channel's call is joined too, unless the
    /// caller is in it or joining it already.
    fn press_channel(&mut self, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_admin();
        self.open(Some(channel), window, cx);
        #[cfg(calls)]
        if self.voice_channel() == Some(channel) && crate::calls::may_join(&self.sync, channel) {
            self.calls.update(cx, |calls, cx| calls.join(channel, cx));
        }
    }

    /// Opens voice channel `channel` and joins its call, muted first if `muted`, as its menu's
    /// Join the call and Join muted do.
    #[cfg(calls)]
    pub(crate) fn join_call(
        &mut self,
        channel: ChannelId,
        muted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open(Some(channel), window, cx);
        self.calls.update(cx, |calls, cx| {
            calls.join(channel, cx);
            if muted {
                calls.set_muted(true);
            }
        });
    }

    /// Shows the caller's DM `dm` among the DMs of its deployment, as a profile card's Message
    /// does.
    pub(crate) fn show_dm(&mut self, dm: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        self.show_holder(dm, window, cx);
        self.close_admin();
        self.dms = true;
        self.open(Some(dm), window, cx);
        cx.notify();
    }

    /// Shows `channel`'s community and opens `channel` in it, as choosing the channel in the
    /// channel list does; `false` when it is not a channel of a community the caller holds.
    #[cfg(feature = "automation")]
    pub(crate) fn open_community_channel(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let community = self
            .sync
            .store()
            .channel(channel)
            .and_then(|held| held.community);
        let Some(community) = community else {
            return false;
        };
        self.choose_community(community, window, cx);
        self.open(Some(channel), window, cx);
        true
    }

    /// The open conversation's message box; `None` while none is open yet.
    pub(crate) fn message_box(&self, cx: &App) -> Option<Entity<crate::composer::Composer>> {
        let conversation = self.conversation.as_ref()?;
        Some(conversation.read(cx).composer().1.clone())
    }

    #[cfg(feature = "automation")]
    pub(crate) fn conversation(&self) -> Option<&Entity<Conversation>> {
        self.conversation.as_ref()
    }

    /// Shows the caller's DM `dm` and joins its call: a person's menu's Call.
    #[cfg(calls)]
    pub(crate) fn call_dm(&mut self, dm: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        self.show_dm(dm, window, cx);
        self.calls.update(cx, |calls, cx| calls.join(dm, cx));
    }

    /// The box shown writing into `channel`, the conversation's or the open thread's, where the
    /// caller may post: where a person's menu's Mention writes their tag.
    pub(crate) fn composer_in(
        &self,
        channel: ChannelId,
        cx: &App,
    ) -> Option<Entity<crate::composer::Composer>> {
        let thread = self
            .thread
            .as_ref()
            .and_then(|thread| thread.read(cx).conversation().cloned());
        let composer = self
            .conversation
            .iter()
            .chain(thread.as_ref())
            .map(|conversation| conversation.read(cx).composer())
            .find(|(shown, _)| *shown == channel)
            .map(|(_, composer)| composer.clone())?;
        composer
            .read(cx)
            .may_post(&self.sync.store())
            .then_some(composer)
    }

    /// Opens the thread `starter` starts, or the box that starts one, beside the conversation.
    fn open_thread(&mut self, starter: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(conversation), Some(channel)) = (self.conversation.clone(), self.channel) else {
            return;
        };
        if self
            .thread
            .as_ref()
            .is_some_and(|thread| thread.read(cx).starter() == starter)
        {
            return;
        }
        let (sync, io, drafts) = (self.sync.clone(), self.io.clone(), self.drafts.clone());
        let (deployments, navigate) = (self.deployments.clone(), self.navigate.clone());
        let thread = cx.new(|cx| {
            ThreadPanel::new(
                sync,
                io,
                drafts,
                deployments,
                navigate,
                &conversation,
                channel,
                starter,
                window,
                cx,
            )
        });
        self._thread_events = Some(cx.subscribe_in(
            &thread,
            window,
            move |home, _, _: &CloseThread, window, cx| {
                home.close_thread(cx);
                if let Some(conversation) = home.conversation.clone() {
                    conversation.update(cx, |conversation, cx| {
                        conversation.come_back_to(starter, window, cx)
                    });
                }
            },
        ));
        self.thread = Some(thread);
        cx.notify();
    }

    /// Opens the Administration Dashboard at `tab`, or at the tab it shows already, in place of
    /// the channel list and the channel. The dashboard is the home's, so the home is shown first,
    /// and the communities and channels the dashboard leads to are the home's.
    pub(crate) fn open_admin(
        &mut self,
        tab: Option<AdminTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.admin {
            Some((admin, _)) => {
                if let Some(tab) = tab {
                    admin.update(cx, |admin, cx| admin.choose(tab, cx));
                }
            }
            None => {
                self.show_deployment(None, window, cx);
                let (sync, io, navigate) = (
                    self.home_sync.clone(),
                    self.io.clone(),
                    self.navigate.clone(),
                );
                let admin = cx.new(|cx| Dashboard::new(sync, io, navigate, tab, window, cx));
                let redraw = cx.observe(&admin, |_, _, cx| cx.notify());
                self.admin = Some((admin, redraw));
            }
        }
        cx.notify();
    }

    /// Closes the dashboard, which a move to a community, a channel, or the DMs does; whether
    /// it was open.
    fn close_admin(&mut self) -> bool {
        self.admin.take().is_some()
    }

    fn close_thread(&mut self, cx: &mut Context<Self>) {
        if self.thread.take().is_some() {
            self._thread_events = None;
            cx.notify();
        }
    }

    /// The sync's state, when it is not simply live, dropping into place as it appears.
    fn status_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = match self.sync.status() {
            Status::Live | Status::Stopped => return None,
            Status::Bootstrapping => tr::sync_status::bootstrapping(),
            Status::Connecting => tr::sync_status::connecting(),
            Status::Reconnecting => tr::sync_status::reconnecting(),
            Status::Resyncing => tr::sync_status::resyncing(),
            Status::Failed => match self.sync.last_error() {
                Some(error) => failure_text(&error, self.sync.client().base_url()),
                None => tr::sync_status::reconnecting(),
            },
        };
        let failed = self.sync.status() == Status::Failed;
        let line = h_flex()
            .px_3()
            .py_1()
            .gap_2()
            .text_sm()
            .bg(cx.theme().muted)
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .when(failed, |line| {
                line.child(
                    Button::new("sync-retry")
                        .outline()
                        .compact()
                        .label(tr::saved_sign_ins::try_again())
                        .on_click(cx.listener(|home, _, _, cx| {
                            home.sync.start();
                            cx.notify();
                        })),
                )
            });
        Some(
            crate::motion::appear(
                "sync-status-appearing",
                crate::motion::Appear::Drop,
                line,
                cx,
            )
            .into_any_element(),
        )
    }
}

impl Home {
    /// Whether the community open has a channel it opens at.
    fn lands(&self) -> bool {
        self.community
            .is_some_and(|community| landing(&self.sync.store(), community).is_some())
    }

    /// Whether the caller, their first read answered, belongs to no community.
    fn belongs_nowhere(&self) -> bool {
        bootstrapped(&self.sync) && self.sync.store().communities().is_empty()
    }

    /// What fills the window beside the rail and the sidebar: a channel or DM under its header, or
    /// the screen in its place. `bar_below` is the call bar of a call that is the screen's.
    fn main_screen(
        &mut self,
        bar_below: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = v_flex().size_full().min_h_0();
        if let Some(admin) = self.admin.as_ref().map(|(admin, _)| admin.clone()) {
            let content = admin.update(cx, |admin, cx| admin.content(window, cx));
            return column
                .children(self.status_line(cx))
                .child(content)
                .into_any_element();
        }
        let header = match self.channel {
            _ if self.personal.is_some() => None,
            Some(channel) if self.dms => self.dm_header(channel, window, cx),
            _ => self.channel_header(window, cx),
        };
        let main = match (&self.conversation, &self.missing, &self.invite) {
            _ if let Some(personal) = &self.personal => personal.clone().into_any_element(),
            (_, _, Some(invite)) => invite.clone().into_any_element(),
            (_, Some(absent), None) => self.missing_screen(&absent.clone(), cx),
            (Some(conversation), None, None) => {
                let call = self.channel.filter(|_| self.dms).and_then(|channel| {
                    crate::calls::screen::dm_call(
                        &self.sync,
                        channel,
                        #[cfg(calls)]
                        &self.calls,
                        bar_below,
                        window,
                        cx,
                    )
                });
                // Above a DM, the plugins that read DMs (`DmPluginNotice`).
                let notice = self
                    .channel
                    .filter(|_| self.dms)
                    .filter(|channel| self.sync.store().channel(*channel).is_some_and(is_dm))
                    .and_then(|_| crate::plugins::drawn::dm_notice(&self.sync.store(), cx));
                if call.is_none() && notice.is_none() {
                    conversation.clone().into_any_element()
                } else {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .children(call)
                        .children(notice)
                        .child(conversation.clone())
                        .into_any_element()
                }
            }
            (None, None, None) if self.dms => self.dms_index(cx),
            (None, None, None) if self.belongs_nowhere() => {
                let join = self.join_form(window, cx);
                let hatches = self.shown.is_none().then(|| self.escape_hatches());
                empty_home(&self.sync, &self.navigate, &join, hatches, cx)
            }
            (None, None, None) => match (&self.plugin, self.voice_channel()) {
                (Some((plugin, _)), _) => plugin.clone().into_any_element(),
                (None, Some(channel)) => crate::calls::screen::screen(
                    &self.sync,
                    channel,
                    #[cfg(calls)]
                    &self.calls,
                    bar_below,
                    window,
                    cx,
                ),
                // The server, or what a link leads to, is still being read.
                (None, None) if self.going.is_some() || !bootstrapped(&self.sync) => {
                    crate::conversation::channel_skeleton(window, cx)
                }
                (None, None) => div().flex_1().into_any_element(),
            },
        };
        column
            .children(header)
            .children(self.status_line(cx))
            .child(main)
            .into_any_element()
    }

    /// The sidebar's own content: its title over the channels, the DMs, or another screen's tabs,
    /// the call bar, and the user, with the edge it is resized by where `resizes`. Where it stands
    /// `above` the screen its tabs are of, it is its title and the tabs alone.
    fn sidebar(
        &mut self,
        call_bar: Option<AnyElement>,
        resizes: bool,
        above: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (header, list) =
            if let Some(admin) = self.admin.as_ref().map(|(admin, _)| admin.clone()) {
                let rail = admin.update(cx, |admin, cx| admin.rail(above, window, cx));
                (div().into_any_element(), rail)
            } else if let Some(personal) = self.personal.clone() {
                (
                    crate::personal::heading(self.personal_page, window, cx),
                    personal.update(cx, |personal, cx| personal.rail(above, window, cx)),
                )
            } else if self.dms {
                (self.dms_header(window, cx), self.dms_list(window, cx))
            } else {
                (
                    self.sidebar_header(window, cx),
                    self.channel_list(window, cx),
                )
            };
        let edge = resizes.then(|| {
            if self.admin.is_some() {
                self.admin_pane.edge(
                    tr::admin::tabs(),
                    &self.home_sync,
                    |home: &mut Home| &mut home.admin_pane,
                    window,
                    cx,
                )
            } else {
                self.pane.edge(
                    tr::layout::channel_list(),
                    &self.sync,
                    |home: &mut Home| &mut home.pane,
                    window,
                    cx,
                )
            }
        });
        if above {
            return v_flex()
                .w_full()
                .child(header)
                .child(list)
                .into_any_element();
        }
        v_flex()
            .size_full()
            .child(header)
            .child(list)
            .children(call_bar)
            .child(self.footer(window, cx))
            .children(edge)
            .into_any_element()
    }

    /// Where the reader is, for a screen that failed to draw: it stays failed until they go
    /// elsewhere or ask for it again.
    fn place(&self, cx: &App) -> Place {
        let destination = match self.shown_destination(cx) {
            Some(Destination::Channel {
                community, channel, ..
            }) => Some(Destination::Channel {
                community,
                channel,
                message: None,
                thread: self
                    .thread
                    .as_ref()
                    .and_then(|thread| thread.read(cx).thread()),
            }),
            destination => destination,
        };
        Place {
            deployment: self.shown.clone(),
            community: self.community.filter(|_| !self.dms),
            destination,
            screen: self.invite.as_ref().map(|invite| invite.entity_id()),
            tab: self
                .admin
                .as_ref()
                .and_then(|(admin, _)| admin.read(cx).shown_tab()),
        }
    }

    /// What shows in place of what `kept` says failed: a way to try again, and the way home.
    fn route_error<P: PartialEq + 'static>(
        kept: Kept<Home, P>,
        cx: &Context<Self>,
    ) -> impl Fn(&App) -> AnyElement + 'static + use<P> {
        let again = crate::route_error::again(cx.weak_entity(), kept);
        let home = Self::going_to(Destination::Home, cx);
        move |cx| crate::route_error::route_error(again.clone(), home.clone(), cx)
    }

    /// The empty home's join form, made the first time it shows and kept while it does.
    fn join_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<JoinForm> {
        if let Some(join) = &self.join {
            return join.clone();
        }
        let (sync, navigate) = (self.sync.clone(), self.navigate.clone());
        // Another deployment's registration invite opens the add-a-server form in a dialog of
        // its own, where the home takes part in federation.
        let home = cx.weak_entity();
        let other_server: crate::servers::OtherServer = Rc::new(move |prefill, window, cx| {
            let servers = home.update(cx, |home, cx| home.servers(cx)).ok().flatten();
            let taken = servers.is_some();
            if let Some(servers) = servers {
                crate::servers::open_other_server(servers, Some(prefill), window, cx);
            }
            taken
        });
        let join = cx.new(|cx| JoinForm::new(sync, navigate, false, other_server, window, cx));
        self.join = Some(join.clone());
        join
    }
}

/// Where `community` opens on a window wide enough for a list and a channel side by side
/// ([`landing_channel`]); on a narrower one, at its index, which is its channel list
/// (`CommunityIndex`).
fn landing_in(store: &RecordStore, community: CommunityId, window: &Window) -> Option<ChannelId> {
    if crate::layout::medium_window(window) {
        landing(store, community)
    } else {
        None
    }
}

/// Where `community` opens ([`landing_channel`]).
pub(crate) fn landing(store: &RecordStore, community: CommunityId) -> Option<ChannelId> {
    let channels = store.channels(community);
    landing_channel(store.community(community), &channels).map(|channel| channel.id)
}

/// `row` with `menu` opening on a right click and on Shift+F10 from within it. The menu is held
/// by a wrapper of its own because a context menu needs the element it wraps to be styleable,
/// which a row registered for UI queries (`test_support`) no longer is. `id` is the row's, and
/// `name` the menu's.
fn with_menu(
    id: String,
    name: String,
    row: impl IntoElement,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    div()
        .id(ElementId::Name(format!("{id}-menu").into()))
        .child(row)
        .named_context_menu(name, menu)
        .into_any_element()
}

impl Home {
    /// Signing out and deleting the account, beneath the empty home, for someone signed in to
    /// the wrong account or with nothing to join, who need not find Settings for either.
    fn escape_hatches(&self) -> AnyElement {
        let accounts = self.accounts.clone();
        let (client, io, held) = (
            self.home_sync.client().clone(),
            self.io.clone(),
            self.accounts.clone(),
        );
        h_flex()
            .mt_6()
            .gap_2()
            .flex_wrap()
            .justify_center()
            .child(
                Button::new("empty-sign-out")
                    .outline()
                    .danger()
                    .icon(Icon::SignOut.sized(16.))
                    .label(tr::sign_out())
                    .on_click(move |_, window, cx| {
                        accounts.sign_out(accounts.account(), window, cx)
                    }),
            )
            .child(
                Button::new("empty-delete-account")
                    .outline()
                    .danger()
                    .label(tr::security::delete_account())
                    .on_click(move |_, window, cx| {
                        crate::security::delete::confirm(
                            &client,
                            &io,
                            Some(&held),
                            true,
                            window,
                            cx,
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let rail = self.rail(window, cx);
        if !self.belongs_nowhere() {
            self.join = None;
        }
        // The call bar and the full-screen picture are of the user's call, wherever it is.
        #[cfg(calls)]
        let in_call = self.call_in_progress(cx).and_then(|(domain, calls)| {
            let sync = self.sync_at(domain.as_deref())?;
            Some((domain, calls, sync))
        });
        #[cfg(calls)]
        let call_bar = in_call.as_ref().and_then(|(domain, calls, sync)| {
            let (home, domain) = (cx.entity().downgrade(), domain.clone());
            crate::calls::bar::bar(
                calls,
                sync,
                std::rc::Rc::new(move |channel, window, cx| {
                    let _ = home.update(cx, |home, cx| {
                        if home.show_deployment(domain.as_deref(), window, cx) {
                            home.open_channel(channel, window, cx);
                        }
                    });
                }),
                window,
                cx,
            )
        });
        // Another account's call shows its bar here too; following it brings that account in.
        #[cfg(calls)]
        let call_bar = call_bar.or_else(|| {
            let (calls, sync, open) = self.call_behind(cx)?;
            crate::calls::bar::bar(&calls, &sync, open, window, cx)
        });
        #[cfg(not(calls))]
        let call_bar: Option<AnyElement> = None;
        #[cfg(calls)]
        let full_screen = in_call.as_ref().and_then(|(_, calls, sync)| {
            let community = calls
                .read(cx)
                .channel()
                .and_then(|channel| sync.store().channel(channel)?.community);
            self.full_screen.render(calls, sync, community, cx)
        });
        #[cfg(not(calls))]
        let full_screen: Option<AnyElement> = None;
        // On a window too narrow for a list and a channel side by side, one of them is shown:
        // the list at a community's index or among the DMs with none open, otherwise what is
        // open, the whole width, the rail included (`useOnePane`).
        let narrow = !crate::layout::medium_window(window);
        let has_tabs = self.admin.is_some() || self.personal.is_some();
        let one_pane = narrow && !has_tabs;
        // There the dashboard's tabs and the reader's own pages' are above what they show, and
        // the user bar beneath it (`RailPage`).
        let above = narrow && has_tabs;
        // There the sidebar holding the call bar is not beside the channel open, so the bar of
        // its call, from the moment Join is pressed, shows under the call instead.
        #[cfg(calls)]
        let (call_bar, bar_below) = if one_pane
            && self
                .channel
                .is_some_and(|open| self.calls.read(cx).place() == Some(open))
        {
            (None, call_bar)
        } else {
            (call_bar, None)
        };
        #[cfg(not(calls))]
        let bar_below: Option<AnyElement> = None;
        let place = self.place(cx);
        // A screen that fails to draw takes what is beside its channel with it, and a sidebar the
        // screen beside it, as a route's error takes the place of all the route draws.
        let sidebar_failed = self.sidebar_boundary.failed_at(place.sidebar());
        let screen_failed = sidebar_failed || self.screen_boundary.failed_at(place.clone());
        // On one pane an open thread's panel is the page in its channel's place, the whole width
        // with no edge to drag (`ThreadPanel`); beside its channel it is complementary.
        let thread_alone = one_pane && self.thread.is_some() && !screen_failed;
        self.give_way(!one_pane && self.admin.is_none() && !screen_failed, window);
        let thread = self
            .thread
            .clone()
            .filter(|_| self.admin.is_none() && !screen_failed)
            .map(|thread| {
                let pane = div()
                    .id("thread-pane")
                    .aria_label(tr::threads::heading())
                    .relative()
                    .h_full()
                    .on_scroll(cx.listener(Self::swiped_channel))
                    .child(thread);
                let pane = if thread_alone {
                    pane.role(Role::Main).flex_1().min_w_0()
                } else {
                    let edge = self.thread_pane.edge(
                        tr::layout::thread_panel(),
                        &self.sync,
                        |home: &mut Home| &mut home.thread_pane,
                        window,
                        cx,
                    );
                    pane.role(Role::Complementary)
                        .w(px(self.thread_pane.drawn_width(&self.sync)))
                        .flex_none()
                        .child(edge)
                };
                // The panel slides in from the inline end as it opens (`ThreadPanel`).
                let pane = crate::motion::appear(
                    "thread-pane-appearing",
                    crate::motion::Appear::FromEnd,
                    pane,
                    cx,
                );
                contained::part(pane, SCREEN, place.clone(), cx)
            });
        let members = (!screen_failed)
            .then(|| self.members_pane(window, cx))
            .flatten()
            .map(|members| contained::part(members, SCREEN, place.clone(), cx));
        self.settle_members_drawer(window, cx);
        let at_index = self.channel.is_none()
            && self.missing.is_none()
            && self.invite.is_none()
            && (self.dms || self.community.is_some());
        let (show_list, show_main) = match (one_pane, at_index) {
            (false, _) => (true, true),
            (true, true) => (true, false),
            (true, false) => (false, true),
        };
        // The rail stays beside whatever is open but a channel (`RootLayout`), so the empty home,
        // an invite, or a missing place still reaches the DMs, the activity, and other communities.
        let show_rail = !one_pane || self.channel.is_none();
        // Widened at a community's index, the window opens where the community lands.
        if !one_pane && at_index && !self.dms && self.personal.is_none() && self.lands() {
            cx.defer_in(window, |home, window, cx| home.settle(window, cx));
        }
        let width = match &self.admin {
            Some(_) => self.admin_pane.width(&self.home_sync),
            None => self.pane.drawn_width(&self.sync),
        };
        let (call_bar, bar_beneath) = match above {
            true => (None, call_bar),
            false => (call_bar, None),
        };
        let sidebar = (show_list && !sidebar_failed).then(|| {
            contained::screen(
                self,
                SIDEBAR,
                place.sidebar(),
                |home, window, cx| home.sidebar(call_bar, show_main, above, window, cx),
                // What takes its place is the error beside it, from the next frame.
                |_| Empty.into_any_element(),
                window,
                cx,
            )
        });
        // A sidebar alone that failed has its error for the page.
        let show_main = show_main || sidebar_failed;
        let main = (show_main && !thread_alone).then(|| {
            if sidebar_failed {
                return Self::route_error(SIDEBAR, cx)(cx);
            }
            let error = Self::route_error(SCREEN, cx);
            contained::screen(
                self,
                SCREEN,
                place,
                |home, window, cx| home.main_screen(bar_below, window, cx),
                error,
                window,
                cx,
            )
        });
        let foot = (above && !sidebar_failed).then(|| {
            v_flex()
                .flex_none()
                .bg(tokens.surface_sunken)
                .children(bar_beneath)
                .child(self.footer(window, cx))
        });
        let sidebar = sidebar.map(|content| {
            v_flex()
                .id("sidebar")
                // Shown alone, the list is the window's main content (`useOnePane`).
                .role(if show_main { Role::Region } else { Role::Main })
                .aria_label(self.sidebar_title())
                .relative()
                // The dashboard's and a personal page's rail are on the sunken ground, their
                // headings and user bar too, as the TypeScript client's `RailPage` is.
                .bg(match (&self.admin, &self.personal) {
                    (Some(_), _) | (None, Some(_)) => tokens.surface_sunken,
                    (None, None) => tokens.surface_raised,
                })
                .border_color(tokens.line)
                .map(|sidebar| match (above, show_main) {
                    (true, _) => sidebar.w_full().flex_none().border_b_1(),
                    (false, true) => sidebar
                        .h_full()
                        .w(px(width))
                        .flex_none()
                        .border_e(px(1.), cx),
                    (false, false) => sidebar.h_full().flex_1().min_w_0(),
                })
                .child(content)
        });
        let main = main.map(|content| {
            v_flex()
                .id("main")
                .role(Role::Main)
                .flex_1()
                .min_w_0()
                .on_scroll(cx.listener(Self::swiped_channel))
                .map(|main| match above {
                    true => main.w_full().min_h_0(),
                    false => main.h_full(),
                })
                .child(content)
        });
        div()
            .relative()
            .flex_row_dir(cx)
            .size_full()
            .on_drag_move(cx.listener(|home, event: &DragMoveEvent<EdgeDrag>, _, cx| {
                let at = event.event.position.x;
                if home.pane.dragged(at, cx)
                    | home.admin_pane.dragged(at, cx)
                    | home.members_pane.dragged(at, cx)
                    | home.thread_pane.dragged(at, cx)
                {
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|home, _: &EdgeDrag, _, cx| {
                home.pane.dropped(&home.sync);
                home.admin_pane.dropped(&home.home_sync);
                home.members_pane.dropped(&home.sync);
                home.thread_pane.dropped(&home.sync);
                cx.notify();
            }))
            .child(crate::activity::listener(&self.everywhere))
            .child(Self::finger_listener(cx.entity()))
            .when(show_rail, |row| row.child(rail))
            .map(|row| match above {
                true => row.child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .children(sidebar)
                        .children(main)
                        .children(foot),
                ),
                false => row.children(sidebar).children(main),
            })
            .when(show_main, |row| row.children(thread))
            .when(show_main && !thread_alone, |row| row.children(members))
            .children(full_screen)
    }
}
