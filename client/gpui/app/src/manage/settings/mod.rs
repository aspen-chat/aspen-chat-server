//! A community's settings (`CommunitySettingsDialog.tsx`): its tabs, those the caller's access
//! opens ([`community_tabs_for`]), each drawn by a view made the first time it is shown, and the
//! settings search over them (`settings_search::index::COMMUNITY_SETTINGS`). Every member can
//! open it; each tab offers only what they may do.

mod emoji;
mod layout;
mod members;
mod overview;
mod plugins;
mod roles;

use crate::dialogs::{Enter, InLargeDialog as _, LargeDialog as _, PlanesDialog as _, PlanesFrame};
use crate::settings_search::index::{COMMUNITY_SETTINGS, CommunityContext};
use crate::settings_search::{Reveal, Setting, Surface, anchor};
use aspen_client_core::community_settings::{CommunityTab, community_tabs_for};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::v_flex;
use gpui_kit::*;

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

/// What the settings search goes to for a whole tab: its panel.
fn tab_setting(tab: CommunityTab) -> Setting {
    match tab {
        CommunityTab::Overview => Setting::CommunityTabOverview,
        CommunityTab::Layout => Setting::CommunityTabLayout,
        CommunityTab::Roles => Setting::CommunityTabRoles,
        CommunityTab::Members => Setting::CommunityTabMembers,
        CommunityTab::Plugins => Setting::CommunityTabPlugins,
        CommunityTab::Emoji => Setting::CommunityTabEmoji,
    }
}

pub struct CommunitySettings {
    sync: Sync,
    io: Io,
    community: CommunityId,
    tab: CommunityTab,
    /// The tab shown, made as it is shown and dropped, with what its form held, when another is,
    /// as the TypeScript client's tabs unmount the panels not shown: a form put away withdraws
    /// from the guard (`useUnsavedChanges`) and opens afresh from the record.
    shown: Option<ShownTab>,
    search: Entity<InputState>,
    /// The panel's scroller, which a setting the search picked is scrolled to the middle of.
    scroll: ScrollHandle,
    surface: Surface,
    _searching: Subscription,
}

/// Whether a tab's form holds what is typed and not saved.
type UnsavedForm = Box<dyn Fn(&App) -> bool>;

struct ShownTab {
    tab: CommunityTab,
    view: AnyView,
    /// `None` for a tab with no form.
    unsaved: Option<UnsavedForm>,
}

/// What the shown tab's form holds unsaved (the Overview's name, the Roles editor, an emoji's
/// rename, the plugins' settings), as the TypeScript client's `useUnsavedChanges` in each tab
/// reports it.
impl crate::unsaved::Unsaved for CommunitySettings {
    fn unsaved(&self, cx: &App) -> bool {
        self.shown
            .as_ref()
            .and_then(|shown| shown.unsaved.as_ref())
            .is_some_and(|unsaved| unsaved(cx))
    }
}

/// `form`'s view, and whether it holds what is unsaved, as `unsaved` says of it.
fn with_form<F: Render>(
    form: Entity<F>,
    unsaved: fn(&F, &App) -> bool,
) -> (AnyView, Option<UnsavedForm>) {
    let asked = form.clone();
    (
        form.into(),
        Some(Box::new(move |cx: &App| unsaved(asked.read(cx), cx))),
    )
}

impl CommunitySettings {
    /// Takes the reader to `setting`, which the search picked on `tab`: empties the field, which
    /// brings the tabs back, opens the tab, and reveals the setting once it is drawn.
    fn go(
        &mut self,
        setting: Setting,
        tab: Option<CommunityTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        if let Some(tab) = tab {
            self.tab = tab;
        }
        Reveal::go(setting, self.scroll.clone(), &self.surface, window, cx);
    }

