//! Aspen fork: a variable font added with `add_fonts` is shaped and measured (by the cosmic-text
//! text system the Apple one shapes with) and drawn (by Core Text) at the weight asked of it, as
//! the wgpu fork's test of the same name holds of the cosmic-text text system alone.
//!
//! Inclusive Sans, Aspen's text face, is one file with a `wght` axis from 300 to 700 whose
//! default is 400, and whose bold advances are wider than its regular ones. Intel One Mono, its
//! code face, has the same axis with 300 as its default, and an `avar` table.

use gpui::{
    Font, FontId, FontRun, FontWeight, GlyphId, PlatformTextSystem, RenderGlyphParams, font, point,
    px,
};
use gpui_platform_apple::AppleTextSystem;
use std::borrow::Cow;

const FAMILY: &str = "Inclusive Sans";
const FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");
const MONO_FAMILY: &str = "Intel One Mono";
const MONO_FACE: &[u8] = include_bytes!("../../../fonts/intelonemono/IntelOneMono[wght].ttf");
const TEXT: &str = "Aspen community";

fn text_system() -> AppleTextSystem {
    let text_system = AppleTextSystem::new();
    text_system
        .add_fonts(vec![Cow::Borrowed(FACE), Cow::Borrowed(MONO_FACE)])
        .unwrap();
    text_system
}

fn at(weight: FontWeight) -> Font {
    in_family(FAMILY, weight)
}

fn in_family(family: &'static str, weight: FontWeight) -> Font {
    Font {
        weight,
        ..font(family)
    }
}

/// The weight `font_id` is drawn at, on its weight axis.
fn drawn_weight(text_system: &AppleTextSystem, font_id: FontId) -> u16 {
    let source = text_system.face_source(font_id).unwrap();
    assert!(source.has_weight_axis);
    source.weight
}

/// How much ink a drawn glyph puts down.
fn ink(pixels: &[u8]) -> u32 {
    pixels.iter().map(|&alpha| u32::from(alpha)).sum()
}

fn width(text_system: &AppleTextSystem, font_id: FontId) -> f32 {
    let line = text_system.layout_line(
        TEXT,
        px(16.),
        &[FontRun {
            len: TEXT.len(),
            font_id,
        }],
    );
    for run in &line.runs {
        assert_eq!(
            run.font_id, font_id,
            "part of {TEXT:?} was drawn in another font"
        );
    }
    f32::from(line.width)
}

/// The glyph's coverage as drawn, its bounds and its pixels.
fn draw(text_system: &AppleTextSystem, font_id: FontId, glyph_id: GlyphId) -> (i32, Vec<u8>) {
    let params = RenderGlyphParams {
        font_id,
        glyph_id,
        font_size: px(32.),
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: false,
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = text_system.glyph_raster_bounds(&params).unwrap();
    let (_, pixels) = text_system.rasterize_glyph(&params, bounds).unwrap();
    (bounds.size.width.0, pixels)
}

#[test]
fn bold_is_shaped_measured_and_drawn_bolder_than_regular() {
    let text_system = text_system();
    let regular = text_system.font_id(&at(FontWeight::NORMAL)).unwrap();
    let bold = text_system.font_id(&at(FontWeight::BOLD)).unwrap();
    assert_ne!(regular, bold);
    assert_eq!(drawn_weight(&text_system, regular), 400);
    assert_eq!(drawn_weight(&text_system, bold), 700);

    let (regular_width, bold_width) = (width(&text_system, regular), width(&text_system, bold));
    assert!(
        bold_width > regular_width,
        "bold is {bold_width} wide, regular {regular_width}"
    );

    let regular_n = text_system.glyph_for_char(regular, 'n').unwrap();
    let bold_n = text_system.glyph_for_char(bold, 'n').unwrap();
    assert_eq!(regular_n, bold_n);
    let regular_advance = text_system.advance(regular, regular_n).unwrap().width;
    let bold_advance = text_system.advance(bold, bold_n).unwrap().width;
    assert!(
        bold_advance > regular_advance,
        "bold 'n' advances {bold_advance}, regular {regular_advance}"
    );

    let (regular_ink_width, regular_pixels) = draw(&text_system, regular, regular_n);
    let (bold_ink_width, bold_pixels) = draw(&text_system, bold, bold_n);
    assert!(
        bold_ink_width > regular_ink_width,
        "bold 'n' is drawn {bold_ink_width} pixels wide, regular {regular_ink_width}"
    );
    assert!(ink(&bold_pixels) > ink(&regular_pixels));
}

/// A weight between the named instances is drawn at that weight, not at the nearest instance.
#[test]
fn a_weight_between_named_instances_is_drawn_at_that_weight() {
    let text_system = text_system();
    let regular = text_system.font_id(&at(FontWeight::NORMAL)).unwrap();
    let between = text_system.font_id(&at(FontWeight(450.))).unwrap();
    let semibold = text_system.font_id(&at(FontWeight::SEMIBOLD)).unwrap();
    assert_eq!(drawn_weight(&text_system, between), 450);
    let widths = [regular, between, semibold].map(|font_id| width(&text_system, font_id));
    assert!(
        widths[0] < widths[1] && widths[1] < widths[2],
        "400, 450, and 600 are {widths:?} wide"
    );
}

#[test]
fn each_run_of_a_mixed_line_keeps_its_weight() {
    let text_system = text_system();
    let regular = text_system.font_id(&at(FontWeight::NORMAL)).unwrap();
    let bold = text_system.font_id(&at(FontWeight::BOLD)).unwrap();
    let (name, rest) = ("Aspen", " community");
    let line = text_system.layout_line(
        TEXT,
        px(16.),
        &[
            FontRun {
                len: name.len(),
                font_id: bold,
            },
            FontRun {
                len: rest.len(),
                font_id: regular,
            },
        ],
    );
    let runs: Vec<_> = line.runs.iter().map(|run| run.font_id).collect();
    assert_eq!(runs, [bold, regular]);
}

/// A weight past the axis draws the axis's end, the same font as asking for that end.
#[test]
fn a_weight_past_the_axis_draws_its_end() {
    let text_system = text_system();
    let heaviest = text_system.font_id(&at(FontWeight(1000.))).unwrap();
    let end = drawn_weight(&text_system, heaviest);
    assert!(
        (700..1000).contains(&end),
        "Inclusive Sans's axis ends at {end}, not between bold and 1000",
    );
    assert_eq!(
        text_system
            .font_id(&at(FontWeight(f32::from(end))))
            .unwrap(),
        heaviest
    );
}

/// A face whose default is light draws regular text at regular, not at its default.
#[test]
fn a_face_whose_default_is_light_draws_regular_at_regular() {
    let text_system = text_system();
    let light = text_system
        .font_id(&in_family(MONO_FAMILY, FontWeight::LIGHT))
        .unwrap();
    let regular = text_system
        .font_id(&in_family(MONO_FAMILY, FontWeight::NORMAL))
        .unwrap();
    assert_ne!(light, regular);
    assert_eq!(drawn_weight(&text_system, regular), 400);
    let glyph = text_system.glyph_for_char(regular, 'n').unwrap();
    let (_, light_pixels) = draw(&text_system, light, glyph);
    let (_, regular_pixels) = draw(&text_system, regular, glyph);
    assert!(ink(&regular_pixels) > ink(&light_pixels));
}
