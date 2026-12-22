mod accounts;

pub use accounts::{AccountEntry, AccountsHandle, ActingAs};

use crate::age_gate;
use crate::attributions::AttributionsPage;
use crate::contained::{Boundary, Kept};
use crate::documents::DocumentPage;
use crate::handoff;
use crate::home::Home;
#[cfg(not(target_family = "wasm"))]
use crate::page_address::History;
use crate::page_address::{PageAddress, Step};
use crate::pages::{self, Page};
use crate::saved::Saved;
use crate::security::gates::{Enrollment, Verification};
use crate::signed_out::{SignedIn, SignedOut};
use crate::theme::{self, Choices, Look};
use crate::title_bar;
use aspen_client_api::DocumentKind;
use aspen_client_core::accounts::{Account, AccountRegistry, PRIMARY_ACCOUNT, window_front};
use aspen_client_core::age_gate::{AgeSignal, Gate, gate_after, store_age_answer};
use aspen_client_core::i18n::tr;
#[cfg(not(target_family = "wasm"))]
use aspen_client_core::last_place;
use aspen_client_core::net::{
    self, Client, Runtime, SessionVault, Spawn, VaultBackend, VaultOpening,
};
use aspen_client_core::route::{Destination, page_path};
use aspen_client_core::signed_out::StartingServer;
use aspen_client_io::{Io, Profile};
use aspen_client_markup::links::{PageRoute, SelfLinkTarget, SelfRoute, page_route};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::base::LogicalStyledExt as _;
#[cfg(not(target_family = "wasm"))]
use gpui_kit::base::claims_back;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The most links kept while no deployment is signed in to, which bounds what a flood of
/// launches can queue; past it the oldest is dropped.
const HELD_LINKS: usize = 8;

/// The window's content: the age gate, opening the saved sign-ins, signing in, then the
/// deployment signed in to, until its session ends, with what the session owes the deployment
/// shown in its place until that is met. With several accounts on (`accounts.md`), each signed
/// in stays connected behind the one in front, whose screen is the window's.
pub struct Root {
    io: Io,
    profile: Profile,
    /// Set once the saved sign-ins are open, or the app goes on without them.
    saved: Option<Saved>,
    /// The install's accounts, once the saved sign-ins are open.
    registry: Option<AccountRegistry>,
    /// The account in front in this window, whose screen `screen` is.
    front: Account,
    /// Every other account held, with its screen while it is signed in; one signed out has its
    /// screen made when it comes to the front.
    behind: Vec<(Account, Option<Screen>)>,
    screen: Screen,
    /// Links the system handed the app, and the web build's page address, before a deployment
    /// was signed in to, opened once one is, oldest first.
    links: Vec<Held>,
    /// That of the notice shown in place of the app (the age gate's, or that the saved sign-ins
    /// would not open), which takes the keyboard as it shows, so a screen reader reads it and Tab
    /// goes on to its buttons.
    notice_focus: FocusHandle,
    /// Set as the reader signs in, to what had the keyboard then, until it is in the message box
    /// of the channel that opens, or something else has it: signing in takes away what had it,
    /// and left there it would be on nothing a screen reader can say.
    owes_message_box: Option<Option<FocusHandle>>,
    /// Redraws in the scheme the system turns to, while the reader follows the system's.
    _appearance: Subscription,
    _system_contrast: Task<()>,
    _forced_colors: Task<()>,
    #[cfg(target_family = "wasm")]
    _pointer: Task<()>,
    /// Opens what the browser's Back and Forward lead to.
    #[cfg(target_family = "wasm")]
    _moves: Task<()>,
    /// The web build's page address, which follows what the account in front shows.
    address: PageAddress,
    /// Where the platform's back gesture leads.
    #[cfg(not(target_family = "wasm"))]
    history: History,
    /// The window's title as last set, which the system shows and assistive technology reads.
    title: String,
    /// A page shown in place of the screen, which stays open beneath it.
    page: Option<OpenPage>,
    /// Whether what the window shows failed to draw as a whole; a screen within it that fails is
    /// its own ([`Home`]'s).
    boundary: Boundary<Option<EntityId>>,
}

/// Where [`Root`] keeps its boundary.
const BOUNDARY: Kept<Root, Option<EntityId>> = Kept {
    what: "what the window shows",
    of: |root| &mut root.boundary,
};

/// What is held for the app to open once it can.
enum Held {
    /// A link the system handed the app (`aspen://app/…`).
    App(String),
    /// The route the web build's page was opened at, or that its address holds once signed in.
    Page(PageRoute),
}

/// A page open in place of the screen ([`pages`]).
enum OpenPage {
    Attributions(Entity<AttributionsPage>),
    Document(Entity<DocumentPage>),
}

impl OpenPage {
    fn title(&self, cx: &App) -> String {
        match self {
            OpenPage::Attributions(_) => AttributionsPage::title(),
            OpenPage::Document(page) => page.read(cx).title(),
        }
    }

