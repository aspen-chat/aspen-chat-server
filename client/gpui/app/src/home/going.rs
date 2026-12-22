//! Going where a link leads (`Destination`), as the TypeScript client's routes do: a channel
//! or DM opened at its newest messages or around a message, with a thread beside it, and a
//! community at its landing channel. What the store does not hold yet is read first; what the
//! caller may not see is said in place of the channel (`CommunityScreen`'s and
//! `ChannelScreen`'s missing states).

use super::foreign::{Arrived, ForeignScope};
use super::{Home, landing_in};
use crate::bots::add::BotAddScreen;
use crate::device_link::{Left, LinkPage};
use crate::handoff;
use crate::joining::invite::InviteScreen;
use crate::navigate::aspen_link_page;
use crate::pages;
use crate::personal::{Page, Personal};
use crate::saved::LOOPBACK_PLAIN_TEXT;
use crate::theme::ActiveTokens as _;
use aspen_client_api::DocumentKind;
use aspen_client_api::ProblemCode;
use aspen_client_core::i18n::tr;
use aspen_client_core::route::{
    Destination, app_bot_add_destination, app_link, aspen_link, aspen_link_destination,
    page_destination, page_path,
};
use aspen_client_core::store::Missing;
use aspen_client_core::sync::Status;
use aspen_client_markup::links::{AspenLink, PageRoute, SelfLinkTarget, SelfRoute, page_route};
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::Channel;
use aspen_wire::permissions::Permission;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use gpui_kit::component::v_flex;
use gpui_kit::*;

/// What a link led to that the caller does not hold, or that could not be shown, said where the
/// channel would be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Absent {
    /// A community they are not in, or one that is gone (`communityNotFound`).
    Community,
    /// A channel of a community that is gone, or not theirs to see (`channelNotFound`).
    Channel,
    /// A DM they are not in, or one that is gone (`dms.notFound`).
    Dm,
    /// A link to the app that names no route of it (`NotFound`).
    Route,
    /// What a link names could not be read, for a reason other than its not being there or not
    /// being the caller's (`RouteError`): trying again goes there anew.
    Unread(Destination),
}

/// Whether a community a link names may be shown, as far as the store can say.
enum Reach {
    /// The caller's, or, for a moderator of the deployment, held.
    Here,
    /// Not theirs, and not one they moderate, or one the deployment says is gone.
    Gone,
    /// Read for a moderator, or to be read once the sync is live.
    Coming,
}

/// A record a link names, as far as the store can say.
enum Found {
    Here(Channel),
    /// The deployment said it is gone or not the caller's to see.
    Gone,
    /// Asked for, or to be asked for once the store holds a bootstrap.
    Coming,
}

