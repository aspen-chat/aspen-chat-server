//! The seam between shaping and drawing on macOS: Core Text draws exactly the glyph the shaping
//! chose. Every platform shapes with the cosmic-text text system; on macOS Core Text draws each
//! glyph it shaped (`gpui_platform_apple`), from a font made of the same face's bytes at the same
//! variation instance and size. Here every glyph of the corpus, in text and in code, is drawn by
//! Core Text and by the shaper's own rasterizer (swash, which Linux draws with) from the same
//! font, glyph id, and size, in regular and bold text and in code, and the two drawings must
//! agree: their ink within a pixel at each edge ([`EDGE_SCALES`]), and at [`COVERAGE_SCALE`] their
//! coverage within [`MOST_APART`] and their ink within [`INK_BALANCE`] of each other. A glyph id,
//! face, or instance Core Text drew otherwise than the shaper chose draws another outline, or
//! another weight of it, which differs by more
//! ([`the_comparison_tells_another_glyph_face_or_instance_apart`] holds that it does). Where the
//! two rasterizers draw a glyph apart on their own, it is known ([`KNOWN_APART`]).
//! `ASPEN_SEAM_PICTURES` names a directory each glyph that differs is saved to.

use crate::{FONT_SIZE, Stack, corpus};
use gpui_kit::{
    Bounds, DevicePixels, Font, FontId, FontRun, FontWeight, GlyphId, PlatformTextSystem,
    RenderGlyphParams, font, point, px,
};
use gpui_platform_apple::AppleTextSystem;
use std::collections::{BTreeMap, HashSet};

/// The scales whose ink edges are compared: a display of one pixel to the point, and a Retina one,
/// the sizes text is drawn at.
const EDGE_SCALES: [f32; 2] = [1., 2.];

/// How far an edge of the ink may be from the other drawing's, in pixels.
const EDGE_TOLERANCE: i32 = 1;

/// The coverage a pixel counts as ink at, out of 255: a quarter covered. Measured over the corpus
/// on macOS 27, every edge of the same glyph drawn by both is within a pixel at this coverage at
/// both scales; at half coverage a stem one pixel wide whose coverage straddles a half (Noto Serif
/// Tibetan's) ends eleven pixels apart, and a dot of Hebrew's niqqud is ink in one drawing and not
/// the other.
const INK: u8 = 64;

/// The scale whose coverage is compared: 64 pixels to the em of 16 pixel text, large enough that
/// where the two rasterizers place an antialiased edge, and swash's hinting, is small beside the
/// outline. At one pixel to the point, a mark three pixels across differs by half its coverage for
/// that alone.
const COVERAGE_SCALE: f32 = 4.;

/// How much of two drawings' coverage may differ at [`COVERAGE_SCALE`], as a share of their ink:
/// the sum of how far each pixel's coverage is apart over the sum of the larger of the two.
/// Measured over the corpus on macOS 27, the same glyph drawn by both scores 0.13 at the median,
/// since Core Text antialiases stems heavier than swash does, and at most 0.32 (Noto Sans
/// Kannada's dotted circle, whose dots swash's hinting moves); a glyph drawn beside the next glyph
/// of its face scores 0.67 at the median, and below this only where the two are nearly one
/// drawing (an emoji beside its next skin tone, from 0.07).
const MOST_APART: f32 = 0.4;

/// How much more ink Core Text's drawing may hold than swash's at [`COVERAGE_SCALE`], as a share
/// of the larger, the least first: an instance of another weight differs in how much ink it
/// holds more than in where. Measured over the corpus on macOS 27, regular and bold, Core Text's
/// drawing of the same glyph holds from 0.09 less to 0.28 more (0.11 at the median, its heavier
/// stems); drawn at 400 where swash drew 700, it holds 0.27 less at the median.
const INK_BALANCE: (f32, f32) = (-0.15, 0.35);

/// A glyph as one rasterizer drew it.
struct Drawn {
    bounds: Bounds<DevicePixels>,
    /// 1 for coverage alone, 4 for a colour glyph's BGRA.
    channels: usize,
    pixels: Vec<u8>,
}

