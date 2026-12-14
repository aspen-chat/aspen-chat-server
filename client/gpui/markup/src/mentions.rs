//! Tags: `<@user-id>`, `<@&role-id>`, and `@everyone`, as the server reads them
//! (`server/app/src/mention.rs`; the TypeScript client's `remarkMentions.ts`).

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

/// Turns tags in text into [`Kind::Mention`] nodes, each holding the text it was written as.
/// Code is not text in the tree, so a tag written in code stays as it was.
pub fn find(tree: &mut Node) {
    split_texts(tree, true, &mut |value| split_at(value, tags(value)));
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
