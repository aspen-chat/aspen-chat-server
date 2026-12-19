//! Which links in a message get previews: those both clients show as links, in order
//! (`spec/markup/trees.json`, which their tests and this module's run). The clients show a link
//! named by its author's words, a picture, and a definition as the text it was written as, and link
//! the addresses in it, so those are found here by the same rules: `http(s)://` URLs, and bare
//! domains whose TLD IANA delegates (`tlds.txt`), in the text of the message's tree
//! ([`crate::markdown::tree`]) and never in code.

use super::MAX_LINK_PREVIEWS_PER_MESSAGE;
use crate::markdown::tree::{Child, Holds, Kind, Parent, Piece, Text, Tree, footnote_label};
use crate::markdown::{emails_in_parsed, is_js_whitespace};
use crate::mention::everyone_in;
use crate::message::notification::spoilers;
use crate::message::tokens;
use regex::Regex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::{ControlFlow, Range};
use std::sync::LazyLock;
use url::Url;

/// The longest candidate the clients link, with the punctuation after it, in UTF-16 code units
/// (`MAX_LINK_LENGTH` in `linkify.ts`); a longer one is text. An autolink (`<https://…>`) has no
/// limit but the message's.
const MAX_URL_LENGTH: usize = 2048;

/// The most candidate URLs one message's text has parsed; the search stops after them. A
/// message naming the same long link many times costs this many parses, not one for each.
const MAX_PARSE_ATTEMPTS: usize = 64;

/// Extract up to [`MAX_LINK_PREVIEWS_PER_MESSAGE`] unique preview-worthy
/// http(s) URLs from a markdown body. Links to messages of an Aspen
/// deployment are left out: they are shown as the messages themselves
/// (`app::message_link`), never as a page fetched from the web client.
pub fn extract_preview_urls(content: &str) -> Vec<Url> {
    extract_urls(content, MAX_LINK_PREVIEWS_PER_MESSAGE, |url| {
        crate::message_link::message_of(url).is_none()
    })
}

