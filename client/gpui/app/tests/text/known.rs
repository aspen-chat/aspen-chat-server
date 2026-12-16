//! The failures the checks know of and the reason each is not fixed yet, so that a check fails on
//! a new failure and on a known one that has stopped failing (then it comes out of here).

use std::collections::BTreeSet;

/// The checks of `main.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Shaping,
    Notdef,
    Caret,
    CaretGraphemes,
    Selection,
    SelectionShaping,
    Presses,
    BidiOrder,
    Wrap,
    Marks,
    HanByLanguage,
    Faces,
    Ink,
    /// `Faces` in a family the reader chose.
    ChosenFaces,
    /// `Faces` in code.
    CodeFaces,
    /// `Selection` in a family the reader chose.
    ChosenSelection,
    /// `SelectionShaping` in a family the reader chose.
    ChosenSelectionShaping,
}

/// Why a known failure is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// The face that draws the cluster has no anchor attaching this mark to this base, so HarfBuzz
    /// draws the mark where its outline lies, beside the base, and Chromium draws it there with the
    /// same face. The shaping check holds GPUI to HarfBuzz's placing; drawing it on the base would
    /// take a face that has the anchor.
    FaceHasNoAnchor,
    /// Chromium's caret stops between a virama (Khmer's coeng, Myanmar's, Chakma's, Tai Tham's
    /// sakot) and the consonant it joins below, splitting the conjunct drawn as one. UAX #29's
    /// rule GB9c, in ICU4X's data, keeps such a conjunct one grapheme, and GPUI's caret stops
    /// only between graphemes, which `carets_stop_at_every_grapheme_boundary` holds.
    ChromiumSplitsConjuncts,
    /// Punctuation two scripts share is drawn in the face the run around it is in, where the
    /// TypeScript client's stack draws it in the first face that has it: Chromium draws the
    /// Japanese comma and full stop (U+3001, U+3002) in Noto Sans Mongolian and the Arabic
    /// question mark (U+061F) in Noto Sans Adlam, since Fontsource's slices of those faces hold
    /// them and both come before the faces of the text around them. Keeping the run's face draws
    /// a sentence's punctuation in its own script's design; the TypeScript client would agree if
    /// `fallbackFonts.ts` left those characters out of the faces of other scripts.
    KeepsTheRunsFace,
    /// A control character no face has a glyph for, which the text system draws as the text
    /// face's .notdef box (U+000B, U+000C) or from a system face that maps it to a picture
    /// (U+0085, which D050000L draws as a dingbat). Chromium, given the TypeScript client's
    /// stylesheets, draws U+000B and U+0085 so too and U+000C as nothing.
    ControlCharacter,
    /// A format control one script's shaping reads, drawn alone, outside that script, as the
    /// face of that script draws it there: Noto Sans Duployan, a system face, draws its shorthand
    /// format controls (U+1BCA0–U+1BCA3) as dotted boxes, as Chromium does.
    ScriptsOwnFormatControl,
}

/// The cases `check` is known to fail on.
pub fn failing(check: Check) -> BTreeSet<&'static str> {
    let known: &[(Check, &str, Reason)] = &[
        // Inclusive Sans anchors no mark to q or x.
        (Check::Marks, "latin-stacked-marks", Reason::FaceHasNoAnchor),
        // Noto Sans Hebrew lacks U+0332, so the whole cluster is drawn from DejaVu Sans, which
        // anchors no mark to a Hebrew letter.
        (
            Check::Marks,
            "marks-in-mixed-faces",
            Reason::FaceHasNoAnchor,
        ),
        (Check::Faces, "arabic-joining", Reason::KeepsTheRunsFace),
        (Check::Faces, "japanese", Reason::KeepsTheRunsFace),
        (
            Check::ChosenFaces,
            "arabic-joining",
            Reason::KeepsTheRunsFace,
        ),
        (Check::ChosenFaces, "japanese", Reason::KeepsTheRunsFace),
        (Check::CodeFaces, "arabic-joining", Reason::KeepsTheRunsFace),
        (Check::CodeFaces, "japanese", Reason::KeepsTheRunsFace),
        (Check::Caret, "chakma", Reason::ChromiumSplitsConjuncts),
        (Check::Caret, "khmer", Reason::ChromiumSplitsConjuncts),
        (Check::Caret, "myanmar", Reason::ChromiumSplitsConjuncts),
        (Check::Caret, "tai-tham", Reason::ChromiumSplitsConjuncts),
    ];
    known
        .iter()
        .filter(|(of, ..)| *of == check)
        .map(|(_, case, _)| *case)
        .collect()
}

/// The characters the sweep of every space and format character
/// (`no_space_or_format_character_draws_ink_in_any_script`) knows draw ink.
pub fn inked_characters() -> BTreeSet<char> {
    let known: &[(char, Reason)] = &[
        ('\u{B}', Reason::ControlCharacter),
        ('\u{C}', Reason::ControlCharacter),
        ('\u{85}', Reason::ControlCharacter),
        ('\u{1BCA0}', Reason::ScriptsOwnFormatControl),
        ('\u{1BCA1}', Reason::ScriptsOwnFormatControl),
        ('\u{1BCA2}', Reason::ScriptsOwnFormatControl),
        ('\u{1BCA3}', Reason::ScriptsOwnFormatControl),
    ];
    known.iter().map(|(character, _)| *character).collect()
}
