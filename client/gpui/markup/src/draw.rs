//! What the app draws of a message's text: the syntax tree as `Markdown.tsx` renders it, through
//! remark-rehype (`mdast-util-to-hast`) and the components it hands each element to, shaped for
//! GPUI: blocks, and in each line of text a list of runs, each text in one style or one object
//! drawn inline, with the links and spoilers over them as stretches of runs.
//!
//! What the TypeScript client draws and this leaves out: HTML written in the text (`skipHtml`),
//! and the footnotes' heading, which only a screen reader is given (remark-rehype's
//! `Footnotes`, in English).

use crate::syntax::{Align, Kind, MentionKind, Node};
use std::collections::HashMap;
use std::ops::Range;

/// A message body, as the blocks the app draws in order (`<div class="message-body">`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

/// A block of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// `<p>`.
    Paragraph(RichText),
    /// `<h1>` to `<h6>`.
    Heading { level: u8, text: RichText },
    /// `<blockquote>`.
    Quote(Vec<Block>),
    /// `<ul>` or `<ol>`.
    List(List),
    /// A code block, fenced or indented (`CodeBlock`, which highlights it).
    Code {
        /// The first word of the fence's info, which names the language to highlight it as.
        language: Option<String>,
        text: String,
    },
    /// `<table>`.
    Table(Table),
    /// `<hr>`.
    Rule,
    /// What follows the text (`Markdown`'s `after`: the edited mark, the saved mark, a grouped
    /// message's time) alone on a line of its own, where the text ends with nothing it could
    /// end: an empty body, an empty list item, or a block that draws nothing.
    AfterText,
    /// A block whose lines are not text (code, a table, a rule) with what follows the text
    /// beside it, wrapping under it only where the line has no room (`message-after-row`).
    AfterRow(Box<Block>),
    /// The footnotes, at the end of the body: the definitions of those referred to, in the
    /// order first referred to (`<section data-footnotes>`), numbered from one.
    Footnotes(Vec<Footnote>),
}

impl Block {
    fn hrefs<'a>(&'a self, found: &mut Vec<&'a str>) {
        let text = |text: &'a RichText, found: &mut Vec<&'a str>| {
            found.extend(text.links.iter().map(|link| link.href.as_str()));
        };
        match self {
            Block::Paragraph(line) | Block::Heading { text: line, .. } => text(line, found),
            Block::Quote(blocks) => blocks.iter().for_each(|block| block.hrefs(found)),
            Block::List(list) => list
                .items
                .iter()
                .flat_map(|item| &item.blocks)
                .for_each(|block| block.hrefs(found)),
            Block::Table(table) => table
                .rows
                .iter()
                .flatten()
                .for_each(|cell| text(cell, found)),
            Block::AfterRow(block) => block.hrefs(found),
            Block::Footnotes(notes) => notes
                .iter()
                .flat_map(|note| &note.blocks)
                .for_each(|block| block.hrefs(found)),
            Block::Code { .. } | Block::Rule | Block::AfterText => {}
        }
    }
}

/// A list's items, and how they are spaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    /// The first item's number, for an ordered list; `None` for bullets.
    pub start: Option<u32>,
    /// Whether the items are drawn close together, each's paragraphs as bare lines rather than
    /// spaced as paragraphs: no item is apart from the next, nor holds blocks apart.
    pub tight: bool,
    pub items: Vec<ListItem>,
}

/// An item of a list (`<li>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    /// Whether a task item is ticked, drawn as a check box that cannot be changed before its
    /// first line; `None` for an item that is no task.
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

/// A table: its head row, then its body's, each row only as long as it was written (`tableRow`),
/// however wide the head is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    /// Each column's alignment, which a cell past the end of it does not have.
    pub align: Vec<Align>,
    /// The rows, the head's first (`<th>`), then the body's (`<td>`).
    pub rows: Vec<Vec<RichText>>,
}

/// A footnote's definition, as the footnotes at the end of a body show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Footnote {
    pub blocks: Vec<Block>,
    /// How many times the body refers to it: as many back references (`↩`, then `↩²`…) follow
    /// its text, at the end of its last paragraph when it ends with one and after it otherwise.
    pub back_references: usize,
}

