//! What counts as the reader using the app (`src/api/activity.ts`): pointer presses and moves,
//! keys, and the wheel anywhere in the window, dialogs and menus included, and the window
//! gaining focus. Each tells the sync, whose `note_activity` only compares times until a report
//! is due and then reports at most every `ACTIVITY_INTERVAL_MS`, so the reader shows as online
//! while they use the app and away once they stop. Nothing else may report activity: background
//! work is not the reader using the app.
//!
//! Whether the window is in front of them is told too, which keeps their phones from being woken
//! while they use it: input in a focused window says it is (`note_attending`), and the window
//! losing focus says at once that it no longer is (`note_not_attending`). GPUI tells a window's
//! activation and not whether it is shown, so a window hidden while focused is told by the focus
//! it loses.
//!
//! Each is told to every deployment the account is signed in to, as each reports for itself.

use aspen_client_core::sync::Sync;
use gpui_kit::*;
use std::rc::Rc;

/// The syncs of every deployment the account is signed in to, as they stand when asked.
pub type Syncs = Rc<dyn Fn() -> Vec<Sync>>;

/// Hears the reader's input for as long as it is drawn. Drawn once, by the signed-in screen;
/// it takes no room and is hidden from assistive technology.
pub fn listener(syncs: &Syncs) -> impl IntoElement {
    let sync = syncs.clone();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let note = {
                let sync = sync.clone();
                move |window: &Window| noted(&sync, window)
            };
            // The capture phase reaches every listener, whatever is drawn over this screen.
            let pressed = note.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, phase, window, _| {
                if phase == DispatchPhase::Capture {
                    pressed(window);
                }
            });
            let moved = note.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Capture {
                    moved(window);
                }
            });
            let scrolled = note.clone();
            window.on_mouse_event(move |_: &ScrollEvent, phase, window, _| {
                if phase == DispatchPhase::Capture {
                    scrolled(window);
                }
            });
            window.on_key_event(move |_: &KeyDownEvent, phase, window, _| {
                if phase == DispatchPhase::Capture {
                    note(window);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// The reader did something: they are using the app, and in front of it when its window has
/// focus.
fn noted(syncs: &Syncs, window: &Window) {
    let attending = window.is_window_active();
    for sync in syncs() {
        sync.note_activity();
        if attending {
            sync.note_attending();
        }
    }
}

/// Opening the app in a focused window counts as using it; opening it in the background does
/// not. Called once, as the signed-in screen is made.
pub fn opened(syncs: &Syncs, window: &Window) {
    if window.is_window_active() {
        noted(syncs, window);
    }
}

/// Follows the window's focus: gaining it counts as using the app, and losing it says the app
/// is no longer in front of the reader.
pub fn follow_focus<V: 'static>(
    syncs: Syncs,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    cx.observe_window_activation(window, move |_, window, _| {
        if window.is_window_active() {
            noted(&syncs, window);
        } else {
            for sync in syncs() {
                sync.note_not_attending();
            }
        }
    })
}
