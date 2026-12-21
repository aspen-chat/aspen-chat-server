//! The deployment's plugins as a community's Manage plugins holders see them (`PluginsPanel.tsx`):
//! each one's name and what it does, whether it runs here, a way to turn on one that runs where
//! it is turned on (granting its account the permissions it asks for, of those the person holds),
//! and its settings here, drawn from what it declares.
//!
//! The catalogue and the community's use of each plugin are the store's, so an install, a
//! removal, or another holder's change shows here as its event arrives.

use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{failed, hint};
use crate::plugins::settings_form::{OnSave, SettingsForm};
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{Mode, PluginInfo};
use aspen_client_core::community_settings::{permission_hint, permission_name};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::CommunityId;
use aspen_wire::message_enum::CommunityPlugin;
use aspen_wire::permissions::Permission;
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::rc::Rc;

/// What the tab holds of one plugin besides the store's records.
#[derive(Default)]
struct Row {
    pending: bool,
    /// Why the last change was refused.
    error: Option<String>,
    /// The permissions to grant its account on turning it on, once the person has changed them
    /// from those asked for that they hold.
    grant: Option<Vec<Permission>>,
    form: Option<Entity<SettingsForm>>,
}

pub struct Plugins {
    sync: Sync,
    community: CommunityId,
    rows: HashMap<String, Row>,
}

/// The settings `used` holds, as an object.
fn settings_of(used: Option<&CommunityPlugin>) -> Map<String, Value> {
    match used.map(|used| &used.settings) {
        Some(Value::Object(settings)) => settings.clone(),
        _ => Map::new(),
    }
}

impl crate::unsaved::Unsaved for Plugins {
    fn unsaved(&self, cx: &App) -> bool {
        self.rows.values().any(|row| {
            row.form
                .as_ref()
                .is_some_and(|form| form.read(cx).unsaved(cx))
        })
    }
}

impl Plugins {
    pub fn new(sync: Sync, community: CommunityId) -> Self {
        Plugins {
            sync,
            community,
            rows: HashMap::new(),
        }
    }

    /// The permissions `plugin`'s account asks for that the caller holds here, which turning it
    /// on grants unless they untick some.
    fn grant_of(&self, plugin: &PluginInfo) -> Vec<Permission> {
        if let Some(grant) = self.rows.get(&plugin.id).and_then(|row| row.grant.clone()) {
            return grant;
        }
        let access = self.sync.store().access(self.community);
        plugin
            .principal_permissions
            .iter()
            .copied()
            .filter(|permission| {
                access
                    .as_ref()
                    .is_some_and(|access| access.has(permission.bits()))
            })
            .collect()
    }

