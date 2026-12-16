use anyhow::anyhow;
use core_foundation::{
    array::{CFArray, CFArrayRef},
    attributed_string::CFMutableAttributedString,
    base::{CFIndex, CFRange, CFType, TCFType},
    number::CFNumber,
    string::CFString,
};
use core_graphics::{
    base::{CGFloat, CGGlyph, kCGImageAlphaPremultipliedLast},
    color_space::CGColorSpace,
    context::{CGContext, CGTextDrawingMode},
    geometry::{CGPoint, CGSize},
};
use core_text::{
    font::CTFont,
    font_collection::CTFontCollectionRef,
    font_descriptor::{
        CTFontDescriptor, kCTFontOrientationHorizontal, kCTFontSlantTrait, kCTFontSymbolicTrait,
        kCTFontWeightTrait, kCTFontWidthTrait,
    },
    line::CTLine,
    string_attributes::{kCTFontAttributeName, kCTParagraphStyleAttributeName},
};
use font_kit::{
    font::Font as FontKitFont,
    handle::Handle,
    hinting::HintingOptions,
    metrics::Metrics,
    properties::{Style as FontkitStyle, Weight as FontkitWeight},
    source::SystemSource,
    sources::mem::MemSource,
};
use gpui::{
    Bounds, DevicePixels, Font, FontFallbacks, FontFeatures, FontId, FontMetrics, FontRun,
    FontStyle, FontWeight, GlyphId, GlyphMetrics, LazyFont, LineLayout, Pixels, PlatformTextSystem,
    RenderGlyphParams, Result, SUBPIXEL_VARIANTS_X, ShapedGlyph, ShapedGlyphs, ShapedRun,
    SharedString, Size, TextRenderingMode, point, px, size, swap_rgba_pa_to_bgra,
};
use gpui_util::collections::{FxHashMap, FxHashSet};
use objc2_core_text::{CTParagraphStyle, CTParagraphStyleSetting, CTParagraphStyleSpecifier};
use parking_lot::{RwLock, RwLockUpgradableReadGuard};
use pathfinder_geometry::{
    rect::{RectF, RectI},
    transform2d::Transform2F,
    vector::Vector2F,
};
use smallvec::SmallVec;
use std::{borrow::Cow, char, convert::TryFrom, path::PathBuf, ptr::NonNull, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

#[cfg(target_os = "macos")]
use {
    gpui::{Hsla, Rgba},
    std::sync::OnceLock,
};

use crate::open_type::{WeightAxis, apply_features_and_fallbacks};

#[allow(non_upper_case_globals)]
const kCGImageAlphaOnly: u32 = 7;

/// Aspen fork: upstream's zed-industries/gpui#313, returning the fonts rather than handles to
/// them, so that `add_lazy_fonts`' faces are read without joining the families `load_family`
/// finds by name. Loads each font in `bytes` as its own: the named instances of a variable font
/// (Regular, Bold, ...), the fonts of a collection, or the one font of any other font file.
///
/// Loading the data as a single font would offer only a variable font's default instance and a
/// collection's first font.
fn fonts_in_data(bytes: &Arc<Cow<'static, [u8]>>) -> Result<Vec<FontKitFont>> {
    unsafe extern "C" {
        fn CTFontManagerCreateFontDescriptorsFromData(
            data: core_foundation::data::CFDataRef,
        ) -> CFArrayRef;
    }
    let data = core_foundation::data::CFData::from_arc(Arc::clone(bytes));
    // SAFETY: `data` is a valid CFData. The function follows the Create Rule,
    // so the returned array is owned here and wrapped exactly once.
    let descriptors = unsafe {
        let array_ref = CTFontManagerCreateFontDescriptorsFromData(data.as_concrete_TypeRef());
        if array_ref.is_null() {
            return Err(anyhow!("Could not load font data."));
        }
        CFArray::<CTFontDescriptor>::wrap_under_create_rule(array_ref)
    };
    if descriptors.is_empty() {
        return Err(anyhow!("Font data contains no fonts."));
    }
    Ok(descriptors
        .iter()
        .map(|descriptor| {
            let font = core_text::font::new_from_descriptor(&descriptor, 16.0);
            // SAFETY: `font` is a valid Core Text font that keeps its own
            // reference to the font data.
            unsafe { font_kit::loaders::core_text::Font::from_native_font(&font) }
        })
        .collect())
}

/// Aspen fork: what a face is drawn from, for checks that shape and draw it again with other
/// software, as `gpui_renderer_wgpu`'s `FaceSource` says of the cosmic-text text system's faces
/// (the client's text checks shape it with HarfBuzz).
#[derive(Clone)]
pub struct FaceSource {
    /// The bytes of the file the face is in, a collection's whole.
    pub data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    /// The face's index in a collection; 0 in a file of one face.
    pub index: u32,
    /// The file it was read from, or `None` for a face added from memory (`add_fonts`,
    /// `add_lazy_fonts`) or one Core Text names no file of, whose `data` is a file written from
    /// its tables.
    pub path: Option<PathBuf>,
    /// The family a lazy face was given as (`LazyFont::family`), or the one any other face names.
    pub family: String,
    /// The weight it is drawn at: on its `wght` axis where `has_weight_axis`, else its own.
    pub weight: u16,
    pub has_weight_axis: bool,
}

/// Apple text system using CoreText for font shaping.
pub struct AppleTextSystem(RwLock<AppleTextSystemState>);

#[derive(Clone, PartialEq, Eq, Hash)]
struct FontKey {
    font_family: SharedString,
    font_features: FontFeatures,
    font_fallbacks: Option<FontFallbacks>,
}

struct TabParagraphStyle(CFType);

// This contains only immutable CTParagraphStyle objects, which Core Text permits
// sharing across threads.
unsafe impl Send for TabParagraphStyle {}
unsafe impl Sync for TabParagraphStyle {}

/// Aspen fork: a face the text system shapes and draws with, and what it keeps beside it. 0.3.0
/// keeps the faces and whether each has colour glyphs in two lists; upstream's
/// zed-industries/gpui#477 joins them with the weight axis, as here.
struct LoadedFont {
    font: FontKitFont,
    has_color_glyphs: bool,
    /// The `wght` axis of a face the app gave (`add_fonts`, `add_lazy_fonts`), which is drawn at
    /// the weight asked for on it (`instance_for_weight`); `None` for an installed face, which
    /// keeps its named instances, as Apple's own put no CSS weights on their axes.
    weight_axis: Option<WeightAxis>,
    /// The features it was loaded with, which a family it falls back to is loaded with too.
    features: FontFeatures,
    /// The families text in this font falls back to, as `Font::fallbacks` names them. `layout_line`
    /// draws from the lazy ones among them itself (`face_for`), and Core Text from the rest
    /// through the cascade list `load_family` gives it.
    fallbacks: Option<FontFallbacks>,
    /// The lazy face it was read from (`LazyFaces::faces`), whose ranges alone it draws and whose
    /// size adjustment it is drawn at.
    lazy: Option<usize>,
    /// Its bytes, for a face given from memory (`face_source`).
    data: Option<FaceData>,
}

/// Aspen fork: the bytes a face given from memory was read from, and its index among them.
#[derive(Clone)]
struct FaceData {
    bytes: Arc<Cow<'static, [u8]>>,
    index: u32,
}

/// Aspen fork: the faces the text system reads once text needs them (`add_lazy_fonts`), as a
/// browser fetches an `@font-face` source only once the page holds a character in its
/// `unicode-range`.
#[derive(Default)]
struct LazyFaces {
    faces: Vec<LazyFace>,
    /// Each family's members, in the order given.
    by_family: FxHashMap<SharedString, Vec<usize>>,
    /// For each character asked about, the members whose ranges hold it, of every family.
    by_char: FxHashMap<char, SmallVec<[usize; 2]>>,
}

struct LazyFace {
    font: LazyFont,
    read: LazyRead,
}

enum LazyRead {
    Unread,
    Read(FontId),
    /// Its bytes could not be read, or were no font; logged once and not asked again.
    Failed,
}

impl LazyFaces {
    fn add(&mut self, fonts: Vec<LazyFont>) {
        for font in fonts {
            self.by_family
                .entry(font.family.clone())
                .or_default()
                .push(self.faces.len());
            self.faces.push(LazyFace {
                font,
                read: LazyRead::Unread,
            });
        }
        self.by_char.clear();
    }

    fn is_lazy(&self, family: &str) -> bool {
        self.by_family.contains_key(family)
    }

    fn holds(&self, ix: usize, character: char) -> bool {
        let code = u32::from(character);
        self.faces[ix]
            .font
            .ranges
            .iter()
            .any(|range| range.contains(&code))
    }

    /// The members whose ranges hold `character`, of every family.
    fn holding(&mut self, character: char) -> &[usize] {
        let faces = &self.faces;
        self.by_char.entry(character).or_insert_with(|| {
            let code = u32::from(character);
            faces
                .iter()
                .enumerate()
                .filter(|(_, face)| face.font.ranges.iter().any(|range| range.contains(&code)))
                .map(|(ix, _)| ix)
                .collect()
        })
    }
}

struct AppleTextSystemState {
    memory_source: MemSource,
    system_source: SystemSource,
    fonts: Vec<LoadedFont>,
    font_selections: FxHashMap<Font, FontId>,
    font_ids_by_postscript_name: FxHashMap<String, FontId>,
    font_ids_by_font_key: FxHashMap<FontKey, SmallVec<[FontId; 4]>>,
    /// Aspen fork: upstream's zed-industries/gpui#477. The source face includes its features and
    /// fallbacks. The coordinate is clamped.
    variations: FxHashMap<(FontId, u64), FontId>,
    /// Aspen fork: the bytes of each face `add_fonts` added, by its PostScript name.
    added_data: FxHashMap<String, FaceData>,
    /// Aspen fork: faces read once text needs them (`add_lazy_fonts`).
    lazy: LazyFaces,
    /// Aspen fork: fallback families no face has, which `face_for` passes over without looking
    /// for them again.
    missing_families: FxHashSet<SharedString>,
    tab_paragraph_styles: FxHashMap<(FontId, Pixels), TabParagraphStyle>,
    /// CoreText rebuilds its glyph advance cache for every new `CTFont`, so `layout_line`
    /// keeps the fonts it sets instead of making a fresh one for each run of each line.
    sized_fonts: FxHashMap<(FontId, u32), CTFont>,
}

/// Font sizes can animate, so the cache is cleared rather than left to grow.
const MAX_SIZED_FONTS: usize = 256;

impl AppleTextSystem {
    /// Create a new AppleTextSystem.
    pub fn new() -> Self {
        Self(RwLock::new(AppleTextSystemState {
            memory_source: MemSource::empty(),
            system_source: SystemSource::new(),
            fonts: Vec::new(),
            font_selections: FxHashMap::default(),
            font_ids_by_postscript_name: FxHashMap::default(),
            font_ids_by_font_key: FxHashMap::default(),
            variations: FxHashMap::default(),
            added_data: FxHashMap::default(),
            lazy: LazyFaces::default(),
            missing_families: FxHashSet::default(),
            tab_paragraph_styles: FxHashMap::default(),
            sized_fonts: FxHashMap::default(),
        }))
    }
}

impl AppleTextSystem {
    /// Aspen fork: the face `font_id` draws from, for checks that shape or draw the same face
    /// with other software. `None` for a face whose file cannot be read.
    pub fn face_source(&self, font_id: FontId) -> Option<FaceSource> {
        let state = self.0.read();
        let loaded = state.fonts.get(font_id.0)?;
        let native_font = loaded.font.native_font();
        let (data, index, path): (Arc<dyn AsRef<[u8]> + Send + Sync>, u32, Option<PathBuf>) =
            match &loaded.data {
                Some(data) => (data.bytes.clone(), data.index, None),
                None => match native_font.url().and_then(|url| url.to_path()) {
                    Some(path) => {
                        let bytes = std::fs::read(&path).ok()?;
                        let index = face_index(&bytes, &native_font.postscript_name());
                        (Arc::new(bytes), index, Some(path))
                    }
                    None => (Arc::new(font_from_tables(&native_font)?), 0, None),
                },
            };
        let family = match loaded.lazy {
            Some(ix) => state.lazy.faces[ix].font.family.to_string(),
            None => native_font.family_name(),
        };
        // The coordinate it is drawn at, which an installed face's named instance sets too.
        let axis = WeightAxis::of(&native_font);
        let weight = axis.map_or(loaded.font.properties().weight.0, |axis| {
            axis.current as f32
        });
        Some(FaceSource {
            data,
            index,
            path,
            family,
            weight: weight.round().clamp(1., 1000.) as u16,
            has_weight_axis: axis.is_some(),
        })
    }
}

/// Aspen fork: a font file of `font`'s own tables, for a face Core Text names no file of: the
/// system's monospaced face (`.AppleSystemUIFontMonospaced`, SF Mono) is one. The tables are
/// those Core Text draws from, without the ones it synthesizes; their checksums are left zero,
/// which no reader of a face checks. `None` for a face with no tables.
fn font_from_tables(font: &CTFont) -> Option<Vec<u8>> {
    let mut tables: Vec<(u32, core_foundation::data::CFData)> = font
        .get_available_font_tables()?
        .iter()
        .filter_map(|tag| Some((*tag, font.get_font_table(*tag)?)))
        .collect();
    if tables.is_empty() {
        return None;
    }
    tables.sort_by_key(|(tag, _)| *tag);
    let count = u16::try_from(tables.len()).ok()?;
    // The binary search fields of the table directory, as the OpenType specification defines
    // them.
    let selector = 15 - count.leading_zeros() as u16;
    let search_range = (1u16 << selector) * 16;
    let range_shift = count.checked_mul(16)? - search_range;
    let version: u32 = if tables
        .iter()
        .any(|(tag, _)| [*b"CFF ", *b"CFF2"].contains(&tag.to_be_bytes()))
    {
        u32::from_be_bytes(*b"OTTO")
    } else {
        0x0001_0000
    };
    let mut file = Vec::new();
    file.extend(version.to_be_bytes());
    for field in [count, search_range, selector, range_shift] {
        file.extend(field.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        let length = data.len() as usize;
        file.extend(tag.to_be_bytes());
        file.extend(0u32.to_be_bytes());
        file.extend(u32::try_from(offset).ok()?.to_be_bytes());
        file.extend(u32::try_from(length).ok()?.to_be_bytes());
        offset += length.next_multiple_of(4);
    }
    for (_, data) in &tables {
        file.extend(data.bytes());
        file.resize(file.len().next_multiple_of(4), 0);
    }
    Some(file)
}

/// Aspen fork: the index in `data`, a font file or collection, of the face named
/// `postscript_name`; 0 where none is so named.
fn face_index(data: &[u8], postscript_name: &str) -> u32 {
    let count = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    (0..count)
        .find(|&index| {
            ttf_parser::Face::parse(data, index).is_ok_and(|face| {
                face.names().into_iter().any(|name| {
                    name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME
                        && name.to_string().as_deref() == Some(postscript_name)
                })
            })
        })
        .unwrap_or(0)
}

impl Default for AppleTextSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformTextSystem for AppleTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.write().add_fonts(fonts)
    }

    // Aspen fork: lazy faces, which `layout_line` draws from (`face_for`).
    fn add_lazy_fonts(&self, fonts: Vec<LazyFont>) -> bool {
        self.0.write().add_lazy_fonts(fonts);
        true
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let collection = core_text::font_collection::create_for_all_families();
        // NOTE: We intentionally avoid using `collection.get_descriptors()` here because
        // it has a memory leak bug in core-text v21.0.0. The upstream code uses
        // `wrap_under_get_rule` but `CTFontCollectionCreateMatchingFontDescriptors`
        // follows the Create Rule (caller owns the result), so it should use
        // `wrap_under_create_rule`. We call the function directly with correct memory management.
        unsafe extern "C" {
            fn CTFontCollectionCreateMatchingFontDescriptors(
                collection: CTFontCollectionRef,
            ) -> CFArrayRef;
        }
        let descriptors: Option<CFArray<CTFontDescriptor>> = unsafe {
            let array_ref =
                CTFontCollectionCreateMatchingFontDescriptors(collection.as_concrete_TypeRef());
            if array_ref.is_null() {
                None
            } else {
                Some(CFArray::wrap_under_create_rule(array_ref))
            }
        };
        let Some(descriptors) = descriptors else {
            return names;
        };
        for descriptor in descriptors.into_iter() {
            names.extend(lenient_font_attributes::family_name(&descriptor));
        }
        if let Ok(fonts_in_memory) = self.0.read().memory_source.all_families() {
            names.extend(fonts_in_memory);
        }
        names
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let lock = self.0.upgradable_read();
        if let Some(font_id) = lock.font_selections.get(font) {
            Ok(*font_id)
        } else {
            let mut lock = RwLockUpgradableReadGuard::upgrade(lock);
            let font_key = FontKey {
                font_family: font.family.clone(),
                font_features: font.features.clone(),
                font_fallbacks: font.fallbacks.clone(),
            };
            let candidates = if let Some(font_ids) = lock.font_ids_by_font_key.get(&font_key) {
                font_ids.as_slice()
            } else {
                let font_ids =
                    lock.load_family(&font.family, &font.features, font.fallbacks.as_ref())?;
                lock.font_ids_by_font_key.insert(font_key.clone(), font_ids);
                lock.font_ids_by_font_key[&font_key].as_ref()
            };

            let candidate_properties = candidates
                .iter()
                .map(|font_id| lock.fonts[font_id.0].font.properties())
                .collect::<SmallVec<[_; 4]>>();

            let ix = font_kit::matching::find_best_match(
                &candidate_properties,
                &font_kit::properties::Properties {
                    style: fontkit_style(font.style),
                    weight: fontkit_weight(font.weight),
                    stretch: Default::default(),
                },
            )?;

            let font_id = candidates[ix];
            // Aspen fork: upstream's zed-industries/gpui#477.
            let font_id = lock.instance_for_weight(font_id, font.weight);
            lock.font_selections.insert(font.clone(), font_id);
            Ok(font_id)
        }
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        font_kit_metrics_to_metrics(self.0.read().fonts[font_id.0].font.metrics())
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        Ok(bounds_from_rect(
            self.0.read().fonts[font_id.0]
                .font
                .typographic_bounds(glyph_id.0)?,
        ))
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.read().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        glyph_id: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.read().rasterize_glyph(glyph_id, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        self.0.write().layout_line(text, font_size, font_runs)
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

impl AppleTextSystemState {
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        // Aspen fork: upstream's zed-industries/gpui#313, keeping each face's bytes for
        // `face_source`.
        let mut handles = Vec::new();
        for bytes in fonts {
            let bytes = Arc::new(bytes);
            for font in fonts_in_data(&bytes)? {
                if let Some(postscript_name) = font.postscript_name() {
                    let index = face_index(&bytes, &postscript_name);
                    self.added_data.insert(
                        postscript_name,
                        FaceData {
                            bytes: Arc::clone(&bytes),
                            index,
                        },
                    );
                }
                handles.push(Handle::from_native(&font));
            }
        }
        self.memory_source.add_fonts(handles.into_iter())?;
        Ok(())
    }

    /// Aspen fork: the faces a lazy family is read from. Fonts already chosen are chosen again,
    /// since the cascade list `load_family` gives Core Text names no lazy family.
    fn add_lazy_fonts(&mut self, fonts: Vec<LazyFont>) {
        self.lazy.add(fonts);
        self.font_selections.clear();
        self.font_ids_by_font_key.clear();
        self.missing_families.clear();
    }

    fn load_family(
        &mut self,
        name: &str,
        features: &FontFeatures,
        fallbacks: Option<&FontFallbacks>,
    ) -> Result<SmallVec<[FontId; 4]>> {
        let name = gpui::font_name_with_fallbacks(name, ".AppleSystemUIFont");

        let mut font_ids = SmallVec::new();
        let mut postscript_names_seen = FxHashSet::default();
        // Aspen fork: upstream's zed-industries/gpui#477, which tells an added family apart.
        let (family, added) = match self.memory_source.select_family_by_name(name) {
            Ok(family) => (family, true),
            Err(_) => (self.system_source.select_family_by_name(name)?, false),
        };
        // Aspen fork: Core Text falls back to the families it can find by name, and
        // `layout_line` draws from lazy families itself (`face_for`).
        let cascade = fallbacks.map(|fallbacks| {
            FontFallbacks::from_fonts(
                fallbacks
                    .fallback_list()
                    .iter()
                    .filter(|family| !self.lazy.is_lazy(family))
                    .cloned()
                    .collect(),
            )
        });
        for font in family.fonts() {
            let mut font = font.load()?;

            apply_features_and_fallbacks(&mut font, features, cascade.as_ref())?;
            // This block contains a precautionary fix to guard against loading fonts
            // that might cause panics due to `.unwrap()`s up the chain.
            {
                // We use the 'm' character for text measurements in various spots
                // (e.g., the editor). However, at time of writing some of those usages
                // will panic if the font has no 'm' glyph.
                //
                // Therefore, we check up front that the font has the necessary glyph.
                let has_m_glyph = font.glyph_for_char('m').is_some();

                // HACK: The 'Segoe Fluent Icons' font does not have an 'm' glyph,
                // but we need to be able to load it for rendering Windows icons in
                // the Storybook (on macOS).
                let is_segoe_fluent_icons = font.full_name() == "Segoe Fluent Icons";

                if !has_m_glyph && !is_segoe_fluent_icons {
                    // I spent far too long trying to track down why a font missing the 'm'
                    // character wasn't loading. This log statement will hopefully save
                    // someone else from suffering the same fate.
                    log::warn!(
                        "font '{}' has no 'm' character and was not loaded",
                        font.full_name()
                    );
                    continue;
                }
            }

            // We've seen a number of panics in production caused by calling font.properties()
            // which unwraps a downcast to CFNumber. This is an attempt to avoid the panic,
            // and to try and identify the incalcitrant font.
            let native_font = font.native_font();
            let traits = native_font.all_traits();
            if unsafe {
                !(traits
                    .get(kCTFontSymbolicTrait)
                    .downcast::<CFNumber>()
                    .is_some()
                    && traits
                        .get(kCTFontWidthTrait)
                        .downcast::<CFNumber>()
                        .is_some()
                    && traits
                        .get(kCTFontWeightTrait)
                        .downcast::<CFNumber>()
                        .is_some()
                    && traits
                        .get(kCTFontSlantTrait)
                        .downcast::<CFNumber>()
                        .is_some())
            } {
                log::error!(
                    "Failed to read traits for font {:?} (PostScript name {:?})",
                    font.full_name(),
                    font.postscript_name(),
                );
                continue;
            }

            let Some(postscript_name) = font.postscript_name() else {
                log::warn!(
                    "font {:?} in family {:?} has no PostScript name; skipping",
                    font.full_name(),
                    name,
                );
                continue;
            };
            // Dedup is scoped to this single `load_family` call (issue #55472).
            // The same family can be reloaded later under a different `FontKey`
            // (different features/fallbacks); a global check against
            // `font_ids_by_postscript_name` would skip every already-registered
            // font and leave the second call's `font_ids` empty.
            if !postscript_names_seen.insert(postscript_name.clone()) {
                log::warn!(
                    "skipping duplicate font {:?} with PostScript name {:?} \
                     in family {:?}",
                    font.full_name(),
                    postscript_name,
                    name,
                );
                continue;
            }
            let font_id = FontId(self.fonts.len());
            font_ids.push(font_id);
            // Aspen fork: upstream's zed-industries/gpui#477. Only app-added fonts use CSS weights
            // as axis coordinates. Installed fonts keep their named instances: SF's Ultralight is
            // at 31, not 100.
            let weight_axis = if added {
                WeightAxis::of(&native_font)
            } else {
                None
            };
            let data = self.added_data.get(&postscript_name).cloned();
            self.font_ids_by_postscript_name
                .insert(postscript_name, font_id);
            self.fonts.push(LoadedFont {
                has_color_glyphs: has_color_glyphs(&font),
                font,
                weight_axis,
                features: features.clone(),
                fallbacks: fallbacks.cloned(),
                lazy: None,
                data,
            });
        }
        Ok(font_ids)
    }

    /// Aspen fork: upstream's zed-industries/gpui#477, the font that draws `font_id` at `weight`,
    /// which is `font_id` itself unless it has a weight axis that reaches another coordinate.
    fn instance_for_weight(&mut self, font_id: FontId, weight: FontWeight) -> FontId {
        let Some(axis) = self.fonts[font_id.0]
            .weight_axis
            .and_then(|axis| axis.at_weight(weight))
        else {
            return font_id;
        };
        *self
            .variations
            .entry((font_id, axis.current.to_bits()))
            .or_insert_with(|| {
                let id = FontId(self.fonts.len());
                let source = &self.fonts[font_id.0];
                self.fonts.push(LoadedFont {
                    font: axis.apply(&source.font),
                    has_color_glyphs: source.has_color_glyphs,
                    weight_axis: Some(axis),
                    features: source.features.clone(),
                    fallbacks: source.fallbacks.clone(),
                    lazy: source.lazy,
                    data: source.data.clone(),
                });
                id
            })
    }

    /// Aspen fork: the weight `font_id` draws at, which the faces it falls back to are drawn at.
    fn drawn_weight(&self, font_id: FontId) -> FontWeight {
        let loaded = &self.fonts[font_id.0];
        match loaded.weight_axis {
            Some(axis) => FontWeight(axis.current as f32),
            None => FontWeight(loaded.font.properties().weight.0),
        }
    }

    /// Aspen fork: lazy face `ix`, read the first time it is asked for. `None` where its bytes
    /// cannot be read or are no font, which is logged once.
    fn lazy_face(&mut self, ix: usize) -> Option<FontId> {
        match self.lazy.faces[ix].read {
            LazyRead::Read(font_id) => return Some(font_id),
            LazyRead::Failed => return None,
            LazyRead::Unread => {}
        }
        let lazy = &self.lazy.faces[ix].font;
        let read = (lazy.load)().and_then(|bytes| {
            let bytes = Arc::new(Cow::Owned(bytes));
            // A variable face is one font per named instance, each with every coordinate of its
            // axes; `instance_for_weight` sets the one drawn.
            let font = fonts_in_data(&bytes)?
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("no font in the face's bytes"))?;
            Ok((font, bytes))
        });
        let (font, bytes) = match read {
            Ok(read) => read,
            Err(error) => {
                log::error!("could not read a face of {}: {error:#}", lazy.family);
                self.lazy.faces[ix].read = LazyRead::Failed;
                return None;
            }
        };
        let font_id = FontId(self.fonts.len());
        self.fonts.push(LoadedFont {
            has_color_glyphs: has_color_glyphs(&font),
            weight_axis: WeightAxis::of(&font.native_font()),
            features: FontFeatures::default(),
            fallbacks: None,
            lazy: Some(ix),
            data: Some(FaceData { bytes, index: 0 }),
            font,
        });
        self.lazy.faces[ix].read = LazyRead::Read(font_id);
        Some(font_id)
    }

    /// Aspen fork: whether `font_id` draws `character`: has a glyph for it, and, for a lazy face,
    /// holds it in its ranges.
    fn covers(&self, font_id: FontId, character: char) -> bool {
        let loaded = &self.fonts[font_id.0];
        loaded.lazy.is_none_or(|ix| self.lazy.holds(ix, character))
            && loaded.font.glyph_for_char(character).is_some()
    }

    fn draws(&self, font_id: FontId, grapheme: &str) -> bool {
        cosmic_text::face_draws(
            grapheme,
            |character| self.covers(font_id, character),
            self.fonts[font_id.0].has_color_glyphs,
        )
    }

    /// Aspen fork: reads the lazy faces `grapheme` needs in `primary`'s fallback families, as the
    /// wgpu fork's `read_lazy_faces` does: each character is looked for along the families, as a
    /// browser walks `font-family`, up to the first family with a face that has it, reading the
    /// unread members of each lazy family on the way whose ranges hold it, of the primary's
    /// slant, or upright where the family has none of that slant. A member, read so, that lacks
    /// it after all is passed, as a browser passes a slice whose `unicode-range` holds a
    /// character its `cmap` lacks.
    fn read_lazy_faces(&mut self, primary: FontId, families: &[String], grapheme: &str) {
        let italic = self.fonts[primary.0].font.properties().style != FontkitStyle::Normal;
        for character in grapheme.chars() {
            let holding: SmallVec<[usize; 2]> = self.lazy.holding(character).into();
            for family in families {
                if !self.lazy.is_lazy(family) {
                    if self
                        .fallback_face(primary, family)
                        .is_some_and(|font_id| self.covers(font_id, character))
                    {
                        break;
                    }
                    continue;
                }
                // The last given first, as CSS tries a family's `@font-face` rules.
                let members: SmallVec<[usize; 2]> = holding
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&ix| *self.lazy.faces[ix].font.family == **family)
                    .collect();
                let has_slant = members
                    .iter()
                    .any(|&ix| self.lazy.faces[ix].font.italic == italic);
                let found = members.into_iter().any(|ix| {
                    (!has_slant || self.lazy.faces[ix].font.italic == italic)
                        && self
                            .lazy_face(ix)
                            .is_some_and(|font_id| self.covers(font_id, character))
                });
                if found {
                    break;
                }
            }
        }
    }

    /// Aspen fork: the face a family that is not lazy gives a fallback chain: its first, with
    /// `primary`'s features and no fallbacks of its own, so it cannot pull in another chain.
    /// `None` for a family no face has, which is passed over, so a typo in settings still lets
    /// the primary family load.
    fn fallback_face(&mut self, primary: FontId, family: &str) -> Option<FontId> {
        if self.missing_families.contains(family) {
            return None;
        }
        let font_key = FontKey {
            font_family: SharedString::from(family.to_owned()),
            font_features: self.fonts[primary.0].features.clone(),
            font_fallbacks: None,
        };
        if let Some(font_ids) = self.font_ids_by_font_key.get(&font_key) {
            return font_ids.first().copied();
        }
        match self.load_family(family, &font_key.font_features, None) {
            Ok(font_ids) => {
                let first = font_ids.first().copied();
                self.font_ids_by_font_key.insert(font_key, font_ids);
                first
            }
            Err(error) => {
                log::warn!("fallback family {family:?} was not found: {error:#}");
                self.missing_families
                    .insert(SharedString::from(family.to_owned()));
                None
            }
        }
    }

    /// Aspen fork: the faces `primary`'s text falls back to, in order, as the wgpu fork resolves
    /// a chain: every face read of a lazy family, the last given first, as CSS tries the last
    /// `@font-face` rule of a family first where several rules' ranges hold a character, and the
    /// first face of any other family.
    fn chain(&mut self, primary: FontId, families: &[String]) -> SmallVec<[FontId; 8]> {
        let mut chain = SmallVec::new();
        for family in families {
            if let Some(members) = self.lazy.by_family.get(family.as_str()) {
                chain.extend(members.iter().rev().filter_map(
                    |&ix| match self.lazy.faces[ix].read {
                        LazyRead::Read(font_id) => Some(font_id),
                        LazyRead::Unread | LazyRead::Failed => None,
                    },
                ));
            } else if let Some(font_id) = self.fallback_face(primary, family) {
                chain.push(font_id);
            }
        }
        chain
    }

    /// Aspen fork: the face of `chain` that draws `grapheme`, as the wgpu fork's
    /// `pick_covering_slot` chooses it: the whole grapheme, not its first character alone, in a
    /// colour face where it asks for an emoji and in another where it asks for text
    /// (`cosmic_text::face_draws`). The primary face is tried first (but for a narrow no-break
    /// space the face the grapheme before it took has), then the face the grapheme before it
    /// took, then the chain in order; `None` where the primary draws it, and where none does,
    /// which leaves the system's faces to Core Text's cascade list.
    fn face_for(
        &self,
        grapheme: &str,
        current: Option<FontId>,
        primary: FontId,
        chain: &[FontId],
    ) -> Option<FontId> {
        if grapheme.len() == 1 && grapheme.is_ascii() {
            return None;
        }
        // A narrow no-break space stays in the face of the text before it where that face has one
        // of its own: Mongolian writes it between a word and its suffix and shapes the suffix by
        // it, which the primary face drawing it from its own space (`cosmic_text::face_has`) would
        // cut off.
        if grapheme == "\u{202F}"
            && let Some(current) = current
            && self.covers(current, '\u{202F}')
        {
            return Some(current);
        }
        if self.draws(primary, grapheme) {
            return None;
        }
        if let Some(current) = current
            && self.draws(current, grapheme)
        {
            return Some(current);
        }
        if let Some(&font_id) = chain.iter().find(|&&font_id| self.draws(font_id, grapheme)) {
            return Some(font_id);
        }
        // A grapheme that asks for an emoji or for text no face of the chain draws so is left to
        // the system's faces, as Chromium leaves it, rather than drawn in a face of the other
        // kind.
        if cosmic_text::Presentation::of(grapheme) != cosmic_text::Presentation::Either {
            return None;
        }
        // Where no face has all of it, the first that has its first character.
        let first = grapheme.chars().next()?;
        if self.covers(primary, first) {
            return None;
        }
        chain
            .iter()
            .copied()
            .find(|&font_id| self.covers(font_id, first))
    }

    /// Aspen fork: `font_runs` with each run that falls back to a lazy family cut where the face
    /// drawing its graphemes changes (`face_for`), each part in the face that draws it, and runs
    /// of one font joined first: GPUI splits a run where only its colour changes (a selection),
    /// and a selection must never change which face draws what, nor how it is shaped. A part in
    /// a fallback face is drawn at the weight its run's font draws at.
    fn faces_of_runs(&mut self, text: &str, font_runs: &[FontRun]) -> SmallVec<[FontRun; 4]> {
        let mut joined = SmallVec::<[FontRun; 4]>::with_capacity(font_runs.len());
        for run in font_runs.iter().filter(|run| run.len > 0) {
            match joined.last_mut() {
                Some(last) if last.font_id == run.font_id => last.len += run.len,
                _ => joined.push(*run),
            }
        }
        if self.lazy.faces.is_empty() {
            return joined;
        }
        let mut parts = SmallVec::<[FontRun; 4]>::with_capacity(joined.len());
        let mut offset = 0;
        for run in joined {
            let range = offset..offset + run.len;
            offset += run.len;
            let primary = run.font_id;
            let families = match &self.fonts[primary.0].fallbacks {
                Some(fallbacks)
                    if fallbacks
                        .fallback_list()
                        .iter()
                        .any(|family| self.lazy.is_lazy(family)) =>
                {
                    fallbacks.clone()
                }
                _ => {
                    parts.push(run);
                    continue;
                }
            };
            let families = families.fallback_list();
            let weight = self.drawn_weight(primary);
            let mut chain = self.chain(primary, families);
            let mut current = None;
            let mut start = range.start;
            for (grapheme_start, grapheme) in text[range.clone()].grapheme_indices(true) {
                let grapheme_start = range.start + grapheme_start;
                if !(grapheme.len() == 1 && grapheme.is_ascii()) && !self.draws(primary, grapheme) {
                    let read = self.fonts.len();
                    self.read_lazy_faces(primary, families, grapheme);
                    if self.fonts.len() != read {
                        chain = self.chain(primary, families);
                    }
                }
                let face = self.face_for(grapheme, current, primary, &chain);
                if face != current {
                    if grapheme_start > start {
                        let font_id =
                            current.map_or(primary, |face| self.instance_for_weight(face, weight));
                        parts.push(FontRun {
                            font_id,
                            len: grapheme_start - start,
                        });
                    }
                    start = grapheme_start;
                    current = face;
                }
            }
            if range.end > start {
                let font_id =
                    current.map_or(primary, |face| self.instance_for_weight(face, weight));
                parts.push(FontRun {
                    font_id,
                    len: range.end - start,
                });
            }
        }
        parts
    }

    /// Aspen fork: how much larger than its text a face is drawn (`LazyFont::size_adjust`).
    fn size_adjust(&self, font_id: FontId) -> f32 {
        self.fonts[font_id.0]
            .lazy
            .map_or(1., |ix| self.lazy.faces[ix].font.size_adjust)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        Ok(size_from_vector2f(
            self.fonts[font_id.0].font.advance(glyph_id.0)?,
        ))
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.fonts[font_id.0].font.glyph_for_char(ch).map(GlyphId)
    }

    fn id_for_native_font(&mut self, requested_font: CTFont) -> FontId {
        let postscript_name = requested_font.postscript_name();
        if let Some(font_id) = self.font_ids_by_postscript_name.get(&postscript_name) {
            *font_id
        } else {
            let font_id = FontId(self.fonts.len());
            self.font_ids_by_postscript_name
                .insert(postscript_name, font_id);
            // Aspen fork: from its descriptor, not its `CGFont`, so that it keeps the file it was
            // read from (`face_source`) and the coordinates of its axes.
            let font = core_text::font::new_from_descriptor(&requested_font.copy_descriptor(), 16.);
            // SAFETY: `font` is a valid Core Text font.
            let font = unsafe { font_kit::loaders::core_text::Font::from_native_font(&font) };
            self.fonts.push(LoadedFont {
                has_color_glyphs: has_color_glyphs(&font),
                font,
                weight_axis: None,
                features: FontFeatures::default(),
                fallbacks: None,
                lazy: None,
                data: None,
            });
            font_id
        }
    }

    fn is_emoji(&self, font_id: FontId) -> bool {
        self.fonts
            .get(font_id.0)
            .is_some_and(|loaded| loaded.has_color_glyphs)
    }

    fn raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let font = &self.fonts[params.font_id.0].font;
        let scale = Transform2F::from_scale(params.scale_factor);
        let bounds: Bounds<DevicePixels> = bounds_from_rect_i(font.raster_bounds(
            params.glyph_id.0,
            // Aspen fork: drawn at the size it was shaped at (`LazyFont::size_adjust`).
            f32::from(params.font_size) * self.size_adjust(params.font_id),
            scale,
            HintingOptions::None,
            font_kit::canvas::RasterizationOptions::GrayscaleAa,
        )?);

        // Expand the bounds by 1 pixel on each side to give CG room for anti-aliasing.
        Ok(bounds.dilate(DevicePixels(1)))
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        } else {
            // Add an extra pixel when the subpixel variant isn't zero to make room for anti-aliasing.
            let mut bitmap_size = glyph_bounds.size;
            if params.subpixel_variant.x > 0 {
                bitmap_size.width += DevicePixels(1);
            }
            if params.subpixel_variant.y > 0 {
                bitmap_size.height += DevicePixels(1);
            }
            let bitmap_size = bitmap_size;

            let mut bytes;
            let cx;
            if params.is_emoji {
                bytes = vec![0; bitmap_size.width.0 as usize * 4 * bitmap_size.height.0 as usize];
                cx = CGContext::create_bitmap_context(
                    Some(bytes.as_mut_ptr() as *mut _),
                    bitmap_size.width.0 as usize,
                    bitmap_size.height.0 as usize,
                    8,
                    bitmap_size.width.0 as usize * 4,
                    &CGColorSpace::create_device_rgb(),
                    kCGImageAlphaPremultipliedLast,
                );
            } else {
                bytes = vec![0; bitmap_size.width.0 as usize * bitmap_size.height.0 as usize];
                cx = CGContext::create_bitmap_context(
                    Some(bytes.as_mut_ptr() as *mut _),
                    bitmap_size.width.0 as usize,
                    bitmap_size.height.0 as usize,
                    8,
                    bitmap_size.width.0 as usize,
                    &CGColorSpace::create_device_gray(),
                    kCGImageAlphaOnly,
                );
            }

            // Move the origin to bottom left and account for scaling, this
            // makes drawing text consistent with the font-kit's raster_bounds.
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
            self.fonts[params.font_id.0]
                .font
                .native_font()
                // Aspen fork: drawn at the size it was shaped at (`LazyFont::size_adjust`).
                .clone_with_font_size(
                    (f32::from(params.font_size) * self.size_adjust(params.font_id)) as CGFloat,
                )
                .draw_glyphs(
                    &[params.glyph_id.0 as CGGlyph],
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
    }

    fn sized_font(&mut self, font_id: FontId, size: Pixels) -> CTFont {
        let key = (font_id, f32::from(size).to_bits());
        if let Some(font) = self.sized_fonts.get(&key) {
            return font.clone();
        }
        if self.sized_fonts.len() >= MAX_SIZED_FONTS {
            self.sized_fonts.clear();
        }
        let font = self.fonts[font_id.0]
            .font
            .native_font()
            .clone_with_font_size(size.into());
        self.sized_fonts.insert(key, font.clone());
        font
    }

    fn layout_line(&mut self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        // Aspen fork: runs of one font joined, and the faces each part of a run is drawn in.
        let asked_runs = font_runs;
        let parts = self.faces_of_runs(text, font_runs);
        let font_runs = &parts[..];
        // Construct the attributed string, converting UTF8 ranges to UTF16 ranges.
        let mut string = CFMutableAttributedString::new();
        // Aspen fork: upstream's zed-industries/gpui#477. Where each run ends, in UTF-16, and the
        // font it was set in.
        let mut requested_fonts = SmallVec::<[(CFIndex, CTFont); 4]>::new();
        let mut max_ascent = 0.0f32;
        let mut max_descent = 0.0f32;

        // Aspen fork: a line's ascent and descent are those of the fonts its runs ask for, never
        // of a face drawing part of it, as the wgpu fork's `asked_extent` gives them.
        for run in asked_runs.iter().filter(|run| run.len > 0) {
            let font_metrics = self.fonts[run.font_id.0].font.metrics();
            let font_scale = f32::from(font_size) / font_metrics.units_per_em as f32;
            max_ascent = max_ascent.max(font_metrics.ascent * font_scale);
            max_descent = max_descent.max(-font_metrics.descent * font_scale);
        }

        {
            let mut text = text;
            // CoreText merges adjacent runs that end up in equal fonts, including runs of
            // different fonts that fall back to the same one, so every other run that inserts
            // text is set a hair larger to keep ligatures from forming across them. The first
            // run keeps its exact size: SF tracks by its exact point size, and a nudged size
            // draws wider or narrower than AppKit sets the same text.
            let mut break_ligature = false;
            for run in font_runs {
                let text_run;
                (text_run, text) = text.split_at(run.len);

                let utf16_start = string.char_len(); // insert at end of string
                // note: replace_str may silently ignore codepoints it dislikes (e.g., BOM at start of string)
                string.replace_str(&CFString::new(text_run), CFRange::init(utf16_start, 0));
                let utf16_end = string.char_len();

                let length = utf16_end - utf16_start;
                let cf_range = CFRange::init(utf16_start, length);

                // Aspen fork: a face drawn larger than its text is shaped at its own size
                // (`LazyFont::size_adjust`).
                let font_size = px(f32::from(font_size) * self.size_adjust(run.font_id));
                let font_size = if break_ligature {
                    px(f32::from(font_size).next_up())
                } else {
                    font_size
                };
                let sized_font = self.sized_font(run.font_id, font_size);
                unsafe {
                    string.set_attribute(cf_range, kCTFontAttributeName, &sized_font);
                }
                requested_fonts.push((utf16_end, sized_font));
                if length > 0 {
                    break_ligature = !break_ligature;
                }
            }
        }
        if let Some(first_run) = asked_runs.first() {
            let paragraph_style = self
                .tab_paragraph_styles
                .entry((first_run.font_id, font_size))
                .or_insert_with(|| {
                    let mut space = CFMutableAttributedString::new();
                    space.replace_str(&CFString::new(" "), CFRange::init(0, 0));
                    let font = &self.fonts[first_run.font_id.0].font;
                    unsafe {
                        space.set_attribute(
                            CFRange::init(0, 1),
                            kCTFontAttributeName,
                            &font.native_font().clone_with_font_size(font_size.into()),
                        );
                    }
                    let space = CTLine::new_with_attributed_string(space.as_concrete_TypeRef());
                    let interval = 4.0 * space.get_typographic_bounds().width;
                    let tab_stops = CFArray::<CFType>::from_CFTypes(&[]);
                    let tab_stops = tab_stops.as_concrete_TypeRef();
                    let settings = [
                        CTParagraphStyleSetting {
                            spec: CTParagraphStyleSpecifier::TabStops,
                            valueSize: std::mem::size_of_val(&tab_stops),
                            value: NonNull::from(&tab_stops).cast(),
                        },
                        CTParagraphStyleSetting {
                            spec: CTParagraphStyleSpecifier::DefaultTabInterval,
                            valueSize: std::mem::size_of_val(&interval),
                            value: NonNull::from(&interval).cast(),
                        },
                    ];
                    let paragraph_style =
                        unsafe { CTParagraphStyle::new(settings.as_ptr(), settings.len()) };
                    TabParagraphStyle(unsafe {
                        CFType::wrap_under_get_rule(
                            (&*paragraph_style as *const CTParagraphStyle).cast(),
                        )
                    })
                });
            unsafe {
                string.set_attribute(
                    CFRange::init(0, string.char_len()),
                    kCTParagraphStyleAttributeName,
                    &paragraph_style.0,
                );
            }
        }
        // Retrieve the glyphs from the shaped line, converting UTF16 offsets to UTF8 offsets.
        let line = CTLine::new_with_attributed_string(string.as_concrete_TypeRef());
        let glyph_runs = line.glyph_runs();
        let mut runs = Vec::<(FontId, Vec<ShapedGlyph>)>::with_capacity(glyph_runs.len() as usize);
        let mut ix_converter = StringIndexConverter::new(text);
        // Aspen fork: each glyph's position across the line and whether its font gives it an
        // advance, in the order of the line's glyphs, from which `pens` gives each glyph's
        // metrics (`GlyphMetrics`), which GPUI lays lines out from, once every run is read.
        let mut placed = Vec::<(CGFloat, bool)>::new();
        for run in glyph_runs.into_iter() {
            let attributes = run.attributes().unwrap();
            let font = unsafe {
                attributes
                    .get(kCTFontAttributeName)
                    .downcast::<CTFont>()
                    .unwrap()
            };
            // Aspen fork: the advance the font gives each glyph, which `pens` reads.
            let run_glyphs = run.glyphs();
            let mut nominal = vec![CGSize::new(0., 0.); run_glyphs.len()];
            // SAFETY: `nominal` has room for an advance for each of the run's glyphs.
            unsafe {
                font.get_advances_for_glyphs(
                    kCTFontOrientationHorizontal,
                    run_glyphs.as_ptr(),
                    nominal.as_mut_ptr(),
                    run_glyphs.len() as CFIndex,
                )
            };
            // Aspen fork: upstream's zed-industries/gpui#477. PostScript names don't distinguish
            // feature and fallback configurations, nor a variable face's weights, nor the slices
            // of a family cut by Unicode range. Use the source run's ID unless Core Text
            // substituted a different font.
            let indices = run.string_indices();
            let Some(&first) = indices.first() else {
                continue;
            };
            let source = requested_fonts.partition_point(|(end, _)| *end <= first);
            // Aspen fork: Core Text may report a run in a copy of the font it was set in that is
            // not `CFEqual` to it (the colour emoji face's), which is that font still where it
            // has its PostScript name and comes from the same place: a face added from bytes has
            // no file, so an installed face of the same name (the system's Noto Sans Kannada
            // beside the client's) is never taken for it.
            let font_id = if requested_fonts.get(source).is_some_and(|(_, requested)| {
                *requested == font
                    || (requested.postscript_name() == font.postscript_name()
                        && requested.url().and_then(|url| url.to_path())
                            == font.url().and_then(|url| url.to_path()))
            }) {
                font_runs[source].font_id
            } else {
                self.id_for_native_font(font)
            };
            let is_emoji = self.is_emoji(font_id);

            let glyphs = match runs.last_mut() {
                Some((run_font_id, glyphs)) if *run_font_id == font_id => glyphs,
                _ => {
                    let capacity = run.glyph_count().try_into().unwrap_or(0);
                    runs.push((font_id, Vec::with_capacity(capacity)));
                    &mut runs.last_mut().unwrap().1
                }
            };
            let positions = run.positions();
            for (((&glyph_id, position), &glyph_utf16_ix), nominal) in run_glyphs
                .iter()
                .zip(positions.iter())
                .zip(indices.iter())
                .zip(&nominal)
            {
                let glyph_utf16_ix = usize::try_from(glyph_utf16_ix).unwrap();
                if ix_converter.utf16_ix > glyph_utf16_ix {
                    // We cannot reuse current index converter, as it can only seek forward. Restart the search.
                    ix_converter = StringIndexConverter::new(text);
                }
                ix_converter.advance_to_utf16_ix(glyph_utf16_ix);
                glyphs.push(ShapedGlyph {
                    id: GlyphId(glyph_id as u32),
                    // Aspen fork: Core Text's y points up and GPUI's down (a glyph is painted at
                    // the baseline plus its y), so a mark Core Text raises is raised here too.
                    position: point(position.x as f32, -position.y as f32).map(px),
                    index: ix_converter.utf8_ix,
                    is_emoji,
                });
                placed.push((position.x, nominal.width != 0.));
            }
        }
        let typographic_bounds = line.get_typographic_bounds();
        let mut pens = pens(&placed, typographic_bounds.width).into_iter();
        let runs = runs
            .into_iter()
            .map(|(font_id, glyphs)| {
                let metrics = pens.by_ref().take(glyphs.len()).collect();
                ShapedRun {
                    font_id,
                    glyphs: ShapedGlyphs::from_vec_with_metrics(glyphs, metrics),
                }
            })
            .collect();
        LineLayout {
            runs,
            font_size,
            width: typographic_bounds.width.into(),
            ascent: max_ascent.into(),
            descent: max_descent.into(),
            len: text.len(),
        }
    }
}

