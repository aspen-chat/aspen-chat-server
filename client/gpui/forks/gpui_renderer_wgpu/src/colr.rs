//! Aspen fork: draws COLRv1 colour glyphs, which swash does not. Swash draws COLRv0 layers, bitmap
//! strikes, and outlines; a COLRv1 glyph's own outline is empty, so it draws nothing, and every
//! emoji of a COLRv1-only font (Android 13 and later's Noto Color Emoji, and some Linux
//! distributions') is blank.
//!
//! skrifa (through cosmic-text, which shapes with it) walks the glyph's paint graph, and this
//! module paints each step into a tiny-skia pixmap: transforms, clips to a glyph or a box, solid
//! fills, linear, radial and sweep gradients with each of their extend modes, and layers composited
//! with every COLRv1 composite mode.

use cosmic_text::skrifa::{
    FontRef, GlyphId, MetadataProvider as _,
    color::{Brush, ColorGlyphFormat, ColorPainter, ColorStop, CompositeMode, Extend, Transform},
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    raw::types::{BoundingBox, F2Dot14},
};
use swash::{
    scale::{
        Source,
        image::{Content, Image},
    },
    zeno::Placement,
};
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path,
    PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode,
    SweepGradient,
};

/// The palette index COLRv1 gives the text's own colour. GPUI draws colour glyphs without a text
/// colour, so it is drawn black, as a browser draws an emoji in an unstyled document.
const FOREGROUND: u16 = 0xFFFF;

/// The widest and tallest colour glyph drawn, in pixels. A clip box larger than this comes from a
/// broken font, and the glyph is left to swash rather than given a pixmap that size.
const MAX_GLYPH_PIXELS: f32 = 2048.0;

/// The glyph as drawn at `pixel_size`, its origin moved by `offset` (in pixels, y up, as swash's
/// `Render::offset`), or `None` when the face has no COLRv1 paint for it, which swash then draws.
pub(crate) fn render(
    data: &[u8],
    face_index: u32,
    coords: &[i16],
    glyph_id: u16,
    pixel_size: f32,
    offset: (f32, f32),
) -> Option<Image> {
    let font = FontRef::from_index(data, face_index).ok()?;
    let glyph_id = GlyphId::from(glyph_id);
    let glyph = font
        .color_glyphs()
        .get_with_format(glyph_id, ColorGlyphFormat::ColrV1)?;
    let coords: Vec<F2Dot14> = coords.iter().copied().map(F2Dot14::from_bits).collect();
    let location = LocationRef::new(&coords);

    let metrics = font.metrics(Size::unscaled(), location);
    let units_per_em = f32::from(metrics.units_per_em);
    if units_per_em <= 0.0 {
        return None;
    }
    // A glyph without a clip box is drawn within its advance, from the font's descent to its
    // ascent, as a line of text holds it.
    let bounds = glyph
        .bounding_box(location, Size::unscaled())
        .unwrap_or_else(|| BoundingBox {
            x_min: 0.0,
            y_min: metrics.descent,
            x_max: font
                .glyph_metrics(Size::unscaled(), location)
                .advance_width(glyph_id)
                .unwrap_or(units_per_em),
            y_max: metrics.ascent,
        });

    let scale = pixel_size / units_per_em;
    let (offset_x, offset_y) = offset;
    let left = (bounds.x_min * scale + offset_x).floor();
    let right = (bounds.x_max * scale + offset_x).ceil();
    let top = (-(bounds.y_max * scale + offset_y)).floor();
    let bottom = (-(bounds.y_min * scale + offset_y)).ceil();
    let (width, height) = (right - left, bottom - top);
    if !(1.0..=MAX_GLYPH_PIXELS).contains(&width) || !(1.0..=MAX_GLYPH_PIXELS).contains(&height) {
        return None;
    }
    let (width, height) = (width as u32, height as u32);

    let palettes = font.color_palettes();
    let palette = palettes.get(0);
    let canvas = Pixmap::new(width, height)?;
    let mut painter = Painter {
        outlines: font.outline_glyphs(),
        location,
        palette: palette.as_ref().map_or(&[], |palette| palette.colors()),
        transforms: vec![tiny_skia::Transform::from_row(
            scale,
            0.0,
            0.0,
            -scale,
            offset_x - left,
            -offset_y - top,
        )],
        empty_mask: Mask::new(width, height)?,
        clips: Vec::new(),
        blank: canvas.clone(),
        canvas,
        layers: Vec::new(),
    };
    if let Err(error) = glyph.paint(location, &mut painter) {
        log::debug!("could not paint colour glyph {glyph_id}: {error:?}");
        return None;
    }

    Some(Image {
        source: Source::ColorOutline(0),
        content: Content::Color,
        placement: Placement {
            left: left as i32,
            top: -(top as i32),
            width,
            height,
        },
        // GPUI's polychrome sprites are straight alpha, which the shader premultiplies.
        data: painter.canvas.take_demultiplied(),
    })
}

