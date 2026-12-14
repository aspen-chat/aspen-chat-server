use crate::failure::failure_text;
use aspen_client_api::{SecondFactorMethod, TypedSecondFactor};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{
    Client, ClientOptions, LoginOutcome, MemoryDeviceCredentialStore, MemorySessionStore,
    ServerAddressError, ThreadSolver, normalize_server_url,
};
use aspen_client_io::Io;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// Whether plain `http:` may reach this machine's own addresses: in a development build alone,
/// whose server runs there.
const LOOPBACK_PLAIN_TEXT: bool = cfg!(debug_assertions);

/// Told once the session is stored.
pub struct SignedIn(pub Client);

/// Signing in to a deployment with a username and password, then a second factor when the
/// account has two-factor sign-in on. The TypeScript client's `ServerForm` and `LoginForm`.
pub struct SignIn {
    io: Io,
    server: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    step: Step,
    error: Option<SharedString>,
    pending: bool,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

enum Step {
    Password,
    /// The password was right; the account signs in with a second factor too.
    SecondFactor {
        client: Client,
        ticket: String,
        methods: Vec<SecondFactorMethod>,
        method: TypedSecondFactor,
    },
}

impl EventEmitter<SignedIn> for SignIn {}

impl SignIn {
    pub fn new(io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let server = cx.new(|cx| InputState::new(window, cx).placeholder(tr::server_placeholder()));
        let username = cx.new(|cx| InputState::new(window, cx));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let code = cx.new(|cx| InputState::new(window, cx));
        let _subscriptions = [&server, &username, &password, &code]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.submit(window, cx);
                    }
                })
            })
            .collect();
        server.update(cx, |server, cx| server.focus(window, cx));
        SignIn {
            io,
            server,
            username,
            password,
            code,
            step: Step::Password,
            error: None,
            pending: false,
            task: None,
            _subscriptions,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        match &self.step {
            Step::Password => self.sign_in(cx),
            Step::SecondFactor {
                client,
                ticket,
                method,
                ..
            } => {
                let client = client.clone();
                let ticket = ticket.clone();
                let method = *method;
                let code = self.code.read(cx).value().to_string();
                self.run(cx, async move {
                    let signed_in = client.complete_second_factor(&ticket, method, &code).await;
                    (client, signed_in.map(LoginOutcome::SignedIn))
                });
            }
        }
        let _ = window;
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let typed = self.server.read(cx).value();
        let origin = match normalize_server_url(&typed, LOOPBACK_PLAIN_TEXT) {
            Ok(origin) => origin,
            Err(refused) => {
                self.error = Some(
                    match refused {
                        ServerAddressError::Invalid => tr::invalid_server_url(),
                        ServerAddressError::Insecure => tr::insecure_server_url(),
                    }
                    .into(),
                );
                cx.notify();
                return;
            }
        };
        let client = Client::new(ClientOptions {
            base_url: origin,
            loopback_plain_text: LOOPBACK_PLAIN_TEXT,
            transport: Rc::new(self.io.clone()),
            runtime: Rc::new(self.io.clone()),
            sessions: Box::new(MemorySessionStore::default()),
            devices: Box::new(MemoryDeviceCredentialStore::default()),
            clock: None,
            solver: Rc::new(ThreadSolver),
        })
        .expect("a normalized address is one the client takes");
        let username = self.username.read(cx).value().to_string();
        let password = self.password.read(cx).value().to_string();
        self.run(cx, async move {
            let outcome = client.login(&username, &password).await;
            (client, outcome)
        });
    }

    /// Runs a step of signing in, and moves on by how it ended.
    fn run(
        &mut self,
        cx: &mut Context<Self>,
        step: impl Future<Output = (Client, Result<LoginOutcome, aspen_client_core::net::Error>)>
        + 'static,
    ) {
        self.pending = true;
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let (client, outcome) = step.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match outcome {
                    Ok(LoginOutcome::SignedIn(_)) => cx.emit(SignedIn(client)),
                    Ok(LoginOutcome::SecondFactorRequired { ticket, methods }) => {
                        let method = if methods.contains(&SecondFactorMethod::Totp) {
                            TypedSecondFactor::Totp
                        } else {
                            TypedSecondFactor::RecoveryCode
                        };
                        this.step = Step::SecondFactor {
                            client,
                            ticket,
                            methods,
                            method,
                        };
                    }
                    Err(error) => {
                        this.error = Some(failure_text(&error, client.base_url()).into());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.step = Step::Password;
        self.error = None;
        self.task = None;
        self.pending = false;
        cx.notify();
    }

    fn switch_method(&mut self, cx: &mut Context<Self>) {
        if let Step::SecondFactor { method, .. } = &mut self.step {
            *method = match method {
                TypedSecondFactor::Totp => TypedSecondFactor::RecoveryCode,
                TypedSecondFactor::RecoveryCode => TypedSecondFactor::Totp,
            };
            self.error = None;
            cx.notify();
        }
    }
}

fn field(label: String, input: &Entity<InputState>) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label.clone()))
        .child(Input::new(input).aria_label(label))
}

impl Render for SignIn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = match &self.step {
            Step::Password => v_flex()
                .gap_4()
                .child(div().text_2xl().child(tr::login_heading()))
                .child(field(tr::server_label(), &self.server))
                .child(field(tr::username_label(), &self.username))
                .child(field(tr::password_label(), &self.password))
                .child(
                    Button::new("sign-in")
                        .primary()
                        .label(if self.pending {
                            tr::signing_in()
                        } else {
                            tr::sign_in()
                        })
                        .disabled(self.pending)
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
            Step::SecondFactor {
                methods, method, ..
            } => {
                let (prompt, label, other) = match method {
                    TypedSecondFactor::Totp => (
                        tr::two_factor::totp_prompt(),
                        tr::two_factor::totp_label(),
                        tr::two_factor::use_recovery_code(),
                    ),
                    TypedSecondFactor::RecoveryCode => (
                        tr::two_factor::recovery_prompt(),
                        tr::two_factor::recovery_label(),
                        tr::two_factor::use_authenticator(),
                    ),
                };
                let can_switch = methods.contains(&SecondFactorMethod::Totp)
                    && methods.contains(&SecondFactorMethod::RecoveryCode);
                v_flex()
                    .gap_4()
                    .child(div().text_2xl().child(tr::two_factor::heading()))
                    .child(div().child(prompt))
                    .child(field(label, &self.code))
                    .child(
                        Button::new("verify")
                            .primary()
                            .label(if self.pending {
                                tr::two_factor::verifying()
                            } else {
                                tr::two_factor::verify()
                            })
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .children(can_switch.then(|| {
                        Button::new("switch-method")
                            .link()
                            .label(other)
                            .on_click(cx.listener(|this, _, _, cx| this.switch_method(cx)))
                    }))
                    .child(
                        Button::new("start-over")
                            .link()
                            .label(tr::two_factor::start_over())
                            .on_click(cx.listener(|this, _, _, cx| this.start_over(cx))),
                    )
            }
        };
        h_flex().size_full().justify_center().items_center().child(
            v_flex().w(px(360.)).gap_4().child(form).children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            ),
        )
    }
}
