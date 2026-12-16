//! The Administration Dashboard (`AdminDashboard.tsx`), opened from the rail's gauge below the
//! communities by anyone holding a deployment permission. Home draws it in place of the channel
//! list and the channel: its rail of tabs where the channel list stands, with the user bar at
//! its foot, and the tab open beside it. Each tab shows only to those holding the deployment
//! permission it needs (`aspen_client_core::admin::may_open`); the deployment refuses everyone
//! else whatever this shows. A tab asked for that the caller may not open shows the first they
//! may, and losing a permission while the dashboard is open moves them the same way.
//!
//! The tabs' reads are the deployment's answer of the moment, held by each tab while it shows
//! ([`parts::Read`]); a tab is made afresh each time it opens, so it reads afresh.

mod communities;
mod directory;
mod federation;
mod fleet;
mod identity_providers;
mod invites;
mod jobs;
mod moderation_log;
mod newsletter;
mod overview;
pub(crate) mod parts;
mod plugins;
mod report_categories;
mod reports;
mod roles;
mod settings;
mod transfers;
mod user_picker;
pub(crate) mod users;
mod voice_servers;

use crate::home::marks::mention_badge;
use crate::icons::Icon;
use crate::navigate::Navigate;
use crate::settings_search::index::{ADMIN_SETTINGS, AdminContext};
use crate::settings_search::{Pick, Reveal, Setting, Surface, anchor};
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_core::admin::{AdminTab, allowed_tabs, offers_dashboard, tab_shown};
use aspen_client_core::i18n::tr;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::deployment::DeploymentPermission;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon as KitIcon, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// The widest the open tab's column is drawn (`max-w-5xl`).
const CONTENT_WIDTH: f32 = 1024.;

pub fn tab_label(tab: AdminTab) -> String {
    match tab {
        AdminTab::Overview => tr::admin::overview(),
        AdminTab::Fleet => tr::admin::fleet(),
        AdminTab::Invites => tr::admin::invites(),
        AdminTab::Roles => tr::admin::deployment_roles(),
        AdminTab::Reports => tr::reports::title(),
        AdminTab::ReportCategories => tr::reports::categories_title(),
        AdminTab::Users => tr::admin::users(),
        AdminTab::Communities => tr::admin::communities(),
        AdminTab::Settings => tr::admin::settings(),
        AdminTab::Newsletter => tr::email::newsletter_title(),
        AdminTab::Federation => tr::federation::title(),
        AdminTab::IdentityProviders => tr::identity_providers::admin::title(),
        AdminTab::Plugins => tr::plugins::admin_tab(),
        AdminTab::Moderation => tr::admin::moderation_log(),
        AdminTab::Transfers => tr::admin::file_transfers(),
        AdminTab::Jobs => tr::admin::jobs(),
    }
}

/// What the settings search goes to for a whole tab: its link in the rail.
fn tab_setting(tab: AdminTab) -> Setting {
    match tab {
        AdminTab::Overview => Setting::AdminTabOverview,
        AdminTab::Fleet => Setting::AdminTabFleet,
        AdminTab::Invites => Setting::AdminTabInvites,
        AdminTab::Roles => Setting::AdminTabRoles,
        AdminTab::Reports => Setting::AdminTabReports,
        AdminTab::ReportCategories => Setting::AdminTabReportCategories,
        AdminTab::Users => Setting::AdminTabUsers,
        AdminTab::Communities => Setting::AdminTabCommunities,
        AdminTab::Settings => Setting::AdminTabSettings,
        AdminTab::Newsletter => Setting::AdminTabNewsletter,
        AdminTab::Federation => Setting::AdminTabFederation,
        AdminTab::IdentityProviders => Setting::AdminTabIdentityProviders,
        AdminTab::Plugins => Setting::AdminTabPlugins,
        AdminTab::Moderation => Setting::AdminTabModeration,
        AdminTab::Transfers => Setting::AdminTabTransfers,
        AdminTab::Jobs => Setting::AdminTabJobs,
    }
}