/// Extract up to `limit` unique http(s) URLs from a markdown body that `keep` accepts, in the
/// order the text names them ([`for_each_candidate`]). The search stops after
/// [`MAX_PARSE_ATTEMPTS`] candidates are parsed.
pub fn extract_urls(content: &str, limit: usize, mut keep: impl FnMut(&Url) -> bool) -> Vec<Url> {
    let mut urls: Vec<Url> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut attempts = 0;
    for_each_candidate(content, |raw| {
        attempts += 1;
        if (push_url(&mut urls, &mut seen, raw, &mut keep) && urls.len() >= limit)
            || attempts >= MAX_PARSE_ATTEMPTS
        {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    urls
}

/// Hands `found` each link the clients show in a markdown body, in the order the text names them,
/// repeats included, until it breaks. One may still be none [`Url`] parses (`https://`).
fn for_each_candidate(content: &str, mut found: impl FnMut(&str) -> ControlFlow<()>) {
    // Every link has one of these.
    if !content.contains(['.', ':']) {
        return;
    }
    let mut tree = Tree::read(content);
    if tree.is_parsed {
        spoilers::find(&mut tree, content);
        let _ = links_in(&tree.root, content, &mut found);
    }
}

/// Hands `found` the links of a message's tree. Its footnotes come after the rest, in the order
/// they are first referred to; one nothing refers to is not shown.
fn links_in(
    root: &Parent,
    content: &str,
    found: &mut impl FnMut(&str) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut footnotes = Footnotes::default();
    if content.contains("[^") {
        footnotes.define_all_in(root, content);
    }
    links_under(root, content, &mut footnotes, found)?;
    // A footnote's text may refer to others, which come after it.
    while let Some(footnote) = footnotes.referred_to.pop_front() {
        links_under(footnote, content, &mut footnotes, found)?;
    }
    ControlFlow::Continue(())
}

#[derive(Default)]
struct Footnotes<'a> {
    /// The first definition of each label nothing read so far refers to ([`footnote_label`]).
    definitions: HashMap<String, &'a Parent>,
    /// Those referred to, in order, whose own text is yet to be read.
    referred_to: VecDeque<&'a Parent>,
}

impl<'a> Footnotes<'a> {
    fn define_all_in(&mut self, parent: &'a Parent, content: &str) {
        for child in &parent.children {
            if let Child::Parent(child) = child {
                if child.kind == Kind::Footnote {
                    self.definitions
                        .entry(footnote_label(content, child.start))
                        .or_insert(child);
                }
                self.define_all_in(child, content);
            }
        }
    }

    fn refer_to(&mut self, label: &str) {
        self.referred_to.extend(self.definitions.remove(label));
    }
}

fn links_under<'a>(
    parent: &'a Parent,
    content: &str,
    footnotes: &mut Footnotes<'a>,
    found: &mut impl FnMut(&str) -> ControlFlow<()>,
) -> ControlFlow<()> {
    for child in &parent.children {
        match child {
            Child::Text(text) => links_in_text(text, found)?,
            Child::Parent(parent) if parent.kind == Kind::Autolink => {
                let address = content[parent.start + 1..]
                    .split('>')
                    .next()
                    .unwrap_or_default();
                if scheme_length(address).is_some() {
                    found(address)?;
                }
            }
            Child::Parent(parent) if parent.kind == Kind::Footnote => {}
            Child::Parent(parent) => links_under(parent, content, footnotes, found)?,
            Child::FootnoteReference(source) => {
                footnotes.refer_to(&footnote_label(content, source.start));
            }
            Child::Leaf(_) => {}
        }
    }
    ControlFlow::Continue(())
}

/// Hands `found` the links of one run of text. The clients cut it where a spoiler's markers, an
/// email address, a tag, and a custom emoji are before they look for links, and read each part of a named
/// link alone.
fn links_in_text(text: &Text, found: &mut impl FnMut(&str) -> ControlFlow<()>) -> ControlFlow<()> {
    let mut cuts = emails(text);
    cuts.extend(text.spoiler_markers.iter().cloned());
    cuts.sort_unstable_by_key(|cut| cut.start);
    cuts.push(text.value.len()..text.value.len());
    let mut from = 0;
    let mut pieces = text.pieces.as_slice();
    for cut in cuts {
        let start = from;
        let stretch = &text.value[start..cut.start];
        let mut ends: Vec<_> = everyone_in(stretch)
            .chain(tokens::places(stretch).map(|(_, place)| place))
            .map(|place| start + place.start..start + place.end)
            .collect();
        ends.sort_unstable_by_key(|end| end.start);
        ends.push(cut);
        for end in ends {
            links_between(text, from..end.start, &mut pieces, found)?;
            from = end.end;
        }
    }
    ControlFlow::Continue(())
}

/// Hands `found` the links of `range` of a text's value, `pieces` being the text's from the one
/// `range` starts in on.
fn links_between(
    text: &Text,
    range: Range<usize>,
    pieces: &mut &[Piece],
    found: &mut impl FnMut(&str) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut at = range.start;
    while at < range.end {
        // The piece `at` is in.
        while pieces.get(1).is_some_and(|next| next.at <= at) {
            *pieces = &pieces[1..];
        }
        let end_of = |index: usize| {
            pieces
                .get(index + 1)
                .map_or(text.value.len(), |next| next.at)
        };
        let is_alone = |holds: Holds| match holds {
            Holds::Typed | Holds::AsWritten | Holds::Email => false,
            Holds::Words | Holds::Destination | Holds::Code => true,
        };
        let first = &pieces[0];
        let joined = if is_alone(first.holds) {
            0
        } else {
            pieces
                .iter()
                .take_while(|piece| !is_alone(piece.holds) && piece.at < range.end)
                .count()
                - 1
        };
        let whole = first.at..end_of(joined);
        let part = at..whole.end.min(range.end);
        let written = &text.value[part.clone()];
        match first.holds {
            Holds::Code => {}
            Holds::Destination if part == whole => scan_destination(written, found)?,
            Holds::Typed | Holds::AsWritten | Holds::Email | Holds::Words | Holds::Destination => {
                scan_text(written, found)?
            }
        }
        at = part.end;
    }
    ControlFlow::Continue(())
}

/// Where the email addresses of `text` are in its value, each of which the clients make a `mailto:`
/// link of. They look for them in each stretch of typed text alone, and in none of an address.
fn emails(text: &Text) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut search = |typed: Range<usize>| {
        // What was written as an escape or a character reference and could spell a spoiler's marker
        // is a text of its own to them.
        let markers = &text.markers[typed.clone()];
        let mut from = 0;
        for (at, _) in markers.match_indices('\0').chain([(markers.len(), "")]) {
            let stretch = typed.start + from..typed.start + at;
            found.extend(
                emails_in_parsed(&text.value[stretch.clone()])
                    .into_iter()
                    .map(|email| stretch.start + email.start..stretch.start + email.end),
            );
            from = at + 1;
        }
    };
    let mut typed = 0..0;
    for (index, piece) in text.pieces.iter().enumerate() {
        let end = text
            .pieces
            .get(index + 1)
            .map_or(text.value.len(), |next| next.at);
        if piece.holds == Holds::Typed {
            if typed.end != piece.at {
                search(std::mem::replace(&mut typed, piece.at..piece.at));
            }
            typed.end = end;
        }
    }
    search(typed);
    found.extend(text.pieces.iter().enumerate().filter_map(|(index, piece)| {
        let end = text
            .pieces
            .get(index + 1)
            .map_or(text.value.len(), |next| next.at);
        (piece.holds == Holds::Email).then_some(piece.at..end)
    }));
    found
}

