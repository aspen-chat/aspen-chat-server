//! The screens shown while no one is signed in: choosing the deployment where the app has none of
//! its own, then its welcome above the sign-in form, ending with the notice that Aspen is not for
//! minors and the deployment's Privacy Policy and Terms of Use. Below the welcome is one form at a
//! time: signing in, creating an account, resetting a password, the account an identity
//! provider's first sign-in offers, or a sign-in code opened as a link. The TypeScript client's
//! `ServerGate` (`App.tsx`), `SignedOut` (`RootLayout.tsx`), `AuthForms`, and `InsecurePage`;
//! `client/docs/architecture/sign-in.md` describes them.

use crate::device_link::{Left, Taking, caution};
use crate::layout::BesideLarge as _;
use crate::new_account::{ProviderAccount, Register};
use crate::pages::{self, Page};
use crate::password_reset::PasswordReset;
use crate::provider_return::Returning;
use crate::saved::{LOOPBACK_PLAIN_TEXT, Saved};
use crate::server_form::{ServerForm, ServerFormEvent};
use crate::sign_in::SignIn;
use crate::spoken::said;
use crate::welcome::{ChangeServer, Welcome, aspen_icon, icon_size};
use aspen_client_api::{AccountOffer, DocumentKind, SecondFactorMethod};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{self, Client, PendingAccount, host_of};
use aspen_client_core::route::{app_link, aspen_link, home_host};
use aspen_client_core::signed_out::StartingServer;
use aspen_client_markup::links::{AspenLink, PageRoute, SelfLinkTarget, SelfRoute};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// Told once a session is stored, however it was made: a password, a passkey, an identity
/// provider, another device, or a new account.
pub struct SignedIn(pub Client);

/// Where a signed-out form sends its person next.
pub enum Go {
    /// Back to signing in, saying what was done, or why it was left.
    SignIn {
        notice: Option<String>,
        error: Option<String>,
    },
    Register,
    ResetPassword,
    /// The second factor an identity provider's sign-in owes, as after a password.
    SecondFactor {
        ticket: String,
        methods: Vec<SecondFactorMethod>,
    },
    /// The account an identity provider's first sign-in offers to make.
    ProviderAccount {
        offer: AccountOffer,
        account: PendingAccount,
    },
}

pub struct SignedOut {
    saved: Saved,
    /// The deployment chosen, once one is.
    server: Option<String>,
    /// A sign-in code opened as a link before any deployment was chosen, opened once the
    /// deployment it names is.
    held_link: Option<(String, String)>,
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
        form: Form,
        _welcome: Subscription,
        /// Follows the form's [`Go`], or its leaving.
        _form: Option<Subscription>,
        /// Holds the listener told when a session is stored.
        _session: net::Subscription,
        _signing_in: Task<()>,
    },
}

/// The form below a deployment's welcome.
enum Form {
    SignIn(Entity<SignIn>),
    Register(Entity<Register>),
    ResetPassword(Entity<PasswordReset>),
    ProviderAccount(Entity<ProviderAccount>),
    /// Claiming the flow an identity provider sent the web build's page back from.
    Returning(Entity<Returning>),
    /// A sign-in code opened as a link, which replaces the forms until its person leaves it.
    DeviceLink(Entity<Taking>),
    /// A sign-in code naming another deployment: moving there waits for the person to agree,
    /// shown its host, since anyone can make a code naming any server. Nothing is sent to that
    /// server before.
    Switch {
        server: String,
        id: String,
    },
}

impl EventEmitter<SignedIn> for SignedOut {}

