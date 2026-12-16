//! Aspen fork: Core Text's lines as GPUI lays them out (`clusters.rs`): every glyph with its
//! pen and advance, which agree with where Core Text placed it, in either direction, and runs of
//! one font shaped as one, so that a selection, which splits a run where only its colour changes,
//! never changes how text is shaped.

use gpui::{FontId, FontRun, LineLayout, PlatformTextSystem, font, px};
use gpui_platform_apple::AppleTextSystem;
use std::borrow::Cow;

const FAMILY: &str = "Inclusive Sans";
const FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");

fn text_system() -> (AppleTextSystem, FontId) {
    let system = AppleTextSystem::new();
    system.add_fonts(vec![Cow::Borrowed(FACE)]).unwrap();
    let id = system.font_id(&font(FAMILY)).unwrap();
    (system, id)
}

fn lay_out(system: &AppleTextSystem, text: &str, runs: &[(FontId, usize)]) -> LineLayout {
    let runs: Vec<FontRun> = runs
        .iter()
        .map(|&(font_id, len)| FontRun { font_id, len })
        .collect();
    system.layout_line(text, px(16.), &runs)
}

/// Each line's text, in Inclusive Sans and whatever Core Text falls back to for the rest:
/// kerned Latin, Hebrew with points (a right-to-left run puts each mark before its base, drawn
/// right of the base's pen), Arabic with marks and ligatures (in Geeza Pro, which draws a cluster
/// over the one before it), both directions in one, and combining marks.
const LINES: [&str; 6] = [
    "AVATAR Wafer office",
    "שָׁלוֹם עוֹלָם",
    "بِسْمِ ٱللَّٰهِ لا",
    "Aspen أسبن 2026 shalom שלום",
    "e\u{301} n\u{303}o",
    "אֵרֶץ יִשְׂרָאֵל",
];

/// Each glyph's pen, its advance, and its position, in the order the line gives them.
fn glyphs(line: &LineLayout) -> Vec<(f32, f32, f32)> {
    line.runs
        .iter()
        .flat_map(|run| {
            let metrics = run.glyphs.metrics().expect("Core Text gives glyph metrics");
            run.glyphs.iter().zip(metrics).map(|(glyph, metrics)| {
                (
                    f32::from(metrics.pen_x),
                    f32::from(metrics.advance),
                    f32::from(glyph.position.x),
                )
            })
        })
        .collect()
}

#[test]
fn pens_are_laid_end_to_end_across_the_line() {
    let (system, id) = text_system();
    for text in LINES {
        let line = lay_out(&system, text, &[(id, text.len())]);
        let mut pen = 0.;
        for (ix, (glyph_pen, advance, _)) in glyphs(&line).into_iter().enumerate() {
            assert!(
                (glyph_pen - pen).abs() < 0.01 && advance >= 0.,
                "{text:?}: glyph {ix}'s pen is {glyph_pen} and it advances {advance}, after a pen \
                 at {pen}: {:?}",
                glyphs(&line)
            );
            pen = glyph_pen + advance;
        }
        assert!(
            (pen - f32::from(line.width)).abs() < 0.01,
            "{text:?}: the advances come to {pen}, the line is {:?}",
            line.width
        );
    }
}

/// Where a font draws no cluster over another, each glyph that advances the pen is a base, set at
/// its pen.
#[test]
fn a_base_is_set_at_its_pen() {
    let (system, id) = text_system();
    for text in [LINES[0], LINES[1], LINES[4], LINES[5]] {
        let line = lay_out(&system, text, &[(id, text.len())]);
        for (ix, (pen, advance, x)) in glyphs(&line).into_iter().enumerate() {
            assert!(
                advance == 0. || (x - pen).abs() < 0.01,
                "{text:?}: glyph {ix} is {} from its pen",
                x - pen
            );
        }
    }
}

/// A run cut anywhere into two runs of its font is shaped as the whole: the same glyphs, at the
/// same places.
#[test]
fn cutting_a_run_of_one_font_changes_nothing() {
    let (system, id) = text_system();
    for text in LINES.iter().chain(&["ﬃ office affluent", "->>= ==="]) {
        let whole = lay_out(&system, text, &[(id, text.len())]);
        let glyphs = |line: &LineLayout| {
            line.runs
                .iter()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(move |glyph| (run.font_id, glyph.id, glyph.index, glyph.position))
                })
                .collect::<Vec<_>>()
        };
        for (cut, _) in text.char_indices().skip(1) {
            let parts = lay_out(&system, text, &[(id, cut), (id, text.len() - cut)]);
            assert_eq!(glyphs(&parts), glyphs(&whole), "{text:?} cut at {cut}");
            assert_eq!(parts.width, whole.width, "{text:?} cut at {cut}");
        }
    }
}

/// A mark stacked on another is raised above it, and a raised glyph's y is negative: GPUI paints a
/// glyph at the baseline plus its y, downward, where Core Text measures y upward.
#[test]
fn a_stacked_mark_is_raised() {
    let (system, id) = text_system();
    for text in ["a\u{301}\u{301}", "x\u{302}\u{302}\u{302}"] {
        let line = lay_out(&system, text, &[(id, text.len())]);
        let ys: Vec<f32> = line
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter().map(|glyph| f32::from(glyph.position.y)))
            .collect();
        assert!(
            ys[0] == 0. && ys.windows(2).skip(1).all(|pair| pair[1] < pair[0]),
            "{text:?}: each mark after the first is raised above the one before, the glyphs' y \
             are {ys:?}"
        );
    }
}

/// A face Core Text names no file of, as the system's monospaced face (SF Mono, the family
/// `.AppleSystemUIFontMonospaced`) is, is read from its own tables into a font file that maps
/// each character to the glyph Core Text draws for it.
#[test]
fn a_face_with_no_file_is_read_from_its_tables() {
    let system = AppleTextSystem::new();
    let id = system
        .font_id(&font(".AppleSystemUIFontMonospaced"))
        .unwrap();
    let source = system
        .face_source(id)
        .expect("the system's monospaced face is read from its tables");
    assert_eq!(source.path, None);
    let face = ttf_parser::Face::parse((*source.data).as_ref(), source.index)
        .expect("the tables are written as a font file");
    for character in "Aspen {0}".chars() {
        assert_eq!(
            face.glyph_index(character).map(|glyph| u32::from(glyph.0)),
            system.glyph_for_char(id, character).map(|glyph| glyph.0),
            "{character:?}"
        );
    }
}
