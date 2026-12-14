//! Links named by their author's words, shown as the text they were written as
//! (`remarkLiteralLinks.ts`).

use crate::markers::append_text;
use crate::syntax::{Extent, Kind, Named, Node, Text};

/// Shows a link named by its author's words as the text it was written as, so a message's links
/// read as the addresses they open: `[my bank](https://evil.example)` shows those characters,
/// and the address in it is then linked as a bare one is ([`crate::bare_links`]). An autolink
/// (`<https://…>`) is kept, since its words cannot differ from where it leads, and so is an
/// email address GFM linked. GFM's literal `https://…` and `www.…` become text too, to be
/// linked by [`crate::linkify`]'s rules. A definition line, a block of its own, becomes a
/// paragraph. The literal text joins the text beside it, so it is read on as typed text is,
/// and the text made knows where it was written, for whoever writes the message out again
/// ([`crate::mask_spoilers`]).
pub fn write_out(tree: &mut Node, source: &str) {
    replace_named(tree, source);
    join_text(tree);
}

fn replace_named(node: &mut Node, source: &str) {
    for child in &mut node.children {
        let named = matches!(child.kind, Kind::Link { .. } | Kind::Named(_));
        let written = if named {
            written_as(child, source)
        } else {
            None
        };
        let Some(written) = written else {
            replace_named(child, source);
            continue;
        };
        // An autolink starts with `<`; an email address GFM linked is kept, since
        // `linkify` does not link those.
        if let Kind::Link { url, .. } = &child.kind
            && (written.starts_with('<')
                || (!written.starts_with('[') && url.starts_with("mailto:")))
        {
            replace_named(child, source);
            continue;
        }
        let text = Node::new(
            Kind::Text(Text {
                value: written,
                markers: None,
            }),
            child.extent,
            Vec::new(),
        );
        *child = if matches!(child.kind, Kind::Named(Named::Definition)) {
            Node::new(Kind::Paragraph, child.extent, vec![text])
        } else {
            text
        };
    }
}

/// The source `node` was parsed from (`writtenAs`). A literal link GFM found in text after
/// parsing has no position, and is its one text child; any other node without one is `None`.
fn written_as(node: &Node, source: &str) -> Option<String> {
    if let (Some(start), Some(end)) = (node.extent.start, node.extent.end) {
        return Some(source[start..end].to_owned());
    }
    match (&node.kind, node.children.as_slice()) {
        (Kind::Link { .. }, [only]) => only.as_text().map(|text| text.value.clone()),
        _ => None,
    }
}

/// Joins each run of adjacent text nodes into one, written from the first's start to the
/// last's end, reading for spoiler markers as its parts did.
fn join_text(node: &mut Node) {
    let mut joined: Vec<Node> = Vec::with_capacity(node.children.len());
    for mut child in std::mem::take(&mut node.children) {
        join_text(&mut child);
        if let (Some(before), Kind::Text(here)) = (joined.last_mut(), &child.kind)
            && let Kind::Text(before_text) = &mut before.kind
        {
            before.extent = Extent {
                start: before.extent.start,
                end: child.extent.end,
            };
            append_text(before_text, here);
            continue;
        }
        joined.push(child);
    }
    node.children = joined;
}
