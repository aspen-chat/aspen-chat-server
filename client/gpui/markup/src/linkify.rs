//! Bare domains and URLs in text, found as links (`linkify.ts`), by the rules the server's
//! link preview extractor follows (`server/app/src/link_preview/urls.rs`).

use crate::js;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

/// A run of text: either plain, or a link to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextRun {
    Text(String),
    Link {
        /// Where it leads: the text itself for an explicit URL, over `https` for a bare domain.
        url: String,
        text: String,
    },
}

/// Every TLD IANA delegates, lower case, for recognising bare domains such as `github.io`: the
/// list the server finds links to preview by, which the TypeScript client's test holds its own
/// to.
static KNOWN_TLDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    include_str!("../../../../server/app/src/link_preview/tlds.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
});

/// TLDs that are far more often file extensions in chat about software (`main.rs`, `setup.py`)
/// than domains. A bare two-label token with one of these is left as text; a port, a path, or a
/// `www.` prefix makes the intent clear and links it anyway.
const EXTENSION_LIKE_TLDS: [&str; 6] = ["rs", "py", "sh", "md", "pl", "ps"];

/// A letter of the Latin script, which the bare domains [`bare_domain_at`] finds are written in.
static LATIN_LETTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{Script=Latin}&&\p{L}]$").expect("a valid pattern"));

/// A combining mark, which belongs to the letter before it.
static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{M}$").expect("a valid pattern"));

/// Punctuation that usually belongs to the sentence rather than the link when it ends one, and
/// `|`, which no address ends with unencoded (a spoiler's closing `||`).
const TRAILING: [char; 9] = ['.', ',', ';', ':', '!', '?', '\'', '"', '|'];

/// The longest candidate, in UTF-16 code units as the TypeScript client counts, that becomes a
/// link; a longer one is left as text. The server's preview extractor skips longer ones too, so
/// what is drawn as a link is what gets a preview.
pub const MAX_LINK_LENGTH: usize = 2048;

/// Splits message text into plain runs and links. Explicit URLs and bare domains with a known
/// TLD both link, the latter over `https`. Sentence punctuation after a link is left as text,
/// and a closing bracket is only kept when the link itself opened one, so a parenthesised URL
/// such as `(see https://example.org/a_(b))` ends at the right place. A candidate longer than
/// [`MAX_LINK_LENGTH`] stays text.
///
/// It reads the text once, finding what the TypeScript client's pattern (`CANDIDATE`) does,
/// leftmost first: at each place an explicit URL ([`explicit_end`]), else a bare domain
/// ([`bare_domain_at`]), and it goes on after the whole of either, so neither is found inside the
/// other.
pub fn linkify(content: &str) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut last = 0;
    let mut at = 0;
    while let Some(c) = content[at..].chars().next() {
        let start = at;
        let explicit = if let Some(end) = explicit_end(content, at) {
            at = end;
            true
        } else if c.is_ascii_alphanumeric() {
            match bare_domain_at(content, at) {
                Ok(bare) => {
                    at = bare.end;
                    if !bare.is_linkable() {
                        continue;
                    }
                }
                Err(next) => {
                    at = next;
                    continue;
                }
            }
            false
        } else {
            at += c.len_utf8();
            continue;
        };
        let whole = &content[start..at];
        if too_long(whole) {
            continue;
        }
        let text = trim_trailing(whole);
        if start > last {
            runs.push(TextRun::Text(content[last..start].to_owned()));
        }
        last = start + text.len();
        runs.push(link(text, explicit));
    }
    if last < content.len() {
        runs.push(TextRun::Text(content[last..].to_owned()));
    }
    runs
}

/// Splits the destination of a named link, a picture, or a definition into runs
/// (`linkifyDestination`). Markdown has said where it begins and ends, so one that is an address
/// is a link whole, whatever it ends with and whatever white space it holds (`<https://a b>`),
/// which its `url` has percent-encoded, since reading a URL drops a tab and white space ending it.
/// One that is none, or begins with something else, is read as [`linkify`] reads any text.
pub fn linkify_destination(written: &str) -> Vec<TextRun> {
    let explicit = explicit_end(written, 0).is_some();
    let is_address = explicit
        || written.starts_with(|c: char| c.is_ascii_alphanumeric())
            && bare_domain_at(written, 0).is_ok_and(|bare| {
                bare.is_linkable() && (bare.has_path || bare.end == written.len())
            });
    if !is_address {
        return linkify(written);
    }
    vec![if too_long(written) {
        TextRun::Text(written.to_owned())
    } else {
        link(written, explicit)
    }]
}

/// A link to the address `text` is, over `https` unless it is `explicit`.
fn link(text: &str, explicit: bool) -> TextRun {
    let scheme = if explicit { "" } else { "https://" };
    TextRun::Link {
        url: format!("{scheme}{text}")
            .replace(' ', "%20")
            .replace('\t', "%09"),
        text: text.to_owned(),
    }
}

fn too_long(candidate: &str) -> bool {
    candidate.len() > MAX_LINK_LENGTH && js::length(candidate) > MAX_LINK_LENGTH
}

