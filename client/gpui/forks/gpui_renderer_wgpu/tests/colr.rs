//! Aspen fork: COLRv1 colour glyphs are painted, and every other colour glyph is still drawn by
//! swash.
//!
//! `colr/aspen-colr-test.ttf` (written by `colr/build.py`) paints each of its letters over the same
//! square, from 100 to 900 font units across and 0 to 800 up, in a 1000-unit em: `A` solid red,
//! `B` a linear gradient from red to blue, `C` a radial one, `D` a sweep, `E` blue multiplied onto
//! red, all COLRv1, and `F` green in COLRv0.

use gpui::{
    Bounds, DevicePixels, FontId, FontRun, GlyphId, PlatformTextSystem, RenderGlyphParams, font,
    point, px,
};
use gpui_renderer_wgpu::CosmicTextSystem;
use std::{borrow::Cow, collections::BTreeSet, path::PathBuf};
use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith},
    zeno::Format,
};

const FAMILY: &str = "Aspen COLR Test";
const FACE: &[u8] = include_bytes!("colr/aspen-colr-test.ttf");
/// Aspen's text face, which a real emoji falls back from.
const TEXT_FAMILY: &str = "Inclusive Sans";
const TEXT_FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");
/// 100 font units to the pixel, so the square is 8 pixels from 1 to 9 across and 0 to 8 up.
const SIZE: f32 = 10.0;

/// Where a COLRv1-only emoji font may be: Android's own from 13 on, and the paths Linux
/// distributions install Google's COLRv1 build at. `ASPEN_COLRV1_EMOJI_FONT` names another.
const COLRV1_EMOJI_FONTS: &[&str] = &[
    "/system/fonts/NotoColorEmoji.ttf",
    "/usr/share/fonts/noto/Noto-COLRv1.ttf",
    "/usr/share/fonts/google-noto-color-emoji-fonts/Noto-COLRv1.ttf",
    "/usr/share/fonts/truetype/noto/Noto-COLRv1.ttf",
];
/// Where a bitmap (CBDT) emoji font may be on Linux.
const BITMAP_EMOJI_FONTS: &[&str] = &[
    "/usr/share/fonts/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
    "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf",
];

struct Drawn {
    bounds: Bounds<DevicePixels>,
    /// BGRA, as GPUI's atlas takes a colour glyph, straight alpha.
    pixels: Vec<u8>,
}

impl Drawn {
    /// The pixel at `x` across and `y` down from the bitmap's top left, as RGBA.
    fn rgba(&self, x: i32, y: i32) -> [u8; 4] {
        let at = ((y * self.bounds.size.width.0 + x) * 4) as usize;
        let [b, g, r, a] = self.pixels[at..at + 4] else {
            unreachable!()
        };
        [r, g, b, a]
    }

    /// The pixel at the square's point `(x, y)` in font units, y up.
    fn at_units(&self, x: f32, y: f32) -> [u8; 4] {
        let column = (x / 100.0).floor() as i32 - self.bounds.origin.x.0;
        let row = (-(y / 100.0)).floor() as i32 - self.bounds.origin.y.0;
        self.rgba(column, row)
    }

    fn opaque_colors(&self) -> BTreeSet<[u8; 4]> {
        (0..self.bounds.size.height.0)
            .flat_map(|y| (0..self.bounds.size.width.0).map(move |x| (x, y)))
            .map(|(x, y)| self.rgba(x, y))
            .filter(|pixel| pixel[3] == 255)
            .collect()
    }
}

fn test_font() -> (CosmicTextSystem, FontId) {
    let text_system = CosmicTextSystem::new_without_system_fonts(FAMILY);
    text_system.add_fonts(vec![Cow::Borrowed(FACE)]).unwrap();
    let font_id = text_system.font_id(&font(FAMILY)).unwrap();
    (text_system, font_id)
}

