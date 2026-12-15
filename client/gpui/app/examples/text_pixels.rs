//! Draws each case of `spec/text/corpus.json` in GPUI's offscreen renderer and compares it with
//! Chromium's picture of the same text in the same faces, plain and with a third of it selected.
//! `client/gpui/scripts/text_pixels.mjs` runs both halves:
//!
//! - `text_pixels plan <directory>` prints, as JSON, what both draw: each case, its direction, the
//!   range selected, and the faces GPUI draws it in, so Chromium is given those faces and no
//!   others. A face GPUI holds only in memory is written into `<directory>` for Chromium to load.
//! - `text_pixels compare <directory>` draws GPUI's pictures beside the `<case>.chromium.png` and
//!   `<case>.selected.chromium.png` the script saved there, scores each pair, writes a
//!   `.diff.png` for each pair over [`THRESHOLD`], and exits 1 if any is that [`KNOWN`] does not
//!   list, or one it lists is not.
//!
//! The score is perceptual rather than exact, since the two rasterize the same outlines with
//! different antialiasing: each picture becomes how far each pixel is from the paper, blurred by
//! [`BLUR_SIGMA`], and the score is the share of that ink the two do not hold in common. A glyph
//! a pixel off scores little; a missing, doubled, or misplaced glyph, a wrong face, or a selection
//! over the wrong graphemes scores far more.

use aspen_gpui::fonts;
use aspen_gpui::theme::{self, ActiveTokens};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_renderer_wgpu::{CosmicTextSystem, FaceSource};
use image::{Rgba as Pixel, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The picture's size in points, a message column's width; both draw it at GPUI's headless
/// window's scale factor, which the plan names.
const WIDTH: u32 = 480;
const HEIGHT: u32 = 160;
/// The padding around the text, in pixels.
const PADDING: f32 = 8.;
/// The TypeScript client's message text: 16px on 24px lines.
const FONT_SIZE: f32 = 16.;
const LINE_HEIGHT: f32 = 24.;
/// The standard deviation of the blur each picture is compared after, in points: enough to make
/// a stroke drawn half a pixel over by another rasterizer the same stroke.
const BLUR_SIGMA: f32 = 1.5;
/// The highest score a pair may have. Pairs whose every glyph GPUI places where Chromium does,
/// to a hundredth of a pixel, score up to 0.125 (N'Ko in DejaVu Sans, whose hinted outlines the
/// two rasterize differently); a face, glyph, presentation, baseline, line break, or selection
/// that differs from Chromium's scored from 0.16 to 0.69. A glyph a point out of place scores
/// little more than one in place: where glyphs sit is `tests/text`'s HarfBuzz check's to hold.
const THRESHOLD: f32 = 0.15;
/// The pairs known to differ, each with why GPUI is left drawing it as it does. The comparison
/// fails on a pair listed here that no longer differs, so the list stays true.
const KNOWN: [(&str, &str); 2] = [
    ("long-url", BREAKS_AFTER_SLASH),
    ("long-url.selected", BREAKS_AFTER_SLASH),
];
/// GPUI breaks the URL after a slash before a letter, where UAX #14 allows a break and the
/// wrapping check in `tests/text`, against ICU4X, holds that it does; Chromium allows none there,
/// so it breaks inside a word instead (`overflow-wrap: anywhere`).
const BREAKS_AFTER_SLASH: &str = "Chromium breaks no line after a slash before a letter";
/// The language the pictures are drawn for, which chooses the regional CJK face.
const LOCALE: &str = "en";

#[derive(Deserialize)]
struct Corpus {
    cases: Vec<CorpusCase>,
}

#[derive(Deserialize)]
struct CorpusCase {
    id: String,
    text: String,
}

/// What both draw, as `text_pixels.mjs` reads it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    width: u32,
    height: u32,
    scale: f32,
    padding: f32,
    font_size: f32,
    line_height: f32,
    ink: String,
    paper: String,
    selection: String,
    cases: Vec<PlannedCase>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlannedCase {
    id: String,
    text: String,
    right_to_left: bool,
    /// The range selected, in UTF-16 code units, as a DOM range counts.
    selected: [usize; 2],
    /// The faces GPUI draws the case in, in the order Chromium is to try them: the chain
    /// `aspen_gpui::fonts` names, then the faces the system's fallback chose.
    faces: Vec<PlannedFace>,
}

/// A face as CSS's `src` names it: a file, or a system face by its PostScript name where the
/// face is one of a collection, which a URL cannot pick out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlannedFace {
    family: String,
    src: String,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().expect("plan or compare");
    let directory = PathBuf::from(args.next().expect("the directory the pictures are in"));
    std::fs::create_dir_all(&directory).unwrap();
    match mode.as_str() {
        "plan" => plan(&directory),
        "compare" => {
            if !compare(&directory) {
                std::process::exit(1);
            }
        }
        other => panic!("{other:?} is neither plan nor compare"),
    }
}

