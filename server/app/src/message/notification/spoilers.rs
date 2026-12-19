//! Where a message's spoilers and code are, so a notification hides what the message hides.
//!
//! A spoiler is whatever the client renders as one, and the client finds them in its Markdown
//! syntax tree (`client/packages/app/src/features/messages/remarkSpoilers.ts`), so this reads
//! the same tree out of pulldown-cmark's events and looks through it the same way:
//!
//! - A spoiler is `||text||` or `>!text!<`, its markers in the text of one parent (a
//!   paragraph, a heading, a table cell, emphasis): in one run of text, where what they hold
//!   must not be blank, or in two with anything between them, code included.
//! - A marker is two characters written as themselves. One written with a backslash (`\|`)
//!   or as a character reference (`&#124;`) is text and opens and closes nothing, and code is
//!   not text, so a marker in code is none. A table cell is the exception for the pipe, which
//!   a cell can hold only as `\|`: there `\|\|text\|\|` is a spoiler.
//! - A link named by its author's words, a picture, and a reference's definition are the text
//!   they were written as, as the client shows them, backslashes and all, and the markers
//!   that text holds count.
//! - Openers are tried from left to right, each closing at the nearest closer after it
//!   ([`opening`]). One that makes no spoiler leaves the text after it to be read for the
//!   next: after `|| ||`, whose markers hold only blank text, from the end of its closer, and
//!   after `||||`, whose markers hold nothing, from the second of the two, which may open.
//! - A quote whose text starts with `!` and holds `!<` is a `>!` spoiler, its `>` the quote's.
//! - A message nested too deeply to draw is read as the client shows it: as text with no
//!   Markdown, or, when its lines open too many quotes and lists to parse, with no spoilers.
//!
//! `spec/spoiler_vectors.json` holds texts this and the client read alike. Change the two
//! together.
//!
//! The two parsers do not build the same tree of every text, and where they differ a spoiler
//! may be shown here as it was written: what pulldown-cmark reports nothing of is not read, a table
//! cell past its table's width, which the client shows.

use crate::markdown::is_js_whitespace;
use crate::markdown::tree::{Child, Kind, Parent, Text, Tree};
use std::ops::Range;

/// A spelling of spoiler: what opens one and what closes it.
struct Marker {
    open: &'static str,
    close: &'static str,
}

/// Discord's and Reddit's, in the order the client tries them.
const MARKERS: [Marker; 2] = [
    Marker {
        open: "||",
        close: "||",
    },
    Marker {
        open: ">!",
        close: "!<",
    },
];

/// Where a message's code and spoilers are, as byte ranges of its text, each list in order
/// with no range inside another.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Reading {
    /// Code spans and blocks, markup included.
    pub code: Vec<Range<usize>>,
    /// Spoilers, markers included.
    pub spoilers: Vec<Range<usize>>,
}

/// Reads `content` as a message.
pub(super) fn read(content: &str) -> Reading {
    let mut tree = Tree::read(content);
    let spoilers = find(&mut tree, content);
    Reading {
        code: tree.code,
        spoilers: outermost(spoilers),
    }
}

/// The spoilers that lie in no other, in order.
fn outermost(mut spoilers: Vec<Spoiler>) -> Vec<Range<usize>> {
    spoilers.sort_by_key(|spoiler| spoiler.whole.start);
    let mut kept: Vec<Range<usize>> = Vec::new();
    for spoiler in spoilers {
        if kept
            .last()
            .is_none_or(|last| last.end <= spoiler.whole.start)
        {
            kept.push(spoiler.whole);
        }
    }
    kept
}

/// One spoiler, as byte ranges of the message's text.
pub(crate) struct Spoiler {
    /// From the start of its opening marker to the end of its closing one.
    whole: Range<usize>,
    /// What stands between the markers.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the tests tell markers from what they hold by it")
    )]
    inner: Range<usize>,
}