    /// The routes of the pages, under which none of the screens' are.
    const PATHS: [&str; 3] = ["/attributions", "/privacy", "/terms"];

    /// Its route; `None` for a document only a newer deployment has.
    fn path(&self, cx: &App) -> Option<&'static str> {
        let [attributions, privacy, terms] = Self::PATHS;
        match self {
            OpenPage::Attributions(_) => Some(attributions),
            OpenPage::Document(page) => match page.read(cx).kind() {
                DocumentKind::PrivacyPolicy => Some(privacy),
                DocumentKind::TermsOfUse => Some(terms),
                DocumentKind::Unrecognized => None,
            },
        }
    }

    fn view(&self) -> AnyView {
        match self {
            OpenPage::Attributions(page) => page.clone().into(),
            OpenPage::Document(page) => page.clone().into(),
        }
    }
}

enum Screen {
    /// Waiting for the device to say how old its user is. Nothing of the app shows before the
    /// age gate lets it, not even the saved sign-ins' keyring prompt.
    AgeChecking { _asking: Task<()> },
    /// Asking the person whether they are 18 or older.
    AgeQuestion,
    /// Closed to its person: only the refusal shows.
    AgeRefused,
    /// Waiting on the system's secure storage, and on a locked keyring's password prompt.
    Opening { _opening: Task<()> },
    /// The saved sign-ins cannot be read. Nothing is ever saved unencrypted in their place.
    Refused { unreadable: bool },
    SignedOut {
        signed_out: Entity<SignedOut>,
        _signed_in: Subscription,
    },
    /// Signed in: the app, or what the session owes the deployment first.
    Home {
        shown: Shown,
        client: Client,
        /// Holds the listener that reports each change to the session: its end, however it
        /// ends (signing out here, or the deployment refusing the refresh token), and what it
        /// owes the deployment.
        _session: net::Subscription,
        _changes: Task<()>,
    },
}

/// What a session shows (`AccountView`).
enum Shown {
    App(Entity<Home>),
    /// A second factor the deployment requires, which comes first when both are owed.
    Enrolling(Entity<Enrollment>),
    /// A verified email address the deployment requires.
    Verifying(Entity<Verification>),
}

/// Which of [`Shown`]'s screens a session shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owed {
    Nothing,
    SecondFactor,
    VerifiedAddress,
}

impl Owed {
    fn of(session: &net::Session) -> Owed {
        if session.two_factor_enrollment_required {
            Owed::SecondFactor
        } else if session.email_verification_required {
            Owed::VerifiedAddress
        } else {
            Owed::Nothing
        }
    }
}

impl Shown {
    fn owed(&self) -> Owed {
        match self {
            Shown::App(_) => Owed::Nothing,
            Shown::Enrolling(_) => Owed::SecondFactor,
            Shown::Verifying(_) => Owed::VerifiedAddress,
        }
    }
}

