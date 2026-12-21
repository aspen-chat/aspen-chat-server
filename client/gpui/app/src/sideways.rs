//! A region that scrolls sideways is reached by Tab and scrolled by the arrow keys, Home, and
//! End, so what lies past its edge is read without a pointer, as a browser lets a focused
//! `tabindex="0"` region be scrolled. A pointer's wheel or a touch pad scrolls it along the axis
//! the gesture moves on, as a browser's does: a sideways swipe scrolls it, and a swipe or a
//! wheel's turn up or down scrolls what holds it, not it. A finger's sideways move is its own while
//! it has room left that way, and otherwise whatever holds it may take it, as the member drawer
//! does (`home/drawer_swipe.rs`). clippy's `disallowed-methods`
//! (`clippy.toml`) holds every sideways scroll to this one, but for a row of controls, each of
//! which Tab reaches itself.

use crate::theme::ActiveTokens as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// Whether the region has room to go the way a finger moving by `moved` takes it.
pub fn room_toward(scroll: &ScrollHandle, moved: Pixels) -> bool {
    room_from(scroll.offset().x, scroll, moved)
}

/// Whether it had room that way before the finger moved it by `moved`, its offset already past
/// it.
fn had_room(scroll: &ScrollHandle, moved: Pixels) -> bool {
    room_from(scroll.offset().x - moved, scroll, moved)
}

fn room_from(offset: Pixels, scroll: &ScrollHandle, moved: Pixels) -> bool {
    if moved < px(0.) {
        offset > px(1.) - scroll.max_offset().x
    } else {
        moved > px(0.) && offset < px(-1.)
    }
}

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
                    let Some(control) = drawn.get(kept).copied() else {
                        return;
                    };
                    // From the left whichever way the row runs, as what is scrolled is counted.
                    let left = drawn.iter().map(Bounds::left).min().unwrap_or_default();
                    let place = (kept, control.left() - left, control.size.width);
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
        let (keyed, panned) = (scroll.clone(), scroll.clone());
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
            .on_scroll(move |event, _, cx| {
                let moved = event.delta.pixel_delta(px(0.)).x;
                if event.source == ScrollSource::Touch && had_room(&panned, moved) {
                    cx.stop_propagation();
                }
            })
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

#[cfg(test)]
mod tests {
    use super::controls;
    use gpui_kit::base::LayoutDirection;
    use gpui_kit::test::{TestSupportExt as _, TestWindowExt as _};
    use gpui_kit::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
        ScrollHandle, Styled as _, TestAppContext, Window, div, px,
    };

    /// A row 200 wide of controls as wide as these, one of them kept in view.
    struct Row {
        widths: Vec<f32>,
        kept: usize,
        scroll: ScrollHandle,
    }

    impl Render for Row {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let drawn = self.widths.iter().enumerate().map(|(at, width)| {
                div()
                    .id(("control", at))
                    .flex_none()
                    .w(px(*width))
                    .h(px(20.))
                    .test_support()
                    .into_any_element()
            });
            let drawn: Vec<_> = drawn.collect();
            div()
                .w(px(200.))
                .child(controls("row", &self.scroll, self.kept, drawn, window, cx))
        }
    }

    /// Where the kept control is drawn, across the row.
    fn kept(rtl: bool, cx: &mut TestAppContext) -> Vec<(Pixels, Pixels)> {
        if rtl {
            cx.update(|cx| LayoutDirection::Rtl.set_global(cx));
        }
        let (row, cx) = cx.add_window_view(|_, _| Row {
            widths: vec![80.; 5],
            kept: 0,
            scroll: ScrollHandle::new(),
        });
        let steps: [fn(&mut Row); 3] = [
            |_| {},
            |row| row.kept = 3,
            // As a count arriving beside a name makes it wider.
            |row| {
                row.widths[1] += 130.;
                row.widths[4] += 130.;
            },
        ];
        let drawn = steps.map(|step| {
            row.update(cx, |row, cx| {
                step(row);
                cx.notify();
            });
            cx.run_until_parked();
            let kept = row.read_with(cx, |row, _| row.kept);
            let bounds = cx.update(|window, _| window.find(("control", kept)).bounds());
            (bounds.left(), bounds.right())
        });
        drawn.to_vec()
    }

    #[gpui_kit::test]
    fn the_kept_control_stays_in_view(cx: &mut TestAppContext) {
        let drawn = kept(false, cx);
        assert_eq!(
            drawn,
            [
                (px(0.), px(80.)),
                (px(120.), px(200.)),
                (px(120.), px(200.))
            ]
        );
    }

    #[gpui_kit::test]
    fn a_row_that_runs_right_to_left_starts_at_its_right(cx: &mut TestAppContext) {
        let drawn = kept(true, cx);
        assert_eq!(
            drawn,
            [
                (px(120.), px(200.)),
                (px(0.), px(80.)),
                (px(120.), px(200.))
            ]
        );
    }
}