impl Drawn {
    /// The glyph `params` names as `system` draws it; `None` for one that draws nothing.
    fn of(system: &dyn PlatformTextSystem, params: &RenderGlyphParams) -> Option<Self> {
        let bounds = system.glyph_raster_bounds(params).unwrap();
        if bounds.size.width.0 <= 0 || bounds.size.height.0 <= 0 {
            return None;
        }
        let (size, pixels) = system.rasterize_glyph(params, bounds).unwrap();
        let area = (size.width.0 * size.height.0) as usize;
        let bounds = Bounds {
            origin: bounds.origin,
            size,
        };
        Some(Self {
            bounds,
            channels: pixels.len() / area,
            pixels,
        })
    }

    /// The pixel at `(x, y)` in device pixels from the glyph's origin, premultiplied BGRA, or
    /// none drawn there.
    fn at(&self, x: i32, y: i32) -> [u8; 4] {
        let (x, y) = (x - self.bounds.origin.x.0, y - self.bounds.origin.y.0);
        if x < 0 || y < 0 || x >= self.bounds.size.width.0 || y >= self.bounds.size.height.0 {
            return [0; 4];
        }
        let at = (y * self.bounds.size.width.0 + x) as usize * self.channels;
        match self.channels {
            1 => [0, 0, 0, self.pixels[at]],
            _ => {
                let alpha = u16::from(self.pixels[at + 3]);
                let premultiply = |channel: u8| (u16::from(channel) * alpha / 255) as u8;
                [
                    premultiply(self.pixels[at]),
                    premultiply(self.pixels[at + 1]),
                    premultiply(self.pixels[at + 2]),
                    self.pixels[at + 3],
                ]
            }
        }
    }

    /// The pixels inked, as left, top, right, and bottom edges (exclusive), or `None` where none
    /// is.
    fn ink(&self) -> Option<[i32; 4]> {
        let Bounds { origin, size } = self.bounds;
        let mut ink: Option<[i32; 4]> = None;
        for y in origin.y.0..origin.y.0 + size.height.0 {
            for x in origin.x.0..origin.x.0 + size.width.0 {
                if self.at(x, y)[3] >= INK {
                    let edges = ink.get_or_insert([x, y, x + 1, y + 1]);
                    *edges = [
                        edges[0].min(x),
                        edges[1].min(y),
                        edges[2].max(x + 1),
                        edges[3].max(y + 1),
                    ];
                }
            }
        }
        ink
    }
}

/// How far apart two drawings are: the share of their coverage (and, for colour glyphs, of their
/// colour) they do not hold in common, over the pixels either draws.
fn apart(a: &Drawn, b: &Drawn) -> f32 {
    let left = a.bounds.origin.x.0.min(b.bounds.origin.x.0);
    let top = a.bounds.origin.y.0.min(b.bounds.origin.y.0);
    let right = (a.bounds.origin.x.0 + a.bounds.size.width.0)
        .max(b.bounds.origin.x.0 + b.bounds.size.width.0);
    let bottom = (a.bounds.origin.y.0 + a.bounds.size.height.0)
        .max(b.bounds.origin.y.0 + b.bounds.size.height.0);
    let channels = if a.channels == 4 || b.channels == 4 {
        0..4
    } else {
        3..4
    };
    let (mut differ, mut total) = (0u64, 0u64);
    for y in top..bottom {
        for x in left..right {
            let (p, q) = (a.at(x, y), b.at(x, y));
            for channel in channels.clone() {
                differ += u64::from(p[channel].abs_diff(q[channel]));
                total += u64::from(p[channel].max(q[channel]));
            }
        }
    }
    if total == 0 {
        0.
    } else {
        differ as f32 / total as f32
    }
}

/// How much more ink `a` holds than `b`, as a share of the larger: coverage, the alpha channel's.
fn ink_balance(a: &Drawn, b: &Drawn) -> f32 {
    let ink = |drawn: &Drawn| -> f32 {
        let Bounds { origin, size } = drawn.bounds;
        (origin.y.0..origin.y.0 + size.height.0)
            .flat_map(|y| (origin.x.0..origin.x.0 + size.width.0).map(move |x| (x, y)))
            .map(|(x, y)| f32::from(drawn.at(x, y)[3]))
            .sum()
    };
    let (a, b) = (ink(a), ink(b));
    if a.max(b) == 0. {
        0.
    } else {
        (a - b) / a.max(b)
    }
}

