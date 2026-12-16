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
    /// No face Aspen ships has these characters, so on macOS Core Text draws them from Apple's
    /// faces (Helvetica, Lucida Grande, Bradley Hand, Menlo, Zapf Dingbats, Apple Symbols, STIX
    /// Two Math), placing their marks by its own rules (Helvetica's and Lucida Grande's are AAT
    /// fonts) up to 2 pixels from where HarfBuzz places them, with no GDEF classes to tell a mark
    /// by, and giving a variation selector after a symbol no glyph. Where the stack ends, the
    /// TypeScript client also draws from whatever its platform has.
    #[cfg(target_os = "macos")]
    CoreTextDrawsTheSystemsFaces,
    /// Core Text gives a variation selector, an ideographic variation selector, or a joiner it
    /// does not draw no glyph at all, where HarfBuzz gives it a blank one of no width; nothing
    /// drawn differs.
    #[cfg(target_os = "macos")]
    CoreTextDropsIgnorables,
    /// Core Text folds a cursive attachment's offset (Arabic's, Syriac's) into where a glyph is
    /// drawn and gives no pen apart from it, so a cluster's selection starts where its base is
    /// drawn, up to a pixel from HarfBuzz's pen before the offset.
    #[cfg(target_os = "macos")]
    CoreTextFoldsCursiveOffsets,
    /// A defect: Core Text shapes each run of one face apart, with none of the text beside it as
    /// context, so where a joiner after a space is drawn in another face (Core Text takes the
    /// space and the joiner to Apple Color Emoji, as the space is outside the Arabic slice's
    /// ranges and the joiner outside Inclusive Sans's), the Arabic letter after it takes its
    /// isolated or initial form, not its final or medial one.
    #[cfg(target_os = "macos")]
    CoreTextCutsJoiningAtAFace,
    /// Core Text puts no dotted circle under a mark that follows a space, where HarfBuzz does, so
    /// the mark (U+1CDA, from macOS's Noto Sans Kannada) is drawn after the space with nothing
    /// under it.
    #[cfg(target_os = "macos")]
    CoreTextDrawsNoDottedCircle,
    /// Core Text sets a few glyphs of faces Aspen ships up to a pixel from where HarfBuzz sets
    /// them, for reasons not yet found: it kerns Inclusive Sans's digits and the punctuation among
    /// them in a right-to-left paragraph closer, gives a Devanagari half form before a joiner more
    /// advance, and places a Hebrew letter with three points 0.02 pixels away, at the tolerance.
    #[cfg(target_os = "macos")]
    CoreTextSpacesApart,
}

/// What Core Text shapes otherwise than HarfBuzz, on macOS, where GPUI shapes with it.
#[cfg(target_os = "macos")]
const CORE_TEXT: &[(Check, &str, Reason)] = &[
    (
        Check::Shaping,
        "cyrillic-titlo",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Shaping,
        "emoji-presentation",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Shaping,
        "ipa-tone-marks",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Shaping,
        "latin-stacked-marks",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Shaping,
        "marks-from-fallback",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Shaping,
        "marks-in-mixed-faces",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Marks,
        "marks-from-fallback",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Selection,
        "cyrillic-titlo",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (
        Check::Selection,
        "marks-from-fallback",
        Reason::CoreTextDrawsTheSystemsFaces,
    ),
    (Check::Shaping, "cjk-ivs", Reason::CoreTextDropsIgnorables),
    (
        Check::Shaping,
        "variation-selectors",
        Reason::CoreTextDropsIgnorables,
    ),
    (
        Check::Selection,
        "arabic-harakat",
        Reason::CoreTextFoldsCursiveOffsets,
    ),
    (
        Check::Selection,
        "arabic-joining",
        Reason::CoreTextFoldsCursiveOffsets,
    ),
    (
        Check::Selection,
        "bidi-mirroring",
        Reason::CoreTextFoldsCursiveOffsets,
    ),
    (
        Check::Selection,
        "syriac",
        Reason::CoreTextFoldsCursiveOffsets,
    ),
    (
        Check::Shaping,
        "arabic-zwj",
        Reason::CoreTextCutsJoiningAtAFace,
    ),
    (
        Check::Selection,
        "arabic-zwj",
        Reason::CoreTextCutsJoiningAtAFace,
    ),
    (
        Check::Shaping,
        "vedic-accents",
        Reason::CoreTextDrawsNoDottedCircle,
    ),
    (
        Check::Marks,
        "vedic-accents",
        Reason::CoreTextDrawsNoDottedCircle,
    ),
    (
        Check::Selection,
        "vedic-accents",
        Reason::CoreTextDrawsNoDottedCircle,
    ),
    (Check::Shaping, "bidi-numbers", Reason::CoreTextSpacesApart),
    (
        Check::Shaping,
        "devanagari-zwj-zwnj",
        Reason::CoreTextSpacesApart,
    ),
    (Check::Shaping, "hebrew-niqqud", Reason::CoreTextSpacesApart),
    (
        Check::Selection,
        "bidi-numbers",
        Reason::CoreTextSpacesApart,
    ),
    (
        Check::Selection,
        "devanagari-zwj-zwnj",
        Reason::CoreTextSpacesApart,
    ),
];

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
    #[cfg(target_os = "macos")]
    let known = &[known, CORE_TEXT].concat();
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
