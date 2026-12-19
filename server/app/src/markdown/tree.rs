//! A message's syntax tree, as the clients have it once each link named by its author's words, each
//! picture, and each definition is the text it was written as (`remarkLiteralLinks.ts`), so that
//! what the server finds in a message's text is what the clients show there.
//!
//! It is read out of pulldown-cmark's events, with what those leave out found beside them: the
//! addresses GitHub's Markdown reads as written ([`literals`]), definitions, and where the parts of
//! a link were written ([`written`]). The two parsers still do not build the same tree of every
//! text: a table cell past its table's width is not here, say, and the clients show it. `DIFFERENCES`
//! in the tests of [`crate::link_preview`]'s `urls` holds a text of each kind known.

use super::literals::{self, Literal};
use super::written::{self, Parts, Stretches};
use pulldown_cmark::{Event, LinkType, Tag, TagEnd};
use std::ops::Range;

/// How deeply the client lets a message's syntax tree nest (`MAX_NESTING` in its
/// `markdownLimits.ts`) before it shows the message as text with no Markdown.
pub(crate) const MAX_NESTING: usize = 32;

/// The widest table, in columns, and the largest, in cells, the clients draw as one
/// (`MAX_TABLE_COLUMNS` and `MAX_TABLE_CELLS` in `markdownLimits.ts`). They show a larger one as
/// its source in a code block.
const MAX_TABLE_COLUMNS: usize = 64;
const MAX_TABLE_CELLS: usize = 5000;

/// A stretch of a run of text that came from one stretch of the source.
pub(crate) struct Piece {
    /// Where the stretch starts in the run.
    pub at: usize,
    pub source: Range<usize>,
    /// Whether the stretch is its source byte for byte. One that is not (an entity, a line
    /// break) is placed in the source only as a whole.
    pub verbatim: bool,
    pub holds: Holds,
}

/// What a stretch of text is, to whoever looks for addresses in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// Text as Markdown leaves it, in which the clients look for email addresses.
    Typed,
    /// Text with no Markdown: an address GitHub's Markdown took, or a message shown as its source.
    AsWritten,
    /// An email address GitHub's Markdown took.
    Email,
    /// Words of a named link's source, read apart from the text around them.
    Words,
    /// The destination in a named link's source, whole.
    Destination,
    /// A code span in a named link's source, which holds no link.
    Code,
}

/// How a stretch of text was written, which decides whether its characters can spell a
/// marker.
#[derive(Clone, Copy, PartialEq)]
enum Written {
    /// As itself, byte for byte.
    Plain,
    /// As itself after a backslash that escapes its first character.
    Escaped,
    /// As something else: a character reference, a line break.
    Otherwise,
}

/// The characters the markers are spelled with.
const MARKER_CHARACTERS: [char; 4] = ['|', '>', '!', '<'];
/// What stands in [`Text::markers`] for a character that opens and closes nothing.
pub(crate) const LITERAL: &str = "\0";

/// A run of text as the reader is shown it, with where each byte of it was written.
#[derive(Default)]
pub(crate) struct Text {
    pub value: String,
    /// `value` as markers are looked for in it, byte for byte: a character that can spell a
    /// marker and was not written as itself is U+0000 here.
    pub markers: String,
    pub pieces: Vec<Piece>,
    /// Where the markers of the text's spoilers are in `value`, in order, once those are found.
    pub spoiler_markers: Vec<Range<usize>>,
}

impl Text {
    fn push(&mut self, value: &str, source: Range<usize>, written: Written, holds: Holds) {
        self.pieces.push(Piece {
            at: self.value.len(),
            source,
            verbatim: written != Written::Otherwise,
            holds,
        });
        self.value.push_str(value);
        let literal = match written {
            Written::Plain => 0,
            Written::Escaped => value.chars().next().map_or(0, char::len_utf8),
            Written::Otherwise => value.len(),
        };
        let (literal, plain) = value.split_at(literal);
        self.markers
            .push_str(&literal.replace(MARKER_CHARACTERS, LITERAL));
        self.markers.push_str(plain);
    }