/// What differs between Core Text's drawing and swash's at [`COVERAGE_SCALE`] past what the
/// same glyph of the same instance differs by, each a line of the report.
fn judge(core_text: &Drawn, swash: &Drawn) -> Vec<String> {
    let mut what = Vec::new();
    if core_text.channels != swash.channels {
        what.push(format!(
            "{} channels by Core Text, {} by swash",
            core_text.channels, swash.channels
        ));
    }
    let score = apart(core_text, swash);
    if score > MOST_APART {
        what.push(format!(
            "at {COVERAGE_SCALE}x, {score:.3} of their coverage apart"
        ));
    }
    let balance = ink_balance(core_text, swash);
    if !(INK_BALANCE.0..=INK_BALANCE.1).contains(&balance) {
        what.push(format!(
            "at {COVERAGE_SCALE}x, Core Text's holds {balance:.3} more ink"
        ));
    }
    what
}

fn params(font_id: FontId, glyph_id: GlyphId, is_emoji: bool, scale: f32) -> RenderGlyphParams {
    RenderGlyphParams {
        font_id,
        glyph_id,
        font_size: px(FONT_SIZE),
        subpixel_variant: point(0, 0),
        scale_factor: scale,
        is_emoji,
        subpixel_rendering: false,
        dilation: 0,
    }
}

/// The environment variable naming a directory the comparison saves each glyph that differs to,
/// Core Text's drawing left of swash's, eight times as large, to see what differs.
const PICTURES: &str = "ASPEN_SEAM_PICTURES";

/// Saves `a` and `b` side by side over the bounds both cover, as [`PICTURES`] says.
fn save_pictures(a: &Drawn, b: &Drawn, name: &str) {
    let Some(directory) = std::env::var_os(PICTURES) else {
        return;
    };
    const ZOOM: u32 = 8;
    let left = a.bounds.origin.x.0.min(b.bounds.origin.x.0);
    let top = a.bounds.origin.y.0.min(b.bounds.origin.y.0);
    let right = (a.bounds.origin.x.0 + a.bounds.size.width.0)
        .max(b.bounds.origin.x.0 + b.bounds.size.width.0);
    let bottom = (a.bounds.origin.y.0 + a.bounds.size.height.0)
        .max(b.bounds.origin.y.0 + b.bounds.size.height.0);
    let (width, height) = ((right - left) as u32, (bottom - top) as u32);
    let mut picture = image::RgbaImage::from_pixel(
        (width * 2 + 1) * ZOOM,
        height * ZOOM,
        image::Rgba([255, 0, 0, 255]),
    );
    for (panel, drawn) in [a, b].into_iter().enumerate() {
        for y in 0..height {
            for x in 0..width {
                let [blue, green, red, alpha] = drawn.at(left + x as i32, top + y as i32);
                let over_white = |channel: u8| {
                    let ink = if drawn.channels == 1 { 0 } else { channel };
                    (u16::from(ink) + (255 - u16::from(alpha))).min(255) as u8
                };
                let pixel =
                    image::Rgba([over_white(red), over_white(green), over_white(blue), 255]);
                let x0 = (panel as u32 * (width + 1) + x) * ZOOM;
                for dy in 0..ZOOM {
                    for dx in 0..ZOOM {
                        picture.put_pixel(x0 + dx, y * ZOOM + dy, pixel);
                    }
                }
            }
        }
    }
    let path = std::path::Path::new(&directory).join(format!("{name}.png"));
    picture.save(&path).unwrap();
}

/// What differs between Core Text's drawing of a glyph and the shaper's, each a line of the
/// report, and the score of their coverage.
fn compare(
    platform: &AppleTextSystem,
    font_id: FontId,
    glyph_id: GlyphId,
    is_emoji: bool,
    name: &str,
) -> (f32, Vec<String>) {
    let drawn = |scale: f32| {
        let params = params(font_id, glyph_id, is_emoji, scale);
        (
            Drawn::of(platform, &params),
            Drawn::of(platform.shaper(), &params),
        )
    };
    let mut what = Vec::new();
    for scale in EDGE_SCALES {
        let (core_text, swash) = drawn(scale);
        let ink = |drawn: &Option<Drawn>| drawn.as_ref().and_then(Drawn::ink);
        match (ink(&core_text), ink(&swash)) {
            (Some(a), Some(b)) => {
                if a.iter().zip(b).any(|(a, b)| (a - b).abs() > EDGE_TOLERANCE) {
                    what.push(format!(
                        "at {scale}x, ink at {a:?} by Core Text, {b:?} by swash (left, top, \
                         right, bottom)"
                    ));
                }
            }
            (None, None) => {}
            (a, b) => what.push(format!(
                "at {scale}x, ink {a:?} by Core Text, {b:?} by swash"
            )),
        }
    }
    let score = match drawn(COVERAGE_SCALE) {
        (Some(core_text), Some(swash)) => {
            what.extend(judge(&core_text, &swash));
            let score = apart(&core_text, &swash);
            if !what.is_empty() {
                save_pictures(&core_text, &swash, name);
            }
            score
        }
        (None, None) => 0.,
        (Some(drawn), None) | (None, Some(drawn)) => {
            if drawn.ink().is_some() {
                what.push(format!(
                    "at {COVERAGE_SCALE}x, one draws ink and the other none"
                ));
                1.
            } else {
                0.
            }
        }
    };
    (score, what)
}

