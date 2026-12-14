use std::ops::Range;

use crate::ime_diff::*;

fn state(text: &str, selection: Range<usize>, compose: Option<Range<usize>>) -> ImeState {
    ImeState {
        text: text.to_string(),
        selection,
        reversed: false,
        compose,
    }
}

#[test]
fn equal_texts_have_no_edit() {
    assert_eq!(diff("привет", "привет"), None);
}

#[test]
fn typing_inserts_at_the_cursor() {
    assert_eq!(
        diff("hel", "hello"),
        Some(TextEdit {
            range: 3..3,
            text: "lo".into()
        })
    );
}

#[test]
fn backspace_deletes_the_last_unit() {
    assert_eq!(
        diff("привет", "приве"),
        Some(TextEdit {
            range: 5..6,
            text: String::new()
        })
    );
}

#[test]
fn autocorrect_replaces_inside_a_word() {
    assert_eq!(
        diff("teh cat", "the cat"),
        Some(TextEdit {
            range: 1..3,
            text: "he".into()
        })
    );
}

#[test]
fn cyrillic_offsets_are_in_utf16_units_not_bytes() {
    // Every Cyrillic letter is one UTF-16 unit and two UTF-8 bytes.
    assert_eq!(
        diff("при", "приве"),
        Some(TextEdit {
            range: 3..3,
            text: "ве".into()
        })
    );
}

#[test]
fn a_surrogate_pair_is_replaced_whole() {
    // U+1F600 and U+1F601 share their high surrogate.
    assert_eq!(
        diff("a\u{1F600}b", "a\u{1F601}b"),
        Some(TextEdit {
            range: 1..3,
            text: "\u{1F601}".into()
        })
    );
}

#[test]
fn repeated_characters_do_not_overlap_prefix_and_suffix() {
    assert_eq!(
        diff("aa", "aaa"),
        Some(TextEdit {
            range: 2..2,
            text: "a".into()
        })
    );
    assert_eq!(
        diff("aaa", "aa"),
        Some(TextEdit {
            range: 2..3,
            text: String::new()
        })
    );
}

#[test]
fn composing_a_word_marks_it() {
    let old = state("hell", 4..4, Some(0..4));
    let new = state("hello", 5..5, Some(0..5));
    let plan = plan(&old, &new);
    assert_eq!(
        plan.edit,
        Some(TextEdit {
            range: 4..4,
            text: "o".into()
        })
    );
    assert_eq!(
        plan.mark,
        Some(Mark {
            range: 0..5,
            text: "hello".into(),
            selection: Some(5..5)
        })
    );
    assert!(!plan.unmark);
    assert_eq!(plan.selection, 5..5);
}

#[test]
fn committing_unmarks_without_an_edit() {
    let old = state("hello", 5..5, Some(0..5));
    let new = state("hello", 5..5, None);
    let plan = plan(&old, &new);
    assert_eq!(plan.edit, None);
    assert_eq!(plan.mark, None);
    assert!(plan.unmark);
}

#[test]
fn a_cursor_move_only_moves_the_selection() {
    let old = state("hello", 5..5, None);
    let new = state("hello", 2..2, None);
    let plan = plan(&old, &new);
    assert_eq!(plan.edit, None);
    assert!(!plan.unmark);
    assert_eq!(plan.selection, 2..2);
}

#[test]
fn a_selection_outside_the_composition_is_not_passed_to_the_mark() {
    let new = state("ab cd", 0..0, Some(3..5));
    let plan = plan(&state("ab cd", 0..0, Some(3..5)), &new);
    assert_eq!(plan.mark.map(|mark| mark.selection), Some(None));
}

#[test]
fn normalizing_clamps_and_drops_empty_compositions() {
    let state = ImeState {
        text: "abc".into(),
        selection: 2..9,
        reversed: false,
        compose: Some(3..3),
    }
    .normalized();
    assert_eq!(state.selection, 2..3);
    assert_eq!(state.compose, None);
}

#[test]
fn slicing_works_in_utf16_units() {
    assert_eq!(slice_utf16("привет", &(1..3)), "ри");
    assert_eq!(slice_utf16("abc", &(2..99)), "c");
}

// Aspen fork: `same_shape`.
#[test]
fn a_masked_view_of_the_same_edit_has_the_same_shape() {
    assert!(state("hunter2", 7..7, None).same_shape(&state("•••••••", 7..7, None)));
    // A character outside the Basic Multilingual Plane is two UTF-16 units, so two bullets.
    assert!(state("a😀", 3..3, None).same_shape(&state("•••", 3..3, None)));
}

// Aspen fork: `same_shape`.
#[test]
fn a_refused_or_moved_edit_does_not_have_the_same_shape() {
    let typed = state("abc", 3..3, None);
    assert!(!typed.same_shape(&state("ab", 2..2, None)));
    assert!(!typed.same_shape(&state("abc", 1..1, None)));
    assert!(!typed.same_shape(&state("abc", 3..3, Some(0..3))));
    let forward = state("abc", 1..3, None);
    let backward = ImeState {
        reversed: true,
        ..forward.clone()
    };
    assert!(!forward.same_shape(&backward));
}
