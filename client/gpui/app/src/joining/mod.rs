//! Getting into a community (`features/invites` and `features/communities` in the TypeScript
//! client): the home's empty state when the caller belongs to none (`Home.tsx`), the rail's
//! "Add a community" dialog that makes one or joins one (`AddCommunityDialog`), the forms both
//! hold (`CreateCommunityForm`, `JoinForm`), and the screen an invite link opens
//! ([`invite::InviteScreen`]).

pub mod invite;
pub mod invites;

use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{failed, labelled};
use crate::navigate::{Navigate, invite_page};
use crate::saved::LOOPBACK_PLAIN_TEXT;
use crate::servers::{OtherServer, OtherServerForm, Prefill, Servers};
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::route::{Destination, aspen_link};
use aspen_client_core::sync::{Status, Sync};
use aspen_client_markup::links::{AspenLink, pasted_invite};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::*;
use std::rc::Rc;

/// Whether the caller's first read of what they hold has answered, so an empty list of
/// communities means they belong to none (`useFirstBootstrap`).
pub fn bootstrapped(sync: &Sync) -> bool {
    !matches!(sync.status(), Status::Stopped | Status::Bootstrapping)
        && sync.store().my_user_id().is_some()
}

/// Takes a pasted invite link or code and opens its invite screen (`JoinForm`): a bare code, or
/// a link on the home or naming it, is the home's, and opens here; another deployment's opens on
/// its own web client, as this client signs in to its home alone. In a dialog, the dialog closes
/// once it has gone.
pub struct JoinForm {
    sync: Sync,
    navigate: Navigate,
    input: Entity<InputState>,
    error: Option<String>,
    in_dialog: bool,
    /// Where another deployment's registration invite is taken.
    other_server: OtherServer,
    _events: Subscription,
}

impl JoinForm {
    pub fn new(
        sync: Sync,
        navigate: Navigate,
        in_dialog: bool,
        other_server: OtherServer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // What an invite link of the home looks like (`inviteLinkExample`).
        let example = format!(
            "{}/invite/\u{2026}",
            sync.client().base_url().trim_end_matches('/')
        );
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(example));
        if in_dialog {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let events = cx.subscribe_in(&input, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.submit(window, cx),
                InputEvent::Change => form.error = None,
                _ => {}
            }
            cx.notify();
        });
        JoinForm {
            sync,
            navigate,
            input,
            error: None,
            in_dialog,
            other_server,
            _events: events,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let homes = self.sync.home_names();
        let Some((code, domain)) = pasted_invite(&text, &homes) else {
            // Typed text is an invite to a community unless it is another deployment's
            // registration invite, which is the one other link this field has somewhere to take
            // (`routeJoinLink`): the add-a-server form, or a refusal naming its deployment.
            self.error = match aspen_link(text.trim(), &homes, LOOPBACK_PLAIN_TEXT) {
                Some(AspenLink::Registration {
                    code,
                    domain: Some(domain),
                }) => {
                    let prefill = Prefill {
                        domain: domain.clone(),
                        registration_invite: code,
                    };
                    if (self.other_server)(prefill, window, cx) {
                        return;
                    }
                    Some(tr::qr::registration_elsewhere(&domain))
                }
                Some(
                    AspenLink::Registration { domain: None, .. }
                    | AspenLink::Invite { .. }
                    | AspenLink::Channel { .. }
                    | AspenLink::Dm { .. }
                    | AspenLink::DeviceLink { .. },
                )
                | None => Some(tr::invite_input_invalid()),
            };
            cx.notify();
            return;
        };
        let elsewhere = domain.filter(|domain| !homes.contains(domain));
        if self.in_dialog {
            window.close_dialog(cx);
        }
        match elsewhere {
            None => (self.navigate)(Destination::Invite(code), window, cx),
            Some(domain) => match invite_page(&domain, &code) {
                Some(page) => cx.open_url(&page),
                None => log::info!("not opening an invite of a deployment named {domain:?}"),
            },
        }
    }
}

