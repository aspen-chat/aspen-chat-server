//! What the parser alone knows of a message's text: which characters were written as a
//! backslash escape or a character reference, so that no spoiler marker is read in them
//! (`markerText.ts`).
//!
//! micromark tells `remarkMarkerText` of each escape and reference as it parses. markdown-rs
//! tells nothing of them, so [`split_literals`] finds them again by reading each text's source
//! beside its value: where the source holds `\|` or `&#124;` and the value a `|`, the `|` was
//! not written as itself.

use crate::syntax::{Extent, Kind, Node, Part, Text, parts_within};

/// The characters a spoiler's markers are spelled with.
const MARKER_CHARACTERS: [char; 4] = ['|', '>', '!', '<'];

/// What stands in [`markers_of`] for a character that opens and closes nothing: U+0000, which
/// no marker holds and no parsed text does (the parser writes it as U+FFFD).
const LITERAL: &str = "\0";

/// A text's value as spoiler markers are looked for in it (`markersOf`): the same length, with a
/// character that can spell a marker but was written as a backslash escape (`\|`) or a
/// character reference (`&#124;`) replaced by U+0000. In a table cell an escaped `\|` stays a
/// `|`, since GFM writes a cell's pipe no other way.
pub fn markers_of(text: &Text) -> &str {
    text.markers.as_deref().unwrap_or(&text.value)
}

/// The text from `from` to `to` (bytes) of `text`'s value, with the same stretch of its markers
/// and parts (`sliceText`), written nowhere known.
pub fn slice_text(text: &Text, from: usize, to: usize) -> Node {
    let sliced = Text {
        value: text.value[from..to].to_owned(),
        markers: text
            .markers
            .as_ref()
            .map(|markers| markers[from..to].to_owned()),
        parts: parts_within(&text.parts, from..to),
    };
    Node::new(Kind::Text(sliced), Extent::default(), Vec::new())
}

/// Adds `added`'s text to the end of `text`'s, markers and parts included (`appendText`).
pub fn append_text(text: &mut Text, added: &Text) {
    let moved = text.value.len();
    text.parts.extend(added.parts.iter().map(|part| Part {
        range: part.range.start + moved..part.range.end + moved,
        holds: part.holds,
    }));
    if text.markers.is_some() || added.markers.is_some() {
        let markers = format!("{}{}", markers_of(text), markers_of(added));
        text.markers = Some(markers);
    }
    text.value.push_str(&added.value);
}

/// Makes each character of a parsed text written as an escape or a reference, and able to spell
/// a marker, a text node of its own whose markers are [`LITERAL`] (`remarkMarkerText`'s
/// `splitLiterals`). Only the ends the pieces share with the text they were cut from are known.
///
/// A text a link or a reference holds is left whole: an autolink and a literal link are written
/// with no escape or reference in them, and `remarkLiteralLinks` replaces every other link with
/// its source, so what the parser knew of its text is never read.
pub fn split_literals(node: &mut Node, source: &str, in_cell: bool) {
    if matches!(node.kind, Kind::Link { .. } | Kind::Named(_)) {
        return;
    }
    let in_cell = in_cell || matches!(node.kind, Kind::TableCell);
    let mut index = 0;
    while index < node.children.len() {
        let child = &mut node.children[index];
        let pieces = match &child.kind {
            Kind::Text(text) => pieces(text, child.extent, source, in_cell),
            _ => {
                split_literals(child, source, in_cell);
                None
            }
        };
        match pieces {
            Some(pieces) => {
                let count = pieces.len();
                node.children.splice(index..=index, pieces);
                index += count;
            }
            None => index += 1,
        }
    }
}

/// `text` cut at each character it holds written as an escape or a reference that can spell a
/// marker, or `None` when it holds none.
fn pieces(text: &Text, extent: Extent, source: &str, in_cell: bool) -> Option<Vec<Node>> {
    let written = source.get(extent.start?..extent.end?)?;
    let literal = literal_positions(&text.value, written, in_cell);
    if literal.is_empty() {
        return None;
    }
    let mut pieces = Vec::new();
    let mut at = 0;
    for position in literal {
        if position > at {
            pieces.push(Node::text(&text.value[at..position]));
        }
        let mut piece = Node::text(&text.value[position..=position]);
        if let Some(piece) = piece.as_text_mut() {
            piece.markers = Some(LITERAL.to_owned());
        }
        pieces.push(piece);
        at = position + 1;
    }
    if at < text.value.len() {
        pieces.push(Node::text(&text.value[at..]));
    }
    let last = pieces.len() - 1;
    for (index, piece) in pieces.iter_mut().enumerate() {
        piece.extent = Extent {
            start: if index == 0 { extent.start } else { None },
            end: if index == last { extent.end } else { None },
        };
    }
    Some(pieces)
}

