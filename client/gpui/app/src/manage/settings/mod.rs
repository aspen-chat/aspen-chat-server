//! A community's settings (`CommunitySettingsDialog.tsx`): its tabs, those the caller's access
//! opens ([`community_tabs_for`]), each drawn by a view made the first time it is shown. Every
//! member can open it; each tab offers only what they may do.

mod layout;
mod members;
mod overview;
mod roles;

use aspen_client_core::community_settings::{CommunityTab, community_tabs_for};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::v_flex;
use gpui_kit::*;
use std::collections::HashMap;

fn tab_name(tab: CommunityTab) -> String {
    match tab {
        CommunityTab::Overview => tr::community_settings::overview_tab(),
        CommunityTab::Layout => tr::channel_layout::tab(),
        CommunityTab::Roles => tr::community_settings::roles_tab(),
        CommunityTab::Members => tr::community_settings::members_tab(),
        CommunityTab::Emoji => tr::community_settings::emoji_tab(),
        CommunityTab::Plugins => tr::plugins::tab(),
    }
}

/// The tabs this client draws: a community's emoji and plugins are not managed here yet.
fn drawn(tab: CommunityTab) -> bool {
    match tab {
        CommunityTab::Overview
        | CommunityTab::Layout
        | CommunityTab::Roles
        | CommunityTab::Members => true,
        CommunityTab::Emoji | CommunityTab::Plugins => false,
    }
}

pub struct CommunitySettings {
    sync: Sync,
    io: Io,
    community: CommunityId,
    tab: CommunityTab,
    views: HashMap<CommunityTab, AnyView>,
    /// The tabs that hold what is typed until it is saved, once made, for the guard to ask.
    overview: Option<Entity<overview::Overview>>,
    roles: Option<Entity<roles::Roles>>,
}

/// What the Overview's name and the Roles editor hold unsaved, as the TypeScript client's
/// `useUnsavedChanges` in each tab reports it.
impl crate::unsaved::Unsaved for CommunitySettings {
    fn unsaved(&self, cx: &App) -> bool {
        self.overview
            .as_ref()
            .is_some_and(|overview| overview.read(cx).unsaved(cx))
            || self
                .roles
                .as_ref()
                .is_some_and(|roles| roles.read(cx).unsaved(cx))
    }
}

impl CommunitySettings {
    fn view(
        &mut self,
        tab: CommunityTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyView> {
        if let Some(view) = self.views.get(&tab) {
            return Some(view.clone());
        }
        let (sync, community) = (self.sync.clone(), self.community);
        let view: AnyView = match tab {
            CommunityTab::Overview => {
                let overview = cx.new(|cx| overview::Overview::new(sync, community, window, cx));
                self.overview = Some(overview.clone());
                overview.into()
            }
            CommunityTab::Layout => cx.new(|_| layout::Layout::new(sync, community)).into(),
            CommunityTab::Roles => {
                let roles = cx.new(|cx| roles::Roles::new(sync, community, window, cx));
                self.roles = Some(roles.clone());
                roles.into()
            }
            CommunityTab::Members => cx
                .new(|cx| members::Members::new(sync, self.io.clone(), community, window, cx))
                .into(),
            CommunityTab::Emoji | CommunityTab::Plugins => return None,
        };
        self.views.insert(tab, view.clone());
        Some(view)
    }
}

impl Render for CommunitySettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs: Vec<CommunityTab> =
            community_tabs_for(self.sync.store().access(self.community).as_ref())
                .into_iter()
                .filter(|tab| drawn(*tab))
                .collect();
        // A tab whose access was taken away while it was open gives way to the first.
        if !tabs.contains(&self.tab) {
            self.tab = CommunityTab::Overview;
        }
        let selected = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let shown = self.view(self.tab, window, cx);
        let picks = tabs.clone();
        v_flex()
            .gap_4()
            .child(
                TabBar::new("community-settings-tabs")
                    .underline()
                    .children(tabs.iter().map(|tab| Tab::new().label(tab_name(*tab))))
                    .selected_index(selected)
                    .on_click(cx.listener(move |settings, at: &usize, _, cx| {
                        if let Some(tab) = picks.get(*at) {
                            settings.tab = *tab;
                            cx.notify();
                        }
                    })),
            )
            .child(
                div()
                    .id("community-settings-panel")
                    .role(Role::TabPanel)
                    .aria_label(tab_name(self.tab))
                    .max_h(rems(34.))
                    .overflow_y_scroll()
                    .children(shown)
                    .test_support(),
            )
    }
}

/// Opens `community`'s settings on its first tab.
pub fn open_settings(
    sync: &Sync,
    io: &Io,
    community: CommunityId,
    window: &mut Window,
    cx: &mut App,
) {
    let settings = cx.new(|_| CommunitySettings {
        sync: sync.clone(),
        io: io.clone(),
        community,
        tab: CommunityTab::Overview,
        views: HashMap::new(),
        overview: None,
        roles: None,
    });
    let sync = sync.clone();
    // Titled as the community is named now, which a rename in the dialog changes.
    let guarded = settings.clone();
    crate::unsaved::open(&guarded, window, cx, move |dialog, _, _| {
        let name = sync
            .store()
            .community(community)
            .map(|community| community.name.clone())
            .unwrap_or_default();
        dialog
            .title(tr::community_settings::heading(name))
            .w(px(720.))
            .child(settings.clone())
    });
}
