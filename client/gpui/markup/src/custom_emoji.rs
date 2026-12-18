//! Custom emoji: `<:id>`, as the server stores a reference to one (`remarkCustomEmoji.ts`).

use crate::js;
use crate::mentions::{Query, UUID};
use crate::syntax::{Extent, Kind, Node, split_at, split_texts};
use regex::Regex;
use std::sync::LazyLock;

/// A reference to a custom emoji, its id captured (`EMOJI_REFERENCE`).
static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("<:({UUID})>")).expect("a valid pattern"));

/// The longest `:` word a message box completes, in characters.
const MAX_QUERY: usize = 32;

/// The `:` word being typed just before `caret` (a byte offset), if any, as `emojiQueryAt`'s
/// `(^|[\s([{]):([^\s:]{0,32})$` finds it in the text before the caret: where its colon is, and
/// what follows it. A colon inside a word (a time, an address) begins nothing.
pub fn query_at(text: &str, caret: usize) -> Option<Query> {
    let before = text.get(..caret)?;
    let mut word_start = before.len();
    for (count, (at, c)) in before.char_indices().rev().enumerate() {
        if js::is_whitespace(c) || c == ':' {
            if c != ':' {
                return None;
            }
            let opens = before[..at]
                .chars()
                .next_back()
                .is_none_or(|c| js::is_whitespace(c) || matches!(c, '(' | '[' | '{'));
            return opens.then(|| Query {
                start: at,
                query: before[word_start..].to_owned(),
            });
        }
        if count == MAX_QUERY {
            return None;
        }
        word_start = at;
    }
    None
}

/// Where `text`, which holds no code, writes references to custom emoji.
pub fn written_in(text: &str) -> Vec<std::ops::Range<usize>> {
    REFERENCE
        .find_iter(text)
        .map(|found| found.range())
        .collect()
}

/// Turns references to custom emoji in text into [`Kind::CustomEmoji`] nodes, each holding the
/// reference as text. Code is not text in the tree, so a reference written in code stays as it
/// was.
pub fn find(tree: &mut Node) {
    split_texts(tree, true, &mut |value| {
        let found = REFERENCE.captures_iter(value).map(|captures| {
            let whole = captures.get(0).expect("the whole match");
            let id = captures[1].to_ascii_lowercase();
            let emoji = Node::new(
                Kind::CustomEmoji { id },
                Extent::default(),
                vec![Node::text(whole.as_str())],
            );
            (whole.range(), emoji)
        });
        split_at(value, found)
    });
}
