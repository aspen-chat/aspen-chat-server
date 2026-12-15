//! The GPUI client's text, checked by machine against references that share none of its code,
//! over every case of `spec/text/corpus.json`, in the faces the app draws with: its own two and
//! the fallback chain `aspen_gpui::fonts` sets, then the system's faces as Linux's text system
//! (cosmic-text) finds them. Each check gathers every failure before it fails, and names the
//! case, what differs, and both answers.
//!
//! What a check finds that is not fixed yet is in `known.rs`, with its reason, so it fails when a
//! new failure appears and when a known one stops failing.

mod corpus;
mod known;
mod reference;

use aspen_gpui::fonts;
use corpus::{Case, Feature};
use gpui_kit::{
    FontId, LineLayout, TextRun, TextSystem, WindowTextSystem, WrappedLineLayout, black, px,
};
use gpui_renderer_wgpu::{CosmicTextSystem, FaceSource};
use known::Check;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

/// The size messages are drawn at, the TypeScript client's base text size.
const FONT_SIZE: f32 = 16.;

/// How far apart two positions may be and still be the same, in pixels: the two shapers round
/// differently, but well within this.
const POSITION_TOLERANCE: f32 = 0.02;

/// The widths cases that wrap are laid out at, in pixels: a phone's narrowest message column,
/// a thread panel's, and a wide one.
const WRAP_WIDTHS: [f32; 3] = [96., 160., 240.];

/// The app's text as Linux draws it: GPUI's text system over cosmic-text with the system's fonts,
/// Aspen's faces added, and text in Aspen's text face with the fallback chain behind it.
struct Stack {
    platform: Arc<CosmicTextSystem>,
    text: WindowTextSystem,
    faces: RefCell<BTreeMap<usize, FaceSource>>,
}

impl Stack {
    fn new() -> Self {
        // The family GPUI's Linux platform falls back to when one is missing; the app never asks
        // for one that is.
        let platform = Arc::new(CosmicTextSystem::new("IBM Plex Sans"));
        let text_system = Arc::new(TextSystem::new(platform.clone()));
        text_system.add_fonts(fonts::faces()).unwrap();
        Self {
            platform,
            text: WindowTextSystem::new(text_system),
            faces: RefCell::default(),
        }
    }

    fn runs(text: &str) -> Vec<TextRun> {
        vec![TextRun {
            len: text.len(),
            font: fonts::face(fonts::TEXT_FAMILY),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }]
    }

    fn line(&self, text: &str) -> Line {
        let layout = self
            .text
            .layout_line(text, px(FONT_SIZE), &Self::runs(text), None);
        Line::new(text, &layout)
    }

    fn wrapped(&self, text: &str, width: f32) -> Arc<WrappedLineLayout> {
        let mut lines = self
            .text
            .shape_text(
                text.to_owned().into(),
                px(FONT_SIZE),
                &Self::runs(text),
                Some(px(width)),
                None,
            )
            .unwrap();
        assert_eq!(lines.len(), 1, "the corpus holds no line breaks");
        lines.remove(0).layout.clone()
    }

    fn face(&self, font: FontId) -> FaceSource {
        self.faces
            .borrow_mut()
            .entry(font.0)
            .or_insert_with(|| {
                self.platform
                    .face_source(font)
                    .unwrap_or_else(|| panic!("the text system made {font:?}"))
            })
            .clone()
    }
}

/// One glyph of GPUI's layout, in the order it is drawn, left to right.
#[derive(Debug, Clone)]
struct Glyph {
    font: FontId,
    id: u32,
    /// The byte its cluster starts at.
    index: usize,
    x: f32,
    y: f32,
}

/// A line as GPUI lays it out, and its clusters: each byte's cluster is the last cluster start at
/// or before it.
struct Line {
    glyphs: Vec<Glyph>,
    cluster_starts: Vec<usize>,
}

