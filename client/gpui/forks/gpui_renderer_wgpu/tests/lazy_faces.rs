//! Aspen fork: faces given as `LazyFont`s are read as a browser reads `@font-face` rules with
//! `unicode-range`: only once a line holds a character of theirs that the faces before them do
//! not draw, never again once read or once their bytes could not be read, only for the
//! characters of their ranges, the last given first, and at their size adjustment.
//!
//! Inclusive Sans is the primary face; Intel One Mono, read lazily, draws what it lacks.

use gpui::{
    Font, FontFallbacks, FontId, FontRun, LazyFont, PlatformTextSystem, SharedString, font, px,
};
use gpui_renderer_wgpu::CosmicTextSystem;
use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::Poll;

const FAMILY: &str = "Inclusive Sans";
const FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");
const MONO: &[u8] = include_bytes!("../../../fonts/intelonemono/IntelOneMono[wght].ttf");
const MONO_ITALIC: &[u8] =
    include_bytes!("../../../fonts/intelonemono/IntelOneMono-Italic[wght].ttf");
const LAZY: &str = "Lazy Mono";

/// A character Intel One Mono has and Inclusive Sans does not, found from their own maps.
fn mono_only() -> char {
    mono_only_ones()[0]
}

/// The characters Intel One Mono has and Inclusive Sans does not, of a few it might.
fn mono_only_ones() -> Vec<char> {
    let has = |bytes: &'static [u8], character: char| {
        let system = CosmicTextSystem::new_without_system_fonts(FAMILY);
        system.add_fonts(vec![Cow::Borrowed(bytes)]).unwrap();
        let family = system.all_font_names().remove(0);
        let id = system.font_id(&font(SharedString::from(family))).unwrap();
        system.glyph_for_char(id, character).is_some()
    };
    let found: Vec<char> = ['─', '│', '┼', '█', '░', '▲', '⎇', '⌘']
        .into_iter()
        .filter(|&character| has(MONO, character) && !has(FACE, character))
        .collect();
    assert!(
        found.len() >= 2,
        "Intel One Mono has box drawing or block characters Inclusive Sans lacks"
    );
    found
}

/// A member of [`LAZY`] read from `bytes`, counting its reads in `reads`.
fn member(
    bytes: &'static [u8],
    ranges: Vec<RangeInclusive<u32>>,
    size_adjust: f32,
    reads: &Arc<AtomicUsize>,
) -> LazyFont {
    let reads = Arc::clone(reads);
    LazyFont {
        family: LAZY.into(),
        italic: false,
        ranges,
        size_adjust,
        load: Arc::new(move || {
            reads.fetch_add(1, Ordering::SeqCst);
            Poll::Ready(Ok(Arc::new(bytes.to_vec())))
        }),
    }
}

fn holding(character: char) -> Vec<RangeInclusive<u32>> {
    vec![u32::from(character)..=u32::from(character)]
}

/// Inclusive Sans with `members` behind it.
fn text_system(members: Vec<LazyFont>) -> (CosmicTextSystem, FontId) {
    let system = CosmicTextSystem::new_without_system_fonts(FAMILY);
    system.add_fonts(vec![Cow::Borrowed(FACE)]).unwrap();
    assert!(system.add_lazy_fonts(members), "cosmic-text reads faces lazily");
    let id = system
        .font_id(&Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec![LAZY.to_owned()])),
            ..font(FAMILY)
        })
        .unwrap();
    (system, id)
}

/// The family each run of `text` is drawn in, and the width of each run's glyphs.
fn faces(system: &CosmicTextSystem, id: FontId, text: &str) -> Vec<(String, f32)> {
    let line = system.layout_line(
        text,
        px(16.),
        &[FontRun {
            len: text.len(),
            font_id: id,
        }],
    );
    line.runs
        .iter()
        .map(|run| {
            let width = run
                .glyphs
                .metrics()
                .map_or(0., |metrics| metrics.iter().map(|m| f32::from(m.advance)).sum());
            (system.face_source(run.font_id).unwrap().family, width)
        })
        .collect()
}

#[test]
fn a_lazy_face_is_read_once_a_line_needs_it() {
    let character = mono_only();
    let reads = Arc::new(AtomicUsize::new(0));
    let (system, id) = text_system(vec![member(MONO, holding(character), 1., &reads)]);

    faces(&system, id, "Aspen");
    assert_eq!(reads.load(Ordering::SeqCst), 0, "Inclusive Sans draws all of it");

    let drawn = faces(&system, id, &format!("a{character}"));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(drawn.last().unwrap().0, LAZY, "{drawn:?}");

    faces(&system, id, &format!("b{character}{character}"));
    assert_eq!(reads.load(Ordering::SeqCst), 1, "a face is read once");
}

