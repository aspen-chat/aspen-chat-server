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
use gpui_kit::{FontId, LineLayout, TextRun, TextSystem, WindowTextSystem, WrappedLine, black, px};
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

    fn wrapped(&self, text: &str, width: f32) -> WrappedLine {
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
        lines.remove(0)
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

/// One glyph of GPUI's layout, in the order its run gives it: by cluster, in either direction.
#[derive(Debug, Clone)]
struct Glyph {
    font: FontId,
    id: u32,
    /// The byte its cluster starts at.
    index: usize,
    x: f32,
    y: f32,
    /// Where its pen starts, where the text system gave it, or else its position.
    pen: f32,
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
                run.glyphs.iter().enumerate().map(|(ix, glyph)| Glyph {
                    font: run.font_id,
                    id: glyph.id.0,
                    index: glyph.index,
                    x: glyph.position.x.into(),
                    y: glyph.position.y.into(),
                    pen: run
                        .glyphs
                        .metrics()
                        .map_or(glyph.position.x, |metrics| metrics[ix].pen_x)
                        .into(),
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
    format!("{range:?} {:?} ({})", &text[range.clone()], codes.join(" "))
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
            if let Some(difference) = compare(text, range.clone(), &expected, &actual) {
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

/// The first way GPUI's glyphs differ from HarfBuzz's, or `None` where they agree. The order glyphs
/// come in is not compared (HarfBuzz gives a run's left to right, GPUI by cluster, and the bidi and
/// caret checks hold what order decides); each side's are put in one order, by cluster, glyph, and
/// position from that side's leftmost inked glyph's pen position, and compared glyph by glyph. A
/// glyph of a cluster that draws no ink ([`reference::is_inkless`]) is compared but not its place,
/// which cannot be seen: harfrust and HarfBuzz 11 order a right-to-left space and the joiner after
/// it differently, both drawn with the space glyph. Its advance is still held, by where the inked
/// glyphs after it sit.
fn compare(
    text: &str,
    range: Range<usize>,
    expected: &[reference::Glyph],
    actual: &[&Glyph],
) -> Option<String> {
    type Placed = (usize, u32, f32, f32, bool);
    let starts: BTreeSet<usize> = expected.iter().map(|glyph| glyph.cluster).collect();
    let inkless = |cluster: usize| {
        let end = starts
            .range(cluster + 1..)
            .next()
            .copied()
            .unwrap_or(range.end);
        reference::is_inkless(&text[cluster..end])
    };
    let sorted = |glyphs: Vec<(usize, u32, f32, f32)>| -> Vec<Placed> {
        let mut glyphs: Vec<Placed> = glyphs
            .into_iter()
            .map(|(cluster, id, x, y)| (cluster, id, x, y, inkless(cluster)))
            .collect();
        let left = glyphs
            .iter()
            .filter(|glyph| !glyph.4)
            .map(|glyph| glyph.2)
            .fold(f32::INFINITY, f32::min);
        for glyph in &mut glyphs {
            glyph.2 -= left;
        }
        glyphs.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        glyphs
    };
    let expected = sorted(
        expected
            .iter()
            .map(|g| (g.cluster, g.id, g.x, g.y))
            .collect(),
    );
    let actual = sorted(actual.iter().map(|g| (g.index, g.id, g.x, g.y)).collect());
    let ids =
        |glyphs: &[Placed]| -> Vec<(usize, u32)> { glyphs.iter().map(|g| (g.0, g.1)).collect() };
    if ids(&expected) != ids(&actual) {
        return Some("the glyphs or their clusters differ".to_owned());
    }
    for (expected, actual) in expected.iter().zip(&actual).filter(|(glyph, _)| !glyph.4) {
        if (expected.2 - actual.2).abs() > POSITION_TOLERANCE
            || (expected.3 - actual.3).abs() > POSITION_TOLERANCE
        {
            return Some(format!(
                "glyph {}@{} is at ({:.2}, {:.2}), not ({:.2}, {:.2})",
                actual.1, actual.0, actual.2, actual.3, expected.2, expected.3
            ));
        }
    }
    None
}

/// How far a cluster may sit from where the order of its neighbours puts it, in pixels: well under
/// any cluster's width, well over rounding.
const ORDER_TOLERANCE: f32 = 0.5;

/// Each cluster's advance as HarfBuzz shapes it, by its start: a measure of the line that does not
/// come from GPUI's positions, which the order checks judge.
fn advances(
    text: &str,
    line: &Line,
    bidi: &reference::Bidi,
    stack: &Stack,
) -> BTreeMap<usize, f32> {
    let mut advances: BTreeMap<usize, f32> = line
        .cluster_starts
        .iter()
        .map(|&start| (start, 0.))
        .collect();
    for (range, font, rtl) in items(text, line, bidi) {
        for glyph in reference::shape(&stack.face(font), text, range, rtl, FONT_SIZE) {
            *advances.get_mut(&line.cluster_of(glyph.cluster)).unwrap() += glyph.advance;
        }
    }
    advances
}

/// The clusters of `range`, a run of whole clusters, in the order UAX #9 draws them left to right.
fn visual_clusters(line: &Line, bidi: &reference::Bidi, range: Range<usize>) -> Vec<usize> {
    let mut clusters: Vec<usize> = Vec::new();
    for index in bidi.visual_order(range) {
        let cluster = line.cluster_of(index);
        if clusters.last() != Some(&cluster) {
            clusters.push(cluster);
        }
    }
    clusters
}

/// Where each cluster of `glyphs` starts on the left, by its start: its leftmost glyph's pen.
fn lefts(glyphs: &[Glyph]) -> BTreeMap<usize, f32> {
    let mut lefts = BTreeMap::new();
    for glyph in glyphs {
        let left = lefts.entry(glyph.index).or_insert(f32::INFINITY);
        *left = f32::min(*left, glyph.pen);
    }
    lefts
}

/// The first pair of clusters drawn out of the order `order` gives, or a cluster drawn in two
/// places: what is wrong, or `None`.
fn misordered(
    text: &str,
    line: &Line,
    order: &[usize],
    lefts: &BTreeMap<usize, f32>,
    advances: &BTreeMap<usize, f32>,
) -> Option<String> {
    let mut seen = BTreeSet::new();
    for &cluster in order {
        if !seen.insert(cluster) {
            let range = cluster..line.cluster_end(cluster, text);
            return Some(format!(
                "the cluster {} holds text of two directions, drawn apart",
                describe(text, range)
            ));
        }
    }
    // A cluster that takes no room (a joiner, a mark of its own) has no place to be out of.
    let placed: Vec<usize> = order
        .iter()
        .copied()
        .filter(|cluster| advances[cluster] >= ORDER_TOLERANCE)
        .collect();
    for pair in placed.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if lefts[&left] > lefts[&right] + ORDER_TOLERANCE {
            return Some(format!(
                "{} is drawn at {:.2}, right of {} at {:.2}, which UAX #9 puts after it",
                describe(text, left..line.cluster_end(left, text)),
                lefts[&left],
                describe(text, right..line.cluster_end(right, text)),
                lefts[&right],
            ));
        }
    }
    None
}

/// GPUI draws a line's clusters in the order UAX #9 (here `unicode-bidi` over ICU4X's classes)
/// reorders them to, the paragraph's direction set by its first strong letter.
#[test]
fn bidi_order_matches_uax9() {
    let stack = Stack::new();
    let mut report = Report::new(Check::BidiOrder);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line(text);
        let bidi = reference::Bidi::new(text);
        let advances = advances(text, &line, &bidi, &stack);
        let order = visual_clusters(&line, &bidi, 0..text.len());
        if let Some(wrong) = misordered(text, &line, &order, &lefts(&line.glyphs), &advances) {
            report.fail(&case, wrong);
        }
    }
    report.finish();
}

/// The rows of a wrapped line as GPUI paints them, aligned to the left (`paint_line`): each row
/// the glyphs from one wrap boundary to the next, placed from the boundary glyph's pen where the
/// text system gave glyph metrics, and from the glyph where it did not.
fn rows(text: &str, wrapped: &WrappedLine) -> Vec<Vec<Glyph>> {
    let layout = &wrapped.unwrapped_layout;
    let mut boundaries = wrapped.wrap_boundaries.iter().peekable();
    let mut rows = vec![Vec::new()];
    let mut anchor = 0.;
    for (run_ix, run) in layout.runs.iter().enumerate() {
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            let x: f32 = glyph.position.x.into();
            if boundaries
                .peek()
                .is_some_and(|boundary| boundary.run_ix == run_ix && boundary.glyph_ix == glyph_ix)
            {
                boundaries.next();
                rows.push(Vec::new());
                anchor = run
                    .glyphs
                    .metrics()
                    .map_or(x, |metrics| metrics[glyph_ix].pen_x.into());
            }
            let pen: f32 = run
                .glyphs
                .metrics()
                .map_or(glyph.position.x, |metrics| metrics[glyph_ix].pen_x)
                .into();
            rows.last_mut().unwrap().push(Glyph {
                font: run.font_id,
                id: glyph.id.0,
                index: glyph.index,
                x: x - anchor,
                y: glyph.position.y.into(),
                pen: pen - anchor,
            });
        }
    }
    assert!(rows.iter().all(|row| !row.is_empty()) || text.is_empty());
    rows
}

/// GPUI wraps text as a browser does. At each width, each row holds the next run of the text in
/// logical order, whole clusters of it; a row ends only where UAX #14 (with ICU's dictionaries for
/// Thai, Lao, Khmer, and Myanmar) allows a break, or within a word no row could hold, between its
/// graphemes; every row fits the width, spaces at its end aside; and each row's clusters are drawn
/// in the order UAX #9 reorders that row to.
#[test]
fn wrapping_matches_uax14_and_uax9() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Wrap);
    for case in corpus::cases() {
        if !case.features.contains(&Feature::Wrap) {
            continue;
        }
        let text = case.text.as_str();
        let line = stack.line(text);
        let bidi = reference::Bidi::new(text);
        let advances = advances(text, &line, &bidi, &stack);
        let opportunities: BTreeSet<usize> = reference::line_breaks(text).into_iter().collect();
        let graphemes: BTreeSet<usize> = reference::grapheme_starts(text).into_iter().collect();
        for width in WRAP_WIDTHS {
            let wrapped = stack.wrapped(text, width);
            let rows = rows(text, &wrapped);
            if let Some(wrong) = wrong_rows(
                text,
                &line,
                &bidi,
                &rows,
                width,
                &advances,
                &opportunities,
                &graphemes,
            ) {
                report.fail(&case, format!("at {width}px: {wrong}"));
            }
        }
    }
    report.finish();
}