struct Painter<'a> {
    outlines: cosmic_text::skrifa::outline::OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    palette: &'a [cosmic_text::skrifa::color::Color],
    /// The font-unit-to-pixel transform of each pushed transform; the last is current.
    transforms: Vec<tiny_skia::Transform>,
    /// A mask the size of the glyph that admits nothing, cloned for each clip.
    empty_mask: Mask,
    /// The intersection of the clips pushed so far, one per push; none pushed admits everything.
    clips: Vec<Mask>,
    /// A transparent pixmap the size of the glyph, cloned for each layer.
    blank: Pixmap,
    canvas: Pixmap,
    /// The layers pushed and the mode each is composited onto the one below with when popped.
    layers: Vec<(Pixmap, CompositeMode)>,
}

impl Painter<'_> {
    fn transform(&self) -> tiny_skia::Transform {
        self.transforms
            .last()
            .copied()
            .unwrap_or_else(tiny_skia::Transform::identity)
    }

    fn target(&mut self) -> &mut Pixmap {
        match self.layers.last_mut() {
            Some((layer, _)) => layer,
            None => &mut self.canvas,
        }
    }

    /// Narrows the clip to `path`, in font units; no path (an outline that could not be read)
    /// admits nothing.
    fn push_clip_path(&mut self, path: Option<Path>) {
        let transform = self.transform();
        let mask = match (path, self.clips.last()) {
            (None, _) => self.empty_mask.clone(),
            (Some(path), Some(clip)) => {
                let mut mask = clip.clone();
                mask.intersect_path(&path, FillRule::Winding, true, transform);
                mask
            }
            (Some(path), None) => {
                let mut mask = self.empty_mask.clone();
                mask.fill_path(&path, FillRule::Winding, true, transform);
                mask
            }
        };
        self.clips.push(mask);
    }

    fn color(&self, palette_index: u16, alpha: f32) -> Color {
        let mut color = if palette_index == FOREGROUND {
            Color::BLACK
        } else {
            // An index past the palette is a broken font; it paints nothing.
            match self.palette.get(usize::from(palette_index)) {
                Some(record) => {
                    Color::from_rgba8(record.red, record.green, record.blue, record.alpha)
                }
                None => Color::TRANSPARENT,
            }
        };
        color.apply_opacity(alpha);
        color
    }

    fn stops(&self, stops: &[ColorStop]) -> Vec<(f32, Color)> {
        stops
            .iter()
            .map(|stop| (stop.offset, self.color(stop.palette_index, stop.alpha)))
            .collect()
    }

    fn shader(&self, brush: Brush<'_>) -> Option<Shader<'static>> {
        let transform = self.transform();
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.color(palette_index, alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => LinearGradient::new(
                Point::from_xy(p0.x, p0.y),
                Point::from_xy(p1.x, p1.y),
                gradient_stops(self.stops(color_stops)),
                spread(extend),
                transform,
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                let (start, end, stops) = clear_of_negative_radii(
                    (Point::from_xy(c0.x, c0.y), r0),
                    (Point::from_xy(c1.x, c1.y), r1),
                    self.stops(color_stops),
                )?;
                RadialGradient::new(
                    start.0,
                    start.1,
                    end.0,
                    end.1,
                    gradient_stops(stops),
                    spread(extend),
                    transform,
                )
            }
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                let mut stops = self.stops(color_stops);
                // tiny-skia sweeps from the smaller angle to the larger; a sweep the other way
                // is the same sweep with its colour line reversed.
                let (start_angle, end_angle) = if start_angle <= end_angle {
                    (start_angle, end_angle)
                } else {
                    stops.reverse();
                    for (offset, _) in &mut stops {
                        *offset = 1.0 - *offset;
                    }
                    (end_angle, start_angle)
                };
                SweepGradient::new(
                    Point::from_xy(c0.x, c0.y),
                    start_angle,
                    end_angle,
                    gradient_stops(stops),
                    spread(extend),
                    transform,
                )
            }
        }
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, transform: Transform) {
        let current = self.transform();
        self.transforms
            .push(current.pre_concat(tiny_skia::Transform::from_row(
                transform.xx,
                transform.yx,
                transform.xy,
                transform.yy,
                transform.dx,
                transform.dy,
            )));
    }

    fn pop_transform(&mut self) {
        self.transforms.pop();
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let path = self.outlines.get(glyph_id).and_then(|outline| {
            let mut pen = Pen(PathBuilder::new());
            outline
                .draw(
                    DrawSettings::unhinted(Size::unscaled(), self.location),
                    &mut pen,
                )
                .ok()?;
            pen.0.finish()
        });
        self.push_clip_path(path);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let path = Rect::from_ltrb(
            clip_box.x_min,
            clip_box.y_min,
            clip_box.x_max,
            clip_box.y_max,
        )
        .map(PathBuilder::from_rect);
        self.push_clip_path(path);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        // A degenerate gradient (no stops, coincident circles, an empty sweep) paints nothing.
        let Some(shader) = self.shader(brush) else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let Some(rect) = Rect::from_xywh(
            0.0,
            0.0,
            self.canvas.width() as f32,
            self.canvas.height() as f32,
        ) else {
            return;
        };
        let clips = std::mem::take(&mut self.clips);
        self.target()
            .fill_rect(rect, &paint, tiny_skia::Transform::identity(), clips.last());
        self.clips = clips;
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        let layer = self.blank.clone();
        self.layers.push((layer, composite_mode));
    }

    fn pop_layer(&mut self) {
        let Some((layer, composite_mode)) = self.layers.pop() else {
            return;
        };
        let paint = PixmapPaint {
            opacity: 1.0,
            blend_mode: blend_mode(composite_mode),
            quality: FilterQuality::Nearest,
        };
        let clips = std::mem::take(&mut self.clips);
        self.target().draw_pixmap(
            0,
            0,
            layer.as_ref(),
            &paint,
            tiny_skia::Transform::identity(),
            clips.last(),
        );
        self.clips = clips;
    }
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}

