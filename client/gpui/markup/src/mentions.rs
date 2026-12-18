//! Tags: `<@user-id>`, `<@&role-id>`, and `@everyone`, as the server reads them
//! (`server/app/src/mention.rs`; the TypeScript client's `remarkMentions.ts`).

use crate::js;
use crate::syntax::{Extent, Kind, MentionKind, Node, split_at, split_texts};
use regex::Regex;
use std::sync::LazyLock;

/// A UUID as a tag or a custom emoji writes it, of either case.
pub(crate) const UUID: &str =
    "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";

/// A tag, or `@everyone`, which [`stands_alone`] must say is not inside a word.
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("<@(&?)({UUID})>|@everyone")).expect("a valid pattern"));

/// A character a word is made of, which `@everyone` may not stand beside.
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]").expect("a valid pattern"));

/// The longest `@` word a message box completes, in characters.
const MAX_QUERY: usize = 32;

/// An `@` word typed just before a message box's caret: where its `@` is, in bytes, and what
/// follows it, which the box offers tags for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub start: usize,
    pub query: String,
}

/// The `@` word being typed just before `caret` (a byte offset), if any, as `tagQueryAt`'s
/// `(^|[\s([{])@([^\s@<>]{0,32})$` finds it in the text before the caret.
pub fn query_at(text: &str, caret: usize) -> Option<Query> {
    let before = text.get(..caret)?;
    let mut word_start = before.len();
    for (count, (at, c)) in before.char_indices().rev().enumerate() {
        if js::is_whitespace(c) || matches!(c, '@' | '<' | '>') {
            if c != '@' {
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

/// Turns tags in text into [`Kind::Mention`] nodes, each holding the text it was written as.
/// Code is not text in the tree, so a tag written in code stays as it was.
pub fn find(tree: &mut Node) {
    split_texts(tree, true, &mut |value| split_at(value, tags(value)));
}

/// Where `text`, which holds no code, writes tags.
pub fn written_in(text: &str) -> Vec<std::ops::Range<usize>> {
    tags(text).into_iter().map(|(range, _)| range).collect()
}

fn tags(value: &str) -> Vec<(std::ops::Range<usize>, Node)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(captures) = TAG.captures_at(value, from) {
        let whole = captures.get(0).expect("the whole match");
        let id = captures.get(2);
        if id.is_none() && !stands_alone(value, whole.range()) {
            // Where `@everyone` is inside a word, a match may yet start at the next character.
            from = whole.start() + 1;
            continue;
        }
        let kind = match (id, captures.get(1).map(|amp| amp.as_str())) {
            (None, _) => MentionKind::Everyone,
            (Some(_), Some("&")) => MentionKind::Role,
            (Some(_), _) => MentionKind::User,
        };
        let id = id.map_or_else(String::new, |id| id.as_str().to_ascii_lowercase());
        let mention = Node::new(
            Kind::Mention { kind, id },
            Extent::default(),
            vec![Node::text(whole.as_str())],
        );
        found.push((whole.range(), mention));
        from = whole.end();
    }
    found
}

/// Whether the `@everyone` at `range` of `value` has no character of a word on either side.
fn stands_alone(value: &str, range: std::ops::Range<usize>) -> bool {
    let is_word = |c: Option<char>| c.is_some_and(|c| WORD.is_match(c.encode_utf8(&mut [0; 4])));
    !is_word(value[..range.start].chars().next_back())
        && !is_word(value[range.end..].chars().next())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(start: usize, query: &str) -> Option<Query> {
        Some(Query {
            start,
            query: query.to_owned(),
        })
    }

    #[test]
    fn finds_the_at_word_being_typed() {
        assert_eq!(query_at("hi @ka", 6), query(3, "ka"));
        assert_eq!(query_at("@", 1), query(0, ""));
        assert_eq!(query_at("mail@ka", 7), None);
        assert_eq!(query_at("hi @kate done", 13), None);
        assert_eq!(query_at("(@ka", 4), query(1, "ka"));
        assert_eq!(query_at("@a<b", 4), None);
        // Any script, counted in characters, after any space JavaScript's `\s` knows.
        assert_eq!(query_at("さん\u{3000}@かて", 16), query(9, "かて"));
        let longest = format!("@{}", "é".repeat(32));
        assert_eq!(query_at(&longest, longest.len()), query(0, &"é".repeat(32)));
        let longer = format!("@{}", "é".repeat(33));
        assert_eq!(query_at(&longer, longer.len()), None);
        // A caret inside a character finds nothing.
        assert_eq!(query_at("@é", 2), None);
    }
}
