//! The addresses GitHub's Markdown takes from a message's text with no markup around them
//! (`https://…`, `www.…`, `kate@example.com`), where the clients' parser does
//! (`micromark-extension-gfm-autolink-literal`). pulldown-cmark has no such construct, so what it
//! reads as markup in one (`https://x.example/a_b_*c*`) the clients show as written.

use super::{is_js_whitespace, is_punctuation, is_symbol};
use pulldown_cmark::{Event, Tag, TagEnd};
use std::borrow::Cow;
use std::ops::Range;

/// An address in the text of a message, by where it is in the source.
#[derive(PartialEq)]
pub(super) struct Literal {
    pub source: Range<usize>,
    pub is_email: bool,
}

/// How many times [`read`] looks through a message at most.
const MAX_READINGS: usize = 4;

/// The addresses in `content`, in order, and `content` for pulldown-cmark to read, byte for byte as
/// long: with them [`masked`], and [`adapted`].
///
/// Where the addresses are and where the markup is depend on each other: an address is no markup,
/// and markup holds no address. So `content` is read again with the addresses found masked while
/// that finds others, such as one hidden by the link an address's `[` seems to open. Each reading
/// settles at least one more such address, and what [`MAX_READINGS`] leave unsettled stays as the
/// last one had it.
pub(super) fn read(content: &str) -> (Vec<Literal>, Cow<'_, str>) {
    let content = adapted(content);
    let mut literals = find(&content);
    let mut text = masked(&content, &literals);
    for _ in 1..MAX_READINGS {
        // Nothing in the addresses was markup, so it would be read as it was.
        if matches!(text, Cow::Borrowed(_)) {
            break;
        }
        let again = find(&text);
        if again == literals {
            break;
        }
        literals = again;
        text = masked(&content, &literals);
    }
    let text = match text {
        Cow::Owned(text) => Cow::Owned(text),
        Cow::Borrowed(_) => content,
    };
    (literals, text)
}

/// `content` with the characters pulldown-cmark takes otherwise than the clients' parser replaced by
/// ones of the same length it takes as that does:
///
/// - A carriage return alone by a line feed: Markdown ends a line at either, and pulldown-cmark not
///   at every such carriage return.
/// - U+0085 by a letter and U+FEFF by a space, as JavaScript's `\s` has them.
/// - What is punctuation or a symbol past U+FFFF, such as most emoji, by an ideograph, since the
///   clients' parser reads a character there as the two halves of UTF-16's pair, neither of them
///   punctuation. Each has an ideograph of its own, so no two labels become one.
fn adapted(content: &str) -> Cow<'_, str> {
    if content.bytes().all(|byte| byte.is_ascii() && byte != b'\r') {
        return Cow::Borrowed(content);
    }
    let mut characters = content.chars().peekable();
    let mut text = String::with_capacity(content.len());
    while let Some(c) = characters.next() {
        text.push(match c {
            '\r' if characters.peek() != Some(&'\n') => '\n',
            '\u{85}' => '\u{e6}',
            '\u{feff}' => '\u{3000}',
            '\u{10000}'..='\u{1ffff}' if is_symbol(c) => {
                char::from_u32(u32::from(c) + 0x1_0000).unwrap_or(c)
            }
            _ => c,
        });
    }
    Cow::Owned(text)
}

