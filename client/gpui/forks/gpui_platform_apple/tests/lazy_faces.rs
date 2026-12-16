//! Aspen fork: faces given as `LazyFont`s are read as a browser reads `@font-face` rules with
//! `unicode-range`: only once a line holds a character of theirs that the faces before them do
//! not draw, never again once read or once their bytes could not be read, only for the
//! characters of their ranges, the last given first, and at their size adjustment, as the wgpu
//! fork's test of the same name holds of the cosmic-text text system.
//!
//! Inclusive Sans is the primary face; Intel One Mono, read lazily, draws what it lacks.

use gpui::{
    Font, FontFallbacks, FontId, FontRun, LazyFont, PlatformTextSystem, SharedString, font, px,
};
use gpui_platform_apple::AppleTextSystem;
use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const FAMILY: &str = "Inclusive Sans";
const FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");
const MONO_FAMILY: &str = "Intel One Mono";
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
    let system = AppleTextSystem::new();
    system
        .add_fonts(vec![Cow::Borrowed(FACE), Cow::Borrowed(MONO)])
        .unwrap();
    let has = |family: &'static str, character: char| {
        let id = system.font_id(&font(SharedString::from(family))).unwrap();
        system.glyph_for_char(id, character).is_some()
    };
    let found: Vec<char> = ['─', '│', '┼', '█', '░', '▲', '⎇', '⌘']
        .into_iter()
        .filter(|&character| has(MONO_FAMILY, character) && !has(FAMILY, character))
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
            Ok(bytes.to_vec())
        }),
    }
}

fn holding(character: char) -> Vec<RangeInclusive<u32>> {
    vec![u32::from(character)..=u32::from(character)]
}

/// Inclusive Sans with `members` behind it.
fn text_system(members: Vec<LazyFont>) -> (AppleTextSystem, FontId) {
    let system = AppleTextSystem::new();
    system.add_fonts(vec![Cow::Borrowed(FACE)]).unwrap();
    assert!(
        system.add_lazy_fonts(members),
        "Core Text reads faces lazily"
    );
    let id = system
        .font_id(&Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec![LAZY.to_owned()])),
            ..font(FAMILY)
        })
        .unwrap();
    (system, id)
}

fn layout(system: &AppleTextSystem, id: FontId, text: &str) -> gpui::LineLayout {
    system.layout_line(
        text,
        px(16.),
        &[FontRun {
            len: text.len(),
            font_id: id,
        }],
    )
}

/// The family each run of `text` is drawn in, and the width of each run's glyphs.
fn faces(system: &AppleTextSystem, id: FontId, text: &str) -> Vec<(String, f32)> {
    layout(system, id, text)
        .runs
        .iter()
        .map(|run| {
            let width = run
                .glyphs
                .metrics()
                .expect("Core Text gives each glyph's metrics")
                .iter()
                .map(|metrics| f32::from(metrics.advance))
                .sum();
            let family = system.face_source(run.font_id).map_or_else(
                || "a face whose file is unread".to_owned(),
                |face| face.family,
            );
            (family, width)
        })
        .collect()
}

#[test]
fn a_lazy_face_is_read_once_a_line_needs_it() {
    let character = mono_only();
    let reads = Arc::new(AtomicUsize::new(0));
    let (system, id) = text_system(vec![member(MONO, holding(character), 1., &reads)]);

    faces(&system, id, "Aspen");
    assert_eq!(
        reads.load(Ordering::SeqCst),
        0,
        "Inclusive Sans draws all of it"
    );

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
    assert_eq!(
        reads.load(Ordering::SeqCst),
        0,
        "nothing asked for its ranges"
    );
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
            anyhow::bail!("the file is gone")
        }),
        ..member(MONO, holding(character), 1., &reads)
    }]);
    for _ in 0..2 {
        let drawn = faces(&system, id, &format!("a{character}"));
        assert!(drawn.iter().all(|(family, _)| family != LAZY), "{drawn:?}");
    }
    assert_eq!(reads.load(Ordering::SeqCst), 1);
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
    let line = layout(&system, id, &format!("a{character}"));
    let drawn_from = system
        .face_source(line.runs.last().unwrap().font_id)
        .unwrap();
    assert_eq!((*drawn_from.data).as_ref().len(), MONO_ITALIC.len());
    assert_eq!(first.load(Ordering::SeqCst), 0);
    assert_eq!(last.load(Ordering::SeqCst), 1);
}

/// Two members read from one file share its PostScript name, as a family's slices do; each
/// draws the characters its own ranges hold, side by side, and neither is taken for the other
/// where Core Text names the font it set each run in.
#[test]
fn members_sharing_a_postscript_name_each_draw_their_own() {
    let [one, two, ..] = mono_only_ones()[..] else {
        unreachable!()
    };
    let reads = Arc::new(AtomicUsize::new(0));
    let (system, id) = text_system(vec![
        member(MONO, holding(one), 1., &reads),
        member(MONO, holding(two), 1., &reads),
    ]);
    let text = format!("a{one}{two}");
    let line = layout(&system, id, &text);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let font_ids: Vec<FontId> = line.runs.iter().map(|run| run.font_id).collect();
    assert_eq!(font_ids.len(), 3, "{font_ids:?}");
    assert_eq!(font_ids[0], id);
    assert_ne!(font_ids[1], font_ids[2]);
    let again = layout(&system, id, &format!("{two}"));
    assert_eq!(again.runs[0].font_id, font_ids[2]);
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
    assert_eq!(
        plain[0], larger[0],
        "the primary face's glyphs keep their size"
    );
    let (plain, larger) = (plain.last().unwrap().1, larger.last().unwrap().1);
    assert!(
        (larger - plain * 1.5).abs() < 0.01,
        "{larger} is not 1.5 times {plain}"
    );
}

/// Italic text reads a family's italic member, and upright text its upright one.
#[test]
fn italic_text_reads_the_italic_member() {
    let character = mono_only();
    let (upright, italic) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let system = AppleTextSystem::new();
    system
        .add_fonts(vec![
            Cow::Borrowed(FACE),
            Cow::Borrowed(include_bytes!(
                "../../../fonts/inclusivesans/InclusiveSans-Italic[wght].ttf"
            )),
        ])
        .unwrap();
    assert!(system.add_lazy_fonts(vec![
        member(MONO, holding(character), 1., &upright),
        LazyFont {
            italic: true,
            ..member(MONO_ITALIC, holding(character), 1., &italic)
        },
    ]));
    let id = system
        .font_id(&Font {
            style: gpui::FontStyle::Italic,
            fallbacks: Some(FontFallbacks::from_fonts(vec![LAZY.to_owned()])),
            ..font(FAMILY)
        })
        .unwrap();
    let line = layout(&system, id, &format!("a{character}"));
    let drawn_from = system
        .face_source(line.runs.last().unwrap().font_id)
        .unwrap();
    assert_eq!((*drawn_from.data).as_ref().len(), MONO_ITALIC.len());
    assert_eq!(upright.load(Ordering::SeqCst), 0);
    assert_eq!(italic.load(Ordering::SeqCst), 1);
}
