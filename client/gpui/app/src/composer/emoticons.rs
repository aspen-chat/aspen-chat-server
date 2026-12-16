//! Turning emoticons typed in the message box into emoji (`emoticons.ts`, `useEmoticons`), around
//! what was picked in the text: where an emoticon stands, and whether Markdown reads it as code,
//! is `aspen_client_markup::emoticons`'. An emoticon becomes its emoji as the space, line's end,
//! or punctuation after it is typed, and one that ends the message as it is sent. Backspace
//! pressed next puts it back as it was typed, deleting nothing, and that one stays as typed for
//! as long as it stands in the box. `spec/emoticon_vectors.json` holds this to the TypeScript
//! client.

use aspen_client_core::composer::picks::{PickedText, Stretch, retype, retype_spans, splice};
use aspen_client_markup::emoticons::{emoticon_ending_at, emoticons_in, ends_emoticon, in_code};

/// An emoticon turned into its emoji as it was typed, and what Backspace puts back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    pub held: PickedText,
    /// Where the caret stands after the emoji and what was typed after it.
    pub caret: usize,
    /// The text as typed, before the emoticon became its emoji.
    pub typed: PickedText,
    pub typed_caret: usize,
    /// The emoticon, in `typed`.
    pub emoticon: Stretch,
    /// The emoji, in `held`.
    pub emoji: Stretch,
}

/// Whether the emoticon at `at` may become its emoji in `held`: not kept as typed, picked, or
/// code.
fn convertible(held: &PickedText, at: Stretch, kept: &[Stretch]) -> bool {
    !kept.contains(&at)
        && !held
            .picks
            .iter()
            .any(|pick| pick.start < at.end && pick.end > at.start)
        && !in_code(&held.text, at.start, at.end)
}

/// The conversion an edit makes, when it typed one character that ends an emoticon (a space, a
/// line's end, punctuation) just after one (`convertTyped`): `typed` is the box's text after the
/// edit, `was` its text before, and `caret` where the caret stands after it. Pastes, deletions,
/// and characters typed anywhere else convert nothing; neither does an emoticon among `kept`,
/// which Backspace put back as it was typed. A character is one UTF-16 code unit, as the
/// TypeScript client counts one typed.
pub fn convert_typed(
    typed: &PickedText,
    was: &str,
    caret: usize,
    kept: &[Stretch],
) -> Option<Conversion> {
    let text = &typed.text;
    let character = text.get(..caret)?.chars().next_back()?;
    let before = caret - character.len_utf8();
    if character.len_utf16() != 1
        || !ends_emoticon(Some(character))
        || text.len() != was.len() + character.len_utf8()
        || was.get(..before) != Some(&text[..before])
        || was.get(before..) != Some(&text[caret..])
    {
        return None;
    }
    let found = emoticon_ending_at(text, before)?;
    let emoticon = Stretch {
        start: found.start,
        end: found.end,
    };
    if !convertible(typed, emoticon, kept) {
        return None;
    }
    Some(Conversion {
        held: splice(typed, found.start, found.end, found.emoji, None, ""),
        caret: caret - (found.end - found.start) + found.emoji.len(),
        typed: typed.clone(),
        typed_caret: caret,
        emoticon,
        emoji: Stretch {
            start: found.start,
            end: found.start + found.emoji.len(),
        },
    })
}

/// `held` as it is sent (`convertLast`): an emoticon that ends it, with nothing typed after it to
/// turn it into its emoji, becomes one now, unless it is among `kept`.
pub fn convert_last(held: &PickedText, kept: &[Stretch]) -> PickedText {
    let end = held
        .text
        .trim_end_matches(aspen_client_markup::js::is_whitespace)
        .len();
    match emoticon_ending_at(&held.text, end) {
        Some(found)
            if convertible(
                held,
                Stretch {
                    start: found.start,
                    end: found.end,
                },
                kept,
            ) =>
        {
            splice(held, found.start, found.end, found.emoji, None, "")
        }
        Some(_) | None => held.clone(),
    }
}

