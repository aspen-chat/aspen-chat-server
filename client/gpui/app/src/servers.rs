//! The account's other servers (`deployments.md`): signing in at another deployment with the home
//! account, the add dialog's last step (`OtherServerForm.tsx`), and Settings' list of those it
//! signs in to, each to leave (`OtherServersSection.tsx`).

use crate::failure::failure_text;
use crate::manage::{failed, hint, labelled};
use aspen_client_api::ProblemCode;
use aspen_client_core::deployments::{
    DeploymentStatus, Deployments, DeploymentsSubscription, Failure, Refusal, deployment_url,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_client_markup::links::pasted_invite;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// Shows the deployment named by the domain once signed in there, at the invite to one of its
/// communities when one was given.
pub type ShowServer = Rc<dyn Fn(String, Option<String>, &mut Window, &mut App)>;

/// Another deployment's registration invite, which the add-a-server form opens filled in with
/// (`OtherServerPrefill`): its domain, and the invite's code, in the field a first arrival's
/// invite goes in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefill {
    pub domain: String,
    pub registration_invite: String,
}

/// Takes another deployment's registration invite to the add-a-server form; `false` where there
/// is none, the home taking no part in federation.
pub type OtherServer = Rc<dyn Fn(Prefill, &mut Window, &mut App) -> bool>;

/// What signing in at another server needs of the signed-in screen.
#[derive(Clone)]
pub struct Servers {
    pub deployments: Deployments<Sync>,
    pub show: ShowServer,
    /// The names a link may give the home by (`Sync::home_names`), whose invites are not
    /// another server's.
    pub home_names: Vec<String>,
}

/// Signs in at another deployment with the home account: its domain, and optionally an invite
/// to one of its communities, which opens once signed in. A deployment that asks a first
/// arrival for a registration invite says so, and the form then asks for one.
pub struct OtherServerForm {
    servers: Servers,
    domain: Entity<InputState>,
    invite: Entity<InputState>,
    /// `None` while not asked for.
    registration: Option<Entity<InputState>>,
    pending: bool,
    error: Option<String>,
    _events: Vec<Subscription>,
}

impl OtherServerForm {
    /// The form, filled in with `prefill`'s domain and registration invite where it is given:
    /// nothing is sent until its person presses Sign in.
    pub fn new(
        servers: Servers,
        prefill: Option<Prefill>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let domain = cx.new(|cx| {
            InputState::new(window, cx)
                .spell_check(false)
                .placeholder(tr::deployments::domain_placeholder())
        });
        let invite = cx.new(|cx| InputState::new(window, cx));
        let registration = prefill.map(|prefill| {
            domain.update(cx, |input, cx| input.set_value(prefill.domain, window, cx));
            cx.new(|cx| InputState::new(window, cx).default_value(prefill.registration_invite))
        });
        domain.update(cx, |input, cx| input.focus(window, cx));
        let mut events = vec![
            cx.subscribe_in(&domain, window, Self::edited),
            cx.subscribe_in(&invite, window, |form, invite, event, window, cx| {
                // A link names its deployment, or is on its address, which fills in the domain
                // when none is given.
                if matches!(event, InputEvent::Change) {
                    let text = invite.read(cx).value().to_string();
                    let named = pasted_invite(&text, &form.servers.home_names)
                        .and_then(|(_, domain)| domain);
                    if let Some(named) = named
                        && form.domain.read(cx).value().trim().is_empty()
                    {
                        form.domain
                            .update(cx, |domain, cx| domain.set_value(named, window, cx));
                    }
                }
                form.edited(invite, event, window, cx);
            }),
        ];
        if let Some(input) = &registration {
            events.push(cx.subscribe_in(input, window, Self::edited));
        }
        OtherServerForm {
            servers,
            domain,
            invite,
            registration,
            pending: false,
            error: None,
            _events: events,
        }
    }