/// The addresses in `content`, in order, where its markup is read as though there were none.
///
/// Only the text between markup is looked through.
fn find(content: &str) -> Vec<Literal> {
    let mut found: Vec<Literal> = Vec::new();
    // `www.` too is told by its dot, and nearly every message has a dot, so only these are asked.
    if !content.contains("://") && !content.contains('@') && !has_www(content) {
        return found;
    }
    let mut search = Search {
        content,
        open_brackets: 0,
        line_start: true,
        cell: Cell::None,
        read_to: 0,
        refused_to: 0,
    };
    // How many elements are open whose text is none of the message's: code, and named links, which
    // are shown as they were written.
    let mut inside = 0;
    for (event, range) in super::parser(content).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                let is_inline = is_inline(&tag);
                let is_passed_over = matches!(
                    tag,
                    Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::Link { .. } | Tag::Image { .. }
                );
                if inside > 0 || (is_passed_over && range.start >= search.read_to) {
                    inside += 1;
                } else if !is_inline {
                    search.cell = if matches!(tag, Tag::TableCell) {
                        Cell::Unread
                    } else {
                        Cell::None
                    };
                    search.open_brackets = 0;
                    search.line_start = true;
                }
            }
            Event::End(end) => {
                if inside > 0 {
                    inside -= 1;
                    search.line_start = false;
                } else if !is_inline_end(end) {
                    // Text after a table in a list item may start no block of its own.
                    search.cell = Cell::None;
                    search.open_brackets = 0;
                    search.line_start = true;
                }
            }
            _ if inside > 0 => {}
            Event::Text(text) => {
                if content.get(range.clone()) == Some(&*text) {
                    search.text(range, &mut found);
                }
                search.line_start = false;
            }
            Event::SoftBreak | Event::HardBreak => search.line_start = true,
            _ => search.line_start = false,
        }
    }
    found
}

/// `content` with the characters of each of `literals` that can be markup replaced by others, byte
/// for byte, so that pulldown-cmark reads an address as a word and [`find`] reads the same address
/// again: by punctuation in a web address, in which a letter could begin an email address, and by a
/// letter in an email address. A `|` stays, since it ends a table's cell in an address too.
fn masked<'a>(content: &'a str, literals: &[Literal]) -> Cow<'a, str> {
    const MARKUP: &[char] = &['*', '_', '~', '`', '\\', '&', '[', ']', '!', ')'];
    let mut masked = String::new();
    let mut copied = 0;
    for literal in literals {
        let Range { start, mut end } = literal.source.clone();
        // The backslash an address ends with escapes a parenthesis after it.
        if content[start..end].ends_with('\\') && content[end..].starts_with(')') {
            end += 1;
        }
        let written = &content[start..end];
        if written.contains(MARKUP) {
            masked.push_str(&content[copied..start]);
            masked.push_str(&written.replace(MARKUP, if literal.is_email { "x" } else { "$" }));
            copied = end;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(content);
    }
    masked.push_str(&content[copied..]);
    Cow::Owned(masked)
}

fn has_www(content: &str) -> bool {
    let bytes = content.as_bytes();
    content
        .match_indices('.')
        .any(|(dot, _)| dot >= 3 && bytes[dot - 3..dot].eq_ignore_ascii_case(b"www"))
}

/// Whether `tag` stands in a line of text, so a bracket opened before it is still open after it.
fn is_inline(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript
            | Tag::Link { .. }
            | Tag::Image { .. }
    )
}

fn is_inline_end(end: TagEnd) -> bool {
    matches!(
        end,
        TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::Link
            | TagEnd::Image
    )
}

/// The table cell [`find`] is in, which an address is read no further than.
#[derive(Clone, Copy)]
enum Cell {
    None,
    Unread,
    EndsAt(usize),
}

/// Where [`find`] is in a message.
struct Search<'a> {
    content: &'a str,
    /// The `[`s of this paragraph that nothing closes yet. No address starts after one, since a
    /// link's text may follow it.
    open_brackets: usize,
    /// Whether the next text is first on its line, whatever mark of a quote it is after.
    line_start: bool,
    cell: Cell,
    /// Where the last address ended, or the last text that is none did.
    read_to: usize,
    /// Where the last domain that makes no address ended. None of it is read again.
    refused_to: usize,
}

