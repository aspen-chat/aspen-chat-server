//! Aspen fork: where the parts of links, images, and definitions, and code spans, were written,
//! which a syntax tree does not say (`forks/README.md`).

use crate::event::{Event, Kind, Name};
use alloc::vec::Vec;

/// What a [`WrittenPart`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrittenPartKind {
    /// What is between the brackets that name a link or an image, or a definition's label.
    Label,
    /// A resource's or a definition's destination, without the angle brackets it may be in.
    Destination,
    /// A resource's or a definition's title, without its quotes or parentheses.
    Title,
    /// What is between the second brackets of a full reference (`[a][b]`).
    Reference,
    /// A code span, with its backticks.
    CodeText,
}

/// A part of a link, an image, or a definition, or a code span, as byte offsets into the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrittenPart {
    /// What it is.
    pub kind: WrittenPartKind,
    /// Where it starts.
    pub start: usize,
    /// Where it ends.
    pub end: usize,
}

fn kind_of(name: &Name) -> Option<WrittenPartKind> {
    match name {
        Name::LabelText | Name::DefinitionLabelString => Some(WrittenPartKind::Label),
        Name::ResourceDestinationString | Name::DefinitionDestinationString => {
            Some(WrittenPartKind::Destination)
        }
        Name::ResourceTitleString | Name::DefinitionTitleString => Some(WrittenPartKind::Title),
        Name::ReferenceString => Some(WrittenPartKind::Reference),
        Name::CodeText => Some(WrittenPartKind::CodeText),
        _ => None,
    }
}

/// The parts `events` hold, by where they start, one that holds another before it.
pub fn written_parts(events: &[Event]) -> Vec<WrittenPart> {
    let mut parts: Vec<WrittenPart> = Vec::new();
    // The parts entered and not yet left, by where they are in `parts`.
    let mut open: Vec<usize> = Vec::new();
    for event in events {
        let Some(kind) = kind_of(&event.name) else {
            continue;
        };
        match event.kind {
            Kind::Enter => {
                open.push(parts.len());
                parts.push(WrittenPart {
                    kind,
                    start: event.point.index,
                    end: event.point.index,
                });
            }
            Kind::Exit => {
                if let Some(index) = open.pop() {
                    debug_assert_eq!(parts[index].kind, kind, "expected parts to nest");
                    parts[index].end = event.point.index;
                }
            }
        }
    }
    parts
}