fn push_url(
    urls: &mut Vec<Url>,
    seen: &mut HashSet<String>,
    raw: &str,
    keep: &mut impl FnMut(&Url) -> bool,
) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") || !keep(&url) {
        return false;
    }
    if !seen.insert(url.as_str().to_string()) {
        return false;
    }
    urls.push(url);
    true
}

/// Hands `found` the links in `text`, leftmost first, as both clients' `linkify` reads one: at each
/// position an explicit `http(s)://` URL ([`explicit_url_end`]), else a bare domain
/// ([`bare_domain_at`]), and the search goes on after whichever is found, so neither is found
/// inside the other.
fn scan_text(text: &str, found: &mut impl FnMut(&str) -> ControlFlow<()>) -> ControlFlow<()> {
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        if let Some(end) = explicit_url_end(text, at) {
            if is_short_enough(&text[at..end]) {
                found(trim_trailing(&text[at..end]))?;
            }
            at = end;
        } else if let Some(bare) = bare_domain_at(text, at) {
            let whole = &text[at..bare.end];
            if bare.is_linkable() && is_short_enough(whole) {
                found(&format!("https://{}", trim_trailing(whole)))?;
            }
            at = bare.end;
        } else {
            at += c.len_utf8();
        }
    }
    ControlFlow::Continue(())
}

/// Hands `found` the link a named link's destination is, as the clients' `linkifyDestination`
/// reads one: Markdown has said where it ends, so one that begins as an address is a link whole,
/// its spaces and tabs percent-encoded. Any other is read as text.
fn scan_destination(
    written: &str,
    found: &mut impl FnMut(&str) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let is_explicit = explicit_url_end(written, 0).is_some();
    let is_address = is_explicit
        || bare_domain_at(written, 0)
            .is_some_and(|bare| bare.is_linkable() && (bare.has_path || bare.end == written.len()));
    if !is_address {
        return scan_text(written, found);
    }
    if !is_short_enough(written) {
        return ControlFlow::Continue(());
    }
    let scheme = if is_explicit { "" } else { "https://" };
    let encoded = written.replace(' ', "%20").replace('\t', "%09");
    found(&format!("{scheme}{encoded}"))
}

fn is_short_enough(candidate: &str) -> bool {
    candidate.len() <= MAX_URL_LENGTH || candidate.encode_utf16().count() <= MAX_URL_LENGTH
}

/// How long the `http:` or `https:` that `text` starts with is, in either case.
fn scheme_length(text: &str) -> Option<usize> {
    ["https:", "http:"]
        .into_iter()
        .map(str::len)
        .find(|length| {
            text.get(..*length).is_some_and(|start| {
                start.eq_ignore_ascii_case("https:") || start.eq_ignore_ascii_case("http:")
            })
        })
}