impl Home {
    /// Shows `destination` in place of what is shown.
    pub(crate) fn go(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The account's own pages are the home's; a community, a channel, or an invite is of the
        // deployment shown, whose views' links name its routes (`Sync::home_names`), unless it
        // names another deployment.
        let destination = match destination {
            // The home by any name a link gives it: its name among deployments, or the address
            // the app reaches it at, as another deployment's messages name it.
            Destination::At { domain, to } if self.home_sync.home_names().contains(&domain) => {
                self.show_deployment(None, window, cx);
                *to
            }
            Destination::At { domain, to } => {
                if !self.show_deployment(Some(&domain), window, cx) {
                    return self.wait_abroad(domain, *to, window, cx);
                }
                *to
            }
            Destination::Home
            | Destination::Dms
            | Destination::Activity
            | Destination::Saved
            | Destination::Admin(_) => {
                self.show_deployment(None, window, cx);
                destination
            }
            Destination::Community(_)
            | Destination::Channel { .. }
            | Destination::StarterThread { .. }
            | Destination::Invite(_)
            | Destination::Registration(_)
            | Destination::BotAdd { .. } => destination,
        };
        self.going = None;
        self.reading = None;
        self.reading_community = None;
        self.missing = None;
        self.invite = None;
        if !matches!(destination, Destination::Activity | Destination::Saved) {
            self.personal = None;
        }
        // The dashboard a link opens keeps what it shows, moving to the tab the link names.
        if !matches!(destination, Destination::Admin(_)) {
            self.close_admin();
        }
        match destination {
            Destination::Home => {
                self.dms = false;
                let (community, channel) = {
                    let store = self.sync.store();
                    let community = store.communities().first().map(|community| community.id);
                    (
                        community,
                        community.and_then(|c| landing_in(&store, c, window)),
                    )
                };
                self.community = community;
                self.open(channel, window, cx);
            }
            Destination::Dms => {
                self.dms = true;
                self.open(None, window, cx);
            }
            Destination::Activity => self.show_personal(Page::Activity, window, cx),
            Destination::Saved => self.show_personal(Page::Saved, window, cx),
            Destination::Community(_)
            | Destination::Channel { .. }
            | Destination::StarterThread { .. } => {
                // A channel the view waits for a bootstrap under way to bring is read with it, as a
                // restart's first screen is, rather than once the store holds it.
                if let Destination::Channel {
                    channel,
                    message: None,
                    ..
                }
                | Destination::StarterThread { channel, .. } = &destination
                    && self.sync.store().channel(*channel).is_none()
                {
                    self.sync.expect_place(*channel);
                }
                self.going = Some(destination);
                self.arrive_if_held(window, cx);
            }
            Destination::Invite(code) => self.open_invite(code, window, cx),
            Destination::Registration(code) => self.open_registration(code, window, cx),
            Destination::BotAdd { bot, permissions } => {
                self.open_bot_add(bot, permissions, window, cx)
            }
            Destination::Admin(tab) => self.open_admin(tab, window, cx),
            // A route of another deployment names no other within it.
            Destination::At { .. } => return self.go(destination, window, cx),
        }
        cx.notify();
    }

    /// Shows the activity feed or the saved messages in place of the channels and the
    /// conversation, keeping what each page has read while the reader moves between the two.
    fn show_personal(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.personal_page = page;
        if let Some(personal) = &self.personal {
            personal.update(cx, |personal, cx| personal.show(page, cx));
            return;
        }
        let (sync, io, drafts) = (self.sync.clone(), self.io.clone(), self.drafts.clone());
        let (deployments, navigate) = (self.deployments.clone(), self.navigate.clone());
        let sources = self.sources.clone();
        self.personal = Some(cx.new(|cx| {
            Personal::new(
                sync,
                sources,
                io,
                drafts,
                deployments,
                navigate,
                page,
                window,
                cx,
            )
        }));
        self.close_thread(cx);
    }

