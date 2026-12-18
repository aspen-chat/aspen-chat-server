//! Drawing that fails taken in by what it is part of (`ErrorBoundary.tsx`, and the route error
//! TanStack Router draws): one record no drawing copes with shows plainly, or a screen gives way to
//! what says it could not be shown, taking nothing else down with it.
//!
//! [`contained`] takes in the building of an element, [`drawn`] its drawing: the `render` of every
//! view in it, and their layout and paint, through the `gpui` fork's `contained`. [`screen`] takes
//! in both for a whole screen, and remembers that it failed.
//! Neither holds on the web, whose stable Rust ends the program at a panic: the page is replaced
//! by its panic hook there.

use gpui_kit::{AnyElement, App, Context, Empty, IntoElement, Window};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// `draw`'s element, or `fallback`'s when building it panics. `what` names it in the log.
pub fn contained(
    what: &str,
    draw: impl FnOnce() -> AnyElement,
    fallback: impl FnOnce() -> AnyElement,
) -> AnyElement {
    match catch_unwind(AssertUnwindSafe(draw)) {
        Ok(drawn) => drawn,
        Err(_) => {
            log::error!("{what} could not be drawn, and is shown plainly");
            fallback()
        }
    }
}

/// Whether the screen at the place `P` shown failed to draw. It is not drawn again there until
/// the reader asks ([`Boundary::retry`]) or goes to another place, as a route's error is reset.
pub struct Boundary<P> {
    place: Option<P>,
    failed: bool,
}

impl<P> Default for Boundary<P> {
    fn default() -> Self {
        Boundary {
            place: None,
            failed: false,
        }
    }
}

impl<P: PartialEq> Boundary<P> {
    /// Whether what shows at `place` has failed; another place than before is a fresh start.
    pub fn failed_at(&mut self, place: P) -> bool {
        if self.place.as_ref() != Some(&place) {
            self.place = Some(place);
            self.failed = false;
        }
        self.failed
    }

    /// Has the screen drawn again.
    pub fn retry(&mut self) {
        self.failed = false;
    }

    /// `place`'s screen failed; whether it is still the one shown.
    fn fail(&mut self, place: &P) -> bool {
        let shown = self.place.as_ref() == Some(place);
        self.failed |= shown;
        shown
    }
}

/// Where a view keeps the [`Boundary`] of one of its screens, and what that screen is, in the log.
pub struct Kept<V, P> {
    pub what: &'static str,
    pub of: fn(&mut V) -> &mut Boundary<P>,
}

impl<V, P> Clone for Kept<V, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V, P> Copy for Kept<V, P> {}

/// What `draw` draws for `view` at `place`, or `error`'s element from when any of it fails to
/// draw until [`Boundary::retry`] or another place.
pub fn screen<V: 'static, P: PartialEq + Clone + 'static>(
    view: &mut V,
    kept: Kept<V, P>,
    place: P,
    draw: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> AnyElement,
    error: impl Fn(&App) -> AnyElement + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) -> AnyElement {
    if (kept.of)(view).failed_at(place.clone()) {
        return error(cx);
    }
    let Ok(drawn) = catch_unwind(AssertUnwindSafe(|| draw(view, window, cx))) else {
        log::error!("{} could not be built, and its error shows", kept.what);
        (kept.of)(view).fail(&place);
        return error(cx);
    };
    within(drawn, kept, place, error, cx)
}

/// `element`, a part of `place`'s screen drawn beside the rest of it: nothing in its place when it
/// fails to draw, and the whole screen then gives way as [`screen`] says.
pub fn part<V: 'static, P: PartialEq + Clone + 'static>(
    element: impl IntoElement,
    kept: Kept<V, P>,
    place: P,
    cx: &Context<V>,
) -> AnyElement {
    within(
        element.into_any_element(),
        kept,
        place,
        |_| Empty.into_any_element(),
        cx,
    )
}

fn within<V: 'static, P: PartialEq + Clone + 'static>(
    element: AnyElement,
    kept: Kept<V, P>,
    place: P,
    error: impl Fn(&App) -> AnyElement + 'static,
    cx: &Context<V>,
) -> AnyElement {
    let view = cx.weak_entity();
    drawn(kept.what, element, error, move |cx| {
        let _ = view.update(cx, |view, cx| {
            if (kept.of)(view).fail(&place) {
                cx.notify();
            }
        });
    })
}

/// `element`, which is called `what` in the log, drawn so that a panic in any view's `render`
/// within it, or in their layout or paint, stays within it: `fallback`'s element takes its place,
/// and `failed`, called after the frame, has it drawn otherwise from the next.
pub fn drawn(
    what: &'static str,
    element: AnyElement,
    fallback: impl Fn(&App) -> AnyElement + 'static,
    failed: impl Fn(&mut App) + 'static,
) -> AnyElement {
    #[cfg(debug_assertions)]
    let element = breaking::broken(what, element);
    gpui_kit::contained(
        element,
        move |_, cx| fallback(cx),
        move |cx| {
            log::error!("{what} could not be drawn, and something else shows in its place");
            failed(cx);
        },
    )
    .into_any_element()
}

/// Has a screen fail on purpose, for the drivers.
#[cfg(debug_assertions)]
pub mod breaking {
    use gpui_kit::{AnyElement, IntoElement as _, ParentElement as _, Styled as _, canvas, div};
    use std::cell::Cell;

    /// The step of drawing a broken screen panics at.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Step {
        Prepaint,
        Paint,
    }

    thread_local! {
        static BROKEN: Cell<Option<(&'static str, Step)>> = const { Cell::new(None) };
    }

    /// Breaks the screen its [`Kept`](super::Kept) calls `what`, or none.
    pub fn set(broken: Option<(&'static str, Step)>) {
        BROKEN.set(broken);
    }

    pub(super) fn broken(what: &str, element: AnyElement) -> AnyElement {
        let Some((_, step)) = BROKEN.get().filter(|(broken, _)| *broken == what) else {
            return element;
        };
        div()
            .w_full()
            .h_full()
            .flex()
            .child(element)
            .child(canvas(
                move |_, _, _| assert!(step != Step::Prepaint, "this screen is broken"),
                move |_, _, _, _| assert!(step != Step::Paint, "this screen is broken"),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::contained;
    use gpui_kit::{IntoElement as _, div};

    #[test]
    fn a_drawing_that_panics_is_answered_by_its_fallback() {
        let mut fell_back = false;
        let _ = contained(
            "a test's drawing",
            || panic!("this drawing fails"),
            || {
                fell_back = true;
                div().into_any_element()
            },
        );
        assert!(fell_back);
        let mut drew = false;
        let _ = contained(
            "a test's drawing",
            || {
                drew = true;
                div().into_any_element()
            },
            || panic!("a drawing that succeeds needs no fallback"),
        );
        assert!(drew);
    }
}
