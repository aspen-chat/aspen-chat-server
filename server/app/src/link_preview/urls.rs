//! Which links in a message body get previews: explicit markdown links, bare `http(s)://` URLs,
//! and bare domains whose TLD IANA delegates (`tlds.txt`), found where both clients link them
//! (`spec/markup/trees.json`, which their tests and this module's run).

use super::MAX_LINK_PREVIEWS_PER_MESSAGE;
use pulldown_cmark::{Event, Tag, TagEnd, TextMergeStream};
use regex::Regex;
use std::collections::HashSet;
use std::ops::{ControlFlow, Range};
use std::sync::LazyLock;
use url::Url;

/// The longest candidate that is parsed; a longer one is skipped. A link's destination and an
/// explicit URL are measured in bytes, once trimmed; a bare domain as the clients measure the
/// candidates they leave as text (`MAX_LINK_LENGTH` in `linkify.ts`), in UTF-16 code units, with
/// its port, its path, and the punctuation after it.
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

/// Hands `found` each candidate link of a markdown body, unparsed, in the order the text names
/// them, repeats included, until it breaks.
///
/// Walks the `pulldown-cmark` event stream:
/// - explicit links (`[text](url)`, `<url>` autolinks) contribute their destination;
/// - text is read by [`scan_text`] for bare `http(s)://` URLs and bare domains;
/// - URLs inside `Event::Code` or fenced code blocks are skipped so pasted example snippets
///   don't count;
/// - candidates longer than [`MAX_URL_LENGTH`] are skipped.
fn for_each_candidate(content: &str, mut found: impl FnMut(&str) -> ControlFlow<()>) {
    let mut code_block_depth: u32 = 0;
    // The parser gives one run of text as several events wherever a character might have been
    // markup and was not (the `_` and `[` of an address), so runs are merged to read each
    // address whole.
    for event in TextMergeStream::new(crate::markdown::parser(content)) {
        let flow = match event {
            Event::Start(Tag::CodeBlock(_)) => {
                code_block_depth += 1;
                ControlFlow::Continue(())
            }
            Event::End(TagEnd::CodeBlock) => {
                code_block_depth = code_block_depth.saturating_sub(1);
                ControlFlow::Continue(())
            }
            _ if code_block_depth > 0 => ControlFlow::Continue(()),
            Event::Start(Tag::Link { dest_url, .. }) if dest_url.len() <= MAX_URL_LENGTH => {
                found(dest_url.as_ref())
            }
            Event::Text(text) => scan_text(text.as_ref(), &mut found),
            // Inline code (`Event::Code`) is skipped, so "`curl https://…`" doesn't count.
            _ => ControlFlow::Continue(()),
        };
        if flow.is_break() {
            return;
        }
    }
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

/// Hands `found` the links in a plain-text span, leftmost first, as both clients' `linkify`
/// reads one: at each position an explicit `http(s)://` URL ([`explicit_url_end`]), else a bare
/// domain ([`bare_domain_at`]), and the search goes on after whichever is found, so neither is
/// found inside the other. An email address ([`email_addresses`]) holds no bare domain, and one
/// before it ends where it begins.
fn scan_text(text: &str, found: &mut impl FnMut(&str) -> ControlFlow<()>) -> ControlFlow<()> {
    let emails = email_addresses(text);
    let mut emails = emails.iter().peekable();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        while emails.next_if(|email| email.end <= at).is_some() {}
        let before_email = emails
            .peek()
            .map_or(text.len(), |email| email.start.max(at));
        if let Some(end) = explicit_url_end(text, at) {
            let url = trim_trailing(&text[at..end]);
            let has_more_than_scheme = url
                .split_once("://")
                .is_some_and(|(_, rest)| !rest.is_empty());
            if has_more_than_scheme && url.len() <= MAX_URL_LENGTH {
                found(url)?;
            }
            at = end;
        } else if let Some(bare) = bare_domain_at(&text[..before_email], at) {
            let whole = &text[at..bare.end];
            if whole.encode_utf16().count() <= MAX_URL_LENGTH && bare.is_linkable() {
                found(&format!("https://{}", trim_trailing(whole)))?;
            }
            at = bare.end;
        } else {
            at += c.len_utf8();
        }
    }
    ControlFlow::Continue(())
}

