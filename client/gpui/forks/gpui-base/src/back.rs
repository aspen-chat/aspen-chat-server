//! Aspen fork: the platform's back gesture (Android's back button among them) puts away what is
//! open over the page, the front one alone.

use gpui::{
    App, BackGestureEvent, BackGesturePhase, DispatchPhase, IntoElement, Styled as _, Window,
    canvas,
};

/// An element of no size, for something open over the page to draw first within itself: while it is
/// drawn it claims the platform's back gesture, and calls `gone_back` once one is committed. Of
/// several drawn, the last has it, which is the one in front: what is over another, or opened from
/// within it, is drawn after it.
pub fn claims_back(gone_back: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            window.on_mouse_event(move |event: &BackGestureEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                cx.stop_propagation();
                window.prevent_default();
                match event.phase {
                    BackGesturePhase::Committed => gone_back(window, cx),
                    BackGesturePhase::Started
                    | BackGesturePhase::Progressed
                    | BackGesturePhase::Cancelled => {}
                }
            });
        },
    )
    .absolute()
    .size_0()
}
