//! What the drawing tree makes of the syntax trees `vectors.rs` holds to the TypeScript client's:
//! the parts `Markdown.tsx` and remark-rehype decide after the syntax tree.

use aspen_client_markup::draw::{
    Block, Document, LinkSpan, List, ListItem, Piece, RichText, Run, Style,
};
use aspen_client_markup::parse;
use aspen_client_markup::syntax::{Align, MentionKind};
use std::ops::Range;

fn run(piece: Piece) -> Run {
    Run {
        piece,
        style: Style::default(),
    }
}

fn text(value: &str) -> Run {
    run(Piece::Text(value.to_owned()))
}

fn line(runs: Vec<Run>) -> RichText {
    RichText {
        runs,
        ..RichText::default()
    }
}

#[test]
fn styles_are_every_element_a_run_lies_in() {
    let Document { blocks } = parse("*b **c*** ~~d~~ `e`");
    let [Block::Paragraph(line)] = blocks.as_slice() else {
        panic!("one paragraph: {blocks:?}");
    };
    let styles: Vec<(Piece, Style)> = line
        .runs
        .iter()
        .map(|run| (run.piece.clone(), run.style))
        .collect();
    let set = |emphasis, strong, strikethrough| Style {
        emphasis,
        strong,
        strikethrough,
    };
    assert_eq!(
        styles,
        [
            (Piece::Text("b ".into()), set(true, false, false)),
            (Piece::Text("c".into()), set(true, true, false)),
            (Piece::Text(" ".into()), Style::default()),
            (Piece::Text("d".into()), set(false, false, true)),
            (Piece::Text(" ".into()), Style::default()),
            (Piece::Code("e".into()), Style::default()),
            (Piece::AfterText, Style::default()),
        ]
    );
}

#[test]
fn links_and_spoilers_are_stretches_of_runs() {
    let Document { blocks } = parse("a ||b https://c.example|| d");
    assert_eq!(
        blocks,
        [Block::Paragraph(RichText {
            runs: vec![
                text("a "),
                text("b "),
                text("https://c.example"),
                text(" d"),
                run(Piece::AfterText),
            ],
            links: vec![LinkSpan {
                href: "https://c.example".into(),
                runs: 2..3,
            }],
            spoilers: vec![Range { start: 1, end: 3 }],
        })]
    );
}

#[test]
fn tags_and_custom_emoji_keep_what_was_written() {
    let user = "01a0da3e-2ad1-71c3-9f7a-c8e1c917695f";
    let emoji = "01a0dbf0-e813-7371-9e7c-86ae12110432";
    let body = format!("<@{user}> <:{emoji}> @everyone");
    assert_eq!(
        parse(&body).blocks,
        [Block::Paragraph(line(vec![
            run(Piece::Mention {
                kind: MentionKind::User,
                id: user.into(),
                text: format!("<@{user}>"),
            }),
            text(" "),
            run(Piece::CustomEmoji {
                id: emoji.into(),
                text: format!("<:{emoji}>"),
            }),
            text(" "),
            run(Piece::Mention {
                kind: MentionKind::Everyone,
                id: String::new(),
                text: "@everyone".into(),
            }),
            run(Piece::AfterText),
        ]))]
    );
}

#[test]
fn footnotes_are_numbered_as_first_referred_to_and_shown_at_the_end() {
    let Document { blocks } = parse("a[^x] b[^Y] c[^X]\n\n[^y]: Y\n\n[^x]: X\n\n[^z]: unused");
    let [
        Block::Paragraph(line),
        Block::AfterText,
        Block::Footnotes(notes),
    ] = blocks.as_slice()
    else {
        panic!("a paragraph, what follows it, and the footnotes: {blocks:?}");
    };
    let numbers: Vec<usize> = line
        .runs
        .iter()
        .filter_map(|run| match run.piece {
            Piece::FootnoteReference { number } => Some(number),
            _ => None,
        })
        .collect();
    assert_eq!(numbers, [1, 2, 1]);
    let shown: Vec<(&[Block], usize)> = notes
        .iter()
        .map(|note| (note.blocks.as_slice(), note.back_references))
        .collect();
    assert_eq!(
        shown,
        [
            (&[Block::Paragraph(line_of("X"))][..], 2),
            (&[Block::Paragraph(line_of("Y"))][..], 1),
        ]
    );
}

fn line_of(value: &str) -> RichText {
    line(vec![text(value)])
}

#[test]
fn lists_are_tight_unless_an_item_is_apart() {
    let item = |checked, runs| ListItem {
        checked,
        blocks: vec![Block::Paragraph(line(runs))],
    };
    assert_eq!(
        parse("- [x] a\n- b").blocks,
        [Block::List(List {
            start: None,
            tight: true,
            items: vec![
                item(Some(true), vec![text("a")]),
                item(None, vec![text("b"), run(Piece::AfterText)]),
            ],
        })]
    );
    assert_eq!(
        parse("3. a\n\n4. b").blocks,
        [Block::List(List {
            start: Some(3),
            tight: false,
            items: vec![
                item(None, vec![text("a")]),
                item(None, vec![text("b"), run(Piece::AfterText)]),
            ],
        })]
    );
}

#[test]
fn what_follows_the_text_sits_beside_a_block_of_no_text() {
    assert_eq!(
        parse("```rust title=x\nfn\n```").blocks,
        [Block::AfterRow(Box::new(Block::Code {
            language: Some("rust".into()),
            text: "fn".into(),
        }))]
    );
    assert_eq!(parse("").blocks, [Block::AfterText]);
    let Document { blocks } = parse("| a | b |\n|:-|-:|\n| c |");
    let [Block::AfterRow(table)] = blocks.as_slice() else {
        panic!("a table beside what follows it: {blocks:?}");
    };
    let Block::Table(table) = table.as_ref() else {
        panic!("a table: {table:?}");
    };
    assert_eq!(table.align, [Align::Left, Align::Right]);
    assert_eq!(
        table.rows,
        [vec![line_of("a"), line_of("b")], vec![line_of("c")]]
    );
}

#[test]
fn html_is_not_drawn() {
    assert_eq!(
        parse("a <b>c</b>").blocks,
        [Block::Paragraph(line(vec![
            text("a "),
            text("c"),
            run(Piece::AfterText),
        ]))]
    );
}

#[test]
fn every_link_of_a_body_is_found_in_reading_order() {
    let body = parse(
        "See https://a.example.\n\n> quoted [b](https://b.example)\n\n- item https://c.example\n\n\
         | head |\n| --- |\n| https://d.example |\n\n```\nhttps://not.a.link\n```\n\n\
         A note[^1].\n\n[^1]: https://e.example",
    );
    assert_eq!(
        body.hrefs(),
        [
            "https://a.example",
            "https://b.example",
            "https://c.example",
            "https://d.example",
            "https://e.example",
        ]
    );
}