/// How far an address goes in `rest`: to JavaScript's white space ([`js::is_whitespace`]), or an
/// angle bracket.
fn address_length(rest: &str) -> usize {
    rest.find(|c| js::is_whitespace(c) || matches!(c, '<' | '>'))
        .unwrap_or(rest.len())
}

/// Where the explicit `http://` or `https://` URL starting at `at`, its scheme in either case,
/// ends, or `None` where none does. It may follow anything, and needs a character after its
/// slashes.
fn explicit_end(content: &str, at: usize) -> Option<usize> {
    let scheme = scheme_length(&content.as_bytes()[at..])?;
    let length = address_length(&content[at + scheme..]);
    (length > 0).then_some(at + scheme + length)
}

/// The length of the `http://` or `https://` that `bytes` begins with, in either case.
fn scheme_length(bytes: &[u8]) -> Option<usize> {
    [&b"https://"[..], b"http://"]
        .into_iter()
        .find(|scheme| {
            bytes
                .get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        })
        .map(<[u8]>::len)
}

/// A bare domain found in text, with its port and path.
struct BareDomain<'a> {
    /// The dot-separated labels, ending in the TLD.
    name: &'a str,
    tld: &'a str,
    has_port: bool,
    has_path: bool,
    /// Where its path ends, or its port or name where it has none, the punctuation the link
    /// leaves out still before it.
    end: usize,
}

impl BareDomain<'_> {
    /// Whether it is a link (`isLinkableDomain`): its TLD is one IANA delegates, and one
    /// [`EXTENSION_LIKE_TLDS`] names comes with a port, a path, or `www.`.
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

