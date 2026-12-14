//! What JavaScript means by a few words the TypeScript client's code leans on, where Rust's
//! standard library means something else.

/// Whether `c` is white space as JavaScript's `\s` and `String.prototype.trim` read it:
/// Unicode's White_Space but for U+0085, and U+FEFF besides, where Rust's
/// [`char::is_whitespace`] is White_Space exactly.
pub fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `text` without white space at either end, as `String.prototype.trim` gives it.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}

/// The characters of JavaScript's `\s`, for a regular expression's class.
pub const WHITESPACE_CLASS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// How long `text` is as JavaScript counts it, in UTF-16 code units.
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `encoded` with its percent-encoded UTF-8 decoded, as `decodeURIComponent` does: `None`
/// where it throws, for a `%` that two hexadecimal digits do not follow, or bytes that are not
/// UTF-8.
pub fn decode_uri_component(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = bytes.get(at + 1..at + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let text = std::str::from_utf8(hex).ok()?;
            decoded.push(u8::from_str_radix(text, 16).ok()?);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_space_is_javascripts() {
        assert!(is_whitespace('\u{FEFF}'));
        assert!(!is_whitespace('\u{85}'));
        assert_eq!(trim("\u{FEFF} a\u{85}\u{3000}"), "a\u{85}");
    }

    #[test]
    fn decoding_refuses_what_decode_uri_component_throws_on() {
        assert_eq!(decode_uri_component("a%2Eb%20c").as_deref(), Some("a.b c"));
        assert_eq!(decode_uri_component("%C3%A9").as_deref(), Some("é"));
        assert_eq!(decode_uri_component("%"), None);
        assert_eq!(decode_uri_component("%zz"), None);
        assert_eq!(decode_uri_component("%+1"), None);
        assert_eq!(decode_uri_component("%C3"), None);
    }
}