impl Render for JoinForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.input.read(cx).value().trim().is_empty();
        v_flex()
            .w_full()
            .gap_3()
            .child(labelled(
                tr::invite_input_label().into(),
                Input::new(&self.input).aria_label(tr::invite_input_label()),
            ))
            .children(failed("join-failed", self.error.clone(), cx))
            .child(
                Button::new("join-continue")
                    .primary()
                    .w_full()
                    .label(tr::r#continue())
                    .disabled(empty)
                    .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
            )
    }
}

/// Names a new community, makes it, and opens it (`CreateCommunityForm`). It is always in the
/// Add a community dialog, which closes once the community is made.
pub struct CreateCommunity {
    sync: Sync,
    navigate: Navigate,
    input: Entity<InputState>,
    pending: bool,
    error: Option<String>,
    _events: Subscription,
}

impl CreateCommunity {
    pub fn new(
        sync: Sync,
        navigate: Navigate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.submit(window, cx),
                // What was refused is being corrected: the refusal no longer applies.
                InputEvent::Change => form.error = None,
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        CreateCommunity {
            sync,
            navigate,
            input,
            pending: false,
            error: None,
            _events: events,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name(cx);
        if self.pending || name.is_empty() {
            return;
        }
        self.pending = true;
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |form, cx| {
            let made = sync.create_community(name).await;
            let _ = form.update_in(cx, |form, window, cx| match made {
                Ok(community) => {
                    window.close_dialog(cx);
                    (form.navigate)(Destination::Community(community.id), window, cx);
                }
                Err(error) => {
                    form.pending = false;
                    form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for CreateCommunity {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.pending && !self.name(cx).is_empty();
        v_flex()
            .gap_3()
            .child(labelled(
                tr::community_name_label().into(),
                Input::new(&self.input).aria_label(tr::community_name_label()),
            ))
            .children(failed("create-community-failed", self.error.clone(), cx))
            .child(
                Button::new("create-community-submit")
                    .primary()
                    .w_full()
                    .label(if self.pending {
                        tr::creating()
                    } else {
                        tr::create()
                    })
                    .disabled(!ready)
                    .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
            )
    }
}

/// Where the Add a community dialog is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddStep {
    Choose,
    Create,
    Join,
    /// Signing in at another server (`crate::servers::OtherServerForm`).
    Server,
}

/// Getting into a community in two steps (`AddCommunityDialog`): choose between making one,
/// joining one with an invite, and, where the home takes part in federation, signing in at
/// another server, then name it, give the invite, or name the server.
pub struct AddCommunity {
    sync: Sync,
    navigate: Navigate,
    /// `None` where the home takes no part in federation, so there is no other server to add.
    servers: Option<Servers>,
    step: AddStep,
    form: Option<AnyView>,
}

impl AddCommunity {
    fn go(&mut self, step: AddStep, window: &mut Window, cx: &mut Context<Self>) {
        self.go_filled(step, None, window, cx);
    }

    /// Goes to `step`, the server step filled in with `prefill`; the back arrow's return to the
    /// choice forgets what was filled.
    fn go_filled(
        &mut self,
        step: AddStep,
        prefill: Option<Prefill>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sync, navigate) = (self.sync.clone(), self.navigate.clone());
        self.form = match step {
            AddStep::Choose => None,
            AddStep::Create => Some(
                cx.new(|cx| CreateCommunity::new(sync, navigate, window, cx))
                    .into(),
            ),
            AddStep::Join => {
                // Another deployment's registration invite gives way to the server step.
                let add = cx.entity().downgrade();
                let other_server: OtherServer = Rc::new(move |prefill, window, cx| {
                    add.update(cx, |add, cx| {
                        let taken = add.servers.is_some();
                        if taken {
                            add.go_filled(AddStep::Server, Some(prefill), window, cx);
                        }
                        taken
                    })
                    .unwrap_or(false)
                });
                Some(
                    cx.new(|cx| JoinForm::new(sync, navigate, true, other_server, window, cx))
                        .into(),
                )
            }
            AddStep::Server => self.servers.clone().map(|servers| {
                cx.new(|cx| OtherServerForm::new(servers, prefill, window, cx))
                    .into()
            }),
        };
        self.step = step;
        cx.notify();
    }
}

impl Render for AddCommunity {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let heading = match self.step {
            AddStep::Choose => None,
            AddStep::Create => Some(tr::create_community()),
            AddStep::Join => Some(tr::join_community()),
            AddStep::Server => Some(tr::deployments::use_other()),
        };
        if let (Some(heading), Some(form)) = (heading, self.form.clone()) {
            return v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("add-community-back")
                                .ghost()
                                .small()
                                .icon(Icon::ArrowLeft)
                                .accessibility_label(tr::back())
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.go(AddStep::Choose, window, cx)
                                })),
                        )
                        .child(
                            spoken::heading("add-community-heading", 2, heading)
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                )
                .child(form);
        }
        let options = [
            Some((
                AddStep::Create,
                tr::create_community(),
                tr::create_community_hint(),
            )),
            Some((
                AddStep::Join,
                tr::join_community(),
                tr::join_community_hint(),
            )),
            self.servers.as_ref().map(|_| {
                (
                    AddStep::Server,
                    tr::deployments::use_other(),
                    tr::deployments::use_other_hint(),
                )
            }),
        ];
        v_flex()
            .gap_2()
            .children(options.into_iter().flatten().map(|(step, title, help)| {
                v_flex()
                    .id(SharedString::from(format!("add-community-{step:?}")))
                    .role(Role::Button)
                    .aria_label(title.clone())
                    .aria_description(help.clone())
                    .gap_0p5()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|row| row.bg(theme.accent))
                    .on_click(cx.listener(move |view, _, window, cx| view.go(step, window, cx)))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(help),
                    )
                    .test_support()
            }))
    }
}

