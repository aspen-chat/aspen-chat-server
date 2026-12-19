//! How a deployment's document (its Privacy Policy or Terms of Use) is read, as the TypeScript
//! client's `DocumentText` reads it: GitHub-flavoured Markdown with `remarkLimits`, its links
//! named by its administrators' words, pictures shown as their descriptions, and its headings
//! one level below the page's title.

use crate::draw::Document;
use crate::limits;
use crate::parsed_addresses;
use crate::syntax::{self, Extent, Kind, Named, Node};
use markdown::mdast;
use std::collections::HashMap;

/// The deepest heading a document draws: `h6`, where `DocumentText` leaves a document's own.
const DEEPEST_HEADING: u8 = 6;

/// `source` as a document page draws it. A body nesting too deeply to parse safely is one
/// paragraph of its text.
pub fn document(source: &str) -> Document {
    Document::of(document_tree(source))
}

/// The syntax tree [`document`] draws.
pub fn document_tree(source: &str) -> Node {
    if limits::opens_too_deeply(source) {
        let paragraph = Node::new(Kind::Paragraph, Extent::default(), vec![Node::text(source)]);
        return Node::new(Kind::Root, Extent::default(), vec![paragraph]);
    }
    let (mut tree, _) = syntax::parsed_with(source, |tree| {
        let mut definitions = HashMap::new();
        definitions_of(tree, &mut definitions);
        resolved(tree, &definitions);
    });
    parsed_addresses::link(&mut tree, source);
    described_pictures(&mut tree);
    lowered_headings(&mut tree);
    tree
}

/// Where each definition (`[ref]: url "title"`) leads, by its identifier: the first of the
/// same identifier wins, as in CommonMark.
fn definitions_of(node: &mdast::Node, out: &mut HashMap<String, (String, Option<String>)>) {
    if let mdast::Node::Definition(definition) = node {
        out.entry(definition.identifier.clone())
            .or_insert_with(|| (definition.url.clone(), definition.title.clone()));
    }
    for child in node.children().into_iter().flatten() {
        definitions_of(child, out);
    }
}

/// `node` with each reference the link its definition makes, and each definition gone, as
/// `mdast-util-to-hast` makes them before `DocumentText`'s components draw them.
fn resolved(node: &mut mdast::Node, definitions: &HashMap<String, (String, Option<String>)>) {
    let Some(children) = node.children_mut() else {
        return;
    };
    children.retain(|child| !matches!(child, mdast::Node::Definition(_)));
    for child in children.iter_mut() {
        let replacement = match child {
            mdast::Node::LinkReference(reference) => {
                definitions.get(&reference.identifier).map(|(url, title)| {
                    mdast::Node::Link(mdast::Link {
                        children: std::mem::take(&mut reference.children),
                        position: reference.position.take(),
                        url: url.clone(),
                        title: title.clone(),
                    })
                })
            }
            _ => None,
        };
        if let Some(replacement) = replacement {
            *child = replacement;
        }
        resolved(child, definitions);
    }
}

/// `node` with each picture its description, in which no address is a link.
fn described_pictures(node: &mut Node) {
    for child in &mut node.children {
        if let Kind::Named(Named::Image | Named::ImageReference) = child.kind
            && let Some(description) = child.children.pop()
        {
            *child = description;
        }
        described_pictures(child);
    }
}

fn lowered_headings(node: &mut Node) {
    if let Kind::Heading { depth } = &mut node.kind {
        *depth = (*depth + 1).min(DEEPEST_HEADING);
    }
    for child in &mut node.children {
        lowered_headings(child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text of `node`, in order.
    fn text(node: &Node) -> String {
        let mut out = String::new();
        if let Some(value) = node.as_text() {
            out.push_str(&value.value);
        }
        for child in &node.children {
            out.push_str(&text(child));
        }
        out
    }

    fn links(node: &Node, out: &mut Vec<(String, String)>) {
        if let Kind::Link { url, .. } = &node.kind {
            out.push((url.clone(), text(node)));
        }
        for child in &node.children {
            links(child, out);
        }
    }

    fn headings(node: &Node, out: &mut Vec<u8>) {
        if let Kind::Heading { depth } = node.kind {
            out.push(depth);
        }
        for child in &node.children {
            headings(child, out);
        }
    }

    #[test]
    fn links_keep_the_words_they_are_named_by() {
        let tree = document_tree(
            "Write to [us](mailto:privacy@example.com) or [the desk][desk].\n\n[desk]: https://example.com/desk",
        );
        let mut found = Vec::new();
        links(&tree, &mut found);
        assert_eq!(
            found,
            [
                ("mailto:privacy@example.com".to_owned(), "us".to_owned()),
                ("https://example.com/desk".to_owned(), "the desk".to_owned()),
            ]
        );
        assert!(!text(&tree).contains("[desk]:"), "{}", text(&tree));
    }

    #[test]
    fn an_address_after_an_open_bracket_is_a_link_and_one_in_a_description_is_not() {
        let tree = document_tree("[see https://a.example/b) ![c@d.example](https://e.example)");
        let mut found = Vec::new();
        links(&tree, &mut found);
        let address = "https://a.example/b".to_owned();
        assert_eq!(found, [(address.clone(), address)]);
    }

    #[test]
    fn pictures_are_their_descriptions() {
        let tree = document_tree(
            "Our logo: ![a green leaf](https://tracker.example/leaf.png) and ![again][leaf]\n\n[leaf]: https://tracker.example/leaf.png",
        );
        assert_eq!(text(&tree), "Our logo: a green leaf and again");
        let mut found = Vec::new();
        links(&tree, &mut found);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn headings_sit_below_the_title() {
        let tree = document_tree("# One\n## Two\n##### Five\n###### Six");
        let mut found = Vec::new();
        headings(&tree, &mut found);
        assert_eq!(found, [2, 3, 6, 6]);
    }

    #[test]
    fn a_body_too_deep_is_its_text() {
        let source = ">".repeat(200) + " deep";
        let tree = document_tree(&source);
        assert_eq!(text(&tree), source);
    }
}