/// The bare domain starting at `at`, an ASCII letter or digit: dot-separated labels of ASCII
/// letters, digits, and inner hyphens, the last all letters, then an optional port and path.
/// Where none starts there, the next place a link may start: after the whole name, unless it
/// ends with an explicit URL's scheme (`xhttps://`), since no bare domain starts inside a name.
///
/// It may not follow an ASCII letter, digit, `_`, `@`, `.`, `/`, or `-`, which rules out email
/// addresses, the tails of URLs, and version numbers. Its name is read whole: an ASCII letter,
/// digit, or hyphen after it, or a dot and another label, continue the name, so a file name
/// (`first.mp4`, `holiday.photo.mp4`) is no domain. A letter of the Latin script outside ASCII
/// is of the name too ([`follows_latin_letter`], [`goes_on_in_latin`]), and no domain with one is
/// found (`bücher.de`, `example.comé`). Text in another script may stand directly before or after
/// a domain, as Chinese and Japanese have no spaces between words (`見てexample.comです`).
fn bare_domain_at(content: &str, at: usize) -> Result<BareDomain<'_>, usize> {
    let bytes = content.as_bytes();
    let label_byte = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_alphanumeric);
    let mut end = at;
    loop {
        match bytes.get(end) {
            Some(b) if b.is_ascii_alphanumeric() || *b == b'-' => end += 1,
            Some(b'.') if label_byte(end + 1) => end += 1,
            _ => break,
        }
    }
    let name = &content[at..end];
    let none = || {
        // The scheme's own letters are all a name holds of it.
        let scheme = ["https", "http"].into_iter().map(str::len).find(|length| {
            end - at >= *length && scheme_length(&bytes[end - length..]) == Some(length + 3)
        });
        // From the place itself on, so that what started here is not read again.
        scheme.map_or(end, |length| end - length).max(at + 1)
    };
    let follows_word = at.checked_sub(1).is_some_and(|before| {
        bytes[before].is_ascii_alphanumeric()
            || matches!(bytes[before], b'_' | b'@' | b'.' | b'/' | b'-')
    });
    // Each label starts with a letter or digit, as the name does and as each dot in it is
    // followed by one, so only its end is left to check.
    let Some((labels, tld)) = name.rsplit_once('.') else {
        return Err(none());
    };
    if follows_word
        || labels.split('.').any(|label| label.ends_with('-'))
        || !(2..=63).contains(&tld.len())
        || !tld.bytes().all(|b| b.is_ascii_alphabetic())
        || follows_latin_letter(content, at)
        || goes_on_in_latin(content, end)
    {
        return Err(none());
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
        end += address_length(&content[end..]);
    }
    Ok(BareDomain {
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
fn follows_latin_letter(content: &str, at: usize) -> bool {
    content[..at]
        .chars()
        .rev()
        .find(|c| !is_mark(*c))
        .is_some_and(is_latin_letter)
}

/// Whether the name that ends at `end` goes on in letters of the Latin script outside ASCII: one
/// follows, a combining mark does, which makes one of its last letter, or a dot and one do.
fn goes_on_in_latin(content: &str, end: usize) -> bool {
    let mut after = content[end..].chars();
    match after.next() {
        Some('.') => after.next().is_some_and(is_latin_letter),
        Some(c) => is_mark(c) || is_latin_letter(c),
        None => false,
    }
}

/// `text` without the sentence punctuation that ends it, nor a closing bracket it did not open
/// (with the punctuation before that), in one pass from each end (`trimTrailing`).
fn trim_trailing(text: &str) -> &str {
    let mut unmatched: isize = 0;
    for c in text.chars() {
        match c {
            ')' => unmatched += 1,
            '(' => unmatched -= 1,
            _ => {}
        }
    }
    let mut end = text.len();
    loop {
        while let Some(c) = text[..end].chars().next_back()
            && TRAILING.contains(&c)
        {
            end -= 1;
        }
        if text[..end].ends_with(')') && unmatched > 0 {
            unmatched -= 1;
            end -= 1;
        } else {
            return &text[..end];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> TextRun {
        TextRun::Text(text.to_owned())
    }

    fn link(url: &str, text: &str) -> TextRun {
        TextRun::Link {
            url: url.to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn splits_out_links_keeping_the_text_around_them() {
        assert_eq!(linkify("hello there"), vec![text("hello there")]);
        assert_eq!(linkify(""), vec![]);
        assert_eq!(
            linkify("see https://example.org/x?y=1 and http://a.b now"),
            vec![
                text("see "),
                link("https://example.org/x?y=1", "https://example.org/x?y=1"),
                text(" and "),
                link("http://a.b", "http://a.b"),
                text(" now"),
            ]
        );
        assert_eq!(
            linkify("(see https://example.org/a_(b))."),
            vec![
                text("(see "),
                link("https://example.org/a_(b)", "https://example.org/a_(b)"),
                text(")."),
            ]
        );
    }

    #[test]
    fn links_bare_domains_with_a_known_tld() {
        assert_eq!(
            linkify("try facebook.com or GitHub.io/pages, then docs.rs/serde."),
            vec![
                text("try "),
                link("https://facebook.com", "facebook.com"),
                text(" or "),
                link("https://GitHub.io/pages", "GitHub.io/pages"),
                text(", then "),
                link("https://docs.rs/serde", "docs.rs/serde"),
                text("."),
            ]
        );
        for plain in [
            "edit main.rs and setup.py",
            "mail me at kate@example.com",
            "bump to 1.2.3 or v2.0",
            "not a site: thing.notatld",
            "ftp://x.y",
            "e.g. this",
        ] {
            assert_eq!(linkify(plain), vec![text(plain)]);
        }
    }

    /// A name read whole is no domain, and the search goes on past it (`spec/markup/trees.json`
    /// holds the rest of the boundary's cases).
    #[test]
    fn a_file_name_is_passed_over() {
        assert_eq!(
            linkify("first.mp4, holiday.photo.mp4 then example.com-x or example.com."),
            vec![
                text("first.mp4, holiday.photo.mp4 then example.com-x or "),
                link("https://example.com", "example.com"),
                text("."),
            ]
        );
    }

    /// `spec/markup/trees.json` holds the boundary's cases.
    #[test]
    fn a_name_with_a_letter_outside_ascii_in_it_is_read_as_one() {
        for name in [
            "bücher.de",
            "example.comé",
            "example.com.é",
            "cafe\u{301}.com",
        ] {
            assert_eq!(linkify(name), vec![text(name)]);
        }
        assert_eq!(
            linkify("見てexample.comです"),
            vec![
                text("見て"),
                link("https://example.com", "example.com"),
                text("です"),
            ]
        );
    }

    #[test]
    fn links_a_destination_that_is_an_address_whole() {
        for (written, url) in [
            ("https://example.org/a b.)", "https://example.org/a%20b.)"),
            ("example.org/a\tb ", "https://example.org/a%09b%20"),
            ("example.org", "https://example.org"),
        ] {
            assert_eq!(linkify_destination(written), vec![link(url, written)]);
        }
        for other in [
            "/a b",
            "first.mp4",
            "example.org b",
            " https://example.org/a",
            ".example.org/a",
            "",
        ] {
            assert_eq!(linkify_destination(other), linkify(other));
        }
        let longest = format!(
            "https://example.org/{}",
            " a".repeat((MAX_LINK_LENGTH - 20) / 2)
        );
        assert_eq!(
            linkify_destination(&longest),
            vec![link(&longest.replace(' ', "%20"), &longest)]
        );
        let longer = format!("{longest}a");
        assert_eq!(linkify_destination(&longer), vec![text(&longer)]);
    }

    #[test]
    fn trims_long_runs_of_brackets_and_punctuation() {
        let parens = format!("https://a{}", ")".repeat(1990));
        assert_eq!(
            linkify(&parens),
            vec![link("https://a", "https://a"), text(&")".repeat(1990))]
        );
    }

    #[test]
    fn leaves_a_candidate_longer_than_a_link_may_be_as_text() {
        let long = format!("https://example.org/{}", "a".repeat(MAX_LINK_LENGTH));
        assert_eq!(
            linkify(&format!("{long} https://example.org/b")),
            vec![
                text(&format!("{long} ")),
                link("https://example.org/b", "https://example.org/b"),
            ]
        );
        // Counted as the TypeScript client counts, in UTF-16 code units: each é is one.
        let accented = format!("https://example.org/{}", "é".repeat(MAX_LINK_LENGTH - 20));
        assert_eq!(linkify(&accented), vec![link(&accented, &accented)]);
    }
}
