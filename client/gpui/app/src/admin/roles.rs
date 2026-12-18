//! The deployment's roles (`DeploymentRoles.tsx`), highest first, and the editor for the one
//! chosen. Those who may manage deployment roles create, move, rename, colour, change, and delete
//! the roles below their own highest, giving only permissions they hold; everyone else sees them
//! as they are. A permission another chosen one includes is held whatever its box says, and its
//! box says so.

use super::parts::{Read, read_failed, section};
use crate::copy_id::{CopyIdButton, IdThing};
use crate::edit_profile::within;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::colors::{FIRST_HUE, hue_color, hue_picker};
use crate::manage::{failed, hint};
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::AdminAccess;
use aspen_client_core::admin::{deployment_permission_text, included_by, moved, rank_of};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::DeploymentRoleId;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::DeploymentRole;
use aspen_wire::message_enum::request::{DeploymentRoleCreateRequest, DeploymentRoleUpdateRequest};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;

const ID: &str = "admin-roles";

/// The roles and the caller's standing among them, read together.
type Standing = (Vec<DeploymentRole>, AdminAccess);

/// The role being changed, as the editor holds it.
#[derive(Clone, PartialEq)]
struct Draft {
    name: String,
    permissions: HashSet<DeploymentPermission>,
    hue: Option<i16>,
}

impl Draft {
    fn of(role: &DeploymentRole) -> Draft {
        Draft {
            name: role.name.clone(),
            permissions: role.permissions.iter().copied().collect(),
            hue: role.hue,
        }
    }

    /// What saving asks of `role`: each field that changed. The permissions are sent whole, in
    /// the deployment's order, those of `role` this build does not know among them, as it holds
    /// them.
    fn changes(&self, role: &DeploymentRole) -> DeploymentRoleUpdateRequest {
        let saved = Draft::of(role);
        let name = self.name.trim().to_owned();
        let permissions = (self.permissions != saved.permissions).then(|| {
            let known = DeploymentPermission::ALL
                .iter()
                .filter(|permission| self.permissions.contains(permission));
            let unknown = role
                .permissions
                .iter()
                .filter(|permission| matches!(permission, DeploymentPermission::Unrecognized(_)));
            known.chain(unknown).copied().collect()
        });
        DeploymentRoleUpdateRequest {
            name: (name != saved.name && !name.is_empty()).then_some(name),
            permissions,
            hue: (self.hue != saved.hue).then_some(self.hue),
        }
    }
}

pub struct DeploymentRoles {
    sync: Sync,
    read: Read<Standing>,
    /// The role chosen; `None` chooses the highest.
    selected: Option<DeploymentRoleId>,
    list_error: Option<String>,
    /// The role the editor was started from, as it was then; the editor starts again from the
    /// role whenever it changes, as the TypeScript client keys its editor by the role's fields.
    editing: Option<DeploymentRole>,
    draft: Option<Draft>,
    name: Entity<InputState>,
    hue: Entity<SliderState>,
    saving: bool,
    confirming_delete: bool,
    error: Option<String>,
    _events: Vec<Subscription>,
}

fn read_of(view: &mut DeploymentRoles) -> &mut Read<Standing> {
    &mut view.read
}