/// Aspen fork: each glyph's pen and how far it moves it (`GlyphMetrics`), as HarfBuzz would
/// give them, from `placed`: each of the line's glyphs' positions, in the order they are drawn in,
/// left to right, in either direction, and whether its font gives it an advance. `width` is the
/// line's.
///
/// Core Text gives only where each glyph is drawn, its pen and offset together; its advances are
/// the distances between those places, so a mark drawn right of its base, which a right-to-left
/// run puts before its base, advances backwards. So a glyph its font gives no advance (a mark, a
/// joiner) is set at the pen and moves it nowhere, and every other glyph is set at the pen and
/// moves it to where the next such glyph is drawn, or to the line's end. A glyph drawn back over
/// the cluster before it (Geeza Pro's Arabic) never moves the pen back, so the clusters lie end
/// to end and their advances come to the line's width.
fn pens(placed: &[(CGFloat, bool)], width: CGFloat) -> Vec<GlyphMetrics> {
    // Where the next glyph with an advance after each glyph is drawn, or the line's end.
    let mut next = vec![width; placed.len()];
    for ix in (1..placed.len()).rev() {
        let (x, spacing) = placed[ix];
        next[ix - 1] = if spacing { x } else { next[ix] };
    }
    let mut pen: CGFloat = 0.;
    placed
        .iter()
        .zip(next)
        .map(|(&(_, spacing), next)| {
            let start = pen;
            if spacing {
                pen = pen.max(next);
            }
            GlyphMetrics {
                pen_x: px(start as f32),
                advance: px((pen - start) as f32),
            }
        })
        .collect()
}

