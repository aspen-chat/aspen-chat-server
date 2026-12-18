//! A message's syntax tree: mdast, as remark builds it and the TypeScript client's plugins leave
//! it, with the nodes those plugins add. markdown-rs parses it ([`parsed`]); the plugins' ports
//! change it in place; [`crate::draw`] makes what the app draws of it.

use crate::limits::{self, MAX_NESTING};
use markdown::{WrittenPart, mdast};
use std::ops::Range;

/// Where a node was written, as byte offsets into the message's text (`sourceExtent.ts`'s
/// `Extent`). An end left out is not known: a node a plugin made of part of another (a spoiler
/// cut out of text) knows at most the end it shares with what it was made of, and a node made
/// of nothing written (the text a body too deep to draw is shown as) knows neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub start: Option<usize>,
    pub end: Option<usize>,
}

/// A node of the tree: what it is, where it was written, and what it holds. A node that holds
/// nothing by its kind (text, code, a break) has no children.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub extent: Extent,
    pub children: Vec<Node>,
}

/// What a node is: an mdast type, with the fields the plugins and drawing read.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Root,
    Paragraph,
    Heading {
        depth: u8,
    },
    ThematicBreak,
    Blockquote,
    List {
        ordered: bool,
        /// The first item's number; `None` for a list that is not ordered.
        start: Option<u32>,
        spread: bool,
    },
    ListItem {
        /// Whether a task item is ticked; `None` for an item that is no task.
        checked: Option<bool>,
        spread: bool,
    },
    Code {
        lang: Option<String>,
        meta: Option<String>,
        value: String,
    },
    /// HTML written in the text, which is never drawn (`Markdown`'s `skipHtml`).
    Html {
        value: String,
    },
    Table {
        /// Each column's alignment, as the delimiter row writes it.
        align: Vec<Align>,
    },
    TableRow,
    TableCell,
    FootnoteDefinition {
        identifier: String,
        label: Option<String>,
    },
    FootnoteReference {
        identifier: String,
        label: Option<String>,
    },
    Text(Text),
    Emphasis,
    Strong,
    Delete,
    InlineCode {
        value: String,
    },
    Break,
    Link {
        url: String,
        title: Option<String>,
    },
    /// Syntax that names a link or a picture with words of its author's choosing, until
    /// [`crate::literal_links`] writes it out as the text it was written as.
    Named(Named),
    /// A spoiler (`remarkSpoilers`): what it holds is hidden until the reader reveals it.
    Spoiler,
    /// A tag (`remarkMentions`); its one child is the text it was written as.
    Mention {
        kind: MentionKind,
        /// The tagged user's or role's id in lower case; empty for `@everyone`.
        id: String,
    },
    /// A custom emoji (`remarkCustomEmoji`); its one child is the reference it was written as.
    CustomEmoji {
        /// The emoji's id in lower case.
        id: String,
    },
    /// Where what follows the text goes (`remarkAfterText`).
    AfterText,
    /// A block whose lines are not text, with what follows the text beside it: its children
    /// are the block and an [`Kind::AfterText`].
    AfterTextRow,
}

/// The syntax `remarkLiteralLinks` writes out as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    /// `![alt](url)`.
    Image,
    /// `![alt][ref]`.
    ImageReference,
    /// `[text][ref]`, `[ref][]`, and `[ref]`.
    LinkReference,
    /// `[ref]: url`, a block of its own.
    Definition,
}

/// A table column's alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    /// None written: the column takes the table's.
    None,
}

/// The kinds of tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MentionKind {
    /// `<@user-id>`.
    User,
    /// `<@&role-id>`.
    Role,
    /// `@everyone`.
    Everyone,
}

/// A run of text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub value: String,
    /// `value` as spoiler markers are looked for in it, when that is not `value` itself
    /// ([`crate::markers::markers_of`]): byte for byte the same length.
    pub markers: Option<String>,
    /// The stretches of `value` in which addresses are looked for apart from the text around
    /// them ([`Part`]), in order; none overlaps another.
    pub parts: Vec<Part>,
}

/// A stretch of a text's value that was one part of a named link, a picture, a reference, or a
/// definition written out ([`crate::literal_links`]), as Markdown says where each begins and ends
/// (`literalParts.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub range: Range<usize>,
    pub holds: Holds,
}

