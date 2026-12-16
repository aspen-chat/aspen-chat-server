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
/// kerned Latin, Hebrew with points, Arabic with marks and ligatures, both directions in one.
const LINES: [&str; 5] = [
    "AVATAR Wafer office",
    "שָׁלוֹם עוֹלָם",
    "بِسْمِ ٱللَّٰهِ لا",
    "Aspen أسبن 2026 shalom שלום",
    "e\u{301} n\u{303}o",
];

#[test]
fn each_glyph_is_where_its_pen_and_offset_put_it() {
    let (system, id) = text_system();
    for text in LINES {
        let line = lay_out(&system, text, &[(id, text.len())]);
        let mut total = 0.;
        for run in &line.runs {
            let metrics = run
                .glyphs
                .metrics()
                .unwrap_or_else(|| panic!("{text:?}: a run without metrics"));
            for (glyph, metrics) in run.glyphs.iter().zip(metrics) {
                total += f32::from(metrics.advance);
                // A glyph that advances the pen is a base, set at its pen.
                if metrics.advance > px(0.) {
                    let offset = f32::from(glyph.position.x - metrics.pen_x);
                    assert!(
                        offset.abs() < 0.01,
                        "{text:?}: glyph {:?} of byte {} is {offset} from its pen",
                        glyph.id,
                        glyph.index
                    );
                }
            }
        }
        assert!(
            (total - f32::from(line.width)).abs() < 0.01,
            "{text:?}: the advances come to {total}, the line is {:?}",
            line.width
        );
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