/// `emoji` as a line of Aspen's text face shapes it, falling back to `face`: the font and glyph
/// it is drawn with.
fn shaped_emoji(face: &[u8], emoji: char) -> (CosmicTextSystem, FontId, GlyphId) {
    let text_system = CosmicTextSystem::new_without_system_fonts(TEXT_FAMILY);
    text_system
        .add_fonts(vec![Cow::Borrowed(TEXT_FACE), Cow::Owned(face.to_vec())])
        .unwrap();
    let text_font = text_system.font_id(&font(TEXT_FAMILY)).unwrap();
    let text = emoji.to_string();
    let line = text_system.layout_line(
        &text,
        px(32.),
        &[FontRun {
            len: text.len(),
            font_id: text_font,
        }],
    );
    let [run] = &line.runs[..] else {
        panic!("{emoji} is shaped in {} runs", line.runs.len());
    };
    assert_ne!(
        run.font_id, text_font,
        "{emoji} is not drawn from the emoji font"
    );
    let [glyph] = &run.glyphs[..] else {
        panic!("{emoji} is shaped as {} glyphs", run.glyphs.len());
    };
    assert!(glyph.is_emoji);
    (text_system, run.font_id, glyph.id)
}

fn params(font_id: FontId, glyph_id: GlyphId, size: f32) -> RenderGlyphParams {
    RenderGlyphParams {
        font_id,
        glyph_id,
        font_size: px(size),
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: true,
        subpixel_rendering: false,
        dilation: 0,
    }
}

fn draw(text_system: &CosmicTextSystem, params: &RenderGlyphParams) -> Drawn {
    let bounds = text_system.glyph_raster_bounds(params).unwrap();
    assert!(
        bounds.size.width.0 > 0 && bounds.size.height.0 > 0,
        "{params:?} is drawn blank"
    );
    let (size, pixels) = text_system.rasterize_glyph(params, bounds).unwrap();
    assert_eq!(size, bounds.size);
    assert_eq!(pixels.len(), (size.width.0 * size.height.0 * 4) as usize);
    Drawn { bounds, pixels }
}

fn letter(letter: char) -> Drawn {
    let (text_system, font_id) = test_font();
    let glyph_id = text_system.glyph_for_char(font_id, letter).unwrap();
    draw(&text_system, &params(font_id, glyph_id, SIZE))
}

fn close(pixel: [u8; 4], expected: [u8; 4]) -> bool {
    pixel
        .iter()
        .zip(expected)
        .all(|(&channel, expected)| channel.abs_diff(expected) <= 2)
}

#[test]
fn the_test_fonts_glyphs_are_laid_out_as_colour_glyphs() {
    let (text_system, font_id) = test_font();
    let line = text_system.layout_line("ABCDEF", px(SIZE), &[FontRun { len: 6, font_id }]);
    let glyphs: Vec<_> = line.runs.iter().flat_map(|run| &run.glyphs).collect();
    assert_eq!(glyphs.len(), 6);
    assert!(glyphs.iter().all(|glyph| glyph.is_emoji));
}

#[test]
fn a_solid_colrv1_fill_is_painted_in_its_palette_colour_within_its_clip_box() {
    let drawn = letter('A');
    assert_eq!(
        drawn.bounds,
        Bounds {
            origin: point(DevicePixels(1), DevicePixels(-8)),
            size: gpui::size(DevicePixels(8), DevicePixels(8)),
        }
    );
    assert!(
        drawn
            .pixels
            .chunks_exact(4)
            .all(|bgra| bgra == [0, 0, 255, 255])
    );
}

#[test]
fn a_linear_colrv1_gradient_runs_from_its_first_colour_to_its_last() {
    let drawn = letter('B');
    let left = drawn.at_units(150.0, 400.0);
    let right = drawn.at_units(850.0, 400.0);
    assert!(left[0] > 200 && left[2] < 55, "the left is {left:?}");
    assert!(right[2] > 200 && right[0] < 55, "the right is {right:?}");
    assert!(drawn.opaque_colors().len() > 4);
}

#[test]
fn a_radial_colrv1_gradient_without_a_clip_box_runs_from_its_centre_out() {
    let drawn = letter('C');
    let centre = drawn.at_units(450.0, 350.0);
    let corner = drawn.at_units(150.0, 50.0);
    assert!(
        centre[0] > 200 && centre[2] < 55,
        "the centre is {centre:?}"
    );
    assert!(
        corner[2] > 200 && corner[0] < 55,
        "the corner is {corner:?}"
    );
    assert!(drawn.opaque_colors().len() > 2);
}