/// What a [`Part`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    /// Words, a title, or the syntax between them.
    Text,
    /// A destination, whole.
    Destination,
    /// A code span, in which nothing is a link.
    Code,
}

impl Text {
    /// A text of `value` alone, read for spoiler markers as it is.
    pub fn of(value: impl Into<String>) -> Self {
        Text {
            value: value.into(),
            ..Text::default()
        }
    }
}

impl Node {
    pub fn new(kind: Kind, extent: Extent, children: Vec<Node>) -> Self {
        Node {
            kind,
            extent,
            children,
        }
    }

    /// A text node of `value`, written nowhere known.
    pub fn text(value: impl Into<String>) -> Self {
        Node::new(Kind::Text(Text::of(value)), Extent::default(), Vec::new())
    }

    pub fn as_text(&self) -> Option<&Text> {
        match &self.kind {
            Kind::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_text_mut(&mut self) -> Option<&mut Text> {
        match &mut self.kind {
            Kind::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// `source` parsed as `remark-parse` and `remark-gfm` read it, and `remarkLimits` applied: a
/// tree nesting deeper than [`MAX_NESTING`] is one paragraph of the source as text, and a table
/// too large to draw is a code block of its source.
pub fn parsed(source: &str) -> Node {
    parsed_with_parts(source).0
}

/// [`parsed`], with where the parts of its links, pictures, references, and definitions, and its
/// code spans, were written, as `remarkLiteralLinks` notes them from micromark's tokens.
pub(crate) fn parsed_with_parts(source: &str) -> (Node, Vec<WrittenPart>) {
    parsed_with(source, |_| {})
}

/// [`parsed`], with `prepare` given remark's tree before it is converted: what a reader of the
/// tree other than a message's ([`crate::documents`]) does with syntax messages write out.
pub(crate) fn parsed_with(
    source: &str,
    prepare: impl FnOnce(&mut mdast::Node),
) -> (Node, Vec<WrittenPart>) {
    // The GFM constructs `remark-gfm` turns on, with its defaults (a single `~` strikes through).
    let options = markdown::ParseOptions::gfm();
    // A container more than may nest makes the tree too deep, so none past it need be opened.
    let containers = MAX_NESTING + 1;
    let (mut tree, parts) = match markdown::to_mdast_with_parts(source, &options, containers) {
        Ok(read) => read,
        // Only MDX's constructs refuse a text, and those are off.
        Err(_) => return (as_plain_text(source), Vec::new()),
    };
    if nests_too_deeply(&tree) {
        dispose(tree);
        return (as_plain_text(source), Vec::new());
    }
    prepare(&mut tree);
    let mut tree = converted(tree, source, None);
    split_protocol_emails(&mut tree, source);
    (tree, parts)
}

/// What `remarkLimits` makes of a tree too deep to draw: one paragraph of the source as text.
fn as_plain_text(source: &str) -> Node {
    Node::new(
        Kind::Root,
        Extent::default(),
        vec![Node::new(
            Kind::Paragraph,
            Extent::default(),
            vec![Node::text(source)],
        )],
    )
}

/// Whether a node of `tree` lies deeper than [`MAX_NESTING`], a table too large to draw
/// counting as one node, as `remarkLimits` walks it: with a stack of its own, since the tree
/// may be as deep as a message is long.
fn nests_too_deeply(tree: &mdast::Node) -> bool {
    let mut stack = vec![(tree, 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_NESTING {
            return true;
        }
        for child in node.children().into_iter().flatten() {
            if !matches!(child, mdast::Node::Table(table) if table_too_large(table)) {
                stack.push((child, depth + 1));
            }
        }
    }
    false
}

fn table_too_large(table: &mdast::Table) -> bool {
    limits::table_too_large(
        table.align.len(),
        table
            .children
            .iter()
            .map(|row| row.children().map_or(0, Vec::len)),
    )
}

/// Drops `tree` a node at a time, since dropping it whole recurses as deep as it nests.
fn dispose(tree: mdast::Node) {
    let mut stack = vec![tree];
    while let Some(mut node) = stack.pop() {
        if let Some(children) = node.children_mut() {
            stack.append(children);
        }
    }
}

fn extent_of(position: Option<&markdown::unist::Position>) -> Extent {
    position.map_or_else(Extent::default, |position| Extent {
        start: Some(position.start.offset),
        end: Some(position.end.offset),
    })
}

/// `node` as this crate's tree. It nests no deeper than [`MAX_NESTING`], so recursing is safe.
///
/// A block starts where micromark starts it, at its first mark (`>`, a list's bullet, a
/// fence, a heading's `#`, a table's first cell), so that spoilers cut from it and the source
/// written around them (`maskSpoilers`) fall where the TypeScript client's do; markdown-rs
/// starts most blocks before the indentation that precedes them ([`past_indent`]), and a
/// footnote definition's end after its last line ending ([`before_line_ending`]).
///
/// `before` is where the node before it, of the same parent, ends.
fn converted(node: mdast::Node, source: &str, before: Option<usize>) -> Node {
    let extent = extent_of(node.position());
    let column = node.position().map_or(0, |at| at.start.column - 1);
    let block = past_indent(extent, source, Indent::Any);
    let leaf_at = |extent, kind| Node::new(kind, extent, Vec::new());
    let leaf = |kind| leaf_at(extent, kind);
    let parent_at = |extent, kind, children: Vec<mdast::Node>| {
        let mut before = None;
        let children = children.into_iter().map(|child| {
            let end = extent_of(child.position()).end;
            converted(child, source, std::mem::replace(&mut before, end))
        });
        let children: Vec<Node> = children.collect();
        Node::new(kind, around(extent, &children), children)
    };
    let parent = |kind, children| parent_at(extent, kind, children);
    let block_parent = |kind, children| parent_at(block, kind, children);
    match node {
        mdast::Node::Root(root) => parent(Kind::Root, root.children),
        mdast::Node::Paragraph(paragraph) => block_parent(Kind::Paragraph, paragraph.children),
        mdast::Node::Heading(heading) => block_parent(
            Kind::Heading {
                depth: heading.depth,
            },
            heading.children,
        ),
        mdast::Node::ThematicBreak(_) => leaf_at(block, Kind::ThematicBreak),
        mdast::Node::Blockquote(quote) => block_parent(Kind::Blockquote, quote.children),
        mdast::Node::List(list) => block_parent(
            Kind::List {
                ordered: list.ordered,
                start: list.start,
                spread: list.spread,
            },
            list.children,
        ),
        mdast::Node::ListItem(item) => block_parent(
            Kind::ListItem {
                checked: item.checked,
                spread: item.spread,
            },
            item.children,
        ),
        // An indented code block starts at its indentation in both; a fenced one at its fence.
        mdast::Node::Code(code) => leaf_at(
            past_indent(extent, source, Indent::UnderCodeIndent { column }),
            Kind::Code {
                lang: code.lang.map(without_nul),
                meta: code.meta.map(without_nul),
                value: without_nul(code.value),
            },
        ),
        mdast::Node::Html(html) => leaf(Kind::Html {
            value: without_nul(html.value),
        }),
        mdast::Node::Table(table) if table_too_large(&table) => {
            // `remarkLimits` shows it as its source, in a code block.
            let value = match (block.start, block.end) {
                (Some(start), Some(end)) => source[start..end].to_owned(),
                _ => String::new(),
            };
            leaf_at(
                block,
                Kind::Code {
                    lang: None,
                    meta: None,
                    value,
                },
            )
        }
        mdast::Node::Table(table) => block_parent(
            Kind::Table {
                align: table
                    .align
                    .iter()
                    .map(|align| match align {
                        mdast::AlignKind::Left => Align::Left,
                        mdast::AlignKind::Center => Align::Center,
                        mdast::AlignKind::Right => Align::Right,
                        mdast::AlignKind::None => Align::None,
                    })
                    .collect(),
            },
            table.children,
        ),
        mdast::Node::TableRow(row) => block_parent(Kind::TableRow, row.children),
        mdast::Node::TableCell(cell) => block_parent(Kind::TableCell, cell.children),
        mdast::Node::FootnoteDefinition(definition) => parent_at(
            before_line_ending(block, source),
            Kind::FootnoteDefinition {
                identifier: definition.identifier,
                label: definition.label,
            },
            definition.children,
        ),
        mdast::Node::FootnoteReference(reference) => leaf(Kind::FootnoteReference {
            identifier: reference.identifier,
            label: reference.label,
        }),
        mdast::Node::Text(text) => {
            let value = without_nul(text.value);
            let extent = Extent {
                start: extent
                    .start
                    .map(|start| escape_start(source, start, before, &value)),
                end: extent.end,
            };
            Node::new(Kind::Text(Text::of(value)), extent, Vec::new())
        }
        mdast::Node::Emphasis(emphasis) => parent(Kind::Emphasis, emphasis.children),
        mdast::Node::Strong(strong) => parent(Kind::Strong, strong.children),
        mdast::Node::Delete(delete) => parent(Kind::Delete, delete.children),
        mdast::Node::InlineCode(code) => leaf(Kind::InlineCode {
            value: without_nul(code.value),
        }),
        mdast::Node::Break(_) => leaf(Kind::Break),
        mdast::Node::Link(link) => parent(
            Kind::Link {
                url: without_nul(link.url),
                title: link.title.map(without_nul),
            },
            link.children,
        ),
        mdast::Node::Image(_) => leaf(Kind::Named(Named::Image)),
        mdast::Node::ImageReference(_) => leaf(Kind::Named(Named::ImageReference)),
        mdast::Node::LinkReference(reference) => {
            parent(Kind::Named(Named::LinkReference), reference.children)
        }
        mdast::Node::Definition(_) => leaf_at(block, Kind::Named(Named::Definition)),
        // Constructs `ParseOptions::gfm` leaves off, so never parsed: were one turned on, what
        // it wrote would be left undrawn, as HTML is.
        mdast::Node::InlineMath(mdast::InlineMath { value, .. })
        | mdast::Node::Math(mdast::Math { value, .. })
        | mdast::Node::Yaml(mdast::Yaml { value, .. })
        | mdast::Node::Toml(mdast::Toml { value, .. })
        | mdast::Node::MdxjsEsm(mdast::MdxjsEsm { value, .. })
        | mdast::Node::MdxTextExpression(mdast::MdxTextExpression { value, .. })
        | mdast::Node::MdxFlowExpression(mdast::MdxFlowExpression { value, .. }) => {
            leaf(Kind::Html { value })
        }
        mdast::Node::MdxJsxTextElement(_) | mdast::Node::MdxJsxFlowElement(_) => leaf(Kind::Html {
            value: String::new(),
        }),
    }
}

/// Which indentation before a block [`past_indent`] passes.
#[derive(Clone, Copy)]
enum Indent {
    /// Any spaces and tabs: the block cannot start with them.
    Any,
    /// Fewer columns than make an indented code block, which starts at its indentation. `column`
    /// is how many come before the block on its line, as the parser counts them.
    UnderCodeIndent { column: usize },
}

/// Columns of indentation that make a code block of what follows.
const CODE_INDENT: usize = 4;

/// `extent` started past the spaces and tabs at its start, as `indent` allows.
fn past_indent(extent: Extent, source: &str, indent: Indent) -> Extent {
    let Some(start) = extent.start else {
        return extent;
    };
    let run = source[start..]
        .find(|c| c != ' ' && c != '\t')
        .unwrap_or(source.len() - start);
    let passes = match indent {
        Indent::Any => true,
        Indent::UnderCodeIndent { column } => {
            // A block within the columns a tab fills starts after the tab, whose other columns
            // are indentation too.
            let tab_end = if source[..start].ends_with('\t') {
                column.next_multiple_of(CODE_INDENT)
            } else {
                column
            };
            columns(&source[start..start + run], tab_end) - column < CODE_INDENT
        }
    };
    if passes {
        Extent {
            start: Some(start + run),
            end: extent.end,
        }
    } else {
        extent
    }
}

/// The column `text` ends at, starting at `column`, a tab moving to the next multiple of four.
fn columns(text: &str, column: usize) -> usize {
    text.chars().fold(column, |column, c| {
        if c == '\t' {
            column + CODE_INDENT - column % CODE_INDENT
        } else {
            column + 1
        }
    })
}

/// `extent` made to hold `children`, which what [`past_indent`] and [`before_line_ending`] pass may
/// be part of: a paragraph after a check box starts with the white space of its text, and a
/// footnote definition that ends in HTML ends with the HTML's line ending.
fn around(extent: Extent, children: &[Node]) -> Extent {
    let first = children.first().and_then(|child| child.extent.start);
    let last = children.last().and_then(|child| child.extent.end);
    Extent {
        start: extent.start.map(|start| start.min(first.unwrap_or(start))),
        end: extent.end.map(|end| end.max(last.unwrap_or(end))),
    }
}

/// `extent` ended before a line ending at its end.
fn before_line_ending(extent: Extent, source: &str) -> Extent {
    let Some(end) = extent.end else {
        return extent;
    };
    let before = &source[extent.start.unwrap_or(0).min(end)..end];
    let ending = if before.ends_with("\r\n") {
        2
    } else if before.ends_with(['\n', '\r']) {
        1
    } else {
        0
    };
    Extent {
        start: extent.start,
        end: Some(end - ending),
    }
}

/// `value` with each U+0000 as U+FFFD, as micromark reads one and markdown-rs keeps it.
fn without_nul(value: String) -> String {
    if value.contains('\0') {
        value.replace('\0', "\u{FFFD}")
    } else {
        value
    }
}

/// Where a text that starts at `start` in `source`, by markdown-rs's account, was written from.
/// markdown-rs starts a text that begins with a backslash escape after its backslash, where
/// micromark starts it at the backslash. A backslash that the node `before` the text ends with, as
/// a literal link's address may, escapes nothing.
fn escape_start(source: &str, start: usize, before: Option<usize>, value: &str) -> usize {
    let escaped = source[start..].chars().next();
    let escapes = start > 0
        && before != Some(start)
        && source.as_bytes()[start - 1] == b'\\'
        && escaped.is_some_and(|c| c.is_ascii_punctuation() && value.starts_with(c));
    if escapes { start - 1 } else { start }
}

/// What markdown-rs makes of an email address after `mailto:` or `xmpp:` in text, as micromark
/// makes it: markdown-rs links the whole (`xmpp:` with its resource) as one literal link to
/// it, and micromark links the address alone, over `mailto:`, leaving the rest text.
fn split_protocol_emails(node: &mut Node, source: &str) {
    let mut children: Vec<Node> = Vec::with_capacity(node.children.len());
    for mut child in std::mem::take(&mut node.children) {
        match protocol_email(&child, source) {
            Some(pieces) => {
                for piece in pieces {
                    push_joined(&mut children, piece);
                }
            }
            None => {
                split_protocol_emails(&mut child, source);
                push_joined(&mut children, child);
            }
        }
    }
    node.children = children;
}

/// Adds `node` to `children`, joining a text written right after a text to it, as the parser
/// makes one text of them.
fn push_joined(children: &mut Vec<Node>, node: Node) {
    if let (Some(before), Kind::Text(here)) = (children.last_mut(), &node.kind)
        && before.extent.end.is_some()
        && before.extent.end == node.extent.start
        && let Kind::Text(text) = &mut before.kind
    {
        text.value.push_str(&here.value);
        before.extent.end = node.extent.end;
        return;
    }
    children.push(node);
}

/// The pieces micromark reads a literal link to an email address after `mailto:` or `xmpp:` as:
/// the protocol as text, the address linked over `mailto:`, and what follows it as text; `None`
/// for any other node.
fn protocol_email(node: &Node, source: &str) -> Option<Vec<Node>> {
    let Kind::Link { url, .. } = &node.kind else {
        return None;
    };
    let (start, end) = (node.extent.start?, node.extent.end?);
    let written = &source[start..end];
    let [only] = node.children.as_slice() else {
        return None;
    };
    if only.as_text()?.value != written {
        return None;
    }
    let lower = written.to_ascii_lowercase();
    let protocol = ["mailto:", "xmpp:"].into_iter().find(|protocol| {
        lower.starts_with(protocol) && url.to_ascii_lowercase().starts_with(protocol)
    })?;
    let address_start = start + protocol.len();
    // An address ends where its domain does: an `xmpp:` link's resource follows a `/`.
    let address_end = source[address_start..end]
        .find('/')
        .map_or(end, |at| address_start + at);
    let address = &source[address_start..address_end];
    let text = |from: usize, to: usize| {
        let mut text = Node::text(&source[from..to]);
        text.extent = Extent {
            start: Some(from),
            end: Some(to),
        };
        text
    };
    let mut pieces = vec![text(start, address_start)];
    pieces.push(Node::new(
        Kind::Link {
            url: format!("mailto:{address}"),
            title: None,
        },
        Extent {
            start: Some(address_start),
            end: Some(address_end),
        },
        vec![text(address_start, address_end)],
    ));
    if address_end < end {
        pieces.push(text(address_end, end));
    }
    Some(pieces)
}

/// Calls `visit` on every node of `node`'s, `node` first and each before what it holds.
pub fn visit_mut(node: &mut Node, visit: &mut impl FnMut(&mut Node)) {
    visit(node);
    for child in &mut node.children {
        visit_mut(child, visit);
    }
}

/// Replaces each text node under `node` that `split` cuts into pieces with those pieces,
/// leaving the pieces as they are: what `remarkMentions` and `remarkCustomEmoji` each do with a
/// `split` of their own, which answers `None` for a text it leaves whole. The pieces together are
/// the text, so a text among them keeps its stretch of the text's [`Text::parts`]. With `in_links`
/// false, a text a link holds is left whole.
pub fn split_texts(
    node: &mut Node,
    in_links: bool,
    split: &mut impl FnMut(&str) -> Option<Vec<Node>>,
) {
    replace_texts(node, in_links, &mut |text| {
        let mut pieces = split(&text.value)?;
        if !text.parts.is_empty() {
            let mut at = 0;
            for piece in &mut pieces {
                let from = at;
                at += written_length(piece);
                if let Some(piece) = piece.as_text_mut() {
                    piece.parts = parts_within(&text.parts, from..at);
                }
            }
        }
        Some(pieces)
    });
}

/// The length of the text `node` was written as: its own, or what it holds.
fn written_length(node: &Node) -> usize {
    match node.as_text() {
        Some(text) => text.value.len(),
        None => node.children.iter().map(written_length).sum(),
    }
}

/// The stretches of `parts` within `range`, as offsets into it (`partsWithin`). A destination cut
/// short is no longer one whole, and is read as text.
pub fn parts_within(parts: &[Part], range: Range<usize>) -> Vec<Part> {
    let first = parts.partition_point(|part| part.range.end <= range.start);
    parts[first..]
        .iter()
        .take_while(|part| part.range.start < range.end)
        .map(|part| {
            let start = part.range.start.max(range.start);
            let end = part.range.end.min(range.end);
            let cut = (start..end) != part.range;
            Part {
                range: start - range.start..end - range.start,
                holds: match part.holds {
                    Holds::Destination if cut => Holds::Text,
                    holds => holds,
                },
            }
        })
        .collect()
}

/// Replaces each text node under `node` that `replace` makes other nodes of with those, leaving
/// them as they are; `replace` answers `None` for one it leaves whole. With `in_links` false, a
/// text a link holds is left whole.
pub fn replace_texts(
    node: &mut Node,
    in_links: bool,
    replace: &mut impl FnMut(&Text) -> Option<Vec<Node>>,
) {
    let replaces_here = in_links || !matches!(node.kind, Kind::Link { .. });
    let mut index = 0;
    while index < node.children.len() {
        let pieces = match node.children[index].as_text() {
            Some(text) if replaces_here => replace(text),
            _ => None,
        };
        match pieces {
            Some(pieces) => {
                let count = pieces.len();
                node.children.splice(index..=index, pieces);
                index += count;
            }
            None => {
                replace_texts(&mut node.children[index], in_links, replace);
                index += 1;
            }
        }
    }
}

/// `value` as text with each of `found`, a node standing for a stretch of it, in place of that
/// stretch: `None` when nothing was found in a text that is not empty, which stays as it is,
/// and no pieces for an empty one, which goes. `found` is in order, its stretches apart. The
/// text pieces made are written nowhere known.
pub fn split_at(
    value: &str,
    found: impl IntoIterator<Item = (Range<usize>, Node)>,
) -> Option<Vec<Node>> {
    let mut pieces = Vec::new();
    let mut last = 0;
    for (range, node) in found {
        if range.start > last {
            pieces.push(Node::text(&value[last..range.start]));
        }
        pieces.push(node);
        last = range.end;
    }
    if pieces.is_empty() && !value.is_empty() {
        return None;
    }
    if last < value.len() {
        pieces.push(Node::text(&value[last..]));
    }
    Some(pieces)
}