/// Opens the Add a community dialog at `step`.
pub fn open_add_community(
    sync: &Sync,
    navigate: &Navigate,
    servers: Option<Servers>,
    step: AddStep,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|_| AddCommunity {
        sync: sync.clone(),
        navigate: navigate.clone(),
        servers,
        step: AddStep::Choose,
        form: None,
    });
    view.update(cx, |view, cx| view.go(step, window, cx));
    // Enter in a field sends that field's form, which closes the dialog once it is done.
    dialogs::open(window, cx, Enter::InFields, move |dialog, _, _| {
        dialog.title(tr::add_community()).child(view.clone())
    });
}

/// What the home shows when the caller belongs to no community (`Home.tsx`): why there is
/// nothing, a way to make one, the join form, and beneath them `foot`.
pub fn empty_home(
    sync: &Sync,
    navigate: &Navigate,
    join: &Entity<JoinForm>,
    foot: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let (sync, navigate) = (sync.clone(), navigate.clone());
    // Centred while it fits, and scrolled where a large zoom or a short window leaves it taller
    // than the pane.
    let content = v_flex()
        .min_h(relative(1.))
        .items_center()
        .justify_center()
        .gap_2()
        .p_6()
        .child(
            div()
                .id("no-communities-heading")
                .test_support()
                .role(Role::Heading)
                .aria_label(tr::no_communities_heading())
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr::no_communities_heading()),
        )
        .child(
            div()
                .max_w(px(448.))
                .text_center()
                .text_color(tokens.ink_muted)
                .child(tr::no_communities_hint()),
        )
        .child(
            div().mt_2().child(
                Button::new("empty-create-community")
                    .primary()
                    .label(tr::create_community())
                    .on_click(move |_, window, cx| {
                        open_add_community(&sync, &navigate, None, AddStep::Create, window, cx)
                    }),
            ),
        )
        .child(
            div()
                .mt_4()
                .text_sm()
                .text_color(tokens.ink_faint)
                .child(tr::or_join()),
        )
        .child(div().w_full().max_w(px(384.)).child(join.clone()))
        .children(foot);
    div()
        .id("no-communities")
        .role(Role::ScrollView)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .child(content)
        .test_support()
        .into_any_element()
}