/// Where the explicit `http://` or `https://` URL starting at `at` ends, before its trailing
/// punctuation is trimmed: at white space, `<`, or `>`. `None` when no such URL starts there.
fn explicit_url_end(text: &str, at: usize) -> Option<usize> {
    let rest = &text[at..];
    let start = scheme_length(rest)? + "//".len();
    if !rest.get(..start)?.ends_with("//") {
        return None;
    }
    let length = end_of_address(&rest[start..]);
    (length > 0).then_some(at + start + length)
}

/// Where the first character of `text` that no address holds is.
fn end_of_address(text: &str) -> usize {
    text.find(|c: char| is_js_whitespace(c) || matches!(c, '<' | '>'))
        .unwrap_or(text.len())
}

/// Trailing characters we trim off a naked URL match: the punctuation that usually belongs to
/// the sentence when it ends an address, and `|`, which no address ends with unencoded, so a
/// spoiler's closing `||` is not taken into the one it hides. The clients' `linkify` trims the
/// same.
const BARE_URL_TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', '"', '\'', '|'];

/// `token` without the sentence punctuation that ends it ([`BARE_URL_TRAILING`]), nor a closing
/// parenthesis it did not open (with the punctuation before that), as the clients' `linkify`
/// trims a link. The parentheses are counted once and kept as the end is trimmed, so a token
/// ending in many of them is read in one pass.
fn trim_trailing(token: &str) -> &str {
    let opening = token.matches('(').count();
    let mut closing = token.matches(')').count();
    let mut end = token.len();
    while let Some(last) = token[..end].chars().next_back() {
        if last == ')' && opening < closing {
            closing -= 1;
        } else if !BARE_URL_TRAILING.contains(&last) {
            break;
        }
        end -= last.len_utf8();
    }
    &token[..end]
}

/// Every TLD IANA delegates, lower case. The clients link bare domains against the same list.
static KNOWN_TLDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    include_str!("tlds.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
});

/// TLDs that are far more often file extensions in chat about software (`main.rs`, `setup.py`)
/// than domains. A bare two-label token with one of these is not a link; a port, a path, or a
/// `www.` prefix makes the intent clear and links it anyway. The clients keep the same set.
const EXTENSION_LIKE_TLDS: &[&str] = &["rs", "py", "sh", "md", "pl", "ps"];

/// A bare domain found in text, with its port and path ([`bare_domain_at`]).
struct BareDomain<'a> {
    /// The dot-separated labels, ending in the TLD.
    name: &'a str,
    tld: &'a str,
    has_port: bool,
    has_path: bool,
    /// Where its path ends, or its port or name where it has none, in the text it was found in;
    /// the punctuation the link leaves out ([`trim_trailing`]) is still before it.
    end: usize,
}

impl BareDomain<'_> {
    /// Whether it is a link: its TLD is one IANA delegates, and one [`EXTENSION_LIKE_TLDS`]
    /// names comes with a port, a path, or `www.`.
    fn is_linkable(&self) -> bool {
        let tld = self.tld.to_ascii_lowercase();
        if !KNOWN_TLDS.contains(tld.as_str()) {
            return false;
        }
        !EXTENSION_LIKE_TLDS.contains(&tld.as_str())
            || self.has_port
            || self.has_path
            || self
                .name
                .get(..4)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
    }
}

/// A letter of the Latin script, which the bare domains [`bare_domain_at`] finds are written in.
static LATIN_LETTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{Script=Latin}&&\p{L}]$").expect("a valid pattern"));

/// A combining mark, which belongs to the letter before it.
static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{M}$").expect("a valid pattern"));

