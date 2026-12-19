//! Attention (emphasis, strong, optionally GFM strikethrough) occurs in the
//! [text][] content type.
//!
//! ## Grammar
//!
//! Attention sequences form with the following BNF
//! (<small>see [construct][crate::construct] for character groups</small>):
//!
//! ```bnf
//! attention_sequence ::= 1*'*' | 1*'_'
//! gfm_attention_sequence ::= 1*'~'
//! ```
//!
//! Sequences are matched together to form attention based on which character
//! they contain, how long they are, and what character occurs before and after
//! each sequence.
//! Otherwise they are turned into data.
//!
//! ## HTML
//!
//! When asterisk/underscore sequences match, and two markers can be “taken”
//! from them, they together relate to the `<strong>` element in HTML.
//! When one marker can be taken, they relate to the `<em>` element.
//! See [*§ 4.5.2 The `em` element*][html-em] and
//! [*§ 4.5.3 The `strong` element*][html-strong] in the HTML spec for more
//! info.
//!
//! When tilde sequences match, they together relate to the `<del>` element in
//! HTML.
//! See [*§ 4.7.2 The `del` element*][html-del] in the HTML spec for more info.
//!
//! ## Recommendation
//!
//! It is recommended to use asterisks for emphasis/strong attention when
//! writing markdown.
//!
//! There are some small differences in whether sequences can open and/or close
//! based on whether they are formed with asterisks or underscores.
//! Because underscores also frequently occur in natural language inside words,
//! while asterisks typically never do, `CommonMark` prohibits underscore
//! sequences from opening or closing when *inside* a word.
//!
//! Because asterisks can be used to form the most markdown constructs, using
//! them has the added benefit of making it easier to gloss over markdown: you
//! can look for asterisks to find syntax while not worrying about other
//! characters.
//!
//! For strikethrough attention, it is recommended to use two markers.
//! While `github.com` allows single tildes too, it technically prohibits it in
//! their spec.
//!
//! ## Tokens
//!
//! * [`Emphasis`][Name::Emphasis]
//! * [`EmphasisSequence`][Name::EmphasisSequence]
//! * [`EmphasisText`][Name::EmphasisText]
//! * [`GfmStrikethrough`][Name::GfmStrikethrough]
//! * [`GfmStrikethroughSequence`][Name::GfmStrikethroughSequence]
//! * [`GfmStrikethroughText`][Name::GfmStrikethroughText]
//! * [`Strong`][Name::Strong]
//! * [`StrongSequence`][Name::StrongSequence]
//! * [`StrongText`][Name::StrongText]
//!
//! > 👉 **Note**: while parsing, [`AttentionSequence`][Name::AttentionSequence]
//! > is used, which is later compiled away.
//!
//! ## References
//!
//! * [`attention.js` in `micromark`](https://github.com/micromark/micromark/blob/main/packages/micromark-core-commonmark/dev/lib/attention.js)
//! * [`micromark-extension-gfm-strikethrough`](https://github.com/micromark/micromark-extension-gfm-strikethrough)
//! * [*§ 6.2 Emphasis and strong emphasis* in `CommonMark`](https://spec.commonmark.org/0.31/#emphasis-and-strong-emphasis)
//! * [*§ 6.5 Strikethrough (extension)* in `GFM`](https://github.github.com/gfm/#strikethrough-extension-)
//!
//! [text]: crate::construct::text
//! [html-em]: https://html.spec.whatwg.org/multipage/text-level-semantics.html#the-em-element
//! [html-strong]: https://html.spec.whatwg.org/multipage/text-level-semantics.html#the-strong-element
//! [html-del]: https://html.spec.whatwg.org/multipage/edits.html#the-del-element

use crate::event::{Event, Kind, Name, Point};
use crate::resolve::Name as ResolveName;
use crate::state::{Name as StateName, State};
use crate::subtokenize::Subresult;
use crate::tokenizer::Tokenizer;
use crate::util::char::{
    after_index as char_after_index, before_index as char_before_index, classify_opt,
    Kind as CharacterKind,
};
use alloc::{collections::BTreeMap, vec, vec::Vec};

