use crate::failure::failure_text;
use crate::fonts::{CodeFont as _, Tracking as _};
use crate::handoff::{self, Passkeys};
use crate::icons::Icon;
use crate::manage::field_label;
use crate::signed_out::Go;
use crate::spoken::heading;
use aspen_client_api::{
    IdentityProviderPurpose, OfferedIdentityProvider, PasskeyPurpose, ProblemCode,
    SecondFactorMethod, TypedSecondFactor,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{
    Client, Error, LoginOutcome, PasskeyRequest, ProviderOutcome, offered_providers,
};
use aspen_client_io::Io;
use aspen_wire::IdentityProviderId;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Signing in to a deployment: a username and password, then a second factor when the account
/// has two-factor sign-in on; or a passkey; or an identity provider, which may ask for a second
/// factor in the same way, or for a new account's name; or another device's code. Where the
/// deployment sends email, a forgotten password is reset by a code mailed to the account's
/// address. The TypeScript client's `LoginForm`. A session made any of these ways is stored by
/// the client, which the signed-out screen follows.
pub struct SignIn {
    client: Client,
    io: Io,
    username: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    step: Step,
    /// Something done that the reader returned from, such as a password reset.
    notice: Option<String>,
    error: Option<SharedString>,
    pending: Pending,
    /// Whether the deployment sends email, so a forgotten password can be reset.
    resets_by_email: bool,
    /// How this build reaches the deployment's passkeys; `None` while unknown, and where it
    /// cannot or the deployment takes none.
    passkeys: Option<Passkeys>,
    providers: Vec<OfferedIdentityProvider>,
    task: Option<Task<()>>,
    _reading: [Task<()>; 2],
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, PartialEq)]
enum Pending {
    Nothing,
    Password,
    /// Waiting for the passkey ceremony.
    Passkey,
    /// Waiting for the browser an identity provider was opened in, or for this page to leave
    /// for it.
    Provider(IdentityProviderId),
}

enum Step {
    Password,
    /// The password, or the identity provider, was right; the account signs in with a second
    /// factor too.
    SecondFactor {
        ticket: String,
        methods: Vec<SecondFactorMethod>,
        method: TypedSecondFactor,
    },
}

/// How a step of signing in ended.
enum Ended {
    /// Signed in, or backed out of: the client holds the session, if any.
    Settled,
    SecondFactor {
        ticket: String,
        methods: Vec<SecondFactorMethod>,
    },
    AccountRequired(Go),
}

impl EventEmitter<Go> for SignIn {}