impl Search<'_> {
    fn text(&mut self, source: Range<usize>, found: &mut Vec<Literal>) {
        let bytes = self.content.as_bytes();
        let mut at = source.start.max(self.read_to);
        // What a backslash escapes is none of an address, and opens and closes nothing.
        if at == source.start && at > self.read_to && bytes[at - 1] == b'\\' {
            at += 1;
        }
        while at < source.end {
            let byte = bytes[at];
            match byte {
                b'[' => self.open_brackets += 1,
                b']' => self.open_brackets = self.open_brackets.saturating_sub(1),
                _ if self.open_brackets == 0 && is_email_byte(byte) => {
                    let previous = if at == source.start && self.line_start {
                        None
                    } else {
                        self.content[..at].chars().next_back()
                    };
                    let text = &self.content[..self.end_of_cell(at)];
                    let literal = match email_end(text, at, previous) {
                        Some(end) => Some((end, true)),
                        None if at >= self.refused_to => self
                            .web_address_end(text, at, previous)
                            .map(|end| (end, false)),
                        None => None,
                    };
                    if let Some((end, is_email)) = literal {
                        found.push(Literal {
                            source: at..end,
                            is_email,
                        });
                        self.read_to = end;
                        at = end;
                        continue;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        self.read_to = self.read_to.max(source.end.min(at));
    }

    /// Where the cell `from` is in ends, or the message outside a table.
    fn end_of_cell(&mut self, from: usize) -> usize {
        let bytes = self.content.as_bytes();
        match self.cell {
            Cell::None => bytes.len(),
            Cell::EndsAt(end) => end,
            Cell::Unread => {
                let end = (from..bytes.len())
                    .find(|at| {
                        bytes[*at] == b'\n' || (bytes[*at] == b'|' && bytes[at - 1] != b'\\')
                    })
                    .unwrap_or(bytes.len());
                self.cell = Cell::EndsAt(end);
                end
            }
        }
    }

    /// Where the `http://`, `https://`, or `www.` address at `at` ends.
    fn web_address_end(&mut self, text: &str, at: usize, previous: Option<char>) -> Option<usize> {
        let domain = domain_start(text, at, previous)?;
        let mut trail = Trail { text, goes_on: 0 };
        match domain_end(text, domain, &mut trail) {
            Ok(path) => Some(path_end(text, path, &mut trail)),
            Err(end) => {
                self.refused_to = end;
                None
            }
        }
    }
}

/// Whether `byte` may be in the part of an email address before its `@`.
fn is_email_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.' | b'_')
}

/// Where the email address at `at` ends.
fn email_end(text: &str, at: usize, previous: Option<char>) -> Option<usize> {
    if previous.is_some_and(|c| c == '/' || (c.is_ascii() && is_email_byte(c as u8))) {
        return None;
    }
    let bytes = text.as_bytes();
    let sign = at
        + bytes[at..]
            .iter()
            .take_while(|b| is_email_byte(**b))
            .count();
    if bytes.get(sign) != Some(&b'@') {
        return None;
    }
    let mut end = sign + 1;
    let mut dotted = false;
    while let Some(&byte) = bytes.get(end) {
        if byte == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric) {
            dotted = true;
        } else if !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'_') {
            break;
        }
        end += 1;
    }
    (dotted && bytes[end - 1].is_ascii_alphabetic()).then_some(end)
}