/// Attentention sequence that we can take markers from.
#[derive(Debug)]
struct Sequence {
    /// Marker as a byte (`u8`) used in this sequence.
    marker: u8,
    /// We track whether sequences are in balanced events, and where those
    /// events start, so that one attention doesn’t start in say, one link, and
    /// end in another.
    ///
    /// Aspen fork: where the innermost starts, which the others follow from.
    group: Option<usize>,
    /// The index into events where this sequence’s `Enter` currently resides.
    index: usize,
    /// The (shifted) point where this sequence starts.
    start_point: Point,
    /// The (shifted) point where this sequence end.
    end_point: Point,
    /// The number of markers we can still use.
    size: usize,
    /// Whether this sequence can open attention.
    open: bool,
    /// Whether this sequence can close attention.
    close: bool,
}

/// At start of attention.
///
/// ```markdown
/// > | **
///     ^
/// ```
pub fn start(tokenizer: &mut Tokenizer) -> State {
    // Emphasis/strong:
    if (tokenizer.parse_state.options.constructs.attention
        && matches!(tokenizer.current, Some(b'*' | b'_')))
        // GFM strikethrough:
        || (tokenizer.parse_state.options.constructs.gfm_strikethrough && tokenizer.current == Some(b'~'))
    {
        tokenizer.tokenize_state.marker = tokenizer.current.unwrap();
        tokenizer.enter(Name::AttentionSequence);
        State::Retry(StateName::AttentionInside)
    } else {
        State::Nok
    }
}

/// In sequence.
///
/// ```markdown
/// > | **
///     ^^
/// ```
pub fn inside(tokenizer: &mut Tokenizer) -> State {
    if tokenizer.current == Some(tokenizer.tokenize_state.marker) {
        tokenizer.consume();
        State::Next(StateName::AttentionInside)
    } else {
        tokenizer.exit(Name::AttentionSequence);
        tokenizer.register_resolver(ResolveName::Attention);
        tokenizer.tokenize_state.marker = 0;
        State::Ok
    }
}

/// Aspen fork: the sequences of one balanced group that may still open attention, in order, and for
/// each kind of closer, how many of them from the first are known to open nothing for it.
///
/// A closer walks back over them from the last. What it walks over is either between it and its
/// opener, and so never opens anything again, or is remembered as opening nothing for its kind, so
/// no sequence is walked over more than once for each kind.
#[derive(Default)]
struct Openers {
    sequences: Vec<usize>,
    passed: [usize; CLOSER_KINDS],
}

/// How many kinds of closer [`closer_kind`] tells apart.
const CLOSER_KINDS: usize = 18;

/// Aspen fork: what of a closer decides which sequences it matches: its marker, whether it can open
/// too, and its size, which for `~` is that of its opener, and for `*` and `_` matters by what is
/// left of it divided by three. None where no sequence matches it.
fn closer_kind(closer: &Sequence, single_tilde: bool) -> Option<usize> {
    let (marker, size) = match closer.marker {
        // For GFM strikethrough:
        // * both sequences must have the same size
        // * more than 2 markers don’t work
        // * one marker is prohibited by the spec, but supported by GH
        b'~' if closer.size > 2 || (closer.size == 1 && !single_tilde) => return None,
        b'~' => (0, closer.size),
        b'*' => (1, closer.size % 3),
        _ => (2, closer.size % 3),
    };
    Some(marker * 6 + usize::from(closer.open) * 3 + size)
}

/// Aspen fork: whether the sequence `opener` opens what `closer` closes, both in one group.
fn matches(opener: &Sequence, closer: &Sequence) -> bool {
    if opener.marker != closer.marker {
        return false;
    }
    if closer.marker == b'~' && opener.size != closer.size {
        return false;
    }
    // If the opening can close or the closing can open, and the close size *is not* a multiple of
    // three, but the sum of the opening and closing size *is* multiple of three, then **don’t**
    // match.
    !((opener.close || closer.open) && closer.size % 3 != 0 && (opener.size + closer.size) % 3 == 0)
}

