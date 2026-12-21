//! Settings' sections: which there are, the list they are chosen from, and how the list and the
//! section chosen stand in the dialog.
//!
//! The list is one Tab stop, a list of tabs set downward (`gpui_base::Tabs`): beside the section
//! shown, Up, Down, Home, End, and a letter move through it and show each section as they go, and
//! Tab goes on into the section. So a reader who hears each section's name passes one they have no
//! use for in a word. Only the section shown is built; what a section was in the middle of is held
//! by [`Settings`], which outlives it.
//!
//! A window showing one pane at a time shows the list, then the section picked in it, with a way
//! back, which the platform's back gesture takes before it closes Settings. The arrows there only
//! move, since showing a section takes the list away.

use super::Settings;
use crate::dialogs::InLargeDialog as _;
use crate::icons::Icon;
use crate::layout::{medium_window, touch_only};
use crate::theme::ActiveTokens as _;
use crate::{rail, spoken};
use aspen_client_core::i18n::tr;
use gpui_kit::base::{LogicalStyledExt as _, Tab, Tabs, claims_back};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use strum::VariantArray as _;

/// A section of Settings, in the order they are listed: what most people come for, and what
/// someone using a screen reader does, before what decides how things look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::VariantArray)]
#[strum(serialize_all = "kebab-case")]
pub enum Section {
    Account,
    Notifications,
    Accessibility,
    Audio,
    Appearance,
    Messages,
    Language,
    Privacy,
    Fonts,
    Desktop,
    OtherServers,
    Developer,
}

impl Section {
    pub fn name(self) -> String {
        match self {
            Section::Account => tr::settings::account(),
            Section::Notifications => tr::notifications::settings(),
            Section::Accessibility => tr::settings::accessibility(),
            Section::Audio => tr::settings::audio(),
            Section::Appearance => tr::settings::appearance(),
            Section::Messages => tr::settings::messages(),
            Section::Language => tr::settings::language(),
            Section::Privacy => tr::settings::privacy(),
            Section::Fonts => tr::fonts::heading(),
            Section::Desktop => tr::desktop_background::settings(),
            Section::OtherServers => tr::deployments::other_servers(),
            Section::Developer => tr::settings::developer(),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Section::Account => Icon::UserCircle,
            Section::Notifications => Icon::Bell,
            Section::Accessibility => Icon::PersonArmsSpread,
            Section::Audio => Icon::Headphones,
            Section::Appearance => Icon::CircleHalf,
            Section::Messages => Icon::ChatCircle,
            Section::Language => Icon::Globe,
            Section::Privacy => Icon::LockSimple,
            Section::Fonts => Icon::TextAlignLeft,
            Section::Desktop => Icon::Desktop,
            Section::OtherServers => Icon::HardDrives,
            Section::Developer => Icon::Wrench,
        }
    }

    /// The id of its tab in the list, which the drivers find it by.
    pub fn tab_id(self) -> SharedString {
        SharedString::from(format!("settings-tab-{}", <&'static str>::from(self)))
    }
}

/// The section Settings last showed, which it opens at for as long as the app runs.
struct LastShown(Section);

impl Global for LastShown {}

/// Where Settings opens: the section last shown, or the first.
pub(super) fn opens_at(cx: &App) -> Section {
    cx.try_global::<LastShown>()
        .map_or(Section::VARIANTS[0], |last| last.0)
}

/// How tall the list and the section stand, in rems, whichever section is shown, where the window
/// has the room.
const HEIGHT: f32 = 38.;

/// What the foot takes with the gap over it, in rems: a button's height and `gap_3`.
const FOOT_HEIGHT: f32 = 2.75;

/// How wide the list is beside the section, in rems.
const LIST_WIDTH: f32 = 15.;

impl Settings {
    /// The sections offered here, in the list's order.
    pub(super) fn offered(&self, cx: &App) -> Vec<Section> {
        Section::VARIANTS
            .iter()
            .copied()
            .filter(|section| match section {
                Section::Audio => cfg!(calls),
                Section::Fonts => self.fonts.is_some(),
                Section::Desktop => {
                    let offered = crate::background::offered(cx);
                    offered.hide_on_close || offered.open_at_login
                }
                Section::OtherServers => self.other_servers.read(cx).any(),
                Section::Account
                | Section::Notifications
                | Section::Accessibility
                | Section::Appearance
                | Section::Messages
                | Section::Language
                | Section::Privacy
                | Section::Developer => true,
            })
            .collect()
    }

    /// The section shown: the one chosen, or the first while that one is not offered.
    fn shown(&self, offered: &[Section]) -> Section {
        if offered.contains(&self.section) {
            self.section
        } else {
            offered[0]
        }
    }

    /// The focus of `section`'s tab.
    pub(super) fn focus_of(&self, section: Section) -> &FocusHandle {
        &self.tabs[section as usize]
    }

    /// What stands for `section` in this window: its tab, or on one pane the section itself, whose
    /// list is away.
    pub(super) fn place_in(&self, section: Section, window: &Window) -> &FocusHandle {
        if medium_window(window) {
            self.focus_of(section)
        } else {
            &self.panel
        }
    }

    /// Shows `section` from its top, on one pane in the list's place.
    pub(super) fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section != section {
            self.section = section;
            self.scroll.set_offset(Point::default());
        }
        self.opened = true;
        cx.set_global(LastShown(section));
        cx.notify();
    }

    /// Shows the section whose tab was pressed or, beside the section, moved to. On one pane the
    /// list it was in goes, so focus goes to the section, which says its name.
    fn choose(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.show(section, cx);
        window.focus(self.place_in(section, window), cx);
    }

    /// Back from a section to the list, on one pane, at the section's tab.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = false;
        window.focus(self.focus_of(self.section), cx);
        cx.notify();
    }