/// Where the domain of the `http://`, `https://`, or `www.` address at `at` starts.
fn domain_start(text: &str, at: usize, previous: Option<char>) -> Option<usize> {
    let starts = |prefix: &str| {
        text.as_bytes()
            .get(at..at + prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
    };
    if starts("www.") {
        let may_follow = previous.is_none_or(|c| {
            matches!(
                c,
                '(' | '*' | '_' | '[' | ']' | '~' | '\t' | '\n' | '\r' | ' '
            )
        });
        (may_follow && at + 4 < text.len()).then_some(at)
    } else {
        let scheme = ["https://", "http://"].into_iter().find(|s| starts(s))?;
        let domain = at + scheme.len();
        let begins = text[domain..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_ascii_control() && !is_js_whitespace(c) && !is_punctuation(c));
        (begins && previous.is_none_or(|c| !c.is_ascii_alphabetic())).then_some(domain)
    }
}

/// Where the domain at `from` ends: at white space, or at punctuation but for a hyphen, and a dot
/// or a `_` that more follows. `Err` with its end for one with a `_` in either of its last two labels.
fn domain_end(text: &str, from: usize, trail: &mut Trail<'_>) -> Result<usize, usize> {
    let (mut in_last, mut in_one_before) = (false, false);
    let mut end = from;
    for (offset, c) in text[from..].char_indices() {
        let at = from + offset;
        match c {
            '.' | '_' if trail.ends_at(at) => break,
            '.' => (in_one_before, in_last) = (in_last, false),
            '_' => in_last = true,
            '-' => {}
            _ if is_js_whitespace(c) || is_punctuation(c) => break,
            _ => {}
        }
        end = at + c.len_utf8();
    }
    if end > from && !in_last && !in_one_before {
        Ok(end)
    } else {
        Err(end)
    }
}

/// Where the path at `from` ends: at white space, at a `<`, or before punctuation that only those
/// follow, but for a `)` whose `(` it holds.
fn path_end(text: &str, from: usize, trail: &mut Trail<'_>) -> usize {
    let mut open = 0usize;
    for (offset, c) in text[from..].char_indices() {
        let at = from + offset;
        match c {
            '(' => open += 1,
            ')' if open > 0 => open -= 1,
            '!' | '"' | '&' | '\'' | ')' | '*' | ',' | '.' | ':' | ';' | '<' | '?' | ']' | '_'
            | '~'
                if trail.ends_at(at) =>
            {
                return at;
            }
            _ if is_js_whitespace(c) => return at,
            _ => {}
        }
    }
    text.len()
}

/// Asks whether punctuation is the end of an address.
struct Trail<'a> {
    text: &'a str,
    /// The address goes on at least to here, so what is before it is asked about once.
    goes_on: usize,
}

impl Trail<'_> {
    /// Whether there is only punctuation, character references (`&amp;`), and then white space or a
    /// `<` from `at` on.
    fn ends_at(&mut self, from: usize) -> bool {
        if from < self.goes_on {
            return false;
        }
        let bytes = self.text.as_bytes();
        let mut at = from;
        loop {
            match bytes.get(at) {
                None | Some(b'<') => return true,
                Some(
                    b'!' | b'"' | b'\'' | b')' | b'*' | b',' | b'.' | b':' | b';' | b'?' | b'_'
                    | b'~',
                ) => at += 1,
                Some(b'&') => {
                    let name = bytes[at + 1..]
                        .iter()
                        .take_while(|b| b.is_ascii_alphabetic())
                        .count();
                    at += 1 + name;
                    if name == 0 || bytes.get(at) != Some(&b';') {
                        break;
                    }
                    at += 1;
                }
                Some(b']') => {
                    at += 1;
                    if matches!(bytes.get(at), Some(b'(' | b'[')) {
                        return true;
                    }
                }
                Some(_) => {
                    if self.text[at..].chars().next().is_some_and(is_js_whitespace) {
                        return true;
                    }
                    break;
                }
            }
        }
        self.goes_on = at.max(from + 1);
        false
    }
}