    fn turn_on(&mut self, plugin: &PluginInfo, window: &mut Window, cx: &mut Context<Self>) {
        let grant = self.grant_of(plugin);
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let row = self.rows.entry(id.clone()).or_default();
        row.pending = true;
        row.error = None;
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |view, cx| {
            let done = sync
                .enable_community_plugin(community, &id, Map::new(), grant)
                .await;
            let _ = view.update_in(cx, |view, window, cx| {
                let row = view.rows.entry(id).or_default();
                row.pending = false;
                match done {
                    Ok(_) => {
                        row.grant = None;
                        window.push_notification(
                            Notification::new().message(tr::plugins::turned_on(&name)),
                            cx,
                        );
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

    fn turn_off(&mut self, plugin: &PluginInfo, window: &mut Window, cx: &mut Context<Self>) {
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let row = self.rows.entry(id.clone()).or_default();
        row.pending = true;
        row.error = None;
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |view, cx| {
            let done = sync.disable_community_plugin(community, &id).await;
            let _ = view.update_in(cx, |view, window, cx| {
                let row = view.rows.entry(id).or_default();
                row.pending = false;
                match done {
                    Ok(()) => window.push_notification(
                        Notification::new().message(tr::plugins::turned_off(&name)),
                        cx,
                    ),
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

    /// The settings form of `plugin` here, made once and following its settings as the store
    /// holds them.
    fn form(
        &mut self,
        plugin: &PluginInfo,
        used: Option<&CommunityPlugin>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SettingsForm> {
        let values = settings_of(used);
        let secrets: Vec<String> = used
            .map(|used| used.secrets_set.clone())
            .unwrap_or_default();
        if let Some(form) = self.rows.get(&plugin.id).and_then(|row| row.form.clone()) {
            form.update(cx, |form, cx| form.follow(&values, &secrets, window, cx));
            return form;
        }
        let (sync, community, id) = (self.sync.clone(), self.community, plugin.id.clone());
        let on_save: OnSave = Rc::new(move |patch| {
            let (sync, id) = (sync.clone(), id.clone());
            async move {
                sync.configure_community_plugin(community, &id, patch)
                    .await
                    .map(drop)
            }
            .boxed_local()
        });
        let form = cx.new(|cx| {
            SettingsForm::new(
                self.sync.clone(),
                format!("community-plugin-{}-settings", plugin.id),
                plugin.clone(),
                plugin.community_settings.clone(),
                values,
                secrets,
                Some(self.community),
                on_save,
                window,
                cx,
            )
        });
        self.rows.entry(plugin.id.clone()).or_default().form = Some(form.clone());
        form
    }

    /// Turning `plugin` on here, with the permissions its account asks for that the person
    /// holds ticked, which they may untick; for a plugin that runs everywhere, bringing its
    /// account in.
    fn turn_on_part(
        &self,
        plugin: &PluginInfo,
        everywhere: bool,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let tokens = cx.tokens();
        let access = self.sync.store().access(self.community);
        let grant = self.grant_of(plugin);
        let asked = &plugin.principal_permissions;
        let choices = (plugin.principal.is_some() && !asked.is_empty()).then(|| {
            let boxes = asked.iter().copied().enumerate().map(|(at, permission)| {
                let holds = access
                    .as_ref()
                    .is_some_and(|access| access.has(permission.bits()));
                let id = plugin.id.clone();
                let chosen = grant.clone();
                let every = asked.clone();
                v_flex()
                    .gap_0p5()
                    .min_w(px(220.))
                    .flex_1()
                    .child(
                        Checkbox::new(SharedString::from(format!(
                            "community-plugin-{}-grant-{at}",
                            plugin.id
                        )))
                        .label(permission_name(permission))
                        .checked(grant.contains(&permission))
                        .disabled(!holds)
                        .on_click(cx.listener(
                            move |view, checked: &bool, _, cx| {
                                let next: Vec<Permission> = every
                                    .iter()
                                    .copied()
                                    .filter(|each| {
                                        if *each == permission {
                                            *checked
                                        } else {
                                            chosen.contains(each)
                                        }
                                    })
                                    .collect();
                                view.rows.entry(id.clone()).or_default().grant = Some(next);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        hint(permission_hint(permission), cx)
                            .text_xs()
                            .ps(px(24.), cx),
                    )
            });
            v_flex()
                .id(SharedString::from(format!(
                    "community-plugin-{}-asks",
                    plugin.id
                )))
                .role(Role::Group)
                .aria_label(tr::plugins::account_asks())
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(tr::plugins::account_asks()),
                )
                .child(h_flex().flex_wrap().items_start().gap_3().children(boxes))
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.ink_faint)
                        .child(tr::plugins::account_needs_add_bots()),
                )
                .test_support()
        });
        let turning_on = plugin.clone();
        v_flex().gap_2().children(choices).child(
            h_flex().child(
                Button::new(SharedString::from(format!(
                    "community-plugin-{}-turn-on",
                    plugin.id
                )))
                .primary()
                .large()
                .label(if everywhere {
                    tr::plugins::bring_account()
                } else {
                    tr::plugins::turn_on()
                })
                .accessibility_description(plugin.name.clone())
                .disabled(pending)
                .on_click(
                    cx.listener(move |view, _, window, cx| view.turn_on(&turning_on, window, cx)),
                ),
            ),
        )
    }

    fn card(
        &mut self,
        plugin: &PluginInfo,
        used: Option<&CommunityPlugin>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let everywhere = plugin.mode == Mode::Everywhere;
        let on = everywhere || used.is_some_and(|used| used.enabled);
        let (pending, error) = self
            .rows
            .get(&plugin.id)
            .map(|row| (row.pending, row.error.clone()))
            .unwrap_or_default();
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
        let turning_off = plugin.clone();
        let off = (on && !everywhere).then(|| {
            Button::new(SharedString::from(format!(
                "community-plugin-{}-turn-off",
                plugin.id
            )))
            .outline()
            .label(tr::plugins::turn_off())
            .accessibility_description(plugin.name.clone())
            .disabled(pending)
            .on_click(
                cx.listener(move |view, _, window, cx| view.turn_off(&turning_off, window, cx)),
            )
        });
        let turn_on = (!on || (everywhere && plugin.principal.is_some()))
            .then(|| self.turn_on_part(plugin, everywhere, pending, cx));
        let settings = on.then(|| {
            let form = self.form(plugin, used, window, cx);
            v_flex()
                .gap_2()
                .pt_3()
                .border_t_1()
                .border_color(tokens.line)
                .child(
                    spoken::heading(
                        SharedString::from(format!(
                            "community-plugin-{}-settings-heading",
                            plugin.id
                        )),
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
            .id(SharedString::from(format!(
                "community-plugin-{}",
                plugin.id
            )))
            .role(Role::Region)
            .aria_label(plugin.name.clone())
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_raised)
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        KitIcon::new(Icon::Plug)
                            .size(px(20.))
                            .flex_none()
                            .mt_0p5()
                            .text_color(tokens.ink_muted),
                    )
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
                                            SharedString::from(format!(
                                                "community-plugin-{}-name",
                                                plugin.id
                                            )),
                                            3,
                                            plugin.name.clone(),
                                        )
                                        .font_weight(FontWeight::MEDIUM)
                                        .test_support(),
                                    )
                                    .child(pill),
                            )
                            .child(hint(plugin.description.clone(), cx))
                            .when(everywhere, |about| {
                                about.child(
                                    div()
                                        .text_xs()
                                        .text_color(tokens.ink_faint)
                                        .child(tr::plugins::everywhere()),
                                )
                            })
                            .when(plugin.dms, |about| {
                                about.child(
                                    div()
                                        .text_xs()
                                        .text_color(tokens.ink_faint)
                                        .child(tr::plugins::reads_dms()),
                                )
                            }),
                    )
                    .children(off),
            )
            .children(failed(
                SharedString::from(format!("community-plugin-{}-failed", plugin.id)),
                error,
                cx,
            ))
            .children(turn_on)
            .children(settings)
            .test_support()
            .into_any_element()
    }
}

impl Render for Plugins {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plugins: Vec<PluginInfo> = self.sync.store().plugins().to_vec();
        self.rows
            .retain(|id, _| plugins.iter().any(|plugin| plugin.id == *id));
        if plugins.is_empty() {
            return v_flex()
                .id("community-plugins")
                .child(hint(tr::plugins::none(), cx))
                .test_support()
                .into_any_element();
        }
        let _ = self.sync.ensure_community_plugins(self.community);
        let used: Option<Vec<CommunityPlugin>> = self
            .sync
            .store()
            .community_plugins(self.community)
            .map(|used| used.into_iter().cloned().collect());
        let Some(used) = used else {
            return v_flex()
                .id("community-plugins")
                .child(waiting::blocks(
                    "community-plugins-loading",
                    tr::plugins::loading(),
                    &[96.],
                ))
                .test_support()
                .into_any_element();
        };
        let cards: Vec<AnyElement> = plugins
            .iter()
            .map(|plugin| {
                let use_of = used.iter().find(|used| used.plugin == plugin.id);
                self.card(plugin, use_of, window, cx)
            })
            .collect();
        v_flex()
            .id("community-plugins")
            .gap_3()
            .child(hint(tr::plugins::intro(), cx))
            .children(cards)
            .test_support()
            .into_any_element()
    }
}