/// A stretch of text in a line: runs, and the links and spoilers over them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    pub runs: Vec<Run>,
    /// The links, in order: none holds another.
    pub links: Vec<LinkSpan>,
    /// The spoilers, each hiding its runs until revealed (`Spoiler`), in order of where they
    /// start. One may hold another, revealed apart.
    pub spoilers: Vec<Range<usize>>,
}

/// A link over runs of a [`RichText`] (`MessageLink`); [`crate::link_target`] says what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSpan {
    pub href: String,
    pub runs: Range<usize>,
}

/// Text in one style, or one object drawn inline in a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub piece: Piece,
    pub style: Style,
}

/// What a run draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    /// Inline code (`<code>`).
    Code(String),
    /// A hard line break (`<br>`).
    Break,
    /// A tag (`Mention`), drawn by name, as a chip where the message's tags as the server
    /// decided them say it counts.
    Mention {
        kind: MentionKind,
        /// The user's or role's id, lower case; empty for `@everyone`.
        id: String,
        /// What was written, shown when the tag names no one the reader can see.
        text: String,
    },
    /// A custom emoji (`CustomEmojiGlyph`), found in the message's community.
    CustomEmoji {
        /// Its id, lower case.
        id: String,
        /// The reference as written.
        text: String,
    },
    /// A reference to a footnote (`<sup>`): its number in [`Block::Footnotes`].
    FootnoteReference {
        number: usize,
    },
    /// Where what follows the text goes (`AfterText`).
    AfterText,
}

/// How a run's text is set: every element it lies in, at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    /// `<em>`.
    pub emphasis: bool,
    /// `<strong>`.
    pub strong: bool,
    /// `<del>`.
    pub strikethrough: bool,
}

/// The footnotes of a body as it is drawn: each definition by its identifier as remark-rehype
/// keys it (upper case, the first of two alike), and those referred to, in the order first
/// referred to, with how many times.
struct Footnotes {
    definitions: HashMap<String, Node>,
    order: Vec<String>,
    counts: HashMap<String, usize>,
}

impl Footnotes {
    /// Every footnote's definition in `node`.
    fn find_definitions(&mut self, node: &Node) {
        for child in &node.children {
            if let Kind::FootnoteDefinition { identifier, .. } = &child.kind {
                let key = identifier.to_uppercase();
                self.definitions.entry(key).or_insert_with(|| child.clone());
            }
            self.find_definitions(child);
        }
    }

    /// The number a reference to `identifier` shows: its place among those referred to.
    fn refer(&mut self, identifier: &str) -> usize {
        let key = identifier.to_uppercase();
        let count = self.counts.entry(key.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            self.order.push(key);
            self.order.len()
        } else {
            self.order
                .iter()
                .position(|id| *id == key)
                .map_or(0, |at| at + 1)
        }
    }
}

impl Document {
    /// The address of every link the body draws, in reading order.
    pub fn hrefs(&self) -> Vec<&str> {
        let mut found = Vec::new();
        for block in &self.blocks {
            block.hrefs(&mut found);
        }
        found
    }

    /// What the app draws of `tree`, the root [`crate::markdown_tree`] gives.
    pub fn of(tree: Node) -> Document {
        let mut footnotes = Footnotes {
            definitions: HashMap::new(),
            order: Vec::new(),
            counts: HashMap::new(),
        };
        footnotes.find_definitions(&tree);
        let mut blocks = blocks_of(tree.children, &mut footnotes);
        // A definition's text may refer to footnotes not yet referred to, which join the end.
        let mut shown = Vec::new();
        let mut index = 0;
        while index < footnotes.order.len() {
            let key = footnotes.order[index].clone();
            index += 1;
            let Some(definition) = footnotes.definitions.remove(&key) else {
                continue;
            };
            shown.push(Footnote {
                blocks: blocks_of(definition.children, &mut footnotes),
                back_references: footnotes.counts.get(&key).copied().unwrap_or(0),
            });
        }
        if !shown.is_empty() {
            blocks.push(Block::Footnotes(shown));
        }
        Document { blocks }
    }
}

