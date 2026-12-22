//! What is the reader's own across the deployments they use (`PersonalPage.tsx`): the activity
//! feed and their saved messages, two pages of one place the rail's first link opens. The
//! sidebar becomes the page's rail ([`Personal::rail`]): the page's heading, links between the
//! two pages, the feed's filters on the activity page, and the user bar at its foot, which the
//! home draws. The page scrolls only downwards: what is wider than the column (a code block)
//! scrolls in itself, and long names in the rail are cut short.
//!
//! The feed and the saved messages are every deployment's the account uses, each drawn and read
//! through its own deployment ([`Abroad`]). The decisions shared with the TypeScript
//! client are made in `aspen_client_core::activity` and `aspen_client_core::search` as that
//! client makes them.

mod feed;
mod saved;

use crate::home::{Source, Sources};
use crate::listed::{Bodies, OnDemand};
use crate::navigate::Navigate;
use crate::spoken::item;
use crate::theme::ActiveTokens as _;
use aspen_client_core::activity::{ACTIVITY_HIDDEN, ActivityTab};
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::deployments::Deployments;
use aspen_client_core::i18n::tr;
use aspen_client_core::route::Destination;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::ChannelId;
use aspen_wire::message_enum::Message;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::composer::Composer;
use crate::icons::Icon;

/// The page shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Activity,
    Saved,
}

impl Page {
    pub fn heading(self) -> String {
        match self {
            Page::Activity => tr::activity::heading(),
            Page::Saved => tr::saved::heading(),
        }
    }

    fn destination(self) -> Destination {
        match self {
            Page::Activity => Destination::Activity,
            Page::Saved => Destination::Saved,
        }
    }
}

/// How the latest page of an entry's channel or thread is being read, for an entry whose window
/// does not reach the latest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Latest {
    Reading,
    Failed,
}

/// What the pages read of another deployment the account uses: how its messages are drawn, and
/// read one by one where a page did not bring them.
struct Abroad {
    sync: Sync,
    bodies: Entity<Bodies>,
    on_demand: OnDemand,
    _bodies: Subscription,
}

/// One deployment's part of a page: its domain (`None` for the home), sync, bodies, and reads on
/// demand.
#[derive(Clone, Copy)]
struct Scope<'a> {
    domain: Option<&'a str>,
    sync: &'a Sync,
    bodies: &'a Entity<Bodies>,
    on_demand: &'a OnDemand,
}

pub struct Personal {
    this: WeakEntity<Personal>,
    sync: Sync,
    /// Every deployment the account uses, the home first.
    sources: Sources,
    /// The other deployments' parts, by domain, kept to those of `sources` ([`Personal::scopes`]).
    abroad: HashMap<String, Abroad>,
    io: Io,
    drafts: Drafts,
    /// The account's other deployments, which the thread entries' boxes' bot commands pick
    /// deployments from.
    deployments: Deployments<Sync>,
    navigate: Navigate,
    page: Page,
    bodies: Entity<Bodies>,
    saved: saved::SavedState,
    feed: feed::FeedState,
    /// Whether the rail's filters are unfolded: at first where the window shows two panes, and
    /// folded away on one, where the rail runs above the feed (`ActivityFilters.tsx`).
    filters_open: bool,
    /// Each thread entry's message box, kept by its deployment's domain and its thread so what
    /// is written stays while the entry moves up the feed.
    composers: HashMap<(Option<String>, ChannelId), Entity<Composer>>,
    /// How each entry's latest page is read, by its deployment's domain and its channel.
    latest: RefCell<HashMap<(Option<String>, ChannelId), Latest>>,
    on_demand: OnDemand,
    scroll: ScrollHandle,
    _bodies: Subscription,
}