    fn edited(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            // What was refused is being corrected: the refusal no longer applies.
            InputEvent::Change => self.error = None,
            InputEvent::Focus | InputEvent::Blur => {}
        }
        cx.notify();
    }

    fn target(&self, cx: &App) -> String {
        self.domain.read(cx).value().trim().to_lowercase()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target(cx);
        if self.pending || target.is_empty() {
            return;
        }
        let text = self.invite.read(cx).value().trim().to_owned();
        let code = if text.is_empty() {
            None
        } else {
            match pasted_invite(&text, &self.servers.home_names) {
                Some((_, Some(named))) if named != target => {
                    self.error = Some(tr::deployments::invite_elsewhere(&named, &target));
                    cx.notify();
                    return;
                }
                Some((code, _)) => Some(code),
                None => {
                    self.error = Some(tr::invite_input_invalid());
                    cx.notify();
                    return;
                }
            }
        };
        let registration = self
            .registration
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .filter(|code| !code.is_empty());
        self.pending = true;
        self.error = None;
        let servers = self.servers.clone();
        cx.spawn_in(window, async move |form, cx| {
            let joined = servers.deployments.join(&target, registration).await;
            let _ = form.update_in(cx, |form, window, cx| match joined {
                Ok(_) => {
                    window.close_dialog(cx);
                    (form.servers.show)(target, code, window, cx);
                }
                Err(refusal) => {
                    form.pending = false;
                    form.error = Some(match refusal {
                        Refusal::Incompatible => tr::deployments::incompatible(&target),
                        Refusal::Refused(error) => {
                            if error.is(ProblemCode::RegistrationInviteRequired)
                                && form.registration.is_none()
                            {
                                let input = cx.new(|cx| InputState::new(window, cx));
                                form._events
                                    .push(cx.subscribe_in(&input, window, Self::edited));
                                input.update(cx, |input, cx| input.focus(window, cx));
                                form.registration = Some(input);
                            }
                            failure_text(&error, &deployment_url(&target))
                        }
                        // Let go of while signing in, as the screen closed or another device
                        // left it: nothing more to say than that it did not sign in.
                        Refusal::Left => tr::deployments::failed(&target, ""),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for OtherServerForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.pending && !self.target(cx).is_empty();
        v_flex()
            .w_full()
            .gap_3()
            .child(labelled(
                tr::deployments::domain().into(),
                Input::new(&self.domain).aria_label(tr::deployments::domain()),
            ))
            .child(
                labelled(
                    tr::deployments::community_invite().into(),
                    Input::new(&self.invite).aria_label(tr::deployments::community_invite()),
                )
                .child(hint(tr::deployments::community_invite_hint(), cx)),
            )
            .children(self.registration.as_ref().map(|input| {
                labelled(
                    tr::deployments::registration_invite().into(),
                    Input::new(input).aria_label(tr::deployments::registration_invite()),
                )
            }))
            .children(failed("other-server-failed", self.error.clone(), cx))
            .child(
                Button::new("other-server-submit")
                    .primary()
                    .large()
                    .w_full()
                    .label(if self.pending {
                        tr::deployments::signing_in_short()
                    } else {
                        tr::deployments::sign_in()
                    })
                    .disabled(!ready)
                    .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
            )
    }
}

/// Opens the add-a-server form in a dialog of its own, filled in with `prefill`.
pub fn open_other_server(
    servers: Servers,
    prefill: Option<Prefill>,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| OtherServerForm::new(servers, prefill, window, cx));
    crate::dialogs::open(
        window,
        cx,
        crate::dialogs::Enter::InFields,
        move |dialog, _, _| {
            dialog
                .title(tr::deployments::use_other())
                .child(form.clone())
        },
    );
}

/// Settings' list of the other servers the account signs in to, each to leave: signing out
/// there, and off the list its other devices follow. Drawn only while there are any.
pub struct OtherServers {
    deployments: Deployments<Sync>,
    /// The server whose Leave was pressed once, asking to be pressed again.
    confirming: Option<String>,
    /// The server being left.
    leaving: Option<String>,
    /// Why leaving a server failed, by its domain.
    error: Option<(String, String)>,
    _changed: DeploymentsSubscription<Sync>,
    _redraw: Task<()>,
}

impl OtherServers {
    pub fn new(deployments: Deployments<Sync>, cx: &mut Context<Self>) -> Self {
        let (changed, mut heard) = futures::channel::mpsc::unbounded();
        let subscription = deployments.subscribe(Rc::new(move || {
            let _ = changed.unbounded_send(());
        }));
        let redraw = cx.spawn(async move |view, cx| {
            use futures::StreamExt as _;
            while heard.next().await.is_some() {
                if view.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        OtherServers {
            deployments,
            confirming: None,
            leaving: None,
            error: None,
            _changed: subscription,
            _redraw: redraw,
        }
    }

    /// Whether there are any to list.
    pub fn any(&self) -> bool {
        !self.deployments.list().is_empty()
    }

    fn leave(&mut self, domain: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirming.as_ref() != Some(&domain) {
            self.confirming = Some(domain);
            cx.notify();
            return;
        }
        self.leaving = Some(domain.clone());
        self.error = None;
        let deployments = self.deployments.clone();
        cx.spawn_in(window, async move |view, cx| {
            let left = deployments.leave(&domain).await;
            let _ = view.update(cx, |view, cx| {
                view.leaving = None;
                view.confirming = None;
                if let Err(error) = left {
                    let text = failure_text(&error, deployments.home().base_url());
                    view.error = Some((domain, text));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// What is wrong at a server signed in to, if anything: why signing in there failed, or that
/// it runs no version of Aspen this app speaks.
fn problem(domain: &str, status: DeploymentStatus, failure: Option<&Failure>) -> Option<String> {
    match status {
        DeploymentStatus::Connecting | DeploymentStatus::Ready => None,
        DeploymentStatus::Incompatible => Some(tr::deployments::incompatible(domain)),
        DeploymentStatus::Failed => Some(match failure {
            Some(Failure::Refused(error)) => {
                tr::deployments::failed(domain, failure_text(error, &deployment_url(domain)))
            }
            Some(Failure::SignedOut) | None => tr::deployments::not_signed_in(domain),
        }),
    }
}

impl Render for OtherServers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let rows = self.deployments.list().into_iter().map(|deployment| {
            let domain = deployment.domain.clone();
            let confirming = self.confirming.as_ref() == Some(&domain);
            let pending = self.leaving.as_ref() == Some(&domain);
            let problem = problem(&domain, deployment.status, deployment.failure.as_ref());
            let error = self
                .error
                .as_ref()
                .filter(|(at, _)| *at == domain)
                .map(|(_, text)| text.clone());
            let label = tr::deployments::leave_label(&domain);
            let pressed = domain.clone();
            v_flex()
                .gap_1()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(domain.clone()),
                        )
                        .child(
                            Button::new(ElementId::Name(format!("leave-server-{domain}").into()))
                                .map(|button| {
                                    if confirming {
                                        button.danger()
                                    } else {
                                        button.outline().danger()
                                    }
                                })
                                .label(if confirming {
                                    tr::deployments::leave_confirm(&domain)
                                } else {
                                    tr::deployments::leave()
                                })
                                .accessibility_label(label)
                                .disabled(pending)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.leave(pressed.clone(), window, cx)
                                })),
                        ),
                )
                .children(
                    problem.map(|problem| div().text_xs().text_color(theme.danger).child(problem)),
                )
                .children(failed(
                    ElementId::Name(format!("leave-server-failed-{domain}").into()),
                    error,
                    cx,
                ))
        });
        v_flex().gap_1().children(rows)
    }
}
