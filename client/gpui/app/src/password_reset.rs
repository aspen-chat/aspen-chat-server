//! Resetting a forgotten password by email, from the sign-in screen (`PasswordReset`): the
//! username, then the account's address typed whole beside the masked one the server shows (its
//! first three characters before the `@`, and the domain), then the code mailed there with a new
//! password. The server answers the address the same whether or not it is the account's, so the
//! code step says a code was sent only if it was. A reset the server ended (expired, used, or too
//! many tries) starts again from the username, saying why. Finished, it returns to signing in
//! with a notice.

use crate::failure::failure_text;
use crate::manage::{failed, hint};
use crate::security::{field, one_time_code_field, short_password};
use crate::sign_in::title;
use crate::signed_out::Go;
use aspen_client_api::ProblemCode;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, Error};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

enum Step {
    Username,
    Address { id: String, masked: String },
    Code { id: String, masked: String },
}

/// Where a step that succeeded leads.
enum Next {
    Step(Step),
    /// The new password is set.
    Done,
}

/// Which field a refusal is shown at.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Username,
    Address,
    Code,
    NewPassword,
    Confirm,
}

pub struct PasswordReset {
    client: Client,
    username: Entity<InputState>,
    address: Entity<InputState>,
    code: Entity<InputState>,
    new_password: Entity<InputState>,
    confirm: Entity<InputState>,
    step: Step,
    /// Why the reset as a whole stopped, or cannot be made.
    error: Option<String>,
    refused: Option<(Field, String)>,
    pending: bool,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Go> for PasswordReset {}

impl PasswordReset {
    pub fn new(client: Client, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let username = cx.new(|cx| InputState::new(window, cx));
        let address = cx.new(|cx| InputState::new(window, cx).spell_check(false));
        let code = cx.new(|cx| InputState::new(window, cx));
        let new_password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let confirm = cx.new(|cx| InputState::new(window, cx).masked(true));
        let _subscriptions =
            [&username, &address, &code, &new_password, &confirm]
                .into_iter()
                .map(|input| {
                    cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                        match event {
                            InputEvent::PressEnter { .. } => this.submit(window, cx),
                            InputEvent::Change => {
                                if this.refused.take().is_some() {
                                    cx.notify();
                                }
                            }
                            InputEvent::Focus | InputEvent::Blur => {}
                        }
                    })
                })
                .collect();
        username.update(cx, |username, cx| username.focus(window, cx));
        PasswordReset {
            client,
            username,
            address,
            code,
            new_password,
            confirm,
            step: Step::Username,
            error: None,
            refused: None,
            pending: false,
            task: None,
            _subscriptions,
        }
    }

    fn value(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().to_string()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let client = self.client.clone();
        match &self.step {
            Step::Username => {
                let username = Self::value(&self.username, cx).trim().to_owned();
                self.attempt(Field::Username, window, cx, async move {
                    let started = client.start_password_reset(&username).await?;
                    Ok(Next::Step(Step::Address {
                        id: started.id,
                        masked: started.masked_address,
                    }))
                });
            }
            Step::Address { id, masked } => {
                let (id, masked) = (id.clone(), masked.clone());
                let address = Self::value(&self.address, cx).trim().to_owned();
                self.attempt(Field::Address, window, cx, async move {
                    client.send_password_reset_code(&id, &address).await?;
                    Ok(Next::Step(Step::Code { id, masked }))
                });
            }
            Step::Code { id, .. } => {
                let id = id.clone();
                let code = Self::value(&self.code, cx).trim().to_owned();
                let password = Self::value(&self.new_password, cx);
                if let Some(short) = short_password(&password, self.client.known_limits()) {
                    self.refused = Some((Field::NewPassword, short));
                    return cx.notify();
                }
                if password != Self::value(&self.confirm, cx) {
                    self.refused = Some((Field::Confirm, tr::passwords_do_not_match()));
                    return cx.notify();
                }
                self.attempt(Field::Code, window, cx, async move {
                    client
                        .complete_password_reset(&id, &code, &password)
                        .await?;
                    Ok(Next::Done)
                });
            }
        }
    }

    /// Runs one step, moving on to where it leads, or back to the start when the server ended
    /// the reset; any other refusal shows at `field`.
    fn attempt(
        &mut self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
        step: impl Future<Output = Result<Next, Error>> + 'static,
    ) {
        self.pending = true;
        self.error = None;
        self.refused = None;
        cx.notify();
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let ended = step.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = false;
                match ended {
                    Ok(Next::Done) => cx.emit(Go::SignIn {
                        notice: Some(tr::email::reset_done()),
                        error: None,
                    }),
                    Ok(Next::Step(next)) => {
                        let focused = match next {
                            Step::Username => &this.username,
                            Step::Address { .. } => &this.address,
                            Step::Code { .. } => &this.code,
                        };
                        focused.update(cx, |input, cx| input.focus(window, cx));
                        this.step = next;
                    }
                    Err(error) => {
                        let said = failure_text(&error, this.client.base_url());
                        let ended = error.is(ProblemCode::PasswordResetExpired)
                            || error.is(ProblemCode::TooManyAttempts);
                        if ended && !matches!(this.step, Step::Username) {
                            this.step = Step::Username;
                            this.error = Some(said);
                        } else if error.is(ProblemCode::PasswordResetUnavailable) {
                            this.error = Some(said);
                        } else {
                            this.refused = Some((field, said));
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    fn refusal(&self, field: Field) -> Option<String> {
        self.refused
            .as_ref()
            .filter(|(at, _)| *at == field)
            .map(|(_, said)| said.clone())
    }

    fn action(&self, label: String, cx: &mut Context<Self>) -> Button {
        Button::new("reset-submit")
            .primary()
            .large()
            .label(if self.pending {
                tr::email::reset_working()
            } else {
                label
            })
            .disabled(self.pending)
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
    }
}

impl Render for PasswordReset {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = match &self.step {
            Step::Username => v_flex()
                .gap_4()
                .child(hint(tr::email::reset_username_prompt(), cx))
                .child(field(
                    "reset-username-error",
                    tr::username_label(),
                    &self.username,
                    None,
                    self.refusal(Field::Username),
                    cx,
                ))
                .children(failed("reset-error", self.error.clone(), cx))
                .child(self.action(tr::email::reset_continue(), cx)),
            Step::Address { masked, .. } => v_flex()
                .gap_4()
                .child(hint(tr::email::reset_address_prompt(masked), cx))
                .child(field(
                    "reset-address-error",
                    tr::email::address_label(),
                    &self.address,
                    None,
                    self.refusal(Field::Address),
                    cx,
                ))
                .children(failed("reset-error", self.error.clone(), cx))
                .child(self.action(tr::email::reset_send_code(), cx)),
            Step::Code { id, masked } => {
                let (id, masked_again) = (id.clone(), masked.clone());
                let limits = self.client.known_limits();
                v_flex()
                    .gap_4()
                    .child(hint(tr::email::reset_code_prompt(masked), cx))
                    .child(one_time_code_field(
                        "reset-code-error",
                        tr::email::code_label(),
                        &self.code,
                        None,
                        self.refusal(Field::Code),
                        cx,
                    ))
                    .child(field(
                        "reset-new-password-error",
                        tr::email::reset_new_password(),
                        &self.new_password,
                        limits.map(|limits| tr::password_hint(limits.password_min_bytes)),
                        self.refusal(Field::NewPassword),
                        cx,
                    ))
                    .child(field(
                        "reset-confirm-error",
                        tr::confirm_password_label(),
                        &self.confirm,
                        None,
                        self.refusal(Field::Confirm),
                        cx,
                    ))
                    .children(failed("reset-error", self.error.clone(), cx))
                    .child(self.action(tr::email::reset_finish(), cx))
                    .child(
                        h_flex().child(
                            Button::new("reset-no-code")
                                .link()
                                .label(tr::email::reset_no_code())
                                .disabled(self.pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.refused = None;
                                    this.step = Step::Address {
                                        id: id.clone(),
                                        masked: masked_again.clone(),
                                    };
                                    cx.notify();
                                })),
                        ),
                    )
            }
        };
        v_flex()
            .w_full()
            .max_w(rems(24.))
            .gap_4()
            .child(title("reset-heading", tr::email::reset_heading()))
            .child(step)
            .child(
                h_flex().child(
                    Button::new("reset-back")
                        .link()
                        .label(tr::email::reset_back())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(Go::SignIn {
                                notice: None,
                                error: None,
                            })
                        })),
                ),
            )
    }
}
