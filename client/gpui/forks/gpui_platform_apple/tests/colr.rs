//! Aspen fork: what Core Text paints of a colour font's glyphs. The client reads its emoji face as
//! COLRv1 on macOS (`aspen_gpui::fonts::bundled`), so these hold that Core Text paints COLRv1, and
//! say what it does with the glyphs that face does not have.
//!
//! `aspen-colr-test.ttf` (the `gpui_renderer_wgpu` fork's, written by its `tests/colr/build.py`)
//! paints each of its letters over the same square, from 100 to 900 font units across and 0 to
//! 800 up, in a 1000-unit em: `A` to `E` in COLRv1, `C` alone with no clip box, and `F` in
//! COLRv0, whose base glyph has no outline.

use gpui::{
    Bounds, DevicePixels, Font, FontFallbacks, FontId, FontRun, LazyFont, PlatformTextSystem,
    RenderGlyphParams, font, point, px, size,
};
use gpui_platform_apple::AppleTextSystem;
use std::{borrow::Cow, collections::BTreeSet, path::Path, sync::Arc};

const FAMILY: &str = "Aspen COLR Test";
const FACE: &[u8] = include_bytes!("../../gpui_renderer_wgpu/tests/colr/aspen-colr-test.ttf");
/// The test font's size, in pixels: a pixel to every ten font units.
const SIZE: f32 = 100.;
const TEXT_FAMILY: &str = "Inclusive Sans";
const TEXT_FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");
const EMOJI_FAMILY: &str = "Noto Color Emoji";
/// The emoji face the client bundles, which `pnpm install` in `client/` writes.
const BUNDLED_EMOJI: &str =
    "../../../packages/app/fonts/noto-color-emoji/noto-color-emoji.colrv1.woff2";

struct Drawn {
    bounds: Bounds<DevicePixels>,
    /// BGRA, as GPUI's atlas takes a colour glyph.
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
        let column = (x * SIZE / 1000.).floor() as i32 - self.bounds.origin.x.0;
        let row = (-y * SIZE / 1000.).floor() as i32 - self.bounds.origin.y.0;
        assert!(
            (0..self.bounds.size.width.0).contains(&column)
                && (0..self.bounds.size.height.0).contains(&row),
            "({x}, {y}) is outside {:?}",
            self.bounds
        );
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

fn text_system(face: Vec<u8>, family: &str) -> (AppleTextSystem, FontId) {
    let system = AppleTextSystem::new();
    system.add_fonts(vec![Cow::Owned(face)]).unwrap();
    let font_id = system.font_id(&font(family)).unwrap();
    (system, font_id)
}

fn params(
    system: &AppleTextSystem,
    font_id: FontId,
    character: char,
    size: f32,
) -> RenderGlyphParams {
    RenderGlyphParams {
        font_id,
        glyph_id: system.glyph_for_char(font_id, character).unwrap(),
        font_size: px(size),
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: true,
        subpixel_rendering: false,
        dilation: 0,
    }
}

/// Paints `params`' glyph into `bounds`.
fn paint(
    system: &AppleTextSystem,
    params: &RenderGlyphParams,
    bounds: Bounds<DevicePixels>,
) -> Drawn {
    let (drawn_size, pixels) = system.rasterize_glyph(params, bounds).unwrap();
    assert_eq!(drawn_size, bounds.size);
    Drawn { bounds, pixels }
}

/// The test font's `letter`, painted into the bounds Core Text gives it.
fn letter(letter: char) -> Drawn {
    let (system, font_id) = text_system(FACE.to_vec(), FAMILY);
    let params = params(&system, font_id, letter, SIZE);
    let bounds = system.glyph_raster_bounds(&params).unwrap();
    paint(&system, &params, bounds)
}

/// Pixels as RGBA within a little of each other, for antialiasing.
fn close(pixel: [u8; 4], expected: [u8; 4]) -> bool {
    pixel.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 8)
}

#[test]
fn a_solid_colrv1_fill_is_painted_in_its_palette_colour_within_its_clip_box() {
    let drawn = letter('A');
    let middle = drawn.at_units(500., 400.);
    assert!(close(middle, [255, 0, 0, 255]), "the middle is {middle:?}");
}

