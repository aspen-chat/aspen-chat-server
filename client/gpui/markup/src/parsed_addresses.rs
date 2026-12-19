//! The addresses GitHub's Markdown finds in text once it is parsed, where the parser starts none:
//! after a bracket nothing closes yet, say (`mdast-util-gfm-autolink-literal`'s transform, which
//! `remark-gfm` runs).

use crate::js;
use crate::syntax::{Extent, Kind, Node, split_at, written_length};
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

/// Makes a link of each address in the text of `tree`, the message `source`, but in what is a link
/// already.
///
/// What a text's pieces hold between its ends is known to be written where it stands only when the
/// text was written as it reads, with no escape, character reference, or quote's mark in it.
pub fn link(node: &mut Node, source: &str) {
    if matches!(node.kind, Kind::Link { .. } | Kind::Named(_)) {
        return;
    }
    let mut index = 0;
    while index < node.children.len() {
        let child = &mut node.children[index];
        let pieces = match child.as_text() {
            Some(text) => split_at(
                &text.value,
                addresses_in(&text.value)
                    .into_iter()
                    .map(|found| (found.range.clone(), link_to(&found, &text.value))),
            )
            .map(|mut pieces| {
                place(&mut pieces, child.extent, &text.value, source);
                pieces
            }),
            None => {
                link(child, source);
                None
            }
        };
        index += match pieces {
            Some(pieces) => {
                let count = pieces.len();
                node.children.splice(index..=index, pieces);
                count
            }
            None => 1,
        };
    }
}

/// Where the email addresses in `text` are.
pub fn emails_in(text: &str) -> impl Iterator<Item = Range<usize>> {
    addresses_in(text)
        .into_iter()
        .filter(|found| found.scheme == "mailto:")
        .map(|found| found.range)
}

/// An address in a text.
struct Address {
    range: Range<usize>,
    /// What its link has before the address as written.
    scheme: &'static str,
}

fn link_to(found: &Address, value: &str) -> Node {
    let written = &value[found.range.clone()];
    let url = format!("{}{written}", found.scheme);
    let children = vec![Node::text(written)];
    Node::new(Kind::Link { url, title: None }, Extent::default(), children)
}

/// Says where each of `pieces` was written, which together are `value`, written at `extent`. A link
/// that is not the text it was written as is written nowhere known, as its words then are its own.
fn place(pieces: &mut [Node], extent: Extent, value: &str, source: &str) {
    if let (Some(start), Some(end)) = (extent.start, extent.end)
        && source.get(start..end) == Some(value)
    {
        let mut at = start;
        for piece in pieces {
            let end = at + written_length(piece);
            piece.extent = Extent {
                start: Some(at),
                end: Some(end),
            };
            if let Some(words) = piece.children.first_mut() {
                words.extent = piece.extent;
            }
            at = end;
        }
        return;
    }
    if let Some(Node {
        kind: Kind::Text(_),
        extent: first,
        ..
    }) = pieces.first_mut()
    {
        first.start = extent.start;
    }
    if let Some(Node {
        kind: Kind::Text(_),
        extent: last,
        ..
    }) = pieces.last_mut()
    {
        last.end = extent.end;
    }
}

/// The addresses in `text`, in order: the web addresses, and then the email addresses in what they
/// leave, each stretch of which is a text of its own.
fn addresses_in(text: &str) -> Vec<Address> {
    let mut found = Vec::new();
    let mut from = 0;
    for web in web_addresses_in(text) {
        emails_within(text, from..web.range.start, &mut found);
        from = web.range.end;
        found.push(web);
    }
    emails_within(text, from..text.len(), &mut found);
    found
}

/// Whether an address may start after what `before` ends with.
fn may_follow(before: &str) -> bool {
    static PUNCTUATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{P}\p{S}]$").expect("the pattern is fixed"));
    let Some(c) = before.chars().next_back() else {
        return true;
    };
    // The rule reads one UTF-16 unit, and neither of a character's two is punctuation.
    js::is_whitespace(c)
        || c.is_ascii_punctuation()
        || !c.is_ascii() && c.len_utf16() == 1 && PUNCTUATION.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Finds the email addresses in `text` at `within`, which holds no web address.