/// The emoticons of a text kept as typed, with the text they were found in.
#[derive(Debug, Clone, Default)]
struct Declined {
    text: String,
    spans: Vec<Stretch>,
}

impl Declined {
    /// The spans carried to `text`, as an edit made elsewhere (a completion) left it.
    fn spans_in(&self, text: &str) -> Vec<Stretch> {
        if self.text == text {
            self.spans.clone()
        } else {
            retype_spans(&self.text, &self.spans, text, None)
        }
    }
}

/// What the box remembers of emoticons as it is written in: those put back as typed, which stay
/// so, and the conversion just made, which Backspace takes back until anything else happens.
#[derive(Debug, Default)]
pub struct Emoticons {
    declined: Declined,
    undo: Option<Conversion>,
}

impl Emoticons {
    /// What a box opening on `text` remembers: each emoticon in it kept as it is written, as a
    /// sent message's are when it is edited.
    pub fn keeping(text: &str) -> Emoticons {
        Emoticons {
            declined: Declined {
                text: text.to_owned(),
                spans: emoticons_in(text)
                    .into_iter()
                    .map(|found| Stretch {
                        start: found.start,
                        end: found.end,
                    })
                    .collect(),
            },
            undo: None,
        }
    }

    /// Takes the box's own edit, from `held` to `next` with the caret at `caret`: the picks and
    /// the emoticons kept as typed carried along, and an emoticon just ended by the character
    /// typed turned into its emoji unless `converting` is off (an input method composing).
    /// Returns what the box holds now, and the conversion when one was made, which the box's
    /// text is then to be made to match.
    pub fn typed(
        &mut self,
        held: &PickedText,
        next: &str,
        caret: usize,
        converting: bool,
    ) -> (PickedText, Option<Conversion>) {
        self.undo = None;
        let was = &held.text;
        let spans = retype_spans(was, &self.declined.spans_in(was), next, Some(caret));
        let retyped = retype(held, next, Some(caret));
        let conversion = converting
            .then(|| convert_typed(&retyped, was, caret, &spans))
            .flatten();
        match conversion {
            None => {
                self.declined = Declined {
                    text: next.to_owned(),
                    spans,
                };
                (retyped, None)
            }
            Some(conversion) => {
                self.declined = Declined {
                    text: conversion.held.text.clone(),
                    spans: retype_spans(
                        next,
                        &spans,
                        &conversion.held.text,
                        Some(conversion.caret),
                    ),
                };
                self.undo = Some(conversion.clone());
                (conversion.held.clone(), Some(conversion))
            }
        }
    }

    /// The conversion Backspace would take back now, when the box holds `text` with the caret
    /// alone at `selected`: the one just made, while nothing else has happened since.
    pub fn take_back(
        &mut self,
        text: &str,
        selected: std::ops::Range<usize>,
    ) -> Option<Conversion> {
        let conversion = self.undo.take()?;
        if conversion.held.text != text
            || selected.start != conversion.caret
            || selected.end != conversion.caret
        {
            return None;
        }
        let mut spans = retype_spans(
            &conversion.held.text,
            &self.declined.spans_in(&conversion.held.text),
            &conversion.typed.text,
            Some(conversion.typed_caret),
        );
        spans.push(conversion.emoticon);
        spans.sort_by_key(|span| span.start);
        self.declined = Declined {
            text: conversion.typed.text.clone(),
            spans,
        };
        Some(conversion)
    }

    /// Gives up taking the last conversion back: something other than Backspace happened.
    pub fn forget(&mut self) {
        self.undo = None;
    }

    /// `held` as it is sent: an emoticon left at its end becomes its emoji.
    pub fn outgoing(&self, held: &PickedText) -> PickedText {
        convert_last(held, &self.declined.spans_in(&held.text))
    }