/// The spoilers in `tree`, which `content` was read as, those inside others too. Each text is left
/// with its markers ([`Text::spoiler_markers`]).
pub(crate) fn find(tree: &mut Tree, content: &str) -> Vec<Spoiler> {
    let mut found = Vec::new();
    if tree.is_parsed {
        find_under(&mut tree.root, content, &mut found);
    }
    found
}

/// Finds the spoilers under `parent`, each parent's among its own children.
fn find_under(parent: &mut Parent, content: &str, found: &mut Vec<Spoiler>) {
    for child in &mut parent.children {
        if let Child::Parent(quote) = child
            && quote.kind == Kind::Quote
        {
            restore_marker(quote, content);
        }
    }
    spoilers_among(&mut parent.children, content, found);
    for child in &mut parent.children {
        if let Child::Parent(parent) = child {
            find_under(parent, content, found);
        }
    }
}

/// Gives the text of a quote that is a `>!` spoiler its `>` back: one whose first paragraph
/// starts with text starting `!` and has `!<` in its text, each written as itself.
fn restore_marker(quote: &mut Parent, content: &str) {
    let marker = content[quote.start..]
        .find('>')
        .map_or(quote.start, |at| quote.start + at);
    let Some(Child::Parent(paragraph)) = quote.children.first_mut() else {
        return;
    };
    if paragraph.kind != Kind::Paragraph {
        return;
    }
    let closes = paragraph
        .children
        .iter()
        .any(|child| matches!(child, Child::Text(text) if text.markers.contains("!<")));
    if let Some(Child::Text(first)) = paragraph.children.first_mut()
        && closes
        && first.markers.starts_with('!')
    {
        first.prefix(">", marker..marker + 1);
    }
}

/// Where markers next are in one text, each looked for again only past where it was last found:
/// after each of a text's many spoilers of one spelling, the other's marker may be far off.
struct Next<'a> {
    text: &'a str,
    /// For each marker looked for, where from and where it was found.
    found: Vec<(&'static str, usize, Option<usize>)>,
}

impl<'a> Next<'a> {
    fn new(text: &'a str) -> Self {
        Next {
            text,
            found: Vec::new(),
        }
    }

    /// Where the first `marker` from `from` on is.
    fn of(&mut self, marker: &'static str, from: usize) -> Option<usize> {
        let known = self.found.iter().position(|(known, ..)| *known == marker);
        if let Some((_, searched_from, at)) = known.map(|index| self.found[index])
            && searched_from <= from
            && at.is_none_or(|at| at >= from)
        {
            return at;
        }
        let at = self.text[from..].find(marker).map(|at| from + at);
        let searched = (marker, from, at);
        match known {
            Some(index) => self.found[index] = searched,
            None => self.found.push(searched),
        }
        at
    }
}

/// A spoiler among one parent's children.
struct Found {
    /// Where its opening marker starts in the text it was looked for in.
    open: usize,
    marker: &'static Marker,
    /// The index of the text its closing marker is in, and where that starts there.
    end: usize,
    close: usize,
}

