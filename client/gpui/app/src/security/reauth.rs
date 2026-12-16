//! Verifying again before a security change (`ReauthProvider`, `useReauth`): a change the
//! deployment refuses with `reauthenticationRequired` asks the person to confirm it's them, by
//! their password, by a second factor when two-factor sign-in is on, by a passkey, or through an
//! identity provider linked to the account, and is then tried once more. Declining is told apart
//! from failing: the change answers `Ok(None)`.

use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::manage::{failed, hint, labelled};
use aspen_client_api::{
    IdentityProviderPurpose, ProblemCode, ReauthenticationMethod, SecuritySettings,
    TypedSecondFactor,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{
    Client, Error, PasskeyRequest, ProviderOutcome, has_password, linked_identities,
};
use aspen_client_io::Io;
use futures::channel::oneshot;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Runs `action`, and when the deployment answers that the session's last verification is too
/// old, asks the person to confirm it's them and runs it once more. `Ok(None)` when they decline.
pub async fn with_reauth<T, Fut>(
    client: &Client,
    io: &Io,
    action: impl Fn() -> Fut,
    cx: &mut AsyncWindowContext,
) -> Result<Option<T>, Error>
where
    Fut: Future<Output = Result<T, Error>>,
{
    match action().await {
        Err(error) if error.is(ProblemCode::ReauthenticationRequired) => {}
        done => return done.map(Some),
    }
    // What the person can confirm with is read as they are asked, so a factor added or removed
    // on another device is offered as it now stands.
    let settings = client.security_settings().await?;
    let (answer, answered) = oneshot::channel();
    let (client_for_dialog, io) = (client.clone(), io.clone());
    let _ = cx.update(|window, cx| {
        let dialog =
            cx.new(|cx| ReauthDialog::new(client_for_dialog, io, settings, answer, window, cx));
        dialogs::open(window, cx, Enter::InFields, move |modal, _, _| {
            modal
                .w(px(420.))
                .title(tr::security::reauth_heading())
                .child(dialog.clone())
        });
    });
    // A dialog closed any other way than by confirming drops its sender: declined.
    match answered.await {
        Ok(()) => action().await.map(Some),
        Err(oneshot::Canceled) => Ok(None),
    }
}

/// The dialog's way of confirming: the password, or a second factor typed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Typed {
    Password,
    Factor(TypedSecondFactor),
    /// Nothing can be typed: the account has no password, or none of its second factors is
    /// typed. A passkey or a provider confirms instead.
    Nothing,
}

pub struct ReauthDialog {
    client: Client,
    io: Io,
    settings: SecuritySettings,
    typed: Typed,
    input: Entity<InputState>,
    pending: bool,
    error: Option<String>,
    answer: Option<oneshot::Sender<()>>,
    task: Option<Task<()>>,
    _input: Subscription,
}