#[test]
fn a_sweep_colrv1_gradient_turns_through_its_colours() {
    let drawn = letter('D');
    assert!(
        drawn.opaque_colors().len() > 4,
        "{:?}",
        drawn.opaque_colors()
    );
}

#[test]
fn colrv1_layers_are_composited_with_their_mode() {
    let drawn = letter('E');
    assert!(close(drawn.at_units(500.0, 400.0), [0, 0, 0, 255]));
}

/// A COLRv0 glyph is painted by swash, exactly as swash paints it alone.
#[test]
fn a_colrv0_glyph_is_drawn_by_swash() {
    let (text_system, font_id) = test_font();
    let glyph_id = text_system.glyph_for_char(font_id, 'F').unwrap();
    let drawn = draw(&text_system, &params(font_id, glyph_id, SIZE));
    assert!(close(drawn.at_units(500.0, 400.0), [0, 255, 0, 255]));
    assert_eq!(drawn.pixels, swash_colour_glyph(FACE, glyph_id, SIZE));
}

/// A bitmap emoji is drawn by swash, exactly as swash draws it alone. Skipped where no bitmap
/// emoji font is installed.
#[test]
fn a_bitmap_emoji_is_drawn_by_swash() {
    let Some(face) = installed(BITMAP_EMOJI_FONTS, None, |tables| tables.cbdt.is_some()) else {
        eprintln!("no bitmap emoji font is installed; skipped");
        return;
    };
    let (text_system, font_id, glyph_id) = shaped_emoji(&face, '😀');
    let drawn = draw(&text_system, &params(font_id, glyph_id, 32.0));
    assert!(drawn.opaque_colors().len() > 4);
    assert_eq!(drawn.pixels, swash_colour_glyph(&face, glyph_id, 32.0));
}

/// A real COLRv1 emoji is painted with its colours. Skipped where no COLRv1-only emoji font is
/// installed.
#[test]
fn a_colrv1_emoji_is_painted() {
    let Some(face) = installed(
        COLRV1_EMOJI_FONTS,
        std::env::var_os("ASPEN_COLRV1_EMOJI_FONT").map(PathBuf::from),
        |tables| tables.colr.is_some() && tables.cbdt.is_none() && tables.sbix.is_none(),
    ) else {
        eprintln!("no COLRv1 emoji font is installed; skipped");
        return;
    };
    for emoji in ['😀', '🌈', '🎉'] {
        let (text_system, font_id, glyph_id) = shaped_emoji(&face, emoji);
        let drawn = draw(&text_system, &params(font_id, glyph_id, 32.0));
        assert!(
            drawn.opaque_colors().len() > 4,
            "{emoji} is painted in {:?}",
            drawn.opaque_colors()
        );
    }
}

/// The first of `candidates` (after `named`) that exists and whose tables `qualifies` accepts.
fn installed(
    candidates: &[&str],
    named: Option<PathBuf>,
    qualifies: impl Fn(&ttf_parser::FaceTables) -> bool,
) -> Option<Vec<u8>> {
    named
        .into_iter()
        .chain(candidates.iter().map(PathBuf::from))
        .filter_map(|path| std::fs::read(path).ok())
        .find(|face| {
            ttf_parser::Face::parse(face, 0).is_ok_and(|parsed| qualifies(&parsed.tables()))
        })
}

/// The glyph as swash draws a colour glyph alone, in BGRA as the text system hands it on.
fn swash_colour_glyph(face: &[u8], glyph_id: GlyphId, size: f32) -> Vec<u8> {
    let font = FontRef::from_index(face, 0).unwrap();
    let mut context = ScaleContext::new();
    let mut scaler = context.builder(font).size(size).hint(true).build();
    let mut image = Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ])
    .format(Format::Alpha)
    .render(&mut scaler, glyph_id.0 as u16)
    .unwrap();
    for pixel in image.data.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    image.data
}
