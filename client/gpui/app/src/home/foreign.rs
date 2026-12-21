//! A route of another deployment the account is not signed in to yet (`ForeignScope`): the
//! deployment named, asked to sign in there with the account from home, then signing in, and
//! what went wrong, in place of the channel. Once it is signed in there, by this screen or any
//! other way (the home's list naming it from another device), the route opens there.

use crate::failure::failure_text;
use crate::icons::Icon;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_core::deployments::{
    DeploymentStatus, Deployments, DeploymentsSubscription, Failure, deployment_url,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon as KitIcon, Sizable as _, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// Told once the deployment is signed in to, so the route it waited for opens.
pub(super) struct Arrived;

pub(super) struct ForeignScope {
    domain: String,
    deployments: Deployments<Sync>,
    /// Set while this screen's own Sign in is under way.
    joining: bool,
    /// Set once [`Arrived`] is told, so it is told once.
    arrived: bool,
    _changed: DeploymentsSubscription<Sync>,
    _following: Task<()>,
}

impl EventEmitter<Arrived> for ForeignScope {}

/// What the screen says of the deployment, as `ForeignScope` chooses among its states.
enum Said {
    /// Not signed in there: asks to.
    NotSignedIn,
    Incompatible,
    Failed(String),
    SigningIn,
}

impl ForeignScope {
    pub(super) fn new(
        domain: String,
        deployments: Deployments<Sync>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (changed, mut heard) = futures::channel::mpsc::unbounded();
        let subscription = deployments.subscribe(Rc::new(move || {
            let _ = changed.unbounded_send(());
        }));
        let following = cx.spawn_in(window, async move |screen, cx| {
            while heard.next().await.is_some() {
                if screen.update(cx, |screen, cx| screen.follow(cx)).is_err() {
                    break;
                }
            }
        });
        ForeignScope {
            domain,
            deployments,
            joining: false,
            arrived: false,
            _changed: subscription,
            _following: following,
        }
    }

    /// Tells [`Arrived`] once the deployment is ready, and else redraws what it says of it.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let ready = self
            .deployments
            .get(&self.domain)
            .is_some_and(|known| known.status == DeploymentStatus::Ready && known.sync.is_some());
        if ready && !self.arrived {
            self.arrived = true;
            cx.emit(Arrived);
        }
        cx.notify();
    }

    /// Signs in at the deployment with the account from home. What comes of it reaches the
    /// screen as a change among the deployments.
    fn join(&mut self, cx: &mut Context<Self>) {
        if self.joining {
            return;
        }
        self.joining = true;
        let (deployments, domain) = (self.deployments.clone(), self.domain.clone());
        cx.spawn(async move |screen, cx| {
            if let Err(refusal) = deployments.join(&domain, None).await {
                log::info!("signing in at {domain} for a route there: {refusal:?}");
            }
            let _ = screen.update(cx, |screen, cx| {
                screen.joining = false;
                screen.follow(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn said(&self) -> Said {
        let known = self.deployments.get(&self.domain);
        match known
            .as_ref()
            .map(|known| (known.status, known.failure.as_ref()))
        {
            None if !self.joining => Said::NotSignedIn,
            Some((DeploymentStatus::Incompatible, _)) => Said::Incompatible,
            Some((DeploymentStatus::Failed, failure)) if !self.joining => {
                Said::Failed(match failure {
                    Some(Failure::Refused(error)) => {
                        failure_text(error, &deployment_url(&self.domain))
                    }
                    // Its session ended again too soon after the last was made; signing in again
                    // is what Try again asks for.
                    Some(Failure::SignedOut) | None => String::new(),
                })
            }
            None
            | Some((
                DeploymentStatus::Connecting | DeploymentStatus::Ready | DeploymentStatus::Failed,
                _,
            )) => Said::SigningIn,
        }
    }
}

impl Render for ForeignScope {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let domain = self.domain.clone();
        let join = |id: &'static str, label: String, icon: Option<Icon>, cx: &mut Context<Self>| {
            let button = Button::new(id)
                .primary()
                .large()
                .label(label)
                .on_click(cx.listener(|screen, _, _, cx| screen.join(cx)));
            match icon {
                Some(icon) => button.icon(icon.sized(16.)),
                None => button,
            }
            .into_any_element()
        };
        let body: Vec<AnyElement> = match self.said() {
            Said::NotSignedIn => vec![
                spoken::said(
                    "foreign-not-signed-in",
                    tr::deployments::not_signed_in(&domain),
                )
                .test_support()
                .text_sm()
                .text_color(tokens.ink_muted)
                .into_any_element(),
                join("foreign-sign-in", tr::deployments::sign_in(), None, cx),
            ],
            Said::Incompatible => vec![alert(
                "foreign-failed",
                tr::deployments::incompatible(&domain),
                cx,
            )],
            Said::Failed(detail) => vec![
                alert(
                    "foreign-failed",
                    tr::deployments::failed(&domain, detail),
                    cx,
                ),
                join(
                    "foreign-retry",
                    tr::deployments::retry(),
                    Some(Icon::ArrowClockwise),
                    cx,
                ),
            ],
            Said::SigningIn => vec![
                div()
                    .id("foreign-signing-in")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(tr::deployments::signing_in(&domain))
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(tr::deployments::signing_in(&domain))
                    .into_any_element(),
            ],
        };
        v_flex()
            .id("foreign-screen")
            .flex_1()
            .items_center()
            .justify_center()
            .p_6()
            .bg(tokens.surface)
            .child(
                v_flex()
                    .max_w(px(448.))
                    .items_center()
                    .gap_3()
                    .text_center()
                    .child(
                        KitIcon::new(Icon::Globe)
                            .size(px(32.))
                            .text_color(tokens.ink_muted),
                    )
                    .child(
                        spoken::heading("foreign-heading", 1, domain)
                            .test_support()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .children(body),
            )
    }
}

/// What went wrong, read out as it appears.
fn alert(id: &'static str, text: String, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(text.clone())
        .text_sm()
        .text_color(cx.tokens().danger)
        .child(text)
        .into_any_element()
}