fn gradient_stops(stops: Vec<(f32, Color)>) -> Vec<GradientStop> {
    stops
        .into_iter()
        .map(|(offset, color)| GradientStop::new(offset, color))
        .collect()
}

fn spread(extend: Extend) -> SpreadMode {
    match extend {
        Extend::Pad => SpreadMode::Pad,
        Extend::Repeat => SpreadMode::Repeat,
        Extend::Reflect => SpreadMode::Reflect,
        // An extend mode a newer font names that skrifa does not know; COLRv1 says to pad.
        Extend::Unknown => SpreadMode::Pad,
    }
}

fn blend_mode(composite_mode: CompositeMode) -> BlendMode {
    match composite_mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::SrcOver => BlendMode::SourceOver,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        // A mode a newer font names that skrifa does not know; drawn as the default.
        CompositeMode::Unknown => BlendMode::SourceOver,
    }
}

type Circle = (Point, f32);

/// A radial gradient whose circles both have a radius of zero or more. skrifa moves the circles
/// onto the colour line's first and last stops, which can leave a negative radius; the gradient
/// is drawn only where the interpolated radius is not negative, so the line is cut where it
/// reaches zero, a stop interpolated at the cut. `None` when no part of it is drawn.
fn clear_of_negative_radii(
    start: Circle,
    end: Circle,
    stops: Vec<(f32, Color)>,
) -> Option<(Circle, Circle, Vec<(f32, Color)>)> {
    let ((c0, r0), (c1, r1)) = (start, end);
    if r0 >= 0.0 && r1 >= 0.0 {
        return Some((start, end, stops));
    }
    if r0 < 0.0 && r1 < 0.0 {
        return None;
    }
    let cut = r0 / (r0 - r1);
    let at_cut = (
        Point::from_xy(c0.x + (c1.x - c0.x) * cut, c0.y + (c1.y - c0.y) * cut),
        0.0,
    );
    let cut_color = color_at(&stops, cut);
    if r0 < 0.0 {
        let span = 1.0 - cut;
        let mut kept = vec![(0.0, cut_color)];
        kept.extend(
            stops
                .into_iter()
                .filter(|&(offset, _)| offset > cut)
                .map(|(offset, color)| ((offset - cut) / span, color)),
        );
        Some((at_cut, end, kept))
    } else {
        let mut kept: Vec<_> = stops
            .into_iter()
            .filter(|&(offset, _)| offset < cut)
            .map(|(offset, color)| (offset / cut, color))
            .collect();
        kept.push((1.0, cut_color));
        Some((start, at_cut, kept))
    }
}

/// The colour line's colour at `offset`, interpolated between the stops either side of it.
fn color_at(stops: &[(f32, Color)], offset: f32) -> Color {
    let after = stops.iter().position(|&(stop, _)| stop >= offset);
    match after {
        None => stops.last().map_or(Color::TRANSPARENT, |&(_, color)| color),
        Some(0) => stops[0].1,
        Some(index) => {
            let (from_offset, from) = stops[index - 1];
            let (to_offset, to) = stops[index];
            let t = if to_offset > from_offset {
                (offset - from_offset) / (to_offset - from_offset)
            } else {
                0.0
            };
            let mix = |a: f32, b: f32| a + (b - a) * t;
            Color::from_rgba(
                mix(from.red(), to.red()),
                mix(from.green(), to.green()),
                mix(from.blue(), to.blue()),
                mix(from.alpha(), to.alpha()),
            )
            .unwrap_or(to)
        }
    }
}
