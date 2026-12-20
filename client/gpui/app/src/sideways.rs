//! A region that scrolls sideways is reached by Tab and scrolled by the arrow keys, Home, and
//! End, so what lies past its edge is read without a pointer, as a browser lets a focused
//! `tabindex="0"` region be scrolled. A pointer's wheel or a touch pad scrolls it along the axis
//! the gesture moves on, as a browser's does: a sideways swipe scrolls it, and a swipe or a
//! wheel's turn up or down scrolls what holds it, not it. clippy's `disallowed-methods`
//! (`clippy.toml`) holds every sideways scroll to this one, but for a row of controls, each of
//! which Tab reaches itself.

use crate::theme::ActiveTokens as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// How far one press of an arrow key scrolls.
const STEP: Pixels = px(48.);

/// A focusable region scrolling sideways. Name it (`role` and `aria_label`) as what it holds:
/// focus lands on it, so a screen reader says that name.
#[derive(IntoElement)]
pub struct Sideways {
    id: ElementId,
    base: Div,
    /// Whether it is reached only while what it holds is wider than it
    /// ([`Self::reached_while_scrolling`]).
    while_scrolling: bool,
}

impl Sideways {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Sideways {
            id: id.into(),
            base: div(),
            while_scrolling: false,
        }
    }

    /// Reached by Tab, and focused, only while what it holds is wider than it, as a browser makes
    /// a scroller with nothing focusable inside a tab stop while it can be scrolled
    /// (keyboard-focusable scrollers), so a block that fits is passed over. Whether it scrolls
    /// is known once it is laid out; a frame that finds it changed draws the window again.
    pub fn reached_while_scrolling(mut self) -> Self {
        self.while_scrolling = true;
        self
    }
}

/// A row the whole width holding `controls`, each of which Tab reaches itself, in reading order and
/// scrolling sideways where they are wider than it. The `kept`th is scrolled into view when the row
/// first shows, and whenever it is another than it was or what is before it changes its width.
pub fn controls(
    id: &'static str,
    scroll: &ScrollHandle,
    kept: usize,
    controls: impl IntoIterator<Item = AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let shown = window
        .use_keyed_state(format!("{id}-kept"), cx, |_, _| {
            Rc::new(Cell::new(None::<(usize, Pixels, Pixels)>))
        })
        .read(cx)
        .clone();
    let handle = scroll.clone();
    #[expect(
        clippy::disallowed_methods,
        reason = "a row of controls, each a stop of its own"
    )]
    let row = div().id(id).w_full().overflow_x_scroll();
    row.restrict_scroll_to_axis()
        .track_scroll(scroll)
        .flex()
        .flex_row()
        // A row as wide as what it holds, since what a reversed row runs over its left edge by
        // cannot be scrolled to.
        .child(
            div()
                .flex_row_dir(cx)
                .flex_none()
                .min_w_full()
                .gap_1()
                .on_children_prepainted(move |drawn, window, cx| {
                    let Some((first, control)) = drawn.first().zip(drawn.get(kept).copied()) else {
                        return;
                    };
                    let place = (kept, control.left() - first.left(), control.size.width);
                    if shown.replace(Some(place)) == Some(place) {
                        return;
                    }
                    let handle = handle.clone();
                    window.defer(cx, move |window, _| {
                        let view = handle.bounds();
                        let before = (view.left() - control.left()).max(px(0.));
                        let after = (control.right() - view.right()).max(px(0.));
                        let at = handle.offset();
                        handle.set_offset(point(at.x + before - after, at.y));
                        window.refresh();
                    });
                })
                .children(controls),
        )
}

impl Styled for Sideways {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Sideways {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl InteractiveElement for Sideways {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Sideways {}

impl RenderOnce for Sideways {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (focus, scroll) = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| {
                (
                    cx.focus_handle().tab_index(0).tab_stop(true),
                    ScrollHandle::new(),
                )
            })
            .read(cx)
            .clone();
        let ring = cx.tokens().accent;
        let keyed = scroll.clone();
        // As the last layout left it, which is all there is to go on before this one.
        let scrolls = scroll.max_offset().x > px(0.);
        let reached = !self.while_scrolling || scrolls;
        let base = if self.while_scrolling {
            let laid_out = scroll.clone();
            self.base.on_children_prepainted(move |_, window, cx| {
                if (laid_out.max_offset().x > px(0.)) != scrolls {
                    window.defer(cx, |window, _| window.refresh());
                }
            })
        } else {
            self.base
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "the one sideways scroll every other is made through"
        )]
        let base = base
            .id(self.id)
            .overflow_x_scroll()
            .restrict_scroll_to_axis();
        // Marked before its focus is tracked, so a driver finds the region by the name it is
        // given (a no-op without the `test-support` feature).
        base.test_support()
            .when(reached, |base| {
                base.track_focus(&focus)
                    .tab_index(0)
                    .focus_visible(|style| style.border_1().border_color(ring))
            })
            .track_scroll(&scroll)
            .on_key_down(move |event, window, cx| {
                // The offset runs from zero, where the region starts, down to minus its overflow.
                let at = keyed.offset();
                let end = -keyed.max_offset().x;
                let x = match event.keystroke.key.as_str() {
                    "left" => (at.x + STEP).min(px(0.)),
                    "right" => (at.x - STEP).max(end),
                    "home" => px(0.),
                    "end" => end,
                    _ => return,
                };
                cx.stop_propagation();
                keyed.set_offset(point(x, at.y));
                window.refresh();
            })
    }
}