fn tab_icon(tab: AdminTab) -> Icon {
    match tab {
        AdminTab::Overview => Icon::ChartLineUp,
        AdminTab::Fleet => Icon::HardDrives,
        AdminTab::Invites => Icon::Ticket,
        AdminTab::Roles => Icon::IdentificationBadge,
        AdminTab::Reports => Icon::Flag,
        AdminTab::ReportCategories => Icon::ListBullets,
        AdminTab::Users => Icon::Users,
        AdminTab::Communities => Icon::UsersThree,
        AdminTab::Settings => Icon::GearSix,
        AdminTab::Newsletter => Icon::EnvelopeSimple,
        AdminTab::Federation => Icon::Globe,
        AdminTab::IdentityProviders => Icon::SignIn,
        AdminTab::Plugins => Icon::Plug,
        AdminTab::Moderation => Icon::Scroll,
        AdminTab::Transfers => Icon::FileArrowUp,
        AdminTab::Jobs => Icon::Queue,
    }
}

/// What the caller holds of the deployment's permissions.
pub(crate) fn held(sync: &Sync) -> HashSet<DeploymentPermission> {
    sync.store().deployment_permissions().collect()
}

/// Whether the rail offers the dashboard: to anyone holding a deployment permission.
pub fn offered(sync: &Sync) -> bool {
    offers_dashboard(&held(sync))
}

pub struct Dashboard {
    sync: Sync,
    io: Io,
    navigate: Navigate,
    /// The tab last chosen, which shows while the caller may open it.
    asked: Option<AdminTab>,
    /// The tab shown and its view, made when it opens.
    shown: Option<(AdminTab, AnyView)>,
    /// The tab links, for the keyboard to move between.
    focus: Vec<(AdminTab, FocusHandle)>,
    /// The reports tab while it shows, which reads again on what the sync tells.
    reports: Option<WeakEntity<reports::Reports>>,
    /// The plugins tab while it shows, which reads again as the catalogue changes.
    plugins: Option<WeakEntity<plugins::Plugins>>,
    /// The settings search's field (`settings_search`), at the top of the rail.
    search: Entity<InputState>,
    /// What the field was last told to show while empty, in the language then shown.
    placeholder: String,
    /// The rail's scroller and the open tab's, which a setting the search picked is scrolled to
    /// the middle of: a tab's link in the first, anything on a tab in the second.
    rail_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
    surface: Surface,
    _searching: Subscription,
}