/// Resolve sequences.
///
/// Aspen fork: in time that grows with the number of sequences, where upstream walks back over
/// every sequence for each closer.
pub fn resolve(tokenizer: &mut Tokenizer) -> Option<Subresult> {
    // Find all sequences, gather info about them.
    let mut sequences = get_sequences(tokenizer);
    let single_tilde = tokenizer.parse_state.options.gfm_strikethrough_single_tilde;
    let mut groups: BTreeMap<Option<usize>, Openers> = BTreeMap::new();

    // Now walk through them and match them.
    for close in 0..sequences.len() {
        let openers = groups.entry(sequences[close].group).or_default();

        // A sequence might close several.
        while sequences[close].close && sequences[close].size > 0 {
            let Some(kind) = closer_kind(&sequences[close], single_tilde) else {
                break;
            };
            let passed = openers.passed[kind];

            // Now walk back to find an opener.
            let found = openers.sequences[passed..]
                .iter()
                .rposition(|open| matches(&sequences[*open], &sequences[close]))
                .map(|at| at + passed);

            let Some(at) = found else {
                openers.passed[kind] = openers.sequences.len();
                break;
            };

            // We found a match!
            let open = openers.sequences[at];
            match_sequences(tokenizer, &mut sequences, open, close);

            // We’re *on* a closing sequence, with a matching opening
            // sequence.
            // Now we make sure that we can’t have misnested attention:
            //
            // ```html
            // <em>a <strong>b</em> c</strong>
            // ```
            //
            // Do that by forgetting everything between it, which can no longer
            // open anything.
            openers
                .sequences
                .truncate(at + usize::from(sequences[open].size > 0));

            // What is left of the opener is of another size, which may match what it did not.
            for passed in &mut openers.passed {
                *passed = (*passed).min(at);
            }
        }

        if sequences[close].open && sequences[close].size > 0 {
            openers.sequences.push(close);
        }
    }

    // Mark remaining sequences as data.
    for sequence in &sequences {
        if sequence.size > 0 {
            tokenizer.events[sequence.index].name = Name::Data;
            tokenizer.events[sequence.index + 1].name = Name::Data;
        }
    }

    tokenizer.map.consume(&mut tokenizer.events);
    None
}

/// Get sequences.
fn get_sequences(tokenizer: &mut Tokenizer) -> Vec<Sequence> {
    let mut index = 0;
    let mut stack = vec![];
    let mut sequences = vec![];

    while index < tokenizer.events.len() {
        let enter = &tokenizer.events[index];

        if enter.name == Name::AttentionSequence {
            if enter.kind == Kind::Enter {
                let end = index + 1;
                let exit = &tokenizer.events[end];

                let marker = tokenizer.parse_state.bytes[enter.point.index];
                // Aspen fork: what is before a line’s first character is the line ending or the
                // text’s start, not the mark of a container that the line is in (`>` in `>**`).
                let starts_line =
                    index == 0 || tokenizer.events[index - 1].name == Name::LineEnding;
                let before_char = if starts_line {
                    Some('\n')
                } else {
                    char_before_index(tokenizer.parse_state.bytes, enter.point.index)
                };
                let before = classify_opt(before_char);
                let after_char = char_after_index(tokenizer.parse_state.bytes, exit.point.index);
                let after = classify_opt(after_char);
                let open = after == CharacterKind::Other
                    || (after == CharacterKind::Punctuation && before != CharacterKind::Other)
                    // For regular attention markers (not strikethrough),
                    // strikethrough markers can be used around them.
                    // Aspen fork: `*` and `_` beside each other flank as
                    // CommonMark says, as in micromark-core-commonmark 2.0.4,
                    // rather than each opening and closing beside the other.
                    || (marker != b'~' && tokenizer.parse_state.options.constructs.gfm_strikethrough && matches!(after_char, Some('~')));
                let close = before == CharacterKind::Other
                    || (before == CharacterKind::Punctuation && after != CharacterKind::Other)
                    // Aspen fork: as for `open`.
                    || (marker != b'~'
                        && tokenizer.parse_state.options.constructs.gfm_strikethrough
                        && matches!(before_char, Some('~')));

                sequences.push(Sequence {
                    index,
                    group: stack.last().copied(),
                    start_point: enter.point.clone(),
                    end_point: exit.point.clone(),
                    size: exit.point.index - enter.point.index,
                    open: if marker == b'_' {
                        open && (before != CharacterKind::Other || !close)
                    } else {
                        open
                    },
                    close: if marker == b'_' {
                        close && (after != CharacterKind::Other || !open)
                    } else {
                        close
                    },
                    marker,
                });
            }
        } else if enter.kind == Kind::Enter {
            stack.push(index);
        } else {
            stack.pop();
        }

        index += 1;
    }

    sequences
}