#[test]
fn a_linear_colrv1_gradient_runs_from_its_first_colour_to_its_last() {
    let drawn = letter('B');
    let left = drawn.at_units(150., 400.);
    let right = drawn.at_units(850., 400.);
    assert!(left[0] > 200 && left[2] < 55, "the left is {left:?}");
    assert!(right[2] > 200 && right[0] < 55, "the right is {right:?}");
    assert!(drawn.opaque_colors().len() > 4);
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
    let middle = drawn.at_units(500., 400.);
    assert!(close(middle, [0, 0, 0, 255]), "the middle is {middle:?}");
}

#[test]
fn a_radial_colrv1_gradient_without_a_clip_box_runs_from_its_centre_out() {
    let drawn = letter('C');
    let centre = drawn.at_units(450., 350.);
    let corner = drawn.at_units(150., 50.);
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

/// Core Text measures a COLRv0 glyph by its base glyph's outline, so one over an empty base is
/// given no bounds and GPUI draws nothing of it, though Core Text paints it into bounds given it.
/// The client's emoji face is COLRv1, which Core Text measures by what it paints.
#[test]
fn a_colrv0_glyph_over_an_empty_base_is_given_no_bounds_but_is_painted() {
    let (system, font_id) = text_system(FACE.to_vec(), FAMILY);
    let params = params(&system, font_id, 'F', SIZE);
    let bounds = system.glyph_raster_bounds(&params).unwrap();
    assert!(
        bounds.size.width.0 <= 2 && bounds.size.height.0 <= 2,
        "F is given {bounds:?}"
    );
    let square = Bounds {
        origin: point(DevicePixels(10), DevicePixels(-80)),
        size: size(DevicePixels(80), DevicePixels(80)),
    };
    let middle = paint(&system, &params, square).at_units(500., 400.);
    assert!(close(middle, [0, 255, 0, 255]), "the middle is {middle:?}");
}

/// The client's own emoji face, read as the client reads it (a lazy face behind its text face,
/// since a face with no `m` is never a family of its own), is painted in colour.
#[test]
fn the_bundled_colrv1_emoji_face_is_painted() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(BUNDLED_EMOJI);
    let system = AppleTextSystem::new();
    system.add_fonts(vec![Cow::Borrowed(TEXT_FACE)]).unwrap();
    assert!(system.add_lazy_fonts(vec![LazyFont {
        family: EMOJI_FAMILY.into(),
        italic: false,
        ranges: vec![0..=0x10FFFF],
        size_adjust: 1.,
        load: Arc::new(move || {
            let woff2 = std::fs::read(&path).map_err(|error| {
                anyhow::anyhow!(
                    "{}: {error}; `pnpm install` in client/ writes it",
                    path.display()
                )
            })?;
            let face =
                wuff::decompress_woff2(&woff2).map_err(|error| anyhow::anyhow!("{error:?}"))?;
            Ok(Arc::new(face))
        }),
    }]));
    let text_font = system
        .font_id(&Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec![EMOJI_FAMILY.to_owned()])),
            ..font(TEXT_FAMILY)
        })
        .unwrap();
    for emoji in ["😀", "🌈", "🎉"] {
        let line = system.layout_line(
            emoji,
            px(32.),
            &[FontRun {
                len: emoji.len(),
                font_id: text_font,
            }],
        );
        let [run] = &line.runs[..] else {
            panic!("{emoji} is drawn in {} runs", line.runs.len())
        };
        let family = system.face_source(run.font_id).map(|face| face.family);
        assert_eq!(family.as_deref(), Some(EMOJI_FAMILY), "{emoji}'s face");
        let glyph = run.glyphs.iter().next().unwrap();
        let params = RenderGlyphParams {
            font_id: run.font_id,
            glyph_id: glyph.id,
            font_size: px(32.),
            subpixel_variant: point(0, 0),
            scale_factor: 1.,
            is_emoji: true,
            subpixel_rendering: false,
            dilation: 0,
        };
        let bounds = system.glyph_raster_bounds(&params).unwrap();
        assert!(
            bounds.size.width.0 > 20 && bounds.size.height.0 > 20,
            "{emoji} is given {bounds:?}"
        );
        let drawn = paint(&system, &params, bounds);
        assert!(
            drawn.opaque_colors().len() > 4,
            "{emoji} is painted in {:?}",
            drawn.opaque_colors()
        );
    }
}