/// Where in `value` a character that can spell a marker was `written` as a backslash escape or
/// a character reference, in order, as byte offsets; an escaped `|` in a table cell is not one.
///
/// `written` is the source the parser made `value` of. They are read line by line. Each line of
/// the value is the rest of a line of the source after what opens it (a quote's `>`, a list
/// item's indent, the indent the paragraph strips), with each escape and reference decoded and
/// the white space ending it left out, so where a line of the value starts in the source is the
/// one place among its leading spaces, tabs, and `>` from which the source decodes to it.
fn literal_positions(value: &str, written: &str, in_cell: bool) -> Vec<usize> {
    let mut literal = Vec::new();
    let (mut at, mut from) = (0, 0);
    loop {
        let opening = written[at..]
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t' | b'>'))
            .count();
        let line =
            (0..=opening).find_map(|skip| read_line(value, from, written, at + skip, in_cell));
        let Some(line) = line else {
            debug_assert!(false, "{value:?} is not read from {written:?}");
            return Vec::new();
        };
        literal.extend(line.literal);
        (at, from) = (line.written_end, line.value_end);
        if from == value.len() {
            return literal;
        }
    }
}

/// A line of a text's value, as [`read_line`] reads it from its source.
struct Line {
    written_end: usize,
    value_end: usize,
    literal: Vec<usize>,
}

/// The line of `value` from `from`, read from `written` from `at`, through its line ending or
/// to the value's end; `None` when `written` from there does not decode to it.
fn read_line(value: &str, from: usize, written: &str, at: usize, in_cell: bool) -> Option<Line> {
    let (mut at, mut from) = (at, from);
    let mut literal = Vec::new();
    loop {
        let Some(expected) = value[from..].chars().next() else {
            // The value ends. A text's source ends with it, but for white space the parser
            // strips from a line's end.
            let rest = written[at..].bytes().all(|b| matches!(b, b' ' | b'\t'));
            return rest.then_some(Line {
                written_end: at,
                value_end: from,
                literal,
            });
        };
        if expected == '\n' || expected == '\r' {
            // The parser strips the white space before a line ending.
            at += written[at..]
                .bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            if !written[at..].starts_with(expected) {
                return None;
            }
            at += 1;
            from += 1;
            if expected == '\n' || !value[from..].starts_with('\n') {
                return Some(Line {
                    written_end: at,
                    value_end: from,
                    literal,
                });
            }
            continue;
        }
        let rest = &written[at..];
        if let Some(escaped) = rest
            .strip_prefix('\\')
            .and_then(|after| after.chars().next())
            && escaped.is_ascii_punctuation()
            && escaped == expected
        {
            if MARKER_CHARACTERS.contains(&escaped) && !(in_cell && escaped == '|') {
                literal.push(from);
            }
            at += 2;
            from += 1;
            continue;
        }
        if rest.starts_with('&')
            && let Some((length, decoded)) = reference(rest)
            && value[from..].starts_with(&decoded)
        {
            literal.extend(
                decoded
                    .char_indices()
                    .filter(|(_, c)| MARKER_CHARACTERS.contains(c))
                    .map(|(offset, _)| from + offset),
            );
            at += length;
            from += decoded.len();
            continue;
        }
        // The parser writes U+0000 as U+FFFD.
        if rest.starts_with('\0') && expected == '\u{FFFD}' {
            at += 1;
            from += expected.len_utf8();
            continue;
        }
        if !rest.starts_with(expected) {
            return None;
        }
        at += expected.len_utf8();
        from += expected.len_utf8();
    }
}

/// The character reference `text` starts with, as its length in bytes and what it stands for:
/// `&name;` of HTML's names, `&#` and up to seven digits, or `&#x` and up to six hexadecimal
/// digits, and `;`, as CommonMark reads one.
fn reference(text: &str) -> Option<(usize, String)> {
    let body = text.strip_prefix('&')?;
    let (digits, radix, max, prefix) = match body.strip_prefix('#') {
        Some(numeric) => match numeric.strip_prefix(['x', 'X']) {
            Some(hexadecimal) => (hexadecimal, 16, 6, 3),
            None => (numeric, 10, 7, 2),
        },
        None => (body, 0, 31, 1),
    };
    let length = digits
        .bytes()
        .take_while(|b| match radix {
            16 => b.is_ascii_hexdigit(),
            10 => b.is_ascii_digit(),
            _ => b.is_ascii_alphanumeric(),
        })
        .count();
    if length == 0 || length > max || digits.as_bytes().get(length) != Some(&b';') {
        return None;
    }
    let name = &digits[..length];
    let decoded = match radix {
        0 => markdown::decode_named(name, true)?,
        _ => markdown::decode_numeric(name, radix),
    };
    Some((prefix + length + 1, decoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_escapes_and_references_on_every_line() {
        assert_eq!(literal_positions("a|b", "a\\|b", false), vec![1]);
        assert_eq!(literal_positions("a|b", "a\\|b", true), Vec::<usize>::new());
        assert_eq!(
            literal_positions("a||b", "a&#124;&vert;b", false),
            vec![1, 2]
        );
        assert_eq!(literal_positions("a\n>b", "a\n> \\>b", false), vec![2]);
        assert_eq!(literal_positions("a\n>b", "a  \n  > &gt;b", false), vec![2]);
        assert_eq!(literal_positions("a\r\n!", "a \r\n\\!", false), vec![3]);
        assert_eq!(literal_positions("|*", "|\\*", false), Vec::<usize>::new());
        assert_eq!(
            literal_positions("a&bogus;", "a&bogus;", false),
            Vec::<usize>::new()
        );
    }
}
