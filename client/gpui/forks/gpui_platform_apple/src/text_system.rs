//! Aspen fork: GPUI's text system on macOS and iOS. Text is shaped, and each grapheme's face is
//! chosen, by the cosmic-text text system every other platform shapes with
//! (`gpui_renderer_wgpu::CosmicTextSystem`: HarfBuzz through harfrust, the app's fallback order,
//! its lazy faces, and its line layout), and Core Text draws each glyph that text system chose:
//! the same glyph id, from a `CTFont` made from the bytes of the face it was shaped in, at the
//! same variation instance and size. So shaping, clustering, ordering, and fallback are one code
//! on every platform, and only how a glyph is drawn is Apple's, which keeps its antialiasing and
//! its font smoothing.
//!
//! Upstream shapes with Core Text (`CTLine`) and falls back through Core Text's cascade list.
//! The client's text checks found that path joining Arabic apart where a face changes, drawing
//! Mongolian's variation selectors and the tag digits as boxes, and drawing the Hangul filler,
//! none of which HarfBuzz or Chromium do; `client/docs/architecture/gpui-client.md` says more.
//! Whether Core Text draws exactly what HarfBuzz chose is checked on macOS by the text checks'
//! seam check (`client/gpui/app/tests/text/seam.rs`), against the glyphs the cosmic-text text
//! system's own rasterizer (swash) draws from the same face.

use core_foundation::{
    base::TCFType,
    data::CFData,
    dictionary::CFDictionary,
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use core_graphics::{
    base::{CGFloat, CGGlyph, kCGImageAlphaPremultipliedLast},
    color_space::CGColorSpace,
    context::{CGContext, CGTextDrawingMode},
    geometry::CGPoint,
};
use core_text::{
    font::CTFont,
    font_descriptor::{CTFontDescriptor, kCTFontOrientationHorizontal, kCTFontVariationAttribute},
};
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LazyFont, LineLayout,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, Result, SUBPIXEL_VARIANTS_X,
    Size, TextRenderingMode, point, size, swap_rgba_pa_to_bgra,
};
use gpui_renderer_wgpu::CosmicTextSystem;
use gpui_util::collections::FxHashMap;
use parking_lot::RwLock;
use std::{borrow::Cow, sync::Arc};

#[cfg(target_os = "macos")]
use {
    core_foundation::base::CFType,
    gpui::{Hsla, Rgba},
    std::sync::OnceLock,
};

pub use gpui_renderer_wgpu::FaceSource;

#[allow(non_upper_case_globals)]
const kCGImageAlphaOnly: u32 = 7;

/// The family `.SystemUIFont` names, and the one a family that is missing is drawn in: the
/// system's own face, as the system's font files name it (`SFNS.ttf`).
const SYSTEM_FONT: &str = ".SF NS";

/// Aspen fork: text shaped by the cosmic-text text system and drawn by Core Text.
pub struct AppleTextSystem {
    shaper: CosmicTextSystem,
    /// The Core Text face each font the shaper made is drawn from, made the first time one of its
    /// glyphs is drawn. A font is never forgotten (the shaper never forgets one either), so this
    /// holds one entry per font the text system has drawn.
    drawn: RwLock<FxHashMap<FontId, Drawn>>,
}

/// How a font's glyphs are drawn.
#[derive(Clone)]
enum Drawn {
    /// By Core Text, from this face.
    CoreText(Arc<CoreTextFace>),
    /// By the shaper's own rasterizer, since Core Text could not read the face's bytes; logged
    /// once when found.
    Shaper,
}

/// A face as Core Text draws it: from the bytes the shaper shaped with, at the instance it shaped
/// at.
struct CoreTextFace {
    descriptor: CTFontDescriptor,
    /// How many times the font size the shaper shaped the face at (`LazyFont::size_adjust`).
    size_adjust: f32,
}

