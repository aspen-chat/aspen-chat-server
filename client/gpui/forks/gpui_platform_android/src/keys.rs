//! Key events from hardware keyboards and the keys a soft keyboard sends as key events.
//!
//! Text typed on a soft keyboard does not arrive here: it comes as `TextEvent`s of the
//! `GameTextInput` connection, which `ime` bridges to GPUI's input handler. The soft keyboard's
//! action key arrives as a `TextAction` and becomes an enter (or tab) keystroke here.

use android_activity::input::{KeyAction, KeyEvent, Keycode, TextInputAction};
use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, PlatformInput};

const KEYCODE_0: u32 = 7;
const KEYCODE_A: u32 = 29;

/// The system "back" key, which GPUI exposes through `Window::set_back_handler`, not as a key.
pub(crate) fn is_back(event: &KeyEvent<'_>) -> bool {
    event.key_code() == Keycode::Back
}

/// Translates a key event, or `None` for keys GPUI has no name for.
pub(crate) fn translate(event: &KeyEvent<'_>) -> Option<PlatformInput> {
    let meta = event.meta_state();
    let modifiers = Modifiers {
        control: meta.ctrl_on(),
        alt: meta.alt_on(),
        shift: meta.shift_on(),
        platform: meta.meta_on(),
        function: meta.function_on(),
    };
    let (key, key_char) = key_name(event.key_code(), modifiers.shift)?;
    let keystroke = Keystroke {
        modifiers,
        key,
        // A chord with control, alt or the platform key types nothing.
        key_char: (!modifiers.control && !modifiers.alt && !modifiers.platform)
            .then_some(key_char)
            .flatten(),
    };
    match event.action() {
        KeyAction::Down => Some(PlatformInput::KeyDown(KeyDownEvent {
            keystroke,
            is_held: event.repeat_count() > 0,
            prefer_character_input: false,
        })),
        KeyAction::Up => Some(PlatformInput::KeyUp(KeyUpEvent { keystroke })),
        _ => None,
    }
}

fn key_name(code: Keycode, shift: bool) -> Option<(String, Option<String>)> {
    let named = |name: &str| Some((name.to_string(), None));
    let typed = |name: &str, text: &str| Some((name.to_string(), Some(text.to_string())));
    match code {
        Keycode::Enter | Keycode::NumpadEnter => typed("enter", "\n"),
        Keycode::Tab => typed("tab", "\t"),
        Keycode::Space => typed("space", " "),
        Keycode::Del => named("backspace"),
        Keycode::ForwardDel => named("delete"),
        Keycode::Escape => named("escape"),
        Keycode::DpadUp => named("up"),
        Keycode::DpadDown => named("down"),
        Keycode::DpadLeft => named("left"),
        Keycode::DpadRight => named("right"),
        Keycode::MoveHome => named("home"),
        Keycode::MoveEnd => named("end"),
        Keycode::PageUp => named("pageup"),
        Keycode::PageDown => named("pagedown"),
        other => {
            let raw = u32::from(other);
            if (KEYCODE_A..KEYCODE_A + 26).contains(&raw) {
                let letter = char::from(b'a' + (raw - KEYCODE_A) as u8);
                let text = if shift {
                    letter.to_ascii_uppercase()
                } else {
                    letter
                };
                Some((letter.to_string(), Some(text.to_string())))
            } else if (KEYCODE_0..KEYCODE_0 + 10).contains(&raw) {
                let digit = char::from(b'0' + (raw - KEYCODE_0) as u8).to_string();
                Some((digit.clone(), Some(digit)))
            } else {
                None
            }
        }
    }
}

/// The keystroke a soft keyboard's action key stands for: next and previous move focus like tab,
/// the others (done, go, search, send) are the enter key. Down and up, in that order.
pub(crate) fn editor_action(action: TextInputAction) -> [PlatformInput; 2] {
    let (key, shift, key_char) = match action {
        TextInputAction::Next => ("tab", false, None),
        TextInputAction::Previous => ("tab", true, None),
        _ => ("enter", false, None),
    };
    let keystroke = Keystroke {
        modifiers: Modifiers {
            shift,
            ..Modifiers::default()
        },
        key: key.to_string(),
        key_char,
    };
    [
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }),
        PlatformInput::KeyUp(KeyUpEvent { keystroke }),
    ]
}