impl DeploymentRoles {
    pub fn new(sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let hue = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(359.)
                .step(1.)
                .default_value(f32::from(FIRST_HUE))
        });
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.deployment_role_name_chars);
        let events = vec![
            cx.subscribe_in(&name, window, move |roles, input, event, window, cx| {
                if let InputEvent::Change = event {
                    if let Some(cut) = within(&input.read(cx).value(), max) {
                        input.update(cx, |input, cx| input.set_value(cut, window, cx));
                    }
                    let typed = input.read(cx).value().to_string();
                    roles.change(cx, |draft| draft.name = typed);
                }
            }),
            cx.subscribe_in(&hue, window, |roles, _, event: &SliderEvent, _, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let hue = (value.start().round() as i16).rem_euclid(360);
                roles.change(cx, |draft| draft.hue = Some(hue));
            }),
        ];
        let mut view = DeploymentRoles {
            sync,
            read: Read::default(),
            selected: None,
            list_error: None,
            editing: None,
            draft: None,
            name,
            hue,
            saving: false,
            confirming_delete: false,
            error: None,
            _events: events,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = {
            let sync = sync.clone();
            async move {
                let (roles, mine) =
                    futures::join!(sync.deployment_roles(), sync.deployment_access());
                Ok((roles?, mine?))
            }
        };
        self.read.start(cx, &sync, read_of, load);
    }

    /// Changes the draft, starting one from the role shown if there is none.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        let Some(role) = &self.editing else {
            return;
        };
        let mut draft = self.draft.clone().unwrap_or_else(|| Draft::of(role));
        change(&mut draft);
        self.draft = (draft != Draft::of(role)).then_some(draft);
        cx.notify();
    }

    fn rank(&self) -> i32 {
        self.read
            .data
            .as_ref()
            .map_or(0, |(roles, mine)| rank_of(roles, &mine.roles))
    }

    fn manages(&self) -> bool {
        self.read.data.as_ref().is_some_and(|(_, mine)| {
            mine.permissions
                .contains(&DeploymentPermission::ManageDeploymentRoles)
        })
    }

    /// The roles the caller may move, lowest first, as the deployment takes their order.
    fn movable(&self) -> Vec<DeploymentRoleId> {
        let rank = self.rank();
        self.read
            .data
            .iter()
            .flat_map(|(roles, _)| roles)
            .filter(|role| role.position < rank)
            .map(|role| role.id)
            .collect()
    }

    fn current(&self) -> Option<DeploymentRole> {
        let (roles, _) = self.read.data.as_ref()?;
        self.selected
            .and_then(|id| roles.iter().find(|role| role.id == id))
            .or_else(|| roles.last())
            .cloned()
    }

    /// Runs `work`, then reads the roles again; a failure is said under the list.
    fn run(
        &mut self,
        work: impl std::future::Future<
            Output = Result<Option<DeploymentRoleId>, aspen_client_core::net::Error>,
        > + 'static,
        cx: &mut Context<Self>,
    ) {
        self.list_error = None;
        cx.spawn(async move |view, cx| {
            let done = work.await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(chosen) => {
                        if chosen.is_some() {
                            view.selected = chosen;
                        }
                        view.reload(cx);
                    }
                    Err(error) => {
                        view.list_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let request = DeploymentRoleCreateRequest {
            name: tr::roles::new_name(),
            permissions: Vec::new(),
            hue: None,
        };
        self.run(
            async move { Ok(Some(sync.create_deployment_role(&request).await?.id)) },
            cx,
        );
    }

    /// Moves `role` one place up (`by` 1) or down (-1) among those the caller may move.
    fn shift(&mut self, role: DeploymentRoleId, by: isize, cx: &mut Context<Self>) {
        let Some(order) = moved(&self.movable(), role, by) else {
            return;
        };
        let sync = self.sync.clone();
        self.run(
            async move {
                sync.reorder_deployment_roles(order).await?;
                Ok(None)
            },
            cx,
        );
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(role), Some(draft)) = (self.editing.clone(), self.draft.clone()) else {
            return;
        };
        let request = draft.changes(&role);
        self.saving = true;
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.update_deployment_role(role.id, &request).await;
            let _ = view.update(cx, |view, cx| {
                view.saving = false;
                match done {
                    Ok(_) => view.reload(cx),
                    Err(error) => {
                        view.error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(role) = self.editing.clone() else {
            return;
        };
        if !self.confirming_delete {
            self.confirming_delete = true;
            cx.notify();
            return;
        }
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.delete_deployment_role(role.id).await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(()) => {
                        view.selected = None;
                        view.reload(cx);
                    }
                    Err(error) => {
                        view.error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn list(&self, current: Option<DeploymentRoleId>, cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let manage = self.manages();
        let movable = self.movable();
        let roles = self
            .read
            .data
            .as_ref()
            .map(|(roles, _)| roles.clone())
            .unwrap_or_default();
        let rows: Vec<AnyElement> = roles
            .iter()
            .rev()
            .map(|role| {
                let id = role.id;
                let name = role.name.clone();
                let index = movable.iter().position(|each| *each == id);
                let chosen = Some(id) == current;
                let swatch = role.hue.map(|hue| {
                    div()
                        .size_3()
                        .flex_none()
                        .rounded_full()
                        .bg(hue_color(hue, cx))
                });
                h_flex()
                    .id(SharedString::from(format!("deployment-role-{}", id.0)))
                    .role(Role::Row)
                    .aria_label(name.clone())
                    .aria_selected(chosen)
                    .tab_index(0)
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(chosen, |row| {
                        row.bg(tokens.accent_soft).text_color(tokens.accent_strong)
                    })
                    .hover(|row| row.bg(tokens.surface_hover))
                    .focus_visible(|row| row.bg(tokens.surface_hover))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected = Some(id);
                        cx.notify();
                    }))
                    .child(spoken::row_cell(name.clone(), swatch).when_some(
                        index.filter(|_| manage),
                        |row, index| {
                            row.child(
                                Button::new(SharedString::from(format!(
                                    "deployment-role-up-{}",
                                    id.0
                                )))
                                .ghost()
                                .xsmall()
                                .icon(Icon::ArrowUp)
                                .accessibility_label(tr::roles::move_up(&name))
                                .tooltip(tr::roles::move_up(&name))
                                .disabled(index + 1 == movable.len())
                                .on_click(cx.listener(move |view, _, _, cx| view.shift(id, 1, cx))),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "deployment-role-down-{}",
                                    id.0
                                )))
                                .ghost()
                                .xsmall()
                                .icon(Icon::ArrowDown)
                                .accessibility_label(tr::roles::move_down(&name))
                                .tooltip(tr::roles::move_down(&name))
                                .disabled(index == 0)
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.shift(id, -1, cx)),
                                ),
                            )
                        },
                    ))
                    .test_support()
                    .into_any_element()
            })
            .collect();
        let loading = (self.read.data.is_none() && self.read.error.is_none()).then(|| {
            waiting::loading("deployment-roles-loading")
                .gap_2()
                .children(
                    [112., 80., 96.]
                        .map(|width| waiting::skeleton().h(px(16.)).w(px(width)).my_1()),
                )
        });
        v_flex()
            .w(rems(14.))
            .flex_none()
            .gap_2()
            .children(loading)
            .child(
                v_flex()
                    .id("deployment-roles-list")
                    .role(Role::Grid)
                    .aria_label(tr::admin::deployment_roles())
                    .gap_0p5()
                    .children(rows),
            )
            .when(manage, |list| {
                list.child(
                    Button::new("deployment-role-create")
                        .outline()
                        .small()
                        .icon(Icon::Plus)
                        .label(tr::roles::create())
                        .on_click(cx.listener(|view, _, _, cx| view.create(cx))),
                )
            })
            .children(failed(
                "deployment-roles-failed",
                self.list_error.clone(),
                cx,
            ))
    }

    fn editor(
        &mut self,
        role: &DeploymentRole,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let same = self
            .editing
            .as_ref()
            .is_some_and(|editing| editing.id == role.id && Draft::of(editing) == Draft::of(role));
        if !same {
            if self.editing.as_ref().map(|editing| editing.id) != Some(role.id) {
                self.confirming_delete = false;
                self.error = None;
            }
            self.editing = Some(role.clone());
            self.draft = None;
            let name = role.name.clone();
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
            if let Some(hue) = role.hue {
                self.hue.update(cx, |slider, cx| {
                    slider.set_value(f32::from(hue), window, cx)
                });
            }
        }
        let (held, inclusions) = self
            .read
            .data
            .as_ref()
            .map(|(_, mine)| {
                (
                    mine.permissions.iter().copied().collect::<HashSet<_>>(),
                    mine.inclusions.clone(),
                )
            })
            .unwrap_or_default();
        let editable = self.manages() && role.position < self.rank();
        let shown = self.draft.clone().unwrap_or_else(|| Draft::of(role));
        let sample = if shown.name.trim().is_empty() {
            role.name.clone()
        } else {
            shown.name.trim().to_owned()
        };
        let roles = cx.entity().downgrade();
        let slider = self.hue.clone();
        let colour = hue_picker(
            "deployment-role-colour",
            shown.hue,
            &self.hue,
            sample,
            tr::admin::deployment_role_color_hint(),
            editable,
            move |hue, window, cx| {
                if let Some(hue) = hue {
                    slider.update(cx, |slider, cx| {
                        slider.set_value(f32::from(hue), window, cx)
                    });
                }
                let _ = roles.update(cx, |roles, cx| roles.change(cx, |draft| draft.hue = hue));
            },
            cx,
        );
        let checklist = DeploymentPermission::ALL.iter().map(|&permission| {
            let includer = included_by(permission, &shown.permissions, &inclusions);
            let (name, about) = deployment_permission_text(permission);
            let about = match includer {
                Some(includer) => {
                    tr::admin::included_permission(deployment_permission_text(includer).0)
                }
                None => about,
            };
            let key = <&'static str>::from(permission);
            v_flex()
                .min_w(px(260.))
                .flex_1()
                .flex_basis(px(0.))
                .child(
                    Checkbox::new(SharedString::from(format!("deployment-permission-{key}")))
                        .label(name)
                        .checked(includer.is_some() || shown.permissions.contains(&permission))
                        .disabled(!editable || !held.contains(&permission) || includer.is_some())
                        .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                            let on = *checked;
                            view.change(cx, |draft| {
                                if on {
                                    draft.permissions.insert(permission);
                                } else {
                                    draft.permissions.remove(&permission);
                                }
                            });
                        })),
                )
                .child(div().pl_6().child(hint(about, cx)))
        });
        let dirty = self.draft.is_some();
        let actions = editable.then(|| {
            h_flex()
                .gap_2()
                .flex_wrap()
                .items_center()
                .child(
                    Button::new("deployment-role-save")
                        .primary()
                        .label(if self.saving {
                            tr::roles::saving()
                        } else {
                            tr::roles::save()
                        })
                        .disabled(!dirty || self.saving)
                        .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                )
                .child(div().flex_1())
                .children(self.confirming_delete.then(|| {
                    crate::spoken::said(
                        "deployment-role-delete-confirm",
                        tr::roles::delete_confirm(&role.name),
                    )
                    .text_sm()
                    .test_support()
                }))
                .child(
                    Button::new("deployment-role-delete")
                        .map(|button| {
                            if self.confirming_delete {
                                button.danger()
                            } else {
                                button.outline()
                            }
                        })
                        .label(tr::roles::delete())
                        .on_click(cx.listener(|view, _, _, cx| view.delete(cx))),
                )
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::roles::name_label()),
                    )
                    .child(
                        Input::new(&self.name)
                            .aria_label(tr::roles::name_label())
                            .disabled(!editable),
                    ),
            )
            .children((!editable).then(|| hint(tr::roles::above_you(), cx)))
            .child(colour)
            .child(
                h_flex()
                    .id("deployment-role-permissions")
                    .role(Role::Group)
                    .aria_label(tr::admin::deployment_roles())
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .children(checklist),
            )
            .children(failed("deployment-role-failed", self.error.clone(), cx))
            .children(actions)
            .when(crate::copy_id::on(&self.sync), |editor| {
                editor.child(h_flex().justify_end().child(CopyIdButton::new(
                    "deployment-role-id",
                    role.id.0,
                    IdThing::DeploymentRole,
                )))
            })
    }
}