impl AppleTextSystem {
    /// Create a new AppleTextSystem, over the system's installed faces.
    pub fn new() -> Self {
        Self {
            shaper: CosmicTextSystem::new(SYSTEM_FONT),
            drawn: RwLock::default(),
        }
    }

    /// Aspen fork: the face `font_id` is shaped and drawn from, for checks that shape or draw the
    /// same face with other software. `None` for a font this text system did not make.
    pub fn face_source(&self, font_id: FontId) -> Option<FaceSource> {
        self.shaper.face_source(font_id)
    }

    /// Aspen fork: the text system that shapes for this one and chooses its faces, whose own
    /// rasterizer (swash) the seam check draws each glyph with beside Core Text.
    pub fn shaper(&self) -> &CosmicTextSystem {
        &self.shaper
    }

    /// Aspen fork: whether Core Text draws `font_id`'s glyphs, rather than the shaper's
    /// rasterizer, which draws a face whose bytes Core Text cannot read.
    pub fn draws_with_core_text(&self, font_id: FontId) -> bool {
        matches!(self.drawn(font_id), Drawn::CoreText(_))
    }

    fn drawn(&self, font_id: FontId) -> Drawn {
        if let Some(drawn) = self.drawn.read().get(&font_id) {
            return drawn.clone();
        }
        let drawn = match self.shaper.face_source(font_id) {
            Some(source) => match CoreTextFace::new(&source) {
                Some(face) => Drawn::CoreText(Arc::new(face)),
                None => {
                    log::error!(
                        "Core Text cannot read the face of {} (index {}); its glyphs are drawn \
                         by swash",
                        source.family,
                        source.index
                    );
                    Drawn::Shaper
                }
            },
            None => Drawn::Shaper,
        };
        self.drawn.write().insert(font_id, drawn.clone());
        drawn
    }
}

impl Default for AppleTextSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// The variation axis tag of weight, as Core Text names an axis: its tag as a number.
const WGHT: [u8; 4] = *b"wght";

unsafe extern "C" {
    /// Whether Core Text sets a face's optical size axis by the size it is drawn at: `"auto"`,
    /// its default, which overrides the axis's value given in `kCTFontVariationAttribute`, or
    /// `"none"`. Core Text's own (macOS 10.15, iOS 13); the `core-text` crate does not name it.
    static kCTFontOpticalSizeAttribute: CFStringRef;
}

impl CoreTextFace {
    /// The face `source` names, at its instance, or `None` where Core Text cannot read it.
    fn new(source: &FaceSource) -> Option<Self> {
        let bytes: &[u8] = (*source.data).as_ref();
        let data = if bytes.starts_with(b"ttcf") {
            // Core Text reads a collection's first face, or each named instance of each face, so
            // a face other than the first is given to it as a file of its own.
            CFData::from_buffer(&face_of_collection(bytes, source.index)?)
        } else {
            CFData::from_arc(Arc::new(FaceBytes(source.data.clone())))
        };
        let descriptor = core_text::font_manager::create_font_descriptor_with_data(data).ok()?;
        let face = ttf_parser::Face::parse(bytes, source.index).ok()?;
        // Every axis is set, and the optical size is not set by the size, as Core Text otherwise
        // sets one (`opsz`): the shaper reads every axis but weight at its default.
        let axes: Vec<(CFNumber, CFNumber)> = face
            .variation_axes()
            .into_iter()
            .map(|axis| {
                let value = if axis.tag.to_bytes() == WGHT && source.has_weight_axis {
                    f32::from(source.weight)
                } else {
                    axis.def_value
                };
                (
                    CFNumber::from(i64::from(u32::from_be_bytes(axis.tag.to_bytes()))),
                    CFNumber::from(f64::from(value)),
                )
            })
            .collect();
        let descriptor = if axes.is_empty() {
            descriptor
        } else {
            let variations = CFDictionary::from_CFType_pairs(&axes);
            let (variation_key, optical_size_key) = unsafe {
                (
                    CFString::wrap_under_get_rule(kCTFontVariationAttribute),
                    CFString::wrap_under_get_rule(kCTFontOpticalSizeAttribute),
                )
            };
            let attributes = CFDictionary::from_CFType_pairs(&[
                (variation_key, variations.as_CFType()),
                (
                    optical_size_key,
                    CFString::from_static_string("none").as_CFType(),
                ),
            ]);
            descriptor
                .create_copy_with_attributes(attributes.to_untyped())
                .ok()?
        };
        Some(Self {
            descriptor,
            size_adjust: source.size_adjust,
        })
    }