    /// Adds a stretch of the source, as it was written, part by part.
    fn push_parts(&mut self, content: &str, parts: Stretches) {
        for (source, holds) in parts {
            self.push(&content[source.clone()], source, Written::Plain, holds);
        }
    }

    /// Puts `value` before the rest.
    pub fn prefix(&mut self, value: &str, source: Range<usize>) {
        for piece in &mut self.pieces {
            piece.at += value.len();
        }
        self.pieces.insert(
            0,
            Piece {
                at: 0,
                source,
                verbatim: true,
                holds: Holds::Typed,
            },
        );
        self.value.insert_str(0, value);
        self.markers.insert_str(0, value);
    }

    /// The index of the piece holding the byte at `at`.
    pub fn piece(&self, at: usize) -> usize {
        self.pieces.partition_point(|piece| piece.at <= at) - 1
    }

    /// Where in `content` the byte at `at` starts, with the backslash that escapes it.
    pub fn source_start(&self, at: usize, content: &str) -> usize {
        let index = self.piece(at);
        let piece = &self.pieces[index];
        if piece.verbatim && at > piece.at {
            return piece.source.start + (at - piece.at);
        }
        let start = piece.source.start;
        let before = index
            .checked_sub(1)
            .map_or(0, |index| self.pieces[index].source.end);
        // An escaped character is a piece of its own that starts after its backslash.
        if start > before && content.as_bytes()[start - 1] == b'\\' {
            start - 1
        } else {
            start
        }
    }

    /// Where in the source the one-byte character at `at` ends.
    pub fn source_end(&self, at: usize) -> usize {
        let piece = &self.pieces[self.piece(at)];
        if piece.verbatim {
            piece.source.start + (at - piece.at) + 1
        } else {
            piece.source.end
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Paragraph,
    Quote,
    /// A list item, whose text pulldown-cmark gives with no paragraph around it when its list
    /// has no blank lines.
    Item,
    /// What stands in a line of text and holds more of it: emphasis, an autolink.
    Inline,
    /// An address in angle brackets, shown as it was written.
    Autolink,
    /// A table cell, where a pipe is written `\|`.
    Cell,
    /// A footnote's definition, which the clients show after the message, if it is referred to
    /// ([`footnote_label`]).
    Footnote,
    Other,
}

/// A node of the syntax tree that holds others.
pub(crate) struct Parent {
    pub kind: Kind,
    /// Where it is in the source.
    pub start: usize,
    /// Whether it is a paragraph pulldown-cmark left out, around a list item's text.
    implied: bool,
    pub children: Vec<Child>,
}

pub(crate) enum Child {
    Text(Text),
    Parent(Parent),
    /// A footnote's number in the text, by where it is in the source.
    FootnoteReference(Range<usize>),
    /// Anything that is neither text nor holds any: code, a line break, HTML.
    Leaf(
        #[cfg_attr(
            not(test),
            expect(dead_code, reason = "the tests place what is not text by it")
        )]
        Range<usize>,
    ),
}

/// A message's syntax tree, read through.
pub(crate) struct Tree {
    pub root: Parent,
    pub code: Vec<Range<usize>>,
    /// Whether the clients parse the message. One whose lines open too many quotes and lists they
    /// show as it was written, and find nothing in it.
    pub is_parsed: bool,
}

impl Tree {
    pub fn read(content: &str) -> Self {
        if opens_too_deeply(content) {
            return Tree {
                is_parsed: false,
                ..Tree::flat(content)
            };
        }
        let (literals, masked) = literals::read(content);
        Builder::build(content, &masked, &literals).unwrap_or_else(|| Tree::flat(content))
    }

    /// `content` as one paragraph of text with no Markdown.
    fn flat(content: &str) -> Self {
        let mut text = Text::default();
        text.push(content, 0..content.len(), Written::Plain, Holds::AsWritten);
        let mut paragraph = Parent::new(Kind::Paragraph, 0);
        paragraph.children.push(Child::Text(text));
        let mut root = Parent::new(Kind::Other, 0);
        root.children.push(Child::Parent(paragraph));
        Tree {
            root,
            code: Vec::new(),
            is_parsed: true,
        }
    }
}