#[derive(Debug, Clone)]
struct StringIndexConverter<'a> {
    text: &'a str,
    /// Index in UTF-8 bytes
    utf8_ix: usize,
    /// Index in UTF-16 code units
    utf16_ix: usize,
}

impl<'a> StringIndexConverter<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            utf8_ix: 0,
            utf16_ix: 0,
        }
    }

    fn advance_to_utf16_ix(&mut self, utf16_target: usize) {
        for (ix, c) in self.text[self.utf8_ix..].char_indices() {
            if self.utf16_ix >= utf16_target {
                self.utf8_ix += ix;
                return;
            }
            self.utf16_ix += c.len_utf16();
        }
        self.utf8_ix = self.text.len();
    }
}

fn has_color_glyphs(font: &FontKitFont) -> bool {
    const fn tag(bytes: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*bytes)
    }

    let font = font.native_font();
    font.get_font_table(tag(b"COLR")).is_some()
        || font.get_font_table(tag(b"CBDT")).is_some()
        || font.get_font_table(tag(b"sbix")).is_some()
}

fn font_kit_metrics_to_metrics(metrics: Metrics) -> FontMetrics {
    FontMetrics {
        units_per_em: metrics.units_per_em,
        ascent: metrics.ascent,
        descent: metrics.descent,
        line_gap: metrics.line_gap,
        underline_position: metrics.underline_position,
        underline_thickness: metrics.underline_thickness,
        cap_height: metrics.cap_height,
        x_height: metrics.x_height,
        bounding_box: bounds_from_rect(metrics.bounding_box),
    }
}