/// Finds the spoilers whose markers are in the text among `children`, from left to right.
fn spoilers_among(children: &mut [Child], content: &str, found: &mut Vec<Spoiler>) {
    // For each marker, the first text at or after each child that holds its closing marker,
    // so a run of text is not searched once for every text before it.
    let closers = MARKERS.each_ref().map(|marker| {
        let mut next = None;
        let mut closers = vec![None; children.len() + 1];
        for (index, child) in children.iter().enumerate().rev() {
            if let Child::Text(text) = child
                && let Some(close) = text.markers.find(marker.close)
            {
                next = Some((index, close));
            }
            closers[index] = next;
        }
        closers
    });
    // The text looked through is `children[index]` from `from` on: after a spoiler, what is
    // left of the text its closing marker was in.
    let (mut index, mut from) = (0, 0);
    let mut next = None;
    let mut markers = Vec::new();
    while let Some(child) = children.get(index) {
        let spoiler = match child {
            Child::Text(text) => {
                // From a text's start on, what is known is of the one before it.
                let next = match &mut next {
                    Some((known, next)) if *known == index => next,
                    other => &mut other.insert((index, Next::new(&text.markers))).1,
                };
                first_spoiler(text, next, from, &closers, index)
            }
            _ => None,
        };
        let (Child::Text(text), Some(spoiler)) = (child, spoiler) else {
            index += 1;
            from = 0;
            continue;
        };
        let Child::Text(last) = &children[spoiler.end] else {
            unreachable!("a closing marker is found in text");
        };
        let closed = spoiler.close + spoiler.marker.close.len();
        found.push(Spoiler {
            whole: text.source_start(spoiler.open, content)..last.source_end(closed - 1),
            inner: text.source_end(spoiler.open + spoiler.marker.open.len() - 1)
                ..last.source_start(spoiler.close, content),
        });
        markers.push((
            index,
            spoiler.open..spoiler.open + spoiler.marker.open.len(),
        ));
        markers.push((spoiler.end, spoiler.close..closed));
        if closed < last.value.len() {
            index = spoiler.end;
            from = closed;
        } else {
            index = spoiler.end + 1;
            from = 0;
        }
    }
    for (index, marker) in markers {
        if let Child::Text(text) = &mut children[index] {
            text.spoiler_markers.push(marker);
        }
    }
}

/// The first place `marker` opens something in `text` from `from` on: where it opens and
/// where it closes, or `None` for a close when nothing in the text closes it, or `None` when
/// it opens nothing there.
///
/// Openers are tried from left to right, each closing at the nearest closer after it:
///
/// - Something between the two that is not blank is a spoiler.
/// - Only blank text between them (`|| ||`) is none, and both markers are text: the search
///   goes on after the closer.
/// - Nothing between them (`||||`) is none, and the first marker is text: the second is tried
///   as an opener.
/// - No closer after it leaves it open, as it leaves every later opener of the text, so that
///   is the answer: it may close in a later text of the same parent.
///
/// An opener from `to` on is none. Every step ends at least a marker's length further on, so a
/// text is read once.
fn opening(
    text: &Text,
    next: &mut Next<'_>,
    mut from: usize,
    to: usize,
    marker: &Marker,
) -> Option<(usize, Option<usize>)> {
    loop {
        let open = next.of(marker.open, from).filter(|open| *open < to)?;
        let inside = open + marker.open.len();
        let Some(close) = next.of(marker.close, inside) else {
            return Some((open, None));
        };
        if close == inside {
            from = inside;
        } else if blank(&text.value[inside..close]) {
            from = close + marker.close.len();
        } else {
            return Some((open, Some(close)));
        }
    }
}

/// The spoiler `text`, the child at `index`, opens from `from` on: each marker's first
/// opening ([`opening`]), closed in that text or else in the next text that has its closing
/// marker, whatever stands between. Of the two markers the one that opens first wins.
fn first_spoiler(
    text: &Text,
    next: &mut Next<'_>,
    from: usize,
    closers: &[Vec<Option<(usize, usize)>>; 2],
    index: usize,
) -> Option<Found> {
    let mut best: Option<Found> = None;
    let mut order = [0, 1];
    // The nearer first, so that the other is looked for no further than it.
    order.sort_by_key(|marker| next.of(MARKERS[*marker].open, from).unwrap_or(usize::MAX));
    for (marker, closers) in order.map(|marker| (&MARKERS[marker], &closers[marker])) {
        let to = best.as_ref().map_or(usize::MAX, |best| best.open);
        let Some((open, close)) = opening(text, next, from, to, marker) else {
            continue;
        };
        let closed = match close {
            Some(close) => Some((index, close)),
            None => closers[index + 1],
        };
        if let Some((end, close)) = closed {
            best = Some(Found {
                open,
                marker,
                end,
                close,
            });
        }
    }
    best
}

