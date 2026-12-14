//! GPUI's keystrokes as Chromium takes them: a Windows virtual key code for each key, the X11
//! keycode of the key in its place on a US keyboard (from which Chromium reads a key event's
//! `code` on Linux), and the characters it types.

use aspen_browser_protocol::{Key, KeyKind, Modifiers};
use gpui_kit::Keystroke;

/// GPUI's name for a key, its Windows virtual key code, and its X11 keycode (evdev's plus 8).
/// A shifted symbol's name finds its key's row, as GPUI may name a key by what it typed.
const KEYS: &[(&str, i32, i32)] = &[
    ("backspace", 0x08, 22),
    ("tab", 0x09, 23),
    ("enter", 0x0d, 36),
    ("escape", 0x1b, 9),
    ("space", 0x20, 65),
    ("pageup", 0x21, 112),
    ("pagedown", 0x22, 117),
    ("end", 0x23, 115),
    ("home", 0x24, 110),
    ("left", 0x25, 113),
    ("up", 0x26, 111),
    ("right", 0x27, 114),
    ("down", 0x28, 116),
    ("insert", 0x2d, 118),
    ("delete", 0x2e, 119),
    ("0", 0x30, 19),
    ("1", 0x31, 10),
    ("2", 0x32, 11),
    ("3", 0x33, 12),
    ("4", 0x34, 13),
    ("5", 0x35, 14),
    ("6", 0x36, 15),
    ("7", 0x37, 16),
    ("8", 0x38, 17),
    ("9", 0x39, 18),
    (")", 0x30, 19),
    ("!", 0x31, 10),
    ("@", 0x32, 11),
    ("#", 0x33, 12),
    ("$", 0x34, 13),
    ("%", 0x35, 14),
    ("^", 0x36, 15),
    ("&", 0x37, 16),
    ("*", 0x38, 17),
    ("(", 0x39, 18),
    ("a", 0x41, 38),
    ("b", 0x42, 56),
    ("c", 0x43, 54),
    ("d", 0x44, 40),
    ("e", 0x45, 26),
    ("f", 0x46, 41),
    ("g", 0x47, 42),
    ("h", 0x48, 43),
    ("i", 0x49, 31),
    ("j", 0x4a, 44),
    ("k", 0x4b, 45),
    ("l", 0x4c, 46),
    ("m", 0x4d, 58),
    ("n", 0x4e, 57),
    ("o", 0x4f, 32),
    ("p", 0x50, 33),
    ("q", 0x51, 24),
    ("r", 0x52, 27),
    ("s", 0x53, 39),
    ("t", 0x54, 28),
    ("u", 0x55, 30),
    ("v", 0x56, 55),
    ("w", 0x57, 25),
    ("x", 0x58, 53),
    ("y", 0x59, 29),
    ("z", 0x5a, 52),
    ("f1", 0x70, 67),
    ("f2", 0x71, 68),
    ("f3", 0x72, 69),
    ("f4", 0x73, 70),
    ("f5", 0x74, 71),
    ("f6", 0x75, 72),
    ("f7", 0x76, 73),
    ("f8", 0x77, 74),
    ("f9", 0x78, 75),
    ("f10", 0x79, 76),
    ("f11", 0x7a, 95),
    ("f12", 0x7b, 96),
    (";", 0xba, 47),
    (":", 0xba, 47),
    ("=", 0xbb, 21),
    ("+", 0xbb, 21),
    (",", 0xbc, 59),
    ("<", 0xbc, 59),
    ("-", 0xbd, 20),
    ("_", 0xbd, 20),
    (".", 0xbe, 60),
    (">", 0xbe, 60),
    ("/", 0xbf, 61),
    ("?", 0xbf, 61),
    ("`", 0xc0, 49),
    ("~", 0xc0, 49),
    ("[", 0xdb, 34),
    ("{", 0xdb, 34),
    ("\\", 0xdc, 51),
    ("|", 0xdc, 51),
    ("]", 0xdd, 35),
    ("}", 0xdd, 35),
    ("'", 0xde, 48),
    ("\"", 0xde, 48),
];

/// The key's Windows virtual key code and X11 keycode, or `None` for a key the table lacks (a
/// letter of another alphabet), which is sent with the code 0 and so is told by its character.
fn codes(key: &str) -> Option<(i32, i32)> {
    let key = key.to_ascii_lowercase();
    KEYS.iter()
        .find(|(name, _, _)| *name == key)
        .map(|&(_, windows, x11)| (windows, x11))
}

/// The X11 keycode Chromium reads `code` from on Linux; elsewhere the platform's own code would
/// be wanted, which GPUI does not give, so it is 0 there and `code` is empty.
fn native(x11: i32) -> i32 {
    if cfg!(target_os = "linux") { x11 } else { 0 }
}

pub fn modifiers(modifiers: &gpui_kit::Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        control: modifiers.control,
        alt: modifiers.alt,
        platform: modifiers.platform,
        ..Modifiers::default()
    }
}