/// What is wrong with `rows`, the first thing found, or `None`.
#[allow(clippy::too_many_arguments)]
fn wrong_rows(
    text: &str,
    line: &Line,
    bidi: &reference::Bidi,
    rows: &[Vec<Glyph>],
    width: f32,
    advances: &BTreeMap<usize, f32>,
    opportunities: &BTreeSet<usize>,
    graphemes: &BTreeSet<usize>,
) -> Option<String> {
    let mut start = 0;
    for (number, row) in rows.iter().enumerate() {
        let clusters: BTreeSet<usize> = row.iter().map(|glyph| glyph.index).collect();
        let Some(&first) = clusters.first() else {
            return Some(format!("row {number} is empty"));
        };
        if first != start {
            return Some(format!(
                "row {number} starts at {}, not at {start}, where the row before it ended",
                describe(text, first..line.cluster_end(first, text))
            ));
        }
        let end = line.cluster_end(*clusters.last().unwrap(), text);
        let expected: BTreeSet<usize> = line
            .cluster_starts
            .iter()
            .copied()
            .filter(|cluster| (start..end).contains(cluster))
            .collect();
        if clusters != expected {
            let stray = clusters.symmetric_difference(&expected).next().unwrap();
            return Some(format!(
                "row {number} ({}) is not one run of the text: {} is {}",
                describe(text, start..end),
                describe(text, *stray..line.cluster_end(*stray, text)),
                if clusters.contains(stray) {
                    "in it"
                } else {
                    "missing from it"
                },
            ));
        }
        if number > 0 && !opportunities.contains(&start) {
            let previous = rows[number - 1].iter().map(|g| g.index).min().unwrap();
            if !graphemes.contains(&start) {
                return Some(format!(
                    "row {number} starts inside a grapheme, at {}",
                    describe(text, start..end)
                ));
            }
            if let Some(&missed) = opportunities.range(previous + 1..start).next_back() {
                return Some(format!(
                    "row {number} starts within a word, at {}, where the row before could have \
                     ended at {missed}",
                    describe(text, start..end)
                ));
            }
        }
        let lefts = lefts(row);
        let order = visual_clusters(line, bidi, start..end);
        if let Some(wrong) = misordered(text, line, &order, &lefts, advances) {
            return Some(format!("row {number}: {wrong}"));
        }
        let inked = clusters.iter().filter(|&&cluster| {
            !text[cluster..line.cluster_end(cluster, text)]
                .trim()
                .is_empty()
        });
        let left = inked
            .clone()
            .map(|cluster| lefts[cluster])
            .fold(f32::INFINITY, f32::min);
        let right = inked
            .map(|cluster| lefts[cluster] + advances[cluster])
            .fold(f32::NEG_INFINITY, f32::max);
        if left < -ORDER_TOLERANCE || right > width + ORDER_TOLERANCE {
            return Some(format!(
                "row {number} ({}) is drawn from {left:.2} to {right:.2}, outside 0 to {width}",
                describe(text, start..end)
            ));
        }
        start = end;
    }
    (start != text.len()).then(|| format!("the rows end at {start}, not at the text's end"))
}