fn bounds_from_rect(rect: RectF) -> Bounds<f32> {
    Bounds {
        origin: point(rect.origin_x(), rect.origin_y()),
        size: size(rect.width(), rect.height()),
    }
}

fn bounds_from_rect_i(rect: RectI) -> Bounds<DevicePixels> {
    Bounds {
        origin: point(DevicePixels(rect.origin_x()), DevicePixels(rect.origin_y())),
        size: size(DevicePixels(rect.width()), DevicePixels(rect.height())),
    }
}

// impl From<Vector2I> for Size<DevicePixels> {
//     fn from(value: Vector2I) -> Self {
//         size(value.x().into(), value.y().into())
//     }
// }

// impl From<RectI> for Bounds<i32> {
//     fn from(rect: RectI) -> Self {
//         Bounds {
//             origin: point(rect.origin_x(), rect.origin_y()),
//             size: size(rect.width(), rect.height()),
//         }
//     }
// }

// impl From<Point<u32>> for Vector2I {
//     fn from(size: Point<u32>) -> Self {
//         Vector2I::new(size.x as i32, size.y as i32)
//     }
// }

fn size_from_vector2f(vec: Vector2F) -> Size<f32> {
    size(vec.x(), vec.y())
}

fn fontkit_weight(value: FontWeight) -> FontkitWeight {
    FontkitWeight(value.0)
}

