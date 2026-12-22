//! Moving through a list's rows from the keyboard, as through a channel's messages: the list is
//! one stop of the Tab key, at the row focus is in or was last in, else the row selected, and the
//! arrow keys, Home, and End move among its rows. What is in a row is a stop of Tab only while
//! focus is in the row (the `gpui` fork's `tab_stops_while_focused`), so Tab goes from a row into
//! its controls and past the last of them out of the list, and Up and Down move to the row before
//! or after from a control too ([`row_key`]). Alt with an arrow moves the row itself, where the
//! list lets the reader arrange it, and so do the arrows alone while its drag handle has picked it
//! up (`Rows::pick_up`). The Menu key and Shift+F10 open a row's menu wherever focus is
//! (`named_menu::bind_menu_key`).

use crate::announce::announce;
use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::reorder::Step;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

/// What a key pressed on a row of a list asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKey {
    /// Focus the row at this index.
    Focus(usize),
    /// Move the focused row one place.
    Move(Step),
    /// Put down the row picked up.
    PutDown,
}

/// Where focus is in a row of a list, which decides what a key pressed there asks of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Within {
    /// On the row itself.
    Row,
    /// On a control in the row, which keeps every key but plain Up and Down for itself.
    Control,
}

/// What `keystroke`, pressed `within` the row at `at` among `count` rows, asks of it, `carrying`
/// when that row is picked up; `None` for a key the list leaves to others. From a control in the
/// row only plain Up and Down are the list's, which move to the row before or after.
pub fn row_key(
    keystroke: &Keystroke,
    at: usize,
    count: usize,
    carrying: bool,
    within: Within,
) -> Option<RowKey> {
    let modifiers = &keystroke.modifiers;
    if modifiers.control || modifiers.platform || modifiers.shift || count == 0 {
        return None;
    }
    if within == Within::Control
        && (modifiers.alt || !matches!(keystroke.key.as_str(), "up" | "down"))
    {
        return None;
    }
    if carrying && !modifiers.alt {
        return match keystroke.key.as_str() {
            "up" => Some(RowKey::Move(Step::Up)),
            "down" => Some(RowKey::Move(Step::Down)),
            "enter" | "space" | "escape" => Some(RowKey::PutDown),
            _ => None,
        };
    }
    let last = count - 1;
    match (keystroke.key.as_str(), modifiers.alt) {
        ("up", true) => Some(RowKey::Move(Step::Up)),
        ("down", true) => Some(RowKey::Move(Step::Down)),
        ("up", false) => Some(RowKey::Focus(at.saturating_sub(1))),
        ("down", false) => Some(RowKey::Focus((at + 1).min(last))),
        ("home", false) => Some(RowKey::Focus(0)),
        ("end", false) => Some(RowKey::Focus(last)),
        _ => None,
    }
}

/// The focus handles of a list's rows, by each row's key.
#[derive(Default)]
pub struct Rows {
    handles: HashMap<String, FocusHandle>,
    /// The key and name of the row its drag handle picked up, which the arrows move while it
    /// keeps focus; it is put down by a key (`RowKey::PutDown`) or when focus leaves it.
    carried: Option<(String, SharedString)>,
    /// The key of the row focus was last in.
    last: Option<String>,
}

impl Rows {
    /// The handle of the row keyed `key`, made the list's one Tab stop when `stop`.
    pub fn handle(&mut self, key: &str, stop: bool, cx: &mut App) -> FocusHandle {
        self.handles
            .entry(key.to_owned())
            .or_insert_with(|| cx.focus_handle())
            .clone()
            .tab_stop(stop)
    }

    /// Forgets the rows no longer drawn.
    pub fn retain(&mut self, keys: &[String]) {
        self.handles.retain(|key, _| keys.contains(key));
    }

    /// The row among `keys` focus is in, by its index, and where in it focus is.
    pub fn focus_in<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a str>,
        window: &Window,
        cx: &App,
    ) -> Option<(usize, Within)> {
        keys.into_iter().enumerate().find_map(|(at, key)| {
            let handle = self.handles.get(key)?;
            let within = if handle.is_focused(window) {
                Within::Row
            } else {
                Within::Control
            };
            handle.contains_focused(window, cx).then_some((at, within))
        })
    }

    pub fn focus(&self, key: &str, window: &mut Window, cx: &mut App) {
        if let Some(handle) = self.handles.get(key) {
            handle.focus(window, cx);
        }
    }

    /// Picks up the row keyed `key`, named `name`, as its drag handle does: focuses it, so the
    /// arrows move it, and says so.
    pub fn pick_up(&mut self, key: &str, name: SharedString, window: &mut Window, cx: &mut App) {
        self.focus(key, window, cx);
        announce(tr::carrying::picked_up(&name), cx);
        self.carried = Some((key.to_owned(), name));
    }

    /// Whether the row picked up holds focus, which turns the arrows to moving it.
    pub fn carrying(&self, window: &Window) -> bool {
        self.carried
            .as_ref()
            .and_then(|(key, _)| self.handles.get(key))
            .is_some_and(|handle| handle.is_focused(window))
    }

    /// Says that the row picked up moved a place.
    pub fn moved(&self, step: Step, cx: &mut App) {
        if let Some((_, name)) = &self.carried {
            announce(
                match step {
                    Step::Up => tr::carrying::moved_up(name),
                    Step::Down => tr::carrying::moved_down(name),
                },
                cx,
            );
        }
    }

    /// Puts down the row picked up, and says so.
    pub fn put_down(&mut self, cx: &mut App) {
        if let Some((_, name)) = self.carried.take() {
            announce(tr::carrying::put_down(&name), cx);
        }
    }

    /// The row the Tab key stops at among `keys`: the one focus is in, on the row or on a
    /// control in it, so Shift+Tab from its controls comes back to it; else the row focus was last
    /// in, when it is drawn, so Shift+Tab from past the list comes back to where the reader was;
    /// else `selected` when it is drawn; else the first.
    ///
    /// A row picked up whose focus has gone elsewhere is put down unannounced, so the arrows move
    /// among the rows again when focus comes back to it.
    pub fn stop<'a>(
        &mut self,
        keys: &'a [String],
        selected: Option<&str>,
        window: &Window,
        cx: &App,
    ) -> Option<&'a str> {
        if !self.carrying(window) {
            self.carried = None;
        }
        let within = self
            .focus_in(keys.iter().map(String::as_str), window, cx)
            .map(|(at, _)| &keys[at]);
        if let Some(within) = within {
            self.last = Some(within.clone());
        }
        within
            .or_else(|| keys.iter().find(|key| Some(*key) == self.last.as_ref()))
            .or_else(|| keys.iter().find(|key| Some(key.as_str()) == selected))
            .or_else(|| keys.first())
            .map(String::as_str)
    }
}