/// How far a mark's ink may reach past its base's and still be drawn on it, in pixels.
const MARK_TOLERANCE: f32 = 0.5;

/// Cases whose faces draw combining marks as glyphs of their own, so that the marks check fails
/// if it finds none there to judge. (Elsewhere a face may draw a letter and its marks as one
/// glyph, as Inclusive Sans draws é.)
const DRAWN_WITH_MARKS: [&str; 8] = [
    "latin-stacked-marks",
    "marks-from-fallback",
    "marks-in-mixed-faces",
    "arabic-harakat",
    "hebrew-niqqud",
    "thai",
    "tibetan",
    "devanagari-conjuncts",
];

/// Marks written beside their letter rather than on it: holam, a dot at its letter's upper left.
const BESIDE_THEIR_BASE: [char; 1] = ['\u{05B9}'];

/// Every combining mark that takes no room of its own (a glyph its face's GDEF classes as a mark,
/// to which HarfBuzz gives no advance; spacing vowel signs are drawn beside their consonant) is
/// drawn on its base: in the same cluster as a base glyph, its ink overlapping the base's across.
/// A mark drawn from a face other than its base's, and so after it, fails here, as does one whose
/// face has no anchor to attach it to its base by.
#[test]
fn marks_sit_on_their_bases() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Marks);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line(text);
        let bidi = reference::Bidi::new(text);
        let mut nonspacing: BTreeSet<(usize, u32)> = BTreeSet::new();
        for (range, font, rtl) in items(text, &line, &bidi) {
            for glyph in reference::shape(&stack.face(font), text, range, rtl, FONT_SIZE) {
                if glyph.advance == 0. {
                    nonspacing.insert((glyph.cluster, glyph.id));
                }
            }
        }
        type Marks = Vec<(u32, f32, f32, String)>;
        let mut clusters: BTreeMap<usize, (Vec<(f32, f32)>, Marks, bool)> = BTreeMap::new();
        for glyph in &line.glyphs {
            let source = stack.face(glyph.font);
            let mut face = ttf_parser::Face::parse((*source.data).as_ref(), source.index).unwrap();
            if source.has_weight_axis {
                face.set_variation(
                    ttf_parser::Tag::from_bytes(b"wght"),
                    f32::from(source.weight),
                );
            }
            let scale = FONT_SIZE / f32::from(face.units_per_em());
            let id = ttf_parser::GlyphId(glyph.id as u16);
            let ink = face.glyph_bounding_box(id).map(|bounds| {
                (
                    glyph.x + f32::from(bounds.x_min) * scale,
                    glyph.x + f32::from(bounds.x_max) * scale,
                )
            });
            let beside = BESIDE_THEIR_BASE
                .iter()
                .any(|&mark| face.glyph_index(mark) == Some(id));
            let (bases, marks, has_base) = clusters.entry(glyph.index).or_default();
            if face.tables().gdef.and_then(|gdef| gdef.glyph_class(id))
                == Some(ttf_parser::gdef::GlyphClass::Mark)
                && nonspacing.contains(&(glyph.index, glyph.id))
            {
                if let Some((left, right)) = ink.filter(|_| !beside) {
                    marks.push((glyph.id, left, right, source.family.clone()));
                }
            } else {
                *has_base = true;
                bases.push(ink.unwrap_or((glyph.x, glyph.x)));
            }
        }
        let examined: usize = clusters.values().map(|(_, marks, _)| marks.len()).sum();
        if examined == 0 && DRAWN_WITH_MARKS.contains(&case.id.as_str()) {
            report.fail(&case, "none of its marks was drawn as one".to_owned());
        }
        for (cluster, (bases, marks, has_base)) in clusters {
            let range = cluster..line.cluster_end(cluster, text);
            if !has_base {
                if !marks.is_empty() {
                    report.fail(
                        &case,
                        format!("{} has marks and no base", describe(text, range)),
                    );
                }
                continue;
            }
            let left = bases.iter().map(|b| b.0).fold(f32::INFINITY, f32::min);
            let right = bases.iter().map(|b| b.1).fold(f32::NEG_INFINITY, f32::max);
            for (id, mark_left, mark_right, family) in marks {
                if mark_right < left - MARK_TOLERANCE || mark_left > right + MARK_TOLERANCE {
                    report.fail(
                        &case,
                        format!(
                            "{}: mark glyph {id} of {family} is inked from {mark_left:.2} to \
                             {mark_right:.2}, off its base's {left:.2} to {right:.2}",
                            describe(text, range.clone())
                        ),
                    );
                }
            }
        }
    }
    report.finish();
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
                format!(
                    "{} is drawn as .notdef in {}",
                    describe(text, start..end),
                    face.family
                ),
            );
        }
    }
    report.finish();
}