fn fontkit_style(style: FontStyle) -> FontkitStyle {
    match style {
        FontStyle::Normal => FontkitStyle::Normal,
        FontStyle::Italic => FontkitStyle::Italic,
        FontStyle::Oblique => FontkitStyle::Oblique,
    }
}

// Some fonts may have no attributes despite `core_text` requiring them (and panicking).
// This is the same version as `core_text` has without `expect` calls.
mod lenient_font_attributes {
    use core_foundation::{
        base::{CFRetain, CFType, TCFType},
        string::{CFString, CFStringRef},
    };
    use core_text::font_descriptor::{
        CTFontDescriptor, CTFontDescriptorCopyAttribute, kCTFontFamilyNameAttribute,
    };

    pub fn family_name(descriptor: &CTFontDescriptor) -> Option<String> {
        unsafe { get_string_attribute(descriptor, kCTFontFamilyNameAttribute) }
    }

    fn get_string_attribute(
        descriptor: &CTFontDescriptor,
        attribute: CFStringRef,
    ) -> Option<String> {
        unsafe {
            let value = CTFontDescriptorCopyAttribute(descriptor.as_concrete_TypeRef(), attribute);
            if value.is_null() {
                return None;
            }

            let value = CFType::wrap_under_create_rule(value);
            assert!(value.instance_of::<CFString>());
            let s = wrap_under_get_rule(value.as_CFTypeRef() as CFStringRef);
            Some(s.to_string())
        }
    }