    /// Goes to the first section once the one shown is offered no more, as Other servers is once
    /// the last is left. A reader who was in it is taken to the first's tab, which says where they
    /// are; one who was elsewhere is left there.
    pub(super) fn keep_offered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offered = self.offered(cx);
        if offered.contains(&self.section) {
            return;
        }
        let within = self.panel.contains_focused(window, cx)
            || self.focus_of(self.section).is_focused(window);
        self.show(offered[0], cx);
        self.opened = false;
        if within {
            window.focus(self.focus_of(offered[0]), cx);
        }
    }

    /// The list of sections, each a tab that `chosen` marks as the one shown.
    fn list(
        &mut self,
        offered: &[Section],
        chosen: Option<Section>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // In a window too short for them all, the tab the keys move to is brought into view.
        let focused = offered
            .iter()
            .position(|section| self.focus_of(*section).is_focused(window));
        if std::mem::replace(&mut self.list_at, focused) != focused
            && let Some(at) = focused
        {
            self.list_scroll.scroll_to_item(at);
        }
        let tabs: Vec<AnyElement> = offered
            .iter()
            .enumerate()
            .map(|(at, section)| {
                let section = *section;
                let name = section.name();
                let current = chosen == Some(section);
                let tab = Tab::new(section.tab_id())
                    .focus_handle(self.focus_of(section).clone())
                    .accessibility_label(name.clone())
                    .set_position(at + 1, offered.len())
                    .selected(current)
                    .on_click(cx.listener(move |settings, _, window, cx| {
                        settings.choose(section, window, cx)
                    }));
                rail::row(tab, current, cx)
                    .flex_none()
                    .w_full()
                    .justify_flex_start()
                    // A tab's lines are otherwise as close as its letters are tall.
                    .line_height(relative(1.4))
                    .child(rail::icon(section.icon()))
                    .child(div().flex_1().min_w_0().child(name))
                    .into_any_element()
            })
            .collect();
        Tabs::new("settings-sections")
            .axis(Axis::Vertical)
            .activates_on_focus(chosen.is_some())
            .aria_label(tr::settings::title())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_1()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .children(tabs)
            .into_any_element()
    }

    /// The section shown, scrolling beneath its heading.
    fn panel(&self, section: Section, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let content = self.draw(section, window, cx);
        v_flex()
            .id("settings")
            .role(Role::TabPanel)
            .aria_label(section.name())
            .test_support()
            .track_focus(&self.panel)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p_4()
            .gap_3()
            .rounded_lg()
            .bg(cx.tokens().surface_raised)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                spoken::heading("settings-heading", 3, section.name())
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.tokens().ink_muted),
            )
            .child(content)
            .into_any_element()
    }

    /// The list with its search over it and, beside it or in its place, the section shown, over
    /// `foot`. The dialog is as tall whichever section is shown, so the list never moves.
    pub(super) fn lay_out(
        &mut self,
        found: Option<AnyElement>,
        foot: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let beside = medium_window(window);
        if std::mem::replace(&mut self.beside, beside) && !beside {
            // A window narrowed around someone in a section keeps them there.
            self.opened = self.panel.contains_focused(window, cx);
        }
        let offered = self.offered(cx);
        let shown = self.shown(&offered);
        let rem = window.rem_size();
        // Within the window's height less the dialog's margins, its title, and the foot.
        let height = (window.viewport_size().height - px(200.))
            .min(rem * HEIGHT)
            .max(px(240.));
        let column = v_flex().fills_large().gap_3();
        if !beside && self.opened {
            return column.child(
                v_flex()
                    // The foot's room too, so the dialog is as tall as it is around the list.
                    .stands_in_large(height + rem * FOOT_HEIGHT)
                    .gap_2()
                    .child(claims_back({
                        let settings = cx.weak_entity();
                        move |window, cx| {
                            let _ = settings.update(cx, |settings, cx| settings.back(window, cx));
                        }
                    }))
                    .child(
                        h_flex().flex_row_dir(cx).child(
                            Button::new("settings-back")
                                .ghost()
                                .when(!touch_only(), |button| button.small())
                                .icon(Icon::ArrowLeft.along_text().size(px(16.)))
                                .label(tr::settings::back_to_sections())
                                .on_click(
                                    cx.listener(|settings, _, window, cx| {
                                        settings.back(window, cx)
                                    }),
                                ),
                        ),
                    )
                    .child(self.panel(shown, window, cx)),
            );
        }
        let list = match found {
            Some(found) => div()
                .id("settings-found")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(found)
                .into_any_element(),
            None => self.list(&offered, beside.then_some(shown), window, cx),
        };
        let list = v_flex()
            .min_h_0()
            .gap_3()
            .child(crate::settings_search::field(&self.search))
            .child(list);
        let panes = if beside {
            div()
                .flex()
                .flex_row_dir(cx)
                .gap_4()
                .stands_in_large(height)
                .child(list.flex_none().w(rem * LIST_WIDTH))
                .child(self.panel(shown, window, cx))
        } else {
            list.stands_in_large(height)
        };
        column.child(panes).child(foot)
    }
}