    /// Forgets every emoticon kept as typed, once the box is emptied.
    pub fn clear(&mut self) {
        *self = Emoticons::default();
    }
}

#[cfg(test)]
mod tests {
    use super::{Emoticons, convert_last, convert_typed};
    use aspen_client_core::composer::picks::{PickKind, PickTarget, Picked, PickedText, Stretch};
    use aspen_client_markup::emoticons::{EMOTICONS, emoticon_ending_at, emoticons_in, in_code};
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        emoticons: Vec<(String, String)>,
        ending_at: Vec<EndingAt>,
        within: Vec<Within>,
        code: Vec<Code>,
        typed: Vec<Typed>,
        sent: Vec<Sent>,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    struct Found {
        start: usize,
        end: usize,
        emoji: String,
    }

    #[derive(Deserialize)]
    struct EndingAt {
        name: String,
        text: String,
        end: usize,
        found: Option<Found>,
    }

    #[derive(Deserialize)]
    struct Within {
        name: String,
        text: String,
        found: Vec<Found>,
    }

    #[derive(Deserialize)]
    struct Code {
        name: String,
        text: String,
        start: usize,
        end: usize,
        code: bool,
    }

    #[derive(Deserialize, Clone, Copy)]
    struct Span {
        start: usize,
        end: usize,
    }

    #[derive(Deserialize)]
    struct Pick {
        kind: PickKind,
        id: String,
        start: usize,
        end: usize,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Typed {
        name: String,
        was: String,
        at: usize,
        character: String,
        kept: Vec<Span>,
        picks: Vec<Pick>,
        text: Option<String>,
        caret_after: Option<String>,
        picks_after: Option<Vec<Pick>>,
    }

    #[derive(Deserialize)]
    struct Sent {
        name: String,
        text: String,
        kept: Vec<Span>,
        sent: String,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!("../../../../../spec/emoticon_vectors.json")).unwrap()
    }

    fn stretches(spans: &[Span]) -> Vec<Stretch> {
        spans
            .iter()
            .map(|span| Stretch {
                start: span.start,
                end: span.end,
            })
            .collect()
    }

    fn picked(picks: &[Pick]) -> Vec<Picked> {
        picks
            .iter()
            .map(|pick| Picked {
                target: PickTarget {
                    kind: pick.kind,
                    id: pick.id.clone(),
                },
                start: pick.start,
                end: pick.end,
            })
            .collect()
    }

    fn plain(text: &str) -> PickedText {
        PickedText {
            text: text.to_owned(),
            picks: Vec::new(),
        }
    }

    #[test]
    fn the_emoticons_are_the_vectors() {
        let listed: Vec<(String, String)> = EMOTICONS
            .iter()
            .map(|(emoticon, emoji)| ((*emoticon).to_owned(), (*emoji).to_owned()))
            .collect();
        assert_eq!(listed, vectors().emoticons);
        for (emoticon, emoji) in EMOTICONS {
            assert_eq!(
                emoticon_ending_at(emoticon, emoticon.len()).map(|found| found.emoji),
                Some(emoji)
            );
        }
    }

    #[test]
    fn emoticons_are_found_as_the_vectors_say() {
        let vectors = vectors();
        for vector in vectors.ending_at {
            let found = emoticon_ending_at(&vector.text, vector.end).map(|found| Found {
                start: found.start,
                end: found.end,
                emoji: found.emoji.to_owned(),
            });
            assert_eq!(found, vector.found, "end at: {}", vector.name);
        }
        for vector in vectors.within {
            let found: Vec<Found> = emoticons_in(&vector.text)
                .into_iter()
                .map(|found| Found {
                    start: found.start,
                    end: found.end,
                    emoji: found.emoji.to_owned(),
                })
                .collect();
            assert_eq!(found, vector.found, "within: {}", vector.name);
        }
        for vector in vectors.code {
            assert_eq!(
                in_code(&vector.text, vector.start, vector.end),
                vector.code,
                "code: {}",
                vector.name
            );
        }
    }

