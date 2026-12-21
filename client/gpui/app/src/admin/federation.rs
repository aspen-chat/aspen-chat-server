//! Federation (`Federation.tsx`), for holders of Manage federation: this deployment's domain and
//! key, its gates, which are changed here for every server at once, adding other deployments
//! (each contacted at once, pinning its key), and the directory of those known, where each is
//! checked again, put on and taken off the lists the gates read, has a changed key reviewed and
//! accepted, has its note changed, or is forgotten.

use super::directory::{Column, Directory, Load, Shape};
use super::parts::{Cell, Width, choice_checkbox, choice_row, field, read_failed, section};
use crate::failure::failure_text;
use crate::fonts::CodeFont;
use crate::icons::Icon;
use crate::manage::{Send, failed, open_confirm_then};
use crate::settings_search::{Setting, anchor};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{ContactOutcome, FederatedDeployment, FederationOverview, Gate};
use aspen_client_core::deployment_admin::{
    Gates, SETTABLE_GATES, Who, gate_name, list_hint, list_name,
};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::federation::{FederationList, Origin};
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "admin-federation";

/// How long the copy button says it copied.
const COPIED: Duration = Duration::from_millis(1500);

pub struct Federation {
    sync: Sync,
    io: Io,
    overview: Option<FederationOverview>,
    read_error: Option<String>,
    /// The gates as the deployment last answered them, and as the form holds them.
    gates: Option<(Gates, Gates)>,
    gates_saving: bool,
    gates_done: bool,
    gates_error: Option<String>,
    domain: Entity<InputState>,
    note: Entity<InputState>,
    adding: bool,
    add_error: Option<String>,
    /// What came of the last deployment added.
    added: Option<String>,
    copied: Option<Task<()>>,
    directory: Entity<Directory<FederatedDeployment>>,
    /// The deployments being checked now.
    checking: HashSet<String>,
    /// What came of the last check of each deployment, and whether it is a problem.
    said: HashMap<String, (String, bool)>,
    _reading: Option<Task<()>>,
    _fields: [Subscription; 2],
}