impl Personal {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sync: Sync,
        sources: Sources,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
        navigate: Navigate,
        page: Page,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Personal {
        let bodies = cx.new(|cx| Bodies::new(sync.clone(), io.clone(), navigate.clone(), cx));
        let observed = cx.observe(&bodies, |_, _, cx| cx.notify());
        let on_demand = OnDemand::new(sync.clone());
        let mut personal = Personal {
            this: cx.entity().downgrade(),
            sync,
            sources,
            abroad: HashMap::new(),
            io,
            drafts,
            deployments,
            navigate,
            page,
            bodies,
            saved: saved::SavedState::default(),
            feed: feed::FeedState::default(),
            filters_open: crate::layout::medium_window(window),
            composers: HashMap::new(),
            latest: RefCell::default(),
            on_demand,
            scroll: ScrollHandle::new(),
            _bodies: observed,
        };
        personal.follow(cx);
        personal
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.follow(cx);
            cx.notify();
        }
    }

    /// The store changed: the lists follow it.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        self.composers_changed(topics, cx);
        self.follow(cx);
        cx.notify();
    }

    /// A message arrived live through `from`, one of the account's deployments; it joins that
    /// deployment's part of the feed if the tab shown holds it.
    pub fn arrived(&mut self, message: &Message, from: &Sync, cx: &mut Context<Self>) {
        if self.page != Page::Activity {
            return;
        }
        let Some(domain) = self
            .scopes()
            .into_iter()
            .find(|scope| scope.sync.is(from))
            .map(|scope| scope.domain.map(str::to_owned))
        else {
            return;
        };
        let hidden = hidden(&self.sync);
        if self.feed.arrived(message, domain.as_deref(), from, &hidden) {
            cx.notify();
        }
    }

    /// Keeps a part for each other deployment the account uses, and none for one it no longer
    /// does.
    fn follow_sources(&mut self, cx: &mut Context<Self>) {
        let sources = (self.sources)();
        self.abroad.retain(|domain, _| {
            sources
                .iter()
                .any(|source| source.domain.as_deref() == Some(domain.as_str()))
        });
        for Source { domain, sync } in sources {
            let Some(domain) = domain else { continue };
            if self.abroad.contains_key(&domain) {
                continue;
            }
            let (io, navigate) = (self.io.clone(), self.navigate.clone());
            let bodies = cx.new(|cx| Bodies::new(sync.clone(), io, navigate, cx));
            let observed = cx.observe(&bodies, |_, _, cx| cx.notify());
            self.abroad.insert(
                domain,
                Abroad {
                    on_demand: OnDemand::new(sync.clone()),
                    sync,
                    bodies,
                    _bodies: observed,
                },
            );
        }
    }

    /// Every deployment's part, the home first, then the others by domain.
    fn scopes(&self) -> Vec<Scope<'_>> {
        let mut abroad: Vec<(&String, &Abroad)> = self.abroad.iter().collect();
        abroad.sort_by(|a, b| a.0.cmp(b.0));
        std::iter::once(Scope {
            domain: None,
            sync: &self.sync,
            bodies: &self.bodies,
            on_demand: &self.on_demand,
        })
        .chain(abroad.into_iter().map(|(domain, abroad)| Scope {
            domain: Some(domain.as_str()),
            sync: &abroad.sync,
            bodies: &abroad.bodies,
            on_demand: &abroad.on_demand,
        }))
        .collect()
    }

    /// The part of the deployment named `domain`, `None` for the home.
    fn scope(&self, domain: Option<&str>) -> Option<Scope<'_>> {
        self.scopes()
            .into_iter()
            .find(|scope| scope.domain == domain)
    }

    /// Reads what the page shown needs and has not read.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.follow_sources(cx);
        match self.page {
            Page::Saved => self.follow_saved(cx),
            Page::Activity => self.follow_feed(cx),
        }
    }

    /// The rail's links between the two pages, and the feed's filters on the activity page: a
    /// column beside the page, or where `above` it, the links in a row and the whole no taller
    /// than half the window.
    pub fn rail(&self, above: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let link = |page: Page, icon: Icon, label: String, cx: &mut Context<Self>| {
            let current = self.page == page;
            let (navigate, keyed) = (self.navigate.clone(), self.navigate.clone());
            div()
                .id(match page {
                    Page::Activity => "personal-activity",
                    Page::Saved => "personal-saved",
                })
                .test_support()
                .role(Role::Link)
                .aria_label(label.clone())
                .aria_selected(current)
                .tab_index(0)
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .map(|link| {
                    if current {
                        link.bg(tokens.surface)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.accent)
                            .shadow_sm()
                    } else {
                        link.text_color(tokens.ink_muted)
                            .hover(|link| link.bg(tokens.surface_hover).text_color(tokens.ink))
                    }
                })
                .focus_visible(|link| link.border_1().border_color(tokens.accent))
                .on_click(move |_, window, cx| navigate(page.destination(), window, cx))
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        keyed(page.destination(), window, cx);
                        cx.stop_propagation();
                    }
                })
                .child(KitIcon::new(icon).size(px(18.)).flex_none())
                .child(div().min_w_0().truncate().child(label))
        };
        v_flex()
            .id("personal-rail")
            .map(|rail| match above {
                true => rail
                    .flex_none()
                    .max_h(window.viewport_size().height / 2.)
                    .bg(tokens.surface_sunken),
                false => rail.flex_1().min_h_0(),
            })
            .gap_1()
            .p_2()
            .overflow_y_scroll()
            .child(
                div()
                    .id("personal-pages")
                    .role(Role::List)
                    .aria_label(tr::activity::personal())
                    .map(|pages| match above {
                        true => pages.flex_row_dir(cx).flex_wrap(),
                        false => pages.flex().flex_col(),
                    })
                    .gap_0p5()
                    .child(item(
                        0,
                        link(Page::Activity, Icon::Tray, tr::activity::open(), cx),
                    ))
                    .child(item(
                        1,
                        link(Page::Saved, Icon::BookmarksSimple, tr::saved::open(), cx),
                    )),
            )
            .when(self.page == Page::Activity, |rail| {
                rail.child(self.filters(cx))
            })
            .into_any_element()
    }
}

