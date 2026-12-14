//! What a message's spoilers hide, for the places it is shown outside its body: a reply's line,
//! a notification, a search result (`maskSpoilers.ts`), and the link previews a spoiler's links
//! must hide with them (`spoileredLinks.ts`).

use crate::syntax::{Kind, Node};
use crate::{message_tree, spoiler_tree, spoilers::may_hold_spoiler};
use std::collections::BTreeSet;

/// A message body with each spoiler its body would hide written as `word`, for showing a line
/// of it where nothing can be revealed. The rest stays as it was written, Markdown included,
/// but for the text a spoiler was cut from, which reads as the reader is shown it (an escaped
/// `\*` as `*`), and for the markup around text whose place in the body the tree does not
/// record, which is left out. A body that can hold no spoiler ([`may_hold_spoiler`]) is
/// answered without parsing it.
pub fn mask_spoilers(content: &str, word: &str) -> String {
    if !may_hold_spoiler(content) {
        return content.to_owned();
    }
    match spoiler_tree(content) {
        Some(tree) if holds_spoiler(&tree) => written(&tree, content, word),
        _ => content.to_owned(),
    }
}

fn holds_spoiler(node: &Node) -> bool {
    matches!(node.kind, Kind::Spoiler) || node.children.iter().any(holds_spoiler)
}

/// `node` as it was written in `source`, with each spoiler as `word`. A node holding no spoiler
/// is its source, and one holding some is its children with the source between them, wherever
/// both ends of a stretch between are known.
fn written(node: &Node, source: &str, word: &str) -> String {
    if matches!(node.kind, Kind::Spoiler) {
        return word.to_owned();
    }
    let holds = holds_spoiler(node);
    let (start, end) = (node.extent.start, node.extent.end);
    if !holds && let (Some(start), Some(end)) = (start, end) {
        return source[start..end].to_owned();
    }
    if node.children.is_empty() && !holds {
        return node
            .as_text()
            .map_or_else(String::new, |text| text.value.clone());
    }
    let mut out = String::new();
    let mut at = start;
    for child in &node.children {
        if let (Some(at), Some(child_start)) = (at, child.extent.start) {
            out.push_str(&source[at..child_start]);
        }
        out.push_str(&written(child, source, word));
        at = child.extent.end;
    }
    if let (Some(at), Some(end)) = (at, end) {
        out.push_str(&source[at..end]);
    }
    out
}

/// The addresses linked from inside a spoiler in a message body, read as the body is drawn,
/// each as [`normalized_url`] writes it, so a link preview of one can be hidden as its link is.
/// A body that can hold no spoiler is not parsed; nor is one drawn as it was written, whose
/// markers hide nothing.
pub fn spoilered_links(content: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    if !may_hold_spoiler(content) {
        return found;
    }
    if let Some(tree) = message_tree(content) {
        collect(&tree, false, &mut found);
    }
    found
}

fn collect(node: &Node, spoiled: bool, found: &mut BTreeSet<String>) {
    let spoiled = spoiled || matches!(node.kind, Kind::Spoiler);
    if spoiled
        && let Kind::Link { url, .. } = &node.kind
        && let Some(url) = normalized_url(url)
    {
        found.insert(url);
    }
    for child in &node.children {
        collect(child, spoiled, found);
    }
}

/// `url` as a WHATWG URL serializes it (`normalizedUrl`), which is how the server's `url` crate
/// writes a link preview's `url` (`https://example.org` as `https://example.org/`); `None` when
/// it is no URL.
pub fn normalized_url(url: &str) -> Option<String> {
    url::Url::parse(url).ok().map(String::from)
}