fn cases() -> Vec<CorpusCase> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/text/corpus.json");
    let corpus: Corpus = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    corpus.cases
}

/// A headless app drawing as the client does, and its text system, whose faces the plan names.
fn app() -> (HeadlessAppContext, Arc<CosmicTextSystem>) {
    let platform = Arc::new(CosmicTextSystem::new("Noto Sans"));
    let mut cx = HeadlessAppContext::with_platform(
        platform.clone(),
        Arc::new(aspen_gpui::icons::Assets::default()),
        || {
            gpui_kit::platform::current_headless_renderer()
                .map(|renderer| renderer.map(|renderer| renderer as _))
        },
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        fonts::install(cx).unwrap();
        theme::apply(theme::Choices::default(), WindowAppearance::Light, cx);
    });
    (cx, platform)
}

/// The range of `text` selected: from the grapheme boundary nearest a third of the way in to the
/// one nearest two thirds, at least one grapheme.
fn selected(text: &str) -> Range<usize> {
    let boundaries: Vec<usize> = icu_segmenter::GraphemeClusterSegmenter::new()
        .segment_str(text)
        .collect();
    let nearest = |to: usize| {
        *boundaries
            .iter()
            .min_by_key(|&&boundary| boundary.abs_diff(to))
            .unwrap()
    };
    let start = nearest(text.len() / 3);
    let end = nearest(text.len() * 2 / 3);
    let end = if end > start {
        end
    } else {
        boundaries
            .iter()
            .copied()
            .find(|&boundary| boundary > start)
            .unwrap_or(text.len())
    };
    start..end
}