/// Where the explicit `http://` or `https://` URL starting at `at` ends, before its trailing
/// punctuation is trimmed: at white space or one of `<>"` and a backtick. `None` when no such
/// URL starts there, or when it would be part of a longer token (`xhttps://`, a file path).
fn explicit_url_end(text: &str, at: usize) -> Option<usize> {
    let rest = &text[at..];
    if !rest.starts_with("https://") && !rest.starts_with("http://") {
        return None;
    }
    if text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let length = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`'))
        .unwrap_or(rest.len());
    Some(at + length)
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

/// Where the email addresses in `text` are, in order. The clients' Markdown makes a `mailto:`
/// link of each before `linkify` looks for domains in the text left, so this finds what its
/// `tokenizeEmailAutolink` (`micromark-extension-gfm-autolink-literal`) does: a local part of
/// ASCII letters, digits, and `+-._`, not after a `/`, then `@` and a domain that has a dot and
/// ends in a letter. `example.com@` and `example.com@localhost` are none, and their
/// `example.com` is a bare domain.
fn email_addresses(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let in_domain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let mut found: Vec<Range<usize>> = Vec::new();
    for (sign, _) in text.match_indices('@') {
        let after_last = found.last().map_or(0, |email| email.end);
        if sign < after_last {
            continue;
        }
        let local = bytes[after_last..sign]
            .iter()
            .rev()
            .take_while(|b| in_domain(**b) || matches!(b, b'+' | b'.'))
            .count();
        let start = sign - local;
        // What follows an address at once is no local part: it would begin inside a word.
        if local == 0 || (start == after_last && start > 0) || bytes[..start].ends_with(b"/") {
            continue;
        }
        let mut end = sign + 1;
        let mut dotted = false;
        while let Some(&b) = bytes.get(end) {
            if b == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric) {
                dotted = true;
            } else if !in_domain(b) {
                break;
            }
            end += 1;
        }
        if dotted && bytes[end - 1].is_ascii_alphabetic() {
            found.push(start..end);
        }
    }
    found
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
        end += text[end..]
            .find(|c: char| is_js_whitespace(c) || matches!(c, '<' | '>'))
            .unwrap_or(text.len() - end);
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

/// Whether `c` is white space as the clients' pattern reads it, JavaScript's `\s`: Unicode's
/// White_Space but for U+0085, and U+FEFF besides, where [`char::is_whitespace`] is White_Space
/// exactly. A bare domain's path ends at one.
fn is_js_whitespace(c: char) -> bool {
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

    /// Every http(s) link of `node`, a tree as `trees.json` writes it, in order, parsed.
    fn drawn_links(node: &serde_json::Value, out: &mut Vec<String>) {
        if let Some(children) = node.as_array() {
            for child in children {
                drawn_links(child, out);
            }
            return;
        }
        if node["type"] == "link"
            && let Some(url) = node["url"].as_str().and_then(|url| Url::parse(url).ok())
            && matches!(url.scheme(), "http" | "https")
        {
            out.push(url.into());
        }
        if let Some(children) = node.get("children") {
            drawn_links(children, out);
        }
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
    /// clients draw.
    #[derive(Debug)]
    enum Difference {
        /// The clients draw a named link (`[text](url)`) as the characters written, linking the
        /// addresses in its text, its destination, and its title in that order, each as it was
        /// written; the server reads the destination Markdown gives it, which must name its
        /// scheme, then its text, and no title. So their order differs, and so does a
        /// destination with an escape, a character reference, white space at its end, or a tag
        /// or a spoiler within.
        NamedLinkSource,
        /// The clients draw a reference and its `[ref]: url` definition as text, linking the
        /// addresses in them where they were written; the server reads a reference's destination from its
        /// definition, once for each reference, and a definition no reference uses not at all.
        References,
        /// The clients link a picture's address (`![alt](url)`) as they link any in text; the
        /// server previews no picture's address.
        Pictures,
        /// The server reads a link's text as well as its destination, so an autolink is read
        /// twice, and its text may give a second address (`<https://a.example/||x||>`); the
        /// clients link nothing inside a link.
        LinkText,
        /// The clients read a literal `http(s)://` or `www.` address from the text as written,
        /// before Markdown takes its escapes, character references, and emphasis out; the server
        /// reads the text Markdown leaves.
        LiteralLinkMarkup,
        /// The clients' Markdown takes an email address after brackets out of the explicit URL
        /// that runs on from inside them; the server reads the URL whole.
        EmailInExplicitUrl,
        /// The server reads `http://` and `https://` in lower case alone; the clients in any.
        ExplicitUrlCase,
        /// The server takes no explicit URL directly after a letter or digit of any script, `+`,
        /// `-`, or `.`; the clients take one after anything.
        ExplicitUrlAfterWord,
        /// The server ends an explicit URL at Unicode's white space, `"`, and a backtick; the
        /// clients at JavaScript's `\s`, which leaves out U+0085 and takes U+FEFF, and not at
        /// quotes.
        ExplicitUrlEnd,
        /// The server measures an explicit URL in bytes, the clients in UTF-16 code units, so one
        /// in Chinese or Japanese is too long for the server at a third of the clients' length.
        ExplicitUrlLength,
        /// The clients show a body nested past their `MAX_NESTING` as its plain text, linking
        /// nothing; the server reads it as any other.
        PlainPastNesting,
    }

    /// The cases of `trees.json` whose links the server finds otherwise than both clients draw
    /// them: each case's name, the server's candidates for it, and why they differ.
    const DIFFERENCES: &[(&str, &[&str], &[Difference])] = &[
        (
            "collapsed and shortcut references",
            &["https://x.example/", "https://x.example/"],
            &[Difference::References],
        ),
        ("a definition alone", &[], &[Difference::References]),
        (
            "a definition with its title on the next line",
            &[],
            &[Difference::References],
        ),
        (
            "a definition defined twice",
            &["https://one.example/"],
            &[Difference::References],
        ),
        ("a definition in a list", &[], &[Difference::References]),
        ("a definition's spoiler", &[], &[Difference::References]),
        ("a picture", &[], &[Difference::Pictures]),
        (
            "a picture by reference",
            &[],
            &[Difference::Pictures, Difference::References],
        ),
        (
            "spoiler vector: a picture's text",
            &[],
            &[Difference::Pictures],
        ),
        (
            "a picture inside a link",
            &["https://x.example/c"],
            &[Difference::Pictures, Difference::NamedLinkSource],
        ),
        (
            "a literal link in a link's text",
            &["https://b.example/", "https://a.example/"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a link whose title holds an address",
            &["https://x.example/a", "https://y.example/c%20d"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a link whose title has a space before its line's end",
            &["https://x.example/a"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a link's address with white space at its end",
            &[
                "https://x.example/a",
                "https://x.example/b",
                "https://x.example/c",
            ],
            &[Difference::NamedLinkSource],
        ),
        (
            "a link's address with an escape and a reference",
            &["https://x.example/a_b", "https://x.example/a&b%20c%3Ed"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a bare domain as a link's address",
            &[],
            &[Difference::NamedLinkSource],
        ),
        (
            "a bare domain in a link's text",
            &[
                "https://b.example/",
                "https://example.com/",
                "https://b.example/c%20d",
                "https://docs.rs/serde",
            ],
            &[Difference::NamedLinkSource],
        ),
        (
            "an address in a link's text ending in punctuation",
            &[
                "https://b.example/",
                "https://a.example/a",
                "https://b.example/",
                "https://a.example/b",
            ],
            &[Difference::NamedLinkSource],
        ),
        (
            "a link's text holding code",
            &[
                "https://b.example/",
                "https://c.example/",
                "https://a.example/",
                "https://d.example/",
            ],
            &[Difference::NamedLinkSource],
        ),
        (
            "a picture whose description holds an address",
            &["https://a.example/"],
            &[Difference::Pictures],
        ),
        ("a picture inside a picture", &[], &[Difference::Pictures]),
        (
            "pictures inside a link",
            &["https://x.example/c%20d", "https://y.example/"],
            &[
                Difference::Pictures,
                Difference::NamedLinkSource,
                Difference::References,
            ],
        ),
        (
            "a link in a picture inside a link",
            &["https://x.example/a", "https://x.example/c"],
            &[Difference::Pictures],
        ),
        (
            "a definition with angle brackets and spaces",
            &["https://x.example/a%20b", "https://x.example/a%20b"],
            &[Difference::References],
        ),
        (
            "a reference whose label is an address",
            &[
                "https://b.example/",
                "https://a.example/",
                "https://b.example/",
                "https://a.example/",
            ],
            &[Difference::References],
        ),
        (
            "a reference whose text and label are addresses",
            &["https://c.example/", "https://a.example/a"],
            &[Difference::References],
        ),
        (
            "a footnote around a link",
            &["https://b.example/c%20d", "https://a.example/"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a spoiler in a link's address",
            &["https://x.example/||b%20c||", "https://x.example/b%20||c||"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a spoiler around a link whose address holds a space",
            &["https://x.example/a%20b", "https://a.example/"],
            &[Difference::Pictures],
        ),
        (
            "a tag in a link's address",
            &["https://x.example/%20@everyone"],
            &[Difference::NamedLinkSource],
        ),
        (
            "a line of spoiler that begins with a picture",
            &[],
            &[Difference::Pictures],
        ),
        (
            "an email address after brackets that held an address",
            &["https://a.example%5D%5Ba%5D%C3%A9kate@example.com/"],
            &[Difference::EmailInExplicitUrl],
        ),
        (
            "a link's address beside a letter with a diacritic",
            &[],
            &[Difference::NamedLinkSource],
        ),
        (
            "an autolink",
            &["https://example.org/a", "https://example.org/a"],
            &[Difference::LinkText],
        ),
        (
            "spoiler vector: an autolink in a spoiler",
            &["https://auto.example/a", "https://auto.example/a"],
            &[Difference::LinkText],
        ),
        (
            "spoiler vector: markers in an autolink's address",
            &["https://a.example/||x||", "https://a.example/||x"],
            &[Difference::LinkText],
        ),
        (
            "a literal link with an escape",
            &["https://x.example/a_b"],
            &[Difference::LiteralLinkMarkup],
        ),
        (
            "a literal link with a reference",
            &["https://x.example/a&b"],
            &[Difference::LiteralLinkMarkup],
        ),
        (
            "a literal link with emphasis inside",
            &["https://www.example.org/"],
            &[Difference::LiteralLinkMarkup],
        ),
        ("upper case schemes", &[], &[Difference::ExplicitUrlCase]),
        (
            "an explicit URL after CJK text",
            &[],
            &[Difference::ExplicitUrlAfterWord],
        ),
        (
            "an explicit URL after a letter",
            &[],
            &[Difference::ExplicitUrlAfterWord],
        ),
        (
            "a link before a next line character",
            &["https://x.example/a", "https://y.example/c%EF%BB%BFd"],
            &[Difference::ExplicitUrlEnd],
        ),
        (
            "an explicit URL holding quotes",
            &["https://example.com/", "https://example.org/"],
            &[Difference::ExplicitUrlEnd],
        ),
        (
            "an explicit URL longer in bytes than may be linked",
            &[],
            &[Difference::ExplicitUrlLength],
        ),
        (
            "quotes opened past the limit around a spoiler and a link",
            &["https://e.example/"],
            &[Difference::PlainPastNesting],
        ),
    ];

    /// The server finds, in each of `spec/markup/trees.json`'s cases, which both clients' tests
    /// run, the http(s) links their trees name, in order, before the cap and the dedupe, but for
    /// the cases [`DIFFERENCES`] names, where it finds what that says.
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
        for (name, _, _) in DIFFERENCES {
            assert!(names.contains(name), "no case is named {name:?}");
        }
        for vector in vectors {
            let name = vector["name"].as_str().expect("a name");
            let content = vector["content"].as_str().expect("content");
            let mut drawn = Vec::new();
            drawn_links(&vector["tree"], &mut drawn);
            let found = candidates(content);
            match DIFFERENCES.iter().find(|(known, _, _)| *known == name) {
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
    fn extracts_reference_links() {
        let md = "See [the ref][foo] page.\n\n[foo]: https://ref.example.com/";
        assert_eq!(urls_from(md), vec!["https://ref.example.com/".to_string()],);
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