/// Its file has both characters; its ranges hold one, which reads it, and it draws that one
/// alone, as a browser draws from a face only what its `unicode-range` holds.
#[test]
fn a_lazy_face_draws_only_what_its_ranges_hold() {
    let [held, other, ..] = mono_only_ones()[..] else {
        unreachable!()
    };
    let reads = Arc::new(AtomicUsize::new(0));
    let (system, id) = text_system(vec![member(MONO, holding(held), 1., &reads)]);
    let drawn = faces(&system, id, &format!("a{other}"));
    assert_eq!(reads.load(Ordering::SeqCst), 0, "nothing asked for its ranges");
    assert!(drawn.iter().all(|(family, _)| family != LAZY), "{drawn:?}");
    faces(&system, id, &format!("a{held}"));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let drawn = faces(&system, id, &format!("a{other}"));
    assert!(drawn.iter().all(|(family, _)| family != LAZY), "{drawn:?}");
}

#[test]
fn a_face_that_cannot_be_read_is_asked_once() {
    let character = mono_only();
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&reads);
    let (system, id) = text_system(vec![LazyFont {
        load: Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Poll::Ready(Err(anyhow::anyhow!("the file is gone")))
        }),
        ..member(MONO, holding(character), 1., &reads)
    }]);
    for _ in 0..2 {
        let drawn = faces(&system, id, &format!("a{character}"));
        assert!(drawn.iter().all(|(family, _)| family != LAZY), "{drawn:?}");
    }
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

/// A face whose bytes are on their way is asked for again by each line needing it, and draws once
/// they are here. Until then the text it would draw is known to be waiting for it.
#[test]
fn a_face_on_its_way_draws_once_it_arrives() {
    let character = mono_only();
    let reads = Arc::new(AtomicUsize::new(0));
    let arrived = Arc::new(AtomicBool::new(false));
    let here = Arc::clone(&arrived);
    let (system, id) = text_system(vec![LazyFont {
        load: Arc::new(move || {
            if here.load(Ordering::SeqCst) {
                Poll::Ready(Ok(Arc::new(MONO.to_vec())))
            } else {
                Poll::Pending
            }
        }),
        ..member(MONO, holding(character), 1., &reads)
    }]);
    let text = format!("a{character}");
    assert!(!system.is_waiting_for(character), "nothing has asked for it");
    let drawn = faces(&system, id, &text);
    assert!(drawn.iter().all(|(family, _)| family != LAZY), "{drawn:?}");
    assert!(system.is_waiting_for(character));
    assert!(!system.is_waiting_for('a'));
    arrived.store(true, Ordering::SeqCst);
    assert_eq!(faces(&system, id, &text).last().unwrap().0, LAZY);
    assert!(!system.is_waiting_for(character));
}

/// Where two members' ranges both hold a character, the one given last draws it, as CSS tries
/// the last `@font-face` rule of a family first; the first is not read.
#[test]
fn the_member_given_last_is_tried_first() {
    let character = mono_only();
    let (first, last) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (system, id) = text_system(vec![
        member(MONO, holding(character), 1., &first),
        member(MONO_ITALIC, holding(character), 1., &last),
    ]);
    let line = system.layout_line(
        &format!("a{character}"),
        px(16.),
        &[FontRun {
            len: 1 + character.len_utf8(),
            font_id: id,
        }],
    );
    let drawn_from = system
        .face_source(line.runs.last().unwrap().font_id)
        .unwrap();
    assert_eq!((*drawn_from.data).as_ref().len(), MONO_ITALIC.len());
    assert_eq!(first.load(Ordering::SeqCst), 0);
    assert_eq!(last.load(Ordering::SeqCst), 1);
}

/// A member with a size adjustment is shaped at that many times the line's size.
#[test]
fn a_size_adjustment_scales_the_face_alone() {
    let character = mono_only();
    let text = format!("a{character}");
    let widths = |size_adjust| {
        let reads = Arc::new(AtomicUsize::new(0));
        let (system, id) = text_system(vec![member(MONO, holding(character), size_adjust, &reads)]);
        faces(&system, id, &text)
    };
    let (plain, larger) = (widths(1.), widths(1.5));
    assert_eq!(plain[0], larger[0], "the primary face's glyphs keep their size");
    let (plain, larger) = (plain.last().unwrap().1, larger.last().unwrap().1);
    assert!(
        (larger - plain * 1.5).abs() < 0.01,
        "{larger} is not 1.5 times {plain}"
    );
}