    unsafe fn wrap_under_get_rule(reference: CFStringRef) -> CFString {
        unsafe {
            assert!(!reference.is_null(), "Attempted to create a NULL object.");
            let reference = CFRetain(reference as *const ::std::os::raw::c_void) as CFStringRef;
            TCFType::wrap_under_create_rule(reference)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_SIZED_FONTS;
    use crate::AppleTextSystem;
    use core_foundation::base::TCFType;
    use gpui::{
        FontFallbacks, FontFeatures, FontId, FontRun, GlyphId, PlatformTextSystem, font, px,
    };
    use std::sync::Arc;

    #[test]
    fn color_glyph_support_is_detected_from_tables() {
        let fonts = AppleTextSystem::new();
        fonts
            .add_fonts(vec![
                std::borrow::Cow::Borrowed(include_bytes!(
                    "../../../assets/fonts/lilex/Lilex-Regular.ttf"
                )),
                std::borrow::Cow::Borrowed(include_bytes!(
                    "../../gpui/test_fonts/GpuiTestColor.ttf"
                )),
            ])
            .unwrap();

        let monochrome_id = fonts.font_id(&font("Lilex")).unwrap();
        let color_id = fonts.font_id(&font("GpuiTestColor")).unwrap();
        let state = fonts.0.read();
        assert!(!state.is_emoji(monochrome_id));
        assert!(state.is_emoji(color_id));
    }

    #[test]
    fn test_reload_family_with_features_and_fallbacks() {
        let fonts = AppleTextSystem::new();
        let mut font = font("Helvetica");
        let original_id = fonts.font_id(&font).unwrap();
        font.features = FontFeatures::disable_ligatures();
        font.fallbacks = Some(FontFallbacks(Arc::new(vec!["Times".into()])));
        let configured_id = fonts.font_id(&font).unwrap();
        assert_ne!(original_id, configured_id);
        assert_eq!(fonts.font_id(&font).unwrap(), configured_id);
        assert!(fonts.glyph_for_char(configured_id, 'm').is_some());
        let layout = fonts.layout_line(
            "office",
            px(16.),
            &[FontRun {
                font_id: configured_id,
                len: 6,
            }],
        );
        assert_eq!(layout.len, 6);
        assert!(!layout.runs.is_empty());
    }

    #[test]
    fn test_layout_line_sets_a_lone_run_at_its_exact_size() {
        use core_foundation::attributed_string::CFMutableAttributedString;
        use core_foundation::base::{CFRange, TCFType};
        use core_foundation::string::CFString;
        use core_text::line::CTLine;
        use core_text::string_attributes::kCTFontAttributeName;

        let fonts = AppleTextSystem::new();
        let font_id = fonts.font_id(&font(".SystemUIFont")).unwrap();
        let text = "Hamburgefonstiv 0123 Wafer";
        let bom = "\u{feff}";
        let with_bom = format!("{bom}{text}");
        for size in [11., 17., 22.] {
            let exact = fonts.0.read().fonts[font_id.0]
                .font
                .native_font()
                .clone_with_font_size(size as f64);
            let mut string = CFMutableAttributedString::new();
            string.replace_str(&CFString::new(text), CFRange::init(0, 0));
            let range = CFRange::init(0, string.char_len());
            unsafe { string.set_attribute(range, kCTFontAttributeName, &exact) };
            let line = CTLine::new_with_attributed_string(string.as_concrete_TypeRef());
            let width = line.get_typographic_bounds().width as f32;

            let layout = fonts.layout_line(
                text,
                px(size),
                &[FontRun {
                    font_id,
                    len: text.len(),
                }],
            );
            assert_eq!(f32::from(layout.width), width, "{size} px");

            // replace_str drops a leading BOM, so its run must not count as the previous run.
            let layout = fonts.layout_line(
                &with_bom,
                px(size),
                &[
                    FontRun {
                        font_id,
                        len: bom.len(),
                    },
                    FontRun {
                        font_id,
                        len: text.len(),
                    },
                ],
            );
            assert_eq!(f32::from(layout.width), width, "{size} px after a BOM run");
        }
    }

    #[test]
    fn test_tab_paragraph_styles_are_cached_by_font_and_size() {
        let fonts = AppleTextSystem::new();
        let font_ids = [
            fonts.font_id(&font("Helvetica")).unwrap(),
            fonts.font_id(&font("Times")).unwrap(),
        ];
        let mut entry_count = 0;
        for font_id in font_ids {
            for font_size in [px(12.), px(24.)] {
                fonts.layout_line("abc", font_size, &[FontRun { font_id, len: 3 }]);
                entry_count += 1;
                let style = {
                    let state = fonts.0.read();
                    assert_eq!(state.tab_paragraph_styles.len(), entry_count);
                    state
                        .tab_paragraph_styles
                        .get(&(font_id, font_size))
                        .map(|style| style.0.as_CFTypeRef())
                };
                assert!(style.is_some());
                for text in ["def", "\t", "a\tb"] {
                    fonts.layout_line(
                        text,
                        font_size,
                        &[FontRun {
                            font_id,
                            len: text.len(),
                        }],
                    );
                    let state = fonts.0.read();
                    assert_eq!(state.tab_paragraph_styles.len(), entry_count);
                    assert_eq!(
                        state
                            .tab_paragraph_styles
                            .get(&(font_id, font_size))
                            .map(|style| style.0.as_CFTypeRef()),
                        style
                    );
                }
            }
        }
    }

    #[test]
    fn test_layout_line_tabs_use_four_space_intervals_at_font_size() {
        let fonts = AppleTextSystem::new();
        let font_id = fonts.font_id(&font("Helvetica")).unwrap();
        for size in [12., 24.] {
            let space = fonts.layout_line(" ", px(size), &[FontRun { font_id, len: 1 }]);
            let interval = 4. * f32::from(space.width);
            let position_after_tabs = |text: &str| {
                let layout = fonts.layout_line(
                    text,
                    px(size),
                    &[FontRun {
                        font_id,
                        len: text.len(),
                    }],
                );
                let marker_index = text.find('X').unwrap();
                let marker = layout
                    .runs
                    .iter()
                    .flat_map(|run| &run.glyphs)
                    .find(|glyph| glyph.index == marker_index)
                    .unwrap();
                f32::from(marker.position.x)
            };
            assert!((position_after_tabs("\tX") - interval).abs() < 0.01);
            assert!((position_after_tabs("\t\tX") - 2. * interval).abs() < 0.01);
            assert!((position_after_tabs(" \tX") - interval).abs() < 0.01);

            let trailing = fonts.layout_line("\t\t", px(size), &[FontRun { font_id, len: 2 }]);
            assert!((f32::from(trailing.width) - 2. * interval).abs() < 0.01);
        }
    }

    #[test]
    fn test_layout_line_tabs_use_initial_font_across_runs() {
        let fonts = AppleTextSystem::new();
        let first = fonts.font_id(&font("Helvetica")).unwrap();
        let second = fonts.font_id(&font("Times")).unwrap();
        let size = px(18.);
        let first_space = fonts.layout_line(
            " ",
            size,
            &[FontRun {
                font_id: first,
                len: 1,
            }],
        );
        let second_space = fonts.layout_line(
            " ",
            size,
            &[FontRun {
                font_id: second,
                len: 1,
            }],
        );
        assert!((f32::from(first_space.width) - f32::from(second_space.width)).abs() > 0.01);

        let text = " \t\tX";
        let layout = fonts.layout_line(
            text,
            size,
            &[
                FontRun {
                    font_id: first,
                    len: 1,
                },
                FontRun {
                    font_id: second,
                    len: text.len() - 1,
                },
            ],
        );
        let marker = layout
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .find(|glyph| glyph.index == text.find('X').unwrap())
            .unwrap();
        assert!((f32::from(marker.position.x) - 8. * f32::from(first_space.width)).abs() < 0.01);
    }

    #[test]
    fn test_layout_line_breaks_ligatures_between_runs() {
        let fonts = AppleTextSystem::new();
        fonts
            .add_fonts(vec![
                include_bytes!("../../../assets/fonts/lilex/Lilex-Regular.ttf")
                    .as_slice()
                    .into(),
            ])
            .unwrap();
        let glyphs = |text: &str, runs: &[(FontId, usize)]| -> Vec<GlyphId> {
            let runs = runs
                .iter()
                .map(|&(font_id, len)| FontRun { font_id, len })
                .collect::<Vec<_>>();
            fonts
                .layout_line(text, px(16.), &runs)
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id))
                .collect()
        };

        let lilex = fonts.font_id(&font("Lilex")).unwrap();
        let gt = glyphs(">", &[(lilex, 1)])[0];
        let joined = glyphs(">>>", &[(lilex, 3)]);
        assert_ne!(joined, vec![gt; 3], ">>> as one run");
        // Aspen fork: runs of one font are shaped as one (`faces_of_runs`), as GPUI splits a run
        // where only its colour changes.
        for runs in [
            &[(lilex, 1), (lilex, 1), (lilex, 1)][..],
            &[(lilex, 2), (lilex, 1)],
            &[(lilex, 1), (lilex, 2)],
        ] {
            assert_eq!(glyphs(">>>", runs), joined, "{runs:?}");
        }

        // Distinct font ids that resolve to the same font.
        let zed_mono = fonts.font_id(&font(".ZedMono")).unwrap();
        let mut no_fallbacks = font("Lilex");
        no_fallbacks.fallbacks = Some(FontFallbacks(Arc::new(Vec::new())));
        let no_fallbacks = fonts.font_id(&no_fallbacks).unwrap();
        for other in [zed_mono, no_fallbacks] {
            assert_ne!(lilex, other);
            assert_eq!(
                glyphs(">>>", &[(lilex, 1), (other, 1), (lilex, 1)]),
                vec![gt; 3]
            );
        }

        // Empty runs between two runs of one font. Aspen fork: which are one run.
        let times = fonts.font_id(&font("Times")).unwrap();
        let helvetica = fonts.font_id(&font("Helvetica")).unwrap();
        let system = fonts.font_id(&font(".SystemUIFont")).unwrap();
        let mut split = glyphs("f", &[(times, 1)]);
        split.extend(glyphs("i", &[(times, 1)]));
        assert_ne!(glyphs("fi", &[(times, 2)]), split, "fi as one run");
        assert_eq!(
            glyphs("fi", &[(times, 1), (helvetica, 0), (system, 0), (times, 1)]),
            glyphs("fi", &[(times, 2)])
        );

        // Runs of different fonts that both fall back to Geeza Pro for Arabic.
        assert_eq!(glyphs("لا", &[(helvetica, 4)]).len(), 1, "لا as one run");
        assert_eq!(glyphs("لا", &[(helvetica, 2), (times, 2)]).len(), 2);
    }

