//! Aspen fork: literal addresses inside brackets (`../README.md`), read as micromark and
//! `mdast-util-gfm-autolink-literal` read them.

use markdown::{mdast::Node, to_mdast, ParseOptions};

/// The links of `source`, by their address, in order.
fn links(source: &str) -> Vec<String> {
    fn gather(node: &Node, into: &mut Vec<String>) {
        if let Node::Link(link) = node {
            into.push(link.url.clone());
        }
        for child in node.children().into_iter().flatten() {
            gather(child, into);
        }
    }
    let mut found = Vec::new();
    gather(
        &to_mdast(source, &ParseOptions::gfm()).expect("no MDX to refuse"),
        &mut found,
    );
    found
}

#[test]
fn none_starts_after_a_bracket_with_no_end_yet() {
    assert!(links("[https://a.example/").is_empty());
    assert!(links("![a www.a.example").is_empty());
    assert_eq!(
        links("[https://a.example](https://b.example)"),
        ["https://b.example"]
    );
    // The brackets before it both have their ends.
    assert_eq!(links("[a] [b] https://a.example"), ["https://a.example"]);
}

#[test]
fn the_words_of_a_link_are_markdown_around_an_address() {
    let tree = to_mdast("[https://a.example/`b`](c)", &ParseOptions::gfm()).unwrap();
    let Some([Node::Paragraph(paragraph)]) = tree.children().map(Vec::as_slice) else {
        panic!("one paragraph");
    };
    let [Node::Link(link)] = paragraph.children.as_slice() else {
        panic!("one link");
    };
    assert!(matches!(
        link.children.as_slice(),
        [Node::Text(_), Node::InlineCode(_)]
    ));
}

#[test]
fn an_email_address_inside_an_address_is_the_addresss_own() {
    for source in [
        "[https://a.example/?to=b@c.example",
        "[(www.a.example/b@c.example",
        "[www._www.a.example/b@c.example",
        "[http://a_b.c.example./b@c.example",
    ] {
        assert!(links(source).is_empty(), "{}", source);
    }
    for source in [
        // No domain.
        "[https://a/?to=b@c.example",
        "[https://a_b.c/?to=b@c.example",
        "[www.a_b/?to=b@c.example",
        // After a letter, and after a character of two UTF-16 units.
        "[ahttps://a.example/?to=b@c.example",
        "[\u{1F600}https://a.example/?to=b@c.example",
        // After white space.
        "[https://a.example b@c.example",
    ] {
        assert_eq!(links(source), ["mailto:b@c.example"], "{}", source);
    }
}

#[test]
fn white_space_is_micromarks() {
    assert_eq!(links("https://a.example/\u{feff}b"), ["https://a.example/"]);
    assert_eq!(links("https://a.example/\u{3000}b"), ["https://a.example/"]);
    assert_eq!(
        links("https://a.example/\u{85}b"),
        ["https://a.example/\u{85}b"]
    );
}

#[test]
fn an_email_address_outside_the_brackets_is_its_own() {
    for source in [
        // It begins as a `www` address would.
        "www.b@c.example",
        // After brackets that have their ends, though an address in them runs on.
        "[https://a.example][a].b@c.example",
    ] {
        assert_eq!(links(source).len(), 1, "{}", source);
        assert!(links(source)[0].starts_with("mailto:"), "{}", source);
    }
}
