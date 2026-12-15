//! Moving through a list's rows from the keyboard, as a grid list does in the TypeScript client:
//! the list is one stop of the Tab key, at the row focused last or the row selected, and the
//! arrow keys, Home, and End move among its rows. Alt with an arrow moves the row itself, where
//! the list lets the reader arrange it, and the Menu key opens the row's menu, where it has one,
//! as Shift+F10 does (`context-menus.md`).

use aspen_client_core::reorder::Step;
use gpui_kit::*;
use std::collections::HashMap;

/// What a key pressed on a row of a list asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKey {
    /// Focus the row at this index.
    Focus(usize),
    /// Move the focused row one place.
    Move(Step),
    /// Open the focused row's menu.
    Menu,
}

/// What `keystroke` asks of the row at `at` among `count` rows; `None` for a key the list leaves
/// to others.
pub fn row_key(keystroke: &Keystroke, at: usize, count: usize) -> Option<RowKey> {
    let modifiers = &keystroke.modifiers;
    if modifiers.control || modifiers.platform || modifiers.shift || count == 0 {
        return None;
    }
    let last = count - 1;
    match (keystroke.key.as_str(), modifiers.alt) {
        ("up", true) => Some(RowKey::Move(Step::Up)),
        ("down", true) => Some(RowKey::Move(Step::Down)),
        ("up", false) => Some(RowKey::Focus(at.saturating_sub(1))),
        ("down", false) => Some(RowKey::Focus((at + 1).min(last))),
        ("home", false) => Some(RowKey::Focus(0)),
        ("end", false) => Some(RowKey::Focus(last)),
        ("menu", false) => Some(RowKey::Menu),
        _ => None,
    }
}

/// The focus handles of a list's rows, by each row's key.
#[derive(Default)]
pub struct Rows {
    handles: HashMap<String, FocusHandle>,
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

    /// The key of the row focused, if a row of the list is.
    pub fn focused(&self, window: &Window) -> Option<String> {
        self.handles
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(key, _)| key.clone())
    }

    pub fn focus(&self, key: &str, window: &mut Window, cx: &mut App) {
        if let Some(handle) = self.handles.get(key) {
            handle.focus(window, cx);
        }
    }

    /// The row the Tab key stops at among `keys`: the one focused, else `selected` when it is
    /// drawn, else the first.
    pub fn stop<'a>(
        &self,
        keys: &'a [String],
        selected: Option<&str>,
        window: &Window,
    ) -> Option<&'a str> {
        let focused = self.focused(window);
        keys.iter()
            .find(|key| Some(key.as_str()) == focused.as_deref())
            .or_else(|| keys.iter().find(|key| Some(key.as_str()) == selected))
            .or_else(|| keys.first())
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::{RowKey, row_key};
    use aspen_client_core::reorder::Step;
    use gpui_kit::Keystroke;

    fn key(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    #[test]
    fn arrows_move_focus_within_the_list_and_alt_moves_the_row() {
        assert_eq!(row_key(&key("down"), 0, 3), Some(RowKey::Focus(1)));
        assert_eq!(row_key(&key("down"), 2, 3), Some(RowKey::Focus(2)));
        assert_eq!(row_key(&key("up"), 0, 3), Some(RowKey::Focus(0)));
        assert_eq!(row_key(&key("end"), 0, 3), Some(RowKey::Focus(2)));
        assert_eq!(row_key(&key("home"), 2, 3), Some(RowKey::Focus(0)));
        assert_eq!(row_key(&key("alt-up"), 1, 3), Some(RowKey::Move(Step::Up)));
        assert_eq!(
            row_key(&key("alt-down"), 1, 3),
            Some(RowKey::Move(Step::Down))
        );
        assert_eq!(row_key(&key("menu"), 1, 3), Some(RowKey::Menu));
        assert_eq!(row_key(&key("alt-menu"), 1, 3), None);
        assert_eq!(row_key(&key("shift-down"), 1, 3), None);
        assert_eq!(row_key(&key("left"), 1, 3), None);
        assert_eq!(row_key(&key("down"), 0, 0), None);
    }
}
