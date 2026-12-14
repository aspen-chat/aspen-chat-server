use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, v_flex};
use gpui_kit::*;

/// A signed-in deployment.
pub struct Home {
    client: Client,
    signing_out: Option<Task<()>>,
}

impl Home {
    pub fn new(client: Client, _: &mut Window, _: &mut Context<Self>) -> Self {
        Home {
            client,
            signing_out: None,
        }
    }

    /// Revokes the session. `Root` leaves this screen when the client reports the session ended,
    /// as it does for a refresh token the deployment refuses, so nothing more is done here.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.signing_out = Some(cx.spawn(async move |_, _| client.logout().await));
        cx.notify();
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let user = self
            .client
            .session()
            .map(|session| session.user_id.0.to_string())
            .unwrap_or_default();
        v_flex()
            .size_full()
            .justify_center()
            .items_center()
            .gap_4()
            .child(div().child(user))
            .child(
                Button::new("sign-out")
                    .danger()
                    .label(tr::sign_out())
                    .disabled(self.signing_out.is_some())
                    .on_click(cx.listener(|home, _, _, cx| home.sign_out(cx))),
            )
    }
}
