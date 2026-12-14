//! Emoticons a message box turns into emoji as they are typed (`emoticons.ts`): where one stands
//! in text, and whether Markdown reads it as code. Turning one into its emoji, around what was
//! picked in the text, is the message box's. `spec/emoticon_vectors.json` holds this and the
//! TypeScript client to the same emoticons.

use crate::js;
use crate::limits::opens_too_deeply;
use markdown::mdast;
use regex::Regex;
use std::sync::LazyLock;

/// Each emoticon and its emoji. Each is one people type as a face and rarely mean otherwise
/// when it stands alone: `8)` and `B)` are left out because they begin numbered and lettered
/// lists, and `D:` because it is a drive.
pub const EMOTICONS: [(&str, &str); 28] = [
    (":)", "🙂"),
    (":-)", "🙂"),
    (":(", "🙁"),
    (":-(", "🙁"),
    (":D", "😃"),
    (":-D", "😃"),
    (";)", "😉"),
    (";-)", "😉"),
    (":P", "😛"),
    (":-P", "😛"),
    (":p", "😛"),
    (":-p", "😛"),
    (":O", "😮"),
    (":-O", "😮"),
    (":o", "😮"),
    (":-o", "😮"),
    (":|", "😐"),
    (":-|", "😐"),
    (":/", "😕"),
    (":-/", "😕"),
    (":'(", "😢"),
    ("<3", "❤️"),
    ("</3", "💔"),
    (">:(", "😠"),
    (":*", "😘"),
    (":-*", "😘"),
    ("XD", "😆"),
    ("xD", "😆"),
];

/// The emoticons longest first, so `>:(` is found before the `:(` it ends with; of one length,
/// as [`EMOTICONS`] lists them.
static LONGEST_FIRST: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    let mut sorted = EMOTICONS.to_vec();
    sorted.sort_by_key(|(emoticon, _)| std::cmp::Reverse(emoticon.len()));
    sorted
});

/// An emoticon found in text, from `start` to `end` (bytes), and the emoji it becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub emoji: &'static str,
}

static PUNCTUATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{P}$").expect("a valid pattern"));

/// Whether `c` (or the text's end, `None`) may stand right after an emoticon for it to be one:
/// a space, a line's end, punctuation (`endsEmoticon`).
pub fn ends_emoticon(c: Option<char>) -> bool {
    c.is_none_or(|c| js::is_whitespace(c) || PUNCTUATION.is_match(c.encode_utf8(&mut [0; 4])))
}

/// The emoticon whose last character is just before `end`, standing on its own: at the start
/// of the text or after a space, so `http:/` and `a:p` are not faces. Only the place before it
/// is judged here; what follows it is the caller's to judge ([`ends_emoticon`]).
pub fn emoticon_ending_at(text: &str, end: usize) -> Option<Found> {
    let before_end = text.get(..end)?;
    LONGEST_FIRST.iter().find_map(|(emoticon, emoji)| {
        let start = before_end.strip_suffix(emoticon)?.len();
        let stands_alone = before_end[..start]
            .chars()
            .next_back()
            .is_none_or(js::is_whitespace);
        stands_alone.then_some(Found { start, end, emoji })
    })
}

/// Every emoticon in `text` that stands on its own, with a space, punctuation, or the end after
/// it (`emoticonsIn`).
pub fn emoticons_in(text: &str) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    let ends = text
        .char_indices()
        .skip(1)
        .map(|(at, _)| at)
        .chain([text.len()]);
    for end in ends {
        if !ends_emoticon(text[end..].chars().next()) {
            continue;
        }
        if let Some(emoticon) = emoticon_ending_at(text, end)
            && emoticon.start >= found.last().map_or(0, |last| last.end)
        {
            found.push(emoticon);
        }
    }
    found
}

/// Whether `offset` falls in a code span or a code block of `source` as CommonMark reads it
/// (`codeHolds`, which reads it with `remark-parse` alone).
fn code_holds(source: &str, offset: usize) -> bool {
    if opens_too_deeply(source) {
        return false;
    }
    let Ok(tree) = markdown::to_mdast(source, &markdown::ParseOptions::default()) else {
        return false;
    };
    // Walked with a stack of its own: a tree may nest as deep as `opens_too_deeply` allows.
    let mut stack = vec![&tree];
    while let Some(node) = stack.pop() {
        let Some(position) = node.position() else {
            continue;
        };
        if offset < position.start.offset || offset >= position.end.offset {
            continue;
        }
        if matches!(node, mdast::Node::Code(_) | mdast::Node::InlineCode(_)) {
            return true;
        }
        if let Some(children) = node.children() {
            stack.extend(children);
        }
    }
    false
}

/// Each length of the runs of backticks in `text`, any of which may open a code span.
fn backtick_runs(text: &str) -> std::collections::BTreeSet<usize> {
    let mut runs = std::collections::BTreeSet::new();
    let mut run = 0;
    for byte in text.bytes().chain([0]) {
        if byte == b'`' {
            run += 1;
        } else if run > 0 {
            runs.insert(run);
            run = 0;
        }
    }
    runs
}

/// Whether the emoticon from `start` to `end` is code rather than a face (`inCode`): inside a
/// code span or block, or inside one still being written, which closing a run of backticks
/// opened before it would make. A fence left open runs to the end of the text already.
pub fn in_code(text: &str, start: usize, end: usize) -> bool {
    if !text.contains('`') && !text.contains("~~~") {
        return false;
    }
    if code_holds(text, start) {
        return true;
    }
    let before = &text[..end];
    backtick_runs(&text[..start])
        .into_iter()
        .any(|run| code_holds(&format!("{before}{}", "`".repeat(run)), start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_emoticon_is_another_text_and_found_alone() {
        for (emoticon, emoji) in EMOTICONS {
            assert_ne!(emoticon, emoji);
            assert_eq!(
                emoticon_ending_at(emoticon, emoticon.len()).map(|found| found.emoji),
                Some(emoji)
            );
        }
    }

    #[test]
    fn stands_alone_after_any_space_javascript_knows() {
        assert!(emoticon_ending_at("a\u{3000}:)", 6).is_some());
        assert!(emoticon_ending_at("a\u{85}:)", 5).is_none());
        assert!(ends_emoticon(Some('、')));
        assert!(!ends_emoticon(Some('a')));
        assert!(ends_emoticon(None));
    }
}
