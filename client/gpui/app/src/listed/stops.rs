//! The keyboard's way through a list of messages out of their channels (a channel's pins, saved
//! messages, the activity feed), as through a channel's own: the list is one stop of the Tab key,
//! at the row focus was last in, Up, Down, Home, and End move among its rows, Up and Down from the
//! controls in them too, and what is in a row is a stop only while focus is in it, so Tab goes from
//! a row into its controls and past the last of them out of the list.

use crate::home::rows::{RowKey, Within, row_key};
use crate::theme::ActiveTokens as _;
use gpui_kit::*;
use std::collections::HashMap;

/// The focus of a list's rows, each known by the key its view gives it. The view asks each row's
/// focus as it draws it ([`RowStops::focus_of`]), then says which it drew ([`RowStops::drew`]),
/// and has what holds them take their keys ([`RowStops::moves`]). Which row is the stop is decided
/// as a frame is drawn, from where focus is, and holds from the frame after it.
pub struct RowStops {
    handles: HashMap<SharedString, FocusHandle>,
    /// The rows as last drawn, in their order.
    order: Vec<SharedString>,
    /// The row Tab comes to: the one focus is in, or was last in; the first drawn until then.
    stop: Option<SharedString>,
    /// The row focus was in as it left the list, and the one that took its place.
    left: Option<(FocusHandle, Option<SharedString>)>,
    /// What says the list holds nothing, where the focus of a last row that left goes.
    nothing: FocusHandle,
    _focus_lost: Subscription,
}

impl RowStops {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        RowStops {
            handles: HashMap::new(),
            order: Vec::new(),
            stop: None,
            left: None,
            nothing: cx.focus_handle().tab_stop(true),
            _focus_lost: cx.on_focus_lost(window, Self::focus_lost),
        }
    }

    /// The focus of `row`, as its frame tracks it: a stop of Tab where it is the list's.
    pub fn focus_of(&mut self, row: &SharedString, cx: &App) -> FocusHandle {
        let stop = self.stop.as_ref() == Some(row);
        let handle = self
            .handles
            .entry(row.clone())
            .or_insert_with(|| cx.focus_handle());
        handle.clone().tab_stop(stop)
    }

    /// Takes the rows just drawn, in their order, and draws the view again when the row Tab comes
    /// to changed. Where the row it was left the list, it is the first that stayed of those after
    /// it, or else the last before it, and focus goes there if it was in that row.
    pub fn drew(&mut self, rows: Vec<SharedString>, window: &mut Window, cx: &mut App) {
        let was = self.stop.clone();
        self.stop = self.focused(window, cx).or(self.stop.take());
        if let Some(stop) = self.stop.clone().filter(|stop| !rows.contains(stop)) {
            let at = self.order.iter().position(|row| *row == stop).unwrap_or(0);
            let (before, after) = self.order.split_at(at);
            let mut near = after.iter().chain(before.iter().rev());
            let next = near.find(|row| rows.contains(row)).cloned();
            if let Some(left) = self.handles.get(&stop) {
                self.left = Some((left.clone(), next.clone()));
            }
            self.stop = next;
        }
        self.stop = self.stop.take().or_else(|| rows.first().cloned());
        self.handles
            .retain(|row, _| rows.contains(row) || Some(row) == self.stop.as_ref());
        self.order = rows;
        if self.stop != was {
            // A view notified as it draws is not drawn again for it.
            let view = window.current_view();
            window.defer(cx, move |_, cx| cx.notify(view));
        }
    }

    /// The focus of what says the list holds nothing, a stop of Tab.
    pub fn nothing(&self) -> &FocusHandle {
        &self.nothing
    }

    fn focused(&self, window: &Window, cx: &App) -> Option<SharedString> {
        let mut rows = self.order.iter();
        rows.find(|row| {
            self.handles
                .get(*row)
                .is_some_and(|handle| handle.contains_focused(window, cx))
        })
        .cloned()
    }

    fn focus_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let elsewhere = window
            .focused(cx)
            .is_some_and(|focus| focus.is_rendered(window));
        if elsewhere || !window.focus_lost_with_its_element() || !window.last_input_was_keyboard() {
            return;
        }
        // Something in a row that went from it, as a spoiler revealed, leaves focus on the row.
        let kept = window.focus_lost_restore_target(cx).filter(|kept| {
            let mut rows = self.handles.values();
            rows.any(|row| row.contains(kept, window))
        });
        let left = self
            .left
            .take_if(|(left, _)| kept.is_none() && window.focus_lost_from(left));
        let focus = match (kept, left) {
            (Some(kept), _) => kept,
            (None, Some((_, Some(next)))) => match self.handles.get(&next) {
                Some(next) => next.clone(),
                None => return,
            },
            (None, Some((_, None))) => self.nothing.clone(),
            (None, None) => return,
        };
        window.focus(&focus, cx);
        // Nothing is drawn again for focus moved as it is lost.
        window.defer(cx, |window, _| window.refresh());
    }

    /// Has `list`, which holds the rows, move focus among them by the keys.
    pub fn moves<E: InteractiveElement>(stops: &Entity<Self>, list: E) -> E {
        let stops = stops.clone();
        list.on_key_down(move |event, window, cx| {
            if stops.update(cx, |stops, cx| stops.key_down(event, window, cx)) {
                cx.stop_propagation();
            }
        })
    }

    /// Moves focus as `event`, pressed in the list, asks: whether it asked that. Home and End
    /// are a row's own, which a control in it may want for itself; Up and Down are the list's from
    /// anywhere in a row.
    fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(at) = self
            .focused(window, cx)
            .and_then(|row| self.order.iter().position(|held| *held == row))
        else {
            return false;
        };
        let within = match self.handles[&self.order[at]].is_focused(window) {
            true => Within::Row,
            false => Within::Control,
        };
        let Some(RowKey::Focus(to)) =
            row_key(&event.keystroke, at, self.order.len(), false, within)
        else {
            return false;
        };
        self.handles[&self.order[to]].focus(window, cx);
        cx.notify();
        true
    }
}