impl Parent {
    fn new(kind: Kind, start: usize) -> Self {
        Parent {
            kind,
            start,
            implied: false,
            children: Vec::new(),
        }
    }
}

/// Events being passed over, up to the end of the element they are in.
struct Skipping {
    /// How many elements inside that one are open.
    open: usize,
    /// The named link or picture it is, whose events say where its parts were written.
    link: Option<Named>,
}

struct Named {
    source: Range<usize>,
    parts: Parts,
    /// Whether what is passed over counts toward the tree's depth: a link's text does, since the
    /// client measures depth before it turns the link into text.
    is_counted: bool,
}

/// Builds the tree from pulldown-cmark's events.
struct Builder<'a> {
    content: &'a str,
    /// `content` as pulldown-cmark reads it ([`literals::masked`]).
    masked: &'a str,
    /// The addresses in `content` that end after what was read.
    literals: &'a [Literal],
    /// The parents open, the root first.
    stack: Vec<Parent>,
    code: Vec<Range<usize>>,
    skipping: Option<Skipping>,
    /// Where the last text, code, or break read ended in the source.
    read_to: usize,
    /// Where the last block ended, or a container started: a definition may be after it.
    blocks_to: usize,
}

impl<'a> Builder<'a> {
    /// The tree of `content`, or `None` when it nests deeper than [`MAX_NESTING`].
    fn build(content: &'a str, masked: &'a str, literals: &'a [Literal]) -> Option<Tree> {
        let mut builder = Builder {
            content,
            masked,
            literals,
            stack: vec![Parent::new(Kind::Other, 0)],
            code: Vec::new(),
            skipping: None,
            read_to: 0,
            blocks_to: 0,
        };
        for (event, range) in super::parser(masked).into_offset_iter() {
            if !builder.take(event, range) {
                return None;
            }
        }
        while builder.stack.len() > 1 {
            builder.close();
        }
        builder.definitions_before(content.len());
        Some(Tree {
            root: builder.stack.pop()?,
            code: builder.code,
            is_parsed: true,
        })
    }

    /// Adds the definitions between the last block and `at`, which the client shows as paragraphs
    /// of the text they were written as.
    fn definitions_before(&mut self, at: usize) {
        if at > self.blocks_to {
            for (source, parts) in written::definitions(self.content, self.blocks_to..at) {
                self.block();
                let mut paragraph = Parent::new(Kind::Paragraph, source.start);
                let mut text = Text::default();
                text.push_parts(self.content, parts);
                paragraph.children.push(Child::Text(text));
                self.top().children.push(Child::Parent(paragraph));
            }
            self.blocks_to = at;
        }
    }

    fn top(&mut self) -> &mut Parent {
        self.stack.last_mut().expect("the root is never closed")
    }

    /// Closes the innermost open parent into the one around it.
    fn close(&mut self) {
        if let Some(closed) = self.stack.pop() {
            self.top().children.push(Child::Parent(closed));
        }
    }

    /// Makes ready for something inline: in a list item, inside the paragraph it implies.
    fn inline(&mut self, source: &Range<usize>) {
        let at = source.start;
        if self.top().kind == Kind::Item {
            self.definitions_before(at);
            let mut paragraph = Parent::new(Kind::Paragraph, at);
            paragraph.implied = true;
            self.stack.push(paragraph);
        }
        self.blocks_to = self.blocks_to.max(source.end);
    }

    /// Ends the paragraph a list item's text implied, as a block after it does.
    fn block(&mut self) {
        if self.top().implied {
            self.close();
        }
    }

    /// Makes ready for a block from `at` on, and reads on for definitions from `to`.
    fn block_at(&mut self, at: usize, to: usize) {
        self.block();
        self.definitions_before(at);
        self.blocks_to = self.blocks_to.max(to);
    }

    /// Whether a node added now, `inside` levels below the innermost open parent, is within
    /// the depth the client draws.
    fn fits(&self, inside: usize) -> bool {
        self.stack.len() + inside <= MAX_NESTING
    }