/// `nodes`, block content, as blocks. Inline content among them is drawn in a paragraph of its
/// own, each run of it one.
fn blocks_of(nodes: Vec<Node>, footnotes: &mut Footnotes) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut inline: Vec<Node> = Vec::new();
    for node in nodes {
        if is_inline(&node.kind) {
            inline.push(node);
            continue;
        }
        if !inline.is_empty() {
            let text = rich_text(std::mem::take(&mut inline), footnotes);
            blocks.push(Block::Paragraph(text));
        }
        block(node, footnotes, &mut blocks);
    }
    if !inline.is_empty() {
        blocks.push(Block::Paragraph(rich_text(inline, footnotes)));
    }
    blocks
}

/// Whether a node of `kind` is drawn in a line of text.
fn is_inline(kind: &Kind) -> bool {
    match kind {
        Kind::Text(_)
        | Kind::Emphasis
        | Kind::Strong
        | Kind::Delete
        | Kind::InlineCode { .. }
        | Kind::Break
        | Kind::Link { .. }
        | Kind::Named(_)
        | Kind::Spoiler
        | Kind::Mention { .. }
        | Kind::CustomEmoji { .. }
        | Kind::FootnoteReference { .. } => true,
        Kind::Root
        | Kind::Paragraph
        | Kind::Heading { .. }
        | Kind::ThematicBreak
        | Kind::Blockquote
        | Kind::List { .. }
        | Kind::ListItem { .. }
        | Kind::Code { .. }
        | Kind::Html { .. }
        | Kind::Table { .. }
        | Kind::TableRow
        | Kind::TableCell
        | Kind::FootnoteDefinition { .. }
        | Kind::AfterText
        | Kind::AfterTextRow => false,
    }
}

/// Adds what `node`, block content, draws to `blocks`.
fn block(node: Node, footnotes: &mut Footnotes, out: &mut Vec<Block>) {
    match node.kind {
        Kind::Paragraph => out.push(Block::Paragraph(rich_text(node.children, footnotes))),
        Kind::Heading { depth } => out.push(Block::Heading {
            level: depth,
            text: rich_text(node.children, footnotes),
        }),
        Kind::ThematicBreak => out.push(Block::Rule),
        Kind::Blockquote => out.push(Block::Quote(blocks_of(node.children, footnotes))),
        Kind::List {
            ordered,
            start,
            spread,
        } => {
            // A list is loose when it or any of its items is spread (`listLoose`).
            let loose = spread
                || node
                    .children
                    .iter()
                    .any(|item| matches!(item.kind, Kind::ListItem { spread: true, .. }));
            let items = node
                .children
                .into_iter()
                .map(|item| match item.kind {
                    Kind::ListItem { checked, .. } => ListItem {
                        checked,
                        blocks: blocks_of(item.children, footnotes),
                    },
                    _ => ListItem {
                        checked: None,
                        blocks: blocks_of(vec![item], footnotes),
                    },
                })
                .collect();
            out.push(Block::List(List {
                start: ordered.then_some(start.unwrap_or(1)),
                tight: !loose,
                items,
            }));
        }
        Kind::Code { lang, value, .. } => out.push(Block::Code {
            language: language(lang.as_deref()),
            text: value,
        }),
        Kind::Table { align } => {
            let rows = node
                .children
                .into_iter()
                .map(|row| {
                    row.children
                        .into_iter()
                        .map(|cell| rich_text(cell.children, footnotes))
                        .collect()
                })
                .collect();
            out.push(Block::Table(Table { align, rows }));
        }
        Kind::AfterText => out.push(Block::AfterText),
        Kind::AfterTextRow => {
            let mut beside = blocks_of(node.children, footnotes);
            // The row's children are its block and the slot, which is drawn beside it.
            if beside.last() == Some(&Block::AfterText) {
                beside.pop();
            }
            match beside.len() {
                1 => out.push(Block::AfterRow(Box::new(beside.remove(0)))),
                _ => {
                    out.extend(beside);
                    out.push(Block::AfterText);
                }
            }
        }
        // Drawn nothing in place: HTML is skipped, and a footnote's definition is shown with
        // the footnotes, at the end.
        Kind::Html { .. } | Kind::FootnoteDefinition { .. } => {}
        // What only nests inside a list or a table, or the root, met elsewhere: its content.
        Kind::Root | Kind::ListItem { .. } | Kind::TableRow | Kind::TableCell => {
            out.extend(blocks_of(node.children, footnotes));
        }
        Kind::Text(_)
        | Kind::Emphasis
        | Kind::Strong
        | Kind::Delete
        | Kind::InlineCode { .. }
        | Kind::Break
        | Kind::Link { .. }
        | Kind::Named(_)
        | Kind::Spoiler
        | Kind::Mention { .. }
        | Kind::CustomEmoji { .. }
        | Kind::FootnoteReference { .. } => {
            out.push(Block::Paragraph(rich_text(vec![node], footnotes)));
        }
    }
}