/// Every glyph of `text` as `stack` shapes it at `weight`: its font, id, and whether it is a colour
/// glyph.
fn glyphs(stack: &Stack, text: &str, weight: FontWeight) -> Vec<(FontId, GlyphId, bool)> {
    let mut runs = stack.runs(text);
    for run in &mut runs {
        run.font.weight = weight;
    }
    let layout = stack.text.layout_line(text, px(FONT_SIZE), &runs, None);
    layout
        .runs
        .iter()
        .flat_map(|run| {
            run.glyphs
                .iter()
                .map(|glyph| (run.font_id, glyph.id, glyph.is_emoji))
        })
        .collect()
}

/// Why the two rasterizers draw a face apart that is known to: how each draws the glyph, never
/// which glyph, face, or instance.
#[derive(Debug, Clone, Copy)]
enum Apart {
    /// Swash runs a face's TrueType hinting and Core Text never does, and the bold faces of
    /// Arial and Songti SC, system faces, hint stems and marks a pixel or more from the outline
    /// at text sizes: an overlay mark of Arial's, and Songti SC's Mongolian punctuation at 1x.
    SwashHints,
    /// The system face's precomposed letters with marks (ë, and the marks it composes with
    /// letters), drawn bold, place their marks a pixel higher at 2x in Core Text's drawing than in
    /// swash's: the two vary a composite glyph's components with the weight apart.
    ComponentsVaryApart,
}

/// The families each rasterizer is known to draw apart in bold text, the weight they draw apart
/// at, and why: a family listed draws its glyphs apart where it does, and the check fails when
/// one listed draws none apart.
const KNOWN_APART: [(&str, Apart); 3] = [
    ("Arial", Apart::SwashHints),
    ("Songti SC", Apart::SwashHints),
    ("System Font", Apart::ComponentsVaryApart),
];

/// Core Text draws every glyph of the corpus, in regular and bold text and in code, as the
/// shaper's rasterizer draws the glyph it chose: the same outline of the same face at the same
/// instance.
#[test]
fn core_text_draws_the_glyph_the_shaping_chose() {
    let mut failures = BTreeMap::<String, Vec<String>>::new();
    let mut known_apart = BTreeMap::<&str, Vec<String>>::new();
    let mut scores = Vec::new();
    for (stack, weight) in [
        (Stack::new(), FontWeight::NORMAL),
        (Stack::new(), FontWeight::BOLD),
        (Stack::code(), FontWeight::NORMAL),
    ] {
        let mut seen = HashSet::new();
        for case in corpus::cases() {
            for (font_id, glyph_id, is_emoji) in glyphs(&stack, &case.text, weight) {
                // A colour glyph has one instance, drawn in the regular pass. (Bold text draws
                // emoji from the system's faces rather than Aspen's, a fault of the fallback both
                // platforms share, which the text checks do not hold yet.)
                if (is_emoji && weight != FontWeight::NORMAL) || !seen.insert((font_id, glyph_id)) {
                    continue;
                }
                let face = stack.face(font_id);
                if !stack.platform.draws_with_core_text(font_id) {
                    failures.entry(case.id.clone()).or_default().push(format!(
                        "Core Text cannot read {} ({font_id:?})",
                        face.family
                    ));
                    continue;
                }
                let name = format!("{}-{}-{}", case.id, face.family, glyph_id.0);
                let (score, what) = compare(&stack.platform, font_id, glyph_id, is_emoji, &name);
                let glyph = format!("glyph {} of {}", glyph_id.0, face.family);
                let known = KNOWN_APART
                    .iter()
                    .find(|(family, _)| weight == FontWeight::BOLD && *family == face.family);
                if !what.is_empty() {
                    let what = format!("{glyph}: {}", what.join("; "));
                    match known {
                        Some((family, _)) => known_apart.entry(family).or_default().push(what),
                        None => failures.entry(case.id.clone()).or_default().push(what),
                    }
                }
                scores.push((score, is_emoji, format!("{} {glyph}", case.id)));
            }
        }
    }
    scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    let emoji = scores.iter().filter(|(_, is_emoji, _)| *is_emoji).count();
    println!(
        "{} glyphs drawn by both, {emoji} of them emoji; the furthest apart:",
        scores.len()
    );
    for (score, _, glyph) in scores.iter().take(10) {
        println!("  {score:.3} {glyph}");
    }
    if let Some((score, _, glyph)) = scores.iter().find(|(_, is_emoji, _)| *is_emoji) {
        println!("the furthest apart of the emoji: {score:.3} {glyph}");
    }
    for (family, why) in KNOWN_APART {
        match known_apart.get(family) {
            Some(what) => println!("known, {why:?}:\n  {}", what.join("\n  ")),
            None => failures.entry(family.to_owned()).or_default().push(format!(
                "draws nothing apart in bold now: take it out of KNOWN_APART ({why:?})"
            )),
        }
    }
    let message: String = failures
        .iter()
        .map(|(case, what)| format!("\n{case}:\n  {}", what.join("\n  ")))
        .collect();
    assert!(failures.is_empty(), "Core Text drew otherwise:{message}");
    assert!(
        scores.len() > 1000 && emoji > 50,
        "the corpus drew {} glyphs, {emoji} of them emoji",
        scores.len()
    );
}