    /// Goes on to where a link leads, in the place of the link's own route, which is shown as it
    /// is read ([`Self::shown_destination`]).
    pub(super) fn arrive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.going.is_some() {
            self.settled.set(true);
            self.arrive_if_held(window, cx);
        }
    }

    /// Goes on to where a link leads once the store holds what it names, or says it is not
    /// there once the deployment says so.
    fn arrive_if_held(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(going) = self.going.clone() else {
            return;
        };
        let live = self.sync.status() == Status::Live;
        // A thread named by the message it starts is its channel's, with the thread open
        // beside it, begun or not.
        let (going, named_starter) = match going {
            Destination::StarterThread {
                community,
                channel,
                starter,
            } => (
                Destination::Channel {
                    community,
                    channel,
                    message: None,
                    thread: None,
                },
                Some(starter),
            ),
            other => (other, None),
        };
        match going {
            Destination::Community(community) => match self.reach(community, live, window, cx) {
                Reach::Here => {
                    self.going = None;
                    self.dms = false;
                    self.community = Some(community);
                    let channel = landing_in(&self.sync.store(), community, window);
                    self.open(channel, window, cx);
                }
                Reach::Gone => self.show_missing(Absent::Community, window, cx),
                Reach::Coming => {}
            },
            Destination::Channel {
                community,
                channel,
                message,
                thread,
            } => {
                let absent = match community {
                    // A channel of a community the caller may not be shown is not looked for:
                    // the community is what is missing, as `ChannelSidebarLayout` says.
                    Some(community) => match self.reach(community, live, window, cx) {
                        Reach::Here => Absent::Channel,
                        Reach::Gone => return self.show_missing(Absent::Community, window, cx),
                        Reach::Coming => return,
                    },
                    None => Absent::Dm,
                };
                let held = match self.found(channel, window, cx) {
                    Found::Here(held) => held,
                    Found::Gone => return self.show_missing(absent, window, cx),
                    Found::Coming => return,
                };
                // A thread is shown beside its channel, so a link to one as a channel opens it
                // there.
                if held.ty == ChannelType::Thread {
                    self.going = held.parent_channel.map(|parent| Destination::Channel {
                        community: held.community,
                        channel: parent,
                        message: None,
                        thread: Some(held.id),
                    });
                    return match self.going {
                        Some(_) => self.arrive_if_held(window, cx),
                        None => self.show_missing(absent, window, cx),
                    };
                }
                if let Some(community) = held.community {
                    match self.reach(community, live, window, cx) {
                        Reach::Here => {}
                        Reach::Gone => return self.show_missing(Absent::Community, window, cx),
                        Reach::Coming => return,
                    }
                }
                let starter = match thread.map(|thread| self.found(thread, window, cx)) {
                    None | Some(Found::Gone) => named_starter,
                    Some(Found::Here(thread)) => thread.starter_message,
                    Some(Found::Coming) => return,
                };
                self.going = None;
                self.dms = held.community.is_none();
                if held.community.is_some() {
                    self.community = held.community;
                }
                self.open_at(Some(held.id), message, window, cx);
                // The channel may be the one open already, with a thread the route does not name.
                match starter {
                    Some(starter) => self.open_thread(starter, window, cx),
                    None => self.close_thread(cx),
                }
            }
            Destination::Home
            | Destination::Dms
            | Destination::Activity
            | Destination::Saved
            | Destination::StarterThread { .. }
            | Destination::Invite(_)
            | Destination::Registration(_)
            | Destination::BotAdd { .. }
            | Destination::Admin(_)
            | Destination::At { .. } => self.going = None,
        }
        cx.notify();
    }

    /// Whether `community` may be shown: the caller's, or for a moderator of the deployment any
    /// community, read for them while the store lacks it, as `CommunityScreen` reads it. A
    /// moderator reads no events of a community they are not in, so the read is what they see.
    fn reach(
        &mut self,
        community: CommunityId,
        live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reach {
        let store = self.sync.store();
        let moderator = store.moderator();
        if store.is_member(community) || (moderator && store.community(community).is_some()) {
            return Reach::Here;
        }
        drop(store);
        if !live {
            return Reach::Coming;
        }
        if !moderator {
            return Reach::Gone;
        }
        if self
            .reading_community
            .as_ref()
            .is_none_or(|(reading, _)| *reading != community)
        {
            let sync = self.sync.clone();
            let read = cx.spawn_in(window, async move |home, cx| {
                let read = sync.load_community(community).await;
                let _ = home.update_in(cx, |home, window, cx| {
                    home.reading_community = None;
                    match read {
                        Ok(()) => home.arrive(window, cx),
                        Err(error) if error.is(ProblemCode::NotFound) => {
                            home.show_missing(Absent::Community, window, cx)
                        }
                        Err(error) => {
                            log::warn!("reading the community a link names: {error}");
                            if let Some(going) = home.going.clone() {
                                home.show_missing(Absent::Unread(going), window, cx);
                            }
                        }
                    }
                });
            });
            self.reading_community = Some((community, read));
        }
        Reach::Coming
    }

    /// The channel `id` as the store holds it, asking the deployment for it once the store holds
    /// a bootstrap none is reading again, whose install would let go of what the read brings;
    /// the stream need not be live. The answer arrives as a change to the store, which goes on
    /// from here; a read that fails otherwise says so in place of the channel, since no change
    /// will come of it.
    fn found(&mut self, id: ChannelId, window: &mut Window, cx: &mut Context<Self>) -> Found {
        let store = self.sync.store();
        if let Some(channel) = store.channel(id) {
            return Found::Here(channel.clone());
        }
        if store.missing(Missing::Channel(id)) || store.channel_removed(id) {
            return Found::Gone;
        }
        drop(store);
        let installed = match self.sync.status() {
            Status::Connecting | Status::Live | Status::Reconnecting => true,
            Status::Stopped | Status::Bootstrapping | Status::Resyncing | Status::Failed => false,
        };
        if installed
            && self
                .reading
                .as_ref()
                .is_none_or(|(reading, _)| *reading != id)
        {
            let sync = self.sync.clone();
            let read = cx.spawn_in(window, async move |home, cx| {
                let read = sync.read_channel(id).await;
                let _ = home.update_in(cx, |home, window, cx| {
                    home.reading = None;
                    if let Err(error) = read {
                        log::warn!("reading the channel a link names: {error}");
                        if let Some(going) = home.going.clone() {
                            home.show_missing(Absent::Unread(going), window, cx);
                        }
                    }
                });
            });
            self.reading = Some((id, read));
        }
        Found::Coming
    }

    pub(super) fn show_missing(
        &mut self,
        absent: Absent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.going.take();
        self.open(None, window, cx);
        self.dms = absent == Absent::Dm;
        self.missing_at = at;
        self.missing = Some(absent);
        cx.notify();
    }

    /// Opens `url`, a link the system handed the app (`aspen://app/…`), where it leads: a
    /// screen of the home, another deployment's page in the system's browser, or what says
    /// there is nothing there when it names no route of the app.
    pub(crate) fn open_app_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = app_link(url) else {
            return log::info!("not opening a link the app does not take");
        };
        // A link from outside the app names the home's routes.
        self.show_deployment(None, window, cx);
        let homes = self.sync.home_names();
        let Some(link) = aspen_link(url, &homes, LOOPBACK_PLAIN_TEXT) else {
            return match app_bot_add_destination(url) {
                Some(destination) => self.go(destination, window, cx),
                None => self.show_missing(Absent::Route, window, cx),
            };
        };
        if let Some(destination) = aspen_link_destination(&link, &homes) {
            return self.go(destination, window, cx);
        }
        if let AspenLink::DeviceLink { server, id } = link {
            return self.open_device_link(server, id, window, cx);
        }
        match aspen_link_page(&link) {
            Some(page) => cx.open_url(&page),
            None => log::info!("not opening a link this client has no screen for"),
        }
    }

    /// Opens `route`, read from the address of the web build's page: the screen it names, a
    /// sign-in code to confirm, a document or the attributions, or the return from an identity
    /// provider, which lands where the flow started.
    pub(crate) fn open_page(
        &mut self,
        route: &PageRoute,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match route {
            PageRoute::DeviceLink { server, id } => {
                self.open_device_link(server.clone(), id.clone(), window, cx)
            }
            PageRoute::ProviderReturn(returned) => {
                let (client, io) = (self.sync.client().clone(), self.io.clone());
                let home = cx.weak_entity();
                crate::provider_return::claim_signed_in(
                    client,
                    io.clone(),
                    returned.clone(),
                    move |window, cx| {
                        let landing =
                            handoff::page_address(&io).and_then(|address| page_route(&address));
                        if let Some(landing) = landing {
                            let _ =
                                home.update(cx, |home, cx| home.open_page(&landing, window, cx));
                        }
                    },
                    window,
                    cx,
                );
            }
            PageRoute::Privacy => self.open_document(DocumentKind::PrivacyPolicy, window, cx),
            PageRoute::Terms => self.open_document(DocumentKind::TermsOfUse, window, cx),
            PageRoute::Route(SelfLinkTarget {
                route: SelfRoute::Attributions,
                ..
            }) => pages::open_soon(pages::Page::Attributions, window, cx),
            PageRoute::Route(_)
            | PageRoute::StarterThread { .. }
            | PageRoute::Activity
            | PageRoute::Saved
            | PageRoute::Register { .. } => match page_destination(route) {
                Some(destination) => self.go(destination, window, cx),
                None => self.show_missing(Absent::Route, window, cx),
            },
        }
    }

    /// What is shown, or on its way, as the route that shows it; `None` for what has no route of
    /// its own: a sign-in code's screen, and what is gone while open.
    pub(crate) fn shown_destination(&self, cx: &App) -> Option<Destination> {
        let shown = if let Some(going) = &self.going {
            going.clone()
        } else if self.missing.is_some() {
            self.missing_at.clone()?
        } else if self.invite.is_some() {
            return self.invite_at.clone();
        } else if let Some((admin, _)) = &self.admin {
            Destination::Admin(admin.read(cx).shown_tab())
        } else if self.personal.is_some() {
            match self.personal_page {
                Page::Activity => Destination::Activity,
                Page::Saved => Destination::Saved,
            }
        } else {
            let community = if self.dms { None } else { self.community };
            match (self.channel, community) {
                // A message a link led to stays in the address until the reader scrolls on
                // from it, as the web client's route keeps it, or a thread opens beside it.
                (Some(channel), community) => match &self.thread {
                    Some(panel) => match panel.read(cx).thread() {
                        Some(thread) => Destination::Channel {
                            community,
                            channel,
                            message: None,
                            thread: Some(thread),
                        },
                        None => Destination::StarterThread {
                            community,
                            channel,
                            starter: panel.read(cx).starter(),
                        },
                    },
                    None => Destination::Channel {
                        community,
                        channel,
                        message: self
                            .conversation
                            .as_ref()
                            .and_then(|conversation| conversation.read(cx).linked()),
                        thread: None,
                    },
                },
                (None, Some(community)) => Destination::Community(community),
                (None, None) if self.dms => Destination::Dms,
                (None, None) => Destination::Home,
            }
        };
        Some(shown.at(self.shown.as_deref()))
    }

    /// The page address of what is shown ([`Self::shown_destination`]).
    pub(crate) fn shown_path(&self, cx: &App) -> Option<String> {
        self.shown_destination(cx).as_ref().and_then(page_path)
    }

    /// Whether the app settled on what is shown since this was last asked, rather than its reader
    /// going there.
    pub(crate) fn take_settled(&self) -> bool {
        self.settled.take()
    }

    /// Opens the route the browser's Back or Forward, or the platform's back, led to: whatever the
    /// app settles on from there takes that entry's place. An address of no route of the app says
    /// so.
    pub(crate) fn come_back(
        &mut self,
        route: Option<&PageRoute>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settled.set(true);
        match route {
            Some(route) => self.open_page(route, window, cx),
            None => self.show_missing(Absent::Route, window, cx),
        }
    }

    /// Goes where asked in the place of the screen that asks, as joining by an invite does, so
    /// that coming back does not lead to it.
    fn in_place(&self, cx: &Context<Self>) -> crate::navigate::Navigate {
        let home = cx.weak_entity();
        std::rc::Rc::new(move |destination, window, cx| {
            let _ = home.update(cx, |home, cx| {
                home.settled.set(true);
                home.go(destination, window, cx);
            });
        })
    }

    /// Shows the home deployment's document `kind`.
    fn open_document(&mut self, kind: DocumentKind, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.sync.client().clone();
        pages::open_soon(pages::Page::Document { kind, client }, window, cx);
    }

    /// Opens `channel` around `linked`, the message a link to it names, flashing it; an open
    /// channel is kept and brought to the message.
    pub(super) fn open_at(
        &mut self,
        channel: Option<ChannelId>,
        linked: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel == channel
            && let (Some(message), Some(conversation)) = (linked, self.conversation.clone())
        {
            self.missing = None;
            self.close_thread(cx);
            conversation.update(cx, |conversation, cx| conversation.show_linked(message, cx));
            return;
        }
        self.linked = linked;
        self.open(channel, window, cx);
        self.linked = None;
    }

    /// What is said in place of a channel a link led to that is not there, or could not be
    /// shown: with a way home, and for a read that failed, a way to try again.
    pub(super) fn missing_screen(&self, absent: &Absent, cx: &mut Context<Self>) -> AnyElement {
        let text = match absent {
            Absent::Community => tr::community_not_found(),
            Absent::Channel => tr::channel_not_found(),
            Absent::Dm => tr::dms::not_found(),
            Absent::Route => {
                return crate::route_error::not_found(Self::going_to(Destination::Home, cx), cx);
            }
            Absent::Unread(destination) => {
                let again = Self::going_to(destination.clone(), cx);
                return crate::route_error::route_error(
                    again,
                    Self::going_to(Destination::Home, cx),
                    cx,
                );
            }
        };
        v_flex()
            .id("missing")
            .flex_1()
            .items_center()
            .justify_center()
            .p_6()
            .text_color(cx.tokens().ink_muted)
            .child(
                div()
                    .id("missing-text")
                    .test_support()
                    .role(Role::Paragraph)
                    .aria_label(text.clone())
                    .text_center()
                    .child(text),
            )
            .into_any_element()
    }

    /// What a button that leads to `destination` does.
    pub(super) fn going_to(
        destination: Destination,
        cx: &Context<Self>,
    ) -> crate::route_error::Act {
        let home = cx.weak_entity();
        std::rc::Rc::new(move |window, cx| {
            let _ = home.update(cx, |home, cx| home.go(destination.clone(), window, cx));
        })
    }

    /// Shows, in place of the channel, the deployment named `domain` that the account is not
    /// signed in to yet (`ForeignScope`), and goes on to `to` there once it is.
    fn wait_abroad(
        &mut self,
        domain: String,
        to: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reading_community = None;
        self.close_admin();
        self.open(None, window, cx);
        let deployments = self.deployments.clone();
        let screen = cx.new(|cx| ForeignScope::new(domain.clone(), deployments, window, cx));
        let destination = to.at(Some(&domain));
        let at = destination.clone();
        // Heard only while the screen stands: one that gave way to another place is dropped.
        cx.subscribe_in(&screen, window, move |home, _, Arrived, window, cx| {
            home.go(destination.clone(), window, cx)
        })
        .detach();
        self.invite = Some(screen.into());
        self.invite_at = Some(at);
        cx.notify();
    }

    /// The sign-in code `id` of `server`, handed to the app as a link or the web build's page
    /// address, as a screen of its own in place of the channel (`/device-link`, signed in), from
    /// which its person goes home. The code signs a device in to the account, so it is the
    /// home's, whichever deployment is shown.
    fn open_device_link(
        &mut self,
        server: String,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_deployment(None, window, cx);
        self.reading_community = None;
        self.close_admin();
        self.open(None, window, cx);
        let (client, io) = (self.home_sync.client().clone(), self.io.clone());
        let page = cx.new(|cx| LinkPage::new(client, io, server, id, window, cx));
        cx.subscribe_in(&page, window, |home, _, Left, window, cx| {
            home.go(Destination::Home, window, cx)
        })
        .detach();
        self.invite = Some(page.into());
        self.invite_at = None;
        cx.notify();
    }

    /// The screen of the home's invite `code`, in place of the channel.
    fn open_invite(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open(None, window, cx);
        let (sync, navigate) = (self.sync.clone(), self.navigate.clone());
        let in_place = self.in_place(cx);
        self.invite_at = Some(Destination::Invite(code.clone()).at(self.shown.as_deref()));
        self.invite = Some(
            cx.new(|cx| InviteScreen::new(sync, navigate, in_place, code, cx))
                .into(),
        );
    }

    /// The screen of the community invite the registration invite `code` carries, or home.
    fn open_registration(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open(None, window, cx);
        let (sync, navigate) = (self.sync.clone(), self.navigate.clone());
        let in_place = self.in_place(cx);
        self.invite_at = Some(Destination::Registration(code.clone()));
        self.invite = Some(
            cx.new(|cx| InviteScreen::registration(sync, navigate, in_place, code, window, cx))
                .into(),
        );
    }

    /// What `bot`'s link opens: adding it to a community, giving it what the link suggests.
    fn open_bot_add(
        &mut self,
        bot: UserId,
        permissions: Vec<Permission>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open(None, window, cx);
        let (sync, navigate) = (self.sync.clone(), self.navigate.clone());
        self.invite_at = Some(Destination::BotAdd {
            bot,
            permissions: permissions.clone(),
        });
        self.invite = Some(
            cx.new(|cx| BotAddScreen::new(sync, navigate, bot, permissions, cx))
                .into(),
        );
    }
}
