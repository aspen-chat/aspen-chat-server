//! The desktop app's zoom (`client/docs/architecture/preferences.md`, Zoom): the whole window
//! drawn larger or smaller as a browser zooms a page, the layout reflowing to fit
//! (`Window::set_zoom`, the `gpui` fork's). The factor is one of [`STEPS`], kept in the profile
//! and given to the window as it is built, so its first frame is drawn at it.
//!
//! Ctrl + and Ctrl − (⌘ on macOS) step it, Ctrl 0 puts it back to 100%, and on Linux and Windows
//! Ctrl with the wheel steps it too, as Chromium has them; all are taken before anything in the
//! window sees them. Settings chooses a step from a menu. Elsewhere the app has no zoom of its
//! own: a phone's text and display size settings, and a browser's zoom, are the ones, and
//! Settings says so in the menu's place.

use aspen_client_core::net::Storage;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// Whether this build zooms its window: the desktop app's.
pub const AVAILABLE: bool = cfg!(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "macos",
    target_os = "windows"
));

/// The factors a step moves between, as browsers have them (`ZOOM_STEPS` in `theme/zoom.ts`).
pub const STEPS: [f32; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3.,
];
const MIN: f32 = STEPS[0];
const MAX: f32 = STEPS[STEPS.len() - 1];
/// How near a factor must be to a step to count as on it.
const ON_STEP: f32 = 0.001;

/// Where the profile keeps the factor, written as a number.
pub const ZOOM_KEY: &str = "aspen.zoom";

/// How far a precise scroll (a touchpad's, in the window's pixels) goes with Ctrl held for each
/// step, about one notch of a mouse wheel.
const PIXELS_PER_STEP: f32 = 50.;

/// A step of the zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    In,
    Out,
    /// Back to 100%.
    Normal,
}

/// The factor one step from `factor`: the next of [`STEPS`] above or below it, so a factor
/// between two steps goes to the nearer one in that direction, or 1 for [`Step::Normal`].
pub fn stepped(factor: f32, step: Step) -> f32 {
    match step {
        Step::Normal => 1.,
        Step::In => STEPS
            .into_iter()
            .find(|level| *level > factor + ON_STEP)
            .unwrap_or(MAX),
        Step::Out => STEPS
            .into_iter()
            .rev()
            .find(|level| *level < factor - ON_STEP)
            .unwrap_or(MIN),
    }
}

/// `raw` within the bounds of [`STEPS`], or `None` for a number that is not finite.
fn bounded(raw: f32) -> Option<f32> {
    raw.is_finite().then(|| raw.clamp(MIN, MAX))
}

/// The factor the profile kept, or 1 where it kept none or something unreadable.
pub fn kept(storage: &dyn Storage) -> f32 {
    storage
        .get(ZOOM_KEY)
        .and_then(|kept| kept.parse().ok())
        .and_then(bounded)
        .unwrap_or(1.)
}

/// The step of [`STEPS`] nearest `factor`, for one kept from elsewhere.
pub fn nearest_step(factor: f32) -> usize {
    (0..STEPS.len())
        .min_by(|a, b| {
            (STEPS[*a] - factor)
                .abs()
                .total_cmp(&(STEPS[*b] - factor).abs())
        })
        .expect("there are steps")
}

/// The step a key press asks for: Ctrl (⌘ on macOS) with +, =, −, _, or 0, and without Alt,
/// matched on the key or on the character it types, as Electron's `before-input-event` names a
/// key by what it types.
fn step_of(keystroke: &Keystroke) -> Option<Step> {
    let modifiers = &keystroke.modifiers;
    let command = if cfg!(target_os = "macos") {
        modifiers.platform
    } else {
        modifiers.control
    };
    if !command || modifiers.alt {
        return None;
    }
    let names = [Some(keystroke.key.as_str()), keystroke.key_char.as_deref()];
    let named = |keys: &[&str]| names.iter().flatten().any(|name| keys.contains(name));
    if named(&["+", "="]) {
        Some(Step::In)
    } else if named(&["-", "_"]) {
        Some(Step::Out)
    } else if named(&["0"]) {
        Some(Step::Normal)
    } else {
        None
    }
}

/// What the zoom keeps between events: the profile's storage, and how far a precise scroll
/// with Ctrl held has gone toward its next step.
struct Zoom {
    storage: Rc<dyn Storage>,
    scrolled: Cell<f32>,
}

impl Global for Zoom {}

/// Zooms `window` to the factor its profile kept, and takes the zoom keys from then on. Called
/// as the window is built, before its first frame.
pub fn install(storage: Rc<dyn Storage>, window: &mut Window, cx: &mut App) {
    if !AVAILABLE {
        return;
    }
    window.set_zoom(kept(&*storage), cx);
    let first = !cx.has_global::<Zoom>();
    cx.set_global(Zoom {
        storage,
        scrolled: Cell::new(0.),
    });
    if first {
        cx.intercept_keystrokes(|event, window, cx| {
            if let Some(step) = step_of(&event.keystroke) {
                set(stepped(window.zoom(), step), window, cx);
                cx.stop_propagation();
            }
        })
        .detach();
    }
}