/// The language a code block is highlighted as: the first word of its fence's info, split at
/// white space as JavaScript reads it (`mdast-util-to-hast`'s class, which `fencedCode` reads).
fn language(lang: Option<&str>) -> Option<String> {
    let first = lang?.split(crate::js::is_whitespace).next()?;
    (!first.is_empty()).then(|| first.to_owned())
}

/// `nodes`, inline content, as a line's runs.
fn rich_text(nodes: Vec<Node>, footnotes: &mut Footnotes) -> RichText {
    let mut text = RichText::default();
    for node in nodes {
        inline(node, Style::default(), footnotes, &mut text);
    }
    text
}

fn inline(node: Node, style: Style, footnotes: &mut Footnotes, out: &mut RichText) {
    let mut push = |piece| out.runs.push(Run { piece, style });
    match node.kind {
        Kind::Text(text) => push(Piece::Text(text.value)),
        Kind::InlineCode { value } => push(Piece::Code(value)),
        Kind::Break => push(Piece::Break),
        Kind::AfterText => push(Piece::AfterText),
        Kind::FootnoteReference { identifier, .. } => {
            let number = footnotes.refer(&identifier);
            push(Piece::FootnoteReference { number });
        }
        Kind::Mention { kind, id } => {
            let text = written(&node.children);
            push(Piece::Mention { kind, id, text });
        }
        Kind::CustomEmoji { id } => {
            let text = written(&node.children);
            push(Piece::CustomEmoji { id, text });
        }
        Kind::Emphasis | Kind::Strong | Kind::Delete => {
            let style = Style {
                emphasis: style.emphasis || matches!(node.kind, Kind::Emphasis),
                strong: style.strong || matches!(node.kind, Kind::Strong),
                strikethrough: style.strikethrough || matches!(node.kind, Kind::Delete),
            };
            for child in node.children {
                inline(child, style, footnotes, out);
            }
        }
        Kind::Link { url, .. } => {
            let start = out.runs.len();
            for child in node.children {
                inline(child, style, footnotes, out);
            }
            let runs = start..out.runs.len();
            out.links.push(LinkSpan { href: url, runs });
        }
        Kind::Spoiler => {
            let at = out.spoilers.len();
            let start = out.runs.len();
            out.spoilers.push(start..start);
            for child in node.children {
                inline(child, style, footnotes, out);
            }
            out.spoilers[at].end = out.runs.len();
        }
        // HTML is skipped (`skipHtml`).
        Kind::Html { .. } => {}
        // What `remarkLiteralLinks` writes out, met unwritten, and blocks met in a line: their
        // content.
        Kind::Named(_)
        | Kind::Root
        | Kind::Paragraph
        | Kind::Heading { .. }
        | Kind::ThematicBreak
        | Kind::Blockquote
        | Kind::List { .. }
        | Kind::ListItem { .. }
        | Kind::Code { .. }
        | Kind::Table { .. }
        | Kind::TableRow
        | Kind::TableCell
        | Kind::FootnoteDefinition { .. }
        | Kind::AfterTextRow => {
            for child in node.children {
                inline(child, style, footnotes, out);
            }
        }
    }
}

/// The text `nodes` hold, one after another.
fn written(nodes: &[Node]) -> String {
    nodes
        .iter()
        .map(|node| match node.as_text() {
            Some(text) => text.value.clone(),
            None => written(&node.children),
        })
        .collect()
}