    /// Adds text an event gave. Its first character was escaped when a backslash stands
    /// right before it that is part of nothing read before: pulldown-cmark starts a new text
    /// after each escape's backslash. In a table cell an escaped pipe is a pipe written the
    /// only way a cell can.
    fn text(&mut self, value: &str, source: Range<usize>) {
        let is_verbatim = self.masked.get(source.clone()) == Some(value);
        let written = if !is_verbatim {
            Written::Otherwise
        } else if source.start > self.read_to
            && self.content.as_bytes()[source.start - 1] == b'\\'
            && !(value.starts_with('|') && self.stack.iter().any(|open| open.kind == Kind::Cell))
        {
            Written::Escaped
        } else {
            Written::Plain
        };
        if value.is_empty() {
            return;
        }
        if !is_verbatim {
            self.run(&source).push(value, source, written, Holds::Typed);
            return;
        }
        let (content, mut literals) = (self.content, self.literals);
        while let [first, rest @ ..] = literals
            && first.source.end <= source.start
        {
            literals = rest;
        }
        self.literals = literals;
        let text = self.run(&source);
        let (mut at, mut written) = (source.start, written);
        while at < source.end {
            let (end, holds) = match literals {
                [first, ..] if first.source.start > at => {
                    (first.source.start.min(source.end), Holds::Typed)
                }
                [first, rest @ ..] => {
                    let holds = if first.is_email {
                        Holds::Email
                    } else {
                        Holds::AsWritten
                    };
                    if first.source.end <= source.end {
                        literals = rest;
                    }
                    (first.source.end.min(source.end), holds)
                }
                [] => (source.end, Holds::Typed),
            };
            if end > at {
                text.push(&content[at..end], at..end, written, holds);
                written = Written::Plain;
                at = end;
            }
        }
    }

    /// The run of text that `source` goes on, or begins.
    fn run(&mut self, source: &Range<usize>) -> &mut Text {
        self.inline(source);
        self.read_to = source.end;
        let children = &mut self.top().children;
        if !matches!(children.last(), Some(Child::Text(_))) {
            children.push(Child::Text(Text::default()));
        }
        match children.last_mut() {
            Some(Child::Text(text)) => text,
            _ => unreachable!("text was just added"),
        }
    }

    fn leaf(&mut self, source: Range<usize>) {
        self.read_to = source.end;
        self.top().children.push(Child::Leaf(source));
    }

    /// Adds `event` to the tree. `false` when the tree has grown too deep.
    fn take(&mut self, event: Event<'_>, range: Range<usize>) -> bool {
        if self.skipping.is_some() {
            return self.pass(event, range);
        }
        match event {
            Event::Start(tag) => return self.open(tag, range),
            Event::End(end) => {
                if !matches!(
                    end,
                    TagEnd::Emphasis
                        | TagEnd::Strong
                        | TagEnd::Strikethrough
                        | TagEnd::Superscript
                        | TagEnd::Subscript
                        | TagEnd::Link
                ) {
                    self.block_at(range.end, range.end);
                }
                self.close();
                return true;
            }
            Event::Text(text) => self.text(&text, range),
            Event::SoftBreak => self.text("\n", range),
            Event::Code(_) => {
                self.inline(&range);
                self.code.push(range.clone());
                self.leaf(range);
            }
            Event::FootnoteReference(_) => {
                self.inline(&range);
                self.read_to = range.end;
                self.top().children.push(Child::FootnoteReference(range));
            }
            Event::Rule | Event::Html(_) | Event::DisplayMath(_) => {
                self.block_at(range.start, range.end);
                self.leaf(range);
            }
            Event::HardBreak
            | Event::InlineHtml(_)
            | Event::InlineMath(_)
            | Event::TaskListMarker(_) => {
                self.inline(&range);
                self.leaf(range);
            }
        }
        self.fits(0)
    }