/// The handle, named `label` and its dots `side` pixels across, that screen reader users drag a row with, as the TypeScript client's
/// `slot="drag"` button is: pressing it calls `pick_up`, which picks the row up (`Rows::pick_up`).
/// It is no Tab stop, the row being one, and shows while the pointer is over the row's `group`,
/// when there is one, or while `shown`.
pub fn drag_handle(
    id: impl Into<ElementId>,
    label: SharedString,
    side: f32,
    group: Option<SharedString>,
    shown: bool,
    cx: &App,
    pick_up: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::new(id)
        .ghost()
        .around(Icon::DotsSixVertical, side, 2.)
        .text_color(cx.tokens().ink_faint)
        .tooltip(label)
        .tab_stop(false)
        .when(!shown, |button| button.opacity(0.).not_by_touch())
        .when_some(group, |button, group| {
            button.group_hover(group, |style| style.opacity(1.))
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            pick_up(window, cx);
        })
}

#[cfg(test)]
mod tests {
    use super::Within::{Control, Row};
    use super::{RowKey, row_key};
    use aspen_client_core::reorder::Step;
    use gpui_kit::Keystroke;

    fn key(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    #[test]
    fn arrows_move_focus_within_the_list_and_alt_moves_the_row() {
        assert_eq!(
            row_key(&key("down"), 0, 3, false, Row),
            Some(RowKey::Focus(1))
        );
        assert_eq!(
            row_key(&key("down"), 2, 3, false, Row),
            Some(RowKey::Focus(2))
        );
        assert_eq!(
            row_key(&key("up"), 0, 3, false, Row),
            Some(RowKey::Focus(0))
        );
        assert_eq!(
            row_key(&key("end"), 0, 3, false, Row),
            Some(RowKey::Focus(2))
        );
        assert_eq!(
            row_key(&key("home"), 2, 3, false, Row),
            Some(RowKey::Focus(0))
        );
        assert_eq!(
            row_key(&key("alt-up"), 1, 3, false, Row),
            Some(RowKey::Move(Step::Up))
        );
        assert_eq!(
            row_key(&key("alt-down"), 1, 3, false, Row),
            Some(RowKey::Move(Step::Down))
        );
        assert_eq!(row_key(&key("shift-down"), 1, 3, false, Row), None);
        assert_eq!(row_key(&key("left"), 1, 3, false, Row), None);
        assert_eq!(row_key(&key("down"), 0, 0, false, Row), None);
    }

    #[test]
    fn a_row_picked_up_moves_with_the_arrows_until_put_down() {
        assert_eq!(
            row_key(&key("up"), 1, 3, true, Row),
            Some(RowKey::Move(Step::Up))
        );
        assert_eq!(
            row_key(&key("down"), 1, 3, true, Row),
            Some(RowKey::Move(Step::Down))
        );
        assert_eq!(
            row_key(&key("alt-down"), 1, 3, true, Row),
            Some(RowKey::Move(Step::Down))
        );
        for put_down in ["enter", "space", "escape"] {
            assert_eq!(
                row_key(&key(put_down), 1, 3, true, Row),
                Some(RowKey::PutDown)
            );
        }
        assert_eq!(row_key(&key("home"), 1, 3, true, Row), None);
        assert_eq!(row_key(&key("escape"), 1, 3, false, Row), None);
    }

    #[test]
    fn from_a_control_in_a_row_only_up_and_down_are_the_lists() {
        assert_eq!(
            row_key(&key("down"), 1, 3, false, Control),
            Some(RowKey::Focus(2))
        );
        assert_eq!(
            row_key(&key("up"), 1, 3, false, Control),
            Some(RowKey::Focus(0))
        );
        for kept in [
            "home", "end", "alt-up", "alt-down", "left", "enter", "space",
        ] {
            assert_eq!(row_key(&key(kept), 1, 3, false, Control), None, "{kept}");
        }
    }
}