fn emails_within(text: &str, within: Range<usize>, found: &mut Vec<Address>) {
    let stretch = &text[within.clone()];
    let bytes = stretch.as_bytes();
    let mut from = 0;
    for (sign, _) in stretch.match_indices('@') {
        if sign < from {
            continue;
        }
        let name = bytes[from..sign]
            .iter()
            .rev()
            .take_while(|b| is_word(**b) || matches!(b, b'-' | b'.' | b'+'))
            .count();
        let start = (sign - name..sign).find(|at| {
            let before = &stretch[..*at];
            !before.ends_with('/') && may_follow(before)
        });
        let (Some(start), Some(end)) = (start, domain_end(bytes, sign + 1)) else {
            continue;
        };
        found.push(Address {
            range: within.start + start..within.start + end,
            scheme: "mailto:",
        });
        from = end;
    }
}

/// Where the domain of an email address at `start` ends: two labels or more, the last ending in a
/// letter.
fn domain_end(bytes: &[u8], start: usize) -> Option<usize> {
    let label_end = |start: usize| {
        let label = bytes.get(start..).unwrap_or_default();
        let length = label.iter().take_while(|b| is_word(**b) || **b == b'-');
        Some(start + length.count()).filter(|end| *end > start)
    };
    let first = label_end(start)?;
    let mut end = first;
    while bytes.get(end) == Some(&b'.')
        && let Some(next) = label_end(end + 1)
    {
        end = next;
    }
    (end > first && bytes[end - 1].is_ascii_alphabetic()).then_some(end)
}

/// Whether `byte` is one of JavaScript's `\w`.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The `https://`, `http://`, and `www.` addresses in `text`, in order.
fn web_addresses_in(text: &str) -> Vec<Address> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let prefix = ["https://", "http://", "www."].into_iter().find(|prefix| {
            bytes
                .get(at..at + prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
        });
        let Some(prefix) = prefix.filter(|_| may_follow(&text[..at])) else {
            at += 1;
            continue;
        };
        let is_www = prefix == "www.";
        let domain = if is_www { at } else { at + prefix.len() };
        let path = domain
            + bytes[domain..]
                .iter()
                .take_while(|b| is_word(**b) || matches!(b, b'-' | b'.'))
                .count();
        if !is_domain(&text[domain..path]) {
            // Only these may start an address in the rest of a refused domain: a `www` that is all
            // of the label before the last, and an `http` or `https` at the end.
            let www = text[domain..path]
                .rfind('.')
                .map_or(path, |dot| domain + dot);
            at = (at + 1).max(www.saturating_sub(3).min(path.saturating_sub(5)));
            at = text.ceil_char_boundary(at);
            continue;
        }
        let end = path
            + text[path..]
                .find([' ', '\t', '\r', '\n'])
                .unwrap_or(text.len() - path);
        let length = without_trail(&text[domain..end]);
        if length > 0 {
            found.push(Address {
                range: at..domain + length,
                scheme: if is_www { "http://" } else { "" },
            });
        }
        at = end;
    }
    found
}

/// Whether `text` may be a web address's domain: two labels or more, the last two each empty or
/// with a letter or digit and no `_`.
fn is_domain(text: &str) -> bool {
    let mut labels = text.rsplit('.');
    let may_be = |label: &str| {
        label.is_empty() || !label.contains('_') && label.bytes().any(|b| b.is_ascii_alphanumeric())
    };
    labels.next().is_some_and(may_be) && labels.next().is_some_and(may_be)
}

