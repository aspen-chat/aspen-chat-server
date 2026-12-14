//! Bare domains and URLs in text, made links (`remarkBareLinks.ts`).

use crate::linkify::{TextRun, linkify};
use crate::syntax::{Extent, Kind, Node, split_texts};

/// Turns bare domains and URLs in text into links, by the rules the server's preview extractor
/// follows ([`linkify`]): `http(s)` URLs, and bare domains such as `github.io/pages`. GFM's own
/// literal links reach it as text ([`crate::literal_links`]). Code is not text in the tree, and
/// a link's own text is left as it is.
pub fn link(tree: &mut Node) {
    split_texts(tree, false, &mut |value| {
        let runs = linkify(value);
        if !runs.iter().any(|run| matches!(run, TextRun::Link { .. })) {
            return None;
        }
        Some(
            runs.into_iter()
                .map(|run| match run {
                    TextRun::Text(text) => Node::text(text),
                    TextRun::Link { url, text } => Node::new(
                        Kind::Link { url, title: None },
                        Extent::default(),
                        vec![Node::text(text)],
                    ),
                })
                .collect(),
        )
    });
}