impl Line {
    fn new(text: &str, layout: &LineLayout) -> Self {
        let glyphs: Vec<Glyph> = layout
            .runs
            .iter()
            .flat_map(|run| {
                run.glyphs.iter().map(|glyph| Glyph {
                    font: run.font_id,
                    id: glyph.id.0,
                    index: glyph.index,
                    x: glyph.position.x.into(),
                    y: glyph.position.y.into(),
                })
            })
            .collect();
        let mut cluster_starts: Vec<usize> = glyphs.iter().map(|glyph| glyph.index).collect();
        cluster_starts.sort_unstable();
        cluster_starts.dedup();
        assert!(
            cluster_starts.first().is_none_or(|&start| start == 0) && !text.is_empty(),
            "the line's first cluster starts its text"
        );
        Self {
            glyphs,
            cluster_starts,
        }
    }

    /// The cluster holding the byte at `index`, as the byte it starts at.
    fn cluster_of(&self, index: usize) -> usize {
        let at = self.cluster_starts.partition_point(|&start| start <= index);
        self.cluster_starts[at - 1]
    }

    /// Where the cluster starting at `start` ends.
    fn cluster_end(&self, start: usize, text: &str) -> usize {
        let at = self.cluster_starts.partition_point(|&s| s <= start);
        self.cluster_starts.get(at).copied().unwrap_or(text.len())
    }

    /// The face each cluster is drawn in, by its start.
    fn cluster_fonts(&self) -> BTreeMap<usize, FontId> {
        let mut fonts = BTreeMap::new();
        for glyph in &self.glyphs {
            fonts.entry(glyph.index).or_insert(glyph.font);
        }
        fonts
    }
}

/// The failures of one check, each named by its case, gathered so that one run says all of them.
#[derive(Default)]
struct Report {
    check: Option<Check>,
    failures: BTreeMap<String, Vec<String>>,
}

impl Report {
    fn new(check: Check) -> Self {
        Self {
            check: Some(check),
            ..Default::default()
        }
    }

    fn fail(&mut self, case: &Case, what: String) {
        self.failures.entry(case.id.clone()).or_default().push(what);
    }

    /// Fails unless the cases that failed are those `known` lists for this check.
    fn finish(self) {
        let check = self.check.expect("a report is made for a check");
        let known = known::failing(check);
        let mut message = String::new();
        for (case, failures) in &self.failures {
            if known.contains(case.as_str()) {
                continue;
            }
            writeln!(message, "\n{case}:").unwrap();
            for failure in failures {
                writeln!(message, "  {failure}").unwrap();
            }
        }
        for case in known {
            if !self.failures.contains_key(case) {
                writeln!(
                    message,
                    "\n{case} passes now: take it out of known.rs's {check:?}"
                )
                .unwrap();
            }
        }
        assert!(message.is_empty(), "{check:?}:{message}");
        // What is known still prints, so a run shows it.
        for (case, failures) in &self.failures {
            println!("known, {check:?}, {case}:");
            for failure in failures {
                println!("  {failure}");
            }
        }
    }
}

fn describe(text: &str, range: Range<usize>) -> String {
    let codes: Vec<String> = text[range.clone()]
        .chars()
        .map(|character| format!("U+{:04X}", character as u32))
        .collect();
    format!("{range:?} {:?} ({})", &text[range], codes.join(" "))
}

