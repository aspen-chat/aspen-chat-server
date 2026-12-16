//! Aspen fork: what Core Text paints of a colour font's glyphs, which decides the build of the
//! emoji face the client reads on macOS (`aspen_gpui::fonts::bundled`), as `tech()` decides the
//! TypeScript client's in a browser.
//!
//! `aspen-colr-test.ttf` (the `gpui_renderer_wgpu` fork's, written by its `tests/colr/build.py`)
//! paints each of its letters over the same square, from 100 to 900 font units across and 0 to
//! 800 up, in a 1000-unit em: `A` solid red in COLRv1 and `F` green in COLRv0.

use gpui::{PlatformTextSystem, RenderGlyphParams, font, point, px};
use gpui_platform_apple::AppleTextSystem;
use std::borrow::Cow;

const FAMILY: &str = "Aspen COLR Test";
const FACE: &[u8] = include_bytes!("../../gpui_renderer_wgpu/tests/colr/aspen-colr-test.ttf");

/// The colour, as RGBA, Core Text paints at the middle of `character`'s square.
fn painted(character: char) -> [u8; 4] {
    let system = AppleTextSystem::new();
    system.add_fonts(vec![Cow::Borrowed(FACE)]).unwrap();
    let font_id = system.font_id(&font(FAMILY)).unwrap();
    let glyph_id = system.glyph_for_char(font_id, character).unwrap();
    let params = RenderGlyphParams {
        font_id,
        glyph_id,
        font_size: px(100.),
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: true,
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = system.glyph_raster_bounds(&params).unwrap();
    let (size, pixels) = system.rasterize_glyph(&params, bounds).unwrap();
    // The square's middle, 500 units across and 400 up, from the bitmap's top left.
    let x = 50 - bounds.origin.x.0;
    let y = -40 - bounds.origin.y.0;
    assert!(
        (0..size.width.0).contains(&x) && (0..size.height.0).contains(&y),
        "{character}: the square's middle is outside {bounds:?}"
    );
    let at = ((y * size.width.0 + x) * 4) as usize;
    let [b, g, r, a] = pixels[at..at + 4] else {
        unreachable!()
    };
    [r, g, b, a]
}

#[test]
fn colrv0_is_painted_in_colour() {
    let [r, g, b, a] = painted('F');
    assert!(
        g > 200 && r < 50 && b < 50 && a > 200,
        "COLRv0 green is painted as {:?}",
        [r, g, b, a]
    );
}

#[test]
fn what_colrv1_is_painted_as() {
    println!("COLRv1 red is painted as {:?}", painted('A'));
}