    /// Reads `event` of what is passed over. `false` when the tree has grown too deep.
    fn pass(&mut self, event: Event<'_>, range: Range<usize>) -> bool {
        let Some(skipping) = &mut self.skipping else {
            return true;
        };
        if let Some(link) = &mut skipping.link {
            match &event {
                Event::Start(Tag::Link { link_type, .. }) => {
                    link.parts.open(*link_type, false, &range);
                }
                Event::Start(Tag::Image { link_type, .. }) => {
                    link.parts.open(*link_type, true, &range);
                }
                Event::End(TagEnd::Link | TagEnd::Image) => {
                    link.parts.close(self.content, range.end);
                }
                Event::Code(_) => {
                    link.parts.code(range.clone());
                    link.parts.read_to(range.end);
                }
                _ => link.parts.read_to(range.end),
            }
        }
        let inside = match event {
            Event::Start(_) => {
                skipping.open += 1;
                skipping.open
            }
            Event::End(_) if skipping.open == 0 => {
                if let Some(link) = self.skipping.take().and_then(|skipping| skipping.link) {
                    let parts = link.parts.within(&link.source);
                    let content = self.content;
                    self.run(&link.source).push_parts(content, parts);
                }
                return true;
            }
            Event::End(_) => {
                skipping.open -= 1;
                return true;
            }
            _ => skipping.open + 1,
        };
        let is_counted = skipping.link.as_ref().is_some_and(|link| link.is_counted);
        !is_counted || self.fits(inside)
    }

    /// Adds a block whose text is not read, and passes over its events. `false` when the tree has
    /// grown too deep.
    fn unread(&mut self, source: Range<usize>, is_code: bool) -> bool {
        self.block_at(source.start, source.end);
        if is_code {
            self.code.push(source.clone());
        }
        self.leaf(source);
        self.skipping = Some(Skipping {
            open: 0,
            link: None,
        });
        self.fits(0)
    }

    /// Opens what `tag` starts. `false` when the tree has grown too deep.
    fn open(&mut self, tag: Tag<'_>, range: Range<usize>) -> bool {
        let kind = match tag {
            Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::MetadataBlock(_) => {
                return self.unread(range, matches!(tag, Tag::CodeBlock(_)));
            }
            Tag::Table(columns) if is_too_large(columns.len(), &self.content[range.clone()]) => {
                return self.unread(range, true);
            }
            Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            } => {
                self.inline(&range);
                Kind::Autolink
            }
            Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript => {
                self.inline(&range);
                Kind::Inline
            }
            Tag::Link { link_type, .. } | Tag::Image { link_type, .. } => {
                self.inline(&range);
                let is_picture = matches!(tag, Tag::Image { .. });
                let mut parts = Parts::default();
                parts.open(link_type, is_picture, &range);
                self.skipping = Some(Skipping {
                    open: 0,
                    link: Some(Named {
                        source: range,
                        parts,
                        is_counted: !is_picture,
                    }),
                });
                return self.fits(0);
            }
            Tag::Paragraph => {
                self.block_at(range.start, range.end);
                Kind::Paragraph
            }
            Tag::BlockQuote(_) => {
                self.block_at(range.start, range.start);
                Kind::Quote
            }
            Tag::Item => {
                self.block_at(range.start, range.start);
                Kind::Item
            }
            Tag::TableCell => Kind::Cell,
            Tag::Heading { .. } | Tag::Table(_) => {
                self.block_at(range.start, range.end);
                Kind::Other
            }
            Tag::FootnoteDefinition(_) => {
                self.block_at(range.start, range.start);
                Kind::Footnote
            }
            Tag::List(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::TableHead
            | Tag::TableRow => {
                self.block_at(range.start, range.start);
                Kind::Other
            }
        };
        if !self.fits(0) {
            return false;
        }
        self.stack.push(Parent::new(kind, range.start));
        true
    }
}

/// Whether a table whose head has `columns` is too large for the clients to draw, each row counted
/// as the cells written in it.
fn is_too_large(columns: usize, source: &str) -> bool {
    let cells_in = |line: &str| {
        // The marks of the quotes the table is in stand before its later rows.
        let row = line.trim_start_matches([' ', '\t', '>']).trim_end();
        let mut pipes = 0;
        let mut is_escaped = false;
        for byte in row.bytes() {
            pipes += usize::from(byte == b'|' && !is_escaped);
            is_escaped = byte == b'\\' && !is_escaped;
        }
        let ends = [row.starts_with('|'), row.len() > 1 && row.ends_with('|')];
        (pipes + 1).saturating_sub(ends.into_iter().filter(|is_pipe| *is_pipe).count())
    };
    if columns > MAX_TABLE_COLUMNS {
        return true;
    }
    let mut total = 0;
    // The second line says how each column is aligned.
    source.lines().enumerate().any(|(index, line)| {
        let cells = if index == 1 { 0 } else { cells_in(line) };
        total += cells;
        cells > MAX_TABLE_COLUMNS || total > MAX_TABLE_CELLS
    })
}

