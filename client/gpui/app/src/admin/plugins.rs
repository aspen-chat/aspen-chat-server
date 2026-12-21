//! The installed plugins (`Plugins.tsx`), in the order they decide messages in: each one's name,
//! what it does, what it was granted, the hosts it may call, what it keeps, and the storage it
//! uses. A holder of Manage plugins turns each on or off, chooses where it runs, orders them, and
//! changes their settings; installing, upgrading, and removing them is the server's terminal's,
//! as the tab's line of help says.
//!
//! The list is read again whenever the catalogue changes (`pluginCatalogueChanged`), so an
//! install, a removal, or another administrator's change shows while the tab is open.

use super::held;
use super::parts::{Read, note, read_failed, section};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::medium_window;
use crate::manage::{failed, hint, labelled};
use crate::named_menu::NamedDropdownMenu as _;
use crate::plugins::settings_form::{OnSave, SettingsForm};
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{AdminPlugin, AdminPluginUpdateRequest, Mode, PluginPermission};
use aspen_client_core::admin::moved;
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::sync::Sync;
use aspen_wire::deployment::DeploymentPermission;
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;

const ID: &str = "admin-plugins";

/// A granted permission's name; `None` for one a newer deployment grants that this build does
/// not know.
fn permission_name(permission: PluginPermission) -> Option<String> {
    use tr::plugins::permissions as names;
    Some(match permission {
        PluginPermission::MessagesRead => names::messages_read(),
        PluginPermission::MessagesRewrite => names::messages_rewrite(),
        PluginPermission::MessagesRefuse => names::messages_refuse(),
        PluginPermission::MessagesAnnotate => names::messages_annotate(),
        PluginPermission::UsersAnnotate => names::users_annotate(),
        PluginPermission::AttachmentsRead => names::attachments_read(),
        PluginPermission::Dms => names::dms(),
        PluginPermission::Network => names::network(),
        PluginPermission::Storage => names::storage(),
        PluginPermission::Routes => names::routes(),
        PluginPermission::Events => names::events(),
        PluginPermission::Act => names::act(),
        PluginPermission::Views => names::views(),
        PluginPermission::ChannelTypes => names::channel_types(),
        PluginPermission::Timers => names::timers(),
        PluginPermission::Notify => names::notify(),
        PluginPermission::Capabilities => names::capabilities(),
        PluginPermission::Unrecognized => return None,
    })
}

/// Where a plugin runs, as the menu names it; `None` for a mode this build does not know.
fn mode_name(mode: Mode) -> Option<String> {
    match mode {
        Mode::OptIn => Some(tr::plugins::mode_opt_in()),
        Mode::Everywhere => Some(tr::plugins::mode_everywhere()),
        Mode::Unrecognized => None,
    }
}

/// What the tab holds of one installed plugin besides its record.
#[derive(Default)]
struct Row {
    /// Whether a change to it is on its way.
    pending: bool,
    /// Why the last change was refused.
    error: Option<String>,
    form: Option<Entity<SettingsForm>>,
}

pub struct Plugins {
    sync: Sync,
    read: Read<Vec<AdminPlugin>>,
    /// Why the last reordering was refused.
    error: Option<String>,
    rows: HashMap<String, Row>,
}

impl Plugins {
    pub fn new(sync: Sync, cx: &mut Context<Self>) -> Self {
        let mut plugins = Plugins {
            sync,
            read: Read::default(),
            error: None,
            rows: HashMap::new(),
        };
        plugins.reload(cx);
        plugins
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = async move { sync.admin_plugins().await };
        let sync = self.sync.clone();
        self.read
            .start(cx, &sync, |plugins| &mut plugins.read, load);
    }

    fn manages(&self) -> bool {
        held(&self.sync).contains(&DeploymentPermission::ManagePlugins)
    }

