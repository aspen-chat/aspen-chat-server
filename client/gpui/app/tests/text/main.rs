//! The GPUI client's text, checked by machine against references that share none of its code,
//! over every case of `spec/text/corpus.json`, in the faces the app draws with: its own two and
//! the fallback chain `aspen_gpui::fonts` sets, then the system's faces as the cosmic-text text
//! system finds them (`platform`, which every platform shapes with). Each check gathers every
//! failure before it fails, and names the case, what differs, and both answers. On macOS, `seam`
//! holds that Core Text draws the glyphs the shaping chose.
//!
//! What a check finds that is not fixed yet is in `known.rs`, with its reason, so it fails when a
//! new failure appears and when a known one stops failing.

mod carets;
mod corpus;
mod known;
mod platform;
mod reference;
#[cfg(target_os = "macos")]
mod seam;

use aspen_client_core::font_library;
use aspen_gpui::fonts::{self, FontRole};
use corpus::{Case, Feature};
use gpui_kit::{
    Font, FontBytes, FontId, LineLayout, PlatformTextSystem, RunSpacing, ShapedLine, TextRun,
    TextSystem, WindowTextSystem, WrappedLine, black, px,
};
use icu_properties::CodePointSetData;
use known::{Check, Where};
use platform::{FaceSource, Platform};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;
use std::task::Poll;

/// The size messages are drawn at, the TypeScript client's base text size.
const FONT_SIZE: f32 = 16.;

/// How far apart two positions may be and still be the same, in pixels: the two shapers round
/// differently, but well within this.
const POSITION_TOLERANCE: f32 = 0.02;

/// The widths cases that wrap are laid out at, in pixels: a phone's narrowest message column,
/// a thread panel's, and a wide one.
const WRAP_WIDTHS: [f32; 3] = [96., 160., 240.];

/// The app's text as this platform draws it: GPUI's text system over the platform's with the
/// system's fonts, Aspen's faces added, and text in the font of `role` with the fallback chain
/// behind it.
struct Stack {
    platform: Arc<Platform>,
    text: WindowTextSystem,
    faces: RefCell<BTreeMap<usize, FaceSource>>,
    role: FontRole,
    /// The alias of the family chosen for `role`, and its upright face, where one is.
    chosen: Option<(String, &'static [u8])>,
}

/// The face the reader chooses for text in the checks of a chosen font: Intel One Mono (OFL), a
/// face that draws Latin, and only some of it, in a design of its own, so Inclusive Sans and the
/// bundled faces draw the rest.
const CHOSEN_FACES: [&[u8]; 2] = [
    include_bytes!("../../../fonts/intelonemono/IntelOneMono[wght].ttf"),
    include_bytes!("../../../fonts/intelonemono/IntelOneMono-Italic[wght].ttf"),
];

impl Stack {
    /// Text in Aspen's text face, none chosen.
    fn new() -> Self {
        let platform = platform::new();
        let text_system = Arc::new(TextSystem::new(platform.clone()));
        text_system.add_fonts(fonts::faces()).unwrap();
        fonts::add_bundled(|faces| text_system.add_lazy_fonts(faces))
            .expect("the faces the TypeScript client ships are in client/packages/app");
        Self {
            platform,
            text: WindowTextSystem::new(text_system),
            faces: RefCell::default(),
            role: FontRole::Text,
            chosen: None,
        }
    }

    /// Text in a family the reader chose ([`CHOSEN_FACES`]), registered as the font library
    /// registers it: under an alias of its own, never drawn by the text system's own fallback.
    fn chosen() -> Self {
        let platform = platform::new();
        let text_system = Arc::new(TextSystem::new(platform.clone()));
        text_system.add_fonts(fonts::faces()).unwrap();
        fonts::add_bundled(|faces| text_system.add_lazy_fonts(faces))
            .expect("the faces the TypeScript client ships are in client/packages/app");
        let alias = font_library::alias(1);
        let added = text_system.add_fonts_as(
            &alias,
            CHOSEN_FACES.iter().map(|face| face.to_vec()).collect(),
        );
        assert_eq!(added, CHOSEN_FACES.len(), "every chosen face is registered");
        Self {
            platform,
            text: WindowTextSystem::new(text_system),
            faces: RefCell::default(),
            role: FontRole::Text,
            chosen: Some((alias, CHOSEN_FACES[0])),
        }
    }

    /// Code in Aspen's code face, none chosen.
    fn code() -> Self {
        Self {
            role: FontRole::Code,
            ..Self::new()
        }
    }

    /// The font the stack draws in, for a reader of `locale`.
    fn font(&self, locale: &str) -> Font {
        fonts::font_for(
            self.role,
            self.chosen.as_ref().map(|(alias, _)| alias.as_str()),
            locale,
        )
    }

    fn runs(&self, text: &str) -> Vec<TextRun> {
        vec![TextRun {
            len: text.len(),
            font: self.font(&aspen_client_core::i18n::shown().locale),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
            spacing: RunSpacing::default(),
        }]
    }

    fn line(&self, text: &str) -> Line {
        let layout = self
            .text
            .layout_line(text, px(FONT_SIZE), &self.runs(text), None);
        Line::new(text, &layout)
    }

    /// `text` on one line in the stack's font, its fallbacks those of a reader of `locale`.
    fn line_for(&self, text: &str, locale: &str) -> Line {
        let runs = [TextRun {
            font: self.font(locale),
            ..self.runs(text).remove(0)
        }];
        let layout = self.text.layout_line(text, px(FONT_SIZE), &runs, None);
        Line::new(text, &layout)
    }

    fn shaped(&self, text: &str) -> ShapedLine {
        self.text.shape_line(
            text.to_owned().into(),
            px(FONT_SIZE),
            &self.runs(text),
            None,
        )
    }

