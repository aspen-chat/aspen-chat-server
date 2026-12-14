//! The text-edit arithmetic of the IME bridge, free of Android and GPUI types so it is tested on
//! the host.
//!
//! `GameTextInput` hands over the whole document after every edit, while GPUI's input handler
//! wants edits ("replace this range with that text") and marks. [`plan`] turns the difference
//! between the last state both sides agreed on and the new IME state into those edits. Every
//! offset is a UTF-16 code unit offset, which is what both `GameTextInput` (Java string indices)
//! and GPUI use.

use std::ops::Range;

/// One document state: its text, selection and composition (marked text), in UTF-16 offsets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ImeState {
    pub(crate) text: String,
    pub(crate) selection: Range<usize>,
    /// The selection's head is before its tail.
    pub(crate) reversed: bool,
    pub(crate) compose: Option<Range<usize>>,
}

impl ImeState {
    pub(crate) fn len_utf16(&self) -> usize {
        self.text.encode_utf16().count()
    }

    /// Aspen fork: whether `other` has this state's length, selection and composition, whatever
    /// its text. A field that shows its text masked (a password's bullets) reports the IME's edit
    /// in that shape: the edit took, though the text the field reports is not the IME's.
    pub(crate) fn same_shape(&self, other: &Self) -> bool {
        self.len_utf16() == other.len_utf16()
            && self.selection == other.selection
            && self.reversed == other.reversed
            && self.compose == other.compose
    }

    /// Clamps the offsets into the text and drops an empty or inverted composition.
    pub(crate) fn normalized(mut self) -> Self {
        let len = self.len_utf16();
        self.selection = clamp(&self.selection, len);
        self.compose = self
            .compose
            .as_ref()
            .map(|range| clamp(range, len))
            .filter(|range| range.start < range.end);
        self
    }
}

fn clamp(range: &Range<usize>, len: usize) -> Range<usize> {
    range.start.min(len)..range.end.min(len)
}

/// The part of the text that changed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TextEdit {
    /// The replaced range of the old text.
    pub(crate) range: Range<usize>,
    /// What it is replaced with.
    pub(crate) text: String,
}

/// What to tell the input handler so it ends up in the IME's state.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Replace this text first (unmarks the handler's composition).
    pub(crate) edit: Option<TextEdit>,
    /// Then mark this range, whose text is `compose_text`, with the selection inside it.
    pub(crate) mark: Option<Mark>,
    /// Or, with no new composition but an old one, drop the old mark.
    pub(crate) unmark: bool,
    /// Finally move the selection here, unless the handler is already there.
    pub(crate) selection: Range<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
    /// The selection relative to the marked text, when it lies within.
    pub(crate) selection: Option<Range<usize>>,
}

/// Plans the handler calls that take `old` to `new`.
pub(crate) fn plan(old: &ImeState, new: &ImeState) -> Plan {
    let mark = new.compose.as_ref().map(|range| {
        let selection = (range.start <= new.selection.start && new.selection.end <= range.end)
            .then(|| new.selection.start - range.start..new.selection.end - range.start);
        Mark {
            range: range.clone(),
            text: slice_utf16(&new.text, range),
            selection,
        }
    });
    Plan {
        edit: diff(&old.text, &new.text),
        unmark: mark.is_none() && old.compose.is_some(),
        mark,
        selection: new.selection.clone(),
    }
}

/// The smallest single replacement that turns `old` into `new`, `None` when they are equal.
/// The replaced range never splits a surrogate pair.
pub(crate) fn diff(old: &str, new: &str) -> Option<TextEdit> {
    if old == new {
        return None;
    }
    let old: Vec<u16> = old.encode_utf16().collect();
    let new: Vec<u16> = new.encode_utf16().collect();
    let mut prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    // A shared high surrogate with different low halves is not a shared character.
    if prefix > 0 && is_high_surrogate(old[prefix - 1]) {
        prefix -= 1;
    }
    let max_suffix = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    if suffix > 0 && is_low_surrogate(old[old.len() - suffix]) {
        suffix -= 1;
    }
    Some(TextEdit {
        range: prefix..old.len() - suffix,
        text: String::from_utf16_lossy(&new[prefix..new.len() - suffix]),
    })
}

/// The text in a UTF-16 range, empty when the range is outside the text.
pub(crate) fn slice_utf16(text: &str, range: &Range<usize>) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = range.end.min(units.len());
    let start = range.start.min(end);
    String::from_utf16_lossy(&units[start..end])
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..0xDC00).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..0xE000).contains(&unit)
}
