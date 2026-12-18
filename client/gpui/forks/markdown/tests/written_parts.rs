//! Aspen fork: where a link's, an image's, or a definition's label, destination, title, and
//! reference were written, and code spans (`../README.md`), as micromark's tokens say them.

use markdown::{to_mdast_with_parts, ParseOptions, WrittenPartKind as Kind};

/// Each part of `source`, as it was written.
fn parts(source: &str) -> Vec<(Kind, &str)> {
    let (_, parts) =
        to_mdast_with_parts(source, &ParseOptions::gfm(), usize::MAX).expect("no MDX to refuse");
    parts
        .into_iter()
        .map(|part| (part.kind, &source[part.start..part.end]))
        .collect()
}

#[test]
fn a_links_parts() {
    assert_eq!(
        parts(r#"é [a `b`](<https://x.example/a b> "a \"title\"")"#),
        [
            (Kind::Label, "a `b`"),
            (Kind::CodeText, "`b`"),
            (Kind::Destination, "https://x.example/a b"),
            (Kind::Title, r#"a \"title\""#),
        ]
    );
    assert_eq!(
        parts("[a](https://x.example/(b))"),
        [
            (Kind::Label, "a"),
            (Kind::Destination, "https://x.example/(b)")
        ]
    );
}

#[test]
fn an_image_in_a_link_comes_after_the_label_holding_it() {
    assert_eq!(
        parts("[![a](b.png)](c)"),
        [
            (Kind::Label, "![a](b.png)"),
            (Kind::Label, "a"),
            (Kind::Destination, "b.png"),
            (Kind::Destination, "c"),
        ]
    );
}

#[test]
fn a_reference_and_its_definition() {
    assert_eq!(
        parts("> [a][r] ![b][] [r]\n>\n> [r]:\n> <c d>\n> 'e\n> f'"),
        [
            (Kind::Label, "a"),
            (Kind::Reference, "r"),
            (Kind::Label, "r"),
            (Kind::Label, "r"),
            (Kind::Destination, "c d"),
            (Kind::Title, "e\n> f"),
        ]
    );
}

#[test]
fn what_is_no_link_has_no_parts() {
    assert_eq!(parts("[a](b c) \\[d](e) <https://f.example>"), []);
}
