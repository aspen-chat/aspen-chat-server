//! Custom emoji: `<:id>`, as the server stores a reference to one (`remarkCustomEmoji.ts`).

use crate::mentions::UUID;
use crate::syntax::{Extent, Kind, Node, split_at, split_texts};
use regex::Regex;
use std::sync::LazyLock;

/// A reference to a custom emoji, its id captured (`EMOJI_REFERENCE`).
static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("<:({UUID})>")).expect("a valid pattern"));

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