/// What a key typing `text` sends as its characters: one `Char` per UTF-16 code unit. Enter
/// types a carriage return, as Chromium's text fields expect.
fn typed(keystroke: &Keystroke) -> Option<String> {
    if keystroke.key == "enter" {
        return Some("\r".into());
    }
    keystroke
        .key_char
        .clone()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

/// The events a key going down sends: the key, then each character it types.
pub fn pressed(keystroke: &Keystroke) -> Vec<Key> {
    let (windows, x11) = codes(&keystroke.key).unwrap_or((0, 0));
    let modifiers = modifiers(&keystroke.modifiers);
    let text = typed(keystroke);
    let first = text
        .as_deref()
        .and_then(|text| text.encode_utf16().next())
        .unwrap_or(0);
    let unmodified = unmodified(&keystroke.key).unwrap_or(first);
    let mut keys = vec![Key {
        kind: KeyKind::Down,
        windows_key_code: windows,
        native_key_code: native(x11),
        character: first,
        unmodified_character: unmodified,
        modifiers,
    }];
    if let Some(text) = text {
        keys.extend(text.encode_utf16().map(|unit| Key {
            kind: KeyKind::Char,
            windows_key_code: i32::from(unit),
            native_key_code: native(x11),
            character: unit,
            unmodified_character: unmodified,
            modifiers,
        }));
    }
    keys
}

/// The event a key coming up sends.
pub fn released(keystroke: &Keystroke) -> Key {
    let (windows, x11) = codes(&keystroke.key).unwrap_or((0, 0));
    Key {
        kind: KeyKind::Up,
        windows_key_code: windows,
        native_key_code: native(x11),
        character: 0,
        unmodified_character: unmodified(&keystroke.key).unwrap_or(0),
        modifiers: modifiers(&keystroke.modifiers),
    }
}

/// What a key types with no modifiers held, when its name is that character.
fn unmodified(key: &str) -> Option<u16> {
    let mut units = key.encode_utf16();
    match (units.next(), units.next()) {
        (Some(unit), None) => Some(unit),
        _ => None,
    }
}

/// The characters text arriving from an input method, outside a composition, sends.
pub fn typed_text(text: &str) -> Vec<Key> {
    text.encode_utf16()
        .map(|unit| Key {
            kind: KeyKind::Char,
            windows_key_code: i32::from(unit),
            native_key_code: 0,
            character: unit,
            unmodified_character: unit,
            modifiers: Modifiers::default(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keystroke(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    #[test]
    fn every_key_is_named_once_for_each_code() {
        for (index, (name, _, _)) in KEYS.iter().enumerate() {
            assert!(
                KEYS[index + 1..].iter().all(|(other, _, _)| other != name),
                "{name} is in the table twice"
            );
            assert_eq!(*name, name.to_ascii_lowercase(), "{name} is not lower case");
        }
        // A letter's code is its capital, and a digit's the digit, as Windows has them.
        for letter in 'a'..='z' {
            assert_eq!(
                codes(&letter.to_string()).unwrap().0,
                letter.to_ascii_uppercase() as i32
            );
        }
        for digit in '0'..='9' {
            assert_eq!(codes(&digit.to_string()).unwrap().0, digit as i32);
        }
    }

    #[test]
    fn a_letter_goes_down_then_types() {
        let mut a = keystroke("a");
        a.key_char = Some("a".into());
        let keys = pressed(&a);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].kind, KeyKind::Down);
        assert_eq!(keys[0].windows_key_code, 0x41);
        assert_eq!(keys[1].kind, KeyKind::Char);
        assert_eq!(keys[1].character, u16::from(b'a'));
        if cfg!(target_os = "linux") {
            assert_eq!(keys[0].native_key_code, 38);
        }

        let mut capital = keystroke("shift-a");
        capital.key_char = Some("A".into());
        let keys = pressed(&capital);
        assert_eq!(keys[0].windows_key_code, 0x41);
        assert!(keys[0].modifiers.shift);
        assert_eq!(keys[1].character, u16::from(b'A'));
        assert_eq!(keys[1].unmodified_character, u16::from(b'a'));
    }

    #[test]
    fn a_shortcut_types_nothing() {
        let copy = keystroke("ctrl-c");
        let keys = pressed(&copy);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].windows_key_code, 0x43);
        assert!(keys[0].modifiers.control);
    }

    #[test]
    fn enter_types_a_carriage_return_and_arrows_type_nothing() {
        let keys = pressed(&keystroke("enter"));
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].windows_key_code, 0x0d);
        assert_eq!(keys[1].character, u16::from(b'\r'));

        let keys = pressed(&keystroke("left"));
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].windows_key_code, 0x25);
        assert_eq!(released(&keystroke("left")).kind, KeyKind::Up);
    }

    #[test]
    fn text_beyond_one_unit_types_each_unit() {
        let mut emoji = keystroke("a");
        emoji.key = "😀".into();
        emoji.key_char = Some("😀".into());
        let keys = pressed(&emoji);
        assert_eq!(keys[0].windows_key_code, 0, "no key of the table typed it");
        let typed: Vec<u16> = keys[1..].iter().map(|key| key.character).collect();
        assert_eq!(typed, "😀".encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            typed_text("é😀").len(),
            "é😀".encode_utf16().count(),
            "text from an input method is one character a unit"
        );
    }
}
