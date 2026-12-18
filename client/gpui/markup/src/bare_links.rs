//! Bare domains and URLs in text, made links (`remarkBareLinks.ts`).

use crate::linkify::{TextRun, linkify, linkify_destination};
use crate::syntax::{Extent, Holds, Kind, Node, Text, replace_texts};
use std::ops::Range;

/// Turns bare domains and URLs in text into links, by the rules the server's preview extractor
/// follows ([`linkify`]): `http(s)` URLs, and bare domains such as `github.io/pages`. GFM's own
/// literal links reach it as text ([`crate::literal_links`]), and so do named links, whose words
/// and destination are each read alone ([`Text::parts`]), a destination as the one address
/// Markdown says it is ([`linkify_destination`]). Code is not text in the tree, or is a part that
/// holds no link, and a link's own text is left as it is.
pub fn link(tree: &mut Node) {
    replace_texts(tree, false, &mut |text| {
        let runs = runs(text);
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

/// The runs of `text`, each of its parts and each stretch of it between parts read alone
/// (`runsOf`); no two runs of plain text are beside each other.
fn runs(text: &Text) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut add = |range: Range<usize>, holds: Holds| {
        let written = &text.value[range];
        let added = match holds {
            Holds::Text => linkify(written),
            Holds::Destination => linkify_destination(written),
            Holds::Code => vec![TextRun::Text(written.to_owned())],
        };
        for run in added {
            match (runs.last_mut(), run) {
                (Some(TextRun::Text(before)), TextRun::Text(after)) => before.push_str(&after),
                (_, run) => runs.push(run),
            }
        }
    };
    let mut at = 0;
    for part in &text.parts {
        add(at..part.range.start, Holds::Text);
        add(part.range.clone(), part.holds);
        at = part.range.end;
    }
    add(at..text.value.len(), Holds::Text);
    runs
}