impl Render for DeploymentRoles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self.read.error.clone().map(|error| {
            let view = cx.entity().downgrade();
            read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            )
        });
        let current = self.current();
        let list = self.list(current.as_ref().map(|role| role.id), cx);
        let editor = current.map(|role| self.editor(&role, window, cx));
        section(
            ID,
            tr::admin::deployment_roles(),
            Some(tr::admin::deployment_roles_hint()),
            cx,
        )
        .children(failure)
        .child(
            h_flex()
                .flex_wrap()
                .items_start()
                .gap_4()
                .child(list)
                .children(editor),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Draft;
    use aspen_wire::deployment::DeploymentPermission;
    use aspen_wire::message_enum::DeploymentRole;
    use serde_json::json;

    /// A role saved here keeps the permissions a newer deployment added, and sends only what
    /// changed.
    #[test]
    fn a_role_saved_here_keeps_what_this_build_does_not_know() {
        let role: DeploymentRole = serde_json::from_value(json!({
            "id": "eeeeeeee-eeee-7eee-8eee-000000000001",
            "position": 1,
            "name": "Helpers",
            "permissions": ["viewJobs", "watchTheStars"],
            "hue": null,
        }))
        .unwrap();
        let mut draft = Draft::of(&role);
        draft
            .permissions
            .insert(DeploymentPermission::ViewDashboard);
        draft.hue = Some(30);
        let request = serde_json::to_value(draft.changes(&role)).unwrap();
        assert_eq!(
            request,
            json!({ "permissions": ["viewDashboard", "viewJobs", "watchTheStars"], "hue": 30 })
        );
        let unchanged = serde_json::to_value(Draft::of(&role).changes(&role)).unwrap();
        assert_eq!(unchanged, json!({}));
    }
}