    /// The face at the size a glyph of `params` is drawn at, the size it was shaped at.
    fn at(&self, params: &RenderGlyphParams) -> CTFont {
        core_text::font::new_from_descriptor(
            &self.descriptor,
            (f32::from(params.font_size) * self.size_adjust) as CGFloat,
        )
    }
}

/// A face's bytes as the shaper holds them, for Core Text to read without a copy: `CFData` keeps
/// them until Core Text lets the data go.
struct FaceBytes(Arc<dyn AsRef<[u8]> + Send + Sync>);

impl AsRef<[u8]> for FaceBytes {
    fn as_ref(&self) -> &[u8] {
        (*self.0).as_ref()
    }
}

/// The face at `index` of an OpenType collection as a font file of its own: its table directory
/// and each table it names, at offsets in the new file. Glyph ids are those of the face in the
/// collection. `None` where the collection is malformed or has no face at `index`.
fn face_of_collection(data: &[u8], index: u32) -> Option<Vec<u8>> {
    let u32_at = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if index >= u32_at(8)? {
        return None;
    }
    let directory = u32_at(12 + 4 * index as usize)? as usize;
    let tables = usize::from(u16::from_be_bytes(
        data.get(directory + 4..directory + 6)?.try_into().ok()?,
    ));
    let header_len = 12 + 16 * tables;
    let mut file = data.get(directory..directory + 12)?.to_vec();
    let mut body = Vec::new();
    for table in 0..tables {
        let record = directory + 12 + 16 * table;
        let offset = u32_at(record + 8)? as usize;
        let len = u32_at(record + 12)?;
        file.extend_from_slice(data.get(record..record + 8)?);
        file.extend_from_slice(&u32::try_from(header_len + body.len()).ok()?.to_be_bytes());
        file.extend_from_slice(&len.to_be_bytes());
        body.extend_from_slice(data.get(offset..offset.checked_add(len as usize)?)?);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    file.extend_from_slice(&body);
    Some(file)
}

impl PlatformTextSystem for AppleTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.shaper.add_fonts(fonts)
    }

    fn add_lazy_fonts(&self, fonts: Vec<LazyFont>) -> bool {
        self.shaper.add_lazy_fonts(fonts)
    }

    fn add_fonts_as(&self, family: &str, fonts: Vec<Vec<u8>>) -> usize {
        self.shaper.add_fonts_as(family, fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.shaper.set_missing_glyph_sink(sink)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.shaper.all_font_names()
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        self.shaper.font_id(font)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.shaper.prewarm_fonts(font_ids)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.shaper.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.shaper.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.shaper.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.shaper.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let face = match self.drawn(params.font_id) {
            Drawn::CoreText(face) => face,
            Drawn::Shaper => return self.shaper.glyph_raster_bounds(params),
        };
        let rect = face
            .at(params)
            .get_bounding_rects_for_glyphs(kCTFontOrientationHorizontal, &[glyph(params)?]);
        if rect.size.width <= 0. || rect.size.height <= 0. {
            return Ok(Bounds::default());
        }
        // Core Text measures y up from the baseline, and GPUI down from it.
        let scale = CGFloat::from(params.scale_factor);
        let (left, right) = (
            rect.origin.x * scale,
            (rect.origin.x + rect.size.width) * scale,
        );
        let (top, bottom) = (
            -(rect.origin.y + rect.size.height) * scale,
            -rect.origin.y * scale,
        );
        let (left, top) = (left.floor() as i32, top.floor() as i32);
        let (right, bottom) = (right.ceil() as i32, bottom.ceil() as i32);
        // A pixel more on each side gives Core Graphics room for antialiasing.
        Ok(Bounds {
            origin: point(DevicePixels(left), DevicePixels(top)),
            size: size(DevicePixels(right - left), DevicePixels(bottom - top)),
        }
        .dilate(DevicePixels(1)))
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        let face = match self.drawn(params.font_id) {
            Drawn::CoreText(face) => face,
            Drawn::Shaper => return self.shaper.rasterize_glyph(params, glyph_bounds),
        };
        rasterize(&face.at(params), glyph(params)?, params, glyph_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        self.shaper.layout_line(text, font_size, font_runs)
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }

    #[cfg(target_os = "macos")]
    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        // When font smoothing is enabled, CoreGraphics thickens glyph strokes by an amount that
        // depends on the foreground color's luminance. We replicate the logic used by CoreGraphics
        // to select between the different levels of dilation.
        if !font_smoothing_allowed_by_user() {
            return 0;
        }
        let rgba: Rgba = color.into();
        let luminance = 0.2126 * rgba.r + 0.7152 * rgba.g + 0.0722 * rgba.b;
        let level = ((4.0 * luminance) + 0.5).floor() as i32;
        level.clamp(0, 4) as u8
    }
}