    fn update(
        &mut self,
        plugin: String,
        request: AdminPluginUpdateRequest,
        cx: &mut Context<Self>,
    ) {
        let row = self.rows.entry(plugin.clone()).or_default();
        row.pending = true;
        row.error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.update_admin_plugin(&plugin, &request).await;
            let _ = view.update(cx, |view, cx| {
                let row = view.rows.entry(plugin).or_default();
                row.pending = false;
                match done {
                    // The answer is drawn at once, so a control the row draws next starts from
                    // it; the reload then takes up what the change did to the other rows.
                    Ok(updated) => {
                        if let Some(held) = view.read.data.as_mut().and_then(|installed| {
                            installed
                                .iter_mut()
                                .find(|each| each.plugin.id == updated.plugin.id)
                        }) {
                            *held = updated;
                        }
                        view.reload(cx)
                    }
                    Err(error) => {
                        row.error = Some(failure_text(&error, view.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn move_by(&mut self, plugin: &str, by: isize, cx: &mut Context<Self>) {
        let Some(installed) = &self.read.data else {
            return;
        };
        let ids: Vec<&str> = installed
            .iter()
            .map(|each| each.plugin.id.as_str())
            .collect();
        let Some(order) = moved(&ids, plugin, by) else {
            return;
        };
        let order: Vec<String> = order.into_iter().map(str::to_owned).collect();
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.order_plugins(order).await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(()) => view.reload(cx),
                    Err(error) => {
                        view.error = Some(failure_text(&error, view.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The settings form of `installed`, made once and following its settings as read again.
    fn form(
        &mut self,
        installed: &AdminPlugin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SettingsForm> {
        let id = installed.plugin.id.clone();
        if let Some(form) = self.rows.get(&id).and_then(|row| row.form.clone()) {
            form.update(cx, |form, cx| {
                form.follow(&installed.settings, &installed.secrets_set, window, cx)
            });
            return form;
        }
        let sync = self.sync.clone();
        let view = cx.entity().downgrade();
        let reach = cx.to_async();
        let plugin = id.clone();
        let on_save: OnSave = Rc::new(move |settings| {
            let (sync, view, mut reach, plugin) =
                (sync.clone(), view.clone(), reach.clone(), plugin.clone());
            async move {
                let request = AdminPluginUpdateRequest {
                    settings,
                    ..Default::default()
                };
                sync.update_admin_plugin(&plugin, &request).await?;
                let _ = view.update(&mut reach, |view, cx| view.reload(cx));
                Ok(())
            }
            .boxed_local()
        });
        let form = cx.new(|cx| {
            SettingsForm::new(
                self.sync.clone(),
                format!("admin-plugin-{id}-settings"),
                installed.plugin.clone(),
                installed.settings_fields.clone(),
                installed.settings.clone(),
                installed.secrets_set.clone(),
                None,
                on_save,
                window,
                cx,
            )
        });
        self.rows.entry(id).or_default().form = Some(form.clone());
        form
    }

    fn row(
        &mut self,
        installed: &AdminPlugin,
        at: usize,
        count: usize,
        manage: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let plugin = &installed.plugin;
        let id = plugin.id.clone();
        let (pending, error) = self
            .rows
            .get(&id)
            .map(|row| (row.pending, row.error.clone()))
            .unwrap_or_default();
        let on = installed.enabled;
        let pill = div()
            .px_2()
            .rounded_full()
            .text_xs()
            .map(|pill| {
                if on {
                    pill.bg(tokens.accent_soft).text_color(tokens.accent_strong)
                } else {
                    pill.bg(tokens.surface_sunken).text_color(tokens.ink_muted)
                }
            })
            .child(if on {
                tr::plugins::on()
            } else {
                tr::plugins::off()
            });
        let mut about = format!("{} · {}", plugin.id, tr::plugins::version(&plugin.version));
        if let Some(author) = &plugin.author {
            about.push_str(" · ");
            about.push_str(&tr::plugins::by(author));
        }
        let arrow = |up: bool, cx: &mut Context<Self>| {
            let label = if up {
                tr::plugins::move_up(&plugin.name)
            } else {
                tr::plugins::move_down(&plugin.name)
            };
            let id = id.clone();
            Button::new(SharedString::from(format!(
                "admin-plugin-{}-{id}",
                if up { "up" } else { "down" }
            )))
            .ghost()
            .small()
            .icon(if up { Icon::ArrowUp } else { Icon::ArrowDown })
            .tooltip(label.clone())
            .accessibility_label(label)
            .on_click(
                cx.listener(move |view, _, _, cx| view.move_by(&id, if up { -1 } else { 1 }, cx)),
            )
        };
        let controls = manage.then(|| {
            let toggled = id.clone();
            h_flex()
                .gap_1()
                .when(at > 0, |line| line.child(arrow(true, cx)))
                .when(at + 1 < count, |line| line.child(arrow(false, cx)))
                .child(
                    Button::new(SharedString::from(format!("admin-plugin-toggle-{id}")))
                        .small()
                        .map(|button| {
                            if on {
                                button.outline()
                            } else {
                                button.primary()
                            }
                        })
                        .label(if on {
                            tr::plugins::turn_off()
                        } else {
                            tr::plugins::turn_on()
                        })
                        .accessibility_description(plugin.name.clone())
                        .disabled(pending)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.update(
                                toggled.clone(),
                                AdminPluginUpdateRequest {
                                    enabled: Some(!on),
                                    ..Default::default()
                                },
                                cx,
                            )
                        })),
                )
        });
        let granted: Vec<String> = installed
            .granted
            .iter()
            .filter_map(|permission| permission_name(*permission))
            .collect();
        // What each is, then its lines, beside it where there is room (`sm:grid-cols-[auto_1fr]`).
        let beside = medium_window(window);
        let fact = |fact: &str, term: String, lines: Vec<String>| {
            let id = format!("admin-plugin-{fact}-{id}");
            div()
                .flex()
                .map(|row| match beside {
                    true => row.flex_row_dir(cx).gap_4(),
                    false => row.flex_col(),
                })
                .child(
                    spoken::said(id.clone(), term)
                        .flex_none()
                        .text_color(tokens.ink_muted)
                        .test_support(),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .map(|value| match beside {
                            true => value.flex_1(),
                            false => value.w_full(),
                        })
                        .children(lines.into_iter().enumerate().map(|(at, line)| {
                            spoken::said(SharedString::from(format!("{id}-{at}")), line)
                                .test_support()
                        })),
                )
        };
        let facts = v_flex()
            .gap_1()
            .text_sm()
            .child(fact("granted", tr::plugins::granted(), granted))
            .when(!installed.hosts.is_empty(), |facts| {
                let hosts = vec![installed.hosts.join(", ")];
                facts.child(fact("hosts", tr::plugins::hosts(), hosts))
            })
            .child(fact(
                "retention",
                tr::plugins::retention(),
                vec![installed.retention.clone()],
            ))
            .children(installed.storage_quota.map(|quota| {
                let used = tr::plugins::storage(
                    figures::bytes(u64::try_from(installed.storage_bytes).unwrap_or(0)),
                    figures::bytes(u64::try_from(quota).unwrap_or(0)),
                );
                fact("storage", tr::plugins::storage_label(), vec![used])
            }));
        let mode = manage.then(|| {
            let current = plugin.mode;
            let shown = mode_name(current).unwrap_or_default();
            let label = tr::plugins::mode();
            let view = cx.entity().downgrade();
            let chosen = id.clone();
            labelled(
                label.clone().into(),
                h_flex().child(
                    Button::new(SharedString::from(format!("admin-plugin-mode-{id}")))
                        .outline()
                        .label(shown.clone())
                        .icon(KitIcon::new(Icon::CaretDown).small())
                        .accessibility_label(label.clone())
                        .accessibility_description(shown)
                        .disabled(pending)
                        .named_menu(label, move |menu, _, _| {
                            [Mode::OptIn, Mode::Everywhere]
                                .into_iter()
                                .fold(menu, |menu, mode| {
                                    let (view, chosen) = (view.clone(), chosen.clone());
                                    menu.item(
                                        PopupMenuItem::new(mode_name(mode).unwrap_or_default())
                                            .checked(mode == current)
                                            .on_click(move |_, _, cx| {
                                                if mode == current {
                                                    return;
                                                }
                                                let _ = view.update(cx, |view, cx| {
                                                    view.update(
                                                        chosen.clone(),
                                                        AdminPluginUpdateRequest {
                                                            mode: Some(mode),
                                                            ..Default::default()
                                                        },
                                                        cx,
                                                    )
                                                });
                                            }),
                                    )
                                })
                        }),
                ),
            )
        });
        let settings = (manage && !installed.settings_fields.is_empty()).then(|| {
            let form = self.form(installed, window, cx);
            v_flex()
                .gap_2()
                .pt_3()
                .border_t_1()
                .border_color(tokens.line)
                .child(
                    spoken::heading(
                        SharedString::from(format!("admin-plugin-{id}-settings-heading")),
                        4,
                        tr::plugins::settings_heading(),
                    )
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.ink_muted)
                    .test_support(),
                )
                .child(form)
        });
        v_flex()
            .id(SharedString::from(format!("admin-plugin-{id}")))
            .role(Role::ListItem)
            .aria_label(plugin.name.clone())
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        spoken::heading(
                                            SharedString::from(format!("admin-plugin-{id}-name")),
                                            3,
                                            plugin.name.clone(),
                                        )
                                        .font_weight(FontWeight::MEDIUM)
                                        .test_support(),
                                    )
                                    .child(pill),
                            )
                            .child(hint(plugin.description.clone(), cx))
                            .child(div().text_xs().text_color(tokens.ink_faint).child(about)),
                    )
                    .children(controls),
            )
            .children(failed(
                SharedString::from(format!("admin-plugin-{id}-failed")),
                error,
                cx,
            ))
            .child(facts)
            .children(mode)
            .children(settings)
            .test_support()
            .into_any_element()
    }
}

impl Render for Plugins {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let manage = self.manages();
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
        let installed = self.read.data.clone();
        // A plugin no longer installed takes its form with it.
        if let Some(installed) = &installed {
            self.rows
                .retain(|id, _| installed.iter().any(|each| each.plugin.id == *id));
        }
        let list = match installed {
            None if self.read.error.is_none() => {
                let loading = tr::plugins::loading();
                Some(waiting::blocks("admin-plugins-loading", loading, &[128.]).into_any_element())
            }
            None => None,
            Some(installed) if installed.is_empty() => {
                Some(note("admin-plugins-none", tr::plugins::admin_none(), cx))
            }
            Some(installed) => {
                let count = installed.len();
                let rows: Vec<AnyElement> = installed
                    .iter()
                    .enumerate()
                    .map(|(at, each)| self.row(each, at, count, manage, window, cx))
                    .collect();
                Some(
                    v_flex()
                        .gap_3()
                        .when(count > 1, |list| {
                            list.child(note("admin-plugins-order", tr::plugins::order(), cx))
                        })
                        .child(
                            v_flex()
                                .id("admin-plugins-list")
                                .role(Role::List)
                                .aria_label(tr::plugins::admin_tab())
                                .gap_3()
                                .children(rows)
                                .test_support(),
                        )
                        .into_any_element(),
                )
            }
        };
        section(
            ID,
            tr::plugins::admin_tab(),
            Some(tr::plugins::admin_intro()),
            cx,
        )
        .children(failure)
        .children(failed("admin-plugins-failed", self.error.clone(), cx))
        .children(list)
    }
}