/// GPUI shapes each run of one face, direction, and script as HarfBuzz shapes it in the same face:
/// the same glyphs, the same clusters, and the same positions.
#[test]
fn shaping_matches_harfbuzz() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Shaping);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line(text);
        let bidi = reference::Bidi::new(text);
        for (range, font, rtl) in items(text, &line, &bidi) {
            let face = stack.face(font);
            let expected = reference::shape(&face, text, range.clone(), rtl, FONT_SIZE);
            let actual: Vec<&Glyph> = line
                .glyphs
                .iter()
                .filter(|glyph| range.contains(&glyph.index))
                .collect();
            if let Some(difference) = compare(&expected, &actual) {
                report.fail(
                    &case,
                    format!(
                        "{} in {} ({}): {difference}\n    GPUI:     {}\n    HarfBuzz: {}",
                        describe(text, range.clone()),
                        face.family,
                        if rtl { "rtl" } else { "ltr" },
                        format_glyphs(actual.iter().map(|g| (g.id, g.index, g.x, g.y))),
                        format_glyphs(expected.iter().map(|g| (g.id, g.cluster, g.x, g.y))),
                    ),
                );
            }
        }
    }
    report.finish();
}

/// The text's items: the runs of one face, one direction, and one script, as the byte range, the
/// face, and whether it runs right to left.
fn items(text: &str, line: &Line, bidi: &reference::Bidi) -> Vec<(Range<usize>, FontId, bool)> {
    let fonts = line.cluster_fonts();
    let mut cuts = BTreeSet::from([0, text.len()]);
    for (range, _) in reference::script_runs(text) {
        cuts.insert(range.start);
    }
    let mut previous: Option<(FontId, bool)> = None;
    for (index, _) in text.char_indices() {
        let cluster = line.cluster_of(index);
        let key = (fonts[&cluster], bidi.level(index).is_rtl());
        if previous.is_some_and(|previous| previous != key) {
            cuts.insert(cluster);
        }
        previous = Some(key);
    }
    let cuts: Vec<usize> = cuts.into_iter().collect();
    cuts.windows(2)
        .map(|pair| {
            let range = pair[0]..pair[1];
            let start = line.cluster_of(range.start);
            (range, fonts[&start], bidi.level(start).is_rtl())
        })
        .collect()
}

/// The first way GPUI's glyphs differ from HarfBuzz's, or `None` where they agree.
fn compare(expected: &[reference::Glyph], actual: &[&Glyph]) -> Option<String> {
    let ids = |glyphs: Vec<(u32, usize)>| glyphs;
    let expected_ids = ids(expected.iter().map(|g| (g.id, g.cluster)).collect());
    let actual_ids = ids(actual.iter().map(|g| (g.id, g.index)).collect());
    if expected_ids != actual_ids {
        return Some("the glyphs or their clusters differ".to_owned());
    }
    let (Some(first_expected), Some(first_actual)) = (expected.first(), actual.first()) else {
        return None;
    };
    for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
        let expected_x = expected.x - first_expected.x;
        let actual_x = actual.x - first_actual.x;
        let expected_y = expected.y - first_expected.y;
        let actual_y = actual.y - first_actual.y;
        if (expected_x - actual_x).abs() > POSITION_TOLERANCE
            || (expected_y - actual_y).abs() > POSITION_TOLERANCE
        {
            return Some(format!(
                "glyph {index} (id {}) is at ({actual_x:.2}, {actual_y:.2}), not ({expected_x:.2}, {expected_y:.2})",
                actual.id
            ));
        }
    }
    None
}

fn format_glyphs(glyphs: impl Iterator<Item = (u32, usize, f32, f32)>) -> String {
    glyphs
        .map(|(id, cluster, x, y)| format!("{id}@{cluster}({x:.2},{y:.2})"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every character a face on the machine draws is drawn, never as the face's .notdef box.
#[test]
fn nothing_is_drawn_as_notdef() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Notdef);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line(text);
        let missing: BTreeSet<usize> = line
            .glyphs
            .iter()
            .filter(|glyph| glyph.id == 0)
            .map(|glyph| glyph.index)
            .collect();
        for start in missing {
            let end = line.cluster_end(start, text);
            let face = stack.face(line.cluster_fonts()[&start]);
            report.fail(
                &case,
                format!("{} is drawn as .notdef in {}", describe(text, start..end), face.family),
            );
        }
    }
    report.finish();
}