impl SignedOut {
    pub fn new(saved: Saved, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut signed_out = SignedOut {
            saved,
            server: None,
            held_link: None,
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
                    if let Some((server, id)) = signed_out.held_link.take()
                        && server == *origin
                    {
                        signed_out.take_link(server, id, window, cx);
                    }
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
        let changing = cx.subscribe_in(
            &welcome,
            window,
            |signed_out, _, ChangeServer, window, cx| {
                signed_out.choose_server(window, cx);
                cx.notify();
            },
        );
        let (stored, mut storing) = mpsc::unbounded();
        let session = client.subscribe(Rc::new(move |session| {
            if session.is_some() {
                let _ = stored.unbounded_send(());
            }
        }));
        let signed_in = client.clone();
        let signing_in = cx.spawn(async move |signed_out, cx| {
            if storing.next().await.is_some() {
                let _ = signed_out.update(cx, |_, cx| cx.emit(SignedIn(signed_in)));
            }
        });
        let (form, subscription) = self.sign_in_form(&client, None, None, window, cx);
        self.server = Some(origin);
        self.view = View::Server {
            client,
            welcome,
            form,
            _welcome: changing,
            _form: Some(subscription),
            _session: session,
            _signing_in: signing_in,
        };
    }

    fn sign_in_form(
        &mut self,
        client: &Client,
        notice: Option<String>,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Form, Subscription) {
        let io = self.saved.io.clone();
        let client = client.clone();
        let form = cx.new(|cx| SignIn::new(client, io, notice, error, window, cx));
        let subscription = self.follow(&form, window, cx);
        (Form::SignIn(form), subscription)
    }

    /// Moves to the form `go` names when `form` says to.
    fn follow<T: EventEmitter<Go>>(
        &mut self,
        form: &Entity<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(form, window, |signed_out, _, go: &Go, window, cx| {
            signed_out.go(go, window, cx);
            cx.notify();
        })
    }

    fn go(&mut self, go: &Go, window: &mut Window, cx: &mut Context<Self>) {
        let View::Server { client, .. } = &self.view else {
            return;
        };
        let client = client.clone();
        let (form, subscription) = match go {
            Go::SignIn { notice, error } => {
                self.sign_in_form(&client, notice.clone(), error.clone(), window, cx)
            }
            Go::SecondFactor { ticket, methods } => {
                let (form, subscription) = self.sign_in_form(&client, None, None, window, cx);
                if let Form::SignIn(sign_in) = &form {
                    let (ticket, methods) = (ticket.clone(), methods.clone());
                    sign_in.update(cx, |sign_in, _| sign_in.ask_second_factor(ticket, methods));
                }
                (form, subscription)
            }
            Go::Register => {
                let form = cx.new(|cx| Register::new(client, None, window, cx));
                let subscription = self.follow(&form, window, cx);
                (Form::Register(form), subscription)
            }
            Go::ResetPassword => {
                let form = cx.new(|cx| PasswordReset::new(client, window, cx));
                let subscription = self.follow(&form, window, cx);
                (Form::ResetPassword(form), subscription)
            }
            Go::ProviderAccount { offer, account } => {
                let (offer, account) = (offer.clone(), account.clone());
                let form = cx.new(|cx| ProviderAccount::new(client, offer, account, window, cx));
                let subscription = self.follow(&form, window, cx);
                (Form::ProviderAccount(form), subscription)
            }
        };
        self.show_form(form, Some(subscription));
    }

    fn show_form(&mut self, shown: Form, subscription: Option<Subscription>) {
        if let View::Server { form, _form, .. } = &mut self.view {
            *form = shown;
            *_form = subscription;
        }
    }

    /// Opens `url`, a link the system handed the app, where it opens while no one is signed in:
    /// a sign-in code, and a registration link for the deployment chosen, whose create-account
    /// form it fills in. `false` for a link that waits for a session, a registration link among
    /// them.
    pub fn open_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let homes: Vec<String> = self
            .server
            .as_deref()
            .and_then(home_host)
            .into_iter()
            .collect();
        let Some(link) = app_link(url).and_then(|url| aspen_link(url, &homes, LOOPBACK_PLAIN_TEXT))
        else {
            return false;
        };
        match link {
            AspenLink::DeviceLink { server, id } => self.open_device_link(server, id, window, cx),
            // Held still once its form shows: signed in, the app opens the community invite a
            // dual invite carries, as an account made from it lands there (`RegisterLanding`).
            AspenLink::Registration { code, domain } => {
                if domain.is_none_or(|domain| homes.contains(&domain)) {
                    self.open_register(Some(code), window, cx);
                }
                false
            }
            // An invite naming its deployment, even the one chosen, may be joined from an account
            // anywhere, as `SignedOut` tells for any `?at=`.
            AspenLink::Invite {
                domain: Some(domain),
                ..
            } => {
                self.tell_invite_on(&domain, window, cx);
                false
            }
            AspenLink::Invite { .. } | AspenLink::Channel { .. } | AspenLink::Dm { .. } => false,
        }
    }

