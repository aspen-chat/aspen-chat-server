//! A finger held on something (`useLongPress`, `longPress.ts`), which on a touch screen opens
//! what a right click opens elsewhere, or more: a message's actions, a picture's menu. The press
//! is felt in the hand as it takes, whatever it opens, and the finger's lift is no tap, since
//! GPUI gives a press that something took no click.

use gpui_kit::*;

/// Which of two things under a finger, one in the other, the press is the inner one's of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// Before anything inside it can: an attachment, whose picture or player listens for presses
    /// of its own.
    First,
    /// What nothing inside it took: a message.
    Last,
}

/// What an element does with a finger on it.
pub struct Hold<Began, Held> {
    pub takes: Takes,
    /// Called as a finger goes down on it, before whether it is held is known: what is read here
    /// may have come by the time the press takes.
    pub began: Began,
    /// Called as the press takes, with where the element is in the window.
    pub held: Held,
}

/// A child for a positioned element (`relative()`), filling it unseen, that has a finger held on
/// the element do what `hold` says. Give it to the element first, beneath its other children.
pub fn listening(
    hold: Hold<
        impl Fn(&mut Window, &mut App) + 'static,
        impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    >,
) -> impl IntoElement {
    let Hold { takes, began, held } = hold;
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let touched = hitbox.clone();
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.phase == TouchPhase::Started
                    && touched.is_hovered(window)
                {
                    began(window, cx);
                }
            });
            let phase_taken = match takes {
                Takes::First => DispatchPhase::Capture,
                Takes::Last => DispatchPhase::Bubble,
            };
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase != phase_taken
                    || event.phase != TouchPhase::Started
                    || window.default_prevented()
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
                feel_press(cx);
                held(hitbox.bounds, window, cx);
            });
        },
    )
    .absolute()
    .inset_0()
}

/// How long the tap felt as a press takes lasts, in milliseconds: short enough to be a tap rather
/// than a buzz.
#[cfg(target_family = "wasm")]
const TAP_MS: u32 = 10;

/// A light tap of the device, felt in the hand as a long press takes. A browser whose device
/// cannot vibrate, or that does not let a page ask (Safari's), does nothing.
#[cfg(target_family = "wasm")]
fn feel_press(_: &mut App) {
    if let Some(window) = web_sys::window() {
        let navigator = window.navigator();
        if js_sys::Reflect::has(&navigator, &"vibrate".into()).unwrap_or(false) {
            navigator.vibrate_with_duration(TAP_MS);
        }
    }
}

/// A light tap of the device, felt in the hand as a long press takes. GPUI has no way to ask a
/// phone for one, so a phone's build does nothing.
#[cfg(not(target_family = "wasm"))]
fn feel_press(_: &mut App) {
    #[cfg(test)]
    testing::FELT.set(testing::FELT.get() + 1);
}

#[cfg(test)]
pub mod testing {
    use std::cell::Cell;

    thread_local! {
        pub(super) static FELT: Cell<usize> = const { Cell::new(0) };
    }

    /// How many presses have been felt in this thread's test.
    pub fn felt() -> usize {
        FELT.get()
    }
}
