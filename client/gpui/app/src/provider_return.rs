//! The web build's return from an identity provider (`ProviderReturn`): the deployment sends the
//! browser back to `/sign-in/provider` with the flow and its return code in the fragment, and
//! the flow is claimed with the verifier this tab kept when it left ([`handoff::claim_return`]).
//! Signed out, [`Returning`] stands in the sign-in screen's place while it claims: a sign-in
//! stores its session and the app opens where the tab was when the flow started; a second factor
//! owed is asked for, as after a password; an account to make asks for its name; a failure gives
//! its reason, with a way back to the other ways in. Signed in, [`claim_signed_in`] says a link
//! or a fresh verification in a toast, back where the tab was.

use crate::failure::failure_text;
use crate::handoff;
use crate::manage::failed;
use crate::sign_in::title;
use crate::signed_out::Go;
use crate::waiting;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, ProviderOutcome};
use aspen_client_io::Io;
use aspen_client_markup::links::ProviderReturn;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

/// The return page signed out, while the flow is claimed and when claiming it failed.
pub struct Returning {
    /// Why the flow could not be claimed; `None` while it is being claimed.
    failure: Option<String>,
    _claiming: Task<()>,
}

impl EventEmitter<Go> for Returning {}

impl Returning {
    /// Claims `returned`, or says there is nothing to claim when the address held no flow.
    pub fn new(
        client: Client,
        io: Io,
        returned: Option<ProviderReturn>,
        cx: &mut Context<Self>,
    ) -> Self {
        let claiming = cx.spawn(async move |this, cx| {
            let Some(returned) = returned else {
                handoff::replace_page_address(&io, "/");
                let _ = this.update(cx, |_, cx| {
                    cx.emit(Go::SignIn {
                        notice: None,
                        error: None,
                    })
                });
                return;
            };
            let claimed = handoff::claim_return(&client, &io, &returned).await;
            let _ = this.update(cx, |this, cx| {
                match claimed {
                    // The session is stored, and the window opens the app where the tab was.
                    Ok((ProviderOutcome::SignedIn, _)) => {}
                    Ok((ProviderOutcome::SecondFactorRequired { ticket, methods }, _)) => {
                        cx.emit(Go::SecondFactor { ticket, methods })
                    }
                    Ok((ProviderOutcome::AccountRequired { offer, account }, _)) => {
                        cx.emit(Go::ProviderAccount { offer, account })
                    }
                    // A link or a verification needs a session, which a page signed out has
                    // none of: what the provider did is said where signing in starts.
                    Ok((ProviderOutcome::Linked(identity), _)) => cx.emit(Go::SignIn {
                        notice: Some(tr::identity_providers::linked(&identity.provider_name)),
                        error: None,
                    }),
                    Ok((ProviderOutcome::Reauthenticated, started)) => cx.emit(Go::SignIn {
                        notice: Some(tr::identity_providers::verified(&started.provider_name)),
                        error: None,
                    }),
                    Err(error) => this.failure = Some(failure_text(&error, client.base_url())),
                }
                cx.notify();
            });
        });
        Returning {
            failure: None,
            _claiming: claiming,
        }
    }
}

impl Render for Returning {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = v_flex().w_full().max_w(rems(24.)).gap_4();
        match &self.failure {
            None => frame
                .id("provider-return")
                .child(title(
                    "provider-return-heading",
                    tr::identity_providers::finishing_heading(),
                ))
                .child(
                    waiting::waiting(
                        "provider-return-finishing",
                        tr::identity_providers::finishing(),
                    )
                    .child(waiting::skeleton().h(px(40.)).w_full()),
                ),
            Some(failure) => frame
                .id("provider-return")
                .child(title(
                    "provider-return-heading",
                    tr::identity_providers::failed_heading(),
                ))
                .children(failed("provider-return-error", Some(failure.clone()), cx))
                .child(
                    h_flex().child(
                        Button::new("provider-return-leave")
                            .primary()
                            .large()
                            .label(tr::identity_providers::sign_in_another_way())
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(Go::SignIn {
                                    notice: None,
                                    error: None,
                                })
                            })),
                    ),
                ),
        }
    }
}

/// Claims `returned` for the account signed in, saying in a toast what was done (a provider
/// linked, or the account verified again for the change to be made again) or why nothing was;
/// the app is then where the address says, the page the tab was on when the flow started.
pub fn claim_signed_in(
    client: Client,
    io: Io,
    returned: Option<ProviderReturn>,
    land: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let said = match returned {
                None => {
                    handoff::replace_page_address(&io, "/");
                    None
                }
                Some(returned) => match handoff::claim_return(&client, &io, &returned).await {
                    Ok((ProviderOutcome::Linked(identity), _)) => {
                        Some(tr::identity_providers::linked(&identity.provider_name))
                    }
                    Ok((ProviderOutcome::Reauthenticated, started)) => {
                        Some(tr::identity_providers::verified(&started.provider_name))
                    }
                    // A sign-in's flow, which this tab started signed out and then signed in
                    // another way: the account signed in stays in front.
                    Ok((
                        ProviderOutcome::SignedIn
                        | ProviderOutcome::SecondFactorRequired { .. }
                        | ProviderOutcome::AccountRequired { .. },
                        _,
                    )) => None,
                    Err(error) => Some(failure_text(&error, client.base_url())),
                },
            };
            let _ = cx.update(|window, cx| {
                if let Some(said) = said {
                    window.push_notification(Notification::new().message(said), cx);
                }
                land(window, cx);
            });
        })
        .detach();
}