fn utf16(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn hex(color: Rgba) -> String {
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

/// The faces GPUI draws `text` in, as [`PlannedCase::faces`] orders them.
fn faces_of(
    cx: &mut HeadlessAppContext,
    platform: &CosmicTextSystem,
    text: &str,
    directory: &Path,
) -> Vec<PlannedFace> {
    let runs = [TextRun {
        len: text.len(),
        font: fonts::face_for(fonts::TEXT_FAMILY, LOCALE),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let layout = cx.update(|cx| {
        WindowTextSystem::new(cx.text_system().clone()).layout_line(
            text,
            px(FONT_SIZE),
            &runs,
            None,
        )
    });
    let chain: Vec<String> = std::iter::once(fonts::TEXT_FAMILY)
        .chain(fonts::FALLBACK_FAMILIES)
        .chain(fonts::han_order(LOCALE).into_iter().map(fonts::Han::family))
        .map(str::to_owned)
        .collect();
    // Each face by where it ranks: its place in the chain, or after the chain in the order the
    // text first uses it.
    let mut ranked: BTreeMap<(usize, usize), FaceSource> = BTreeMap::new();
    let mut seen = Vec::new();
    for (order, run) in layout.runs.iter().enumerate() {
        let face = platform
            .face_source(run.font_id)
            .expect("the text system made the font");
        let key = (face.path.clone(), face.index, face.family.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let rank = chain
            .iter()
            .position(|family| *family == face.family)
            .map_or((chain.len(), order), |at| (at, 0));
        ranked.insert(rank, face);
    }
    ranked
        .into_values()
        .enumerate()
        .map(|(at, face)| PlannedFace {
            family: format!("aspen-face-{at}"),
            src: css_source(&face, directory),
        })
        .collect()
}

fn css_source(face: &FaceSource, directory: &Path) -> String {
    let data: &[u8] = (*face.data).as_ref();
    if data.starts_with(b"ttcf") {
        let parsed = ttf_parser::Face::parse(data, face.index).unwrap();
        let name = parsed
            .names()
            .into_iter()
            .find(|name| name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME && name.is_unicode())
            .and_then(|name| name.to_string())
            .expect("a face in a collection has a PostScript name");
        return format!("local(\"{name}\")");
    }
    let path = match &face.path {
        Some(path) => path.clone(),
        None => {
            let path = directory.join(format!("{}.ttf", face.family.replace(' ', "-")));
            std::fs::write(&path, data).unwrap();
            path
        }
    };
    format!("url(\"file://{}\")", path.display())
}

fn plan(directory: &Path) {
    let (mut cx, platform) = app();
    let tokens = cx.update(|cx| cx.tokens());
    let scale = {
        let window: AnyWindowHandle = cx
            .open_window(size(px(WIDTH as f32), px(HEIGHT as f32)), |_, cx| {
                cx.new(|_| Picture {
                    text: SharedString::default(),
                    right_to_left: false,
                    selected: None,
                })
            })
            .unwrap()
            .into();
        cx.update_window(window, |_, window, _| {
            let scale = window.scale_factor();
            window.remove_window();
            scale
        })
        .unwrap()
    };
    let cases = cases()
        .into_iter()
        .map(|case| {
            let range = selected(&case.text);
            PlannedCase {
                faces: faces_of(&mut cx, &platform, &case.text, directory),
                right_to_left: aspen_client_core::i18n::reads_right_to_left(&case.text),
                selected: [utf16(&case.text, range.start), utf16(&case.text, range.end)],
                id: case.id,
                text: case.text,
            }
        })
        .collect();
    let plan = Plan {
        width: WIDTH,
        height: HEIGHT,
        scale,
        padding: PADDING,
        font_size: FONT_SIZE,
        line_height: LINE_HEIGHT,
        ink: hex(tokens.ink),
        paper: hex(tokens.surface),
        selection: hex(theme::selection(tokens)),
        cases,
    };
    println!("{}", serde_json::to_string_pretty(&plan).unwrap());
}

/// One case drawn as a message's text is: in the text face with the chain behind it, aligned to
/// the right where it reads right to left, and its selection drawn beneath it as
/// [`TextLayout::selection_bounds`] places it, as a selectable line does.
struct Picture {
    text: SharedString,
    right_to_left: bool,
    selected: Option<Range<usize>>,
}

impl Render for Picture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let styled = StyledText::new(self.text.clone());
        let layout = styled.layout().clone();
        let selected = self.selected.clone();
        let ground = theme::selection(tokens);
        div()
            .size_full()
            .bg(tokens.surface)
            .p(px(PADDING))
            .font(fonts::face_for(fonts::TEXT_FAMILY, LOCALE))
            .text_size(px(FONT_SIZE))
            .line_height(px(LINE_HEIGHT))
            .text_color(tokens.ink)
            .child(
                div()
                    .relative()
                    .w_full()
                    .when(self.right_to_left, |line| line.text_right())
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |_, (), window, _| {
                                let boxes = selected
                                    .map(|range| layout.selection_bounds(range, window))
                                    .unwrap_or_default();
                                for bounds in boxes {
                                    window.paint_quad(fill(bounds, ground));
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(styled),
            )
    }
}

fn draw(cx: &mut HeadlessAppContext, picture: Picture) -> RgbaImage {
    let window: AnyWindowHandle = cx
        .open_window(size(px(WIDTH as f32), px(HEIGHT as f32)), move |_, cx| {
            cx.new(|_| picture)
        })
        .unwrap()
        .into();
    cx.update_window(window, |_, window, cx| {
        let _ = window.draw(cx);
    })
    .unwrap();
    let image = cx.capture_screenshot(window).unwrap();
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    image
}

/// How far each pixel is from the paper, 0 to 1, blurred by [`BLUR_SIGMA`] points of `scale`
/// pixels.
fn ink(image: &RgbaImage, paper: Rgba, scale: f32) -> Vec<f32> {
    let sigma = BLUR_SIGMA * scale;
    let (width, height) = (image.width() as usize, image.height() as usize);
    let paper = [paper.r, paper.g, paper.b];
    let mut ink: Vec<f32> = image
        .pixels()
        .map(|pixel| {
            let squared: f32 = (0..3)
                .map(|channel| (f32::from(pixel[channel]) / 255. - paper[channel]).powi(2))
                .sum();
            (squared / 3.).sqrt()
        })
        .collect();
    let radius = (sigma * 3.).ceil() as isize;
    let kernel: Vec<f32> = (-radius..=radius)
        .map(|offset| (-(offset * offset) as f32 / (2. * sigma * sigma)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    let blur = |ink: &[f32], step: (usize, usize)| -> Vec<f32> {
        let mut out = vec![0.; ink.len()];
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.;
                for (at, weight) in kernel.iter().enumerate() {
                    let offset = at as isize - radius;
                    let (sx, sy) = (
                        x as isize + offset * step.0 as isize,
                        y as isize + offset * step.1 as isize,
                    );
                    let sx = sx.clamp(0, width as isize - 1) as usize;
                    let sy = sy.clamp(0, height as isize - 1) as usize;
                    sum += weight * ink[sy * width + sx];
                }
                out[y * width + x] = sum / total;
            }
        }
        out
    };
    ink = blur(&ink, (1, 0));
    blur(&ink, (0, 1))
}

/// How far the whole picture may sit from Chromium's and still be the same, in points: Blink
/// rounds a face's ascent and descent to whole pixels where it places the baseline, so a line can
/// sit up to half a point from where GPUI, which keeps them exact, sets it.
const SHIFT: f32 = 1.;

/// The share of the two pictures' ink they do not hold in common, at the shift of GPUI's picture
/// within [`SHIFT`] that leaves least apart: 0 for the same picture, 1 for two with no ink in
/// the same place. Ink shifted past the picture's edge counts as apart.
fn score(chromium: &[f32], gpui: &[f32], width: usize, scale: f32) -> f32 {
    let height = chromium.len() / width;
    let reach = (SHIFT * scale).round() as isize;
    let at = |x: isize, y: isize| {
        if (0..width as isize).contains(&x) && (0..height as isize).contains(&y) {
            gpui[y as usize * width + x as usize]
        } else {
            0.
        }
    };
    let shifted = |dx: isize, dy: isize| {
        let (mut apart, mut either) = (0., 0.);
        for y in 0..height as isize {
            for x in 0..width as isize {
                let a = chromium[y as usize * width + x as usize];
                let b = at(x + dx, y + dy);
                apart += (a - b).abs();
                either += a.max(b);
            }
        }
        if either == 0. { 0. } else { apart / either }
    };
    (-reach..=reach)
        .flat_map(|dx| (-reach..=reach).map(move |dy| (dx, dy)))
        .map(|(dx, dy)| shifted(dx, dy))
        .fold(f32::INFINITY, f32::min)
}

/// Red where only Chromium drew, cyan where only GPUI did, dark where both did.
fn difference(chromium: &RgbaImage, gpui: &RgbaImage, paper: Rgba) -> RgbaImage {
    let paper = [paper.r, paper.g, paper.b];
    let ink = |pixel: &Pixel<u8>| {
        let squared: f32 = (0..3)
            .map(|channel| (f32::from(pixel[channel]) / 255. - paper[channel]).powi(2))
            .sum();
        (squared / 3.).sqrt().min(1.)
    };
    RgbaImage::from_fn(chromium.width(), chromium.height(), |x, y| {
        let (c, g) = (ink(chromium.get_pixel(x, y)), ink(gpui.get_pixel(x, y)));
        let channel = |value: f32| (255. * (1. - value)).round() as u8;
        Pixel([channel(g), channel(c), channel(c), 255])
    })
}

fn compare(directory: &Path) -> bool {
    let (mut cx, _) = app();
    let paper = cx.update(|cx| cx.tokens().surface);
    let mut passed = true;
    let mut scores = Vec::new();
    for case in cases() {
        let range = selected(&case.text);
        let right_to_left = aspen_client_core::i18n::reads_right_to_left(&case.text);
        for (variant, selected) in [("", None), (".selected", Some(range))] {
            let name = format!("{}{variant}", case.id);
            let chromium_path = directory.join(format!("{name}.chromium.png"));
            let chromium = image::open(&chromium_path)
                .unwrap_or_else(|error| {
                    panic!("{}: {error}. Run text_pixels.mjs.", chromium_path.display())
                })
                .to_rgba8();
            let gpui = draw(
                &mut cx,
                Picture {
                    text: case.text.clone().into(),
                    right_to_left,
                    selected,
                },
            );
            gpui.save(directory.join(format!("{name}.gpui.png")))
                .unwrap();
            assert_eq!(
                gpui.dimensions(),
                chromium.dimensions(),
                "{name}: GPUI's picture and Chromium's are not the same size"
            );
            let scale = gpui.width() as f32 / WIDTH as f32;
            let score = score(
                &ink(&chromium, paper, scale),
                &ink(&gpui, paper, scale),
                gpui.width() as usize,
                scale,
            );
            let diff = directory.join(format!("{name}.diff.png"));
            let known = KNOWN
                .iter()
                .find(|(known, _)| *known == name)
                .map(|known| known.1);
            if score > THRESHOLD {
                passed &= known.is_some();
                difference(&chromium, &gpui, paper).save(&diff).unwrap();
            } else {
                passed &= known.is_none();
                if diff.exists() {
                    std::fs::remove_file(&diff).unwrap();
                }
            }
            scores.push((name, score, known));
        }
    }
    let names: Vec<&str> = scores.iter().map(|(name, ..)| name.as_str()).collect();
    for (known, _) in KNOWN {
        assert!(
            names.contains(&known),
            "KNOWN names {known}, which no case is"
        );
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (name, score, known) in &scores {
        let verdict = match (*score > THRESHOLD, known) {
            (true, Some(why)) => format!("known: {why}"),
            (true, None) => "FAIL".to_owned(),
            (false, Some(_)) => "FAIL: passes now, so take it out of KNOWN".to_owned(),
            (false, None) => "ok".to_owned(),
        };
        println!("{score:.3} {name} {verdict}");
    }
    println!(
        "threshold {THRESHOLD}; pictures and the differences of those over it in {}",
        directory.display()
    );
    passed
}
