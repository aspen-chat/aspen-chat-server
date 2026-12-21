//! Who can use a channel, or every channel of a category (`AccessDialog.tsx`): three plain
//! settings first (everyone; only some roles; read-only except some roles), each role's allow,
//! default, or deny of each permission under Advanced, and what any member can do there, and
//! why, under Check access.

use super::picker::MemberPicker;
use super::{failed, hint};
use crate::dialogs::Enter;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::BesideLarge as _;
use crate::named_menu::{NamedDropdownMenu as _, dropdown};
use aspen_client_core::community_settings::{
    Layer, PermissionGroup, Preset, Reason, current_preset, explain, permission_name, preset_plan,
    selects,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::{OverrideTarget, Sync};
use aspen_wire::permissions::{Override, Permission, Permissions};
use aspen_wire::{CategoryId, ChannelId, CommunityId, RoleId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use indexmap::IndexSet;
use std::collections::HashMap;
use std::rc::Rc;

/// A channel or a category, whose overrides the dialog edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessTarget {
    Channel(ChannelId),
    Category(CategoryId),
}

impl From<AccessTarget> for OverrideTarget {
    fn from(target: AccessTarget) -> Self {
        match target {
            AccessTarget::Channel(channel) => OverrideTarget::Channel(channel),
            AccessTarget::Category(category) => OverrideTarget::Category(category),
        }
    }
}

/// The overrides a channel or category holds.
fn held_overrides(store: &RecordStore, target: AccessTarget) -> Vec<Override> {
    match target {
        AccessTarget::Channel(channel) => store
            .channel_overrides(channel)
            .into_iter()
            .map(Override::from)
            .collect(),
        AccessTarget::Category(category) => store
            .category_overrides(category)
            .into_iter()
            .map(Override::from)
            .collect(),
    }
}

/// A role's name as shown, everyone's role by what it is.
pub fn role_name(store: &RecordStore, role: RoleId) -> String {
    match store.role(role) {
        Some(held) if held.everyone => tr::roles::everyone(),
        Some(held) => held.name.clone(),
        None => "?".to_owned(),
    }
}

/// A view that offers the presets ([`preset_choices`]): what it has chosen.
pub trait ChoosesPreset: Sized + 'static {
    fn choice(&mut self) -> (&mut Preset, &mut IndexSet<RoleId>);
}

/// A preset offered: which, its name, and what it does.
pub struct PresetOption {
    pub preset: Preset,
    pub label: String,
    pub hint: String,
}

impl PresetOption {
    pub fn of(preset: Preset) -> Self {
        let (label, hint) = match preset {
            Preset::Everyone => (
                tr::access::presets::everyone(),
                tr::access::presets::everyone_hint(),
            ),
            Preset::Private => (
                tr::access::presets::private(),
                tr::access::presets::private_hint(),
            ),
            Preset::ReadOnly => (
                tr::access::presets::read_only(),
                tr::access::presets::read_only_hint(),
            ),
            Preset::Custom => (
                tr::access::presets::custom(),
                tr::access::presets::custom_hint(),
            ),
        };
        PresetOption {
            preset,
            label,
            hint,
        }
    }
}

/// The presets as radio choices, what the chosen one does beneath them, and, for the two that
/// name roles, a checkbox for each of `roles` (highest first, everyone's left out by the caller)
/// (`PresetChoices.tsx`).
pub fn preset_choices<V: ChoosesPreset>(
    options: &[PresetOption],
    roles: &[(RoleId, String)],
    preset: Preset,
    chosen: &IndexSet<RoleId>,
    cx: &mut Context<V>,
) -> Div {
    let presets: Vec<Preset> = options.iter().map(|option| option.preset).collect();
    let selected = presets.iter().position(|p| *p == preset);
    let picks = presets.clone();
    let chosen_hint = options
        .iter()
        .find(|option| option.preset == preset)
        .map(|option| option.hint.clone());
    v_flex()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(tr::access::presets_label()),
        )
        .child(
            RadioGroup::vertical("access-presets")
                .children(options.iter().enumerate().map(|(at, option)| {
                    Radio::new(("access-preset", at)).label(option.label.clone())
                }))
                .selected_index(selected)
                .on_click(cx.listener(move |view, at: &usize, _, cx| {
                    if let Some(preset) = picks.get(*at) {
                        *view.choice().0 = *preset;
                        cx.notify();
                    }
                })),
        )
        .children(chosen_hint.map(|text| hint(text, cx)))
        .when(preset.takes_roles(), |choices| {
            choices.child(
                v_flex()
                    .id("access-roles")
                    .role(Role::Group)
                    .aria_label(tr::access::roles_label())
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::access::roles_label()),
                    )
                    .children(roles.iter().enumerate().map(|(at, (role, name))| {
                        let role = *role;
                        Checkbox::new(("access-role", at))
                            .label(name.clone())
                            .checked(chosen.contains(&role))
                            .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                                let chosen = view.choice().1;
                                if *checked {
                                    chosen.insert(role);
                                } else {
                                    chosen.shift_remove(&role);
                                }
                                cx.notify();
                            }))
                    })),
            )
        })
}