/// Match two sequences.
#[allow(clippy::too_many_lines)]
fn match_sequences(
    tokenizer: &mut Tokenizer,
    sequences: &mut [Sequence],
    open: usize,
    close: usize,
) {
    // Number of markers to use from the sequence.
    let take = if sequences[open].size > 1 && sequences[close].size > 1 {
        2
    } else {
        1
    };

    let (group_name, seq_name, text_name) = if sequences[open].marker == b'~' {
        (
            Name::GfmStrikethrough,
            Name::GfmStrikethroughSequence,
            Name::GfmStrikethroughText,
        )
    } else if take == 1 {
        (Name::Emphasis, Name::EmphasisSequence, Name::EmphasisText)
    } else {
        (Name::Strong, Name::StrongSequence, Name::StrongText)
    };
    let open_index = sequences[open].index;
    let close_index = sequences[close].index;
    let open_exit = sequences[open].end_point.clone();
    let close_enter = sequences[close].start_point.clone();

    // No need to worry about `VS`, because sequences are only actual characters.
    sequences[open].size -= take;
    sequences[close].size -= take;
    sequences[open].end_point.column -= take;
    sequences[open].end_point.index -= take;
    sequences[close].start_point.column += take;
    sequences[close].start_point.index += take;

    // Opening.
    tokenizer.map.add_before(
        // Add after the current sequence (it might remain).
        open_index + 2,
        0,
        vec![
            Event {
                kind: Kind::Enter,
                name: group_name.clone(),
                point: sequences[open].end_point.clone(),
                link: None,
            },
            Event {
                kind: Kind::Enter,
                name: seq_name.clone(),
                point: sequences[open].end_point.clone(),
                link: None,
            },
            Event {
                kind: Kind::Exit,
                name: seq_name.clone(),
                point: open_exit.clone(),
                link: None,
            },
            Event {
                kind: Kind::Enter,
                name: text_name.clone(),
                point: open_exit,
                link: None,
            },
        ],
    );
    // Closing.
    tokenizer.map.add(
        close_index,
        0,
        vec![
            Event {
                kind: Kind::Exit,
                name: text_name,
                point: close_enter.clone(),
                link: None,
            },
            Event {
                kind: Kind::Enter,
                name: seq_name.clone(),
                point: close_enter,
                link: None,
            },
            Event {
                kind: Kind::Exit,
                name: seq_name,
                point: sequences[close].start_point.clone(),
                link: None,
            },
            Event {
                kind: Kind::Exit,
                name: group_name,
                point: sequences[close].start_point.clone(),
                link: None,
            },
        ],
    );

    // Remove closing sequence if fully used.
    if sequences[close].size == 0 {
        tokenizer.map.add(close_index, 2, vec![]);
    } else {
        // Shift remaining closing sequence forward.
        // Do it here because a sequence can open and close different
        // other sequences, and the remainder can be on any side or
        // somewhere in the middle.
        tokenizer.events[close_index].point = sequences[close].start_point.clone();
    }

    if sequences[open].size == 0 {
        tokenizer.map.add(open_index, 2, vec![]);
    } else {
        tokenizer.events[open_index + 1].point = sequences[open].end_point.clone();
    }
}
