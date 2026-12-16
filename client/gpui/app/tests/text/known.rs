//! The failures the checks know of and the reason each is not fixed yet, so that a check fails on
//! a new failure and on a known one that has stopped failing (then it comes out of here).
//!
//! What the system's faces draw differs from one system to another (DejaVu Sans on Linux, Menlo
//! and Apple SD Gothic Neo on macOS), so a failure that comes of a system face is known where that
//! face draws the case ([`Where::DrawnBy`]), and is neither expected nor checked where it does not.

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

/// Where a known failure happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    /// Wherever the checks run: it comes of the faces Aspen ships, or of the text system.
    Everywhere,
    /// Where this family, a system face, draws part of the case (or the character).
    DrawnBy(&'static str),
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
    /// (U+0085, which D050000L on Linux and Webdings on macOS draw as a dingbat). Chromium, given
    /// the TypeScript client's stylesheets, draws U+000B and U+0085 so too and U+000C as nothing.
    ControlCharacter,
    /// A format control one script's shaping reads, drawn alone, outside that script, as the
    /// face of that script draws it there: Noto Sans Duployan, a system face, draws its shorthand
    /// format controls (U+1BCA0–U+1BCA3) as dotted boxes, as Chromium does.
    ScriptsOwnFormatControl,
    /// The Hangul fillers (U+115F, U+1160) are default ignorable, but HarfBuzz draws them as their
    /// face does, as Uniscribe did, since Korean fonts are made to draw them; on macOS no face
    /// Aspen ships has them, and the system's that does, Apple SD Gothic Neo, draws each as a
    /// dotted box of no width.
    HangulFillerDrawnByItsFace,
}

/// The cases `check` is known to fail on, and where.
pub fn failing(check: Check) -> Vec<(&'static str, Where)> {
    let known: &[(Check, &str, Where, Reason)] = &[
        // Inclusive Sans anchors no mark to q or x.
        (
            Check::Marks,
            "latin-stacked-marks",
            Where::Everywhere,
            Reason::FaceHasNoAnchor,
        ),
        // Noto Sans Hebrew lacks U+0332, so the whole cluster is drawn from a system face: DejaVu
        // Sans anchors no mark to a Hebrew letter (macOS's Arial does).
        (
            Check::Marks,
            "marks-in-mixed-faces",
            Where::DrawnBy("DejaVu Sans"),
            Reason::FaceHasNoAnchor,
        ),
        (
            Check::Faces,
            "arabic-joining",
            Where::Everywhere,
            Reason::KeepsTheRunsFace,
        ),
        (
            Check::Faces,
            "japanese",
            Where::Everywhere,
            Reason::KeepsTheRunsFace,
        ),
        (
            Check::ChosenFaces,
            "arabic-joining",
            Where::Everywhere,
            Reason::KeepsTheRunsFace,
        ),
        (
            Check::ChosenFaces,
            "japanese",
            Where::Everywhere,
            Reason::KeepsTheRunsFace,
        ),
        (
            Check::CodeFaces,
            "arabic-joining",
            Where::Everywhere,
            Reason::KeepsTheRunsFace,
        ),
        (
            Check::CodeFaces,
            "japanese",
            Where::Everywhere,
            Reason::KeepsTheRunsFace,
        ),
        // SF Mono, macOS's monospaced face, lacks polytonic Greek's letters with breathings, so
        // Menlo draws those, and the plain letters after one stay in Menlo, where the TypeScript
        // client's stack draws them in SF Mono.
        (
            Check::CodeFaces,
            "greek-polytonic",
            Where::DrawnBy("Menlo"),
            Reason::KeepsTheRunsFace,
        ),
        (
            Check::Caret,
            "chakma",
            Where::Everywhere,
            Reason::ChromiumSplitsConjuncts,
        ),
        (
            Check::Caret,
            "khmer",
            Where::Everywhere,
            Reason::ChromiumSplitsConjuncts,
        ),
        (
            Check::Caret,
            "myanmar",
            Where::Everywhere,
            Reason::ChromiumSplitsConjuncts,
        ),
        (
            Check::Caret,
            "tai-tham",
            Where::Everywhere,
            Reason::ChromiumSplitsConjuncts,
        ),
    ];
    known
        .iter()
        .filter(|(of, ..)| *of == check)
        .map(|&(_, case, at, _)| (case, at))
        .collect()
}

/// The characters the sweep of every space and format character
/// (`no_space_or_format_character_draws_ink_in_any_script`) knows draw ink, each with a family
/// that draws it so: where a family not listed with it draws the character, the sweep holds it to
/// drawing none.
pub fn inked_characters() -> Vec<(char, &'static str)> {
    let known: &[(char, &str, Reason)] = &[
        ('\u{B}', "Inclusive Sans", Reason::ControlCharacter),
        ('\u{C}', "Inclusive Sans", Reason::ControlCharacter),
        ('\u{85}', "D050000L", Reason::ControlCharacter),
        ('\u{85}', "Webdings", Reason::ControlCharacter),
        (
            '\u{115F}',
            "Apple SD Gothic Neo",
            Reason::HangulFillerDrawnByItsFace,
        ),
        (
            '\u{1160}',
            "Apple SD Gothic Neo",
            Reason::HangulFillerDrawnByItsFace,
        ),
        (
            '\u{1BCA0}',
            "Noto Sans Duployan",
            Reason::ScriptsOwnFormatControl,
        ),
        (
            '\u{1BCA1}',
            "Noto Sans Duployan",
            Reason::ScriptsOwnFormatControl,
        ),
        (
            '\u{1BCA2}',
            "Noto Sans Duployan",
            Reason::ScriptsOwnFormatControl,
        ),
        (
            '\u{1BCA3}',
            "Noto Sans Duployan",
            Reason::ScriptsOwnFormatControl,
        ),
    ];
    known
        .iter()
        .map(|&(character, family, _)| (character, family))
        .collect()
}