    /// Says on the sign-in form that an invite held for after signing in is to a community on
    /// `domain`, which an account anywhere can join (`inviteOnDomain`).
    fn tell_invite_on(&mut self, domain: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.go(
            &Go::SignIn {
                notice: Some(tr::invite_on_domain(domain)),
                error: None,
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Opens `route`, read from the address of the web build's page, where it opens while no
    /// one is signed in (`RootLayout`'s `SignedOut`): the create-account form, a sign-in code,
    /// the return from an identity provider, and the documents and attributions. An invite naming
    /// its deployment says it opens once signed in, wherever the account is. `false` for a route
    /// that waits for a session.
    pub fn open_page(
        &mut self,
        route: &PageRoute,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match route {
            PageRoute::Register { invite } => self.open_register(invite.clone(), window, cx),
            PageRoute::DeviceLink { server, id } => {
                self.open_device_link(server.clone(), id.clone(), window, cx)
            }
            PageRoute::ProviderReturn(returned) => {
                let View::Server { client, .. } = &self.view else {
                    return false;
                };
                let (client, io, returned) =
                    (client.clone(), self.saved.io.clone(), returned.clone());
                let form = cx.new(|cx| Returning::new(client, io, returned, cx));
                let subscription = self.follow(&form, window, cx);
                self.show_form(Form::Returning(form), Some(subscription));
                cx.notify();
                true
            }
            PageRoute::Privacy => self.open_document(DocumentKind::PrivacyPolicy, window, cx),
            PageRoute::Terms => self.open_document(DocumentKind::TermsOfUse, window, cx),
            PageRoute::Route(SelfLinkTarget {
                route: SelfRoute::Attributions,
                ..
            }) => {
                pages::open_soon(Page::Attributions, window, cx);
                true
            }
            PageRoute::Route(SelfLinkTarget {
                domain: Some(domain),
                route: SelfRoute::Invite { .. },
            }) => {
                self.tell_invite_on(domain, window, cx);
                false
            }
            PageRoute::Route(_)
            | PageRoute::StarterThread { .. }
            | PageRoute::Activity
            | PageRoute::Saved => false,
        }
    }

    /// Shows the deployment chosen's document `kind`.
    fn open_document(&mut self, kind: DocumentKind, window: &mut Window, cx: &mut App) -> bool {
        let View::Server { client, .. } = &self.view else {
            return false;
        };
        let client = client.clone();
        pages::open_soon(Page::Document { kind, client }, window, cx);
        true
    }

    /// Opens the sign-in code `id` of `server`, once a deployment is chosen.
    fn open_device_link(
        &mut self,
        server: String,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match &self.view {
            View::Insecure(_) => return false,
            View::Choosing { form, .. } => {
                form.update(cx, |form, cx| form.offer(server.clone(), window, cx));
                self.held_link = Some((server, id));
            }
            View::Server { client, .. }
                if client.base_url() != server && !self.saved.server_is_fixed() =>
            {
                self.show_form(Form::Switch { server, id }, None);
            }
            View::Server { .. } => self.take_link(server, id, window, cx),
        }
        cx.notify();
        true
    }

    /// Shows the create-account form of the deployment chosen, filled with the registration
    /// invite `code`.
    fn open_register(
        &mut self,
        code: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let View::Server { client, .. } = &self.view else {
            return false;
        };
        let client = client.clone();
        let form = cx.new(|cx| Register::new(client, code, window, cx));
        let subscription = self.follow(&form, window, cx);
        self.show_form(Form::Register(form), Some(subscription));
        cx.notify();
        true
    }

    /// Shows the sign-in code `id` of `server` in place of the forms.
    fn take_link(
        &mut self,
        server: String,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let View::Server { client, .. } = &self.view else {
            return;
        };
        let (client, io) = (client.clone(), self.saved.io.clone());
        let taking = cx.new(|cx| Taking::new(client, io, server, id, None, false, window, cx));
        let subscription = cx.subscribe_in(&taking, window, |signed_out, _, Left, window, cx| {
            signed_out.go(
                &Go::SignIn {
                    notice: None,
                    error: None,
                },
                window,
                cx,
            );
            cx.notify();
        });
        self.show_form(Form::DeviceLink(taking), Some(subscription));
    }

    /// Moves to `server`, which a sign-in code named, and shows the code there.
    fn switch(&mut self, server: String, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.saved.remember_server(&server);
        self.show_server(server.clone(), window, cx);
        self.take_link(server, id, window, cx);
        cx.notify();
    }

    fn switch_prompt(&self, server: &str, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let here = self.server.as_deref().map(host_of).unwrap_or_default();
        let host = host_of(server);
        let (server, id) = (server.to_owned(), id.to_owned());
        v_flex()
            .w_full()
            .max_w(rems(24.))
            .gap_4()
            .child(
                said(
                    "device-link-switch-prompt",
                    tr::device_link::switch_server_prompt(&host, here),
                )
                .font_weight(FontWeight::MEDIUM)
                .test_support(),
            )
            .child(caution(
                "device-link-switch-warning",
                tr::device_link::switch_server_warning(),
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .justify_end()
                    .child(
                        Button::new("device-link-switch-back")
                            .outline()
                            .beside_large()
                            .label(tr::device_link::back())
                            .on_click(cx.listener(|signed_out, _, window, cx| {
                                signed_out.go(
                                    &Go::SignIn {
                                        notice: None,
                                        error: None,
                                    },
                                    window,
                                    cx,
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("device-link-switch")
                            .primary()
                            .large()
                            .label(tr::device_link::switch_server(host))
                            .on_click(cx.listener(move |signed_out, _, window, cx| {
                                signed_out.switch(server.clone(), id.clone(), window, cx)
                            })),
                    ),
            )
            .into_any_element()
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
                form,
                ..
            } => (
                v_flex()
                    .w_full()
                    .gap_4()
                    .items_center()
                    .child(welcome.clone())
                    .child(match form {
                        Form::SignIn(form) => form.clone().into_any_element(),
                        Form::Register(form) => form.clone().into_any_element(),
                        Form::ResetPassword(form) => form.clone().into_any_element(),
                        Form::ProviderAccount(form) => form.clone().into_any_element(),
                        Form::Returning(form) => form.clone().into_any_element(),
                        Form::DeviceLink(taking) => v_flex()
                            .w_full()
                            .max_w(rems(24.))
                            .gap_4()
                            .child(crate::sign_in::title(
                                "device-link-heading",
                                tr::device_link::screen_heading(),
                            ))
                            .child(taking.clone())
                            .into_any_element(),
                        Form::Switch { server, id } => self.switch_prompt(server, id, cx),
                    })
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