fn glyph(params: &RenderGlyphParams) -> Result<CGGlyph> {
    Ok(CGGlyph::try_from(params.glyph_id.0)?)
}

/// Draws `glyph` of `font` into a bitmap of `glyph_bounds` (`glyph_raster_bounds`'): coverage
/// alone, or a colour glyph's BGRA with straight alpha, as GPUI's atlas takes them.
fn rasterize(
    font: &CTFont,
    glyph: CGGlyph,
    params: &RenderGlyphParams,
    glyph_bounds: Bounds<DevicePixels>,
) -> Result<(Size<DevicePixels>, Vec<u8>)> {
    if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
        anyhow::bail!("glyph bounds are empty");
    }
    // Add an extra pixel when the subpixel variant isn't zero to make room for anti-aliasing.
    let mut bitmap_size = glyph_bounds.size;
    if params.subpixel_variant.x > 0 {
        bitmap_size.width += DevicePixels(1);
    }
    if params.subpixel_variant.y > 0 {
        bitmap_size.height += DevicePixels(1);
    }
    let (width, height) = (bitmap_size.width.0 as usize, bitmap_size.height.0 as usize);

    let mut bytes;
    let cx;
    if params.is_emoji {
        bytes = vec![0; width * 4 * height];
        cx = CGContext::create_bitmap_context(
            Some(bytes.as_mut_ptr() as *mut _),
            width,
            height,
            8,
            width * 4,
            &CGColorSpace::create_device_rgb(),
            kCGImageAlphaPremultipliedLast,
        );
    } else {
        bytes = vec![0; width * height];
        cx = CGContext::create_bitmap_context(
            Some(bytes.as_mut_ptr() as *mut _),
            width,
            height,
            8,
            width,
            &CGColorSpace::create_device_gray(),
            kCGImageAlphaOnly,
        );
    }

    // Move the origin to the bitmap's bottom left and account for scaling, so the glyph lands
    // where `glyph_raster_bounds` measured it.
    cx.translate(
        -glyph_bounds.origin.x.0 as CGFloat,
        (glyph_bounds.origin.y.0 + glyph_bounds.size.height.0) as CGFloat,
    );
    cx.scale(
        params.scale_factor as CGFloat,
        params.scale_factor as CGFloat,
    );

    let subpixel_shift = params
        .subpixel_variant
        .map(|v| v as f32 / SUBPIXEL_VARIANTS_X as f32);
    cx.set_text_drawing_mode(CGTextDrawingMode::CGTextFill);
    cx.set_allows_antialiasing(true);
    cx.set_should_antialias(true);
    cx.set_allows_font_subpixel_positioning(true);
    cx.set_should_subpixel_position_fonts(true);
    cx.set_allows_font_subpixel_quantization(false);
    cx.set_should_subpixel_quantize_fonts(false);

    if cfg!(target_os = "macos") && params.dilation > 0 {
        let luminance = params.dilation as f64 * 0.25;
        cx.set_should_smooth_fonts(true);
        cx.set_gray_fill_color(luminance, 1.0);
    } else {
        cx.set_gray_fill_color(0.0, 1.0);
    }
    font.draw_glyphs(
        &[glyph],
        &[CGPoint::new(
            (subpixel_shift.x / params.scale_factor) as CGFloat,
            (subpixel_shift.y / params.scale_factor) as CGFloat,
        )],
        cx,
    );

    if params.is_emoji {
        // Convert from RGBA with premultiplied alpha to BGRA with straight alpha.
        for pixel in bytes.chunks_exact_mut(4) {
            swap_rgba_pa_to_bgra(pixel);
        }
    }

    Ok((bitmap_size, bytes))
}

