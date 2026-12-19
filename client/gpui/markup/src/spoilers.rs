//! Spoilers: `||text||` and `>!text!<`, hidden until the reader reveals them
//! (`remarkSpoilers.ts`).
//!
//! The server's notification text hides the same spoilers
//! (`server/app/src/message/notification/spoilers.rs`), and `spec/spoiler_vectors.json` holds
//! texts all three read alike.

use crate::js;
use crate::markers::{append_text, markers_of, slice_text};
use crate::syntax::{Extent, Kind, Node, Text};

/// A spelling of spoiler: what opens one and what closes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker {
    pub open: &'static str,
    pub close: &'static str,
}

/// Discord's `||text||` and Reddit's `>!text!<`, in the order they are tried.
pub const MARKERS: [Marker; 2] = [
    Marker {
        open: "||",
        close: "||",
    },
    Marker {
        open: ">!",
        close: "!<",
    },
];

/// Whether a message body may hold a spoiler, told from its text alone (`mayHoldSpoiler`): one
/// without two pipes together (in a table cell, written `\|\|`) and without Reddit's closing
/// `!<` holds none, so whoever only looks for spoilers need not parse it.
pub fn may_hold_spoiler(content: &str) -> bool {
    content.contains("||") || content.contains("!<") || content.contains("\\|\\|")
}

/// Wraps each spoiler in a [`Kind::Spoiler`] node (`remarkSpoilers`). The markers may sit in
/// different text nodes of one parent, so `||**hidden**||` is one, and inline markup inside a
/// spoiler is kept. Markers in code are not text and are left alone, as is an opening marker
/// with no closer.
///
/// A marker is two characters written as themselves ([`markers_of`]). Markers pair from left to
/// right ([`opening`]): an opener closes at the nearest closer after it, and one that makes no
/// spoiler leaves the text after it to be read for the next.
///
/// A line starting with `>!` parses as a quote, so a quote whose text starts with `!` and
/// closes with `!<` is unwrapped first and its `>` restored.
///
/// Each node made here records what is known of where it was written: a spoiler and the text
/// left on either side of it share the ends of the text they were cut from, and a quote's
/// restored `>` is where the quote began. [`crate::mask_spoilers`] writes a message out from
/// them.
pub fn wrap(tree: &mut Node) {
    unwrap_reddit_quotes(tree);
    wrap_all(tree);
}

fn unwrap_reddit_quotes(parent: &mut Node) {
    let mut index = 0;
    while index < parent.children.len() {
        let child = &mut parent.children[index];
        if !(matches!(child.kind, Kind::Blockquote) && is_reddit_spoiler_quote(child)) {
            unwrap_reddit_quotes(child);
            index += 1;
            continue;
        }
        let quote_start = child.extent.start;
        let mut children = std::mem::take(&mut child.children);
        let paragraph = &mut children[0];
        paragraph.extent = Extent {
            start: quote_start,
            end: paragraph.extent.end,
        };
        let first = &mut paragraph.children[0];
        first.extent = Extent {
            start: quote_start,
            end: first.extent.end,
        };
        if let Some(text) = first.as_text_mut() {
            let mut whole = Text::of(">");
            append_text(&mut whole, text);
            *text = whole;
        }
        // What the quote held is read again where it now stands.
        parent.children.splice(index..=index, children);
    }
}

fn is_reddit_spoiler_quote(quote: &Node) -> bool {
    let Some(paragraph) = quote.children.first() else {
        return false;
    };
    if !matches!(paragraph.kind, Kind::Paragraph) {
        return false;
    }
    let starts = paragraph
        .children
        .first()
        .and_then(Node::as_text)
        .is_some_and(|text| markers_of(text).starts_with('!'));
    starts
        && paragraph
            .children
            .iter()
            .filter_map(Node::as_text)
            .any(|text| markers_of(text).contains("!<"))
}

/// Wraps the spoilers among the children of every node but a spoiler, each before what it
/// holds, so a spoiler's descendants are read too.
fn wrap_all(node: &mut Node) {
    if !matches!(node.kind, Kind::Spoiler) {
        wrap_spoilers(node);
    }
    for child in &mut node.children {
        wrap_all(child);
    }
}

/// Replaces each marked run among `parent`'s children with a spoiler node, left to right.
fn wrap_spoilers(parent: &mut Node) {
    let children = &mut parent.children;
    let mut unclosed = [false; MARKERS.len()];
    let mut i = 0;
    while i < children.len() {
        if children[i].as_text().is_none() {
            i += 1;
            continue;
        }
        let Some(found) = find_spoiler(children, i, &mut unclosed) else {
            i += 1;
            continue;
        };
        let Found {
            start,
            open_at,
            end,
            close_at,
            marker,
        } = found;
        let (Some(first), Some(last)) = (children[start].as_text(), children[end].as_text()) else {
            unreachable!("a spoiler opens and closes in text");
        };
        let before = slice_text(first, 0, open_at);
        let after = slice_text(last, close_at + marker.close.len(), last.value.len());
        let mut inner = Vec::new();
        if start == end {
            inner.push(slice_text(first, open_at + marker.open.len(), close_at));
        } else {
            let head = slice_text(first, open_at + marker.open.len(), first.value.len());
            let tail = slice_text(last, 0, close_at);
            if !is_empty(&head) {
                inner.push(head);
            }
            inner.extend(children.drain(start + 1..end));
            if !is_empty(&tail) {
                inner.push(tail);
            }
        }
        // The drained middle leaves the last text right after the first.
        let end = if start == end { start } else { start + 1 };
        let starts_at = children[start].extent.start;
        let ends_at = children[end].extent.end;
        let (has_before, has_after) = (!is_empty(&before), !is_empty(&after));
        let spoiler = Node::new(
            Kind::Spoiler,
            Extent {
                start: if has_before { None } else { starts_at },
                end: if has_after { None } else { ends_at },
            },
            inner,
        );
        let mut replacement = Vec::with_capacity(3);
        if has_before {
            let mut before = before;
            before.extent = Extent {
                start: starts_at,
                end: None,
            };
            replacement.push(before);
        }
        replacement.push(spoiler);
        if has_after {
            let mut after = after;
            after.extent = Extent {
                start: None,
                end: ends_at,
            };
            replacement.push(after);
        }
        let count = replacement.len();
        children.splice(start..=end, replacement);
        // What follows the spoiler is read next, for another opener.
        i = start + count - usize::from(has_after);
    }
}