/// The page heading the rail: Activity or Saved messages.
pub fn heading(page: Page, window: &Window, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    div()
        .flex_row_dir(cx)
        .flex_none()
        .min_h(crate::home::head_height(window))
        .items_center()
        .py_2()
        .ps(px(16.), cx)
        .pe(px(24.), cx)
        .border_b_1()
        .border_color(tokens.line)
        .child(
            div()
                .id("personal-heading")
                .role(Role::Heading)
                .aria_level(1)
                .aria_label(page.heading())
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(page.heading()),
        )
        .into_any_element()
}

impl Render for Personal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let column = f32::from(self.scroll.bounds().size.width).clamp(240., 768.) - 64.;
        let content = match self.page {
            Page::Saved => self.saved_page(column, window, cx),
            Page::Activity => self.activity_page(column, window, cx),
        };
        div()
            .id("personal-page")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(768.))
                    .mx_auto()
                    .gap_3()
                    .px_2()
                    .py_4()
                    .child(content),
            )
            .child(self.bodies.clone())
            .children(self.abroad.values().map(|abroad| abroad.bodies.clone()))
    }
}

/// `ActivityTab`'s name on its tab.
fn tab_name(tab: ActivityTab) -> String {
    match tab {
        ActivityTab::Unread => tr::activity::tab_unread(),
        ActivityTab::Mentions => tr::activity::tab_mentions(),
        ActivityTab::Dms => tr::activity::tab_dms(),
        ActivityTab::Threads => tr::activity::tab_threads(),
        ActivityTab::All => tr::activity::tab_all(),
    }
}

/// What the feed leaves out, as this device remembers it.
fn hidden(sync: &Sync) -> HashSet<String> {
    sync.preferences()
        .device(&ACTIVITY_HIDDEN)
        .into_iter()
        .collect()
}
