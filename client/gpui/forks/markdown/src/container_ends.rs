//! Aspen fork: where lists, quotes, and footnote definitions end, and which lists and items are spread,
//! as micromark’s `subtokenize` and `mdast-util-from-markdown`’s `prepareList` say.
//!
//! A container goes on over empty lines, so it is still open when the lines after its last text are read.
//! Those lines are not in it: an empty line counts as within an item only with more of the item after it.

use crate::event::{Event, Kind, Name, Point};
use alloc::vec::Vec;

/// Which of a list’s lines are apart, and where its items end.
#[derive(Debug)]
pub struct ListShape {
    /// Whether an empty line is between two of the items.
    pub spread: bool,
    /// The items, in order.
    pub items: Vec<ItemShape>,
}

/// An item of a list.
#[derive(Debug)]
pub struct ItemShape {
    /// Whether an empty line is within the item.
    pub spread: bool,
    /// The end of the item’s last line that is not empty.
    pub end: Point,
}

/// End each container before the line endings that follow its last text.
///
/// The first of those then ends the line of that text, though that line held no more than the
/// container’s mark; the others are of empty lines.
pub fn end_before_empty_lines(events: &mut [Event]) {
    let mut index = 0;

    while index < events.len() {
        // Containers that end together move together.
        let exits = events[index..]
            .iter()
            .take_while(|event| event.kind == Kind::Exit && is_container(&event.name))
            .count();

        // An item alone ends where the next one starts, which `list_shape` looks behind.
        if events[index..index + exits]
            .iter()
            .all(|event| event.name == Name::ListItem)
        {
            index += exits.max(1);
            continue;
        }

        let first = match first_line_ending(events, index, |name| *name == Name::SpaceOrTab) {
            Some((first, _)) => {
                let point = events[first].point.clone();
                events[first..index + exits].rotate_right(exits);
                for event in &mut events[first..first + exits] {
                    event.point = point.clone();
                }
                first
            }
            None => index,
        };

        let endings = events[first + exits..]
            .iter_mut()
            .take_while(|event| {
                matches!(
                    event.name,
                    Name::LineEnding | Name::BlankLineEnding | Name::SpaceOrTab
                )
            })
            .filter(|event| event.name != Name::SpaceOrTab);
        for (at, event) in endings.enumerate() {
            // Each is an enter and an exit.
            event.name = if at < 2 {
                Name::LineEnding
            } else {
                Name::BlankLineEnding
            };
        }

        index += exits;
    }
}

/// What the list that starts at `start` is shaped like, after [`end_before_empty_lines`].
pub fn list_shape(events: &[Event], start: usize) -> ListShape {
    let mut shape = ListShape {
        spread: false,
        items: Vec::new(),
    };
    // The lists and quotes open in this one.
    let mut open = 0;
    let mut in_item = false;
    let mut at_marker = false;
    let mut first_empty_line = None;

    for (index, event) in events.iter().enumerate().skip(start + 1) {
        let enters = event.kind == Kind::Enter;
        let mut ends_list = false;

        match event.name {
            Name::ListOrdered | Name::ListUnordered | Name::BlockQuote => {
                at_marker = false;
                if enters {
                    open += 1;
                } else if open > 0 {
                    open -= 1;
                } else {
                    ends_list = true;
                }
            }
            Name::BlankLineEnding => {
                if enters && in_item && !at_marker && open == 0 && first_empty_line.is_none() {
                    first_empty_line = Some(index);
                }
                at_marker = false;
            }
            Name::ListItem
            | Name::ListItemPrefix
            | Name::ListItemValue
            | Name::ListItemMarker
            | Name::SpaceOrTab => {}
            _ => at_marker = false,
        }

        let starts_item = open == 0 && enters && event.name == Name::ListItemPrefix;

        if (starts_item || ends_list) && in_item {
            let ending = first_line_ending(events, index, |name| {
                matches!(
                    name,
                    Name::SpaceOrTab
                        | Name::BlockQuotePrefix
                        | Name::BlockQuoteMarker
                        | Name::ListItem
                )
            });
            let first = ending.map(|(first, _)| first);

            shape.spread |= ending.is_some_and(|(_, lines)| lines > 1);
            shape.items.push(ItemShape {
                spread: first_empty_line
                    .is_some_and(|line| first.map_or(true, |first| line < first)),
                end: events[first.unwrap_or(index)].point.clone(),
            });
        }

        if ends_list {
            break;
        }

        if starts_item {
            in_item = true;
            at_marker = true;
            first_empty_line = None;
        }
    }

    shape
}

/// The first of the line endings right before `index`, past what `skips` says may be between them, and
/// how many they are.
fn first_line_ending(
    events: &[Event],
    index: usize,
    skips: impl Fn(&Name) -> bool,
) -> Option<(usize, usize)> {
    let mut found = None;

    for (at, event) in events[..index].iter().enumerate().rev() {
        if matches!(event.name, Name::LineEnding | Name::BlankLineEnding) {
            if event.kind == Kind::Enter {
                found = Some((at, found.map_or(1, |(_, lines)| lines + 1)));
            }
        } else if !skips(&event.name) {
            break;
        }
    }

    found
}

fn is_container(name: &Name) -> bool {
    matches!(
        name,
        Name::BlockQuote
            | Name::GfmFootnoteDefinition
            | Name::ListItem
            | Name::ListOrdered
            | Name::ListUnordered
    )
}