/// What an override does with one permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    Allow,
    Inherit,
    Deny,
}

impl Setting {
    const ALL: [Setting; 3] = [Setting::Allow, Setting::Inherit, Setting::Deny];

    fn name(self) -> String {
        match self {
            Setting::Allow => tr::access::allow(),
            Setting::Inherit => tr::access::inherit(),
            Setting::Deny => tr::access::deny(),
        }
    }

    fn of(held: Option<&Override>, permission: Permission) -> Setting {
        match held {
            Some(held) if held.allow.contains(permission.bits()) => Setting::Allow,
            Some(held) if held.deny.contains(permission.bits()) => Setting::Deny,
            _ => Setting::Inherit,
        }
    }
}

/// The permissions an override adjusts, in the order shown.
fn adjusted() -> impl Iterator<Item = Permission> {
    PermissionGroup::CHANNEL
        .into_iter()
        .flat_map(|group| group.permissions().iter().copied())
}

pub struct AccessView {
    sync: Sync,
    target: AccessTarget,
    community: CommunityId,
    preset: Preset,
    chosen: IndexSet<RoleId>,
    /// The overrides' setting the selection last followed: the selection follows the overrides
    /// (changed under Advanced, or by someone else) for as long as the reader has not moved it
    /// from that.
    followed: (Preset, Vec<RoleId>),
    applying: bool,
    error: Option<String>,
    advanced: bool,
    /// The role whose override Advanced shows.
    role: Option<RoleId>,
    /// Advanced's settings changed and not yet saved.
    draft: Option<HashMap<Permission, Setting>>,
    saving: bool,
    advanced_error: Option<String>,
    checking: bool,
    picker: Entity<MemberPicker>,
    checked: Option<UserId>,
}

/// A preset or roles chosen and not applied, or Advanced's settings changed and not saved
/// (`AccessDialog.tsx`'s two `useUnsavedChanges`).
impl crate::unsaved::Unsaved for AccessView {
    fn unsaved(&self, _: &App) -> bool {
        !selects(self.preset, &self.chosen, &self.followed) || self.advanced_changed()
    }
}

impl ChoosesPreset for AccessView {
    fn choice(&mut self) -> (&mut Preset, &mut IndexSet<RoleId>) {
        (&mut self.preset, &mut self.chosen)
    }
}

impl AccessView {
    /// Whether Advanced's settings differ from the role's override as saved, so a choice put
    /// back, or one a change made elsewhere has caught up with, reads as saved.
    fn advanced_changed(&self) -> bool {
        let (Some(draft), Some(role)) = (&self.draft, self.role) else {
            return false;
        };
        let held = held_overrides(&self.sync.store(), self.target);
        let saved = held.iter().find(|o| o.role == role);
        draft
            .iter()
            .any(|(permission, setting)| *setting != Setting::of(saved, *permission))
    }