/// The bare domain starting at `at`, as both clients' `linkify` finds one (`DOMAIN` in
/// `linkify.ts`): dot-separated labels of ASCII letters, digits, and inner hyphens, the last all
/// letters, then an optional port and path.
///
/// It may not follow an ASCII letter, digit, `_`, `@`, `.`, `/`, or `-`, which rules out email
/// addresses' domains, the tails of URLs, and version numbers. Its name is read whole: an ASCII
/// letter, digit, or hyphen after it, or a dot and another label, continue the name, so a file
/// name (`first.mp4`, `holiday.photo.mp4`) is no domain. A letter of the Latin script outside
/// ASCII is of the name too ([`follows_latin_letter`], [`goes_on_in_latin`]), and no domain with
/// one is found (`bücher.de`, `example.comé`). Text in another script may stand directly before or
/// after a domain, as Chinese and Japanese have no spaces between words (`見てexample.comです`).
///
/// `None` also when what starts at `at` is no domain at all; whether a domain found is a link is
/// [`BareDomain::is_linkable`]'s question.
fn bare_domain_at(text: &str, at: usize) -> Option<BareDomain<'_>> {
    let bytes = text.as_bytes();
    let label_byte = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_alphanumeric);
    if !label_byte(at)
        || at.checked_sub(1).is_some_and(|before| {
            bytes[before].is_ascii_alphanumeric()
                || matches!(bytes[before], b'_' | b'@' | b'.' | b'/' | b'-')
        })
    {
        return None;
    }
    let mut end = at;
    loop {
        match bytes.get(end) {
            Some(b) if b.is_ascii_alphanumeric() || *b == b'-' => end += 1,
            Some(b'.') if label_byte(end + 1) => end += 1,
            _ => break,
        }
    }
    let name = &text[at..end];
    // Each label starts with a letter or digit, as the name does and as each dot in it is
    // followed by one, so only its end is left to check.
    let (labels, tld) = name.rsplit_once('.')?;
    if labels.split('.').any(|label| label.ends_with('-'))
        || !(2..=63).contains(&tld.len())
        || !tld.bytes().all(|b| b.is_ascii_alphabetic())
        || follows_latin_letter(text, at)
        || goes_on_in_latin(text, end)
    {
        return None;
    }
    let digits = bytes[end..]
        .iter()
        .skip(1)
        .take(5)
        .take_while(|b| b.is_ascii_digit())
        .count();
    let has_port = bytes.get(end) == Some(&b':') && digits > 0;
    if has_port {
        end += 1 + digits;
    }
    let has_path = bytes.get(end) == Some(&b'/');
    if has_path {
        end += end_of_address(&text[end..]);
    }
    Some(BareDomain {
        name,
        tld,
        has_port,
        has_path,
        end,
    })
}

fn is_latin_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || (!c.is_ascii() && LATIN_LETTER.is_match(c.encode_utf8(&mut [0; 4])))
}