    fn wrapped(&self, text: &str, width: f32) -> WrappedLine {
        let mut lines = self
            .text
            .shape_text(
                text.to_owned().into(),
                px(FONT_SIZE),
                &self.runs(text),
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

/// The size `face` is drawn at in text of [`FONT_SIZE`]: larger for a face the TypeScript client
/// draws larger than the text around it, as CSS's `size-adjust` draws the emoji face.
fn size_in(face: &FaceSource) -> f32 {
    FONT_SIZE
        * fonts::bundled_faces()
            .iter()
            .find(|bundled| bundled.family == face.family)
            .map_or(1., |bundled| bundled.size_adjust)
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
    /// The families that drew each case, where the check records them ([`Report::drawn`]).
    families: BTreeMap<String, BTreeSet<String>>,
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

    /// Records the families that drew `line` of `case`, which decide whether a failure known
    /// where a system face draws the case ([`Where::DrawnBy`]) is expected.
    fn drawn(&mut self, case: &Case, stack: &Stack, line: &Line) {
        let families = line
            .glyphs
            .iter()
            .map(|glyph| stack.face(glyph.font).family);
        self.families
            .entry(case.id.clone())
            .or_default()
            .extend(families);
    }

    /// Fails unless the cases that failed are those `known` lists for this check, where it says.
    fn finish(self) {
        let check = self.check.expect("a report is made for a check");
        let known: BTreeSet<&str> = known::failing(check)
            .into_iter()
            .filter(|(case, at)| match at {
                Where::Everywhere => true,
                Where::DrawnBy(family) => self
                    .families
                    .get(*case)
                    .unwrap_or_else(|| {
                        panic!("{check:?} records no families, which {case}'s known failure needs")
                    })
                    .contains(*family),
            })
            .map(|(case, _)| case)
            .collect();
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

/// This platform's text system draws the faces the TypeScript client ships exactly where the build
/// credits them on the attributions page (`aspen_attributions::draws_fallback_fonts`), which also
/// decides whether the app gives them to it (`fonts::install`).
#[test]
fn the_faces_drawn_are_the_faces_credited() {
    let os = std::env::consts::OS;
    assert_eq!(
        platform::new().add_lazy_fonts(Vec::new()),
        aspen_attributions::draws_fallback_fonts(os),
        "{os}'s text system reads lazy faces where, and only where, the build credits them",
    );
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
            let expected = reference::shape(&face, text, range.clone(), rtl, size_in(&face));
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

/// The text's items: the runs of one face, one embedding level, and one script, as the byte range,
/// the face, and whether it runs right to left. Text either side of a level's end can share its
/// direction and still stand apart, as a name in an isolate and the words after it do.
fn items(text: &str, line: &Line, bidi: &reference::Bidi) -> Vec<(Range<usize>, FontId, bool)> {
    let fonts = line.cluster_fonts();
    let mut cuts = BTreeSet::from([0, text.len()]);
    for (range, _) in reference::script_runs(text) {
        cuts.insert(range.start);
    }
    let mut previous = None;
    for (index, _) in text.char_indices() {
        let cluster = line.cluster_of(index);
        let key = (fonts[&cluster], bidi.level(index));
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
        let face = stack.face(font);
        for glyph in reference::shape(&face, text, range, rtl, size_in(&face)) {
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
/// Thai, Lao, Khmer, and Myanmar, and none after a slash before ASCII, as Chromium has it:
/// `reference::line_breaks`) allows a break, or within a word no row could hold, between its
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
/// or in a face that classes no glyphs, as Apple's system faces class none, the glyph of a
/// nonspacing mark's character, as HarfBuzz classes it there; to which HarfBuzz gives no advance;
/// spacing vowel signs are drawn beside their consonant) is
/// drawn on its base: in the same cluster as a base glyph, its ink overlapping the base's across.
/// A mark drawn from a face other than its base's, and so after it, fails here, as does one whose
/// face has no anchor to attach it to its base by.
#[test]
fn marks_sit_on_their_bases() {
    let stack = Stack::new();
    let prepended = CodePointSetData::new::<icu_properties::props::PrependedConcatenationMark>();
    let categories =
        icu_properties::CodePointMapData::<icu_properties::props::GeneralCategory>::new();
    let mut report = Report::new(Check::Marks);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line(text);
        report.drawn(&case, &stack, &line);
        let bidi = reference::Bidi::new(text);
        let mut nonspacing: BTreeSet<(usize, u32)> = BTreeSet::new();
        for (range, font, rtl) in items(text, &line, &bidi) {
            let face = stack.face(font);
            for glyph in reference::shape(&face, text, range, rtl, size_in(&face)) {
                if glyph.advance == 0. {
                    nonspacing.insert((glyph.cluster, glyph.id));
                }
            }
        }
        type Marks = Vec<(u32, f32, f32, String)>;
        // Each cluster's bases' inks, left and right, its marks, and whether it has a base.
        type Cluster = (Vec<(f32, f32)>, Marks, bool);
        let mut clusters: BTreeMap<usize, Cluster> = BTreeMap::new();
        for glyph in &line.glyphs {
            let source = stack.face(glyph.font);
            let face = parse(&source);
            let scale = size_in(&source) / f32::from(face.units_per_em());
            let id = ttf_parser::GlyphId(glyph.id as u16);
            let ink = outline_bounds(&face, id).map(|bounds| {
                (
                    glyph.x + f32::from(bounds.x_min) * scale,
                    glyph.x + f32::from(bounds.x_max) * scale,
                )
            });
            let beside = BESIDE_THEIR_BASE
                .iter()
                .any(|&mark| face.glyph_index(mark) == Some(id));
            let is_mark = match face.tables().gdef.filter(|gdef| gdef.has_glyph_classes()) {
                Some(gdef) => gdef.glyph_class(id) == Some(ttf_parser::gdef::GlyphClass::Mark),
                None => text[glyph.index..line.cluster_end(glyph.index, text)]
                    .chars()
                    .any(|character| {
                        categories.get(character)
                            == icu_properties::props::GeneralCategory::NonspacingMark
                            && face.glyph_index(character) == Some(id)
                    }),
            };
            let (bases, marks, has_base) = clusters.entry(glyph.index).or_default();
            if is_mark && nonspacing.contains(&(glyph.index, glyph.id)) {
                if let Some((left, right)) = ink.filter(|_| !beside) {
                    marks.push((glyph.id, left, right, source.family.clone()));
                }
            } else {
                *has_base = true;
                bases.push(ink.unwrap_or((glyph.x, glyph.x)));
            }
        }
        let graphemes = reference::grapheme_starts(text);
        let examined: usize = clusters.values().map(|(_, marks, _)| marks.len()).sum();
        if examined == 0 && DRAWN_WITH_MARKS.contains(&case.id.as_str()) {
            report.fail(&case, "none of its marks was drawn as one".to_owned());
        }
        for (&cluster, (bases, marks, has_base)) in &clusters {
            let range = cluster..line.cluster_end(cluster, text);
            // A number after a sign that encloses it (U+06DD END OF AYAH) is one grapheme with
            // the sign (UAX #29's Prepend), its digits drawn small inside the sign in clusters of
            // their own: the sign is their base.
            let grapheme = graphemes[graphemes.partition_point(|&start| start <= cluster) - 1];
            let enclosing = text[grapheme..]
                .chars()
                .next()
                .is_some_and(|first| prepended.contains(first))
                .then(|| &clusters[&line.cluster_of(grapheme)])
                .filter(|(_, _, sign)| *sign);
            let bases = match enclosing {
                Some((sign, ..)) if !has_base => sign,
                _ => bases,
            };
            if !has_base && enclosing.is_none() {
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
            for &(id, mark_left, mark_right, ref family) in marks {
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

/// A cluster of spaces and format characters alone ([`reference::is_inkless`]) draws no ink: none
/// of its glyphs has an outline, a colour layer, or a picture in the face it is drawn in. A face
/// whose `unicode-range` holds such a character can draw it visibly (Noto Sans Mongolian draws a
/// narrow no-break space outside Mongolian as a dotted box), so a space the text face lacks is
/// drawn by HarfBuzz from that face's own space rather than taken from such a face.
#[test]
fn spaces_and_format_characters_draw_no_ink() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Ink);
    for case in corpus::cases() {
        for failure in inked(&stack, &case.text) {
            report.fail(&case, failure);
        }
    }
    report.finish();
}

/// Letters of each script a bundled face draws in, two of each, for a character between them to
/// be drawn in that script's face and shaped in its context.
const INK_CONTEXTS: [&str; 12] = [
    "ab", "бв", "مر", "של", "कम", "กข", "ᠮᠣ", "漢字", "かな", "한국", "ཀཁ", "ߒߞ",
];

/// No space or format character Unicode has draws ink, alone between two letters of each script
/// the bundled faces draw: every one, not only the corpus's, since any face whose `unicode-range`
/// holds one could hold a visible glyph for it.
#[test]
fn no_space_or_format_character_draws_ink_in_any_script() {
    use icu_properties::props::{DefaultIgnorableCodePoint, WhiteSpace};
    let stack = Stack::new();
    let white = CodePointSetData::new::<WhiteSpace>();
    let ignorable = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    let characters: BTreeSet<char> = white
        .iter_ranges()
        .chain(ignorable.iter_ranges())
        .flatten()
        .filter_map(char::from_u32)
        .filter(|&character| reference::is_inkless(&character.to_string()))
        .collect();
    assert!(characters.contains(&'\u{202F}') && characters.contains(&'\u{2060}'));
    let known: BTreeSet<(char, &str)> = known::inked_characters().into_iter().collect();
    let mut failures = Vec::new();
    let mut drawn_known = BTreeSet::new();
    let mut inked_known = BTreeSet::new();
    // A line feed ends a line before the text system lays one out, so is never drawn within one.
    for character in characters
        .into_iter()
        .filter(|&character| character != '\n')
    {
        for context in INK_CONTEXTS {
            let mut letters = context.chars();
            let first = letters.next().unwrap();
            let text = format!("{first}{character}{}", letters.as_str());
            for drawn in inkless_glyphs(&stack, &text) {
                let entry = known
                    .iter()
                    .find(|&&(known, family)| known == character && family == drawn.family);
                if let Some(&entry) = entry {
                    drawn_known.insert(entry);
                    if drawn.inked {
                        inked_known.insert(entry);
                    }
                } else if drawn.inked {
                    failures.push(drawn.failure(&text));
                }
            }
        }
    }
    for (character, family) in drawn_known.difference(&inked_known) {
        failures.push(format!(
            "{character:?} draws no ink in {family} now: take it out of known.rs's \
             inked_characters"
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A Mongolian suffix after a narrow no-break space is shaped with the word before it, as
/// Mongolian writes it: the space and the suffix in the Mongolian face with the word, drawn as
/// HarfBuzz shapes the whole in that face, never as a word of its own, whose first letter would
/// take the form that begins a word.
#[test]
fn a_mongolian_suffix_is_shaped_with_its_word() {
    let stack = Stack::new();
    let case = corpus::cases()
        .into_iter()
        .find(|case| case.id == "mongolian-suffix")
        .unwrap();
    let text = case.text.as_str();
    let word = 0..text.find(' ').unwrap();
    let suffix = text.find('\u{202F}').unwrap() + '\u{202F}'.len_utf8()..word.end;
    let line = stack.line(text);
    let glyphs: Vec<&Glyph> = line
        .glyphs
        .iter()
        .filter(|glyph| word.contains(&glyph.index))
        .collect();
    let face = stack.face(glyphs[0].font);
    assert_eq!(face.family, "Aspen Noto Sans Mongolian");
    assert!(
        glyphs.iter().all(|glyph| glyph.font == glyphs[0].font),
        "the word, its space, and its suffix are drawn in one face"
    );
    let ids = |glyphs: Vec<reference::Glyph>| glyphs.iter().map(|glyph| glyph.id).collect();
    let whole: Vec<u32> = ids(reference::shape(&face, text, word, false, FONT_SIZE));
    let apart: Vec<u32> = ids(reference::shape(
        &face,
        &text[suffix.clone()],
        0..suffix.len(),
        false,
        FONT_SIZE,
    ));
    assert!(
        !whole.ends_with(&apart),
        "the suffix is drawn alike with its word and apart, so this case shows nothing"
    );
    let drawn: Vec<u32> = glyphs.iter().map(|glyph| glyph.id).collect();
    assert_eq!(drawn, whole);
}

/// A glyph of a cluster that is spaces and format characters alone.
struct InklessGlyph {
    cluster: Range<usize>,
    id: u32,
    family: String,
    /// Whether the glyph has ink: an outline, a colour glyph, or a bitmap with a pixel inked.
    inked: bool,
}

impl InklessGlyph {
    fn failure(&self, text: &str) -> String {
        format!(
            "{} in {text:?} draws glyph {} of {}, which has ink",
            describe(text, self.cluster.clone()),
            self.id,
            self.family
        )
    }
}

/// The glyphs of the clusters of `text` that are spaces and format characters alone.
fn inkless_glyphs(stack: &Stack, text: &str) -> Vec<InklessGlyph> {
    let line = stack.line(text);
    let mut glyphs = Vec::new();
    for glyph in &line.glyphs {
        let end = line.cluster_end(glyph.index, text);
        if !reference::is_inkless(&text[glyph.index..end]) {
            continue;
        }
        let source = stack.face(glyph.font);
        let face = parse(&source);
        let id = ttf_parser::GlyphId(glyph.id as u16);
        let inked = outline_bounds(&face, id).is_some()
            || face.is_color_glyph(id)
            || face
                .glyph_raster_image(id, u16::MAX)
                .is_some_and(|image| raster_has_ink(&image));
        glyphs.push(InklessGlyph {
            cluster: glyph.index..end,
            id: glyph.id,
            family: source.family,
            inked,
        });
    }
    glyphs
}

/// Whether a face's bitmap of a glyph inks a pixel: a face may hold a blank bitmap for a space
/// (Geneva holds one for each size it has bitmaps of). One that cannot be read counts as ink.
fn raster_has_ink(image: &ttf_parser::RasterGlyphImage) -> bool {
    match image.format {
        ttf_parser::RasterImageFormat::PNG => image::load_from_memory(image.data)
            .map(|picture| picture.to_rgba8().pixels().any(|pixel| pixel[3] > 0))
            .unwrap_or(true),
        // Every other format is uncompressed, and a pixel of no ink is zero in each: a bit unset,
        // a grey of no coverage, or premultiplied BGRA of no alpha.
        ttf_parser::RasterImageFormat::BitmapMono
        | ttf_parser::RasterImageFormat::BitmapMonoPacked
        | ttf_parser::RasterImageFormat::BitmapGray2
        | ttf_parser::RasterImageFormat::BitmapGray2Packed
        | ttf_parser::RasterImageFormat::BitmapGray4
        | ttf_parser::RasterImageFormat::BitmapGray4Packed
        | ttf_parser::RasterImageFormat::BitmapGray8
        | ttf_parser::RasterImageFormat::BitmapPremulBgra32 => {
            image.data.iter().any(|&byte| byte != 0)
        }
    }
}

/// What draws ink of the clusters of `text` that are spaces and format characters alone.
fn inked(stack: &Stack, text: &str) -> Vec<String> {
    inkless_glyphs(stack, text)
        .into_iter()
        .filter(|glyph| glyph.inked)
        .map(|glyph| glyph.failure(text))
        .collect()
}

/// Readers' languages and the regional face each one's Han characters are drawn in, as the
/// TypeScript client's `:lang()` rules choose it (`fallbackFonts.ts`): a language that calls for
/// none, English or Spanish, gets Simplified Chinese's.
const HAN_READERS: [(&str, fonts::Han); 12] = [
    ("en", fonts::Han::Sc),
    ("es-419", fonts::Han::Sc),
    ("zh", fonts::Han::Sc),
    ("zh-CN", fonts::Han::Sc),
    ("zh-Hans", fonts::Han::Sc),
    ("zh-TW", fonts::Han::Tc),
    ("zh-Hant", fonts::Han::Tc),
    ("zh-HK", fonts::Han::Hk),
    ("zh-Hant-HK", fonts::Han::Hk),
    ("ja", fonts::Han::Jp),
    ("ja-JP", fonts::Han::Jp),
    ("ko", fonts::Han::Kr),
];

/// Every Han character is drawn in the regional face its reader's language calls for, through
/// the fallbacks `aspen_gpui::fonts` gives a reader of that language, never the one the system's
/// own fallback picks by the machine's language. Where that face lacks the character, as the
/// Traditional Chinese faces lack a character written only in Simplified Chinese, it is the next
/// in the reader's order that has it, as a browser given the TypeScript client's stylesheets
/// chooses: the face is found here from the slices' own character maps, read by `ttf-parser`.
#[test]
fn han_follows_the_readers_language() {
    let stack = Stack::new();
    let scripts = icu_properties::CodePointMapData::<icu_properties::props::Script>::new();
    let mut report = Report::new(Check::HanByLanguage);
    for case in corpus::cases() {
        if !case.features.contains(&Feature::HanByLanguage) {
            continue;
        }
        let text = case.text.as_str();
        for (locale, han) in HAN_READERS {
            let line = stack.line_for(text, locale);
            for (start, font) in line.cluster_fonts() {
                let end = line.cluster_end(start, text);
                if !text[start..end]
                    .chars()
                    .any(|c| scripts.get(c) == icu_properties::props::Script::Han)
                {
                    continue;
                }
                let character = text[start..].chars().next().unwrap();
                let expected = fonts::han_order(locale)
                    .into_iter()
                    .skip_while(|first| *first != han)
                    .find(|han| holds(han.family(), character))
                    .map_or("none of the regional faces", fonts::Han::family);
                let family = stack.face(font).family;
                if family != expected {
                    report.fail(
                        &case,
                        format!(
                            "for {locale}, {} is drawn in {family}, not {expected}",
                            describe(text, start..end),
                        ),
                    );
                }
            }
        }
    }
    report.finish();
}

/// Whether a bundled slice of `family` whose ranges hold `character` has a glyph for it.
fn holds(family: &str, character: char) -> bool {
    Coverage::default().holds(family, &[character])
}

/// What the faces the TypeScript client draws text in hold, as a browser given its stylesheets
/// finds it: Aspen's own two, a family the reader chose, and the system's monospace faces, each
/// whole, then each slice of a bundled family, which draws a character only where its
/// `unicode-range` holds it and its character map has it. Read with `ttf-parser`, from the files,
/// sharing nothing with how the text system chooses.
#[derive(Default)]
struct Coverage {
    read: RefCell<BTreeMap<usize, FontBytes>>,
    /// Families read whole, each by its upright face's file and index in it.
    whole: BTreeMap<String, (Vec<u8>, u32)>,
}

impl Coverage {
    /// What the faces `stack` falls back to hold.
    fn of(stack: &Stack) -> Self {
        let mut whole = BTreeMap::new();
        if let Some((alias, face)) = &stack.chosen {
            whole.insert(alias.clone(), (face.to_vec(), 0));
        }
        whole.insert(
            fonts::CODE_FAMILY.to_owned(),
            (fonts::faces()[2].to_vec(), 0),
        );
        if stack.role == FontRole::Code {
            for family in fonts::system_monospace() {
                let source = stack
                    .platform
                    .font_id(&gpui_kit::font(family.clone()))
                    .ok()
                    .and_then(|id| stack.platform.face_source(id))
                    .filter(|source| source.family == *family)
                    .unwrap_or_else(|| panic!("the text system has no face of {family}"));
                whole.insert(
                    family.clone(),
                    ((*source.data).as_ref().to_vec(), source.index),
                );
            }
        }
        Self {
            whole,
            ..Self::default()
        }
    }

    /// Whether one upright face of `family` holds every one of `characters`.
    fn holds(&self, family: &str, characters: &[char]) -> bool {
        let maps = |bytes: &[u8], index: u32| {
            let face = ttf_parser::Face::parse(bytes, index).unwrap();
            characters
                .iter()
                .all(|&character| face.glyph_index(character).is_some())
        };
        if family == fonts::TEXT_FAMILY {
            return maps(&fonts::faces()[0], 0);
        }
        if let Some((bytes, index)) = self.whole.get(family) {
            return maps(bytes, *index);
        }
        fonts::bundled_faces()
            .iter()
            .enumerate()
            .filter(|(_, face)| face.family == family && !face.italic)
            .filter(|(_, face)| {
                characters.iter().all(|&character| {
                    face.ranges
                        .iter()
                        .any(|range| range.contains(&u32::from(character)))
                })
            })
            .any(|(ix, face)| {
                let mut read = self.read.borrow_mut();
                let bytes = read.entry(ix).or_insert_with(|| match (face.load)() {
                    Poll::Ready(bytes) => bytes.unwrap(),
                    Poll::Pending => unreachable!("the desktop reads its faces at once"),
                });
                maps((**bytes).as_ref(), 0)
            })
    }
}

/// The families the TypeScript client's stack for `stack`'s text tries for a reader of `locale`,
/// before the system's: the family chosen, where one is; then for text (`--font-sans`) Inclusive
/// Sans, Noto Sans, the emoji face, and each script's face; for code (`--font-mono`) Intel One
/// Mono, the emoji face, the system's monospace faces, Noto Sans, and each script's face; then
/// the regional CJK faces in that reader's order.
fn typescript_stack(stack: &Stack, locale: &str) -> Vec<String> {
    let emoji = fonts::emoji_family();
    let noto = fonts::before_han();
    let after_own: Vec<String> = match stack.role {
        FontRole::Text => noto,
        FontRole::Code => std::iter::once(emoji.to_owned())
            .chain(fonts::system_monospace().iter().cloned())
            .chain(noto.into_iter().filter(|family| family != emoji))
            .collect(),
    };
    stack
        .chosen
        .iter()
        .map(|(alias, _)| alias.clone())
        .chain([fonts::own_family(stack.role).to_owned()])
        .chain(after_own)
        .chain(
            fonts::han_order(locale)
                .into_iter()
                .map(|han| han.family().to_owned()),
        )
        .collect()
}

/// Whether a grapheme asks to be drawn as an emoji: by variation selector 16, a skin tone, a
/// flag's regional indicators or tags, a keycap, or a character drawn as an emoji by default.
fn asks_for_emoji(grapheme: &str) -> bool {
    use icu_properties::props::{EmojiModifier, EmojiPresentation, RegionalIndicator};
    let presentation = CodePointSetData::new::<EmojiPresentation>();
    let modifier = CodePointSetData::new::<EmojiModifier>();
    let regional = CodePointSetData::new::<RegionalIndicator>();
    !grapheme.contains('\u{FE0E}')
        && grapheme.chars().any(|character| {
            matches!(
                character,
                '\u{FE0F}' | '\u{20E3}' | '\u{E0020}'..='\u{E007F}'
            ) || presentation.contains(character)
                || modifier.contains(character)
                || regional.contains(character)
        })
}

/// Each grapheme is drawn in the first face of the TypeScript client's stack that holds all of it
/// ([`Coverage`]): its own two, then the faces it ships, read from the same files, never a face
/// of the system's while one of those holds it. A grapheme that asks for an emoji is drawn in
/// the emoji face where that holds it, wherever the faces before it stand, and one that asks for
/// text in no colour face. Chromium, given the TypeScript client's stylesheets, chooses so
/// (`CSS.getPlatformFontsForNode` names the face it drew a node's text in).
#[test]
fn each_grapheme_is_drawn_in_the_face_the_typescript_client_chooses() {
    check_faces(&Stack::new(), Check::Faces);
}

/// With a family the reader chose, each grapheme is drawn in it where it holds all of it, and
/// otherwise in the face that draws it with none chosen: the chosen family never changes which
/// face draws what it lacks, as the TypeScript client's `--font-text-chosen` before its stack
/// never does.
#[test]
fn a_chosen_family_draws_what_it_holds_and_the_bundled_faces_the_rest() {
    let stack = Stack::chosen();
    let drawn = check_faces(&stack, Check::ChosenFaces);
    let (alias, _) = stack.chosen.as_ref().unwrap();
    assert!(
        drawn.contains_key(alias),
        "the chosen family drew nothing: {drawn:?}"
    );
    assert!(
        drawn.keys().any(|family| family != alias),
        "only the chosen family drew: {drawn:?}"
    );
}

/// Code falls back to the emoji face, then to the system's monospace faces before the
/// proportional Noto faces, as `styles.css`'s `--font-mono` lists them; on Linux, the family
/// fontconfig resolves `monospace` to.
#[test]
fn code_falls_back_to_the_systems_monospace_faces_before_the_noto_faces() {
    let monospace = fonts::system_monospace();
    assert!(
        !monospace.is_empty(),
        "fontconfig resolves `monospace` to no face this text system can read"
    );
    let stack = Stack::code();
    let drawn = check_faces(&stack, Check::CodeFaces);
    assert!(
        monospace.iter().any(|family| drawn.contains_key(family)),
        "the corpus has nothing {monospace:?} draws that Aspen's code face lacks: {drawn:?}"
    );
}

/// Checks each grapheme of the corpus is drawn in the first face of [`typescript_stack`] for
/// `stack` that holds all of it, as [`each_grapheme_is_drawn_in_the_face_the_typescript_client_chooses`]
/// says. Returns how many graphemes each family drew.
fn check_faces(stack: &Stack, check: Check) -> BTreeMap<String, usize> {
    let coverage = Coverage::of(stack);
    let ignorable = CodePointSetData::new::<icu_properties::props::DefaultIgnorableCodePoint>();
    let families = typescript_stack(stack, "en");
    let emoji = fonts::emoji_family();
    let mut drawn = BTreeMap::<String, usize>::new();
    let mut report = Report::new(check);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line_for(text, "en");
        report.drawn(&case, stack, &line);
        let fonts = line.cluster_fonts();
        let starts = reference::grapheme_starts(text);
        for (at, &start) in starts.iter().enumerate() {
            let end = starts.get(at + 1).copied().unwrap_or(text.len());
            let grapheme = &text[start..end];
            if reference::is_inkless(grapheme) {
                continue;
            }
            let characters: Vec<char> = grapheme
                .chars()
                .filter(|&character| !ignorable.contains(character))
                .collect();
            // Chromium draws a grapheme asking for text (variation selector 15) in no colour face,
            // though the stack names one before the system's.
            let expected = if asks_for_emoji(grapheme) && coverage.holds(emoji, &characters) {
                Some(emoji)
            } else {
                families
                    .iter()
                    .map(String::as_str)
                    .filter(|family| *family != emoji || !grapheme.contains('\u{FE0E}'))
                    .find(|family| coverage.holds(family, &characters))
            };
            let Some(expected) = expected else {
                continue;
            };
            let family = stack.face(fonts[&line.cluster_of(start)]).family;
            *drawn.entry(family.clone()).or_default() += 1;
            if family != expected {
                report.fail(
                    &case,
                    format!(
                        "{} is drawn in {family}, not {expected}",
                        describe(text, start..end)
                    ),
                );
            }
        }
    }
    report.finish();
    drawn
}

/// Where the arrow keys stop a caret in `text` laid out on one line: from the line's left end to
/// its right end pressing the right arrow, and back pressing the left.
fn arrow_walks(stack: &Stack, text: &str) -> (Vec<usize>, Vec<usize>) {
    let line = stack.shaped(text);
    let step = |from: usize, left: bool| -> Vec<usize> {
        let mut stops = vec![from];
        while let Some(next) = line.arrow_neighbor(*stops.last().unwrap(), left) {
            assert!(
                stops.len() <= text.len() + 1,
                "{text:?}: the caret never stops"
            );
            stops.push(next);
        }
        stops
    };
    let leftmost = *step(0, true).last().unwrap();
    let right = step(leftmost, false);
    let left = step(*right.last().unwrap(), true);
    (right, left)
}

/// The arrow keys stop a caret at every grapheme boundary (UAX #29, ICU4X) once each way, and
/// nowhere else.
#[test]
fn carets_stop_at_every_grapheme_boundary() {
    let stack = Stack::new();
    let mut report = Report::new(Check::CaretGraphemes);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let mut boundaries = reference::grapheme_starts(text);
        boundaries.push(text.len());
        let (right, left) = arrow_walks(&stack, text);
        for (direction, stops) in [("right", right), ("left", left)] {
            let mut sorted = stops.clone();
            sorted.sort_unstable();
            if sorted != boundaries {
                report.fail(
                    &case,
                    format!(
                        "pressing {direction}, the caret stops at {stops:?}, not once at each of \
                         {boundaries:?}"
                    ),
                );
            }
        }
    }
    report.finish();
}

/// The arrow keys move a caret through each case with the `caret` feature as they move Chromium's
/// in a line whose direction is `auto` (`spec/text/caret_vectors.json`): stopping at the same
/// offsets in the same order, from the line's left end to its right end and back. Chromium moves
/// in logical order, forward towards the paragraph's end.
#[test]
fn carets_move_as_chromium_does() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Caret);
    let mut walks = carets::walks();
    for case in corpus::cases() {
        let walk = walks.remove(&case.id);
        if !case.features.contains(&Feature::Caret) {
            assert!(
                walk.is_none(),
                "{} has caret vectors and no caret feature",
                case.id
            );
            continue;
        }
        let walk = walk.unwrap_or_else(|| {
            panic!(
                "{} has the caret feature and no caret vectors: run \
                 client/gpui/scripts/caret_vectors.mjs",
                case.id
            )
        });
        let (right, left) = arrow_walks(&stack, &case.text);
        for (direction, gpui, chromium) in
            [("right", &right, &walk.right), ("left", &left, &walk.left)]
        {
            if gpui != chromium {
                report.fail(
                    &case,
                    format!(
                        "pressing {direction}, GPUI stops at {gpui:?}\n    and Chromium at \
                         {chromium:?}"
                    ),
                );
            }
        }
    }
    assert!(
        walks.is_empty(),
        "caret vectors for cases the corpus lacks: {:?}",
        walks.keys().collect::<Vec<_>>()
    );
    report.finish();
}

/// The face `source` names, at the weight it is drawn at.
fn parse(source: &FaceSource) -> ttf_parser::Face<'_> {
    let mut face = ttf_parser::Face::parse((*source.data).as_ref(), source.index).unwrap();
    if source.has_weight_axis {
        face.set_variation(
            ttf_parser::Tag::from_bytes(b"wght"),
            f32::from(source.weight),
        );
    }
    face
}

/// The bounds of a glyph's outline, measured from the outline itself rather than read from the
/// bounds a `glyf` entry declares, which a font can leave wrong for a composite glyph. `None` for
/// a glyph with no outline (a space, or a bitmap emoji).
fn outline_bounds(face: &ttf_parser::Face, id: ttf_parser::GlyphId) -> Option<ttf_parser::Rect> {
    struct Ignore;
    impl ttf_parser::OutlineBuilder for Ignore {
        fn move_to(&mut self, _: f32, _: f32) {}
        fn line_to(&mut self, _: f32, _: f32) {}
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn close(&mut self) {}
    }
    face.outline_glyph(id, &mut Ignore)
}

/// How far a glyph's ink reaches below and above its baseline, in font units: its outline's, or
/// for a colour glyph, whose outline is empty (as a COLR face's base glyphs are), the clip box its
/// paint is drawn within.
fn ink_extent(face: &ttf_parser::Face, id: ttf_parser::GlyphId) -> Option<(f32, f32)> {
    if let Some(bounds) = outline_bounds(face, id) {
        return Some((bounds.y_min.into(), bounds.y_max.into()));
    }
    let clip = face
        .tables()
        .colr?
        .clip_box(id, face.variation_coordinates())?;
    Some((clip.y_min, clip.y_max))
}

/// The height of a row of text in the selection checks, in pixels: the app's message text's.
const LINE_HEIGHT: f32 = FONT_SIZE * 1.5;

/// How far a selection's edge may sit from where the selected clusters are drawn, in pixels.
const SELECTION_TOLERANCE: f32 = 0.5;

/// How far a selection may reach past its row's ink, in pixels: GPUI measures ink by the glyphs'
/// raster bounds, rounded out to whole pixels with a pixel's margin for antialiasing.
const RASTER_ROUNDING: f32 = 2.;

/// The starts of the clusters a selection takes whole: HarfBuzz's clusters joined where one
/// starts within a grapheme, since a selection's ends are grapheme boundaries.
fn selection_clusters(text: &str, line: &Line) -> Vec<usize> {
    let graphemes: BTreeSet<usize> = reference::grapheme_starts(text).into_iter().collect();
    line.cluster_starts
        .iter()
        .copied()
        .filter(|start| graphemes.contains(start))
        .collect()
}

/// The ranges each case is selected over: each of `clusters` alone, each word, and the whole
/// text, those whose ends are among `clusters`' boundaries.
fn selections(text: &str, clusters: &[usize]) -> Vec<Range<usize>> {
    let mut selections: Vec<Range<usize>> = clusters
        .iter()
        .enumerate()
        .map(|(ix, &start)| start..clusters.get(ix + 1).copied().unwrap_or(text.len()))
        .collect();
    let mut start = None;
    for (index, character) in text.char_indices().chain([(text.len(), ' ')]) {
        match (character.is_whitespace(), start) {
            (true, Some(word_start)) => {
                selections.push(word_start..index);
                start = None;
            }
            (false, None) => start = Some(index),
            _ => {}
        }
    }
    selections.push(0..text.len());
    selections.retain(|range| {
        clusters.binary_search(&range.start).is_ok()
            && (range.end == text.len() || clusters.binary_search(&range.end).is_ok())
    });
    selections.dedup();
    selections
}

/// A selection is drawn over exactly what it selects. In each row, a selection of whole clusters
/// is a box over each run of selected clusters drawn side by side (so several in bidirectional
/// text, and no gap between neighbours), from the left of its leftmost cluster's pen to the end
/// of its rightmost cluster's advance as HarfBuzz shapes it, reaching up and down to the row's
/// line box and to the ink of every glyph in the row (its outline's bounds in the face), so marks
/// stacked above or below the line are covered, and no further than the pixels rasterizing
/// them takes.
#[test]
fn selections_cover_what_they_select() {
    selections_cover(&Stack::new(), Check::Selection);
}

/// [`selections_cover_what_they_select`] in a family the reader chose, whose faces sit beside the
/// bundled faces drawing what it lacks.
#[test]
fn selections_cover_what_they_select_in_a_chosen_family() {
    selections_cover(&Stack::chosen(), Check::ChosenSelection);
}

fn selections_cover(stack: &Stack, check: Check) {
    let mut report = Report::new(check);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.line(text);
        let bidi = reference::Bidi::new(text);
        let advances = advances(text, &line, &bidi, stack);
        let clusters = selection_clusters(text, &line);
        let cluster_of = |index: usize| clusters[clusters.partition_point(|&s| s <= index) - 1];
        let widths: Vec<f32> = if case.features.contains(&Feature::Wrap) {
            WRAP_WIDTHS.into_iter().chain([f32::MAX]).collect()
        } else {
            vec![f32::MAX]
        };
        for width in widths {
            let wrapped = stack.wrapped(text, width);
            let rows = rows(text, &wrapped);
            let layout = &wrapped.unwrapped_layout;
            let ascent: f32 = layout.ascent.into();
            let descent: f32 = layout.descent.into();
            let baseline = (LINE_HEIGHT - ascent - descent) / 2. + ascent;
            // Each row's clusters (start, left, advance), and its ink's top and bottom.
            type Row = (Vec<(usize, f32, f32)>, f32, f32);
            let measured: Vec<Row> = rows
                .iter()
                .enumerate()
                .map(|(row_ix, row)| {
                    let top = LINE_HEIGHT * row_ix as f32;
                    let (mut ink_top, mut ink_bottom) = (top, top + LINE_HEIGHT);
                    for glyph in row {
                        let source = stack.face(glyph.font);
                        let face = parse(&source);
                        let scale = size_in(&source) / f32::from(face.units_per_em());
                        if let Some((y_min, y_max)) =
                            ink_extent(&face, ttf_parser::GlyphId(glyph.id as u16))
                        {
                            ink_top = ink_top.min(top + baseline + glyph.y - y_max * scale);
                            ink_bottom = ink_bottom.max(top + baseline + glyph.y - y_min * scale);
                        }
                    }
                    let mut joined: BTreeMap<usize, (f32, f32)> = BTreeMap::new();
                    for (start, left) in lefts(row) {
                        let (joined_left, advance) = joined
                            .entry(cluster_of(start))
                            .or_insert((f32::INFINITY, 0.));
                        *joined_left = joined_left.min(left);
                        *advance += advances[&start];
                    }
                    let clusters = joined
                        .into_iter()
                        .map(|(start, (left, advance))| (start, left, advance))
                        .collect();
                    (clusters, ink_top, ink_bottom)
                })
                .collect();
            for selection in selections(text, &clusters) {
                let drawn =
                    wrapped.selection_bounds_in(selection.clone(), px(LINE_HEIGHT), &stack.text);
                let mut expected: Vec<(usize, f32, f32)> = Vec::new();
                for (row_ix, (clusters, ..)) in measured.iter().enumerate() {
                    let mut spans: Vec<(f32, f32)> = clusters
                        .iter()
                        .filter(|(start, ..)| selection.contains(start))
                        .map(|&(_, left, advance)| (left, left + advance))
                        .collect();
                    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let mut merged: Vec<(f32, f32)> = Vec::new();
                    for span in spans {
                        match merged.last_mut() {
                            Some(last) if span.0 <= last.1 + SELECTION_TOLERANCE => {
                                last.1 = last.1.max(span.1);
                            }
                            _ => merged.push(span),
                        }
                    }
                    expected.extend(
                        merged
                            .into_iter()
                            .map(|(left, right)| (row_ix, left, right)),
                    );
                }
                let mut actual: Vec<(usize, f32, f32, f32, f32)> = drawn
                    .iter()
                    .map(|bounds| {
                        let top: f32 = bounds.top().into();
                        let bottom: f32 = bounds.bottom().into();
                        let row = ((top + bottom) / 2. / LINE_HEIGHT).floor().max(0.) as usize;
                        (
                            row,
                            bounds.left().into(),
                            bounds.right().into(),
                            top,
                            bottom,
                        )
                    })
                    .collect();
                actual.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
                let describe_spans = |spans: Vec<(usize, f32, f32)>| {
                    spans
                        .iter()
                        .map(|(row, left, right)| format!("row {row} {left:.2}..{right:.2}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let horizontal_matches = actual.len() == expected.len()
                    && actual.iter().zip(&expected).all(|(a, e)| {
                        a.0 == e.0
                            && (a.1 - e.1).abs() <= SELECTION_TOLERANCE
                            && (a.2 - e.2).abs() <= SELECTION_TOLERANCE
                    });
                if !horizontal_matches {
                    report.fail(
                        &case,
                        format!(
                            "at {width}px, selecting {}: drawn over [{}], selected clusters at [{}]",
                            describe(text, selection.clone()),
                            describe_spans(actual.iter().map(|a| (a.0, a.1, a.2)).collect()),
                            describe_spans(expected),
                        ),
                    );
                    continue;
                }
                for (row, _, _, top, bottom) in actual {
                    let (_, ink_top, ink_bottom) = measured[row];
                    let covers = top <= ink_top + SELECTION_TOLERANCE
                        && bottom >= ink_bottom - SELECTION_TOLERANCE;
                    let snug =
                        top >= ink_top - RASTER_ROUNDING && bottom <= ink_bottom + RASTER_ROUNDING;
                    if !covers || !snug {
                        report.fail(
                            &case,
                            format!(
                                "at {width}px, selecting {}: row {row} is drawn from {top:.2} to \
                                 {bottom:.2}, its line box and ink from {ink_top:.2} to \
                                 {ink_bottom:.2}",
                                describe(text, selection.clone()),
                            ),
                        );
                    }
                }
            }
        }
    }
    report.finish();
}

/// Selecting text never changes how it is shaped: a line whose selected part is drawn in another
/// colour and over another background is the same glyphs in the same places as the line without.
#[test]
fn selection_never_changes_shaping() {
    selection_keeps_shaping(&Stack::new(), Check::SelectionShaping);
}

/// [`selection_never_changes_shaping`] in a family the reader chose.
#[test]
fn selection_never_changes_shaping_in_a_chosen_family() {
    selection_keeps_shaping(&Stack::chosen(), Check::ChosenSelectionShaping);
}

fn selection_keeps_shaping(stack: &Stack, check: Check) {
    let mut report = Report::new(check);
    let glyphs = |line: &ShapedLine| -> Vec<(u32, usize, f32, f32)> {
        line.runs
            .iter()
            .flat_map(|run| {
                run.glyphs.iter().map(|glyph| {
                    (
                        glyph.id.0,
                        glyph.index,
                        f32::from(glyph.position.x),
                        f32::from(glyph.position.y),
                    )
                })
            })
            .collect()
    };
    for case in corpus::cases() {
        let text = case.text.as_str();
        let plain = glyphs(&stack.shaped(text));
        let line = stack.line(text);
        let clusters = selection_clusters(text, &line);
        for selection in selections(text, &clusters) {
            let mut runs = Vec::new();
            for (range, selected) in [
                (0..selection.start, false),
                (selection.clone(), true),
                (selection.end..text.len(), false),
            ] {
                if range.is_empty() {
                    continue;
                }
                let mut run = stack.runs(&text[range])[0].clone();
                if selected {
                    run.color = gpui_kit::white();
                    run.background_color = Some(gpui_kit::blue());
                }
                runs.push(run);
            }
            let selected = glyphs(&stack.text.shape_line(
                text.to_owned().into(),
                px(FONT_SIZE),
                &runs,
                None,
            ));
            if selected != plain {
                report.fail(
                    &case,
                    format!(
                        "selecting {} changes its glyphs from {}\n    to {}",
                        describe(text, selection.clone()),
                        format_glyphs(plain.iter().map(|g| (g.0, g.1, g.2, g.3))),
                        format_glyphs(selected.iter().map(|g| (g.0, g.1, g.2, g.3))),
                    ),
                );
                break;
            }
        }
    }
    report.finish();
}

/// A press anywhere on a line puts the caret at the grapheme boundary drawn nearest to it, so a
/// selection's ends are always between graphemes.
#[test]
fn presses_land_between_graphemes() {
    let stack = Stack::new();
    let mut report = Report::new(Check::Presses);
    for case in corpus::cases() {
        let text = case.text.as_str();
        let line = stack.shaped(text);
        let mut boundaries = reference::grapheme_starts(text);
        boundaries.push(text.len());
        let stops: Vec<(usize, f32)> = boundaries
            .iter()
            .map(|&boundary| (boundary, f32::from(line.x_for_index(boundary))))
            .collect();
        let width = f32::from(line.width);
        let mut x = -4.;
        while x <= width + 4. {
            let index = line.closest_index_for_x(px(x));
            let nearest = stops
                .iter()
                .map(|stop| (stop.1 - x).abs())
                .fold(f32::INFINITY, f32::min);
            match stops.iter().find(|stop| stop.0 == index) {
                None => {
                    report.fail(
                        &case,
                        format!("a press at {x:.1} lands at {index}, within a grapheme"),
                    );
                    break;
                }
                Some(&(_, stop_x)) if (stop_x - x).abs() > nearest + 0.01 => {
                    report.fail(
                        &case,
                        format!(
                            "a press at {x:.1} lands at {index}, drawn at {stop_x:.2}, where a \
                             boundary is drawn {nearest:.2} away"
                        ),
                    );
                    break;
                }
                Some(_) => {}
            }
            x += 0.5;
        }
    }
    report.finish();
}
