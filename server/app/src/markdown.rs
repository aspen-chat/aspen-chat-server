//! The Markdown dialect messages are written in, as the server reads them: CommonMark with
//! GitHub's tables, strikethrough, footnotes, and the rest of its extensions, which is what the
//! client renders (`react-markdown` with `remark-gfm`). Whatever the server finds in a message
//! (links to preview, tags) it finds where the client shows text, and never in code.

mod literals;
pub(crate) mod tree;
mod written;

pub(crate) use literals::emails_in_parsed;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use std::sync::LazyLock;

/// The events of `content` as a message.
pub fn parser(content: &str) -> Parser<'_> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_GFM);
    options.insert(Options::ENABLE_FOOTNOTES);
    Parser::new_ext(content, options)
}

/// `text` written so that a message shows exactly it: a backslash before each character
/// Markdown could read as markup.
pub fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Gives `each` every run of `content` that a message shows as text, never code of any kind:
/// what stands between one piece of markup and the next, its line breaks as `\n`.
pub fn text_runs(content: &str, mut each: impl FnMut(&str)) {
    // A run of text may come as several events; it is read whole, up to the next markup.
    let mut run = String::new();
    let mut code_depth = 0u32;
    for event in parser(content) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                each(&std::mem::take(&mut run));
                code_depth += 1;
            }
            Event::End(TagEnd::CodeBlock) => code_depth = code_depth.saturating_sub(1),
            _ if code_depth > 0 => {}
            Event::Text(text) => run.push_str(&text),
            Event::SoftBreak | Event::HardBreak => run.push('\n'),
            _ => each(&std::mem::take(&mut run)),
        }
    }
    each(&run);
}

/// Whether `c` is white space as the clients' patterns read it, JavaScript's `\s` and `trim`:
/// Unicode's White_Space but for U+0085, and U+FEFF besides, where [`char::is_whitespace`] is
/// White_Space exactly.
pub(crate) fn is_js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// Whether `c` is punctuation or a symbol, as the clients' parser reads one: none past U+FFFF,
/// which it reads as the two halves of UTF-16's pair.
fn is_punctuation(c: char) -> bool {
    c <= '\u{ffff}' && is_symbol(c)
}

/// Whether `c` is punctuation or a symbol: Unicode's `P` and `S`.
fn is_symbol(c: char) -> bool {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{P}\p{S}]$").expect("a valid pattern"));
    if c.is_ascii() {
        c.is_ascii_punctuation()
    } else {
        PATTERN.is_match(c.encode_utf8(&mut [0; 4]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list item whose text is only a definition, with a line of spaces after it, is one
    /// pulldown-cmark before 0.13.6 panics at.
    #[test]
    fn a_list_item_of_only_a_definition_is_read() {
        assert!(parser("- [a]: b\n      \n- c").count() > 0);
    }
}
