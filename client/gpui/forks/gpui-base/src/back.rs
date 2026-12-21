//! Aspen fork: the platform's back gesture (Android's back button among them) puts away what is
//! open over the page, the front one alone.

use gpui::{
    App, BackGestureEvent, BackGesturePhase, DispatchPhase, IntoElement, Styled as _, Window,
    canvas,
};

/// An element of no size, for something open over the page to draw first within itself: while it is
/// drawn it claims the platform's back gesture, and calls `put_away` once one is committed. Of
/// several drawn, the last has it, which is the one in front: what is over another, or opened from
/// within it, is drawn after it.
pub fn claims_back(put_away: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    hears_back(move |phase, window, cx| {
        window.prevent_default();
        match phase {
            BackGesturePhase::Committed => put_away(window, cx),
            BackGesturePhase::Started
            | BackGesturePhase::Progressed
            | BackGesturePhase::Cancelled => {}
        }
    })
}

/// As [`claims_back`], for what back does not put away: the gesture stays the platform's, and
/// nothing beneath has it.
pub fn withholds_back() -> impl IntoElement {
    hears_back(|_, _, _| {})
}

fn hears_back(
    heard: impl Fn(BackGesturePhase, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            window.on_mouse_event(move |event: &BackGestureEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    cx.stop_propagation();
                    heard(event.phase, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}
