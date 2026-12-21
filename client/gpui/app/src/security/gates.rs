//! What a session shows in place of the app while it owes the deployment something: a second
//! factor the deployment requires (`EnrollmentScreen`), or a verified email address
//! (`VerificationScreen`, with `EmailPanel`'s gate). Every other request is refused until it is
//! met, so these screens are all the session can do, beside signing out. Meeting it lifts the
//! flag on the session ([`Client::mark_enrolled`], [`Client::mark_email_verified`]), and the root
//! then shows what comes next.

use super::SecurityPanel;
use crate::email::EmailPanel;
use crate::icons::Icon;
use crate::manage::hint;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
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
                            .icon(Icon::SignOut.sized(16.))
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
    panel: Entity<EmailPanel>,
}

impl Verification {
    pub fn new(client: Client, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| EmailPanel::new(client.clone(), io, None, true, window, cx));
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
