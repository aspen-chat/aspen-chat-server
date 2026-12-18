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

/// Candidate links, leftmost first (`CANDIDATE`). The first branch is an explicit `http` or
/// `https` URL. The second is a bare domain: dot-separated labels ending in a TLD, then an
/// optional port and path; it must not follow a word character, `@`, `.`, `/`, or `-`
/// ([`follows_word`]), which rules out email addresses, the tails of URLs already matched, and
/// version numbers, nor may its TLD be followed by a letter, digit, or hyphen, or by a dot and
/// another label ([`runs_on`]), so a file name (`first.mp4`, `holiday.photo.mp4`) is no domain.
/// The TypeScript pattern is case-insensitive without Unicode, so its letters are ASCII's alone,
/// and its `\s` is JavaScript's ([`js::WHITESPACE_CLASS`]).
static CANDIDATE: LazyLock<Regex> = LazyLock::new(|| {
    let space = js::WHITESPACE_CLASS;
    let label = "[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?";
    Regex::new(&format!(
        r"([hH][tT][tT][pP][sS]?://[^{space}<>]+)|((?:{label}\.)+([a-zA-Z]{{2,63}}))(:[0-9]{{1,5}})?((?:/[^{space}<>]*)?)"
    ))
    .expect("a valid pattern")
});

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
pub fn linkify(content: &str) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let mut last = 0;
    let mut from = 0;
    while let Some(captures) = CANDIDATE.captures_at(content, from) {
        let whole = captures.get(0).expect("the whole match");
        let explicit = captures.get(1);
        if explicit.is_none()
            && (follows_word(content, whole.start())
                || runs_on(content, captures.get(3).expect("a bare domain's TLD").end()))
        {
            // The bare domain's branch may match from the next character on.
            from = whole.start() + 1;
            continue;
        }
        from = whole.end();
        if whole.len() > MAX_LINK_LENGTH && js::length(whole.as_str()) > MAX_LINK_LENGTH {
            continue;
        }
        let text = match explicit {
            Some(explicit) => explicit.as_str(),
            None => {
                let domain = captures.get(2).map_or("", |m| m.as_str());
                let tld = captures.get(3).map_or("", |m| m.as_str());
                let port = captures.get(4).map(|m| m.as_str());
                let path = captures.get(5).map_or("", |m| m.as_str());
                if !is_linkable_domain(domain, tld, port, path) {
                    continue;
                }
                // The domain, port, and path are the whole match, one after another.
                whole.as_str()
            }
        };
        let text = trim_trailing(text);
        if text.is_empty() {
            continue;
        }
        let start = whole.start();
        if start > last {
            runs.push(TextRun::Text(content[last..start].to_owned()));
        }
        runs.push(TextRun::Link {
            url: match explicit {
                Some(_) => text.to_owned(),
                None => format!("https://{text}"),
            },
            text: text.to_owned(),
        });
        last = start + text.len();
    }
    if last < content.len() {
        runs.push(TextRun::Text(content[last..].to_owned()));
    }
    runs
}

/// Whether the character before `at` is one a bare domain may not follow: a word character,
/// `@`, `.`, `/`, or `-` (`(?<![\w@./-])`, with `\w` ASCII's).
fn follows_word(content: &str, at: usize) -> bool {
    content[..at]
        .bytes()
        .next_back()
        .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'@' | b'.' | b'/' | b'-'))
}

/// Whether the name a bare domain's TLD ends at `at` goes on past it: a letter, digit, or hyphen
/// follows, or a dot and another label (`(?![a-z0-9-]|\.[a-z0-9])`, ASCII's). The TypeScript
/// pattern's lookahead fails there whatever labels it backtracks to, since a shorter TLD is
/// followed by a letter and a TLD among the labels by a dot and the next, so no bare domain is
/// found from where this one starts. A name is read whole as the server's extractor reads it:
/// `first.mp4` is not `first.mp`, nor `holiday.photo.mp4` `holiday.photo`.
fn runs_on(content: &str, at: usize) -> bool {
    let label = |b: &u8| b.is_ascii_alphanumeric();
    match content.as_bytes()[at..] {
        [b'-', ..] => true,
        [b'.', ref next, ..] => label(next),
        [ref next, ..] => label(next),
        [] => false,
    }
}

fn is_linkable_domain(domain: &str, tld: &str, port: Option<&str>, path: &str) -> bool {
    let lower = tld.to_ascii_lowercase();
    if !KNOWN_TLDS.contains(lower.as_str()) {
        return false;
    }
    if !EXTENSION_LIKE_TLDS.contains(&lower.as_str()) {
        return true;
    }
    port.is_some()
        || !path.is_empty()
        || domain
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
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
