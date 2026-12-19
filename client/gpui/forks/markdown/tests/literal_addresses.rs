//! Aspen fork: literal addresses inside brackets (`../README.md`), read as micromark reads them.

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

/// `aspen_client_markup` looks for those in the text once it is parsed, as
/// `mdast-util-gfm-autolink-literal` does.
#[test]
fn no_email_address_starts_after_a_bracket_with_no_end_yet() {
    for source in [
        "[a@b.example",
        "[a@b.example]",
        "![a [b] c@d.example",
        "[https://a.example/?to=b@c.example",
    ] {
        assert!(links(source).is_empty(), "{}", source);
    }
    assert_eq!(links("[a] b@c.example"), ["mailto:b@c.example"]);
}

#[test]
fn an_email_address_is_found_before_emphasis_and_other_addresses() {
    for (source, found) in [
        ("_a@b.example c_", "mailto:_a@b.example"),
        ("a@b.c_www.*", "mailto:a@b.c_www"),
        ("xmpp:a@b.example/c", "mailto:a@b.example"),
    ] {
        assert_eq!(links(source), [found], "{}", source);
    }
    for none in ["\\_a@b.example", "/a@b.example", "a@b.1", "a@b"] {
        assert!(links(none).is_empty(), "{}", none);
    }
}

#[test]
fn no_address_starts_with_punctuation() {
    for none in ["https://.a.example", "https://-a.example", "https://"] {
        assert!(links(none).is_empty(), "{}", none);
    }
}

#[test]
fn the_byte_before_a_line_is_its_line_ending() {
    assert_eq!(links("> a\n>www.b.example"), ["http://www.b.example"]);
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
