//! Asks which Aspen deployment to connect to, in an app with none of its own: on first launch, and
//! when the person changes it. The TypeScript client's `ServerForm`.

use crate::saved::LOOPBACK_PLAIN_TEXT;
use crate::spoken::said;
use crate::welcome::{aspen_icon, icon_size};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{ServerAddressError, host_of, normalize_server_url};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub enum ServerFormEvent {
    /// The deployment at this origin was chosen.
    Chosen(String),
    /// Back to the deployment chosen before.
    Cancelled,
}

/// The form, under Aspen's icon: a field that starts empty, keeping only the origin of what is
/// typed (`normalize_server_url`), since a deployment is named by its origin.
pub struct ServerForm {
    address: Entity<InputState>,
    error: Option<SharedString>,
    /// Whether there is a deployment to go back to.
    cancellable: bool,
    /// The server a sign-in code opened as a link names, filled in for the person to continue
    /// to themselves, having seen its address, since anyone can make a code naming any server.
    offered: Option<String>,
    _subscription: Subscription,
}

impl EventEmitter<ServerFormEvent> for ServerForm {}

impl ServerForm {
    pub fn new(cancellable: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .spell_check(false)
                .placeholder(tr::server_placeholder())
        });
        let subscription = cx.subscribe_in(
            &address,
            window,
            |form, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => form.submit(cx),
                // A new address clears the error the last one was refused with.
                InputEvent::Change => {
                    if form.error.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        address.update(cx, |address, cx| address.focus(window, cx));
        ServerForm {
            address,
            error: None,
            cancellable,
            offered: None,
            _subscription: subscription,
        }
    }

    /// Fills the field with `server`, which a sign-in code names, saying so.
    pub fn offer(&mut self, server: String, window: &mut Window, cx: &mut Context<Self>) {
        self.address.update(cx, |address, cx| {
            address.set_value(server.clone(), window, cx)
        });
        self.error = None;
        self.offered = Some(server);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let typed = self.address.read(cx).value();
        match normalize_server_url(&typed, LOOPBACK_PLAIN_TEXT) {
            Ok(origin) => cx.emit(ServerFormEvent::Chosen(origin)),
            Err(refused) => {
                self.error = Some(
                    match refused {
                        ServerAddressError::Invalid => tr::invalid_server_url(),
                        ServerAddressError::Insecure => tr::insecure_server_url(),
                    }
                    .into(),
                );
                cx.notify();
            }
        }
    }
}

impl Render for ServerForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = tr::deployment_url_label();
        v_flex()
            .w_full()
            .max_w(rems(24.))
            .gap_4()
            .child(
                v_flex()
                    .gap_3()
                    .items_center()
                    .text_center()
                    .child(aspen_icon(icon_size(window), cx))
                    .child(
                        div()
                            .id("welcome-to-aspen")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(tr::welcome_to_aspen_chat())
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr::welcome_to_aspen_chat())
                            .test_support(),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().muted_foreground)
                            .child(label.clone()),
                    )
                    .child(Input::new(&self.address).aria_label(label))
                    .children(self.error.clone().map(|error| {
                        div()
                            .id("server-error")
                            .role(Role::Alert)
                            .aria_label(error.clone())
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(error)
                            .test_support()
                    }))
                    .children(
                        self.offered
                            .as_deref()
                            .filter(|_| self.error.is_none())
                            .map(|server| {
                                said(
                                    "offered-server",
                                    tr::device_link::offered_server(host_of(server)),
                                )
                                .role(Role::Status)
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .test_support()
                            }),
                    ),
            )
            .child(
                Button::new("continue")
                    .primary()
                    .large()
                    .label(tr::r#continue())
                    .on_click(cx.listener(|form, _, _, cx| form.submit(cx))),
            )
            .when(self.cancellable, |form| {
                form.child(
                    h_flex().justify_center().text_sm().child(
                        Button::new("back-to-sign-in")
                            .link()
                            .role(Role::Button)
                            .label(tr::back_to_sign_in())
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ServerFormEvent::Cancelled)),
                            ),
                    ),
                )
            })
    }
}
