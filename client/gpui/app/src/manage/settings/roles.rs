//! Community settings' Roles (`RolesPanel.tsx`, `PermissionChecklist.tsx`, `HuePicker.tsx`): a
//! community's roles, highest first, and the editor for the one chosen. Roles ranked below the
//! caller's highest can be moved, renamed, coloured, shown apart, given or stripped of
//! permissions the caller holds, and deleted; everyone's role, always last, keeps its name and
//! place. The editor holds a draft once anything is changed, and shows the role as saved until
//! then, whoever changes it.

use crate::copy_id::{CopyIdButton, IdThing};
use crate::dialogs::plane;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::{IconButton as _, TOUCH_AREA, list_and_pick, touch_only};
use crate::manage::colors::{FIRST_HUE, hue_color, hue_picker};
use crate::manage::{failed, field_label, hint};
use crate::spoken;
use aspen_client_core::community_settings::{
    PermissionGroup, names_keeping, permission_hint, permission_name,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::Role;
use aspen_wire::message_enum::request::RoleUpdateRequest;
use aspen_wire::permissions::{Permission, Permissions, from_names};
use aspen_wire::{CommunityId, RoleId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// How wide a column of the permission checklist is at least, and the gap between two, in rems
/// (`PermissionChecklist.tsx`'s container steps at 24.5, 37, and 49.5rem).
const CHECKLIST_COLUMN: f32 = 12.;
const CHECKLIST_GAP: f32 = 0.5;
/// The most columns the checklist is laid out in.
const CHECKLIST_COLUMNS: u16 = 4;

/// How many columns of the checklist fit `width`, `rem` to a rem: as many as there is room for,
/// from one to [`CHECKLIST_COLUMNS`].
fn checklist_columns(width: Pixels, rem: Pixels) -> u16 {
    let fits = (width / rem + CHECKLIST_GAP) / (CHECKLIST_COLUMN + CHECKLIST_GAP);
    (fits.floor().max(1.) as u16).min(CHECKLIST_COLUMNS)
}

/// A role as the editor holds it while it is being changed.
#[derive(Clone, PartialEq)]
struct Draft {
    name: String,
    permissions: Permissions,
    hue: Option<i16>,
    hoist: bool,
}

impl Draft {
    fn of(role: &Role) -> Self {
        Draft {
            name: role.name.clone(),
            permissions: from_names(&role.permissions),
            hue: role.hue,
            hoist: role.hoist,
        }
    }

    /// What saving it asks of `role`: each field that changed. Changed permissions keep those
    /// of `role` this build does not know (`names_keeping`), which the deployment would
    /// otherwise take away.
    fn changes(&self, role: &Role) -> RoleUpdateRequest {
        let saved = Draft::of(role);
        let name = self.name.trim().to_owned();
        RoleUpdateRequest {
            name: (!role.everyone && name != saved.name && !name.is_empty()).then_some(name),
            permissions: (self.permissions != saved.permissions)
                .then(|| names_keeping(self.permissions, &role.permissions)),
            hue: (self.hue != saved.hue).then_some(self.hue),
            hoist: (self.hoist != saved.hoist).then_some(self.hoist),
        }
    }
}

pub struct Roles {
    sync: Sync,
    community: CommunityId,
    /// The role chosen; `None` chooses the highest.
    selected: Option<RoleId>,
    list_error: Option<String>,
    /// The role the editor shows, and what was changed in it.
    editing: Option<RoleId>,
    draft: Option<Draft>,
    name: Entity<InputState>,
    hue: Entity<SliderState>,
    saving: bool,
    confirming_delete: bool,
    error: Option<String>,
    /// The checklist's width as last drawn, which its columns follow.
    checklist_width: Rc<Cell<Pixels>>,
    _events: Vec<Subscription>,
}

impl Roles {
    /// Whether the role shown has changes not yet saved: the draft differs from the role as it
    /// is now saved, so one that a change made elsewhere has caught up with reads clean.
    pub fn unsaved(&self, _: &App) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| self.role().is_some_and(|role| *draft != Draft::of(&role)))
    }

    pub fn new(
        sync: Sync,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let hue = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(359.)
                .step(1.)
                .default_value(f32::from(FIRST_HUE))
        });
        let events = vec![
            cx.subscribe_in(
                &name,
                window,
                |roles, input, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => {
                            let typed = input.read(cx).value().to_string();
                            roles.change(cx, |draft| draft.name = typed);
                        }
                        // As the Save button does, which is offered while a change waits.
                        InputEvent::PressEnter { .. } => {
                            if roles.draft.is_some() && !roles.saving {
                                roles.save(window, cx);
                            }
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    }
                },
            ),
            cx.subscribe_in(&hue, window, |roles, _, event: &SliderEvent, _, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                let hue = (value.start().round() as i16).rem_euclid(360);
                roles.change(cx, |draft| draft.hue = Some(hue));
            }),
        ];
        Roles {
            sync,
            community,
            selected: None,
            list_error: None,
            editing: None,
            draft: None,
            name,
            hue,
            saving: false,
            confirming_delete: false,
            error: None,
            checklist_width: Rc::default(),
            _events: events,
        }
    }

    fn role(&self) -> Option<Role> {
        let store = self.sync.store();
        let roles = store.roles(self.community);
        self.selected
            .and_then(|id| roles.iter().find(|role| role.id == id))
            .or_else(|| roles.last())
            .map(|role| (*role).clone())
    }

    /// Changes the draft, starting it from the role as saved; a change that leaves it as saved
    /// drops it, so the role follows what others change again.
    fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Draft)) {
        let Some(role) = self.role() else {
            return;
        };
        let saved = Draft::of(&role);
        let mut draft = self.draft.clone().unwrap_or_else(|| saved.clone());
        edit(&mut draft);
        self.draft = (draft != saved).then_some(draft);
        cx.notify();
    }

    fn select(&mut self, role: RoleId, cx: &mut Context<Self>) {
        self.selected = Some(role);
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.list_error = None;
        cx.spawn_in(window, async move |roles, cx| {
            let made = sync
                .create_role(community, tr::roles::new_name(), Permissions::empty())
                .await;
            let _ = roles.update(cx, |roles, cx| {
                match made {
                    Ok(role) => roles.selected = Some(role.id),
                    Err(error) => {
                        roles.list_error =
                            Some(failure_text(&error, roles.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves `role` one place up (`by` 1) or down (-1) among those the caller may move.
    fn shift(&mut self, role: RoleId, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let mut ids = self.movable();
        let Some(at) = ids.iter().position(|id| *id == role) else {
            return;
        };
        let Some(to) = at.checked_add_signed(by).filter(|to| *to < ids.len()) else {
            return;
        };
        ids.swap(at, to);
        let (sync, community) = (self.sync.clone(), self.community);
        self.list_error = None;
        cx.spawn_in(window, async move |roles, cx| {
            if let Err(error) = sync.reorder_roles(community, ids).await {
                let _ = roles.update(cx, |roles, cx| {
                    roles.list_error = Some(failure_text(&error, roles.sync.client().base_url()));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The roles the caller may move, lowest first, as the server takes their order.
    fn movable(&self) -> Vec<RoleId> {
        let store = self.sync.store();
        let Some(access) = store.access(self.community) else {
            return Vec::new();
        };
        store
            .roles(self.community)
            .iter()
            .filter(|role| !role.everyone && access.outranks(role.position))
            .map(|role| role.id)
            .collect()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(role), Some(draft)) = (self.role(), self.draft.clone()) else {
            return;
        };
        let request = draft.changes(&role);
        self.saving = true;
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |roles, cx| {
            let done = sync.update_role(role.id, request).await;
            let _ = roles.update(cx, |roles, cx| {
                roles.saving = false;
                match done {
                    Ok(()) => roles.draft = None,
                    Err(error) => {
                        roles.error = Some(failure_text(&error, roles.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(role) = self.role() else {
            return;
        };
        if !self.confirming_delete {
            self.confirming_delete = true;
            cx.notify();
            return;
        }
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |roles, cx| {
            let done = sync.delete_role(role.id).await;
            let _ = roles.update(cx, |roles, cx| {
                match done {
                    Ok(()) => roles.selected = None,
                    Err(error) => {
                        roles.error = Some(failure_text(&error, roles.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn list(&self, current: Option<RoleId>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let store = self.sync.store();
        let manage = store
            .access(self.community)
            .is_some_and(|access| access.has(Permissions::MANAGE_ROLES));
        let movable = self.movable();
        let rows: Vec<AnyElement> = store
            .roles(self.community)
            .iter()
            .rev()
            .map(|role| {
                let id = role.id;
                let name = if role.everyone {
                    tr::roles::everyone()
                } else {
                    role.name.clone()
                };
                let index = movable.iter().position(|m| *m == id);
                let chosen = Some(id) == current;
                let swatch = role.hue.map(|hue| {
                    div()
                        .size_3()
                        .flex_none()
                        .rounded_full()
                        .bg(hue_color(hue, cx))
                });
                h_flex()
                    .id(SharedString::from(format!("role-{}", id.0)))
                    .role(gpui_kit::Role::Row)
                    .aria_label(name.clone())
                    .aria_selected(chosen)
                    .tab_index(0)
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    // The buttons that move it are as high to a finger as the row is.
                    .when(touch_only(), |row| row.min_h(TOUCH_AREA))
                    .cursor_pointer()
                    .hover(|row| row.bg(theme.accent))
                    .focus_visible(|row| row.bg(theme.accent))
                    .when(chosen, |row| {
                        row.bg(theme.list_active).text_color(theme.link_active)
                    })
                    .on_click(cx.listener(move |roles, _, _, cx| roles.select(id, cx)))
                    .child(spoken::row_cell(name.clone(), swatch).when_some(
                        index.filter(|_| manage),
                        |row, index| {
                            row.child(
                                Button::new(SharedString::from(format!("role-up-{}", id.0)))
                                    .ghost()
                                    .around(Icon::ArrowUp, 14., 4.)
                                    .accessibility_label(tr::roles::move_up(&name))
                                    .disabled(index + 1 == movable.len())
                                    .on_click(cx.listener(move |roles, _, window, cx| {
                                        roles.shift(id, 1, window, cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("role-down-{}", id.0)))
                                    .ghost()
                                    .around(Icon::ArrowDown, 14., 4.)
                                    .accessibility_label(tr::roles::move_down(&name))
                                    .disabled(index == 0)
                                    .on_click(cx.listener(move |roles, _, window, cx| {
                                        roles.shift(id, -1, window, cx)
                                    })),
                            )
                        },
                    ))
                    .test_support()
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_2()
            .child(
                plane(cx)
                    .id("roles")
                    .role(gpui_kit::Role::Grid)
                    .aria_label(tr::roles::list_label())
                    .gap_0p5()
                    .children(rows),
            )
            .when(manage, |list| {
                list.child(
                    Button::new("role-create")
                        .outline()
                        .icon(Icon::Plus.sized(14.))
                        .label(tr::roles::create())
                        .on_click(cx.listener(|roles, _, window, cx| roles.create(window, cx))),
                )
            })
            .children(failed("roles-failed", self.list_error.clone(), cx))
    }

    fn editor(&mut self, role: &Role, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.editing != Some(role.id) {
            self.editing = Some(role.id);
            self.draft = None;
            self.confirming_delete = false;
            self.error = None;
        }
        let shown = self.draft.clone().unwrap_or_else(|| Draft::of(role));
        // Until something is changed here, the fields follow the role as saved.
        if self.draft.is_none() {
            if self.name.read(cx).value().as_ref() != role.name {
                let name = role.name.clone();
                self.name
                    .update(cx, |input, cx| input.set_value(name, window, cx));
                self.draft = None;
            }
            if let Some(hue) = role.hue {
                self.hue.update(cx, |slider, cx| {
                    slider.set_value(f32::from(hue), window, cx)
                });
            }
        }
        let access = self.sync.store().access(self.community);
        let held = access.as_ref().map(|a| a.held).unwrap_or_default();
        let editable = access.as_ref().is_some_and(|access| {
            access.has(Permissions::MANAGE_ROLES) && access.outranks(role.position)
        });
        let theme = cx.theme();
        let name_field = if role.everyone {
            hint(tr::roles::everyone_hint(), cx).into_any_element()
        } else {
            v_flex()
                .gap_1()
                .child(field_label(tr::roles::name_label()))
                .child(
                    Input::new(&self.name)
                        .aria_label(tr::roles::name_label())
                        .disabled(!editable),
                )
                .into_any_element()
        };
        let bot_note = role.bot.map(|bot| {
            let name = self
                .sync
                .store()
                .user(bot)
                .map(|user| aspen_client_core::identity::shown_name(user).to_owned())
                .unwrap_or_else(tr::unknown_user);
            hint(tr::bots::role_of_bot(name), cx)
        });
        let sample = if shown.name.trim().is_empty() {
            role.name.clone()
        } else {
            shown.name.trim().to_owned()
        };
        let colour = (!role.everyone).then(|| {
            let roles = cx.entity().downgrade();
            let hue_slider = self.hue.clone();
            v_flex()
                .gap_2()
                .child(hue_picker(
                    "role-colour",
                    shown.hue,
                    &self.hue,
                    sample,
                    tr::roles::color_hint(),
                    editable,
                    move |hue, window, cx| {
                        if let Some(hue) = hue {
                            hue_slider.update(cx, |slider, cx| {
                                slider.set_value(f32::from(hue), window, cx)
                            });
                        }
                        let _ =
                            roles.update(cx, |roles, cx| roles.change(cx, |draft| draft.hue = hue));
                    },
                    cx,
                ))
                .child(
                    Checkbox::new("role-hoist")
                        .label(tr::roles::hoist_label())
                        .checked(shown.hoist)
                        .disabled(!editable)
                        .on_click(cx.listener(|roles, checked: &bool, _, cx| {
                            let hoist = *checked;
                            roles.change(cx, |draft| draft.hoist = hoist);
                        })),
                )
                .child(hint(tr::roles::hoist_hint(), cx))
        });
        let templates = editable.then(|| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(tr::roles::templates_label()),
                )
                .children(
                    [
                        (
                            "member",
                            tr::roles::templates::member(),
                            Permissions::MEMBER_TEMPLATE,
                        ),
                        (
                            "moderator",
                            tr::roles::templates::moderator(),
                            Permissions::MODERATOR_TEMPLATE,
                        ),
                        (
                            "admin",
                            tr::roles::templates::admin(),
                            Permissions::ADMIN_TEMPLATE,
                        ),
                    ]
                    .into_iter()
                    .map(|(id, label, template)| {
                        Button::new(SharedString::from(format!("role-template-{id}")))
                            .outline()
                            .label(label)
                            // A template sets the permissions the editor holds, and leaves the
                            // rest as they were.
                            .on_click(cx.listener(move |roles, _, _, cx| {
                                roles.change(cx, |draft| {
                                    draft.permissions =
                                        (draft.permissions - held) | (template & held);
                                })
                            }))
                    }),
                )
        });
        let columns = checklist_columns(self.checklist_width.get(), window.rem_size());
        let checklist = PermissionGroup::ALL.into_iter().map(|group| {
            v_flex()
                .id(SharedString::from(format!("role-group-{group:?}")))
                .role(gpui_kit::Role::Group)
                .aria_label(group.name())
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(group.name()),
                )
                .child(div().grid().grid_cols(columns).gap_2().children(
                    group.permissions().iter().map(|&permission: &Permission| {
                        let bits = permission.bits();
                        let holds = held.contains(bits);
                        let help = if editable && !holds {
                            format!("{} {}", permission_hint(permission), tr::roles::not_held())
                        } else {
                            permission_hint(permission)
                        };
                        v_flex()
                            .child(
                                Checkbox::new(SharedString::from(format!("role-{permission:?}")))
                                    .label(permission_name(permission))
                                    .checked(shown.permissions.contains(bits))
                                    .disabled(!editable || !holds)
                                    .on_click(cx.listener(move |roles, checked: &bool, _, cx| {
                                        let on = *checked;
                                        roles.change(cx, |draft| draft.permissions.set(bits, on));
                                    })),
                            )
                            .child(div().pl_6().child(hint(help, cx)))
                    }),
                ))
        });
        let measured = self.checklist_width.clone();
        let this = cx.entity().downgrade();
        let checklist = v_flex().relative().gap_3().children(checklist).child(
            canvas(
                move |bounds, window, cx| {
                    if measured.get() != bounds.size.width {
                        measured.set(bounds.size.width);
                        let this = this.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = this.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        let dirty = self.unsaved(cx);
        let actions = editable.then(|| {
            h_flex()
                .gap_2()
                .flex_wrap()
                .items_center()
                .child(
                    Button::new("role-save")
                        .primary()
                        .large()
                        .label(if self.saving {
                            tr::roles::saving()
                        } else {
                            tr::roles::save()
                        })
                        .disabled(!dirty || self.saving)
                        .on_click(cx.listener(|roles, _, window, cx| roles.save(window, cx))),
                )
                .when(!role.everyone && role.bot.is_none(), |row| {
                    row.children(
                        self.confirming_delete
                            .then(|| div().text_sm().child(tr::roles::delete_confirm(&role.name))),
                    )
                    .child(
                        Button::new("role-delete")
                            .map(|button| {
                                if self.confirming_delete {
                                    button.danger()
                                } else {
                                    button.outline().danger()
                                }
                            })
                            .label(tr::roles::delete())
                            .on_click(cx.listener(|roles, _, window, cx| roles.delete(window, cx))),
                    )
                })
        });
        let above = (!editable
            && access
                .as_ref()
                .is_some_and(|access| access.has(Permissions::MANAGE_ROLES)))
        .then(|| hint(tr::roles::above_you(), cx));
        plane(cx)
            .px_6()
            .py_3()
            .children(bot_note)
            .children(above)
            .child(name_field)
            .children(colour)
            .children(templates)
            .child(checklist)
            .children(failed("role-failed", self.error.clone(), cx))
            .children(actions)
            .when(crate::copy_id::on(&self.sync), |editor| {
                editor.child(h_flex().justify_end().child(CopyIdButton::new(
                    "role-id",
                    role.id.0,
                    IdThing::Role,
                )))
            })
            .when(dirty, |editor| {
                editor.child(
                    div()
                        .id("role-unsaved")
                        .role(gpui_kit::Role::Status)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(tr::roles::unsaved())
                        .test_support(),
                )
            })
    }
}

impl Render for Roles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let role = self.role();
        let list = self.list(role.as_ref().map(|role| role.id), cx);
        let editor = role.map(|role| self.editor(&role, window, cx));
        list_and_pick(list, rems(14.).into(), editor, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{Draft, checklist_columns};
    use aspen_wire::message_enum::Role;
    use aspen_wire::permissions::Permissions;
    use gpui_kit::px;
    use serde_json::json;

    #[test]
    fn the_checklist_takes_a_column_for_each_twelve_rems_up_to_four() {
        let rem = px(16.);
        assert_eq!(checklist_columns(px(0.), rem), 1);
        assert_eq!(checklist_columns(rem * 24.4, rem), 1);
        assert_eq!(checklist_columns(rem * 24.5, rem), 2);
        assert_eq!(checklist_columns(rem * 37., rem), 3);
        assert_eq!(checklist_columns(rem * 49.5, rem), 4);
        assert_eq!(checklist_columns(rem * 200., rem), 4);
    }

    #[test]
    fn a_role_saved_here_keeps_the_permissions_a_newer_deployment_added() {
        let role: Role = serde_json::from_value(json!({
            "id": "eeeeeeee-eeee-7eee-8eee-000000000001",
            "community": "cccccccc-cccc-7ccc-8ccc-000000000009",
            "name": "Moderators",
            "permissions": ["sendMessages", "moderateForums"],
            "position": 1,
            "everyone": false,
            "hue": null,
            "hoist": false,
        }))
        .unwrap();
        let mut draft = Draft::of(&role);
        draft.permissions |= Permissions::ADD_REACTIONS;
        let request = serde_json::to_value(draft.changes(&role)).unwrap();
        assert_eq!(
            request,
            json!({ "permissions": ["sendMessages", "addReactions", "moderateForums"] })
        );
    }
}