    pub fn new(
        sync: Sync,
        target: AccessTarget,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (current, lowest) = {
            let store = sync.store();
            let everyone = store
                .roles(community)
                .iter()
                .find(|r| r.everyone)
                .map(|r| r.id);
            let lowest = store.roles(community).first().map(|role| role.id);
            (
                current_preset(&held_overrides(&store, target), everyone),
                lowest,
            )
        };
        let view = cx.entity().downgrade();
        let picker = cx.new(|cx| {
            MemberPicker::new(
                sync.clone(),
                community,
                tr::access::member_label().into(),
                Vec::new(),
                Rc::new(move |user, _, cx| {
                    let _ = view.update(cx, |access: &mut AccessView, cx| {
                        access.checked = user;
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        });
        AccessView {
            sync,
            target,
            community,
            preset: current.0,
            chosen: current.1.iter().copied().collect(),
            followed: current,
            applying: false,
            error: None,
            advanced: false,
            role: lowest,
            draft: None,
            saving: false,
            advanced_error: None,
            checking: false,
            picker,
            checked: None,
        }
    }

    fn everyone(&self) -> Option<RoleId> {
        self.sync
            .store()
            .roles(self.community)
            .iter()
            .find(|role| role.everyone)
            .map(|role| role.id)
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(everyone) = self.everyone() else {
            return;
        };
        if self.applying || self.preset == Preset::Custom {
            return;
        }
        let held = held_overrides(&self.sync.store(), self.target);
        let chosen: Vec<RoleId> = self.chosen.iter().copied().collect();
        let plan = preset_plan(&held, self.preset, &chosen, everyone);
        self.applying = true;
        self.error = None;
        let (sync, target) = (self.sync.clone(), self.target);
        cx.spawn_in(window, async move |view, cx| {
            let done = sync.apply_preset(target.into(), plan).await;
            let _ = view.update(cx, |view, cx| {
                view.applying = false;
                view.error = done
                    .err()
                    .map(|error| failure_text(&error, view.sync.client().base_url()));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_override(&mut self, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(role) = self.role else {
            return;
        };
        let held = held_overrides(&self.sync.store(), self.target);
        let saved = held.iter().find(|o| o.role == role);
        let setting = |permission: Permission| {
            self.draft
                .as_ref()
                .and_then(|draft| draft.get(&permission).copied())
                .unwrap_or_else(|| Setting::of(saved, permission))
        };
        let gather = |wanted: Setting| {
            adjusted()
                .filter(|p| setting(*p) == wanted)
                .fold(Permissions::empty(), |set, p| set | p.bits())
        };
        let (allow, deny) = (gather(Setting::Allow), gather(Setting::Deny));
        let set = (!clear && !(allow.is_empty() && deny.is_empty())).then_some((allow, deny));
        self.saving = true;
        self.advanced_error = None;
        let (sync, target) = (self.sync.clone(), self.target);
        cx.spawn_in(window, async move |view, cx| {
            let done = sync.set_override(target.into(), role, set).await;
            let _ = view.update(cx, |view, cx| {
                view.saving = false;
                match done {
                    Ok(()) => view.draft = None,
                    Err(error) => {
                        view.advanced_error =
                            Some(failure_text(&error, view.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn presets(&mut self, store: &RecordStore, cx: &mut Context<Self>) -> Div {
        let overrides = held_overrides(store, self.target);
        let roles = store.roles(self.community);
        let everyone = roles.iter().find(|r| r.everyone).map(|r| r.id);
        let current = current_preset(&overrides, everyone);
        let followed_set: IndexSet<RoleId> = current.1.iter().copied().collect();
        if !selects(current.0, &followed_set, &self.followed) {
            if selects(self.preset, &self.chosen, &self.followed) {
                self.preset = current.0;
                self.chosen = followed_set;
            }
            self.followed = current.clone();
        }
        let others: Vec<(RoleId, String)> = roles
            .iter()
            .rev()
            .filter(|role| !role.everyone)
            .map(|role| (role.id, role.name.clone()))
            .collect();
        let mut options: Vec<PresetOption> =
            Preset::OFFERED.into_iter().map(PresetOption::of).collect();
        if current.0 == Preset::Custom {
            options.push(PresetOption::of(Preset::Custom));
        }
        let custom = self.preset == Preset::Custom;
        v_flex()
            .gap_3()
            .child(preset_choices(
                &options,
                &others,
                self.preset,
                &self.chosen,
                cx,
            ))
            .children(failed("access-failed", self.error.clone(), cx))
            .child(
                h_flex().child(
                    Button::new("access-apply")
                        .primary()
                        .large()
                        .label(if self.applying {
                            tr::access::applying()
                        } else {
                            tr::access::apply()
                        })
                        .disabled(self.applying || custom)
                        .on_click(cx.listener(|view, _, window, cx| view.apply(window, cx))),
                ),
            )
    }

    fn advanced(&mut self, store: &RecordStore, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let overrides = held_overrides(store, self.target);
        let roles: Vec<(RoleId, String)> = store
            .roles(self.community)
            .iter()
            .rev()
            .map(|role| (role.id, role_name(store, role.id)))
            .collect();
        if self
            .role
            .is_none_or(|role| !roles.iter().any(|(id, _)| *id == role))
        {
            self.role = roles.last().map(|(id, _)| *id);
            self.draft = None;
        }
        let saved = self
            .role
            .and_then(|role| overrides.iter().find(|o| o.role == role))
            .copied();
        let shown = self
            .role
            .map(|role| role_name(store, role))
            .unwrap_or_default();
        let view = cx.entity().downgrade();
        let role_menu = dropdown("access-role", tr::access::role_label(), shown).named_menu(
            tr::access::role_label(),
            move |menu, _, _| {
                roles.iter().fold(menu, |menu, (role, name)| {
                    let (role, view) = (*role, view.clone());
                    menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |view: &mut AccessView, cx| {
                            view.role = Some(role);
                            view.draft = None;
                            cx.notify();
                        });
                    }))
                })
            },
        );
        let draft = self.draft.clone();
        let setting = move |permission: Permission| {
            draft
                .as_ref()
                .and_then(|draft| draft.get(&permission).copied())
                .unwrap_or_else(|| Setting::of(saved.as_ref(), permission))
        };
        let groups = PermissionGroup::CHANNEL.into_iter().map(|group| {
            v_flex()
                .id(SharedString::from(format!("access-group-{group:?}")))
                .role(Role::Group)
                .aria_label(group.name())
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(group.name()),
                )
                .children(group.permissions().iter().map(|&permission| {
                    let current = setting(permission);
                    let setting = setting.clone();
                    h_flex()
                        .id(SharedString::from(format!("access-setting-{permission:?}")))
                        .role(Role::Group)
                        .aria_label(permission_name(permission))
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .child(permission_name(permission)),
                        )
                        .child(
                            RadioGroup::horizontal(SharedString::from(format!(
                                "access-{permission:?}"
                            )))
                            .flex_none()
                            .children(Setting::ALL.iter().map(|choice| {
                                Radio::new(SharedString::from(format!(
                                    "access-{permission:?}-{choice:?}"
                                )))
                                .label(choice.name())
                            }))
                            .selected_index(Setting::ALL.iter().position(|s| *s == current))
                            .on_click(cx.listener(
                                move |view, at: &usize, _, cx| {
                                    let draft = view.draft.get_or_insert_with(|| {
                                        adjusted().map(|p| (p, setting(p))).collect()
                                    });
                                    draft.insert(permission, Setting::ALL[*at]);
                                    cx.notify();
                                },
                            )),
                        )
                }))
        });
        v_flex()
            .gap_3()
            .child(hint(tr::access::advanced_hint(), cx))
            .child(super::labelled(tr::access::role_label().into(), role_menu))
            .children(groups)
            .children(failed(
                "access-advanced-failed",
                self.advanced_error.clone(),
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("access-save")
                            .primary()
                            .large()
                            .label(tr::access::save_override())
                            .disabled(!self.advanced_changed() || self.saving)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.save_override(false, window, cx)
                            })),
                    )
                    .when(saved.is_some(), |row| {
                        row.child(
                            Button::new("access-clear")
                                .outline()
                                .beside_large()
                                .label(tr::access::clear_override())
                                .disabled(self.saving)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.save_override(true, window, cx)
                                })),
                        )
                    }),
            )
    }

    fn check(&self, store: &RecordStore, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let category = match self.target {
            AccessTarget::Category(category) => Some(category),
            AccessTarget::Channel(channel) => {
                store.channel(channel).and_then(|held| held.parent_category)
            }
        };
        let category_layer: Vec<Override> = category
            .map(|category| held_overrides(store, AccessTarget::Category(category)))
            .unwrap_or_default();
        let channel_layer: Vec<Override> = match self.target {
            AccessTarget::Channel(_) => held_overrides(store, self.target),
            AccessTarget::Category(_) => Vec::new(),
        };
        let access = self
            .checked
            .and_then(|user| store.access_of(self.community, user));
        let names = |roles: &[RoleId]| {
            roles
                .iter()
                .map(|role| role_name(store, *role))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let reason_text = |reason: &Reason| match reason {
            Reason::Owner => tr::access::reasons::owner(),
            Reason::Moderator => tr::access::reasons::moderator(),
            Reason::Roles(roles) => tr::access::reasons::roles(names(roles)),
            Reason::ViewAllChannels(roles) => tr::access::reasons::view_all_channels(names(roles)),
            Reason::NoRole => tr::access::reasons::no_role(),
            Reason::Override {
                layer,
                role,
                allowed,
            } => {
                let layer = match layer {
                    Layer::Channel => tr::access::reasons::layer_channel(),
                    Layer::Category => tr::access::reasons::layer_category(),
                };
                if *allowed {
                    tr::access::reasons::allowed(role_name(store, *role), layer)
                } else {
                    tr::access::reasons::denied(role_name(store, *role), layer)
                }
            }
        };
        let rows = access.map(|access| {
            v_flex()
                .id("access-explained")
                .role(Role::List)
                .aria_label(tr::access::check())
                .children(adjusted().map(|permission| {
                    let (allowed, reason) =
                        explain(&access, permission, &category_layer, &channel_layer);
                    let answer = if allowed {
                        tr::access::yes()
                    } else {
                        tr::access::no()
                    };
                    let reason = reason_text(&reason);
                    h_flex()
                        .id(SharedString::from(format!(
                            "access-explained-{permission:?}"
                        )))
                        .role(Role::ListItem)
                        .aria_label(format!(
                            "{}: {answer}. {reason}",
                            permission_name(permission)
                        ))
                        .items_start()
                        .gap_2()
                        .py_1()
                        .border_t_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(
                            div()
                                .w(rems(10.))
                                .flex_none()
                                .child(permission_name(permission)),
                        )
                        .child(
                            h_flex()
                                .w(rems(4.))
                                .flex_none()
                                .gap_1()
                                .child(
                                    KitIcon::new(if allowed { Icon::Check } else { Icon::X })
                                        .small()
                                        .text_color(if allowed {
                                            theme.success
                                        } else {
                                            theme.danger
                                        }),
                                )
                                .child(answer),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.muted_foreground)
                                .child(reason),
                        )
                        .test_support()
                }))
        });
        v_flex()
            .gap_3()
            .child(hint(tr::access::check_hint(), cx))
            .child(self.picker.clone())
            .children(rows)
    }
}

/// A section opened and closed by its heading, as `<details>` is.
fn disclosure(
    id: &'static str,
    label: String,
    open: bool,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_expanded(open)
        .tab_index(0)
        .gap_1()
        .rounded_sm()
        .cursor_pointer()
        .focus_visible(|heading| heading.bg(cx.theme().accent))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(
            // Closed, it points along the text, as `<details>`' marker does.
            if open {
                KitIcon::new(Icon::CaretDown)
            } else {
                Icon::CaretRight.along_text()
            }
            .small(),
        )
        .child(label)
        .on_click(toggle)
        .test_support()
}

impl Render for AccessView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync = self.sync.clone();
        let store = sync.store();
        let note = matches!(self.target, AccessTarget::Category(_))
            .then(|| hint(tr::access::category_note(), cx));
        let presets = self.presets(&store, cx);
        let advanced = self.advanced.then(|| self.advanced(&store, cx));
        let check = self.checking.then(|| self.check(&store, cx));
        v_flex()
            .id("access")
            .gap_4()
            .max_h(rems(36.))
            .overflow_y_scroll()
            .children(note)
            .child(presets)
            .child(disclosure(
                "access-advanced",
                tr::access::advanced(),
                self.advanced,
                cx.listener(|view, _, _, cx| {
                    view.advanced = !view.advanced;
                    cx.notify();
                }),
                cx,
            ))
            .children(advanced)
            .child(disclosure(
                "access-check",
                tr::access::check(),
                self.checking,
                cx.listener(|view, _, _, cx| {
                    view.checking = !view.checking;
                    cx.notify();
                }),
                cx,
            ))
            .children(check)
    }
}

/// Opens who can use a channel or category of `community`.
pub fn open_access(
    sync: &Sync,
    target: AccessTarget,
    community: CommunityId,
    window: &mut Window,
    cx: &mut App,
) {
    let title = {
        let store = sync.store();
        match target {
            AccessTarget::Channel(channel) => tr::access::channel_heading(
                store
                    .channel(channel)
                    .map(|held| held.name.clone())
                    .unwrap_or_default(),
            ),
            AccessTarget::Category(category) => tr::access::category_heading(
                store
                    .category(category)
                    .map(|held| held.name.clone())
                    .unwrap_or_default(),
            ),
        }
    };
    let view = cx.new(|cx| AccessView::new(sync.clone(), target, community, window, cx));
    let guarded = view.clone();
    let enter = Enter::Nothing;
    crate::unsaved::open(&guarded, enter, window, cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(640.)).child(view.clone())
    });
}