fn is_empty(node: &Node) -> bool {
    node.as_text().is_some_and(|text| text.value.is_empty())
}

struct Found {
    start: usize,
    open_at: usize,
    end: usize,
    close_at: usize,
    marker: Marker,
}

/// The first place `marker` opens something in a run of text (`opening`), read as `markers`
/// for where the markers are and as `value` for what stands between them: where it opens and
/// where it closes, the close `None` when nothing in the run closes it, or `None` when it opens
/// nothing there. Offsets are bytes; the two strings are the same length.
///
/// Openers are tried from left to right, each closing at the nearest closer after it:
///
/// - Something between the two that is not blank is a spoiler.
/// - Only blank text between them (`|| ||`) is none, and both markers are text: the search
///   goes on after the closer.
/// - Nothing between them (`||||`) is none, and the first marker is text: the second is tried
///   as an opener.
/// - No closer after it leaves it open, as it leaves every later opener of the run, so that is
///   the answer: it may close in a later run of the same parent.
///
/// Every step ends at least a marker's length further on, so a run is read once.
pub fn opening(markers: &str, value: &str, marker: Marker) -> Option<(usize, Option<usize>)> {
    let mut from = 0;
    loop {
        let open_at = from + markers[from..].find(marker.open)?;
        let inside = open_at + marker.open.len();
        let Some(close_at) = markers[inside..].find(marker.close).map(|at| inside + at) else {
            return Some((open_at, None));
        };
        if close_at == inside {
            from = inside;
        } else if !js::trim(&value[inside..close_at]).is_empty() {
            return Some((open_at, Some(close_at)));
        } else {
            from = close_at + marker.close.len();
        }
    }
}

/// The first spoiler whose opening marker is in the text node at `start`: each spelling's first
/// opening ([`opening`]), closed in that node or else in the next text sibling holding its
/// closer, whatever stands between. Of the two spellings the one that opens first wins.
///
/// `unclosed` keeps, between calls from left to right, which spellings have no closer in any
/// later text, so that many openers with none cost one search of the siblings and not one each.
fn find_spoiler(
    children: &[Node],
    start: usize,
    unclosed: &mut [bool; MARKERS.len()],
) -> Option<Found> {
    let text = children[start].as_text()?;
    let markers = markers_of(text);
    let mut best: Option<Found> = None;
    for (marker, unclosed) in MARKERS.into_iter().zip(unclosed) {
        let Some((open_at, close_at)) = opening(markers, &text.value, marker) else {
            continue;
        };
        if best.as_ref().is_some_and(|best| open_at >= best.open_at) {
            continue;
        }
        if let Some(close_at) = close_at {
            best = Some(Found {
                start,
                open_at,
                end: start,
                close_at,
                marker,
            });
            continue;
        }
        if *unclosed {
            continue;
        }
        let closed = children
            .iter()
            .enumerate()
            .skip(start + 1)
            .find_map(|(end, sibling)| {
                let at = markers_of(sibling.as_text()?).find(marker.close)?;
                Some((end, at))
            });
        if let Some((end, close_at)) = closed {
            best = Some(Found {
                start,
                open_at,
                end,
                close_at,
                marker,
            });
        } else {
            *unclosed = true;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIPES: Marker = MARKERS[0];
    const REDDIT: Marker = MARKERS[1];

    fn open(text: &str, marker: Marker) -> Option<(usize, Option<usize>)> {
        opening(text, text, marker)
    }

    #[test]
    fn passes_by_markers_that_hold_nothing_or_only_blank_text() {
        assert_eq!(open("||||a||", PIPES), Some((2, Some(5))));
        assert_eq!(open("|| || ||a||", PIPES), Some((6, Some(9))));
        assert_eq!(open("|| || ||a", PIPES), Some((6, None)));
        assert_eq!(open("|| |||| ||", PIPES), None);
        assert_eq!(open(">!!<>! !<>!a!<", REDDIT), Some((9, Some(12))));
    }

    #[test]
    fn reads_a_long_run_of_markers_once() {
        for run in [
            "|".repeat(4_000_001),
            "|| ".repeat(1_000_000),
            "||\t".repeat(1_000_000),
        ] {
            let text = format!("{run}||a||");
            let closed = open(&text, PIPES).and_then(|(_, close_at)| close_at);
            assert_eq!(closed, Some(text.len() - 2));
        }
        assert_eq!(open(&">!!<".repeat(1_000_000), REDDIT), None);
    }
}