/// Whether `text` is nothing but what JavaScript's `trim` takes off, which is what the client
/// asks of a spoiler's content.
fn blank(text: &str) -> bool {
    text.chars().all(is_js_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::tree::MAX_NESTING;
    use serde::Deserialize;

    /// What stands for a spoiler in a vector's `shown`, and for a code span or block in
    /// `shown` and `hidden`. Anything else that is not text reads as a space, and whatever is
    /// not in a line of text (a paragraph, a table cell) ends with a line break.
    const SPOILER: char = '▮';
    const CODE: char = '⌷';

    #[derive(Deserialize)]
    struct Vectors {
        vectors: Vec<Vector>,
    }

    #[derive(Deserialize)]
    struct Vector {
        name: String,
        content: String,
        shown: String,
        hidden: Vec<String>,
    }

    /// What a tree reads as, for comparing with a vector.
    struct Read<'a> {
        code: &'a [Range<usize>],
        /// The outermost spoilers, in order.
        spoilers: Vec<Range<usize>>,
        /// Every spoiler's markers.
        markers: Vec<Range<usize>>,
        shown: String,
        hidden: Vec<String>,
        /// How many spoilers `shown` has marked.
        marked: usize,
    }

    impl Read<'_> {
        /// Adds `text`, written at `at` in the source: to `shown`, to what the spoiler it is
        /// in hides, or, a marker, to neither.
        fn add(&mut self, text: &str, at: usize) {
            let inside = self.spoilers.partition_point(|spoiler| spoiler.end <= at);
            if self
                .spoilers
                .get(inside)
                .is_none_or(|spoiler| at < spoiler.start)
            {
                self.shown.push_str(text);
                return;
            }
            if self.marked <= inside {
                self.marked = inside + 1;
                self.shown.push(SPOILER);
            }
            if !self.markers.iter().any(|marker| marker.contains(&at)) {
                self.hidden[inside].push_str(text);
            }
        }

        fn walk(&mut self, parent: &Parent) {
            for child in &parent.children {
                match child {
                    Child::Text(text) => {
                        for (at, c) in text.value.char_indices() {
                            let piece = &text.pieces[text.piece(at)];
                            let source = if piece.verbatim {
                                piece.source.start + (at - piece.at)
                            } else {
                                piece.source.start
                            };
                            self.add(c.encode_utf8(&mut [0; 4]), source);
                        }
                    }
                    Child::Leaf(source) | Child::FootnoteReference(source) => {
                        let stands = if self.code.contains(source) {
                            CODE
                        } else {
                            ' '
                        };
                        self.add(stands.encode_utf8(&mut [0; 4]), source.start);
                    }
                    Child::Parent(parent) => {
                        self.walk(parent);
                        if !matches!(parent.kind, Kind::Inline | Kind::Autolink) {
                            self.shown.push('\n');
                        }
                    }
                }
            }
        }
    }

    fn spaced(text: &str) -> String {
        text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Every vector reads here as it says the client reads it.
    #[test]
    fn spoilers_are_where_the_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../../spec/spoiler_vectors.json")).unwrap();
        assert!(!vectors.vectors.is_empty());
        for vector in vectors.vectors {
            let mut tree = Tree::read(&vector.content);
            let spoilers = find(&mut tree, &vector.content);
            let markers = spoilers
                .iter()
                .flat_map(|spoiler| {
                    [
                        spoiler.whole.start..spoiler.inner.start,
                        spoiler.inner.end..spoiler.whole.end,
                    ]
                })
                .collect();
            let spoilers = outermost(spoilers);
            let mut read = Read {
                code: &tree.code,
                hidden: vec![String::new(); spoilers.len()],
                spoilers,
                markers,
                shown: String::new(),
                marked: 0,
            };
            read.walk(&tree.root);
            assert_eq!(spaced(&read.shown), vector.shown, "{}: shown", vector.name);
            let hidden: Vec<String> = read.hidden.iter().map(|text| spaced(text)).collect();
            assert_eq!(hidden, vector.hidden, "{}: hidden", vector.name);
        }
    }

    fn spoilers(content: &str) -> Vec<&str> {
        read(content)
            .spoilers
            .into_iter()
            .map(|range| &content[range])
            .collect()
    }

    /// A spoiler's range takes its markers as they were written: a table cell's pipes with
    /// their backslashes, and a quote's `>` with what stands between it and the `!`. What it
    /// holds is taken as written too, a character reference whole.
    #[test]
    fn a_spoiler_is_placed_in_the_source() {
        assert_eq!(spoilers("a ||b|| c ||d||"), ["||b||", "||d||"]);
        assert_eq!(
            spoilers("| a |\n|---|\n| x \\|\\|b\\|\\| c |"),
            [r"\|\|b\|\|"]
        );
        assert_eq!(spoilers(r"\\||b||"), ["||b||"]);
        assert_eq!(
            spoilers("a ||&amp;|| &amp; ||b&#124;|| c"),
            ["||&amp;||", "||b&#124;||"]
        );
        assert_eq!(spoilers("x\n\n  > !a\n  > b!< c"), ["> !a\n  > b!<"]);
        assert_eq!(spoilers("||a **||b||** c|| d"), ["||a **||b||** c||"]);
    }

    #[test]
    fn code_is_placed_in_the_source() {
        let content = "`a` b\n\n```\nc\n```\n\n- d\n  ```\n  e\n  ```";
        let code: Vec<&str> = read(content)
            .code
            .into_iter()
            .map(|range| &content[range])
            .collect();
        assert_eq!(code, ["`a`", "```\nc\n```", "```\n  e\n  ```"]);
    }

    /// A marker written with a backslash or as a character reference is none, but for a
    /// table cell's pipe.
    #[test]
    fn a_marker_not_written_as_itself_is_text() {
        assert_eq!(spoilers(r"\|\|a\|\| ||b||"), ["||b||"]);
        assert_eq!(spoilers("&#124;|a|| &gt;!b!&lt; >!c!<"), [">!c!<"]);
        assert_eq!(
            spoilers(r"\>!a!< >\!b!< >!c\!< >!d!\< >!e!<"),
            [r">!c\!< >!d!\< >!e!<"]
        );
        assert_eq!(
            spoilers("| a |\n|---|\n| &#124;&#124;b&#124;&#124; \\>\\!c\\!\\< |"),
            [""; 0]
        );
    }

    /// After markers that hold nothing or only blank text the search goes on, and a long run
    /// of them is read once: were each step to start over, this would not end in a test's time.
    #[test]
    fn markers_that_hold_nothing_are_passed_by() {
        assert_eq!(spoilers("||||a|| || || ||b||"), ["||a||", "||b||"]);
        assert_eq!(spoilers(">!!<>!a!< >! !< ||b||"), [">!a!<", "||b||"]);
        for run in [
            "|".repeat(400_001),
            "|| ".repeat(200_000),
            ">!!<".repeat(100_000),
        ] {
            assert_eq!(spoilers(&run), [""; 0]);
            let closed = format!("{run}||a||");
            assert_eq!(spoilers(&closed).len(), 1, "{}", &closed[..8]);
        }
    }

    /// Text nested deeper than the client draws is read as it shows it: with no Markdown, so
    /// a marker in what would have been code counts.
    #[test]
    fn text_nested_too_deeply_is_read_flat() {
        // A paragraph, emphasis in emphasis, and the code in it: one level more than each
        // `*a _a ` opens two of.
        let nested = |pairs: usize| {
            format!(
                "{}`||a||`{}",
                "*a _a ".repeat(pairs),
                " a_ a*".repeat(pairs)
            )
        };
        let deep = read(&nested(MAX_NESTING / 2));
        assert!(deep.code.is_empty());
        assert_eq!(deep.spoilers.len(), 1);
        let drawn = read(&nested(MAX_NESTING / 2 - 1));
        assert_eq!(drawn.code.len(), 1);
        assert!(drawn.spoilers.is_empty());
        // Lines that open too many quotes are never parsed, and hide nothing.
        let quoted = format!("{}||a||", ">".repeat(MAX_NESTING + 1));
        assert_eq!(read(&quoted), Reading::default());
    }
}