/// The email addresses in `text`, a stretch of text with neither markup nor one of [`find`]'s
/// addresses in it, which the clients look for once a message is parsed
/// (`mdast-util-gfm-autolink-literal`): after a bracket, say, where [`find`] takes none.
pub(crate) fn emails_in_parsed(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    if !text.contains('@') {
        return found;
    }
    let bytes = text.as_bytes();
    let mut addresses = web_addresses_in_parsed(text).into_iter().peekable();
    // Where the last web address ended, which an email address may start right after.
    let mut after_address = 0;
    for (sign, _) in text.match_indices('@') {
        while let Some(address) = addresses.next_if(|address| address.end <= sign) {
            after_address = address.end;
        }
        if addresses
            .peek()
            .is_some_and(|address| address.start <= sign)
        {
            continue;
        }
        let from = found.last().map_or(0, |email| email.end).max(after_address);
        if sign < from {
            continue;
        }
        let run = sign
            - bytes[from..sign]
                .iter()
                .rev()
                .take_while(|b| is_email_byte(**b))
                .count();
        let start = (run..sign).find(|at| {
            *at == after_address
                || text[..*at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c != '/' && (is_js_whitespace(c) || is_punctuation(c)))
        });
        let Some(start) = start else { continue };
        // It holds nothing of the web address after it.
        let bytes = &bytes[..addresses.peek().map_or(text.len(), |next| next.start)];
        let is_label = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
        let label = |at: usize| {
            let label = bytes.get(at..).unwrap_or_default();
            label.iter().take_while(|b| is_label(b)).count()
        };
        let mut end = sign + 1 + label(sign + 1);
        let mut dots = 0;
        while end > sign + 1 && bytes.get(end) == Some(&b'.') && label(end + 1) > 0 {
            end += 1 + label(end + 1);
            dots += 1;
        }
        if dots > 0 && bytes[end - 1].is_ascii_alphabetic() {
            found.push(start..end);
        }
    }
    found
}