/// How long `address` is without the punctuation that ends it, but for a `)` whose `(` it holds.
fn without_trail(address: &str) -> usize {
    let kept = address
        .trim_end_matches([
            '!', '"', '&', '\'', ')', ',', '.', ':', ';', '<', '>', '?', ']', '}',
        ])
        .len();
    let count = |c: char| address[..kept].matches(c).count();
    address[kept..]
        .match_indices(')')
        .take(count('(').saturating_sub(count(')')))
        .last()
        .map_or(kept, |(at, _)| kept + at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<&str> {
        let found = addresses_in(text);
        found.iter().map(|a| &text[a.range.clone()]).collect()
    }

    #[test]
    fn an_email_address_starts_after_white_space_or_punctuation() {
        assert_eq!(found("[a+b.c@d.example"), ["a+b.c@d.example"]);
        assert_eq!(found("/a.b@c.example"), ["b@c.example"]);
        assert_eq!(found("é.b@c.example"), ["b@c.example"]);
        for none in [
            "éa@b.example",
            "ªa@b.example",
            "😀a@b.example",
            "/a@b.example",
        ] {
            assert!(found(none).is_empty(), "{none}");
        }
    }

    #[test]
    fn an_email_address_s_domain_ends_in_a_letter() {
        assert_eq!(found("a@b_c.d-e.example."), ["a@b_c.d-e.example"]);
        for none in ["a@b", "a@b.1", "a@b.c-", "a@b.c_", "a@.b", "@b.c", "a@b..c"] {
            assert!(found(none).is_empty(), "{none}");
        }
    }

    #[test]
    fn web_addresses_are_found_before_email_addresses() {
        assert_eq!(
            found("[é@b.example@a.b-https://d.example/e]"),
            ["https://d.example/e"]
        );
        assert_eq!(
            found("(https://a.example/(b)?c=d@e.example). f@g.example"),
            ["https://a.example/(b)?c=d@e.example", "f@g.example"]
        );
        assert_eq!(found("ahttps://a.example/?b@c.example"), ["b@c.example"]);
    }

    /// An address may start within a domain that is refused.
    #[test]
    fn a_refused_domain_is_read_for_another() {
        for (text, address) in [
            ("https://_www.a/b@c.example", "www.a/b@c.example"),
            ("www._www.a.b/c@d.example", "www._www.a.b/c@d.example"),
            ("https://http://a.b/c@d.example", "http://a.b/c@d.example"),
            ("www.a_https://a.b/c@d.example", "https://a.b/c@d.example"),
            ("https://a/?b@c.example", "b@c.example"),
            ("https://é/?b@c.example", "b@c.example"),
        ] {
            assert_eq!(found(text), [address], "{text}");
        }
    }

    #[test]
    fn pieces_say_where_they_were_written() {
        let extents = |source: &str| {
            let mut tree = crate::syntax::parsed(source);
            link(&mut tree, source);
            let pieces = &tree.children[0].children;
            let extents = pieces
                .iter()
                .map(|piece| (piece.extent.start, piece.extent.end));
            extents.collect::<Vec<_>>()
        };
        assert_eq!(
            extents("[ a@b.example c"),
            [
                (Some(0), Some(2)),
                (Some(2), Some(13)),
                (Some(13), Some(15))
            ]
        );
        assert_eq!(
            extents(r"[\* a@b.example c"),
            [(Some(0), None), (None, None), (None, Some(17))]
        );
    }

    /// Were an address read again from each place in it, these would not end in a test's time.
    #[test]
    fn long_text_is_read_once() {
        let n = 200_000;
        for (start, repeated) in [
            ("https://a.example/", "."),
            ("https://a", "_"),
            ("", "www."),
            ("", "_www."),
            ("", "_www.a_"),
            ("", "https://"),
            ("", "a@b"),
            ("", "a@b."),
            ("", "/a."),
            ("é", "a"),
        ] {
            let text = start.to_owned() + &repeated.repeat(n / repeated.len());
            addresses_in(&(text.clone() + "_"));
            addresses_in(&(text + "@b.example"));
        }
    }
}