/// The label of the footnote whose reference (`[^label]`) or definition starts at `at`, as the
/// clients match the two.
pub(crate) fn footnote_label(content: &str, at: usize) -> String {
    let label = at + "[^".len()..content.len();
    let end = written::unescaped(content, label.clone(), ']').unwrap_or(label.start);
    content[label.start..end].to_lowercase().to_uppercase()
}

/// Whether a line of `content` opens more than [`MAX_NESTING`] quotes and lists at once, as
/// the client's `opensTooDeeply` counts them: such a message it never parses, and shows as it
/// was written.
fn opens_too_deeply(content: &str) -> bool {
    content.split('\n').any(|line| {
        let bytes = line.as_bytes();
        let space = |at: usize| matches!(bytes.get(at), Some(b' ' | b'\t'));
        // After a bullet or a number: a space, a line's end, or the text's.
        let ends = |at: usize| matches!(bytes.get(at), None | Some(b' ' | b'\t' | b'\r'));
        let mut at = 0;
        let mut markers = 0;
        loop {
            let mut next = at;
            while next < at + 3 && space(next) {
                next += 1;
            }
            next = match bytes.get(next) {
                Some(b'>') => next + 1,
                Some(b'-' | b'*' | b'+') if ends(next + 1) => next + 1,
                Some(b'0'..=b'9') => {
                    let digits = bytes[next..]
                        .iter()
                        .take(9)
                        .take_while(|byte| byte.is_ascii_digit())
                        .count();
                    let after = next + digits;
                    if matches!(bytes.get(after), Some(b'.' | b')')) && ends(after + 1) {
                        after + 1
                    } else {
                        return false;
                    }
                }
                _ => return false,
            };
            if space(next) {
                next += 1;
            }
            markers += 1;
            if markers > MAX_NESTING {
                return true;
            }
            at = next;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_too_large_to_draw_is_code() {
        let is_code = |content: &str| !Tree::read(content).code.is_empty();
        let table = |head: usize, row: usize, rows: usize| {
            let cells =
                |count: usize, cell: &str| format!("> |{}\n", format!("{cell}|").repeat(count));
            cells(head, "a") + &cells(head, "-") + &cells(row, r"\|").repeat(rows)
        };
        assert!(!is_code(&table(MAX_TABLE_COLUMNS, MAX_TABLE_COLUMNS, 1)));
        assert!(is_code(&table(MAX_TABLE_COLUMNS + 1, 1, 1)));
        assert!(is_code(&table(1, MAX_TABLE_COLUMNS + 1, 1)));
        assert!(!is_code(&table(50, 50, MAX_TABLE_CELLS / 50 - 1)));
        assert!(is_code(&table(50, 50, MAX_TABLE_CELLS / 50)));
    }

    /// The count of quote and list markers a line opens with is the client's.
    #[test]
    fn lines_that_open_too_deeply_are_told() {
        assert!(!opens_too_deeply(&">".repeat(MAX_NESTING)));
        assert!(opens_too_deeply(&">".repeat(MAX_NESTING + 1)));
        assert!(opens_too_deeply(&format!(
            "a\n{}x",
            "> - 1. ".repeat(MAX_NESTING / 3 + 1)
        )));
        assert!(!opens_too_deeply(&"-".repeat(MAX_NESTING + 1)));
        assert!(!opens_too_deeply(&"1234567890. ".repeat(MAX_NESTING + 1)));
        assert!(opens_too_deeply(&"   >\t".repeat(MAX_NESTING + 1)));
        assert!(!opens_too_deeply(&"    > ".repeat(MAX_NESTING + 1)));
    }
}