/// The web addresses the clients take out of `text` before they look for email addresses in it.
fn web_addresses_in_parsed(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let scheme = ["https://", "http://", "www."].into_iter().find(|scheme| {
            bytes
                .get(at..at + scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
        });
        let follows = || {
            text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| is_js_whitespace(c) || is_punctuation(c))
        };
        let Some(scheme) = scheme.filter(|_| follows()) else {
            at += 1;
            continue;
        };
        let domain = if scheme == "www." {
            at
        } else {
            at + scheme.len()
        };
        let path = domain
            + bytes[domain..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
                .count();
        if !is_correct_domain(&text[domain..path]) {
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
        found.push(at..domain + without_trail(&text[domain..end]));
        at = end;
    }
    found
}

fn is_correct_domain(domain: &str) -> bool {
    let mut labels = domain.rsplit('.');
    let is_label = |label: &str| {
        label.is_empty()
            || (!label.contains('_') && label.bytes().any(|b| b.is_ascii_alphanumeric()))
    };
    match (labels.next(), labels.next()) {
        (Some(last), Some(before)) => is_label(last) && is_label(before),
        _ => false,
    }
}

/// How long `address` is without the punctuation that ends it, but for a `)` whose `(` it holds.
fn without_trail(address: &str) -> usize {
    let kept = address
        .trim_end_matches([
            '!', '"', '&', '\'', ')', ',', '.', ':', ';', '<', '>', '?', ']', '}',
        ])
        .len();
    let count = |c: u8| {
        address.as_bytes()[..kept]
            .iter()
            .filter(|b| **b == c)
            .count()
    };
    let unclosed = count(b'(').saturating_sub(count(b')'));
    address[kept..]
        .match_indices(')')
        .take(unclosed)
        .last()
        .map_or(kept, |(at, _)| kept + at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(content: &str) -> Vec<&str> {
        find(content)
            .iter()
            .map(|literal| &content[literal.source.clone()])
            .collect()
    }

    #[test]
    fn an_address_is_read_as_written_up_to_the_punctuation_after_it() {
        assert_eq!(
            found(r"https://x.example/a\_b*c*&amp;d. www.y.example/(a)) HTTP://z.example/`a`"),
            [
                r"https://x.example/a\_b*c*&amp;d",
                "www.y.example/(a)",
                "HTTP://z.example/`a`"
            ]
        );
        assert_eq!(found("*https://x.example/a*"), ["https://x.example/a"]);
        assert_eq!(found("> www.x.example\n>www.y.example").len(), 2);
        assert_eq!(
            found("https://x.example/a&amp;&copy; b"),
            ["https://x.example/a"]
        );
    }

    #[test]
    fn none_is_in_code_or_a_named_link_or_after_an_open_bracket() {
        for content in [
            "`https://x.example`",
            "    https://x.example",
            "[https://x.example](https://y.example)",
            "[a https://x.example",
            r"awww.x.example ahttps://x.example",
            "https://x_y.example",
        ] {
            assert!(found(content).is_empty(), "{content}");
        }
        assert_eq!(found("[a] https://x.example"), ["https://x.example"]);
        assert_eq!(found(r"\[ https://x.example"), ["https://x.example"]);
    }

    #[test]
    fn a_table_s_cell_ends_an_address() {
        assert_eq!(
            found("| https://x.example/a|b |\n|-|-|"),
            ["https://x.example/a"]
        );
    }

    #[test]
    fn email_addresses_are_found_before_and_after_parsing() {
        assert_eq!(
            found("a_b+c@x.example /d@x.example e@x.1 @f.example"),
            ["a_b+c@x.example"]
        );
        let emails = |text: &str| -> Vec<String> {
            emails_in_parsed(text)
                .into_iter()
                .map(|range| text[range].to_owned())
                .collect()
        };
        assert_eq!(emails("[a@x.example b@y"), ["a@x.example"]);
        assert_eq!(emails("/a.b@x.example"), ["b@x.example"]);
        assert!(emails("https://x.example/a@y.example").is_empty());
        assert!(emails("[é@x.example@a.y-https://z.example").is_empty());
        assert_eq!(emails("zhttps://x.example/a:b@y.example"), ["b@y.example"]);
        // A web address may start within a domain that is refused.
        assert!(emails("https://_www.a/?b@c.example").is_empty());
        assert!(emails("https://http://a.b/?c@d.example").is_empty());
        assert_eq!(emails("https://é/?b@c.example"), ["b@c.example"]);
    }

    #[test]
    fn markup_in_an_address_hides_none_after_it() {
        let content =
            "https://a.example![b](https://d.example/c&amp;d \"t\") [a](https://d.example/b\\) e";
        let (literals, text) = read(content);
        let found: Vec<_> = literals
            .iter()
            .map(|literal| &content[literal.source.clone()])
            .collect();
        assert_eq!(
            found,
            [
                "https://a.example![b",
                "https://d.example/c&amp;d",
                r"https://d.example/b\)"
            ]
        );
        assert_eq!(text.len(), content.len());
        assert!(text.ends_with("/b$$ e"), "{text}");
    }

    /// What replaces a character is as long, so each place in the one text is the same in the other.
    #[test]
    fn characters_the_two_parsers_take_otherwise_are_replaced() {
        for (content, text) in [
            ("a\rb\r\nc\r", "a\nb\r\nc\n"),
            ("\u{85}\u{feff}", "\u{e6}\u{3000}"),
            ("é\u{1f600}\u{1f601}", "é\u{2f600}\u{2f601}"),
            ("a\u{20000}→", "a\u{20000}→"),
        ] {
            assert_eq!(adapted(content), text);
            assert_eq!(text.len(), content.len());
        }
    }

    /// Were an address read again from each place in it, these would not end in a test's time.
    #[test]
    fn long_text_is_read_once() {
        let n = 200_000;
        for (start, repeated) in [
            ("https://a.example/", "."),
            ("https://a.example/", "&a"),
            ("https://a", "_"),
            ("", "www."),
            ("", "_www.a"),
            ("", "a@b"),
            ("", "a@b."),
            ("", "https://"),
        ] {
            let text = start.to_owned() + &repeated.repeat(n / repeated.len()) + "a";
            find(&text);
            emails_in_parsed(&text);
        }
    }
}