fn is_mark(c: char) -> bool {
    !c.is_ascii() && MARK.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Whether a letter of the Latin script ends where `at` is, written as one character (`ü`) or
/// with combining marks after it (`u` and U+0308). Marks on a letter of another script are that
/// letter's.
fn follows_latin_letter(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .rev()
        .find(|c| !is_mark(*c))
        .is_some_and(is_latin_letter)
}

/// Whether the name that ends at `end` goes on in letters of the Latin script outside ASCII: one
/// follows, a combining mark does, which makes one of its last letter, or a dot and one do.
fn goes_on_in_latin(text: &str, end: usize) -> bool {
    let mut after = text[end..].chars();
    match after.next() {
        Some('.') => after.next().is_some_and(is_latin_letter),
        Some(c) => is_mark(c) || is_latin_letter(c),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_parentheses_are_trimmed_in_one_pass() {
        assert_eq!(
            urls_from("example.com/a_(b))"),
            vec!["https://example.com/a_(b)".to_string()]
        );
        let many = format!("example.com/{}", ")".repeat(200_000));
        assert_eq!(trim_trailing(&many), "example.com/");
    }

    /// The http(s) links under `node`, part of a tree as `trees.json` writes it, in order, parsed,
    /// but for those of footnotes' definitions, which go in `definitions` by their labels; the
    /// labels referred to go in `referred_to`.
    fn links_drawn_under<'a>(
        node: &'a serde_json::Value,
        definitions: &mut HashMap<&'a str, &'a serde_json::Value>,
        referred_to: &mut VecDeque<&'a str>,
        out: &mut Vec<String>,
    ) {
        match node["type"].as_str() {
            Some("footnoteDefinition") => {
                let label = node["identifier"].as_str().expect("a label");
                definitions.entry(label).or_insert(&node["children"]);
                let mut elsewhere = Vec::new();
                links_drawn_under(
                    &node["children"],
                    definitions,
                    &mut VecDeque::new(),
                    &mut elsewhere,
                );
                return;
            }
            Some("footnoteReference") => {
                referred_to.push_back(node["identifier"].as_str().expect("a label"));
            }
            Some("link") => {
                if let Some(url) = node["url"].as_str().and_then(|url| Url::parse(url).ok())
                    && matches!(url.scheme(), "http" | "https")
                {
                    out.push(url.into());
                }
            }
            _ => {}
        }
        let children = node.get("children").unwrap_or(node);
        for child in children.as_array().into_iter().flatten() {
            links_drawn_under(child, definitions, referred_to, out);
        }
    }

    /// The http(s) links of `tree` in the order the clients show them: those of its footnotes last,
    /// each footnote once, as they are first referred to.
    fn drawn_links(tree: &serde_json::Value) -> Vec<String> {
        let (mut definitions, mut referred_to) = (HashMap::new(), VecDeque::new());
        let mut out = Vec::new();
        links_drawn_under(tree, &mut definitions, &mut referred_to, &mut out);
        while let Some(label) = referred_to.pop_front() {
            if let Some(footnote) = definitions.remove(label) {
                links_drawn_under(footnote, &mut HashMap::new(), &mut referred_to, &mut out);
            }
        }
        out
    }

    /// Every candidate of `content` that parses as an http(s) URL, in order, repeats included.
    fn candidates(content: &str) -> Vec<String> {
        let mut out = Vec::new();
        for_each_candidate(content, |raw| {
            if let Ok(url) = Url::parse(raw)
                && matches!(url.scheme(), "http" | "https")
            {
                out.push(url.into());
            }
            ControlFlow::Continue(())
        });
        out
    }

    /// Why the server's candidates for one of `trees.json`'s cases differ from the links both
    /// clients draw: where pulldown-cmark reads Markdown otherwise than the clients' parser. Of
    /// random messages of links and markup one in five thousand met one of these.
    #[derive(Debug)]
    enum Difference {
        /// pulldown-cmark leaves out the cells a table's row has past its head's, which the clients
        /// draw.
        CellPastTheHead,
        /// The two end a paragraph, a quote, or a table at different lines: pulldown-cmark takes a
        /// table without outer pipes as more of the paragraph before it, an indented line after a
        /// table as its row and not as code, and a lone tag after a quote as more of the quote.
        BlocksEnd,
        /// A footnote defined within another's definition is within it to the clients' parser, and
        /// after it to pulldown-cmark. So only the clients find such footnotes nested too deeply to
        /// draw, and show the message as text with no Markdown.
        NestedFootnotes,
        /// The clients' parser takes a definition whose title in parentheses holds another, or whose
        /// address closes one it does not open. CommonMark and pulldown-cmark take neither.
        LaxDefinition,
        /// pulldown-cmark starts strikethrough with `~~` between a letter and punctuation.
        Strikethrough,
        /// A line that starts with three backticks is text when more are on it. Those in an address
        /// are hidden from pulldown-cmark, which takes the line as the start of a code block.
        BackticksBeforeAddress,
        /// The clients differ. To the TypeScript client's parser a link's text may hold a
        /// footnote's number, so the link is shown as written, and an address in its text ends
        /// where the text does (`https://a.example/c`). To the GPUI client's and pulldown-cmark the
        /// number makes it no link, and the address runs on.
        FootnoteInLink,
    }

    /// What the server and the clients differ over.
    enum Over {
        /// The case of `trees.json` of this name.
        Case(&'static str),
        /// This text, which is no case there since the clients themselves differ over it.
        Text(&'static str),
    }
    use Over::{Case, Text};

    /// Where the server finds links otherwise than the clients draw them: in what, the server's
    /// candidates for it, and why they differ.
    const DIFFERENCES: &[(Over, &[&str], Difference)] = &[
        (
            Case("an address in a table cell past its head's width"),
            &[],
            Difference::CellPastTheHead,
        ),
        (
            Case("a table without outer pipes right after a line of text"),
            &[],
            Difference::BlocksEnd,
        ),
        (
            Case("an indented line right after a table"),
            &["https://a.example/"],
            Difference::BlocksEnd,
        ),
        (
            Case("a line of a lone tag right after a quote's text"),
            &["https://a.example/"],
            Difference::BlocksEnd,
        ),
        (
            Case("footnotes nested one deeper than is drawn around text"),
            &[],
            Difference::NestedFootnotes,
        ),
        (
            Case("a definition whose title in parentheses holds another"),
            &["https://a.example/d", "https://e.example/"],
            Difference::LaxDefinition,
        ),
        (
            Case("a definition whose address closes a parenthesis it does not open"),
            &["https://a.example/b)c"],
            Difference::LaxDefinition,
        ),
        (
            Case("strikethrough between a word and a bracket"),
            &["https://a.example/c"],
            Difference::Strikethrough,
        ),
        (
            Case("backticks that start a line before an address with more"),
            &["https://a.example/"],
            Difference::BackticksBeforeAddress,
        ),
        (
            Text("[b[^a] https://a.example/c](d)\n\n[^a]: e"),
            &["https://a.example/c](d)"],
            Difference::FootnoteInLink,
        ),
    ];

    /// The server finds, in each of `spec/markup/trees.json`'s cases, which both clients' tests
    /// run, the http(s) links their trees name, in order, before the cap and the dedupe, but for
    /// what [`DIFFERENCES`] names, where it finds what that says.
    #[test]
    fn finds_the_links_both_clients_draw() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/markup/trees.json");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("trees.json"))
                .expect("JSON");
        let vectors = file["vectors"].as_array().expect("vectors");
        let names: HashSet<&str> = vectors
            .iter()
            .map(|vector| vector["name"].as_str().expect("a name"))
            .collect();
        for (over, server, why) in DIFFERENCES {
            match over {
                Case(name) => assert!(names.contains(name), "no case is named {name:?}"),
                Text(content) => assert_eq!(
                    candidates(content),
                    *server,
                    "{content:?}, which differs as {why:?}"
                ),
            }
        }
        for vector in vectors {
            let name = vector["name"].as_str().expect("a name");
            let content = vector["content"].as_str().expect("content");
            let drawn = drawn_links(&vector["tree"]);
            let found = candidates(content);
            match DIFFERENCES
                .iter()
                .find(|(over, _, _)| matches!(over, Case(known) if *known == name))
            {
                None => assert_eq!(found, drawn, "{name}: {content:?}"),
                Some((_, server, why)) => {
                    assert_eq!(
                        found, *server,
                        "{name}: {content:?}, which differs as {why:?}"
                    );
                    assert_ne!(
                        found, drawn,
                        "{name}: the server finds what the clients draw; its difference is gone"
                    );
                }
            }
        }
    }

    /// Mirrors the client's `linkify` cases so the two rule sets stay aligned.
    #[test]
    fn a_bare_url_keeps_the_brackets_it_opened() {
        for (content, url) in [
            ("https://example.com/a(b)", "https://example.com/a(b)"),
            (
                "(see https://example.org/a_(b)).",
                "https://example.org/a_(b)",
            ),
            (
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            ),
            ("(https://example.com/a)", "https://example.com/a"),
            (
                "https://example.com/list?ids[]",
                "https://example.com/list?ids[]",
            ),
            (
                "https://example.com/a_b_c*d, then",
                "https://example.com/a_b_c*d",
            ),
        ] {
            assert_eq!(urls_from(content), vec![url.to_string()], "{content}");
        }
    }

    #[test]
    fn long_and_repeated_candidates_are_bounded() {
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_LENGTH));
        assert!(urls_from(&long).is_empty());
        let mut repeated = String::new();
        for _ in 0..MAX_PARSE_ATTEMPTS {
            repeated.push_str("https://example.com/same ");
        }
        repeated.push_str("https://example.org/late");
        assert_eq!(
            urls_from(&repeated),
            vec!["https://example.com/same".to_string()]
        );
    }

    fn urls_from(content: &str) -> Vec<String> {
        extract_preview_urls(content)
            .into_iter()
            .map(|u| u.as_str().to_owned())
            .collect()
    }

    #[test]
    fn extracts_inline_markdown_links() {
        assert_eq!(
            urls_from("See [the docs](https://example.com/docs) for details."),
            vec!["https://example.com/docs".to_string()],
        );
    }

    #[test]
    fn extracts_autolinks_and_bare_urls() {
        assert_eq!(
            urls_from("<https://angle.example.com/> and naked https://bare.example.com/path!"),
            vec![
                "https://angle.example.com/".to_string(),
                "https://bare.example.com/path".to_string(),
            ],
        );
    }

    #[test]
    fn spoiler_markers_are_not_part_of_the_address() {
        assert_eq!(
            urls_from("||https://hidden.example.com/page|| ||github.io/pages|| >!docs.rs/serde!<"),
            vec![
                "https://hidden.example.com/page".to_string(),
                "https://github.io/pages".to_string(),
                "https://docs.rs/serde".to_string(),
            ],
        );
    }

    /// Mirrors the client's `linkify` cases so the two rule sets stay aligned.
    #[test]
    fn extracts_bare_domains_with_known_tlds() {
        assert_eq!(
            urls_from("try facebook.com or GitHub.io/pages, then docs.rs/serde."),
            vec![
                "https://facebook.com/".to_string(),
                "https://github.io/pages".to_string(),
                "https://docs.rs/serde".to_string(),
            ],
        );
        assert_eq!(
            urls_from("(see example.org/a(b)). localhost:5173/x and www.onet.pl"),
            vec![
                "https://example.org/a(b)".to_string(),
                "https://www.onet.pl/".to_string(),
            ],
        );
        assert_eq!(
            urls_from("[see example.net.] and [example.org/a]"),
            vec![
                "https://example.net/".to_string(),
                "https://example.org/a]".to_string(),
            ],
        );
    }

    #[test]
    fn leaves_file_names_emails_versions_and_unknown_tlds_alone() {
        for content in [
            "edit main.rs and setup.py",
            "mail me at kate@example.com",
            "bump to 1.2.3 or v2.0",
            "not a site: thing.notatld",
            "e.g. this",
        ] {
            assert!(urls_from(content).is_empty(), "{content}");
        }
    }

    #[test]
    fn does_not_extract_a_domain_from_inside_an_explicit_url() {
        assert_eq!(
            urls_from("https://example.com/see/github.io"),
            vec!["https://example.com/see/github.io".to_string()],
        );
    }

    #[test]
    fn extracts_the_addresses_of_definitions_and_pictures() {
        let md = "See [the ref][foo] ![page](HTTPS://picture.example.com/a).\n\n\
                  [foo]: https://ref.example.com/";
        assert_eq!(
            urls_from(md),
            vec![
                "https://picture.example.com/a".to_string(),
                "https://ref.example.com/".to_string()
            ],
        );
    }

    #[test]
    fn a_link_named_by_its_own_address_is_one_candidate() {
        assert_eq!(
            candidates("[https://a.example](https://a.example)"),
            ["https://a.example/", "https://a.example/"],
        );
        assert_eq!(candidates("<https://a.example>"), ["https://a.example/"]);
    }

    #[test]
    fn skips_non_http_schemes() {
        assert!(urls_from("[local](file:///etc/passwd) and [mail](mailto:a@b)").is_empty());
    }

    #[test]
    fn dedupes_and_caps_at_three() {
        let md = "\
https://a.example.com \
https://b.example.com \
https://a.example.com \
https://c.example.com \
https://d.example.com";
        assert_eq!(
            urls_from(md),
            vec![
                "https://a.example.com/".to_string(),
                "https://b.example.com/".to_string(),
                "https://c.example.com/".to_string(),
            ],
        );
    }

    #[test]
    fn skips_urls_inside_code() {
        let md = "Inline `https://inline.example.com` and\n```\nhttps://fenced.example.com\n```";
        assert!(urls_from(md).is_empty());
    }
}
