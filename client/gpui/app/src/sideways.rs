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
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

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
