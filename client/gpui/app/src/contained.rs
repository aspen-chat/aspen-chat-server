//! Drawing that fails taken in by what it is part of (`ErrorBoundary.tsx`): one record no
//! drawing copes with shows plainly, taking nothing else down with it.
//!
//! What is contained is the building of an element, which reads and never writes: a panic in it
//! leaves behind only the borrows unwinding gives back. A panic in GPUI's layout or paint of what
//! was built, or in an entity's `render`, whose lease of the entity unwinding cannot return, is
//! not contained.

use gpui_kit::AnyElement;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// `draw`'s element, or `fallback`'s when drawing it panics. `what` names it in the log.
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
