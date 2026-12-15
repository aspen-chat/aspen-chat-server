//! The screens shown while no one is signed in: choosing the deployment where the app has none of
//! its own, then its welcome above the sign-in form, ending with the notice that Aspen is not for
//! minors and the deployment's Privacy Policy and Terms of Use. The TypeScript client's
//! `ServerGate` (`App.tsx`), `SignedOut` (`RootLayout.tsx`), and `InsecurePage`;
//! `client/docs/architecture/sign-in.md` describes them.

use crate::pages::{self, Page};
use crate::saved::Saved;
use crate::server_form::{ServerForm, ServerFormEvent};
use crate::sign_in::{SignIn, SignedIn};
use crate::spoken::said;
use crate::welcome::{ChangeServer, Welcome, aspen_icon, icon_size};
use aspen_client_api::DocumentKind;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, host_of};
use aspen_client_core::signed_out::StartingServer;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;

pub struct SignedOut {
    saved: Saved,
    /// The deployment chosen, once one is.
    server: Option<String>,
    view: View,
}

enum View {
    /// The page the app runs in was opened at this origin, which it may not reach.
    Insecure(String),
    Choosing {
        form: Entity<ServerForm>,
        _form: Subscription,
    },
    Server {
        /// The chosen deployment's, which its policies are read through too.
        client: Client,
        welcome: Entity<Welcome>,
        sign_in: Entity<SignIn>,
        _subscriptions: [Subscription; 2],
    },
}

impl EventEmitter<SignedIn> for SignedOut {}

impl SignedOut {
    pub fn new(saved: Saved, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut signed_out = SignedOut {
            saved,
            server: None,
            view: View::Insecure(String::new()),
        };
        match signed_out.saved.starting_server() {
            StartingServer::Known(origin) => signed_out.show_server(origin, window, cx),
            StartingServer::Ask => signed_out.choose_server(window, cx),
            StartingServer::InsecurePage(origin) => signed_out.view = View::Insecure(origin),
        }
        signed_out
    }

    /// Asks for a deployment, with a way back to the one chosen before when there is one. The
    /// field starts empty either way.
    fn choose_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| ServerForm::new(self.server.is_some(), window, cx));
        let subscription = cx.subscribe_in(&form, window, |signed_out, _, event, window, cx| {
            match event {
                ServerFormEvent::Chosen(origin) => {
                    signed_out.saved.remember_server(origin);
                    signed_out.show_server(origin.clone(), window, cx);
                }
                ServerFormEvent::Cancelled => {
                    let origin = signed_out
                        .server
                        .clone()
                        .expect("only a chosen server is left");
                    signed_out.show_server(origin, window, cx);
                }
            }
            cx.notify();
        });
        self.view = View::Choosing {
            form,
            _form: subscription,
        };
    }

    fn show_server(&mut self, origin: String, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.saved.client(origin.clone());
        let offers_change = !self.saved.server_is_fixed();
        let saved = self.saved.clone();
        let welcome = cx.new(|cx| Welcome::new(saved, client.clone(), offers_change, cx));
        let sign_in = cx.new(|cx| SignIn::new(client.clone(), window, cx));
        let changing = cx.subscribe_in(
            &welcome,
            window,
            |signed_out, _, ChangeServer, window, cx| {
                signed_out.choose_server(window, cx);
                cx.notify();
            },
        );
        let signed_in = cx.subscribe(&sign_in, |_, _, SignedIn(client), cx| {
            cx.emit(SignedIn(client.clone()));
        });
        self.server = Some(origin);
        self.view = View::Server {
            client,
            welcome,
            sign_in,
            _subscriptions: [changing, signed_in],
        };
    }

    /// The deployment's Privacy Policy and Terms of Use, offered whether or not it has published
    /// them, since the page says when it has not. Each opens in place of this screen.
    fn policies(client: &Client, cx: &App) -> impl IntoElement {
        let link = |id: &'static str, label: String, kind: DocumentKind| {
            let client = client.clone();
            Button::new(id)
                .link()
                .label(label)
                .on_click(move |_, window, cx| {
                    let client = client.clone();
                    pages::open(Page::Document { kind, client }, window, cx)
                })
        };
        h_flex()
            .id("policies")
            .role(Role::Navigation)
            .aria_label(tr::documents::links_label())
            .flex_wrap()
            .justify_center()
            .gap_x_4()
            .gap_y_1()
            .text_sm()
            .text_color(cx.theme().link)
            .child(link(
                "privacy-policy",
                tr::documents::privacy_policy(),
                DocumentKind::PrivacyPolicy,
            ))
            .child(link(
                "terms-of-use",
                tr::documents::terms_of_use(),
                DocumentKind::TermsOfUse,
            ))
            .test_support()
    }

    /// That Aspen has no child safety features and is not for minors, at the foot of every screen
    /// someone signs in or creates an account on.
    fn child_safety(cx: &App) -> impl IntoElement {
        said("child-safety", tr::age_gate::child_safety())
            .max_w(rems(28.))
            .text_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .test_support()
    }

    /// In place of the app when the page it runs in was opened at an origin it may not reach:
    /// that origin is the only deployment it could use, so asking for another would offer a
    /// choice with no answer.
    fn insecure(origin: &str, window: &mut Window, cx: &mut App) -> AnyElement {
        v_flex()
            .w_full()
            .max_w(rems(28.))
            .gap_4()
            .items_center()
            .text_center()
            .child(aspen_icon(icon_size(window), cx))
            .child(
                div()
                    .id("insecure-heading")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(tr::insecure_page::heading())
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr::insecure_page::heading())
                    .test_support(),
            )
            .child(said("insecure-body", tr::insecure_page::body(host_of(origin))).test_support())
            .into_any_element()
    }
}

impl Render for SignedOut {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (content, footer) = match &self.view {
            View::Insecure(origin) => (Self::insecure(origin, window, cx), None),
            View::Choosing { form, .. } => (form.clone().into_any_element(), None),
            View::Server {
                client,
                welcome,
                sign_in,
                ..
            } => (
                v_flex()
                    .w_full()
                    .gap_4()
                    .items_center()
                    .child(welcome.clone())
                    .child(sign_in.clone())
                    .into_any_element(),
                Some(
                    v_flex()
                        .gap_3()
                        .items_center()
                        .child(Self::child_safety(cx))
                        .child(Self::policies(client, cx)),
                ),
            ),
        };
        div()
            .id("signed-out")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .min_h_full()
                    .w_full()
                    .p_6()
                    .gap_4()
                    .items_center()
                    .child(
                        v_flex()
                            .w_full()
                            .flex_1()
                            .justify_center()
                            .items_center()
                            .child(content),
                    )
                    .children(footer),
            )
    }
}