impl ReauthDialog {
    fn new(
        client: Client,
        io: Io,
        settings: SecuritySettings,
        answer: oneshot::Sender<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let typed = if settings.two_factor_enabled {
            if settings.totp {
                Typed::Factor(TypedSecondFactor::Totp)
            } else if settings.recovery_codes_remaining > 0 {
                Typed::Factor(TypedSecondFactor::RecoveryCode)
            } else {
                Typed::Nothing
            }
        } else if has_password(&settings) {
            Typed::Password
        } else {
            Typed::Nothing
        };
        let input = cx.new(|cx| InputState::new(window, cx).masked(typed == Typed::Password));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(
            &input,
            window,
            |dialog, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => dialog.submit(window, cx),
                InputEvent::Change => {
                    if dialog.error.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        ReauthDialog {
            client,
            io,
            settings,
            typed,
            input,
            pending: false,
            error: None,
            answer: Some(answer),
            task: None,
            _input: events,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let method = match self.typed {
            Typed::Password => ReauthenticationMethod::Password,
            Typed::Factor(TypedSecondFactor::Totp) => ReauthenticationMethod::Totp,
            Typed::Factor(TypedSecondFactor::RecoveryCode) => ReauthenticationMethod::RecoveryCode,
            Typed::Factor(TypedSecondFactor::Unrecognized) | Typed::Nothing => return,
        };
        let secret = self.input.read(cx).value().trim().to_owned();
        if secret.is_empty() || self.pending {
            return;
        }
        let client = self.client.clone();
        self.attempt(
            async move { client.reauthenticate(method, &secret).await.map(|()| true) },
            window,
            cx,
        );
    }

    fn passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (client, open, io) = (
            self.client.clone(),
            crate::handoff::browser(cx),
            self.io.clone(),
        );
        self.attempt(
            async move {
                let Some(loopback) = crate::handoff::loopback(&io) else {
                    return Ok(false);
                };
                let request = PasskeyRequest {
                    purpose: aspen_client_api::PasskeyPurpose::Reauthenticate,
                    name: None,
                    ticket: None,
                };
                Ok(client
                    .run_passkey_handoff(request, loopback, open)
                    .await?
                    .is_some())
            },
            window,
            cx,
        );
    }

    fn provider(
        &mut self,
        provider: aspen_wire::IdentityProviderId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (client, open, io) = (
            self.client.clone(),
            crate::handoff::browser(cx),
            self.io.clone(),
        );
        self.attempt(
            async move {
                let Some(loopback) = crate::handoff::loopback(&io) else {
                    return Ok(false);
                };
                let outcome = client
                    .run_provider_handoff(
                        provider,
                        IdentityProviderPurpose::Reauthenticate,
                        loopback,
                        open,
                    )
                    .await?;
                Ok(matches!(outcome, Some(ProviderOutcome::Reauthenticated)))
            },
            window,
            cx,
        );
    }

    /// Runs a way of confirming: `Ok(true)` confirmed, `Ok(false)` backed out of, which leaves
    /// the dialog as it was.
    fn attempt(
        &mut self,
        confirming: impl Future<Output = Result<bool, Error>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending = true;
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn_in(window, async move |dialog, cx| {
            let confirmed = confirming.await;
            let _ = dialog.update_in(cx, |dialog, window, cx| {
                dialog.pending = false;
                match confirmed {
                    Ok(true) => {
                        if let Some(answer) = dialog.answer.take() {
                            let _ = answer.send(());
                        }
                        window.close_dialog(cx);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        dialog.error = Some(failure_text(&error, dialog.client.base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn switch_factor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Typed::Factor(factor) = &mut self.typed {
            *factor = match factor {
                TypedSecondFactor::Totp => TypedSecondFactor::RecoveryCode,
                TypedSecondFactor::RecoveryCode | TypedSecondFactor::Unrecognized => {
                    TypedSecondFactor::Totp
                }
            };
            self.error = None;
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
    }
}

impl Render for ReauthDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = &self.settings;
        let two_factor = settings.two_factor_enabled;
        let passwordless = !has_password(settings);
        // Both hand off to the system's browser and wait for its return at a loopback address,
        // which the web build has none of, so it offers neither.
        let handoff = crate::handoff::loopback(&self.io).is_some();
        let passkey = (two_factor || passwordless) && !settings.passkeys.is_empty() && handoff;
        let providers = if handoff {
            linked_identities(settings)
        } else {
            &[]
        };
        let typed = match self.typed {
            Typed::Password => Some((tr::security::reauth_password(), tr::password_label())),
            Typed::Factor(TypedSecondFactor::Totp | TypedSecondFactor::Unrecognized) => {
                Some((tr::two_factor::totp_prompt(), tr::two_factor::totp_label()))
            }
            Typed::Factor(TypedSecondFactor::RecoveryCode) => Some((
                tr::two_factor::recovery_prompt(),
                tr::two_factor::recovery_label(),
            )),
            Typed::Nothing => None,
        };
        let switch = match self.typed {
            Typed::Factor(TypedSecondFactor::Totp) if settings.recovery_codes_remaining > 0 => {
                Some(tr::two_factor::use_recovery_code())
            }
            Typed::Factor(TypedSecondFactor::RecoveryCode) if settings.totp => {
                Some(tr::two_factor::use_authenticator())
            }
            _ => None,
        };
        let pending = self.pending;
        v_flex()
            .id("reauth")
            .gap_3()
            .map(|this| match &typed {
                Some((prompt, label)) => this.child(hint(prompt.clone(), cx)).child(labelled(
                    label.clone().into(),
                    Input::new(&self.input).aria_label(label.clone()),
                )),
                None if passwordless && !two_factor => {
                    this.child(hint(tr::security::reauth_no_password(), cx))
                }
                None => this,
            })
            .children(switch.map(|other| {
                Button::new("reauth-switch")
                    .link()
                    .label(other)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.switch_factor(window, cx)))
            }))
            .children(failed("reauth-error", self.error.clone(), cx))
            .children(providers.iter().map(|identity| {
                let provider = identity.provider;
                Button::new(SharedString::from(format!("reauth-provider-{provider}")))
                    .outline()
                    .label(tr::security::reauth_provider(&identity.provider_name))
                    .disabled(pending)
                    .on_click(cx.listener(move |dialog, _, window, cx| {
                        dialog.provider(provider, window, cx)
                    }))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .children(passkey.then(|| {
                        Button::new("reauth-passkey")
                            .outline()
                            .label(if pending {
                                tr::passkey_waiting_browser()
                            } else {
                                tr::two_factor::use_passkey()
                            })
                            .disabled(pending)
                            .on_click(
                                cx.listener(|dialog, _, window, cx| dialog.passkey(window, cx)),
                            )
                    }))
                    .children(typed.is_some().then(|| {
                        Button::new("reauth-confirm")
                            .primary()
                            .label(if pending {
                                tr::two_factor::verifying()
                            } else {
                                tr::security::confirm()
                            })
                            .disabled(pending)
                            .on_click(
                                cx.listener(|dialog, _, window, cx| dialog.submit(window, cx)),
                            )
                    })),
            )
    }
}
