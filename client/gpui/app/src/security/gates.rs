//! What a session shows in place of the app while it owes the deployment something: a second
//! factor the deployment requires (`EnrollmentScreen`), or a verified email address
//! (`VerificationScreen`, with `EmailPanel`'s gate). Every other request is refused until it is
//! met, so these screens are all the session can do, beside signing out. Meeting it lifts the
//! flag on the session ([`Client::mark_enrolled`], [`Client::mark_email_verified`]), and the root
//! then shows what comes next.

use super::reauth::with_reauth;
use super::{SecurityPanel, field};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{failed, hint};
use crate::theme::ActiveTokens as _;
use aspen_client_api::{EmailAccount, EmailAddressRequest, EmailVerificationRequest, operations};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, me};
use aspen_client_io::Io;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A gate's page: its heading and why, what meets it, and signing out.
fn page(
    id: &'static str,
    heading: String,
    prompt: String,
    body: AnyElement,
    client: &Client,
    cx: &App,
) -> impl IntoElement {
    let client = client.clone();
    v_flex()
        .id(id)
        .size_full()
        .items_center()
        .overflow_y_scroll()
        .p_6()
        .child(
            v_flex()
                .w_full()
                .max_w(rems(28.))
                .my_auto()
                .gap_4()
                .child(
                    crate::spoken::heading(SharedString::from(format!("{id}-heading")), 1, heading)
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .test_support(),
                )
                .child(hint(prompt, cx))
                .child(body)
                .child(
                    h_flex().child(
                        Button::new(SharedString::from(format!("{id}-sign-out")))
                            .outline()
                            .danger()
                            .icon(Icon::SignOut)
                            .label(tr::sign_out())
                            .on_click(move |_, _, cx| {
                                let client = client.clone();
                                cx.spawn(async move |_| client.logout().await).detach();
                            }),
                    ),
                ),
        )
}

/// Adding the second factor the deployment requires.
pub struct Enrollment {
    client: Client,
    panel: Entity<SecurityPanel>,
}

impl Enrollment {
    pub fn new(client: Client, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| SecurityPanel::new(client.clone(), io, None, window, cx));
        Enrollment { client, panel }
    }
}

impl Render for Enrollment {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        page(
            "enrollment",
            tr::security::enrollment_heading(),
            tr::security::enrollment_prompt(),
            self.panel.clone().into_any_element(),
            &self.client,
            cx,
        )
    }
}

/// Verifying the email address the deployment requires.
pub struct Verification {
    client: Client,
    panel: Entity<EmailGate>,
}

impl Verification {
    pub fn new(client: Client, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| EmailGate::new(client.clone(), io, window, cx));
        Verification { client, panel }
    }
}

impl Render for Verification {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        page(
            "verification",
            tr::email::gate_heading(),
            tr::email::gate_prompt(),
            self.panel.clone().into_any_element(),
            &self.client,
            cx,
        )
    }
}

/// The address being added or changed.
struct Editing {
    address: Entity<InputState>,
    error: Option<String>,
    pending: bool,
    _address: Subscription,
}

/// Whether a new code was asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resent {
    Idle,
    Sending,
    Sent,
}

/// `EmailPanel`'s gate: the address, changing it, and typing the code mailed to it.
pub struct EmailGate {
    client: Client,
    io: Io,
    account: Option<EmailAccount>,
    failed: bool,
    editing: Option<Editing>,
    code: Entity<InputState>,
    code_error: Option<String>,
    verifying: bool,
    resent: Resent,
    resend_error: Option<String>,
    _code: Subscription,
}