impl Dashboard {
    pub fn new(
        sync: Sync,
        io: Io,
        navigate: Navigate,
        asked: Option<AdminTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        sync.ensure_open_reports();
        Reveal::install(cx);
        let focus = AdminTab::ALL
            .iter()
            .map(|tab| (*tab, cx.focus_handle().tab_stop(true)))
            .collect();
        let placeholder = tr::setting_search::placeholder();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.clone()));
        let searching = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        Dashboard {
            sync,
            io,
            navigate,
            asked,
            shown: None,
            focus,
            reports: None,
            plugins: None,
            search,
            placeholder,
            rail_scroll: ScrollHandle::new(),
            content_scroll: ScrollHandle::new(),
            surface: Surface::default(),
            _searching: searching,
        }
    }

    /// Takes the reader to what the search picked: empties the field, which brings the tabs back,
    /// opens its tab, and reveals the setting there, or the tab's link in the rail when the pick
    /// is the tab itself.
    fn go(&mut self, pick: Pick<AdminTab>, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        let scroll = match pick.tab {
            Some(tab) if tab_setting(tab) == pick.setting => self.rail_scroll.clone(),
            Some(_) | None => self.content_scroll.clone(),
        };
        if let Some(tab) = pick.tab {
            self.choose(tab, cx);
        }
        Reveal::go(pick.setting, scroll, &self.surface, window, cx);
    }

    /// Opens `tab`, or the first the caller may open when they may not.
    pub fn choose(&mut self, tab: AdminTab, cx: &mut Context<Self>) {
        self.asked = Some(tab);
        cx.notify();
    }

    /// What the sync told: a change to what the caller holds may move them to another tab.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        if let Some(reports) = self.reports.as_ref().and_then(WeakEntity::upgrade) {
            reports.update(cx, |reports, cx| reports.changed(topics, cx));
        }
        if topics.contains(&Topic::Plugins)
            && let Some(plugins) = self.plugins.as_ref().and_then(WeakEntity::upgrade)
        {
            plugins.update(cx, |plugins, cx| plugins.reload(cx));
        }
        if topics.contains(&Topic::Admin) || topics.contains(&Topic::Reports) {
            self.sync.ensure_open_reports();
            cx.notify();
            return;
        }
        // The tabs name people, communities, and bots from the store as their records arrive.
        let names = topics.iter().any(|topic| {
            matches!(
                topic,
                Topic::Bots | Topic::User(_) | Topic::Community(_) | Topic::Icon(_)
            )
        });
        if names {
            cx.notify();
        }
    }

    fn focus_of(&self, tab: AdminTab) -> FocusHandle {
        self.focus
            .iter()
            .find(|(each, _)| *each == tab)
            .map(|(_, focus)| focus.clone())
            .expect("every tab has a focus handle")
    }

    /// The view of `tab`, made when it first shows after another.
    fn view(&mut self, tab: AdminTab, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some((shown, view)) = &self.shown
            && *shown == tab
        {
            return view.clone();
        }
        let (sync, io, navigate) = (self.sync.clone(), self.io.clone(), self.navigate.clone());
        let dashboard = cx.entity().downgrade();
        let choose: overview::Choose = Rc::new(move |tab, _, cx| {
            let _ = dashboard.update(cx, |dashboard, cx| dashboard.choose(tab, cx));
        });
        let view: AnyView = match tab {
            AdminTab::Overview => cx
                .new(|cx| overview::Overview::new(sync, choose, cx))
                .into(),
            AdminTab::Users => cx
                .new(|cx| users::Users::new(sync, io, navigate, window, cx))
                .into(),
            AdminTab::Communities => cx
                .new(|cx| communities::Communities::new(sync, io, navigate, window, cx))
                .into(),
            AdminTab::Moderation => cx
                .new(|cx| moderation_log::ModerationLog::new(sync, io, navigate, cx))
                .into(),
            AdminTab::ReportCategories => cx
                .new(|cx| report_categories::ReportCategories::new(sync, window, cx))
                .into(),
            AdminTab::Reports => {
                let reports = cx.new(|cx| reports::Reports::new(sync, io, navigate, cx));
                self.reports = Some(reports.downgrade());
                reports.into()
            }
            AdminTab::Fleet => cx.new(|cx| fleet::Fleet::new(sync, io, window, cx)).into(),
            AdminTab::Settings => cx
                .new(|cx| settings::Settings::new(sync, io, window, cx))
                .into(),
            AdminTab::Invites => cx
                .new(|cx| invites::Invites::new(sync, io, window, cx))
                .into(),
            AdminTab::Newsletter => cx
                .new(|cx| newsletter::Newsletter::new(sync, io, cx))
                .into(),
            AdminTab::Federation => cx
                .new(|cx| federation::Federation::new(sync, io, window, cx))
                .into(),
            AdminTab::IdentityProviders => cx
                .new(|cx| identity_providers::IdentityProviders::new(sync, io, window, cx))
                .into(),
            AdminTab::Roles => cx
                .new(|cx| roles::DeploymentRoles::new(sync, window, cx))
                .into(),
            AdminTab::Plugins => {
                let plugins = cx.new(|cx| plugins::Plugins::new(sync, cx));
                self.plugins = Some(plugins.downgrade());
                plugins.into()
            }
            AdminTab::Transfers => cx
                .new(|cx| transfers::Transfers::new(sync, io, window, cx))
                .into(),
            AdminTab::Jobs => cx.new(|cx| jobs::Jobs::new(sync, io, window, cx)).into(),
        };
        self.shown = Some((tab, view.clone()));
        view
    }

    /// The rail of tabs, drawn where the channel list stands: the dashboard's title over a link
    /// to each tab the caller may open, the one open marked.
    pub fn rail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The dashboard stays open while the language changes, so its field says what it is for
        // in the language shown now.
        let placeholder = tr::setting_search::placeholder();
        if self.placeholder != placeholder {
            self.placeholder = placeholder.clone();
            self.search.update(cx, |search, cx| {
                search.set_placeholder(placeholder, window, cx)
            });
        }
        let tokens = cx.tokens();
        let held = held(&self.sync);
        let allowed = allowed_tabs(&held);
        let open = tab_shown(&held, self.asked);
        let reports = self.sync.store().open_reports().unwrap_or(0);
        let links: Vec<AnyElement> = allowed
            .iter()
            .enumerate()
            .map(|(at, tab)| {
                let tab = *tab;
                let current = open == Some(tab);
                let focus = self.focus_of(tab);
                let label = tab_label(tab);
                let waiting = (tab == AdminTab::Reports && reports > 0)
                    .then(|| tr::admin::reports_waiting(reports));
                let order: Vec<AdminTab> = allowed.clone();
                let link = div()
                    .id(SharedString::from(format!("admin-tab-{}", tab.segment())))
                    .test_support()
                    .track_focus(&focus)
                    .role(Role::Link)
                    .aria_label(label.clone())
                    .aria_selected(current)
                    .aria_position_in_set(at + 1)
                    .aria_size_of_set(allowed.len())
                    .when_some(waiting.clone(), |link, waiting| {
                        link.aria_description(waiting)
                    })
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .map(|link| {
                        if current {
                            link.bg(tokens.surface_raised)
                                .text_color(tokens.accent)
                                .font_weight(FontWeight::MEDIUM)
                                .shadow_sm()
                        } else {
                            link.text_color(tokens.ink_muted)
                                .hover(|link| link.bg(tokens.surface_hover).text_color(tokens.ink))
                        }
                    })
                    .focus_visible(|link| link.border_1().border_color(tokens.accent))
                    .on_click(cx.listener(move |dashboard, _: &ClickEvent, _, cx| {
                        dashboard.choose(tab, cx)
                    }))
                    .on_key_down(
                        cx.listener(move |dashboard, event: &KeyDownEvent, window, cx| {
                            let key = event.keystroke.key.as_str();
                            let at = order.iter().position(|each| *each == tab).unwrap_or(0);
                            let next = match key {
                                "enter" | "space" => {
                                    dashboard.choose(tab, cx);
                                    cx.stop_propagation();
                                    return;
                                }
                                "down" => order.get(at + 1),
                                "up" => at.checked_sub(1).and_then(|at| order.get(at)),
                                "home" => order.first(),
                                "end" => order.last(),
                                _ => return,
                            };
                            if let Some(next) = next {
                                window.focus(&dashboard.focus_of(*next), cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .child(KitIcon::new(tab_icon(tab)).size(px(18.)).flex_none())
                    .child(div().flex_1().min_w_0().child(label))
                    .when(tab == AdminTab::Reports, |link| {
                        link.children(mention_badge(reports, cx))
                    });
                anchor(tab_setting(tab), link, cx)
            })
            .collect();
        let query = self.search.read(cx).value().to_string();
        let shown = if query.trim().is_empty() {
            v_flex()
                .id("admin-tabs")
                .test_support()
                .role(Role::Navigation)
                .aria_label(tr::admin::tabs())
                .gap_1()
                .children(links)
                .into_any_element()
        } else {
            let found =
                crate::settings_search::find(ADMIN_SETTINGS, &query, &AdminContext::of(held));
            let view = cx.entity().downgrade();
            crate::settings_search::results(
                found,
                move |pick, window, cx| {
                    let _ = view.update(cx, |dashboard: &mut Dashboard, cx| {
                        dashboard.go(pick, window, cx)
                    });
                },
                cx,
            )
        };
        let title = tr::admin::title();
        v_flex()
            .id("admin-rail")
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .bg(tokens.surface_sunken)
            .child(
                spoken::heading("admin-title", 1, title)
                    .px_2()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                div()
                    .px_1()
                    .child(crate::settings_search::field(&self.search)),
            )
            .child(
                div()
                    .id("admin-rail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.rail_scroll)
                    .child(shown),
            )
            .into_any_element()
    }

    /// The tab open, in a column that scrolls up and down.
    pub fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let held = held(&self.sync);
        let body = if !offers_dashboard(&held) {
            parts::note("admin-not-allowed", tr::admin::not_allowed(), cx)
        } else if let Some(tab) = tab_shown(&held, self.asked) {
            self.view(tab, window, cx).into_any_element()
        } else {
            self.shown = None;
            div().into_any_element()
        };
        div()
            .id("admin-content")
            .test_support()
            .role(Role::ScrollView)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.content_scroll)
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    .mx_auto()
                    .gap_4()
                    .px_6()
                    .py_6()
                    .child(body),
            )
            .into_any_element()
    }
}
