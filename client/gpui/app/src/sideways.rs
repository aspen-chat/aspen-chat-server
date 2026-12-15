//! A region that scrolls sideways is reached by Tab and scrolled by the arrow keys, Home, and
//! End, so what lies past its edge is read without a pointer, as a browser lets a focused
//! `tabindex="0"` region be scrolled. clippy's `disallowed-methods` (`clippy.toml`) holds every
//! sideways scroll to this one, but for a row of controls, each of which Tab reaches itself.

use crate::theme::ActiveTokens as _;
use gpui_kit::*;

/// How far one press of an arrow key scrolls.
const STEP: Pixels = px(48.);

/// A focusable region scrolling sideways. Name it (`role` and `aria_label`) as what it holds:
/// focus lands on it, so a screen reader says that name.
#[derive(IntoElement)]
pub struct Sideways {
    id: ElementId,
    base: Stateful<Div>,
}

impl Sideways {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Sideways {
            base: div().id(id.clone()),
            id,
        }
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
            .use_keyed_state(self.id, cx, |_, cx| {
                (
                    cx.focus_handle().tab_index(0).tab_stop(true),
                    ScrollHandle::new(),
                )
            })
            .read(cx)
            .clone();
        let ring = cx.tokens().accent;
        let keyed = scroll.clone();
        #[expect(
            clippy::disallowed_methods,
            reason = "the one sideways scroll every other is made through"
        )]
        let base = self.base.overflow_x_scroll();
        // Marked before its focus is tracked, so a driver finds the region by the name it is
        // given (a no-op without the `test-support` feature).
        base.test_support()
            .track_focus(&focus)
            .tab_index(0)
            .track_scroll(&scroll)
            .focus_visible(|style| style.border_1().border_color(ring))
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
