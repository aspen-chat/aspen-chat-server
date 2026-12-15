//! The failures the checks know of and the reason each is not fixed yet, so that a check fails on
//! a new failure and on a known one that has stopped failing (then it comes out of here).

use std::collections::BTreeSet;

/// The checks of `main.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Shaping,
    Notdef,
    BidiOrder,
    Wrap,
    Marks,
}

/// Why a known failure is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// The face that draws the cluster has no anchor attaching this mark to this base, so HarfBuzz
    /// draws the mark where its outline lies, beside the base, and Chromium draws it there with the
    /// same face. The shaping check holds GPUI to HarfBuzz's placing; drawing it on the base would
    /// take a face that has the anchor.
    FaceHasNoAnchor,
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
    ];
    known
        .iter()
        .filter(|(of, ..)| *of == check)
        .map(|(_, case, _)| *case)
        .collect()
}