/// Zooms `window` to `factor`, kept in the profile for the next launch.
pub fn set(factor: f32, window: &mut Window, cx: &mut App) {
    let Some(factor) = bounded(factor) else {
        return;
    };
    window.set_zoom(factor, cx);
    if let Some(zoom) = cx.try_global::<Zoom>() {
        if factor == 1. {
            zoom.storage.remove(ZOOM_KEY);
        } else {
            zoom.storage.set(ZOOM_KEY, &factor.to_string());
        }
    }
}

/// Takes Ctrl with the wheel for the zoom on Linux and Windows, before anything in the window
/// scrolls with it. Called as the window's root paints, each frame.
pub fn take_the_wheel(window: &mut Window) {
    if !AVAILABLE || cfg!(target_os = "macos") {
        return;
    }
    window.on_mouse_event(|event: &ScrollEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || !event.modifiers.control {
            return;
        }
        let step = match event.delta {
            ScrollDelta::Lines(lines) => (lines.y != 0.).then_some(lines.y),
            ScrollDelta::Pixels(pixels) => cx.try_global::<Zoom>().and_then(|zoom| {
                let scrolled = zoom.scrolled.get() + f32::from(pixels.y);
                let whole = (scrolled / PIXELS_PER_STEP).trunc();
                zoom.scrolled.set(scrolled - whole * PIXELS_PER_STEP);
                (whole != 0.).then_some(whole)
            }),
        };
        // Up, away from the reader, zooms in, as a browser's wheel does.
        if let Some(step) = step {
            let factor = stepped(window.zoom(), if step > 0. { Step::In } else { Step::Out });
            set(factor, window, cx);
        }
        cx.stop_propagation();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_client_core::net::MemoryStorage;

    #[::core::prelude::v1::test]
    fn a_step_goes_to_the_next_level_in_its_direction() {
        assert_eq!(stepped(1., Step::In), 1.1);
        assert_eq!(stepped(1., Step::Out), 0.9);
        assert_eq!(stepped(2.5, Step::Normal), 1.);
        // Between two steps, to the nearer in that direction.
        assert_eq!(stepped(1.2, Step::In), 1.25);
        assert_eq!(stepped(1.2, Step::Out), 1.1);
        // Held at the ends.
        assert_eq!(stepped(3., Step::In), 3.);
        assert_eq!(stepped(0.5, Step::Out), 0.5);
        assert_eq!(stepped(0.4, Step::Out), 0.5);
    }

    #[::core::prelude::v1::test]
    fn the_kept_factor_is_read_within_its_bounds() {
        let storage = MemoryStorage::default();
        assert_eq!(kept(&storage), 1.);
        storage.set(ZOOM_KEY, "1.25");
        assert_eq!(kept(&storage), 1.25);
        storage.set(ZOOM_KEY, "9");
        assert_eq!(kept(&storage), 3.);
        storage.set(ZOOM_KEY, "0.1");
        assert_eq!(kept(&storage), 0.5);
        storage.set(ZOOM_KEY, "NaN");
        assert_eq!(kept(&storage), 1.);
        storage.set(ZOOM_KEY, "large");
        assert_eq!(kept(&storage), 1.);
    }

    #[::core::prelude::v1::test]
    fn the_nearest_step_of_a_factor_between_two() {
        assert_eq!(STEPS[nearest_step(1.)], 1.);
        assert_eq!(STEPS[nearest_step(1.04)], 1.);
        assert_eq!(STEPS[nearest_step(1.06)], 1.1);
        assert_eq!(STEPS[nearest_step(7.)], 3.);
    }

    #[::core::prelude::v1::test]
    fn the_zoom_keys_are_ctrl_or_command_with_plus_minus_and_zero() {
        // A press of `key` typing `typed`, with Ctrl (⌘ on macOS) held if `command`.
        let press = |command: bool, alt: bool, key: &str, typed: Option<&str>| {
            step_of(&Keystroke {
                modifiers: Modifiers {
                    control: command && !cfg!(target_os = "macos"),
                    platform: command && cfg!(target_os = "macos"),
                    alt,
                    ..Modifiers::default()
                },
                key: key.into(),
                key_char: typed.map(Into::into),
            })
        };
        assert_eq!(press(true, false, "=", None), Some(Step::In));
        assert_eq!(press(true, false, "=", Some("+")), Some(Step::In));
        assert_eq!(press(true, false, "-", None), Some(Step::Out));
        assert_eq!(press(true, false, "-", Some("_")), Some(Step::Out));
        assert_eq!(press(true, false, "0", None), Some(Step::Normal));
        // A key that types `+` on its own, as on a German keyboard.
        assert_eq!(press(true, false, "]", Some("+")), Some(Step::In));
        assert_eq!(press(true, true, "=", None), None);
        assert_eq!(press(true, false, "1", None), None);
        assert_eq!(press(false, false, "=", Some("=")), None);
    }
}
