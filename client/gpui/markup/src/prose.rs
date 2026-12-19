//! Which of a text being written is prose, whose spelling a reader wants checked: everything but
//! code, links, tags, and emoji. It is told by the text's syntax tree and by the same rules the
//! message's other readings find bare links, tags, and custom emoji by, so a word is left alone
//! exactly where it will not be drawn as words.

use crate::linkify::{TextRun, linkify};
use crate::syntax::{Kind, Node};
use crate::{custom_emoji, limits, mentions, parsed_addresses, reply_preview, syntax};
use std::ops::Range;

/// The stretches of `source`, in order and apart, that are prose, as byte ranges. A text that
/// opens or nests too deeply to be drawn as Markdown has none.
pub fn prose(source: &str) -> Vec<Range<usize>> {
    if limits::opens_too_deeply(source) {
        return Vec::new();
    }
    let mut found = Vec::new();
    of_node(&syntax::parsed(source), source, &mut found);
    found.sort_by_key(|range| range.start);
    found
}

fn of_node(node: &Node, source: &str, found: &mut Vec<Range<usize>>) {
    let written = match (node.extent.start, node.extent.end) {
        (Some(start), Some(end)) => source.get(start..end).map(|written| (start, written)),
        _ => None,
    };
    match &node.kind {
        Kind::Text(_) => {
            if let Some((start, written)) = written {
                found.extend(
                    of_text(written)
                        .into_iter()
                        .map(|range| start + range.start..start + range.end),
                );
            }
        }
        // `[words](url)` is shown as it was written, its words prose; an autolink, a literal
        // link, and an email address hold nothing but the address.
        Kind::Link { .. } if !written.is_some_and(|(_, written)| written.starts_with('[')) => {}
        Kind::Code { .. } | Kind::InlineCode { .. } | Kind::Html { .. } => {}
        _ => {
            for child in &node.children {
                of_node(child, source, found);
            }
        }
    }
}

/// The prose of `text`, which holds no Markdown but text.
fn of_text(text: &str) -> Vec<Range<usize>> {
    let mut left_out: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for run in linkify(text) {
        let (TextRun::Text(run_text) | TextRun::Link { text: run_text, .. }) = &run;
        let end = at + run_text.len();
        if matches!(run, TextRun::Link { .. }) {
            left_out.push(at..end);
        }
        at = end;
    }
    left_out.extend(parsed_addresses::emails_in(text));
    left_out.extend(mentions::written_in(text));
    left_out.extend(custom_emoji::written_in(text));
    left_out.extend(reply_preview::shortcodes_in(text));
    left_out.sort_by_key(|range| range.start);
    let mut kept = Vec::new();
    let mut from = 0;
    for range in left_out {
        if range.start > from {
            kept.push(from..range.start);
        }
        from = from.max(range.end);
    }
    if from < text.len() {
        kept.push(from..text.len());
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::prose;

    fn written(source: &str) -> Vec<&str> {
        prose(source)
            .into_iter()
            .map(|range| source[range].trim())
            .filter(|kept| !kept.is_empty())
            .collect()
    }

    #[test]
    fn code_links_tags_and_emoji_are_left_out() {
        for (source, kept) in [
            ("plain words", vec!["plain words"]),
            ("run `teh cmd` now", vec!["run", "now"]),
            (
                "before\n\n```rust\nteh cmd\n```\n\nafter",
                vec!["before", "after"],
            ),
            (
                "see https://exmaple.org/teh?q=wrod, then",
                vec!["see", ", then"],
            ),
            ("see exmaple.org/teh then", vec!["see", "then"]),
            ("ask kate@exmaple.org today", vec!["ask", "today"]),
            ("ask <https://exmaple.org/teh> today", vec!["ask", "today"]),
            (
                "<@0192d1c4-0000-7000-8000-00000000abcd> and @everyone here",
                vec!["and", "here"],
            ),
            (
                "a <:0192d1c4-0000-7000-8000-00000000abcd> b :blobcta: c",
                vec!["a", "b", "c"],
            ),
            ("a <b clas=x>bold</b> word", vec!["a", "bold", "word"]),
        ] {
            assert_eq!(written(source), kept, "{source:?}");
        }
    }

    #[test]
    fn a_links_words_are_prose_and_its_address_is_not() {
        assert_eq!(
            written("my [teh bank](https://exmaple.org)"),
            ["my", "teh bank"]
        );
    }

    #[test]
    fn an_address_is_left_out_as_far_as_it_is_drawn() {
        for (source, kept) in [
            (
                "[teh https://a.example/wrod](https://b.example/wrod) here",
                vec!["teh", "here"],
            ),
            (
                "[teh](<https://x.example/wrod wrod>) here",
                vec!["teh", "here"],
            ),
            // The address takes the bracket and what follows it, and emphasis ends it.
            ("[https://a.example/teh]wrod here", vec!["[", "here"]),
            (
                "[https://a.example/*teh* here][r]",
                vec!["[", "teh", "here][r]"],
            ),
            ("[kate@exmaple.org] here", vec!["[", "] here"]),
            // A name with an accented letter is no address, and none of it is taken for one.
            ("see bücher.de today", vec!["see bücher.de today"]),
        ] {
            assert_eq!(written(source), kept, "{source:?}");
        }
    }

    #[test]
    fn marks_around_words_are_not_part_of_them() {
        assert_eq!(written("_wurld_ and **teh**"), ["wurld", "and", "teh"]);
        assert_eq!(written("> teh\n> quote"), ["teh\n> quote"]);
        assert_eq!(written("# Teh title\n\n- wrod"), ["Teh title", "wrod"]);
    }

    #[test]
    fn ranges_are_of_the_source_in_order() {
        let source = "日本語 `コード` русский";
        let ranges = prose(source);
        assert_eq!(&source[ranges[0].clone()], "日本語 ");
        assert_eq!(&source[ranges[1].clone()], " русский");
    }
}