impl EmailGate {
    fn new(client: Client, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx));
        let events =
            cx.subscribe_in(
                &code,
                window,
                |gate, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => gate.verify(window, cx),
                    InputEvent::Change => {
                        if gate.code_error.take().is_some() {
                            cx.notify();
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            );
        let reading = client.clone();
        cx.spawn(async move |gate, cx| {
            let read = reading.call(operations::get_email(&me())).await;
            let _ = gate.update(cx, |gate, cx| {
                match read {
                    Ok(account) => gate.adopt(account),
                    Err(_) => gate.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        EmailGate {
            client,
            io,
            account: None,
            failed: false,
            editing: None,
            code,
            code_error: None,
            verifying: false,
            resent: Resent::Idle,
            resend_error: None,
            _code: events,
        }
    }

    /// Shows `account`; verified, or with no address left to verify, the gate lifts.
    fn adopt(&mut self, account: EmailAccount) {
        let met = account.verified || account.address.is_none();
        self.account = Some(account);
        if met {
            self.client.mark_email_verified();
        }
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = cx.new(|cx| InputState::new(window, cx));
        address.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(
            &address,
            window,
            |gate, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => gate.save(window, cx),
                InputEvent::Change => {
                    if let Some(editing) = &mut gate.editing
                        && editing.error.take().is_some()
                    {
                        cx.notify();
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        self.editing = Some(Editing {
            address,
            error: None,
            pending: false,
            _address: events,
        });
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        let address = editing.address.read(cx).value().trim().to_owned();
        if editing.pending || address.is_empty() {
            return;
        }
        editing.pending = true;
        editing.error = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |gate, cx| {
            let request = EmailAddressRequest { address };
            let changed = with_reauth(
                &client,
                &io,
                || client.call(operations::set_email_address(&me(), &request)),
                cx,
            )
            .await;
            let _ = gate.update(cx, |gate, cx| {
                match changed {
                    Ok(Some(account)) => {
                        gate.editing = None;
                        gate.resent = Resent::Idle;
                        gate.adopt(account);
                    }
                    Ok(None) => {
                        if let Some(editing) = &mut gate.editing {
                            editing.pending = false;
                        }
                    }
                    Err(error) => {
                        if let Some(editing) = &mut gate.editing {
                            editing.pending = false;
                            editing.error = Some(failure_text(&error, client.base_url()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().trim().to_owned();
        if self.verifying || code.is_empty() {
            return;
        }
        self.verifying = true;
        self.code_error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn_in(window, async move |gate, cx| {
            let verified = client
                .call(operations::verify_email(
                    &me(),
                    &EmailVerificationRequest { code },
                ))
                .await;
            let _ = gate.update(cx, |gate, cx| {
                gate.verifying = false;
                match verified {
                    Ok(account) => gate.adopt(account),
                    Err(error) => gate.code_error = Some(failure_text(&error, client.base_url())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resend(&mut self, cx: &mut Context<Self>) {
        self.resent = Resent::Sending;
        self.resend_error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |gate, cx| {
            let sent = client
                .call(operations::resend_email_verification(&me()))
                .await;
            let _ = gate.update(cx, |gate, cx| {
                match sent {
                    Ok(()) => gate.resent = Resent::Sent,
                    Err(error) => {
                        gate.resent = Resent::Idle;
                        gate.resend_error = Some(failure_text(&error, client.base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for EmailGate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(account) = self.account.clone() else {
            return hint(
                if self.failed {
                    tr::email::load_failed()
                } else {
                    tr::email::loading()
                },
                cx,
            )
            .into_any_element();
        };
        let tokens = cx.tokens();
        let address = account.address.clone();
        let address_section = super::section("email-address", tr::email::address_heading(), cx)
            .child(match &address {
                None => hint(tr::email::no_address(), cx).into_any_element(),
                Some(address) => h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .text_sm()
                    .child(div().font_weight(FontWeight::MEDIUM).child(address.clone()))
                    .child(
                        div()
                            .text_color(if account.verified {
                                tokens.ink_muted
                            } else {
                                tokens.danger
                            })
                            .child(if account.verified {
                                tr::email::verified()
                            } else {
                                tr::email::unverified()
                            }),
                    )
                    .into_any_element(),
            })
            .child(match &self.editing {
                None => div()
                    .child(
                        Button::new("email-edit")
                            .outline()
                            .label(if address.is_none() {
                                tr::email::add_address()
                            } else {
                                tr::email::change_address()
                            })
                            .on_click(cx.listener(|gate, _, window, cx| gate.edit(window, cx))),
                    )
                    .into_any_element(),
                Some(editing) => v_flex()
                    .gap_3()
                    .child(field(
                        "email-address-error",
                        if address.is_none() {
                            tr::email::address_label()
                        } else {
                            tr::email::new_address_label()
                        },
                        &editing.address,
                        Some(tr::email::code_will_be_sent()),
                        editing.error.clone(),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("email-save")
                                    .primary()
                                    .label(if editing.pending {
                                        tr::email::saving()
                                    } else {
                                        tr::email::save_address()
                                    })
                                    .disabled(editing.pending)
                                    .on_click(
                                        cx.listener(|gate, _, window, cx| gate.save(window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("email-cancel")
                                    .outline()
                                    .label(tr::email::cancel())
                                    .on_click(cx.listener(|gate, _, _, cx| {
                                        gate.editing = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            });
        let verify_section = address.filter(|_| !account.verified).map(|address| {
            super::section("email-verify", tr::email::verify_heading(), cx)
                .child(hint(tr::email::verify_prompt(&address), cx))
                .child(field(
                    "email-code-error",
                    tr::email::code_label(),
                    &self.code,
                    None,
                    self.code_error.clone(),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .items_center()
                        .child(
                            Button::new("email-verify")
                                .primary()
                                .label(if self.verifying {
                                    tr::email::verifying()
                                } else {
                                    tr::email::verify()
                                })
                                .disabled(self.verifying)
                                .on_click(
                                    cx.listener(|gate, _, window, cx| gate.verify(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("email-resend")
                                .link()
                                .label(tr::email::resend())
                                .disabled(self.resent == Resent::Sending)
                                .on_click(cx.listener(|gate, _, _, cx| gate.resend(cx))),
                        )
                        .when(self.resent == Resent::Sent, |this| {
                            this.child(
                                crate::spoken::said("email-resent", tr::email::resent())
                                    .text_sm()
                                    .text_color(tokens.ink_muted),
                            )
                        }),
                )
                .children(failed("email-resend-error", self.resend_error.clone(), cx))
        });
        v_flex()
            .id("email-gate")
            .gap_4()
            .child(address_section)
            .children(verify_section)
            .into_any_element()
    }
}
