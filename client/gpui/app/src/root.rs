use crate::home::Home;
use crate::saved::Saved;
use crate::sign_in::{SignIn, SignedIn};
use crate::theme::{self, Choices, Look};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{self, Client, SessionVault, Spawn, VaultBackend, VaultOpening};
use aspen_client_io::{Io, Profile};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// The window's content: opening the saved sign-ins, signing in, then the deployment signed in
/// to, until its session ends.
pub struct Root {
    io: Io,
    profile: Profile,
    /// Set once the saved sign-ins are open, or the app goes on without them.
    saved: Option<Saved>,
    screen: Screen,
    /// Redraws in the scheme the system turns to, while the reader follows the system's.
    _appearance: Subscription,
}

enum Screen {
    /// Waiting on the system's secure storage, and on a locked keyring's password prompt.
    Opening { _opening: Task<()> },
    /// The saved sign-ins cannot be read. Nothing is ever saved unencrypted in their place.
    Refused { unreadable: bool },
    SignIn {
        sign_in: Entity<SignIn>,
        _signed_in: Subscription,
    },
    Home {
        home: Entity<Home>,
        /// Holds the listener that reports the session's end, however it ends: signing out
        /// here, or the deployment refusing the refresh token.
        _session: net::Subscription,
        _ended: Task<()>,
    },
}

impl Root {
    pub fn new(io: Io, profile: Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::apply(Choices::stored(&*profile.storage), window.appearance(), cx);
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            let choices = cx.global::<Look>().choices;
            theme::apply(choices, window.appearance(), cx);
        });
        let mut root = Root {
            io,
            profile,
            saved: None,
            screen: Screen::Refused { unreadable: false },
            _appearance: appearance,
        };
        match root.profile.vault.clone() {
            Some(backend) => root.open(backend, window, cx),
            None => root.start(None, window, cx),
        }
        root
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
                match opened {
                    VaultOpening::Open(vault) => root.start(Some(vault), window, cx),
                    VaultOpening::Unavailable => {
                        root.screen = Screen::Refused { unreadable: false }
                    }
                    VaultOpening::Unreadable => root.screen = Screen::Refused { unreadable: true },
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
        self.screen = match saved.starting_server() {
            Some(server) if saved.has_session() => {
                Self::home(self.io.clone(), saved.client(server), window, cx)
            }
            _ => Self::sign_in(&saved, window, cx),
        };
        self.saved = Some(saved);
    }

    fn sign_in(saved: &Saved, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        let sign_in = cx.new(|cx| SignIn::new(saved.clone(), window, cx));
        let signed_in =
            cx.subscribe_in(&sign_in, window, |root, _, SignedIn(client), window, cx| {
                root.screen = Self::home(root.io.clone(), client.clone(), window, cx);
                cx.notify();
            });
        Screen::SignIn {
            sign_in,
            _signed_in: signed_in,
        }
    }

    fn home(io: Io, client: Client, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        let (ended, mut ends) = mpsc::unbounded();
        let session = client.subscribe(Rc::new(move |session| {
            if session.is_none() {
                let _ = ended.unbounded_send(());
            }
        }));
        let ended = cx.spawn_in(window, async move |root, cx| {
            if ends.next().await.is_some() {
                let _ = root.update_in(cx, |root, window, cx| {
                    let saved = root.saved.clone().expect("Home follows opening");
                    root.screen = Self::sign_in(&saved, window, cx);
                    cx.notify();
                });
            }
        });
        Screen::Home {
            home: cx.new(|cx| Home::new(io, client, window, cx)),
            _session: session,
            _ended: ended,
        }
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
                    .max_w(rems(28.))
                    .gap_3()
                    .items_center()
                    .text_center()
                    .child(div().text_lg().font_semibold().child(heading))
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
                            .child(Button::new("go-on").label(other).on_click(cx.listener(
                                move |root, _, window, cx| {
                                    root.go_on(unreadable, window, cx);
                                    cx.notify();
                                },
                            ))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.screen {
            Screen::Opening { .. } => v_flex()
                .size_full()
                .justify_center()
                .items_center()
                .child(tr::saved_sign_ins::opening())
                .into_any_element(),
            Screen::Refused { unreadable } => self.refused(*unreadable, cx),
            Screen::SignIn { sign_in, .. } => sign_in.clone().into_any_element(),
            Screen::Home { home, .. } => home.clone().into_any_element(),
        };
        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(content)
    }
}
