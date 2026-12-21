//! Aspen fork: bringing what the keyboard reaches into view, as a browser does for whatever is
//! given the focus.
//!
//! A frame's elements know where they are only as they are painted, so each focusable element and
//! each scroller leaves a listener on its node of the dispatch tree. [`RevealFocus`], dispatched
//! from an element, takes its bounds from the innermost listener that has some and then goes out
//! through the scrollers around it, each moving the least that shows it. A [`crate::List`] is not
//! one of them: it keeps its own place, by its items rather than by an offset.

use crate::{Action, App, Bounds, DispatchPhase, FocusHandle, Pixels, Point, Window, px};
use std::{any::TypeId, cell::Cell};

/// What is to be brought into view, and what already clips it.
#[derive(Clone, Copy, PartialEq)]
struct Target {
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
}

/// Asks each scroller around the element it is dispatched from to bring that element into view.
/// It lives for one dispatch.
#[derive(Action, Clone, Default, PartialEq)]
#[action(no_json, no_register)]
pub struct RevealFocus(Cell<Option<Target>>);

impl RevealFocus {
    /// Aims at `bounds`, clipped to `clip`, unless something within it was aimed at.
    pub fn aim(&self, bounds: Bounds<Pixels>, clip: Bounds<Pixels>) {
        if self.0.get().is_none() {
            self.0.set(Some(Target { bounds, clip }));
        }
    }

    /// Where a scroller showing `viewport`, scrolled to `offset` of as much as `max`, scrolls
    /// along `axes` to show what is aimed at; `None` where it stays. What scrollers around it are
    /// then asked to show is as much as this one shows.
    pub fn scroll(
        &self,
        viewport: Bounds<Pixels>,
        offset: Point<Pixels>,
        max: Point<Pixels>,
        axes: Point<bool>,
    ) -> Option<Point<Pixels>> {
        let mut target = self.0.get()?;
        // A deferred popup keeps its trigger's dispatch ancestors but escapes their clipping, and
        // the page is not moved beneath it.
        if target.clip.intersect(&viewport) != target.clip {
            return None;
        }
        let bounds = target.bounds;
        let mut next = offset;
        if axes.x {
            let shift = shift(
                bounds.left(),
                bounds.right(),
                viewport.left(),
                viewport.right(),
            );
            next.x = (offset.x + shift).clamp(-max.x, px(0.));
        }
        if axes.y {
            let shift = shift(
                bounds.top(),
                bounds.bottom(),
                viewport.top(),
                viewport.bottom(),
            );
            next.y = (offset.y + shift).clamp(-max.y, px(0.));
        }
        target.bounds.origin += next - offset;
        target.bounds = target.bounds.intersect(&viewport);
        self.0.set(Some(target));
        (next != offset).then_some(next)
    }
}

/// How far to scroll along one axis to bring what lies from `start` to `end` between
/// `viewport_start` and `viewport_end`: nothing where it is there already, and to its start where
/// it is larger.
fn shift(start: Pixels, end: Pixels, viewport_start: Pixels, viewport_end: Pixels) -> Pixels {
    let room = viewport_end - viewport_start;
    if room <= px(0.) {
        return px(0.);
    }
    let before = viewport_start - start;
    let after = end - viewport_end;
    if before > px(0.) || end - start > room {
        before
    } else if after > px(0.) {
        -after
    } else {
        px(0.)
    }
}

impl FocusHandle {
    /// Brings the element that tracks this into view, as last drawn.
    pub fn reveal(&self, window: &mut Window, cx: &mut App) {
        self.dispatch_action(&RevealFocus::default(), window, cx);
    }
}

impl Window {
    /// Has `f` hear each [`RevealFocus`] from within the element being painted.
    pub fn on_reveal(&mut self, f: impl Fn(&RevealFocus, &mut Window) + 'static) {
        self.on_action(
            TypeId::of::<RevealFocus>(),
            move |action, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && let Some(request) = action.downcast_ref()
                {
                    f(request, window);
                    cx.propagate();
                }
            },
        );
    }

    /// Offers `bounds` to a [`RevealFocus`] from within the element being painted.
    pub fn aim_reveal_at(&mut self, bounds: Bounds<Pixels>) {
        let clip = self.content_mask().bounds;
        self.on_reveal(move |request, _| request.aim(bounds, clip));
    }

    /// Brings `bounds`, within the element being painted, into view once this frame is drawn, as
    /// for something that appears and does not take the focus.
    pub fn reveal_as_drawn(&mut self, bounds: Bounds<Pixels>) {
        self.invalidator.debug_assert_paint();
        let request = RevealFocus::default();
        request.aim(bounds, self.content_mask().bounds);
        if let Some(node) = self.next_frame.dispatch_tree.active_node_id() {
            self.reveals.push((node, request));
        }
    }

    /// Makes what [`Window::reveal_as_drawn`] asked of the frame just drawn.
    pub(crate) fn reveal_drawn(&mut self, cx: &mut App) {
        for (node, request) in std::mem::take(&mut self.reveals) {
            self.dispatch_action_on_node(node, &request, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_shift_reveals_only_when_needed() {
        // Already inside [100, 260]: no movement.
        assert_eq!(shift(px(120.), px(160.), px(100.), px(260.)), px(0.));
        // Below viewport: negative shift aligns trailing edges.
        assert_eq!(shift(px(300.), px(340.), px(100.), px(260.)), px(-80.));
        // Above viewport: positive shift aligns leading edges.
        assert_eq!(shift(px(40.), px(80.), px(100.), px(260.)), px(60.));
        // Taller than viewport: aligns leading edge.
        assert_eq!(shift(px(80.), px(320.), px(100.), px(260.)), px(20.));
        assert_eq!(shift(px(100.), px(340.), px(100.), px(260.)), px(0.));
        // Degenerate viewport: no movement.
        assert_eq!(shift(px(40.), px(80.), px(100.), px(100.)), px(0.));
    }
}