impl SignIn {
    pub fn new(
        client: Client,
        io: Io,
        notice: Option<String>,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let username = cx.new(|cx| InputState::new(window, cx));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let code = cx.new(|cx| InputState::new(window, cx).spell_check(false));
        let _subscriptions = [&username, &password, &code]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.submit(cx),
                        // What was refused is being corrected: the refusal no longer applies.
                        InputEvent::Change => {
                            if this.error.take().is_some() {
                                cx.notify();
                            }
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    }
                })
            })
            .collect();
        username.update(cx, |username, cx| username.focus(window, cx));
        let (profile, methods) = (client.clone(), client.clone());
        let runs_providers = handoff::runs_providers(&io);
        let methods_io = io.clone();
        // Read apart, so the form offers resetting by email without waiting for a device
        // credential, which the ways to sign in may need first.
        let reading = [
            cx.spawn(async move |this, cx| {
                let Ok(profile) = profile.deployment_profile().await else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    this.resets_by_email = profile.email.is_some_and(|email| email.available);
                    cx.notify();
                });
            }),
            cx.spawn(async move |this, cx| {
                let methods = match methods.auth_methods().await {
                    Ok(methods) => methods,
                    Err(error) => return log::warn!("reading the ways to sign in failed: {error}"),
                };
                let _ = this.update(cx, |this, cx| {
                    this.passkeys = Passkeys::of(&methods_io, &methods);
                    if runs_providers {
                        this.providers = offered_providers(&methods).to_vec();
                    }
                    cx.notify();
                });
            }),
        ];
        SignIn {
            client,
            io,
            username,
            password,
            code,
            step: Step::Password,
            notice,
            error: error.map(Into::into),
            pending: Pending::Nothing,
            resets_by_email: false,
            passkeys: None,
            providers: Vec::new(),
            task: None,
            _reading: reading,
            _subscriptions,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.pending != Pending::Nothing {
            return;
        }
        let client = self.client.clone();
        match &self.step {
            Step::Password => {
                let username = self.username.read(cx).value().to_string();
                let password = self.password.read(cx).value().to_string();
                self.run(Pending::Password, cx, async move {
                    Ok(match client.login(&username, &password).await? {
                        LoginOutcome::SignedIn(_) => Ended::Settled,
                        LoginOutcome::SecondFactorRequired { ticket, methods } => {
                            Ended::SecondFactor { ticket, methods }
                        }
                    })
                });
            }
            Step::SecondFactor { ticket, method, .. } => {
                let ticket = ticket.clone();
                let method = *method;
                let code = self.code.read(cx).value().to_string();
                self.run(Pending::Password, cx, async move {
                    client
                        .complete_second_factor(&ticket, method, &code)
                        .await?;
                    Ok(Ended::Settled)
                });
            }
        }
    }

    /// Signs in with a passkey, or finishes a second factor with one.
    fn passkey(&mut self, cx: &mut Context<Self>) {
        let Some(passkeys) = self.passkeys else {
            return;
        };
        if self.pending != Pending::Nothing {
            return;
        }
        let ticket = match &self.step {
            Step::Password => None,
            Step::SecondFactor { ticket, .. } => Some(ticket.clone()),
        };
        let (client, io, open) = (self.client.clone(), self.io.clone(), handoff::browser(cx));
        self.run(Pending::Passkey, cx, async move {
            let request = PasskeyRequest {
                purpose: PasskeyPurpose::SignIn,
                name: None,
                ticket,
            };
            handoff::run_passkey(passkeys, &client, &io, request, open).await?;
            Ok(Ended::Settled)
        });
    }

    fn provider(&mut self, provider: IdentityProviderId, cx: &mut Context<Self>) {
        if self.pending != Pending::Nothing {
            return;
        }
        let Some(name) = self
            .providers
            .iter()
            .find(|offered| offered.id == provider)
            .map(|offered| offered.name.clone())
        else {
            return;
        };
        let (client, io, open) = (self.client.clone(), self.io.clone(), handoff::browser(cx));
        let flow = handoff::ProviderFlow {
            provider,
            provider_name: name,
            purpose: IdentityProviderPurpose::SignIn,
        };
        let here = handoff::here(&io);
        self.run(Pending::Provider(provider), cx, async move {
            let outcome = handoff::run_provider(&client, &io, flow, here, open).await?;
            Ok(match outcome {
                Some(ProviderOutcome::SecondFactorRequired { ticket, methods }) => {
                    Ended::SecondFactor { ticket, methods }
                }
                Some(ProviderOutcome::AccountRequired { offer, account }) => {
                    Ended::AccountRequired(Go::ProviderAccount { offer, account })
                }
                // A sign-in's flow ends in one of those, or signed in; the others answer a link
                // or a verification, which this screen never starts.
                Some(
                    ProviderOutcome::SignedIn
                    | ProviderOutcome::Linked(_)
                    | ProviderOutcome::Reauthenticated,
                )
                | None => Ended::Settled,
            })
        });
    }

    /// Asks for the second factor the sign-in `ticket` stands for, by one of `methods`.
    pub fn ask_second_factor(&mut self, ticket: String, methods: Vec<SecondFactorMethod>) {
        let method = if methods.contains(&SecondFactorMethod::Totp) {
            TypedSecondFactor::Totp
        } else {
            TypedSecondFactor::RecoveryCode
        };
        self.step = Step::SecondFactor {
            ticket,
            methods,
            method,
        };
    }

    /// Runs a step of signing in, and moves on by how it ended.
    fn run(
        &mut self,
        pending: Pending,
        cx: &mut Context<Self>,
        step: impl Future<Output = Result<Ended, Error>> + 'static,
    ) {
        self.pending = pending;
        self.error = None;
        self.notice = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let ended = step.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = Pending::Nothing;
                match ended {
                    Ok(Ended::Settled) => {}
                    Ok(Ended::SecondFactor { ticket, methods }) => {
                        this.ask_second_factor(ticket, methods);
                    }
                    Ok(Ended::AccountRequired(go)) => cx.emit(go),
                    // The ticket expired or was used: the password has to be given again.
                    Err(error)
                        if error.is(ProblemCode::InvalidToken)
                            && matches!(this.step, Step::SecondFactor { .. }) =>
                    {
                        this.step = Step::Password;
                        this.error = Some(failure_text(&error, this.client.base_url()).into());
                    }
                    Err(error) => {
                        this.error = Some(failure_text(&error, this.client.base_url()).into());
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
        self.pending = Pending::Nothing;
        cx.notify();
    }

    fn switch_method(&mut self, cx: &mut Context<Self>) {
        if let Step::SecondFactor { method, .. } = &mut self.step {
            *method = match method {
                TypedSecondFactor::Totp => TypedSecondFactor::RecoveryCode,
                // Never held: this client chooses the method, from those it knows.
                TypedSecondFactor::RecoveryCode | TypedSecondFactor::Unrecognized => {
                    TypedSecondFactor::Totp
                }
            };
            self.error = None;
            cx.notify();
        }
    }

    fn password_step(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.pending != Pending::Nothing;
        v_flex()
            .gap_4()
            .child(title("login-heading", tr::login_heading()))
            .child(field(tr::username_label(), Input::new(&self.username)))
            .child(field(tr::password_label(), Input::new(&self.password)))
            .children(
                self.notice
                    .clone()
                    .filter(|_| self.error.is_none())
                    .map(|notice| {
                        div()
                            .id("sign-in-notice")
                            .role(Role::Status)
                            .aria_label(notice.clone())
                            .rounded_md()
                            .bg(cx.theme().accent)
                            .px_3()
                            .py_2()
                            .text_sm()
                            .child(notice)
                            .test_support()
                    }),
            )
            .children(self.error_line(cx))
            .child(
                Button::new("sign-in")
                    .primary()
                    .large()
                    .label(if self.pending == Pending::Password {
                        tr::signing_in()
                    } else {
                        tr::sign_in()
                    })
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
            .when(self.resets_by_email, |step| {
                step.child(
                    h_flex().child(
                        Button::new("forgot-password")
                            .link()
                            .label(tr::email::forgot_password())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::ResetPassword))),
                    ),
                )
            })
            .child(divider(cx))
            .when(self.passkeys.is_some(), |step| {
                step.child(
                    Button::new("sign-in-passkey")
                        .outline()
                        .large()
                        .icon(Icon::Key.sized(18.))
                        .label(match self.passkeys {
                            Some(passkeys) if self.pending == Pending::Passkey => {
                                passkeys.waiting()
                            }
                            Some(_) | None => tr::sign_in_with_passkey(),
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.passkey(cx))),
                )
            })
            .children(self.providers.iter().enumerate().map(|(at, provider)| {
                let id = provider.id;
                let waiting = self.pending == Pending::Provider(id);
                Button::new(("sign-in-provider", at))
                    .outline()
                    .large()
                    .icon(Icon::SignIn.sized(18.))
                    .label(if waiting {
                        handoff::provider_waiting(&provider.name)
                    } else {
                        tr::identity_providers::continue_with(&provider.name)
                    })
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.provider(id, cx)))
            }))
            .child(
                crate::device_link::other_device_buttons(&self.client, &self.io)
                    // Each as wide as the other ways in.
                    .flex_col()
                    .flex_nowrap()
                    .items_stretch(),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .text_sm()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr::no_account_yet()),
                    )
                    .child(
                        Button::new("create-account")
                            .link()
                            .label(tr::create_account())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::Register))),
                    ),
            )
    }

    fn second_factor_step(
        &self,
        methods: &[SecondFactorMethod],
        method: TypedSecondFactor,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.pending != Pending::Nothing;
        let (prompt, label, other) = match method {
            // Never held: this client chooses the method, from those it knows.
            TypedSecondFactor::Totp | TypedSecondFactor::Unrecognized => (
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
        let typed = methods.contains(&SecondFactorMethod::Totp)
            || methods.contains(&SecondFactorMethod::RecoveryCode);
        let can_switch = methods.contains(&SecondFactorMethod::Totp)
            && methods.contains(&SecondFactorMethod::RecoveryCode);
        let passkey = methods
            .contains(&SecondFactorMethod::Passkey)
            .then_some(self.passkeys)
            .flatten();
        v_flex()
            .gap_4()
            .child(title("two-factor-heading", tr::two_factor::heading()))
            .when(typed, |step| {
                step.child(div().child(prompt))
                    // A code, in the code font, as the TypeScript client's is (`font-mono`), an
                    // authenticator's spaced apart (`tracking-widest`).
                    .child(field(
                        label,
                        Input::new(&self.code).code_font(cx).when(
                            match method {
                                TypedSecondFactor::Totp | TypedSecondFactor::Unrecognized => true,
                                TypedSecondFactor::RecoveryCode => false,
                            },
                            |input| input.tracking_widest(),
                        ),
                    ))
            })
            .children(self.error_line(cx))
            .when(typed, |step| {
                step.child(
                    Button::new("verify")
                        .primary()
                        .large()
                        .label(if self.pending == Pending::Password {
                            tr::two_factor::verifying()
                        } else {
                            tr::two_factor::verify()
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
            })
            .when_some(passkey, |step, passkeys| {
                step.child(
                    Button::new("verify-passkey")
                        .outline()
                        .large()
                        .icon(Icon::Key.sized(18.))
                        .label(if self.pending == Pending::Passkey {
                            passkeys.waiting()
                        } else {
                            tr::two_factor::use_passkey()
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.passkey(cx))),
                )
            })
            .children(can_switch.then(|| {
                h_flex().child(
                    Button::new("switch-method")
                        .link()
                        .label(other)
                        .on_click(cx.listener(|this, _, _, cx| this.switch_method(cx))),
                )
            }))
            .child(
                h_flex().child(
                    Button::new("start-over")
                        .link()
                        .label(tr::two_factor::start_over())
                        .on_click(cx.listener(|this, _, _, cx| this.start_over(cx))),
                ),
            )
    }

    fn error_line(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        self.error.clone().map(|error| {
            div()
                .id("sign-in-error")
                .role(Role::Alert)
                .aria_label(error.clone())
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error)
                .test_support()
        })
    }
}

/// A signed-out form's title.
pub(crate) fn title(id: &'static str, text: String) -> impl IntoElement {
    heading(id, 1, text)
        .text_2xl()
        .font_weight(FontWeight::SEMIBOLD)
        .test_support()
}

fn field(label: String, input: Input) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(field_label(label.clone()))
        .child(input.aria_label(label))
}

/// The rule between the password and the other ways in, which says "or" to the eye alone.
fn divider(cx: &App) -> Div {
    let line = || div().h(px(1.)).flex_1().bg(cx.theme().border);
    h_flex()
        .gap_3()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(line())
        .child(tr::or_divider())
        .child(line())
}

impl Render for SignIn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = match &self.step {
            Step::Password => self.password_step(cx),
            Step::SecondFactor {
                methods, method, ..
            } => {
                let (methods, method) = (methods.clone(), *method);
                self.second_factor_step(&methods, method, cx)
            }
        };
        v_flex().w_full().max_w(rems(24.)).gap_4().child(form)
    }
}