/// The comparison fails a glyph Core Text would draw otherwise than the shaper chose: another
/// glyph of the same face, the same glyph of another face, and the same glyph at another weight
/// each score past [`MOST_APART`], so a wrong id, face, or instance in the seam fails the check.
/// Two glyphs whose outlines are nearly one are not told apart one by one (Inclusive Sans's e and
/// a score 0.37), but a seam that drew the wrong glyph, face, or instance would draw most of the
/// corpus's glyphs past it.
#[test]
fn the_comparison_tells_another_glyph_face_or_instance_apart() {
    let stack = Stack::new();
    let platform = &stack.platform;
    let at = |family: &'static str, weight: FontWeight| -> FontId {
        platform
            .font_id(&Font {
                weight,
                ..font(family)
            })
            .unwrap()
    };
    let glyph = |font_id: FontId, character: char| -> GlyphId {
        let text = character.to_string();
        let line = platform.layout_line(
            &text,
            px(FONT_SIZE),
            &[FontRun {
                len: text.len(),
                font_id,
            }],
        );
        assert_eq!(
            line.runs[0].font_id, font_id,
            "{character:?} in its own face"
        );
        line.runs[0].glyphs[0].id
    };
    let regular = at(aspen_gpui::fonts::TEXT_FAMILY, FontWeight::NORMAL);
    let bold = at(aspen_gpui::fonts::TEXT_FAMILY, FontWeight::BOLD);
    let code = at(aspen_gpui::fonts::CODE_FAMILY, FontWeight::NORMAL);
    let drawn = |system: &dyn PlatformTextSystem, font_id, glyph_id| {
        Drawn::of(system, &params(font_id, glyph_id, false, COVERAGE_SCALE)).unwrap()
    };
    let shaper = platform.shaper();
    for (what, core_text, swash) in [
        (
            "the same glyph",
            drawn(&**platform, regular, glyph(regular, 'e')),
            drawn(shaper, regular, glyph(regular, 'e')),
        ),
        (
            "another glyph",
            drawn(&**platform, regular, glyph(regular, 'e')),
            drawn(shaper, regular, glyph(regular, 'n')),
        ),
        (
            "another face",
            drawn(&**platform, regular, glyph(regular, 'e')),
            drawn(shaper, code, glyph(code, 'e')),
        ),
        (
            "another weight",
            drawn(&**platform, regular, glyph(regular, 'e')),
            drawn(shaper, bold, glyph(bold, 'e')),
        ),
    ] {
        let differences = judge(&core_text, &swash);
        println!(
            "{what}: {:.3} of their coverage apart, {:.3} more ink: {differences:?}",
            apart(&core_text, &swash),
            ink_balance(&core_text, &swash)
        );
        assert_eq!(differences.is_empty(), what == "the same glyph", "{what}");
    }
}