    #[test]
    fn typing_converts_as_the_vectors_say() {
        for vector in vectors().typed {
            let at = vector.at;
            let length = vector.character.len();
            let typed = PickedText {
                text: format!(
                    "{}{}{}",
                    &vector.was[..at],
                    vector.character,
                    &vector.was[at..]
                ),
                picks: picked(&vector.picks)
                    .into_iter()
                    .map(|pick| {
                        if pick.start >= at {
                            Picked {
                                start: pick.start + length,
                                end: pick.end + length,
                                ..pick
                            }
                        } else {
                            pick
                        }
                    })
                    .collect(),
            };
            let conversion =
                convert_typed(&typed, &vector.was, at + length, &stretches(&vector.kept));
            let Some(text) = vector.text else {
                assert_eq!(conversion, None, "typed: {}", vector.name);
                continue;
            };
            let conversion = conversion.unwrap_or_else(|| panic!("typed: {}", vector.name));
            assert_eq!(conversion.held.text, text, "typed: {}", vector.name);
            assert_eq!(
                Some(&conversion.held.text[..conversion.caret]),
                vector.caret_after.as_deref(),
                "typed: {}",
                vector.name
            );
            assert_eq!(
                conversion.held.picks,
                picked(&vector.picks_after.unwrap_or_default()),
                "typed: {}",
                vector.name
            );
            assert_eq!(conversion.typed, typed, "typed: {}", vector.name);
            assert_eq!(
                conversion.typed_caret,
                at + length,
                "typed: {}",
                vector.name
            );
        }
    }

    #[test]
    fn sending_converts_as_the_vectors_say() {
        for vector in vectors().sent {
            assert_eq!(
                convert_last(&plain(&vector.text), &stretches(&vector.kept)).text,
                vector.sent,
                "sent: {}",
                vector.name
            );
        }
    }

    #[test]
    fn converts_nothing_but_a_character_typed_after_the_emoticon() {
        // Pasted: more than one character arrived.
        assert_eq!(convert_typed(&plain("hi :) "), "hi", 6, &[]), None);
        // Deleted.
        assert_eq!(convert_typed(&plain(":) "), ":) x", 3, &[]), None);
        // A character outside the Basic Multilingual Plane is two code units, never typed alone.
        assert_eq!(convert_typed(&plain(":)\u{1F600}"), ":)", 6, &[]), None);
    }

    #[test]
    fn backspace_puts_an_emoticon_back_and_it_stays() {
        let mut emoticons = Emoticons::default();
        let (held, conversion) = emoticons.typed(&plain("hi :)"), "hi :) ", 6, true);
        let conversion = conversion.unwrap();
        assert_eq!(held.text, "hi 🙂 ");
        let back = emoticons
            .take_back(&held.text, conversion.caret..conversion.caret)
            .unwrap();
        assert_eq!(back.typed.text, "hi :) ");
        // Typed again after it, the emoticon stays as typed, and is sent so.
        let (held, again) = emoticons.typed(&back.typed, "hi :) !", 7, true);
        assert_eq!(again, None);
        assert_eq!(emoticons.outgoing(&held).text, "hi :) !");
    }

    #[test]
    fn a_conversion_is_taken_back_only_straight_after() {
        let mut emoticons = Emoticons::default();
        let (held, _) = emoticons.typed(&plain("hi :)"), "hi :) ", 6, true);
        // The caret moved first.
        assert_eq!(emoticons.take_back(&held.text, 0..0), None);
        let mut emoticons = Emoticons::default();
        let (held, conversion) = emoticons.typed(&plain("hi :)"), "hi :) ", 6, true);
        let caret = conversion.unwrap().caret;
        emoticons.forget();
        assert_eq!(emoticons.take_back(&held.text, caret..caret), None);
        // Nothing converts while an input method composes.
        assert_eq!(emoticons.typed(&plain("x :D"), "x :D ", 5, false).1, None);
    }
}