impl Root {
    pub fn new(io: Io, profile: Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // What a finger drags is exactly where the finger is. Led ahead of it, a list that came to
        // its end would be drawn back off it once the lead was taken back, and would no longer
        // follow what arrives.
        window.set_touch_prediction_enabled(false);
        crate::language::install(profile.storage.clone(), cx);
        crate::settings::install(profile.storage.clone(), cx);
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
        crate::fonts::library::apply_stored(&*profile.storage, cx);
        #[cfg(target_family = "wasm")]
        crate::fonts::library::install_in_browser(profile.storage.clone(), cx);
        crate::zoom::install(profile.storage.clone(), window, cx);
        crate::motion::install(cx);
        crate::soft_keyboard::install(profile.storage.clone(), cx);
        crate::contained::tell_of_layers(cx);
        crate::system_text_size::install(cx);
        crate::named_menu::bind_menu_key(cx);
        let this = cx.weak_entity();
        pages::serve(
            move |page, window, cx| {
                let _ = this.update(cx, |root, cx| root.show_page(page, window, cx));
            },
            cx,
        );
        theme::apply(Choices::stored(&*profile.storage), window.appearance(), cx);
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            let choices = cx.global::<Look>().choices;
            theme::apply(choices, window.appearance(), cx);
        });
        let mut root = Root {
            io,
            profile,
            saved: None,
            registry: None,
            front: Account {
                id: PRIMARY_ACCOUNT.to_owned(),
                server_url: String::new(),
            },
            behind: Vec::new(),
            screen: Screen::AgeQuestion,
            links: Vec::new(),
            notice_focus: cx.focus_handle(),
            owes_message_box: None,
            _appearance: appearance,
            _system_contrast: crate::system_contrast::follow(window, cx),
            _forced_colors: crate::forced_colors::follow(window, cx),
            #[cfg(target_family = "wasm")]
            _pointer: crate::layout::follow_pointer(cx),
            #[cfg(target_family = "wasm")]
            _moves: Self::follow_moves(window, cx),
            address: PageAddress::default(),
            #[cfg(not(target_family = "wasm"))]
            history: History::default(),
            title: String::new(),
            page: None,
            boundary: Boundary::default(),
        };
        root.hold_page(root.page_address());
        match root.io.ask_age() {
            None => root.pass_gate(AgeSignal::None, window, cx),
            Some(asking) => {
                let asking = cx.spawn_in(window, async move |root, cx| {
                    let signal = asking.await;
                    let _ = root.update_in(cx, |root, window, cx| {
                        root.pass_gate(signal, window, cx);
                        cx.notify();
                    });
                });
                root.screen = Screen::AgeChecking { _asking: asking };
            }
        }
        root
    }

    /// Goes on as the age gate decides once the device has said `signal`.
    fn pass_gate(&mut self, signal: AgeSignal, window: &mut Window, cx: &mut Context<Self>) {
        match gate_after(signal, &*self.profile.storage, self.io.now_ms()) {
            Gate::Open => self.open_app(window, cx),
            Gate::Asking => {
                self.screen = Screen::AgeQuestion;
                self.notice_focus.focus(window, cx);
            }
            Gate::Blocked => {
                self.screen = Screen::AgeRefused;
                self.notice_focus.focus(window, cx);
            }
        }
    }

    /// Keeps the person's answer to the age question and opens the app or refuses it.
    fn answer_age(&mut self, over_18: bool, window: &mut Window, cx: &mut Context<Self>) {
        store_age_answer(&*self.profile.storage, over_18, self.io.now_ms());
        if over_18 {
            self.open_app(window, cx);
        } else {
            self.screen = Screen::AgeRefused;
            self.notice_focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Past the age gate: opens the saved sign-ins, then goes on to the app.
    fn open_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.profile.vault.clone() {
            Some(backend) => self.open(backend, window, cx),
            None => self.start(None, window, cx),
        }
    }

    /// Runs futures the vault writes its changes with on this window's thread.
    fn spawn(cx: &mut Context<Self>) -> Spawn {
        let executor = cx.foreground_executor().clone();
        Rc::new(move |future| executor.spawn(future).detach())
    }

    fn open(&mut self, backend: Rc<dyn VaultBackend>, window: &mut Window, cx: &mut Context<Self>) {
        let spawn = Self::spawn(cx);
        let opening = cx.spawn_in(window, async move |root, cx| {
            let opened = SessionVault::open(backend, spawn).await;
            let _ = root.update_in(cx, |root, window, cx| {
                let unreadable = match opened {
                    VaultOpening::Open(vault) => {
                        root.start(Some(vault), window, cx);
                        None
                    }
                    VaultOpening::Unavailable => Some(false),
                    VaultOpening::Unreadable => Some(true),
                };
                if let Some(unreadable) = unreadable {
                    root.screen = Screen::Refused { unreadable };
                    root.notice_focus.focus(window, cx);
                }
                cx.notify();
            });
        });
        self.screen = Screen::Opening { _opening: opening };
    }

    /// Goes on past a store that would not open: with sessions that last until the app closes,
    /// or by forgetting what it keeps and keeping new ones in its place.
    fn go_on(&mut self, unreadable: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !unreadable {
            self.start(Some(SessionVault::in_memory()), window, cx);
            return;
        }
        let backend = self.profile.vault.clone().expect("only a vault is refused");
        let spawn = Self::spawn(cx);
        let emptying = cx.spawn_in(window, async move |root, cx| {
            let vault = SessionVault::emptied(backend, spawn).await;
            let _ = root.update_in(cx, |root, window, cx| {
                root.start(Some(vault), window, cx);
                cx.notify();
            });
        });
        self.screen = Screen::Opening { _opening: emptying };
    }

    /// With the saved sign-ins open: the deployment signed in to last, or signing in.
    fn start(&mut self, vault: Option<SessionVault>, window: &mut Window, cx: &mut Context<Self>) {
        let saved = Saved::new(
            self.io.clone(),
            self.profile.storage.clone(),
            vault,
            self.profile.page_origin.clone(),
        );
        if let Some(origin) = &self.profile.page_origin
            && let Some(profile) = handoff::page_profile(&self.io)
        {
            saved.note_profile(origin, profile);
        }
        let registry = AccountRegistry::new(self.profile.storage.clone());
        let state = registry.state(&Self::chosen_server(&saved));
        let front = window_front(&state, self.window_storage().as_deref());
        self.saved = Some(saved.clone());
        // Those behind are made first, so the one in front is the window's last word on what
        // its screen registers.
        self.behind = state
            .accounts
            .iter()
            .filter(|account| account.id != front)
            .map(|account| {
                let saved = saved.for_account(account);
                let screen = match saved.starting_server() {
                    StartingServer::Known(server) => saved
                        .signed_in_client(server)
                        .map(|client| Self::home(&saved, client, window, cx)),
                    StartingServer::Ask | StartingServer::InsecurePage(_) => None,
                };
                (account.clone(), screen)
            })
            .collect();
        self.front = state
            .accounts
            .iter()
            .find(|account| account.id == front)
            .cloned()
            .expect("the account in front is one of those held");
        self.registry = Some(registry);
        self.screen = self.account_screen(&self.front.clone(), window, cx);
        self.settle_front(window, cx);
        self.note_accounts(cx);
        // Where the account in front was when the app last ran, unless a link was handed to it
        // first. Held now, before the home's bootstrap first runs, so that it reads the window
        // with everything else (`Sync::expect_place`); a link handed later is opened after it.
        #[cfg(not(target_family = "wasm"))]
        if self.links.is_empty()
            && let Some(path) = last_place::last_place(&*self.profile.storage, &self.front.id)
        {
            self.hold_page(page_route(&format!("https://localhost{path}")));
        }
        self.open_links(window, cx);
    }

    /// The server the install chose last, which the first account is on while several accounts
    /// are off; empty while none was.
    fn chosen_server(saved: &Saved) -> String {
        match saved.starting_server() {
            StartingServer::Known(server) => server,
            StartingServer::Ask | StartingServer::InsecurePage(_) => String::new(),
        }
    }

    /// The screen `account` opens on: its home while a session is kept for it, and else the
    /// screens that sign in.
    fn account_screen(
        &mut self,
        account: &Account,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Screen {
        let saved = self
            .saved
            .as_ref()
            .expect("accounts follow opening")
            .for_account(account);
        let signed_in = match saved.starting_server() {
            StartingServer::Known(server) => saved.signed_in_client(server),
            StartingServer::Ask | StartingServer::InsecurePage(_) => None,
        };
        match signed_in {
            Some(client) => Self::home(&saved, client, window, cx),
            None => Self::signed_out(&saved, window, cx),
        }
    }

    fn signed_out(saved: &Saved, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        let account = saved.account().clone();
        let signed_out = cx.new(|cx| SignedOut::new(saved.clone(), window, cx));
        let signed_in = cx.subscribe_in(
            &signed_out,
            window,
            move |root, _, SignedIn(client), window, cx| {
                // A sign-in code's dialog may have signed in; nothing of signing in stays open.
                window.close_all_dialogs(cx);
                root.signed_in_as(&account, client.clone(), window, cx);
                if !crate::layout::touch_only() {
                    root.owes_message_box = Some(window.focused(cx));
                }
                // Signing in may have left the page's address where the app is to open, as the
                // return from an identity provider does.
                root.hold_page(root.page_address());
                root.open_links(window, cx);
                cx.notify();
            },
        );
        Screen::SignedOut {
            signed_out,
            _signed_in: signed_in,
        }
    }

    /// Opens `url`, a link the system handed the app (an `aspen://app/…` link opened while it
    /// runs, or the one it was launched with), and brings the window to the front: at once in
    /// the deployment signed in to or on the signed-out screens that take it, or once a
    /// deployment is signed in to.
    pub fn open_link(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        if self.links.len() == HELD_LINKS {
            self.links.remove(0);
        }
        self.links.push(Held::App(url));
        self.open_links(window, cx);
    }

    /// The route the web build's page address names; `None` off the web.
    fn page_address(&self) -> Option<PageRoute> {
        handoff::page_address(&self.io).and_then(|address| page_route(&address))
    }

    /// Holds `route`, of a page, for the app to open; nothing for the home screen's own.
    fn hold_page(&mut self, route: Option<PageRoute>) {
        let Some(route) = route else {
            return;
        };
        let home = PageRoute::Route(SelfLinkTarget {
            domain: None,
            route: SelfRoute::Deployment,
        });
        if route == home {
            return;
        }
        self.links.retain(|held| !matches!(held, Held::Page(_)));
        if self.links.len() == HELD_LINKS {
            self.links.remove(0);
        }
        self.links.push(Held::Page(route));
    }

    /// Opens the links held: in the app once it shows; while signed out, those the signed-out
    /// screens take (a sign-in code, a registration link), the rest held until a session is.
    fn open_links(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.screen {
            Screen::Home {
                shown: Shown::App(home),
                ..
            } => {
                for held in std::mem::take(&mut self.links) {
                    home.update(cx, |home, cx| match held {
                        Held::App(url) => home.open_app_link(&url, window, cx),
                        Held::Page(route) => home.open_page(&route, window, cx),
                    });
                }
            }
            Screen::SignedOut { signed_out, .. } => {
                let signed_out = signed_out.clone();
                self.links.retain(|held| {
                    !signed_out.update(cx, |signed_out, cx| match held {
                        Held::App(url) => signed_out.open_link(url, window, cx),
                        Held::Page(route) => signed_out.open_page(route, window, cx),
                    })
                });
            }
            Screen::AgeChecking { .. }
            | Screen::AgeQuestion
            | Screen::AgeRefused
            | Screen::Opening { .. }
            | Screen::Refused { .. }
            | Screen::Home { .. } => {}
        }
    }

    /// The deployment `client` signed in to, of the install's `saved` sign-ins.
    fn home(saved: &Saved, client: Client, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        let account = saved.account().id.clone();
        let (changed, mut changes) = mpsc::unbounded();
        let session = client.subscribe(Rc::new(move |session| {
            let _ = changed.unbounded_send(session.as_ref().map(|session| Owed::of(session)));
        }));
        let changes = cx.spawn_in(window, async move |root, cx| {
            while let Some(first) = changes.next().await {
                // Only the latest of what was told since the window last ran matters.
                let mut latest = first;
                while let Ok(next) = changes.try_recv() {
                    latest = next;
                }
                let followed = root.update_in(cx, |root, window, cx| {
                    // Signed out, however it ended: nothing the account was shown stays on the
                    // device.
                    if latest.is_none() {
                        crate::media::Media::forget_kept(cx);
                        #[cfg(not(target_family = "wasm"))]
                        last_place::forget_last_place(&*root.profile.storage, &account);
                    }
                    root.follow_session(&account, latest, window, cx);
                    cx.notify();
                });
                if followed.is_err() || latest.is_none() {
                    break;
                }
            }
        });
        let owed = client.session().as_ref().map_or(Owed::Nothing, Owed::of);
        let shown = Self::signed_in(owed, saved, &client, window, cx);
        Screen::Home {
            shown,
            client,
            _session: session,
            _changes: changes,
        }
    }

    /// The screen for a session owing `owed`. The app is made afresh each time a gate lifts, as
    /// nothing of it ran while the session could do nothing else.
    fn signed_in(
        owed: Owed,
        saved: &Saved,
        client: &Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Shown {
        let (io, client) = (saved.io.clone(), client.clone());
        match owed {
            Owed::Nothing => {
                let storage = saved.storage().clone();
                let user = client
                    .session()
                    .expect("a session that owes nothing is held")
                    .user_id;
                let abroad = saved.abroad(user);
                let accounts = AccountsHandle::new(cx.entity().downgrade(), saved.account());
                let home =
                    cx.new(|cx| Home::new(io, storage, client, abroad, accounts, window, cx));
                // The account in front draws what the others hold too (the switcher's marks,
                // another account's call bar), so the window redraws as any of them changes.
                cx.observe(&home, |_, _, cx| cx.notify()).detach();
                #[cfg(all(calls, target_os = "linux"))]
                crate::h264::ask_once(window, cx);
                Shown::App(home)
            }
            Owed::SecondFactor => {
                Shown::Enrolling(cx.new(|cx| Enrollment::new(client, io, window, cx)))
            }
            Owed::VerifiedAddress => {
                Shown::Verifying(cx.new(|cx| Verification::new(client, io, window, cx)))
            }
        }
    }

    /// Follows a change to `account`'s session: signed out when it ended, else the screen for
    /// what it owes now. An account behind that is signed out is kept as signed out, its screen
    /// made when it comes to the front.
    fn follow_session(
        &mut self,
        account: &str,
        owed: Option<Owed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((held, front)) = self.held(account) else {
            return;
        };
        let saved = self
            .saved
            .as_ref()
            .expect("Home follows opening")
            .for_account(&held);
        let Some(Screen::Home { shown, client, .. }) = self.screen_of(account) else {
            return;
        };
        let Some(owed) = owed else {
            let signed_out = front.then(|| Self::signed_out(&saved, window, cx));
            self.set_screen(account, signed_out);
            self.note_accounts(cx);
            return;
        };
        if shown.owed() == owed {
            return;
        }
        let client = client.clone();
        let next = Self::signed_in(owed, &saved, &client, window, cx);
        if let Some(Screen::Home { shown, .. }) = self.screen_of(account) {
            *shown = next;
        }
        self.settle_front(window, cx);
        if front {
            self.open_links(window, cx);
        }
    }

    /// Puts the keyboard in the message box signing in owes it to, once a channel is open, unless
    /// the reader has put it somewhere already. A finger is owed nothing, as the box would bring up
    /// the keyboard.
    fn give_message_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(signing_in) = &self.owes_message_box else {
            return;
        };
        // What had it as the reader signed in stays drawn until the next frame is.
        let elsewhere = window
            .focused(cx)
            .is_some_and(|focus| Some(&focus) != signing_in.as_ref() && focus.is_rendered(window));
        if elsewhere {
            self.owes_message_box = None;
            return;
        }
        let Some(home) = self.signed_in_home().cloned() else {
            return;
        };
        let root = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            if let Some(message_box) = home.read(cx).message_box(cx) {
                message_box.update(cx, |message_box, cx| message_box.focus(window, cx));
                let _ = root.update(cx, |root, _| root.owes_message_box = None);
            }
        });
    }

    /// The page address of what the account in front shows, as the web build's address bar
    /// holds it (`/communities/…/channels/…/messages/…`); `None` while no home is shown, or a
    /// link's destination is on its way.
    pub fn shown_path(&self, cx: &App) -> Option<String> {
        self.signed_in_home()?.read(cx).shown_path(cx)
    }

    /// Puts what is shown in the web build's page address, or, off the web, in the history the
    /// app keeps itself: as an entry after the one it is at where the reader went there, and else
    /// in its place.
    fn follow_address(&mut self, cx: &App) {
        let (path, shown, settled) = match (&self.page, self.signed_in_home()) {
            (Some(page), _) => {
                let Some(path) = page.path(cx) else {
                    return;
                };
                if self.address.path().is_none() {
                    self.start_address();
                }
                (path.to_owned(), None, false)
            }
            (None, Some(home)) => {
                let home = home.read(cx);
                let Some(shown) = home.shown_destination(cx) else {
                    return;
                };
                let Some(path) = page_path(&shown) else {
                    return;
                };
                (path, Some(shown), home.take_settled())
            }
            // Signed out, the address stays at what opens once signed in, but for a page that
            // was shown and left.
            (None, None) => match self.address.path() {
                Some(path) if OpenPage::PATHS.contains(&path) => ("/".to_owned(), None, false),
                Some(_) | None => return,
            },
        };
        #[cfg(not(target_family = "wasm"))]
        if shown.is_some() {
            last_place::keep_last_place(&*self.profile.storage, &self.front.id, &path);
        }
        let step = self.address.follow(&path, shown, settled);
        #[cfg(target_family = "wasm")]
        match step {
            Step::Stay => {}
            Step::Replace => handoff::replace_page_address(&self.io, &path),
            Step::Add => handoff::add_page_address(&self.io, &path),
        }
        #[cfg(not(target_family = "wasm"))]
        self.history.follow(step, &self.front.id, &path);
    }

    /// Has the address be where the app was opened, before a page is shown over the sign-in
    /// screen, which has none of its own: going back from the page then leads to it.
    fn start_address(&mut self) {
        #[cfg(target_family = "wasm")]
        self.address.moved(handoff::here(&self.io));
        #[cfg(not(target_family = "wasm"))]
        {
            self.address.moved("/".to_owned());
            self.history.follow(Step::Stay, &self.front.id, "/");
        }
    }

    /// Hears the browser's Back and Forward for as long as the task is held.
    #[cfg(target_family = "wasm")]
    fn follow_moves(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let moves = web_sys::window().map(|page| crate::web_page::Events::of(&page, "popstate"));
        cx.spawn_in(window, async move |root, cx| {
            let Some(mut moves) = moves else {
                return;
            };
            while moves.next().await.is_some() {
                let _ = root.update_in(cx, |root, window, cx| {
                    let here = handoff::here(&root.io);
                    root.moved(here, root.page_address(), window, cx);
                });
            }
        })
    }

    /// Whether the platform's back gesture has somewhere in the app to lead, with nothing open to
    /// put away. The sign-in screen, and what comes before the app, lead nowhere.
    #[cfg(not(target_family = "wasm"))]
    fn leads_back(&self) -> bool {
        (self.page.is_some() || self.signed_in_home().is_some()) && self.history.leads_back()
    }

    /// Goes back to where the reader was before what is shown, as the browser's Back does in the
    /// web build, bringing the account that was in front there to it.
    #[cfg(not(target_family = "wasm"))]
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.history.back() else {
            return;
        };
        self.switch_to(&place.account, window, cx);
        // Which deployment's page it would be changes nothing of what its path names.
        let route = page_route(&format!("https://localhost{}", place.path));
        self.moved(place.path, route, window, cx);
    }

    /// Shows `route`, which the browser's Back or Forward, or the platform's back, led to, the
    /// address being `path` already. On one pane what is open over the screen goes with the
    /// screen, as the TypeScript client's dialogs and drawer go with the one that holds them;
    /// beside the sidebar they stay.
    fn moved(
        &mut self,
        path: String,
        route: Option<PageRoute>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.address.moved(path);
        if !crate::layout::medium_window(window) {
            window.close_all_dialogs(cx);
            window.close_sheet(cx);
            if let Some(home) = self.signed_in_home().cloned() {
                home.update(cx, |home, cx| home.dialogs_closed(window, cx));
            }
        }
        // A page is opened by its route in its turn, over whatever is shown until then.
        let page = matches!(
            self.address.path(),
            Some(path) if OpenPage::PATHS.contains(&path)
        );
        if !page {
            self.page = None;
        }
        if let Some(home) = self.signed_in_home().cloned() {
            home.update(cx, |home, cx| home.come_back(route.as_ref(), window, cx));
        } else if let (Screen::SignedOut { signed_out, .. }, Some(route)) = (&self.screen, &route) {
            let opened =
                signed_out.update(cx, |signed_out, cx| signed_out.open_page(route, window, cx));
            if !opened {
                self.hold_page(Some(route.clone()));
            }
        } else {
            self.hold_page(route);
        }
        cx.notify();
    }

    /// The home of the deployment signed in to, while it is shown: not while a gate the session
    /// owes holds it.
    pub(crate) fn signed_in_home(&self) -> Option<&Entity<Home>> {
        match &self.screen {
            Screen::Home {
                shown: Shown::App(home),
                ..
            } => Some(home),
            _ => None,
        }
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Some(match page {
            Page::Attributions => {
                OpenPage::Attributions(cx.new(|cx| AttributionsPage::new(window, cx)))
            }
            Page::Document { kind, client } => {
                let io = self.io.clone();
                OpenPage::Document(cx.new(|cx| DocumentPage::new(kind, client, io, cx)))
            }
        });
        cx.notify();
    }

    /// `page` with the way back to the screen it covers above it: to the sign-in screen signed
    /// out, and to the communities signed in.
    fn page(&self, page: &OpenPage, cx: &mut Context<Self>) -> AnyElement {
        let back = if matches!(self.screen, Screen::Home { .. }) {
            tr::back_home()
        } else {
            tr::about::back_to_sign_in()
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .px_4()
                    .pt_3()
                    .child(
                        Button::new("page-back")
                            .link()
                            .label(back)
                            .on_click(cx.listener(|root, _, _, cx| {
                                root.page = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(page.view()))
            .into_any_element()
    }

    fn refused(&self, unreadable: bool, cx: &mut Context<Self>) -> AnyElement {
        let (heading, body, other) = if unreadable {
            (
                tr::saved_sign_ins::unreadable_heading(),
                tr::saved_sign_ins::unreadable_body(),
                tr::saved_sign_ins::start_over(),
            )
        } else {
            (
                tr::saved_sign_ins::unavailable_heading(),
                tr::saved_sign_ins::unavailable_body(),
                tr::saved_sign_ins::continue_without_saving(),
            )
        };
        v_flex()
            .size_full()
            .justify_center()
            .items_center()
            .child(
                v_flex()
                    .id("sign-ins-refused")
                    .test_support()
                    .track_focus(&self.notice_focus)
                    .role(Role::AlertDialog)
                    .aria_label(heading.clone())
                    .aria_description(body.clone())
                    .max_w(rems(28.))
                    .gap_3()
                    .items_center()
                    .text_center()
                    .child(
                        crate::spoken::heading("sign-ins-heading", 1, heading)
                            .text_lg()
                            .font_semibold(),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(body),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("try-again")
                                    .primary()
                                    .label(tr::saved_sign_ins::try_again())
                                    .on_click(cx.listener(|root, _, window, cx| {
                                        let backend = root.profile.vault.clone();
                                        root.open(
                                            backend.expect("only a vault is refused"),
                                            window,
                                            cx,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(Button::new("go-on").outline().label(other).on_click(
                                cx.listener(move |root, _, window, cx| {
                                    root.go_on(unreadable, window, cx);
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .into_any_element()
    }

    /// What the window shows beneath its own overlays: the page open, or the screen.
    fn content(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(page) = &self.page {
            self.page(page, cx)
        } else {
            match &self.screen {
                Screen::AgeChecking { .. } => div().into_any_element(),
                Screen::AgeQuestion => age_gate::question(
                    &self.notice_focus,
                    {
                        let root = cx.entity().downgrade();
                        move |over_18, window, cx| {
                            let _ =
                                root.update(cx, |root, cx| root.answer_age(over_18, window, cx));
                        }
                    },
                    cx,
                ),
                Screen::AgeRefused => age_gate::refusal(&self.notice_focus, cx),
                Screen::Opening { .. } => v_flex()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .child(tr::saved_sign_ins::opening())
                    .into_any_element(),
                Screen::Refused { unreadable } => self.refused(*unreadable, cx),
                Screen::SignedOut { signed_out, .. } => signed_out.clone().into_any_element(),
                Screen::Home { shown, .. } => match shown {
                    Shown::App(home) => home.clone().into_any_element(),
                    Shown::Enrolling(enrollment) => enrollment.clone().into_any_element(),
                    Shown::Verifying(verification) => verification.clone().into_any_element(),
                },
            }
        }
    }

    /// The view that is what the window shows, where one is: for [`Boundary`], whose failure is of
    /// that view alone.
    fn shown_view(&self) -> Option<EntityId> {
        if let Some(page) = &self.page {
            return Some(page.view().entity_id());
        }
        match &self.screen {
            Screen::AgeChecking { .. }
            | Screen::AgeQuestion
            | Screen::AgeRefused
            | Screen::Opening { .. }
            | Screen::Refused { .. } => None,
            Screen::SignedOut { signed_out, .. } => Some(signed_out.entity_id()),
            Screen::Home { shown, .. } => Some(match shown {
                Shown::App(home) => home.entity_id(),
                Shown::Enrolling(enrollment) => enrollment.entity_id(),
                Shown::Verifying(verification) => verification.entity_id(),
            }),
        }
    }

    /// Leaves what failed to draw for the front page of the account shown.
    fn show_front_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = None;
        self.boundary.retry();
        if let Screen::Home {
            shown: Shown::App(home),
            ..
        } = &self.screen
        {
            home.update(cx, |home, cx| home.go(Destination::Home, window, cx));
        }
        cx.notify();
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_address(cx);
        self.give_message_box(window, cx);
        // The browser's own Back is heard as a move of its history.
        #[cfg(target_family = "wasm")]
        let back: Option<AnyElement> = None;
        #[cfg(not(target_family = "wasm"))]
        let back = self.leads_back().then(|| {
            let root = cx.entity();
            claims_back(move |window, cx| root.update(cx, |root, cx| root.go_back(window, cx)))
        });
        // Before anything beneath draws a picture, which is decoded for the window's scale.
        crate::media::Media::note_window(window, cx);
        // The regional CJK face follows the language shown, which can change while it is open.
        crate::fonts::fall_back(window, cx);
        crate::system_text_size::apply(window, cx);
        // Titled after where the reader is, no more closely than a community, as the TypeScript
        // client titles its page (`documentTitle.ts`).
        let page = match (&self.page, &self.screen) {
            (Some(page), _) => Some(page.title(cx)),
            (
                None,
                Screen::Home {
                    shown: Shown::App(home),
                    ..
                },
            ) => Some(home.read(cx).sidebar_title()),
            (None, _) => None,
        }
        .filter(|page| !page.is_empty());
        let title = match page {
            Some(page) => tr::document_title(page, tr::app_name()),
            None => tr::app_name(),
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let home = matches!(
            self.screen,
            Screen::Home {
                shown: Shown::App(_),
                ..
            }
        ) && self.page.is_none();
        let again = crate::route_error::again(cx.weak_entity(), BOUNDARY);
        let front_page = {
            let root = cx.weak_entity();
            let show = move |window: &mut Window, cx: &mut App| {
                let _ = root.update(cx, |root, cx| root.show_front_page(window, cx));
            };
            std::rc::Rc::new(show)
        };
        let content = crate::contained::screen(
            self,
            BOUNDARY,
            self.shown_view(),
            |root, _, cx| root.content(cx),
            move |cx| crate::route_error::route_error(again.clone(), front_page.clone(), cx),
            window,
            cx,
        );
        // Home marks its own main region, the conversation, beside its sidebars; every other
        // screen is the main region whole.
        let content = if home {
            content
        } else {
            div()
                .id("main")
                .role(Role::Main)
                .size_full()
                .child(content)
                .into_any_element()
        };
        // An account that must sign in, or owes its deployment something, shows its screen with
        // the switcher over it, so the window can go back to another. A page of the app's own
        // (About, a document) covers every account, so it goes without.
        let switcher = (!home && self.page.is_none())
            .then(|| self.switcher_over(cx))
            .flatten()
            .map(|switcher| {
                div()
                    .absolute()
                    .bottom(px(16.))
                    .inset_s(px(16.), cx)
                    .child(switcher)
            });
        // A phone's status and navigation bars, a display cutout, and the soft keyboard cover
        // these edges (none on a desktop). The background is drawn beneath them and everything
        // else is kept clear of them, so the message box stays above the keyboard, or above
        // the emoji keyboard in its place.
        let insets = window.insets().effective();
        window.set_touch_area(crate::layout::touch_only().then_some(crate::layout::TOUCH_AREA));
        let foot = crate::soft_keyboard::foot(window, cx);
        let zoom = window.zoom();
        let strip = title_bar::strip(&self.title, zoom, window, cx);
        let strip_height = match strip {
            Some(_) => title_bar::height(zoom),
            None => px(0.),
        };
        gpui_kit::component::set_title_bar_height(window, strip_height, cx);
        // The menu bar's About and Settings are the account in front's, once it is in.
        let front_home = match &self.screen {
            Screen::Home {
                shown: Shown::App(home),
                ..
            } => Some(home.clone()),
            _ => None,
        };
        #[cfg(calls)]
        let full_video = crate::players::full_screen_layer(window, cx);
        #[cfg(not(calls))]
        let full_video: Option<AnyElement> = None;
        crate::menu_bar::on_window_actions(v_flex())
            .when_some(front_home, |root, home| {
                let about = home.clone();
                root.on_action(move |_: &crate::menu_bar::About, window, cx| {
                    about.update(cx, |home, cx| home.open_about(window, cx))
                })
                .on_action(
                    move |_: &crate::menu_bar::OpenSettings, window, cx| {
                        home.update(cx, |home, cx| home.open_settings(window, cx))
                    },
                )
            })
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                canvas(
                    |_, _, _| {},
                    |_, _, window, _| crate::zoom::take_the_wheel(window),
                )
                .absolute()
                .size_0(),
            )
            // Beneath everything that claims back to be put away.
            .children(back)
            .children(strip)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pt(insets.top)
                    .pr(insets.right)
                    .pb(foot)
                    .pl(insets.left)
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(content)
                            .children(switcher),
                    )
                    .child(crate::announce::announcer(cx)),
            )
            .children(crate::embed::full_screen_layer(window, cx))
            .children(full_video)
    }
}