/// Makes `row` the list's row whose focus is `focus` ([`RowStops::focus_of`]), shaded while focus
/// is on it, its controls stops of Tab only while focus is in it. Such a row is an article, as a
/// channel's messages are, which a screen reader says by its name alone, not by all it holds;
/// [`item`] sets it in its list.
pub fn stop_at<E: InteractiveElement + Styled>(row: E, focus: &FocusHandle, cx: &App) -> E {
    let shaded = cx.tokens().surface_hover;
    row.track_focus(focus)
        .tab_stops_while_focused(focus)
        .focus_visible(move |row| row.bg(shaded))
}

/// `row`, an article ([`stop_at`]), as an item of its list, `id` naming the item.
pub fn item(id: SharedString, row: impl IntoElement) -> AnyElement {
    div()
        .id(id)
        .role(Role::ListItem)
        .child(row)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{RowStops, stop_at};
    use crate::theme::{self, Choices};
    use gpui_kit::component::Root;
    use gpui_kit::{
        AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
        ParentElement as _, Render, SharedString, Styled as _, TestAppContext, VisualTestContext,
        Window, WindowAppearance, div, px,
    };
    use std::collections::HashMap;

    /// A list of rows, each with two controls, between a stop before it and one after it.
    struct Listing {
        /// Made as the list is first drawn, in its window.
        stops: Option<Entity<RowStops>>,
        rows: Vec<SharedString>,
        before: FocusHandle,
        after: FocusHandle,
        controls: HashMap<SharedString, [FocusHandle; 2]>,
    }

    impl Render for Listing {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let stops = self
                .stops
                .get_or_insert_with(|| cx.new(|cx| RowStops::new(window, cx)))
                .clone();
            let mut drawn = Vec::new();
            for row in &self.rows {
                let focus = stops.update(cx, |stops, cx| stops.focus_of(row, cx));
                let [go, act] = self
                    .controls
                    .entry(row.clone())
                    .or_insert_with(|| {
                        [
                            cx.focus_handle().tab_stop(true),
                            cx.focus_handle().tab_stop(true),
                        ]
                    })
                    .clone();
                drawn.push(
                    stop_at(div().id(row.clone()), &focus, cx)
                        .h(px(20.))
                        .child(div().id("go").track_focus(&go).size(px(10.)))
                        .child(div().id("act").track_focus(&act).size(px(10.))),
                );
            }
            stops.update(cx, |stops, cx| stops.drew(self.rows.clone(), window, cx));
            let nothing = self.rows.is_empty().then(|| {
                div()
                    .id("nothing")
                    .track_focus(stops.read(cx).nothing())
                    .size(px(10.))
            });
            div()
                .child(div().id("before").track_focus(&self.before).size(px(10.)))
                .child(
                    RowStops::moves(&stops, div().id("list"))
                        .children(drawn)
                        .children(nothing),
                )
                .child(div().id("after").track_focus(&self.after).size(px(10.)))
        }
    }

    fn listing(cx: &mut TestAppContext) -> (Entity<Listing>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::apply(Choices::default(), WindowAppearance::Light, cx);
        });
        let listing = cx.new(|cx| Listing {
            stops: None,
            rows: ["a", "b", "c"].map(SharedString::from).to_vec(),
            before: cx.focus_handle().tab_stop(true),
            after: cx.focus_handle().tab_stop(true),
            controls: HashMap::new(),
        });
        let shown = listing.clone();
        // The Root binds Tab, as the app's windows do.
        let (_, cx) = cx.add_window_view(|window, cx| Root::new(shown, window, cx));
        cx.run_until_parked();
        (listing, cx)
    }

    /// What has focus: a row, one of a row's controls (`a.go`, `a.act`), or what is beside the
    /// list.
    fn focused(listing: &Entity<Listing>, cx: &mut VisualTestContext) -> String {
        cx.update(|window, cx| {
            let listing = listing.read(cx);
            let stops = listing.stops.as_ref().expect("drawn").read(cx);
            let mut held = vec![
                ("before".to_owned(), listing.before.clone()),
                ("after".to_owned(), listing.after.clone()),
                ("nothing".to_owned(), stops.nothing().clone()),
            ];
            for (row, handle) in &stops.handles {
                held.push((row.to_string(), handle.clone()));
            }
            for (row, [go, act]) in &listing.controls {
                held.push((format!("{row}.go"), go.clone()));
                held.push((format!("{row}.act"), act.clone()));
            }
            held.into_iter()
                .find(|(_, handle)| handle.is_focused(window))
                .map_or_else(|| "none".to_owned(), |(name, _)| name)
        })
    }

    fn press(keys: &str, listing: &Entity<Listing>, cx: &mut VisualTestContext) -> String {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        focused(listing, cx)
    }

    #[gpui_kit::test]
    fn tab_comes_to_one_row_then_its_controls_then_leaves_the_list(cx: &mut TestAppContext) {
        let (listing, cx) = listing(cx);
        let before = listing.read_with(cx, |listing, _| listing.before.clone());
        cx.update(|window, cx| before.focus(window, cx));
        assert_eq!(press("tab", &listing, cx), "a");
        assert_eq!(press("tab", &listing, cx), "a.go");
        assert_eq!(press("tab", &listing, cx), "a.act");
        assert_eq!(press("tab", &listing, cx), "after");
        assert_eq!(press("shift-tab", &listing, cx), "a");
        assert_eq!(press("shift-tab", &listing, cx), "before");
    }

    #[gpui_kit::test]
    fn up_and_down_move_among_the_rows_from_their_controls_too(cx: &mut TestAppContext) {
        let (listing, cx) = listing(cx);
        let before = listing.read_with(cx, |listing, _| listing.before.clone());
        cx.update(|window, cx| before.focus(window, cx));
        assert_eq!(press("tab", &listing, cx), "a");
        assert_eq!(press("down", &listing, cx), "b");
        assert_eq!(press("tab", &listing, cx), "b.go");
        assert_eq!(press("down", &listing, cx), "c");
        assert_eq!(press("down", &listing, cx), "c");
        assert_eq!(press("home", &listing, cx), "a");
        assert_eq!(press("end", &listing, cx), "c");
        assert_eq!(press("shift-tab", &listing, cx), "before");
        // Back into the list at the row focus was last in.
        assert_eq!(press("tab", &listing, cx), "c");
        assert_eq!(press("tab tab tab", &listing, cx), "after");
        assert_eq!(press("shift-tab", &listing, cx), "c");
    }

    #[gpui_kit::test]
    fn a_row_that_leaves_with_focus_hands_it_to_the_next(cx: &mut TestAppContext) {
        let (listing, cx) = listing(cx);
        let before = listing.read_with(cx, |listing, _| listing.before.clone());
        cx.update(|window, cx| before.focus(window, cx));
        assert_eq!(press("tab down tab", &listing, cx), "b.go");
        let keep = |rows: &[&str], cx: &mut VisualTestContext| {
            listing.update(cx, |listing, cx| {
                listing.rows = rows.iter().copied().map(SharedString::from).collect();
                cx.notify();
            });
            cx.run_until_parked();
            focused(&listing, cx)
        };
        assert_eq!(keep(&["a", "c"], cx), "c");
        assert_eq!(keep(&["a"], cx), "a");
        assert_eq!(keep(&[], cx), "nothing");
    }
}
