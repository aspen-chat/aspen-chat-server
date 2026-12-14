use crate::home::Home;
use crate::sign_in::{SignIn, SignedIn};
use aspen_client_core::net::{self, Client};
use aspen_client_io::Io;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::rc::Rc;

/// The window's content: signing in, then the deployment signed in to, until its session ends.
pub struct Root {
    io: Io,
    screen: Screen,
}

enum Screen {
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
    pub fn new(io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Root {
            screen: Self::sign_in(&io, window, cx),
            io,
        }
    }

    fn sign_in(io: &Io, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        let sign_in = cx.new(|cx| SignIn::new(io.clone(), window, cx));
        let signed_in =
            cx.subscribe_in(&sign_in, window, |root, _, SignedIn(client), window, cx| {
                root.screen = Self::home(client.clone(), window, cx);
                cx.notify();
            });
        Screen::SignIn {
            sign_in,
            _signed_in: signed_in,
        }
    }

    fn home(client: Client, window: &mut Window, cx: &mut Context<Self>) -> Screen {
        let (ended, mut ends) = mpsc::unbounded();
        let session = client.subscribe(Rc::new(move |session| {
            if session.is_none() {
                let _ = ended.unbounded_send(());
            }
        }));
        let ended = cx.spawn_in(window, async move |root, cx| {
            if ends.next().await.is_some() {
                let _ = root.update_in(cx, |root, window, cx| {
                    root.screen = Self::sign_in(&root.io, window, cx);
                    cx.notify();
                });
            }
        });
        Screen::Home {
            home: cx.new(|cx| Home::new(client, window, cx)),
            _session: session,
            _ended: ended,
        }
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(match &self.screen {
                Screen::SignIn { sign_in, .. } => sign_in.clone().into_any_element(),
                Screen::Home { home, .. } => home.clone().into_any_element(),
            })
    }
}