    #[test]
    fn test_layout_line_reuses_sized_fonts() {
        let fonts = AppleTextSystem::new();
        // Aspen fork: two fonts, as runs of one font are shaped as one.
        let font_id = fonts.font_id(&font("Helvetica")).unwrap();
        let other = fonts.font_id(&font("Times")).unwrap();
        let runs = [
            FontRun { font_id, len: 2 },
            FontRun {
                font_id: other,
                len: 3,
            },
        ];
        fonts.layout_line("fi fl", px(16.), &runs);
        let first = fonts.0.read().sized_fonts.clone();
        fonts.layout_line("fi fl", px(16.), &runs);
        let second = fonts.0.read().sized_fonts.clone();

        // The exact size and its `next_up()` neighbour for the second run.
        assert_eq!(first.len(), 2);
        for (key, font) in &first {
            // `CTFont`'s `==` is `CFEqual`, which holds for a rebuilt copy too.
            assert_eq!(
                font.as_concrete_TypeRef(),
                second[key].as_concrete_TypeRef()
            );
        }
    }

    #[test]
    fn test_layout_line_bounds_its_sized_fonts() {
        let fonts = AppleTextSystem::new();
        let font_id = fonts.font_id(&font("Helvetica")).unwrap();
        for step in 0..MAX_SIZED_FONTS + 10 {
            let size = px(10. + step as f32 / 64.);
            fonts.layout_line("a", size, &[FontRun { font_id, len: 1 }]);
        }
        assert!(fonts.0.read().sized_fonts.len() <= MAX_SIZED_FONTS);
    }