    /// `tab`'s view, made now where another tab was shown, which is dropped.
    fn view(&mut self, tab: CommunityTab, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        if let Some(shown) = self.shown.as_ref().filter(|shown| shown.tab == tab) {
            return shown.view.clone();
        }
        let (sync, io, community) = (self.sync.clone(), self.io.clone(), self.community);
        let (view, unsaved) = match tab {
            CommunityTab::Overview => with_form(
                cx.new(|cx| overview::Overview::new(sync, io, community, window, cx)),
                overview::Overview::unsaved,
            ),
            CommunityTab::Layout => (
                cx.new(|_| layout::Layout::new(sync, community)).into(),
                None,
            ),
            CommunityTab::Roles => with_form(
                cx.new(|cx| roles::Roles::new(sync, community, window, cx)),
                roles::Roles::unsaved,
            ),
            CommunityTab::Members => (
                cx.new(|cx| members::Members::new(sync, io, community, window, cx))
                    .into(),
                None,
            ),
            CommunityTab::Plugins => with_form(
                cx.new(|_| plugins::Plugins::new(sync, community)),
                <plugins::Plugins as crate::unsaved::Unsaved>::unsaved,
            ),
            CommunityTab::Emoji => with_form(
                cx.new(|cx| emoji::Emoji::new(sync, io, community, window, cx)),
                emoji::Emoji::unsaved,
            ),
        };
        self.shown = Some(ShownTab {
            tab,
            view: view.clone(),
            unsaved,
        });
        view
    }
}

impl Render for CommunitySettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = community_tabs_for(self.sync.store().access(self.community).as_ref());
        let query = self.search.read(cx).value().to_string();
        if !query.trim().is_empty() {
            let context = CommunityContext::of(&self.sync.store(), self.community);
            let found = crate::settings_search::find(COMMUNITY_SETTINGS, &query, &context);
            let view = cx.entity().downgrade();
            let results = crate::settings_search::results(
                found,
                move |pick, window, cx| {
                    let _ = view.update(cx, |settings: &mut CommunitySettings, cx| {
                        settings.go(pick.setting, pick.tab, window, cx)
                    });
                },
                window,
                cx,
            );
            return v_flex()
                .fills_large()
                .gap_4()
                .child(crate::settings_search::field(&self.search))
                .child(
                    div()
                        .id("community-settings-panel")
                        .role(Role::ScrollView)
                        .scrolls_in_large(rems(34.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(results)
                        .test_support(),
                );
        }
        // A tab whose access was taken away while it was open gives way to the first.
        if !tabs.contains(&self.tab) {
            self.tab = CommunityTab::Overview;
        }
        let selected = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let shown = self.view(self.tab, window, cx);
        let shown = anchor(tab_setting(self.tab), shown, cx);
        let picks = tabs.clone();
        v_flex()
            .fills_large()
            .gap_4()
            .child(crate::settings_search::field(&self.search))
            .child(
                TabBar::new("community-settings-tabs")
                    .pill()
                    .wraps()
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
                    .scrolls_in_large(rems(34.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(shown)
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
    Reveal::install(cx);
    let settings = cx.new(|cx| {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr::setting_search::placeholder()));
        let searching = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        CommunitySettings {
            sync: sync.clone(),
            io: io.clone(),
            community,
            tab: CommunityTab::Overview,
            shown: None,
            search,
            scroll: ScrollHandle::new(),
            surface: Surface::default(),
            _searching: searching,
        }
    });
    let sync = sync.clone();
    // Titled as the community is named now, which a rename in the dialog changes.
    let guarded = settings.clone();
    // Each tab's fields save on Enter: the Overview's name, the Roles editor's, and the Emoji
    // tab's name and renames.
    let enter = Enter::InFields;
    crate::unsaved::open(&guarded, enter, window, cx, move |dialog, window, cx| {
        let name = sync
            .store()
            .community(community)
            .map(|community| community.name.clone())
            .unwrap_or_default();
        // The Roles tab is wider, for the permission checklist's columns, as the TypeScript
        // client's `columnPlanesModalClass` is (72rem against 48rem), within the window.
        let frame = match settings.read(cx).tab {
            CommunityTab::Roles => PlanesFrame::Columns,
            CommunityTab::Overview
            | CommunityTab::Layout
            | CommunityTab::Members
            | CommunityTab::Emoji
            | CommunityTab::Plugins => PlanesFrame::Wide,
        };
        let wanted = frame.width(window);
        let room = window.viewport_size().width - window.rem_size() * 4.;
        dialog
            .title(tr::community_settings::heading(name))
            .w(wanted.min(room))
            .holds_planes(cx)
            .large_around({
                let settings = settings.clone();
                move || settings.clone().into_any_element()
            })
    });
}
