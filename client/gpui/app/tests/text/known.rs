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
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {}

/// The cases `check` is known to fail on.
pub fn failing(check: Check) -> BTreeSet<&'static str> {
    let known: &[(Check, &str, Reason)] = &[];
    known
        .iter()
        .filter(|(of, ..)| *of == check)
        .map(|(_, case, _)| *case)
        .collect()
}