    #[test]
    fn test_layout_line_bom_char() {
        let fonts = AppleTextSystem::new();
        let font_id = fonts.font_id(&font("Helvetica")).unwrap();
        let line = "\u{feff}";
        let mut style = FontRun {
            font_id,
            len: line.len(),
        };

        let layout = fonts.layout_line(line, px(16.), &[style]);
        assert_eq!(layout.len, line.len());
        assert!(layout.runs.is_empty());

        let line = "a\u{feff}b";
        style.len = line.len();
        let layout = fonts.layout_line(line, px(16.), &[style]);
        assert_eq!(layout.len, line.len());
        assert_eq!(layout.runs.len(), 1);
        assert_eq!(layout.runs[0].glyphs.len(), 2);
        assert_eq!(layout.runs[0].glyphs[0].id, GlyphId(68u32)); // a
        // There's no glyph for \u{feff}
        assert_eq!(layout.runs[0].glyphs[1].id, GlyphId(69u32)); // b

        let line = "\u{feff}ab";
        let font_runs = &[
            FontRun {
                len: "\u{feff}".len(),
                font_id,
            },
            FontRun {
                len: "ab".len(),
                font_id,
            },
        ];
        let layout = fonts.layout_line(line, px(16.), font_runs);
        assert_eq!(layout.len, line.len());
        assert_eq!(layout.runs.len(), 1);
        assert_eq!(layout.runs[0].glyphs.len(), 2);
        // There's no glyph for \u{feff}
        assert_eq!(layout.runs[0].glyphs[0].id, GlyphId(68u32)); // a
        assert_eq!(layout.runs[0].glyphs[1].id, GlyphId(69u32)); // b
    }

    #[test]
    fn test_layout_line_zwnj_insertion() {
        let fonts = AppleTextSystem::new();
        let font_id = fonts.font_id(&font("Helvetica")).unwrap();

        let text = "hello world";
        let font_runs = &[
            FontRun { font_id, len: 5 }, // "hello"
            FontRun { font_id, len: 6 }, // " world"
        ];

        let layout = fonts.layout_line(text, px(16.), font_runs);
        assert_eq!(layout.len, text.len());

        for run in &layout.runs {
            for glyph in &run.glyphs {
                assert!(
                    glyph.index < text.len(),
                    "Glyph index {} is out of bounds for text length {}",
                    glyph.index,
                    text.len()
                );
            }
        }

        // Test with different font runs - should not insert ZWNJ
        let font_id2 = fonts.font_id(&font("Times")).unwrap_or(font_id);
        let font_runs_different = &[
            FontRun { font_id, len: 5 }, // "hello"
            // " world"
            FontRun {
                font_id: font_id2,
                len: 6,
            },
        ];

        let layout2 = fonts.layout_line(text, px(16.), font_runs_different);
        assert_eq!(layout2.len, text.len());

        for run in &layout2.runs {
            for glyph in &run.glyphs {
                assert!(
                    glyph.index < text.len(),
                    "Glyph index {} is out of bounds for text length {}",
                    glyph.index,
                    text.len()
                );
            }
        }
    }

    #[test]
    fn test_layout_line_zwnj_edge_cases() {
        let fonts = AppleTextSystem::new();
        let font_id = fonts.font_id(&font("Helvetica")).unwrap();

        let text = "hello";
        let font_runs = &[FontRun { font_id, len: 5 }];
        let layout = fonts.layout_line(text, px(16.), font_runs);
        assert_eq!(layout.len, text.len());

        let text = "abc";
        let font_runs = &[
            FontRun { font_id, len: 1 }, // "a"
            FontRun { font_id, len: 1 }, // "b"
            FontRun { font_id, len: 1 }, // "c"
        ];
        let layout = fonts.layout_line(text, px(16.), font_runs);
        assert_eq!(layout.len, text.len());

        for run in &layout.runs {
            for glyph in &run.glyphs {
                assert!(
                    glyph.index < text.len(),
                    "Glyph index {} is out of bounds for text length {}",
                    glyph.index,
                    text.len()
                );
            }
        }

        // Test with empty text
        let text = "";
        let font_runs = &[];
        let layout = fonts.layout_line(text, px(16.), font_runs);
        assert_eq!(layout.len, 0);
        assert!(layout.runs.is_empty());
    }
}