impl Federation {
    pub fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let max_note = sync
            .client()
            .known_limits()
            .map(|limits| limits.federation_note_chars);
        let domain = cx.new(|cx| {
            InputState::new(window, cx)
                .spell_check(false)
                .placeholder(tr::federation::domain_placeholder())
        });
        let note = cx
            .new(|cx| InputState::new(window, cx).placeholder(tr::federation::note_placeholder()));
        let fields = [
            cx.subscribe_in(&domain, window, |_, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &note,
                window,
                move |_, input, event: &InputEvent, window, cx| {
                    if let InputEvent::Change = event {
                        if let Some(cut) =
                            crate::edit_profile::within(&input.read(cx).value(), max_note)
                        {
                            input.update(cx, |input, cx| input.set_value(cut, window, cx));
                        }
                        cx.notify();
                    }
                },
            ),
        ];
        let directory = Self::directory(&sync, &io, window, cx);
        let mut view = Federation {
            sync,
            io,
            overview: None,
            read_error: None,
            gates: None,
            gates_saving: false,
            gates_done: false,
            gates_error: None,
            domain,
            note,
            adding: false,
            add_error: None,
            added: None,
            copied: None,
            directory,
            checking: HashSet::new(),
            said: HashMap::new(),
            _reading: None,
            _fields: fields,
        };
        view.reload(cx);
        view
    }

    fn directory(
        sync: &Sync,
        io: &Io,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Directory<FederatedDeployment>> {
        let federation = cx.entity().downgrade();
        let cell = |draw: fn(
            &Federation,
            &FederatedDeployment,
            &WeakEntity<Federation>,
            &App,
        ) -> AnyElement| {
            let federation = federation.clone();
            Rc::new(
                move |row: &FederatedDeployment, _: &mut Window, cx: &mut App| {
                    federation
                        .upgrade()
                        .map(|view| Cell::element(draw(view.read(cx), row, &federation, cx)))
                        .unwrap_or_else(|| Cell::text(String::new()))
                },
            )
        };
        let io = io.clone();
        let shape = Shape {
            id: "admin-federation-deployments",
            title: tr::federation::known(),
            search_label: tr::federation::search(),
            row_key: |row: &FederatedDeployment| row.domain.to_string(),
            id_thing: None,
            columns: vec![
                Column {
                    heading: tr::federation::domain(),
                    width: Width::Share(2.),
                    numeric: false,
                    sort: None,
                    cell: cell(Federation::domain_cell),
                },
                Column {
                    heading: tr::federation::key(),
                    width: Width::Share(1.25),
                    numeric: false,
                    sort: None,
                    cell: cell(Federation::key_cell),
                },
                Column {
                    heading: tr::federation::last_contact(),
                    width: Width::Share(1.25),
                    numeric: false,
                    sort: None,
                    cell: Rc::new(move |row: &FederatedDeployment, _, cx| {
                        Cell::element(last_contact(row, &io, cx))
                    }),
                },
                Column {
                    heading: tr::federation::admits(),
                    width: Width::Share(1.),
                    numeric: false,
                    sort: None,
                    cell: Rc::new(|row: &FederatedDeployment, _, cx| {
                        Cell::element(admits(row, cx))
                    }),
                },
                Column {
                    heading: tr::admin::actions(),
                    width: Width::Share(1.75),
                    numeric: false,
                    sort: None,
                    cell: cell(Federation::actions_cell),
                },
            ],
            default_sort: None,
        };
        let load: Load<FederatedDeployment> = Rc::new(|sync, query| {
            async move { sync.federated_deployments(&query).await }.boxed_local()
        });
        let sync = sync.clone();
        cx.new(|cx| Directory::new(sync, shape, load, window, cx))
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self._reading = Some(cx.spawn(async move |view, cx| {
            let read = sync.federation().await;
            let _ = view.update(cx, |view, cx| {
                match read {
                    Ok(overview) => view.landed(overview),
                    Err(error) => {
                        view.read_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Holds `overview`, starting the gates' form from it.
    fn landed(&mut self, overview: FederationOverview) {
        let gates = Gates::of(&overview);
        self.gates = Some((gates, gates));
        self.overview = Some(overview);
        self.read_error = None;
    }

    /// Reads the directory again, as after a change to one of its rows.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.directory
            .update(cx, |directory, cx| directory.reload(cx));
    }

    fn set_gate(
        &mut self,
        who: Who,
        change: impl FnOnce(&mut aspen_client_core::deployment_admin::KindGates),
        cx: &mut Context<Self>,
    ) {
        if let Some((_, draft)) = &mut self.gates {
            change(draft.kind_mut(who));
            self.gates_done = false;
            cx.notify();
        }
    }

    fn save_gates(&mut self, cx: &mut Context<Self>) {
        let Some((saved, draft)) = &self.gates else {
            return;
        };
        let change = draft.change_from(saved);
        if change == Default::default() {
            return;
        }
        self.gates_saving = true;
        self.gates_error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let answer = sync.update_federation(&change).await;
            let _ = view.update(cx, |view, cx| {
                view.gates_saving = false;
                match answer {
                    Ok(overview) => {
                        view.landed(overview);
                        view.gates_done = true;
                        view.changed(cx);
                    }
                    Err(error) => {
                        view.gates_error =
                            Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Adds the deployment typed and contacts it at once, saying what came of it.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let domain = self.domain.read(cx).value().trim().to_owned();
        if self.adding || domain.is_empty() {
            return;
        }
        let note = self.note.read(cx).value().to_string();
        self.adding = true;
        self.add_error = None;
        self.added = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |view, cx| {
            let added = match sync.add_federated_deployment(&domain, &note).await {
                Ok(added) => added,
                Err(error) => {
                    let _ = view.update(cx, |view, cx| {
                        view.adding = false;
                        view.add_error = Some(failure_text(&error, view.sync.client().base_url()));
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = view.update_in(cx, |view, window, cx| {
                view.domain
                    .update(cx, |input, cx| input.set_value("", window, cx));
                view.note
                    .update(cx, |input, cx| input.set_value("", window, cx));
            });
            let domain = added.domain.to_string();
            let contacted = sync.contact_federated_deployment(&domain).await;
            let _ = view.update(cx, |view, cx| {
                view.added = Some(match contacted {
                    Ok(contacted) => outcome(contacted.outcome, &domain)
                        .unwrap_or_else(|| tr::federation::added(&domain)),
                    Err(error) => tr::federation::added_not_reached(
                        &domain,
                        failure_text(&error, view.sync.client().base_url()),
                    ),
                });
                view.adding = false;
                view.changed(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check(&mut self, domain: String, cx: &mut Context<Self>) {
        if !self.checking.insert(domain.clone()) {
            return;
        }
        self.said.remove(&domain);
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let contacted = sync.contact_federated_deployment(&domain).await;
            let _ = view.update(cx, |view, cx| {
                view.checking.remove(&domain);
                match contacted {
                    Ok(contacted) => {
                        let problem = contacted.outcome == ContactOutcome::KeyChanged;
                        if let Some(said) = outcome(contacted.outcome, &domain) {
                            view.said.insert(domain, (said, problem));
                        }
                        view.changed(cx);
                    }
                    Err(error) => {
                        let said = failure_text(&error, view.sync.client().base_url());
                        view.said.insert(domain, (said, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = view.update(cx, |view, cx| {
                view.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn domain_cell(
        &self,
        row: &FederatedDeployment,
        federation: &WeakEntity<Federation>,
        cx: &App,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let domain = row.domain.to_string();
        let origin = match row.origin {
            Origin::Administrator => Some(tr::federation::origin::administrator()),
            Origin::Terminal => Some(tr::federation::origin::terminal()),
            Origin::FirstContact => Some(tr::federation::origin::first_contact()),
            // A way of coming to be known that a newer deployment names, left unsaid.
            Origin::Unrecognized => None,
        };
        let when = figures::instant(self.io.local_time(row.created_at.timestamp_millis()));
        let line = match origin {
            Some(origin) => format!("{origin} · {when}"),
            None => when,
        };
        let (federation, row_owned) = (federation.clone(), row.clone());
        v_flex()
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(domain.clone()))
            .children(row.note.clone().map(|note| {
                div()
                    .text_xs()
                    .text_color(tokens.ink_muted)
                    .line_clamp(2)
                    .child(note)
            }))
            .child(div().text_xs().text_color(tokens.ink_muted).child(line))
            .child(
                h_flex().child(
                    Button::new(SharedString::from(format!("federation-note-{domain}")))
                        .ghost()
                        .xsmall()
                        .h_6()
                        .text_color(tokens.ink_muted)
                        .label(if row.note.is_none() {
                            tr::federation::add_note()
                        } else {
                            tr::federation::edit_note()
                        })
                        .on_click(move |_, window, cx| {
                            NoteForm::open(federation.clone(), &row_owned, window, cx)
                        }),
                ),
            )
            .into_any_element()
    }

    fn key_cell(
        &self,
        row: &FederatedDeployment,
        _: &WeakEntity<Federation>,
        cx: &App,
    ) -> AnyElement {
        let tokens = cx.tokens();
        v_flex()
            .gap_1()
            .child(match &row.public_key_fingerprint {
                None => div()
                    .text_color(tokens.ink_muted)
                    .child(tr::federation::not_contacted()),
                Some(fingerprint) => div().code_font(cx).text_xs().child(fingerprint.clone()),
            })
            .children(row.offered_key.is_some().then(|| {
                super::parts::status(Icon::Warning, tokens.danger, tr::federation::new_key())
            }))
            .into_any_element()
    }

    fn actions_cell(
        &self,
        row: &FederatedDeployment,
        federation: &WeakEntity<Federation>,
        cx: &App,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let domain = row.domain.to_string();
        let checking = self.checking.contains(&domain);
        let said = self.said.get(&domain).cloned();
        let lists_in_force = self
            .overview
            .as_ref()
            .map(|overview| overview.lists_in_force.clone())
            .unwrap_or_default();
        let button = |key: &str, label: String, spoken: String| {
            Button::new(SharedString::from(format!("federation-{key}-{domain}")))
                .ghost()
                .xsmall()
                .h_6()
                .text_color(tokens.ink_muted)
                .label(label)
                .accessibility_label(spoken)
        };
        let check = {
            let (federation, domain) = (federation.clone(), domain.clone());
            button(
                "check",
                if checking {
                    tr::federation::checking()
                } else {
                    tr::federation::check()
                },
                tr::federation::check_label(&domain),
            )
            .disabled(checking)
            .on_click(move |_, _, cx| {
                let _ = federation.update(cx, |view, cx| view.check(domain.clone(), cx));
            })
        };
        let lists = {
            let (federation, row) = (federation.clone(), row.clone());
            button(
                "lists",
                tr::federation::lists(),
                tr::federation::lists_label(&domain),
            )
            .on_click(move |_, window, cx| {
                ListsDialog::open(federation.clone(), &row, lists_in_force.clone(), window, cx)
            })
        };
        let review = row.offered_key.clone().map(|offered| {
            let (federation, row) = (federation.clone(), row.clone());
            button(
                "review-key",
                tr::federation::review_key(),
                tr::federation::review_key_label(&domain),
            )
            .text_color(tokens.danger)
            .on_click(move |_, window, cx| {
                review_key(federation.clone(), &row, offered.clone(), window, cx)
            })
        });
        let forget = {
            let (federation, domain) = (federation.clone(), domain.clone());
            button(
                "forget",
                tr::federation::forget(),
                tr::federation::forget_label(&domain),
            )
            .text_color(tokens.danger)
            .on_click(move |_, window, cx| forget(federation.clone(), domain.clone(), window, cx))
        };
        v_flex()
            .w_full()
            .min_w_0()
            .items_end()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .gap_1()
                    .child(check)
                    .child(lists)
                    .children(review)
                    .child(forget),
            )
            .children(said.map(|(said, problem)| {
                div()
                    .id(SharedString::from(format!("federation-said-{domain}")))
                    .test_support()
                    .role(Role::Status)
                    .aria_label(said.clone())
                    .text_xs()
                    .when(problem, |line| line.text_color(tokens.danger))
                    .child(said)
            }))
            .into_any_element()
    }

    /// This deployment's domain, protocol, and key.
    fn identity(
        &self,
        overview: &FederationOverview,
        domain: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let row = |label: String, value: AnyElement| {
            h_flex()
                .items_baseline()
                .gap_4()
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_color(tokens.ink_muted)
                        .child(label),
                )
                .child(div().min_w_0().flex_1().child(value))
        };
        let key = match &overview.key_fingerprint {
            None => div()
                .text_color(tokens.ink_muted)
                .child(tr::federation::key_pending())
                .into_any_element(),
            Some(fingerprint) => {
                let copy = fingerprint.clone();
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("federation-own-key")
                            .test_support()
                            .role(Role::Label)
                            .aria_label(fingerprint.clone())
                            .code_font(cx)
                            .text_xs()
                            .child(fingerprint.clone()),
                    )
                    .child(
                        Button::new("federation-copy-key")
                            .ghost()
                            .xsmall()
                            .h_6()
                            .text_color(tokens.ink_muted)
                            .label(if self.copied.is_some() {
                                tr::federation::copied()
                            } else {
                                tr::federation::copy_key()
                            })
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.copy(copy.clone(), cx)),
                            ),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .gap_2()
            .text_sm()
            .child(row(
                tr::federation::domain(),
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(domain.to_owned())
                    .into_any_element(),
            ))
            .child(row(
                tr::federation::protocol(),
                div()
                    .child(tr::federation::runs(
                        format!("{} {}", overview.software.name, overview.software.version),
                        overview.protocol.range(),
                    ))
                    .into_any_element(),
            ))
            .child(row(tr::federation::key(), key))
            .into_any_element()
    }

    /// The gates of users and of bots, each way, with whether a kind's two gates share one list
    /// and whether a first arrival needs a registration invite.
    fn gates_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((saved, draft)) = self.gates else {
            return div().into_any_element();
        };
        let changed = draft.change_from(&saved) != Default::default();
        let view = cx.entity().downgrade();
        let kinds = [
            (Who::Users, "users", tr::federation::users(), draft.users),
            (Who::Bots, "bots", tr::federation::bots(), draft.bots),
        ];
        let options = |current: Gate| {
            let mut options: Vec<(Gate, String)> = SETTABLE_GATES
                .iter()
                .map(|gate| (*gate, gate_name(*gate)))
                .collect();
            // A gate this build may not set stays shown as it is until another is chosen.
            if !SETTABLE_GATES.contains(&current) {
                options.push((current, gate_name(current)));
            }
            options
        };
        let groups: Vec<AnyElement> = kinds
            .into_iter()
            .map(|(who, key, name, gates)| {
                let gate_row = |way: &str, label: String, current: Gate, going: bool| {
                    let view = view.clone();
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(label.clone()))
                        .child(choice_row(
                            &format!("federation-{key}-{way}"),
                            format!("{name}: {label}"),
                            options(current),
                            current,
                            move |gate, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.set_gate(
                                        who,
                                        |gates| {
                                            if going {
                                                gates.emigration = gate;
                                            } else {
                                                gates.immigration = gate;
                                            }
                                        },
                                        cx,
                                    )
                                });
                            },
                            cx,
                        ))
                };
                let shared = {
                    let view = view.clone();
                    choice_checkbox(
                        SharedString::from(format!("federation-{key}-shared")),
                        tr::federation::shared_list(),
                        Some(tr::federation::shared_list_hint()),
                        gates.shared_list,
                        false,
                        move |on, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.set_gate(who, |gates| gates.shared_list = on, cx)
                            });
                        },
                        cx,
                    )
                };
                let invite = {
                    let view = view.clone();
                    choice_checkbox(
                        SharedString::from(format!("federation-{key}-invite")),
                        tr::federation::immigration_invite_required(),
                        None,
                        gates.invite_required,
                        false,
                        move |on, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.set_gate(who, |gates| gates.invite_required = on, cx)
                            });
                        },
                        cx,
                    )
                };
                v_flex()
                    .id(SharedString::from(format!("federation-{key}-gates")))
                    .role(Role::Group)
                    .aria_label(name.clone())
                    .gap_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_4()
                            .child(gate_row(
                                "going",
                                tr::federation::going(),
                                gates.emigration,
                                true,
                            ))
                            .child(gate_row(
                                "coming",
                                tr::federation::coming(),
                                gates.immigration,
                                false,
                            )),
                    )
                    .child(shared)
                    .child(invite)
                    .into_any_element()
            })
            .collect();
        let tokens = cx.tokens();
        v_flex()
            .id("federation-gates")
            .role(Role::Form)
            .aria_label(tr::federation::gates())
            .gap_3()
            .child(super::parts::subheading(
                "federation-gates-heading",
                tr::federation::gates(),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(tr::federation::gates_hint()),
            )
            .children(groups)
            .children(failed(
                "federation-gates-failed",
                self.gates_error.clone(),
                cx,
            ))
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("federation-gates-save")
                            .primary()
                            .large()
                            .label(if self.gates_saving {
                                tr::federation::saving_gates()
                            } else {
                                tr::federation::save_gates()
                            })
                            .disabled(self.gates_saving || !changed)
                            .on_click(cx.listener(|view, _, _, cx| view.save_gates(cx))),
                    )
                    .children(self.gates_done.then(|| {
                        let said = tr::federation::gates_saved();
                        div()
                            .id("federation-gates-saved")
                            .test_support()
                            .role(Role::Status)
                            .aria_label(said.clone())
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .child(said)
                    })),
            )
            .into_any_element()
    }

    fn add_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let typed = !self.domain.read(cx).value().trim().is_empty();
        v_flex()
            .id("federation-add")
            .role(Role::Form)
            .aria_label(tr::federation::add())
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .child(super::parts::subheading(
                "federation-add-heading",
                tr::federation::add(),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(tr::federation::add_hint()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .child(div().flex_1().min_w(px(240.)).child(field(
                        "federation-add-domain",
                        tr::federation::domain(),
                        None,
                        &self.domain,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(240.)).child(field(
                        "federation-add-note",
                        tr::federation::note(),
                        None,
                        &self.note,
                        cx,
                    ))),
            )
            .children(failed("federation-add-failed", self.add_error.clone(), cx))
            .children(self.added.clone().map(|said| {
                div()
                    .id("federation-added")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(said.clone())
                    .text_sm()
                    .child(said)
            }))
            .child(
                h_flex().child(
                    Button::new("federation-add-submit")
                        .primary()
                        .large()
                        .label(if self.adding {
                            tr::federation::adding()
                        } else {
                            tr::federation::add_button()
                        })
                        .disabled(self.adding || !typed)
                        .on_click(cx.listener(|view, _, window, cx| view.add(window, cx))),
                ),
            )
            .into_any_element()
    }
}

/// What came of contacting `domain`; `None` for an outcome a newer deployment names, which the
/// row's state, read again, shows instead.
fn outcome(outcome: ContactOutcome, domain: &str) -> Option<String> {
    Some(match outcome {
        ContactOutcome::Pinned => tr::federation::outcome::pinned(domain),
        ContactOutcome::Confirmed => tr::federation::outcome::confirmed(domain),
        ContactOutcome::HandedOver => tr::federation::outcome::handed_over(domain),
        ContactOutcome::KeyChanged => tr::federation::outcome::key_changed(domain),
        ContactOutcome::Unrecognized => return None,
    })
}

fn last_contact(row: &FederatedDeployment, io: &Io, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let runs = row.protocol.as_ref().map(|protocol| {
        let software = row.software.as_ref().map_or_else(
            || "?".to_owned(),
            |software| format!("{} {}", software.name, software.version),
        );
        tr::federation::runs(software, protocol.range())
    });
    v_flex()
        .gap_1()
        .children(
            row.last_contact_at
                .map(|at| div().child(figures::instant(io.local_time(at.timestamp_millis())))),
        )
        .children(runs.map(|runs| div().text_xs().text_color(tokens.ink_muted).child(runs)))
        .children((!row.compatible).then(|| {
            super::parts::status(Icon::Warning, tokens.danger, tr::federation::incompatible())
        }))
        .into_any_element()
}

/// Who a deployment admits, as its gates and lists decide now.
fn admits(row: &FederatedDeployment, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let admission = &row.admission;
    let admitted: Vec<String> = [
        (
            admission.users_emigration,
            tr::federation::admission::users_emigration(),
        ),
        (
            admission.users_immigration,
            tr::federation::admission::users_immigration(),
        ),
        (
            admission.bots_emigration,
            tr::federation::admission::bots_emigration(),
        ),
        (
            admission.bots_immigration,
            tr::federation::admission::bots_immigration(),
        ),
    ]
    .into_iter()
    .filter_map(|(admits, said)| admits.then_some(said))
    .collect();
    if admitted.is_empty() {
        return div()
            .text_color(tokens.ink_muted)
            .child(tr::federation::admits_none())
            .into_any_element();
    }
    h_flex()
        .flex_wrap()
        .gap_1()
        .children(admitted.into_iter().map(|said| {
            div()
                .px_1p5()
                .rounded_sm()
                .bg(tokens.surface_hover)
                .text_xs()
                .whitespace_nowrap()
                .child(said)
        }))
        .into_any_element()
}

/// Shows a deployment's pinned and offered keys, and accepts the offered one: exactly that key,
/// so one offered since is not accepted unseen.
fn review_key(
    federation: WeakEntity<Federation>,
    row: &FederatedDeployment,
    offered: String,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(sync) = federation.upgrade().map(|view| view.read(cx).sync.clone()) else {
        return;
    };
    let domain = row.domain.to_string();
    let hint = [
        tr::federation::key_hint(),
        format!(
            "{}: {}",
            tr::federation::pinned_key(),
            row.public_key_fingerprint.clone().unwrap_or_default()
        ),
        format!(
            "{}: {}",
            tr::federation::offered_key(),
            row.offered_key_fingerprint.clone().unwrap_or_default()
        ),
    ]
    .join("\n");
    let work: Send<()> = {
        let domain = domain.clone();
        Rc::new(move |sync, ()| {
            let (domain, offered) = (domain.clone(), offered.clone());
            async move {
                sync.accept_federated_deployment_key(&domain, offered)
                    .await
                    .map(|_| ())
            }
            .boxed_local()
        })
    };
    open_confirm_then(
        &sync,
        tr::federation::key_heading(&domain).into(),
        hint.into(),
        tr::federation::accept_key().into(),
        Some(tr::federation::accepting().into()),
        work,
        Rc::new(move |_, cx| {
            let _ = federation.update(cx, |view, cx| view.changed(cx));
        }),
        window,
        cx,
    );
}

/// Forgets a deployment, after asking: its pinned key and the lists it is on.
fn forget(federation: WeakEntity<Federation>, domain: String, window: &mut Window, cx: &mut App) {
    let Some(sync) = federation.upgrade().map(|view| view.read(cx).sync.clone()) else {
        return;
    };
    let work: Send<()> = {
        let domain = domain.clone();
        Rc::new(move |sync, ()| {
            let domain = domain.clone();
            async move { sync.remove_federated_deployment(&domain).await }.boxed_local()
        })
    };
    open_confirm_then(
        &sync,
        tr::federation::forget_heading(&domain).into(),
        tr::federation::forget_hint().into(),
        tr::federation::forget().into(),
        Some(tr::federation::forgetting().into()),
        work,
        Rc::new(move |_, cx| {
            let _ = federation.update(cx, |view, cx| view.changed(cx));
        }),
        window,
        cx,
    );
}

/// Puts a deployment on the lists in force, or takes it off, a checkbox each, each change sent
/// as it is made (`ListsDialog`). A list this build does not know cannot be named back to the
/// deployment, so it is not offered.
pub struct ListsDialog {
    federation: WeakEntity<Federation>,
    sync: Sync,
    domain: String,
    lists_in_force: Vec<FederationList>,
    on: HashSet<FederationList>,
    error: Option<String>,
}

impl ListsDialog {
    fn open(
        federation: WeakEntity<Federation>,
        row: &FederatedDeployment,
        lists_in_force: Vec<FederationList>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(sync) = federation.upgrade().map(|view| view.read(cx).sync.clone()) else {
            return;
        };
        let domain = row.domain.to_string();
        let dialog = cx.new(|_| ListsDialog {
            federation,
            sync,
            domain: domain.clone(),
            lists_in_force,
            on: row.lists.iter().copied().collect(),
            error: None,
        });
        // Checkboxes alone, each saved as it is ticked: there is no form for Enter to submit.
        crate::manage::open(
            tr::federation::lists_heading(&domain).into(),
            dialog,
            crate::dialogs::Enter::Nothing,
            window,
            cx,
        );
    }

    fn set(&mut self, list: FederationList, listed: bool, cx: &mut Context<Self>) {
        let before = self.on.clone();
        if listed {
            self.on.insert(list);
        } else {
            self.on.remove(&list);
        }
        self.error = None;
        let (sync, domain) = (self.sync.clone(), self.domain.clone());
        cx.spawn(async move |dialog, cx| {
            let done = sync.set_federation_listed(&domain, list, listed).await;
            let _ = dialog.update(cx, |dialog, cx| {
                match done {
                    Ok(()) => {
                        let _ = dialog.federation.update(cx, |view, cx| view.changed(cx));
                    }
                    Err(error) => {
                        dialog.on = before;
                        dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for ListsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = if self.lists_in_force.is_empty() {
            tr::federation::no_lists_in_force()
        } else {
            tr::federation::lists_hint()
        };
        let boxes: Vec<AnyElement> = self
            .lists_in_force
            .iter()
            .map(|list| {
                let list = *list;
                let dialog = cx.entity().downgrade();
                choice_checkbox(
                    SharedString::from(format!("federation-list-{}", list_name(list))),
                    list_name(list),
                    list_hint(list),
                    self.on.contains(&list),
                    false,
                    move |on, _, cx| {
                        let _ = dialog.update(cx, |dialog, cx| dialog.set(list, on, cx));
                    },
                    cx,
                )
            })
            .collect();
        v_flex()
            .gap_3()
            .child(super::parts::note("federation-lists-hint", hint, cx))
            .child(v_flex().gap_2().children(boxes))
            .children(failed("federation-lists-failed", self.error.clone(), cx))
    }
}

/// Changes the note kept on a deployment, or clears it when left empty (`NoteForm`).
pub struct NoteForm {
    federation: WeakEntity<Federation>,
    sync: Sync,
    domain: String,
    was: String,
    input: Entity<InputState>,
    saving: bool,
    error: Option<String>,
    _input: Subscription,
}

impl crate::unsaved::Unsaved for NoteForm {
    fn unsaved(&self, cx: &App) -> bool {
        self.input.read(cx).value().as_ref() != self.was
    }
}

impl NoteForm {
    fn open(
        federation: WeakEntity<Federation>,
        row: &FederatedDeployment,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(sync) = federation.upgrade().map(|view| view.read(cx).sync.clone()) else {
            return;
        };
        let domain = row.domain.to_string();
        let was = row.note.clone().unwrap_or_default();
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.federation_note_chars);
        let form = cx.new(|cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr::federation::note_placeholder())
            });
            input.update(cx, |input, cx| {
                input.set_value(was.clone(), window, cx);
                input.focus(window, cx);
            });
            let watch = cx.subscribe_in(
                &input,
                window,
                move |form: &mut NoteForm, input, event, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => form.save(window, cx),
                        InputEvent::Change => {
                            if let Some(cut) =
                                crate::edit_profile::within(&input.read(cx).value(), max)
                            {
                                input.update(cx, |input, cx| input.set_value(cut, window, cx));
                            }
                            form.error = None;
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    }
                    cx.notify();
                },
            );
            NoteForm {
                federation,
                sync,
                domain: domain.clone(),
                was,
                input,
                saving: false,
                error: None,
                _input: watch,
            }
        });
        let title: SharedString = tr::federation::note_heading(&domain).into();
        let guarded = form.clone();
        // The note's field saves on Enter itself.
        let enter = crate::dialogs::Enter::InFields;
        crate::unsaved::open(&guarded, enter, window, cx, move |dialog, _, _| {
            dialog.title(title.clone()).child(form.clone())
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let note = self.input.read(cx).value().trim().to_owned();
        let note = (!note.is_empty()).then_some(note);
        self.saving = true;
        self.error = None;
        let (sync, domain) = (self.sync.clone(), self.domain.clone());
        cx.spawn_in(window, async move |form, cx| {
            let saved = sync.set_federated_deployment_note(&domain, note).await;
            let _ = form.update_in(cx, |form, window, cx| {
                form.saving = false;
                match saved {
                    Ok(_) => {
                        form.was = form.input.read(cx).value().to_string();
                        let _ = form.federation.update(cx, |view, cx| view.changed(cx));
                        window.close_dialog(cx);
                    }
                    Err(error) => {
                        form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for NoteForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(field(
                "federation-note-field",
                tr::federation::note(),
                None,
                &self.input,
                cx,
            ))
            .children(failed("federation-note-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("federation-note-save")
                        .primary()
                        .large()
                        .label(tr::save())
                        .disabled(self.saving)
                        .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                ),
            )
    }
}

impl Render for Federation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut shown = section(
            ID,
            tr::federation::title(),
            Some(tr::federation::hint()),
            cx,
        );
        if let Some(error) = self.read_error.clone() {
            let view = cx.entity().downgrade();
            shown = shown.child(read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            ));
        }
        match self.overview.clone() {
            None => {
                if self.read_error.is_none() {
                    shown = shown.child(
                        waiting::loading("federation-loading")
                            .gap_2()
                            .child(waiting::skeleton().h(px(14.)).w(px(240.)))
                            .child(waiting::skeleton().h(px(14.)).w(px(320.)))
                            .child(waiting::skeleton().h(px(96.)).w_full()),
                    );
                }
            }
            Some(overview) => match overview.domain.clone() {
                None => {
                    shown = shown.child(super::parts::note(
                        "federation-not-federating",
                        tr::federation::not_federating(),
                        cx,
                    ));
                }
                Some(domain) => {
                    let tokens = cx.tokens();
                    shown = shown
                        .child(
                            v_flex()
                                .gap_3()
                                .p_4()
                                .rounded_lg()
                                .border_1()
                                .border_color(tokens.line)
                                .child(self.identity(&overview, &domain, cx))
                                .child(anchor(
                                    Setting::AdminFederationGates,
                                    self.gates_form(cx),
                                    cx,
                                )),
                        )
                        .child(anchor(Setting::AdminFederationAdd, self.add_form(cx), cx));
                }
            },
        }
        v_flex().gap_4().child(shown).child(self.directory.clone())
    }
}