#[cfg(target_os = "macos")]
fn font_smoothing_allowed_by_user() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        use core_foundation_sys::preferences::{
            CFPreferencesCopyAppValue, kCFPreferencesCurrentApplication,
        };

        let key = CFString::new("AppleFontSmoothing");
        let value_ref = unsafe {
            CFPreferencesCopyAppValue(key.as_concrete_TypeRef(), kCFPreferencesCurrentApplication)
        };
        if value_ref.is_null() {
            return true;
        }
        let value = unsafe { CFType::wrap_under_create_rule(value_ref) };
        let Some(number) = value.downcast_into::<CFNumber>() else {
            return true;
        };
        // Only an explicit value of `0` means that font smoothing is disabled.
        number.to_i64() != Some(0)
    })
}

#[cfg(test)]
mod tests {
    use super::face_of_collection;

    /// A collection of two faces, each of one table.
    fn collection() -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"ttcf");
        data.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        data.extend_from_slice(&2u32.to_be_bytes());
        data.extend_from_slice(&20u32.to_be_bytes());
        data.extend_from_slice(&48u32.to_be_bytes());
        for (directory, table) in [(b"head", 76u32), (b"name", 80u32)] {
            data.extend_from_slice(&0x0001_0000u32.to_be_bytes());
            data.extend_from_slice(&1u16.to_be_bytes());
            data.extend_from_slice(&[0; 6]);
            data.extend_from_slice(directory);
            data.extend_from_slice(&7u32.to_be_bytes());
            data.extend_from_slice(&table.to_be_bytes());
            data.extend_from_slice(&3u32.to_be_bytes());
        }
        data.extend_from_slice(b"abc\0xyz\0");
        data
    }

    #[test]
    fn a_face_of_a_collection_is_a_file_of_its_own() {
        let face = face_of_collection(&collection(), 1).unwrap();
        assert_eq!(&face[..4], &0x0001_0000u32.to_be_bytes());
        assert_eq!(&face[12..16], b"name");
        assert_eq!(
            &face[16..20],
            &7u32.to_be_bytes(),
            "the checksum is the table's"
        );
        assert_eq!(
            &face[20..24],
            &28u32.to_be_bytes(),
            "the table follows the directory"
        );
        assert_eq!(&face[24..28], &3u32.to_be_bytes());
        assert_eq!(&face[28..], b"xyz\0", "padded to four bytes");
    }

    #[test]
    fn a_face_past_the_collection_is_none() {
        assert_eq!(face_of_collection(&collection(), 2), None);
        assert_eq!(face_of_collection(b"ttcf", 0), None);
    }
}
