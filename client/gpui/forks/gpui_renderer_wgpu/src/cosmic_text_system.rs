use anyhow::{Context as _, Ok, Result};
use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, Font as CosmicTextFont,
    FontFeatures as CosmicFontFeatures, FontSystem, ShapeBuffer, ShapeLine, Stretch, Style, Weight,
};
use gpui::{
    Bounds, DevicePixels, FallbackFontClass, Font, FontFallbacks, FontFeatures, FontId,
    FontMetrics, FontRun, GlyphId, GlyphMetrics, IsZero as _, LazyFont, LineLayout, MissingGlyph,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, SUBPIXEL_VARIANTS_X,
    SUBPIXEL_VARIANTS_Y, ShapedGlyph, ShapedRun, SharedString, Size, TextRenderingMode, point, px,
    size,
};

use gpui_util::collections::{FxHashMap, FxHashSet};
use itertools::Itertools;
use parking_lot::RwLock;
use smallvec::SmallVec;
use std::{
    borrow::Cow,
    ops::{Range, RangeInclusive},
    sync::Arc,
    task::Poll,
};
use swash::{
    scale::{Render, ScaleContext, Source, StrikeWith},
    zeno::{Format, Vector},
};
use unicode_segmentation::UnicodeSegmentation;

pub struct CosmicTextSystem(RwLock<CosmicTextSystemState>);

/// Aspen fork: a face as [`CosmicTextSystem::face_source`] gives it.
#[derive(Clone)]
pub struct FaceSource {
    /// The bytes of the file the face is in, a collection's whole.
    pub data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    /// The face's index in a collection; 0 in a file of one face.
    pub index: u32,
    /// The file it was read from, or `None` for a face added from memory (`add_fonts`).
    pub path: Option<std::path::PathBuf>,
    pub family: String,
    /// The weight it is drawn at: on its `wght` axis where `has_weight_axis`, else its own. Every
    /// other axis of a variable face is drawn at its default.
    pub weight: u16,
    pub has_weight_axis: bool,
    /// How many times its font size it is shaped and drawn at (`LazyFont::size_adjust`); 1 for a
    /// face that is not a lazy one.
    pub size_adjust: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    family: SharedString,
    features: FontFeatures,
    fallbacks: Option<FontFallbacks>,
}

impl FontKey {
    fn new(family: SharedString, features: FontFeatures, fallbacks: Option<FontFallbacks>) -> Self {
        Self {
            family,
            features,
            fallbacks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LoadedFontKey {
    database_id: cosmic_text::fontdb::ID,
    font: FontKey,
    /// Aspen fork: `LoadedFont::weight`, since a variable face is loaded once per weight drawn.
    weight: Weight,
}

struct CosmicTextSystemState {
    font_system: FontSystem,
    scratch: ShapeBuffer,
    swash_scale_context: ScaleContext,
    pending_glyph_images: FxHashMap<RenderGlyphParams, swash::scale::image::Image>,
    /// Contains all already loaded fonts, including all faces. Indexed by `FontId`.
    loaded_fonts: Vec<LoadedFont>,
    loaded_font_ids_by_key: FxHashMap<LoadedFontKey, FontId>,
    /// Caches the `FontId`s associated with a specific family to avoid iterating the font database
    /// for every font face in a family.
    font_ids_by_family_cache: FxHashMap<FontKey, SmallVec<[FontId; 4]>>,
    /// Aspen fork: the faces each family gives as a member of a user fallback chain, kept apart
    /// from `font_ids_by_family_cache` because a chain admits faces a primary font may not have
    /// (see `FaceRole`).
    fallback_ids_by_family_cache: FxHashMap<FontKey, SmallVec<[FontId; 4]>>,
    system_font_fallback: String,
    // Aspen fork: whether a family no face has is drawn in `system_font_fallback` (see
    // `new_with_font_dirs`) rather than reported missing.
    missing_families_use_system_font: bool,
    missing_glyph_sink: Option<Arc<dyn MissingGlyphSink>>,
    /// Aspen fork: faces read once text needs them (`add_lazy_fonts`).
    lazy: LazyFonts,
}

/// Aspen fork: the faces a text system reads once text needs them, as a browser fetches an
/// `@font-face` source only once the page holds a character in its `unicode-range`.
#[derive(Default)]
struct LazyFonts {
    faces: Vec<LazyFace>,
    /// Each family's members, in the order given, which is the order a chain tries them in.
    by_family: FxHashMap<SharedString, Vec<usize>>,
    /// For each character asked about, the members whose ranges hold it.
    by_char: FxHashMap<char, SmallVec<[usize; 2]>>,
    /// The member each face read into the font database was read from.
    by_id: FxHashMap<cosmic_text::fontdb::ID, usize>,
}

struct LazyFace {
    font: LazyFont,
    /// `font.ranges`, shared with each font loaded from the face.
    ranges: Arc<[RangeInclusive<u32>]>,
    read: LazyRead,
}

enum LazyRead {
    Unread,
    /// Asked for, its bytes on their way; asked again each time text needs it.
    Waiting,
    /// Read into the font database as these faces.
    Read(SmallVec<[cosmic_text::fontdb::ID; 1]>),
    /// Its bytes could not be read, or were no font; logged once and not asked again.
    Failed,
}

impl LazyFonts {
    fn add(&mut self, fonts: Vec<LazyFont>) {
        for font in fonts {
            self.by_family
                .entry(font.family.clone())
                .or_default()
                .push(self.faces.len());
            self.faces.push(LazyFace {
                ranges: Arc::from(font.ranges.as_slice()),
                font,
                read: LazyRead::Unread,
            });
        }
        self.by_char.clear();
    }

    fn is_lazy(&self, family: &str) -> bool {
        self.by_family.contains_key(family)
    }

    /// The faces whose ranges hold `character`, of every family.
    fn holding(&mut self, character: char) -> SmallVec<[usize; 2]> {
        let faces = &self.faces;
        self.by_char
            .entry(character)
            .or_insert_with(|| {
                let code = character as u32;
                faces
                    .iter()
                    .enumerate()
                    .filter(|(_, face)| face.font.ranges.iter().any(|range| range.contains(&code)))
                    .map(|(ix, _)| ix)
                    .collect()
            })
            .clone()
    }

    /// The member read as `id`, where it is one.
    fn member(&self, id: cosmic_text::fontdb::ID) -> Option<&LazyFace> {
        self.by_id.get(&id).map(|&ix| &self.faces[ix])
    }

    /// The size adjustment of the member read as `id`, 1 for any other face.
    fn size_adjust(&self, id: cosmic_text::fontdb::ID) -> f32 {
        self.member(id).map_or(1., |face| face.font.size_adjust)
    }

    /// The characters the member read as `id` draws, `None` for any other face, which draws
    /// every character it has.
    fn ranges(&self, id: cosmic_text::fontdb::ID) -> Option<Arc<[RangeInclusive<u32>]>> {
        self.member(id).map(|face| Arc::clone(&face.ranges))
    }
}

struct LoadedFont {
    font: Arc<CosmicTextFont>,
    features: CosmicFontFeatures,
    has_color_glyphs: bool,
    /// resolved at load time so `layout_line` shares one chain across faces.
    /// `Arc` keeps clone cheap on the per-run hot path.
    user_fallback_chain: Arc<[(FontId, SharedString)]>,
    /// Aspen fork: what `user_fallback_chain` is resolved from, so it is resolved again when a
    /// lazy face is read (`rebuild_chains`).
    chain_of: Option<(FontFallbacks, FontFeatures)>,
    /// Aspen fork: how much larger than its font size the face is drawn (`LazyFont::size_adjust`).
    size_adjust: f32,
    /// Aspen fork: the characters a lazy face is drawn for (`LazyFont::ranges`), as CSS's
    /// `unicode-range` limits a face to them whatever else it has; `None` for any other face.
    ranges: Option<Arc<[RangeInclusive<u32>]>>,
    /// Aspen fork: the weight the face is shaped and drawn at, a weight on its weight axis or the
    /// face's own weight.
    weight: Weight,
    weight_axis: Option<WeightAxis>,
    /// Aspen fork: the variation coordinates that draw `weight`, empty for a face without a weight
    /// axis. Metrics and rasterizing read the face through these, as shaping reads it at `weight`.
    coords: Vec<swash::NormalizedCoord>,
}

impl LoadedFont {
    /// Aspen fork: the weight this font's face is drawn at when `requested` is asked of it.
    fn weight_for(&self, requested: Weight) -> Weight {
        drawn_weight(self.weight_axis, self.weight, requested)
    }
}

/// Aspen fork: the weight axis of a variable font.
const WGHT: swash::Tag = swash::Tag::from_be_bytes(*b"wght");

/// Aspen fork: the range of a variable face's weight axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WeightAxis {
    min: u16,
    max: u16,
}

impl WeightAxis {
    /// The face's weight axis, `None` for a face without one. An axis whose minimum is above its
    /// maximum is treated as none, so a malformed font cannot panic in `clamp`.
    fn of(db: &cosmic_text::fontdb::Database, id: cosmic_text::fontdb::ID) -> Option<Self> {
        db.with_face_data(id, |data, index| {
            let font = swash::FontRef::from_index(data, index as usize)?;
            let axis = font.variations().find(|axis| axis.tag() == WGHT)?;
            let (min, max) = (axis.min_value().round(), axis.max_value().round());
            (min <= max).then_some(Self {
                min: min as u16,
                max: max as u16,
            })
        })
        .flatten()
    }

    fn clamp(self, weight: Weight) -> Weight {
        Weight(weight.0.clamp(self.min, self.max))
    }
}

/// Aspen fork: the weight a face is drawn at when `requested` is asked of it.
fn drawn_weight(weight_axis: Option<WeightAxis>, face_weight: Weight, requested: Weight) -> Weight {
    weight_axis.map_or(face_weight, |axis| axis.clamp(requested))
}

/// Aspen fork: the variation coordinates that draw `font` at `weight`, through its `avar` as
/// cosmic-text's shaper reads them.
fn coords_of(
    font: &CosmicTextFont,
    weight: Weight,
    weight_axis: Option<WeightAxis>,
) -> Vec<swash::NormalizedCoord> {
    if weight_axis.is_none() {
        return Vec::new();
    }
    font.as_swash()
        .variations()
        .normalized_coords([(WGHT, weight.0 as f32)])
        .collect()
}

struct FontMatchProperties {
    primary_family_name: SharedString,
    stretch: Stretch,
    style: Style,
    weight: Weight,
    features: CosmicFontFeatures,
    fallback_chain: Arc<[(FontId, SharedString)]>,
}

impl FontMatchProperties {
    fn attributes<'a>(&'a self, font_id: FontId, family_name: &'a str) -> Attrs<'a> {
        Attrs::new()
            .metadata(font_id.0)
            .family(Family::Name(family_name))
            .stretch(self.stretch)
            .style(self.style)
            .weight(self.weight)
            .font_features(self.features.clone())
    }
}

impl CosmicTextSystem {
    /// Returns the selected face's weight and style, which may differ from the request.
    ///
    /// Aspen fork: the weight is the one the face is drawn at, which for a variable face is the
    /// request clamped to its weight axis.
    pub fn font_weight_and_style(
        &self,
        font_id: FontId,
    ) -> Result<(gpui::FontWeight, gpui::FontStyle)> {
        let state = self.0.read();
        let font = state
            .loaded_fonts
            .get(font_id.0)
            .context("invalid font ID")?;
        let face = state
            .font_system
            .db()
            .face(font.font.id())
            .context("font face not found")?;
        let style = match face.style {
            cosmic_text::Style::Normal => gpui::FontStyle::Normal,
            cosmic_text::Style::Italic => gpui::FontStyle::Italic,
            cosmic_text::Style::Oblique => gpui::FontStyle::Oblique,
        };
        Ok((gpui::FontWeight(font.weight.0 as f32), style))
    }

    /// Aspen fork: the face `font_id` draws from, for checks that shape or measure the same face
    /// apart from cosmic-text (the GPUI client's text checks hold this text system's shaping to
    /// HarfBuzz's), and for a platform's rasterizer to draw the glyphs this text system shaped
    /// from the same face at the same instance (`gpui_platform_apple`'s Core Text). `None` for an
    /// id this text system did not make.
    pub fn face_source(&self, font_id: FontId) -> Option<FaceSource> {
        let state = self.0.read();
        let loaded = state.loaded_fonts.get(font_id.0)?;
        let face = state.font_system.db().face(loaded.font.id())?;
        // cosmic-text loads a face only once its file is mapped, so it is never a bare `File`.
        let (data, path) = match &face.source {
            cosmic_text::fontdb::Source::Binary(data) => (Arc::clone(data), None),
            cosmic_text::fontdb::Source::SharedFile(path, data) => {
                (Arc::clone(data), Some(path.clone()))
            }
            cosmic_text::fontdb::Source::File(_) => return None,
        };
        Some(FaceSource {
            data,
            index: face.index,
            path,
            // Aspen fork: a lazy face by its family's name, not its slice's own.
            family: match state.lazy.member(face.id) {
                Some(member) => member.font.family.to_string(),
                None => face.families.first()?.0.clone(),
            },
            weight: loaded.weight.0,
            has_weight_axis: loaded.weight_axis.is_some(),
            size_adjust: loaded.size_adjust,
        })
    }

    /// Aspen fork: whether a lazy face whose ranges hold `character` is on its way
    /// ([`gpui::LazyFont::load`]), so that what no face read yet draws is not missing.
    pub fn is_waiting_for(&self, character: char) -> bool {
        let mut state = self.0.write();
        let lazy = &mut state.lazy;
        lazy.holding(character)
            .iter()
            .any(|&ix| matches!(lazy.faces[ix].read, LazyRead::Waiting))
    }

    /// Builds reports for unresolved source indices after an outer text system
    /// has applied its own fallback.
    pub fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        self.0
            .read()
            .missing_glyphs(text, font_runs, missing_text_indices)
    }

    pub fn new(system_font_fallback: &str) -> Self {
        let font_system = lays_out_unwrapped(FontSystem::new());

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: FxHashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: FxHashMap::default(),
            font_ids_by_family_cache: FxHashMap::default(),
            fallback_ids_by_family_cache: FxHashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_families_use_system_font: false, // Aspen fork
            missing_glyph_sink: None,
            lazy: LazyFonts::default(), // Aspen fork
        }))
    }

    pub fn new_without_system_fonts(system_font_fallback: &str) -> Self {
        let font_system = lays_out_unwrapped(FontSystem::new_with_locale_and_db(
            "en-US".to_string(),
            cosmic_text::fontdb::Database::new(),
        ));

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: FxHashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: FxHashMap::default(),
            font_ids_by_family_cache: FxHashMap::default(),
            fallback_ids_by_family_cache: FxHashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_families_use_system_font: false, // Aspen fork
            missing_glyph_sink: None,
            lazy: LazyFonts::default(), // Aspen fork
        }))
    }

    // Aspen fork: a text system over the fonts in `dirs`, for a platform whose fonts fontdb does
    // not find itself (Android keeps them in `/system/fonts`, which `load_system_fonts` skips
    // there). fontdb maps the files rather than reading them, so the system's CJK and emoji faces
    // cost no memory until a glyph is drawn from them. `locale` (a BCP 47 tag) is the one
    // cosmic-text's fallback chooses among a script's faces by, as Han characters are drawn
    // differently in Japanese, Korean, and the Chinese scripts. A family none of those fonts has is
    // drawn in `system_font_fallback`, as Android draws a family it lacks in its default face:
    // none of the families GPUI falls back on when one is missing is on Android, and GPUI panics
    // when nothing in its fallback stack resolves.
    pub fn new_with_font_dirs<P: AsRef<std::path::Path>>(
        system_font_fallback: &str,
        locale: String,
        dirs: &[P],
    ) -> Self {
        let mut db = cosmic_text::fontdb::Database::new();
        for dir in dirs {
            db.load_fonts_dir(dir);
        }
        Self(RwLock::new(CosmicTextSystemState {
            font_system: lays_out_unwrapped(FontSystem::new_with_locale_and_db(locale, db)),
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: FxHashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: FxHashMap::default(),
            font_ids_by_family_cache: FxHashMap::default(),
            fallback_ids_by_family_cache: FxHashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_families_use_system_font: true,
            missing_glyph_sink: None,
            lazy: LazyFonts::default(), // Aspen fork
        }))
    }
}

/// Aspen fork: `font_system` set to shape for GPUI, which wraps lines itself: each run of one
/// direction shaped whole, and each grapheme drawn from a face that has all of it
/// (`FontSystem::set_lays_out_unwrapped`, in Aspen's fork of cosmic-text).
fn lays_out_unwrapped(mut font_system: FontSystem) -> FontSystem {
    font_system.set_lays_out_unwrapped(true);
    font_system
}

impl PlatformTextSystem for CosmicTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.write().add_fonts(fonts)
    }

    // Aspen fork.
    fn add_fonts_as(&self, family: &str, fonts: Vec<Vec<u8>>) -> usize {
        self.0.write().add_fonts_as(family, fonts)
    }

    // Aspen fork.
    fn add_lazy_fonts(&self, fonts: Vec<LazyFont>) -> bool {
        let mut state = self.0.write();
        state.lazy.add(fonts);
        state.rebuild_chains();
        true
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.0.write().missing_glyph_sink = sink;
    }

    fn all_font_names(&self) -> Vec<String> {
        let state = self.0.read();
        let mut result = state
            .font_system
            .db()
            .faces()
            // Aspen fork: lazy faces are fallbacks, not fonts to choose.
            .filter(|face| state.lazy.member(face.id).is_none())
            .filter_map(|face| face.families.first().map(|family| family.0.clone()))
            .collect_vec();
        result.sort_unstable();
        result.dedup();
        result
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let mut state = self.0.write();
        let key = FontKey::new(
            font.family.clone(),
            font.features.clone(),
            font.fallbacks.clone(),
        );
        let candidates = if let Some(font_ids) = state.font_ids_by_family_cache.get(&key) {
            font_ids.as_slice()
        } else {
            let font_ids = state.load_family(
                &font.family,
                &font.features,
                font.fallbacks.as_ref(),
                FaceRole::Primary,
            )?;
            state.font_ids_by_family_cache.insert(key.clone(), font_ids);
            state.font_ids_by_family_cache[&key].as_ref()
        };

        let ix = find_best_match(font, candidates, &state)?;
        let face_id = candidates[ix];

        // Aspen fork: a variable face is drawn at the requested weight, not only its default.
        state.instance_for_weight(face_id, key, font.weight)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.0.write().prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        let state = self.0.read();
        let loaded = state.loaded_font(font_id);
        // Aspen fork: read at the weight drawn.
        let metrics = loaded.font.as_swash().metrics(&loaded.coords);

        FontMetrics {
            units_per_em: metrics.units_per_em as u32,
            ascent: metrics.ascent,
            descent: -metrics.descent,
            line_gap: metrics.leading,
            underline_position: metrics.underline_offset,
            underline_thickness: metrics.stroke_size,
            cap_height: metrics.cap_height,
            x_height: metrics.x_height,
            bounding_box: Bounds {
                origin: point(0.0, 0.0),
                size: size(metrics.max_width, metrics.ascent + metrics.descent),
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        let lock = self.0.read();
        let loaded = lock.loaded_font(font_id);
        // Aspen fork: read at the weight drawn.
        let glyph_metrics = loaded.font.as_swash().glyph_metrics(&loaded.coords);
        let glyph_id = glyph_id.0 as u16;
        Ok(Bounds {
            origin: point(0.0, 0.0),
            size: size(
                glyph_metrics.advance_width(glyph_id),
                glyph_metrics.advance_height(glyph_id),
            ),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.write().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.write().rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.write().layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        TextRenderingMode::Subpixel
    }
}

impl CosmicTextSystemState {
    fn loaded_font(&self, font_id: FontId) -> &LoadedFont {
        &self.loaded_fonts[font_id.0]
    }

    fn font_match_properties(&self, font_id: FontId) -> Option<FontMatchProperties> {
        let loaded_font = self.loaded_font(font_id);
        let Some(face) = self.font_system.db().face(loaded_font.font.id()) else {
            log::warn!("font face not found in database for font_id {:?}", font_id);
            return None;
        };
        let Some(first_family) = face.families.first() else {
            log::warn!("font face has no family names for font_id {:?}", font_id);
            return None;
        };

        Some(FontMatchProperties {
            primary_family_name: first_family.0.clone().into(),
            stretch: face.stretch,
            style: face.style,
            // Aspen fork: shape at the weight drawn.
            weight: loaded_font.weight,
            features: loaded_font.features.clone(),
            fallback_chain: Arc::clone(&loaded_font.user_fallback_chain),
        })
    }

    fn prewarm_fonts(&mut self, font_ids: &[FontId]) {
        for &font_id in font_ids {
            let Some(properties) = self.font_match_properties(font_id) else {
                continue;
            };
            let primary_attributes =
                properties.attributes(font_id, &properties.primary_family_name);
            self.font_system.get_font_matches(&primary_attributes);

            for (fallback_id, fallback_name) in &*properties.fallback_chain {
                let fallback_attributes = properties.attributes(*fallback_id, fallback_name);
                self.font_system.get_font_matches(&fallback_attributes);
            }
        }
    }

    #[profiling::function]
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.font_ids_by_family_cache.clear();
        self.fallback_ids_by_family_cache.clear();
        let db = self.font_system.db_mut();
        let mut families = FxHashSet::default();
        for bytes in fonts {
            for id in db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes))) {
                if let Some(face) = db.face(id) {
                    families.extend(face.families.iter().map(|family| family.0.clone()));
                }
            }
        }
        // Aspen fork: a family added hides the system's faces of the same name, as an
        // `@font-face` rule hides a browser's, so text in it is drawn in the release given here
        // rather than in whatever release of the family the system has installed, which may lack
        // what this one draws.
        let shadowed: Vec<_> = db
            .faces()
            .filter(|face| !matches!(face.source, cosmic_text::fontdb::Source::Binary(_)))
            .filter(|face| face.families.iter().any(|family| families.contains(&family.0)))
            .map(|face| face.id)
            .collect();
        for id in shadowed {
            db.remove_face(id);
        }
        Ok(())
    }

    /// Aspen fork: see `PlatformTextSystem::add_fonts_as`. Each face is read into the database and
    /// named again, as `read_lazy_face` names a slice, then left out of cosmic-text's fallback.
    fn add_fonts_as(&mut self, family: &str, fonts: Vec<Vec<u8>>) -> usize {
        self.font_ids_by_family_cache.clear();
        self.fallback_ids_by_family_cache.clear();
        let mut added = Vec::new();
        let db = self.font_system.db_mut();
        for bytes in fonts {
            for id in db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes))) {
                let Some(mut info) = db.face(id).cloned() else {
                    continue;
                };
                db.remove_face(id);
                info.families = vec![(
                    family.to_owned(),
                    cosmic_text::fontdb::Language::English_UnitedStates,
                )];
                added.push(db.push_face_info(info));
            }
        }
        for &id in &added {
            self.font_system.exclude_from_fallback(id);
        }
        // A chain may name the family, which it passed over while no face had it.
        self.rebuild_chains();
        added.len()
    }

    #[profiling::function]
    fn load_family(
        &mut self,
        name: &str,
        features: &FontFeatures,
        fallbacks: Option<&FontFallbacks>,
        role: FaceRole,
    ) -> Result<SmallVec<[FontId; 4]>> {
        let loaded_font_key = FontKey::new(
            SharedString::from(name.to_owned()),
            features.clone(),
            fallbacks.cloned(),
        );

        let user_fallback_chain = self.fallback_chain(fallbacks, features)?;
        let chain_of = fallbacks.map(|fallbacks| (fallbacks.clone(), features.clone()));

        let name = gpui::font_name_with_fallbacks(name, &self.system_font_fallback);
        // Aspen fork: see `missing_families_use_system_font`.
        let name = if self.missing_families_use_system_font
            && !self
                .font_system
                .db()
                .faces()
                .any(|face| face.families.iter().any(|family| *name == family.0))
        {
            self.system_font_fallback.as_str()
        } else {
            name
        };

        let families = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|family| *name == family.0))
            .map(|face| (face.id, face.post_script_name.clone(), face.weight))
            .collect::<SmallVec<[_; 4]>>();

        let cosmic_features = cosmic_font_features(features)?;

        let mut loaded_font_ids = SmallVec::new();
        for (database_id, postscript_name, face_weight) in families {
            // Aspen fork: each face is first loaded at its own weight; `instance_for_weight` loads
            // a variable face at the others.
            let weight_axis = WeightAxis::of(self.font_system.db(), database_id);
            let weight = drawn_weight(weight_axis, face_weight, face_weight);
            let key = LoadedFontKey {
                database_id,
                font: loaded_font_key.clone(),
                weight,
            };
            if let Some(&font_id) = self.loaded_font_ids_by_key.get(&key) {
                // Aspen fork: a face a chain loaded is still refused as a primary font.
                if !role.admits(&self.loaded_fonts[font_id.0].font, &postscript_name) {
                    continue;
                }
                self.loaded_fonts[font_id.0].user_fallback_chain = Arc::clone(&user_fallback_chain);
                self.loaded_fonts[font_id.0].chain_of = chain_of.clone();
                loaded_font_ids.push(font_id);
                continue;
            }

            let font = self
                .font_system
                // Aspen fork: at `weight`, which shaping asks for, not `Weight::NORMAL`.
                .get_font(database_id, weight)
                .context("Could not load font")?;

            if !role.admits(&font, &postscript_name) {
                continue;
            }

            let font_id = FontId(self.loaded_fonts.len());
            loaded_font_ids.push(font_id);
            let coords = coords_of(&font, weight, weight_axis);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: cosmic_features.clone(),
                has_color_glyphs: has_color_glyphs(self.font_system.db(), database_id),
                user_fallback_chain: Arc::clone(&user_fallback_chain),
                chain_of: chain_of.clone(),
                size_adjust: self.lazy.size_adjust(database_id),
                ranges: self.lazy.ranges(database_id),
                weight,
                weight_axis,
                coords,
            });
            self.loaded_font_ids_by_key.insert(key, font_id);
        }

        Ok(loaded_font_ids)
    }

    /// Aspen fork: the faces a run falls back to, resolved apart from `load_family` so that
    /// `rebuild_chains` can resolve them again: each family's first face, or every face read of a
    /// family given as lazy faces, one per slice. A fallback family is resolved with no fallbacks
    /// of its own, so it cannot pull in another chain, and a family no face has is passed over, so
    /// a typo in settings still lets the primary family load.
    fn fallback_chain(
        &mut self,
        fallbacks: Option<&FontFallbacks>,
        features: &FontFeatures,
    ) -> Result<Arc<[(FontId, SharedString)]>> {
        let Some(fallbacks) = fallbacks else {
            return Ok(Arc::from(Vec::new()));
        };
        let mut chain: Vec<(FontId, SharedString)> = Vec::new();
        for fallback_name in fallbacks.fallback_list() {
            let fb_key = FontKey::new(
                SharedString::from(fallback_name.clone()),
                features.clone(),
                None,
            );
            let fb_ids = if let Some(cached) = self.fallback_ids_by_family_cache.get(&fb_key) {
                cached.clone()
            } else {
                let loaded = self.load_family(fallback_name, features, None, FaceRole::Fallback)?;
                self.fallback_ids_by_family_cache
                    .insert(fb_key, loaded.clone());
                loaded
            };
            // Aspen fork: a lazy family's every slice read, since each covers other characters,
            // the last given first, as CSS tries the last `@font-face` rule of a family first
            // where several rules' ranges hold a character.
            let members: SmallVec<[FontId; 4]> = if self.lazy.is_lazy(fallback_name) {
                let mut members = fb_ids;
                members.sort_by_key(|id| {
                    std::cmp::Reverse(
                        self.lazy
                            .by_id
                            .get(&self.loaded_fonts[id.0].font.id())
                            .copied(),
                    )
                });
                members
            } else {
                fb_ids.iter().copied().take(1).collect()
            };
            for fb_id in members {
                let db_id = self.loaded_fonts[fb_id.0].font.id();
                if let Some(face) = self.font_system.db().face(db_id)
                    && let Some(family) = face.families.first()
                {
                    chain.push((fb_id, SharedString::from(family.0.clone())));
                }
            }
        }
        Ok(Arc::from(chain))
    }

    /// Aspen fork: resolves every font's fallback chain again, after a lazy face is read or added
    /// changes the faces its families have.
    fn rebuild_chains(&mut self) {
        self.fallback_ids_by_family_cache.clear();
        let mut chains: FxHashMap<(FontFallbacks, FontFeatures), Arc<[(FontId, SharedString)]>> =
            FxHashMap::default();
        for ix in 0..self.loaded_fonts.len() {
            let Some(key) = self.loaded_fonts[ix].chain_of.clone() else {
                continue;
            };
            let chain = match chains.get(&key) {
                Some(chain) => Arc::clone(chain),
                None => match self.fallback_chain(Some(&key.0), &key.1) {
                    Result::Ok(chain) => {
                        chains.insert(key, Arc::clone(&chain));
                        chain
                    }
                    Err(error) => {
                        log::error!("could not resolve a fallback chain again: {error:#}");
                        continue;
                    }
                },
            };
            self.loaded_fonts[ix].user_fallback_chain = chain;
        }
    }

    /// Aspen fork: reads the lazy faces `text` needs in `font_runs`' chains, and says whether any
    /// was read. A grapheme the run's own face draws needs none. Each character of any other is
    /// looked for along the chain, as a browser walks `font-family`: up to the first family with
    /// a face that has it, reading the unread members of each lazy family on the way whose ranges
    /// hold it. A family whose members, read so, lack it after all is passed, as a browser passes
    /// a slice whose `unicode-range` holds a character its `cmap` lacks.
    fn read_lazy_faces(&mut self, text: &str, font_runs: &[FontRun]) -> bool {
        if self.lazy.faces.is_empty() {
            return false;
        }
        let mut read_any = false;
        let mut offset = 0;
        for run in font_runs {
            let range = offset..(offset + run.len).min(text.len());
            offset += run.len;
            let Some((fallbacks, _)) = self.loaded_fonts[run.font_id.0].chain_of.clone() else {
                continue;
            };
            let families = fallbacks.fallback_list();
            if !families.iter().any(|family| self.lazy.is_lazy(family)) {
                continue;
            }
            let italic = self
                .font_system
                .db()
                .face(self.loaded_fonts[run.font_id.0].font.id())
                .is_some_and(|face| face.style != Style::Normal);
            let Some(run_text) = text.get(range) else {
                continue;
            };
            for grapheme in run_text.graphemes(true) {
                if grapheme.len() == 1 && grapheme.is_ascii() {
                    continue;
                }
                let primary = run.font_id;
                let loaded_fonts = &self.loaded_fonts;
                if cosmic_text::face_draws(
                    grapheme,
                    |ch| charmap_covers(loaded_fonts, primary, ch),
                    loaded_fonts[primary.0].has_color_glyphs,
                ) {
                    continue;
                }
                for character in grapheme.chars() {
                    let holding = self.lazy.holding(character);
                    for family in families {
                        if self.family_has(
                            primary,
                            family,
                            character,
                            &holding,
                            italic,
                            &mut read_any,
                        ) {
                            break;
                        }
                    }
                }
            }
        }
        read_any
    }

    /// Aspen fork: whether `family` has a face with `character`, reading the members of a lazy
    /// family among `holding` (the lazy faces whose ranges hold it) of the run's slant, or upright
    /// where it has none of that slant, until one has it. Sets `read_any` where it reads one.
    fn family_has(
        &mut self,
        primary: FontId,
        family: &str,
        character: char,
        holding: &[usize],
        italic: bool,
        read_any: &mut bool,
    ) -> bool {
        if !self.lazy.is_lazy(family) {
            let loaded_fonts = &self.loaded_fonts;
            return loaded_fonts[primary.0]
                .user_fallback_chain
                .iter()
                .any(|(id, name)| {
                    **name == *family && charmap_covers(loaded_fonts, *id, character)
                });
        }
        // The last given first, as CSS tries a family's `@font-face` rules.
        let members: SmallVec<[usize; 2]> = holding
            .iter()
            .rev()
            .copied()
            .filter(|&ix| *self.lazy.faces[ix].font.family == *family)
            .collect();
        let has_slant = members
            .iter()
            .any(|&ix| self.lazy.faces[ix].font.italic == italic);
        for ix in members {
            if has_slant && self.lazy.faces[ix].font.italic != italic {
                continue;
            }
            if matches!(
                self.lazy.faces[ix].read,
                LazyRead::Unread | LazyRead::Waiting
            ) {
                if !self.read_lazy_face(ix) {
                    // As a browser waits for a family's face without fetching the families after it.
                    return true;
                }
                *read_any = true;
            }
            if let LazyRead::Read(ids) = &self.lazy.faces[ix].read
                && ids.clone().into_iter().any(|id| {
                    self.font_system
                        .get_font(id, Weight::NORMAL)
                        .is_some_and(|font| font.as_swash().charmap().map(character) != 0)
                })
            {
                return true;
            }
        }
        false
    }

    /// Aspen fork: reads lazy face `ix` into the font database under its family's name alone.
    /// Answers `false` where its bytes are still on their way.
    fn read_lazy_face(&mut self, ix: usize) -> bool {
        let font = self.lazy.faces[ix].font.clone();
        let bytes = match (font.load)() {
            Poll::Ready(Result::Ok(bytes)) => bytes,
            Poll::Ready(Err(error)) => {
                log::error!("could not read a face of {}: {error:#}", font.family);
                self.lazy.faces[ix].read = LazyRead::Failed;
                return true;
            }
            Poll::Pending => {
                self.lazy.faces[ix].read = LazyRead::Waiting;
                return false;
            }
        };
        let db = self.font_system.db_mut();
        let mut ids = SmallVec::new();
        for id in db.load_font_source(cosmic_text::fontdb::Source::Binary(bytes)) {
            let Some(mut info) = db.face(id).cloned() else {
                continue;
            };
            db.remove_face(id);
            // Named first by a name of its own, which a chain names it by so that shaping draws
            // from this slice and no other, and then by its family's, which finds every slice.
            info.families = [format!("{} #{ix}", font.family), font.family.to_string()]
                .into_iter()
                .map(|name| (name, cosmic_text::fontdb::Language::English_UnitedStates))
                .collect();
            let read = db.push_face_info(info);
            self.lazy.by_id.insert(read, ix);
            ids.push(read);
        }
        // Drawn only where a chain names its family, never by cosmic-text's own fallback, which
        // would draw from it what its ranges leave out.
        for &id in &ids {
            self.font_system.exclude_from_fallback(id);
        }
        self.lazy.faces[ix].read = if ids.is_empty() {
            log::error!("a face of {} is not a font", font.family);
            LazyRead::Failed
        } else {
            LazyRead::Read(ids)
        };
        true
    }

    /// Aspen fork: `font_id`'s face drawn at `requested` where its weight axis allows, loaded once
    /// per weight. `find_best_match` chooses among faces, each loaded at its own weight, so any
    /// other weight of a variable face needs a font of its own. A face without a weight axis is
    /// returned as it is.
    fn instance_for_weight(
        &mut self,
        font_id: FontId,
        font_key: FontKey,
        requested: gpui::FontWeight,
    ) -> Result<FontId> {
        // OpenType's weights run from 1 to 1000.
        let requested = Weight(requested.0.round().clamp(1., 1000.) as u16);
        let loaded = self.loaded_font(font_id);
        let weight = loaded.weight_for(requested);
        if weight == loaded.weight {
            return Ok(font_id);
        }
        let database_id = loaded.font.id();
        let key = LoadedFontKey {
            database_id,
            font: font_key,
            weight,
        };
        if let Some(&instance_id) = self.loaded_font_ids_by_key.get(&key) {
            // `load_family` resolves the chain afresh after `add_fonts`; the instance follows it.
            self.loaded_fonts[instance_id.0].user_fallback_chain =
                Arc::clone(&self.loaded_fonts[font_id.0].user_fallback_chain);
            self.loaded_fonts[instance_id.0].chain_of =
                self.loaded_fonts[font_id.0].chain_of.clone();
            return Ok(instance_id);
        }

        let features = loaded.features.clone();
        let has_color_glyphs = loaded.has_color_glyphs;
        let user_fallback_chain = Arc::clone(&loaded.user_fallback_chain);
        let chain_of = loaded.chain_of.clone();
        let size_adjust = loaded.size_adjust;
        let ranges = loaded.ranges.clone();
        let weight_axis = loaded.weight_axis;
        let font = self
            .font_system
            .get_font(database_id, weight)
            .context("could not load font at the requested weight")?;
        let coords = coords_of(&font, weight, weight_axis);
        let instance_id = FontId(self.loaded_fonts.len());
        self.loaded_fonts.push(LoadedFont {
            font,
            features,
            has_color_glyphs,
            user_fallback_chain,
            chain_of,
            size_adjust,
            ranges,
            weight,
            weight_axis,
            coords,
        });
        self.loaded_font_ids_by_key.insert(key, instance_id);
        Ok(instance_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        let loaded = self.loaded_font(font_id);
        // Aspen fork: read at the weight drawn.
        let glyph_metrics = loaded.font.as_swash().glyph_metrics(&loaded.coords);
        Ok(Size {
            width: glyph_metrics.advance_width(glyph_id.0 as u16),
            height: glyph_metrics.advance_height(glyph_id.0 as u16),
        })
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let glyph_id = self.loaded_font(font_id).font.as_swash().charmap().map(ch);
        if glyph_id == 0 {
            None
        } else {
            Some(GlyphId(glyph_id.into()))
        }
    }

    fn raster_bounds(&mut self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let Some(image) = self.render_glyph_image(params)? else {
            return Ok(Bounds::default());
        };
        let bounds = Bounds {
            origin: point(image.placement.left.into(), (-image.placement.top).into()),
            size: size(image.placement.width.into(), image.placement.height.into()),
        };
        if !bounds.is_zero() {
            self.pending_glyph_images.insert(params.clone(), image);
        }
        Ok(bounds)
    }

    #[profiling::function]
    fn rasterize_glyph(
        &mut self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        }

        let mut image = match self.pending_glyph_images.remove(params) {
            Some(image) => image,
            None => self
                .render_glyph_image(params)?
                .context("no glyph image for nonempty raster bounds")?,
        };
        let bitmap_size = glyph_bounds.size;
        match image.content {
            swash::scale::image::Content::Color | swash::scale::image::Content::SubpixelMask => {
                // Convert from RGBA to BGRA.
                for pixel in image.data.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                Ok((bitmap_size, image.data))
            }
            swash::scale::image::Content::Mask => {
                if params.subpixel_rendering {
                    // We must always return RGBA data when subpixel rendering is requested.
                    let expanded = image.data.iter().flat_map(|&a| [a, a, a, a]).collect();
                    Ok((bitmap_size, expanded))
                } else {
                    Ok((bitmap_size, image.data))
                }
            }
        }
    }

    fn render_glyph_image(
        &mut self,
        params: &RenderGlyphParams,
    ) -> Result<Option<swash::scale::image::Image>> {
        let loaded_font = &self.loaded_fonts[params.font_id.0];
        let font_ref = loaded_font.font.as_swash();
        // Aspen fork: drawn at the size it was shaped at (`LazyFont::size_adjust`).
        let pixel_size = f32::from(params.font_size) * loaded_font.size_adjust;

        let subpixel_offset = Vector::new(
            params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
            params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
        );

        // Aspen fork: a COLRv1 glyph is painted by `colr`, since swash draws it blank; every other
        // glyph, a COLRv0 or bitmap one among them, is drawn by swash below.
        if params.is_emoji {
            let face_index = self
                .font_system
                .db()
                .face(loaded_font.font.id())
                .map_or(0, |face| face.index);
            if let Some(image) = crate::colr::render(
                font_ref.data,
                face_index,
                &loaded_font.coords,
                params.glyph_id.0.try_into()?,
                pixel_size * params.scale_factor,
                (subpixel_offset.x, subpixel_offset.y),
            ) {
                return Ok(Some(image));
            }
        }

        let mut scaler = self
            .swash_scale_context
            .builder(font_ref)
            .size(pixel_size * params.scale_factor)
            .hint(true)
            // Aspen fork: draw at the weight shaped.
            .normalized_coords(&loaded_font.coords)
            .build();

        let sources: &[Source] = if params.is_emoji {
            &[
                Source::ColorOutline(0),
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::Outline,
            ]
        } else {
            &[Source::Bitmap(StrikeWith::ExactSize), Source::Outline]
        };

        let mut renderer = Render::new(sources);
        if params.subpixel_rendering {
            // There seems to be a bug in Swash where the B and R values are swapped.
            renderer
                .format(Format::subpixel_bgra())
                .offset(subpixel_offset);
        } else {
            renderer.format(Format::Alpha).offset(subpixel_offset);
        }

        let glyph_id: u16 = params.glyph_id.0.try_into()?;
        Ok(renderer.render(&mut scaler, glyph_id))
    }

    /// This is used when cosmic_text has chosen a fallback font instead of using the requested
    /// font, typically to handle some unicode characters. When this happens, `loaded_fonts` may not
    /// yet have an entry for this fallback font, and so one is added.
    ///
    /// Note that callers shouldn't use this `FontId` somewhere that will retrieve the corresponding
    /// `LoadedFont.features`, as it will have an arbitrarily chosen or empty value. The only
    /// current use of this field is for the *input* of `layout_line`, and so it's fine to use
    /// `font_id_for_cosmic_id` when computing the *output* of `layout_line`.
    ///
    /// Aspen fork: `weight` is the weight the glyph was shaped at, and a variable face's `FontId`
    /// is the one drawn at that weight.
    fn font_id_for_cosmic_id(
        &mut self,
        id: cosmic_text::fontdb::ID,
        weight: Weight,
    ) -> Result<FontId> {
        if let Some(ix) = self.loaded_fonts.iter().position(|loaded_font| {
            loaded_font.font.id() == id && loaded_font.weight == loaded_font.weight_for(weight)
        }) {
            Ok(FontId(ix))
        } else {
            let weight_axis = WeightAxis::of(self.font_system.db(), id);
            let face_weight = self
                .font_system
                .db()
                .face(id)
                .context("fallback font face not found in the cosmic-text database")?
                .weight;
            let weight = drawn_weight(weight_axis, face_weight, weight);
            let font = self
                .font_system
                .get_font(id, weight)
                .context("failed to get fallback font from cosmic-text font system")?;
            let coords = coords_of(&font, weight, weight_axis);
            let font_id = FontId(self.loaded_fonts.len());
            self.loaded_fonts.push(LoadedFont {
                font,
                features: CosmicFontFeatures::new(),
                has_color_glyphs: has_color_glyphs(self.font_system.db(), id),
                user_fallback_chain: Arc::from(Vec::new()),
                chain_of: None,
                size_adjust: self.lazy.size_adjust(id),
                ranges: self.lazy.ranges(id),
                weight,
                weight_axis,
                coords,
            });

            Ok(font_id)
        }
    }

    #[profiling::function]
    fn layout_line(&mut self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        // Aspen fork: runs of one font are shaped as one, as GPUI splits them where only the
        // colour changes (a selection) and the face each grapheme falls back to depends on the
        // grapheme before it in its run: a selection never changes which face draws what.
        let mut merged: SmallVec<[FontRun; 4]> = SmallVec::with_capacity(font_runs.len());
        for run in font_runs {
            match merged.last_mut() {
                Some(last) if last.font_id == run.font_id => last.len += run.len,
                _ => merged.push(*run),
            }
        }
        let font_runs = &merged[..];
        // Aspen fork: the lazy faces the line falls back to are read first.
        if self.read_lazy_faces(text, font_runs) {
            self.rebuild_chains();
        }
        if contains_paragraph_separator(text) {
            self.layout_line_with_separators(text, font_size, font_runs)
        } else {
            self.layout_line_no_separators(text, font_size, font_runs)
        }
    }

    fn layout_line_with_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> LineLayout {
        let mut layout = LineLayout {
            font_size,
            len: text.len(),
            ..Default::default()
        };
        let mut paragraph_start = 0;

        for (separator_start, separator) in text
            .char_indices()
            .filter(|(_, character)| is_paragraph_separator(*character))
        {
            let separator_end = separator_start + separator.len_utf8();
            self.shape_segment(
                text,
                paragraph_start..separator_start,
                font_size,
                font_runs,
                &mut layout,
            );
            self.shape_segment(
                text,
                separator_start..separator_end,
                font_size,
                font_runs,
                &mut layout,
            );
            paragraph_start = separator_end;
        }

        self.shape_segment(
            text,
            paragraph_start..text.len(),
            font_size,
            font_runs,
            &mut layout,
        );

        layout
    }

    fn shape_segment(
        &mut self,
        text: &str,
        range: Range<usize>,
        font_size: Pixels,
        font_runs: &[FontRun],
        layout: &mut LineLayout,
    ) {
        if range.is_empty() {
            return;
        }

        let segment_font_runs = clip_font_runs(font_runs, range.clone());
        let segment =
            self.layout_line_no_separators(&text[range.clone()], font_size, &segment_font_runs);

        for mut run in segment.runs {
            run.glyphs.translate(range.start, layout.width);
            if let Some(same_run) = layout
                .runs
                .last_mut()
                .filter(|last| last.font_id == run.font_id)
            {
                same_run.glyphs.append(&mut run.glyphs);
            } else {
                layout.runs.push(run);
            }
        }

        layout.width += segment.width;
        layout.ascent = layout.ascent.max(segment.ascent);
        layout.descent = layout.descent.max(segment.descent);
    }

    fn layout_line_no_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> LineLayout {
        let mut attrs_list = AttrsList::new(&Attrs::new());
        let mut offs = 0;
        for run in font_runs {
            let run_end = offs + run.len;

            let Some(properties) = self.font_match_properties(run.font_id) else {
                offs = run_end;
                continue;
            };

            // Aspen fork: a face drawn larger than the text around it (`LazyFont::size_adjust`) is
            // shaped at its own size, so its glyphs take the room they are drawn in.
            let loaded_fonts = &self.loaded_fonts;
            let adjust = |font_id: FontId| loaded_fonts[font_id.0].size_adjust;
            let primary_attrs = sized(
                properties.attributes(run.font_id, &properties.primary_family_name),
                font_size,
                adjust(run.font_id),
            );
            let fallback_attrs: SmallVec<[Attrs<'_>; 4]> = properties
                .fallback_chain
                .iter()
                .map(|(font_id, family_name)| {
                    sized(
                        properties.attributes(*font_id, family_name),
                        font_size,
                        adjust(*font_id),
                    )
                })
                .collect();

            let spans = if properties.fallback_chain.is_empty() {
                let mut spans = SmallVec::<[RunSpan; 4]>::new();
                spans.push(RunSpan {
                    start: offs,
                    end: run_end,
                    slot: None,
                    font_id: run.font_id,
                });
                spans
            } else {
                let loaded_fonts = &self.loaded_fonts;
                let covers = |id: FontId, ch: char| charmap_covers(loaded_fonts, id, ch);
                let colour = |id: FontId| {
                    loaded_fonts
                        .get(id.0)
                        .is_some_and(|loaded| loaded.has_color_glyphs)
                };
                compute_run_spans(
                    text,
                    offs,
                    run.len,
                    run.font_id,
                    &properties.fallback_chain,
                    &covers,
                    &colour,
                )
            };

            for span in spans {
                let attrs = match span.slot {
                    None => &primary_attrs,
                    Some(ix) => &fallback_attrs[ix],
                };
                attrs_list.add_span(span.start..span.end, attrs);
            }
            offs = run_end;
        }

        let line = ShapeLine::new(
            &mut self.font_system,
            text,
            &attrs_list,
            cosmic_text::Shaping::Advanced,
            4,
        );
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            f32::from(font_size),
            None, // We do our own wrapping
            cosmic_text::Wrap::None,
            Ellipsize::None,
            None,
            &mut layout_lines,
            None,
            cosmic_text::Hinting::Disabled,
        );

        let Some(layout) = layout_lines.first() else {
            return LineLayout {
                font_size,
                width: Pixels::ZERO,
                ascent: Pixels::ZERO,
                descent: Pixels::ZERO,
                runs: Vec::new(),
                len: text.len(),
            };
        };

        let missing_glyphs = self.missing_glyph_sink.as_ref().map(|_| {
            self.missing_glyphs(
                text,
                font_runs,
                layout
                    .glyphs
                    .iter()
                    .filter(|glyph| glyph.glyph_id == 0)
                    .map(|glyph| glyph.start),
            )
        });

        // Aspen fork: each run's glyphs with their metrics, which GPUI lays lines out from.
        let mut runs: Vec<(FontId, Vec<ShapedGlyph>, Vec<GlyphMetrics>)> = Vec::new();
        for glyph in &layout.glyphs {
            let mut font_id = FontId(glyph.metadata);
            let mut loaded_font = self.loaded_font(font_id);
            // Aspen fork: a glyph shaped at a weight its run's font is not drawn at takes the font
            // drawn at the glyph's weight. A variable user fallback face's glyphs are shaped at the
            // primary font's weight, and arrive here with the fallback face's own `FontId`.
            if loaded_font.font.id() != glyph.font_id
                || loaded_font.weight != loaded_font.weight_for(glyph.font_weight)
            {
                match self.font_id_for_cosmic_id(glyph.font_id, glyph.font_weight) {
                    std::result::Result::Ok(resolved_id) => {
                        font_id = resolved_id;
                        loaded_font = self.loaded_font(font_id);
                    }
                    Err(error) => {
                        log::warn!(
                            "failed to resolve cosmic font id {:?}: {error:#}",
                            glyph.font_id
                        );
                        continue;
                    }
                }
            }
            let shaped_glyph = ShapedGlyph {
                id: GlyphId(glyph.glyph_id as u32),
                // Aspen fork: offsets are in ems of the size the glyph was shaped at.
                position: point(
                    (glyph.x + glyph.x_offset * glyph.font_size).into(),
                    (glyph.y - glyph.y_offset * glyph.font_size).into(),
                ),
                index: glyph.start,
                is_emoji: loaded_font.has_color_glyphs,
            };

            let metrics = GlyphMetrics {
                pen_x: glyph.x.into(),
                advance: glyph.w.into(),
            };
            if let Some((_, glyphs, run_metrics)) = runs
                .last_mut()
                .filter(|(run_font_id, ..)| *run_font_id == font_id)
            {
                glyphs.push(shaped_glyph);
                run_metrics.push(metrics);
            } else {
                runs.push((font_id, vec![shaped_glyph], vec![metrics]));
            }
        }

        let runs: Vec<ShapedRun> = runs
            .into_iter()
            .map(|(font_id, glyphs, metrics)| ShapedRun {
                font_id,
                glyphs: gpui::ShapedGlyphs::from_vec_with_metrics(glyphs, metrics),
            })
            .collect();

        if let Some((sink, missing_glyphs)) = self.missing_glyph_sink.as_ref().zip(missing_glyphs) {
            sink.report(missing_glyphs);
        }

        let (ascent, descent) = self.asked_extent(font_runs, font_size);
        LineLayout {
            font_size,
            width: layout.w.into(),
            ascent,
            descent,
            runs,
            len: text.len(),
        }
    }

    /// Aspen fork: a line's ascent and descent, which place its baseline in its line height, are
    /// those of the fonts its runs ask for, never of a fallback face drawing part of it, as CSS
    /// places a line's baseline by its first available font. A line part of whose text is drawn
    /// in a face taller or shorter than the one asked for sits where every other line does,
    /// rather than moving by that face's metrics.
    fn asked_extent(&self, font_runs: &[FontRun], font_size: Pixels) -> (Pixels, Pixels) {
        font_runs
            .iter()
            .filter(|run| run.len > 0)
            .map(|run| {
                let loaded = self.loaded_font(run.font_id);
                let metrics = loaded.font.as_swash().metrics(&loaded.coords);
                let scale = f32::from(font_size) / f32::from(metrics.units_per_em);
                (metrics.ascent * scale, metrics.descent * scale)
            })
            .fold((Pixels::ZERO, Pixels::ZERO), |(ascent, descent), (a, d)| {
                (ascent.max(px(a)), descent.max(px(d)))
            })
    }

    fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        let mut missing_text_indices = missing_text_indices.into_iter().peekable();
        if missing_text_indices.peek().is_none() {
            return Vec::new();
        }
        let mut missing_text_indices = missing_text_indices.collect::<Vec<_>>();
        missing_text_indices.sort_unstable();
        missing_text_indices.dedup();

        let mut font_run_index = 0;
        let mut font_run_end = font_runs.first().map_or(0, |font_run| font_run.len);
        let mut missing_glyphs = Vec::new();
        let mut missing_index = 0;
        for (grapheme_start, grapheme) in text.grapheme_indices(true) {
            let grapheme_end = grapheme_start + grapheme.len();
            while missing_text_indices
                .get(missing_index)
                .is_some_and(|text_index| *text_index < grapheme_start)
            {
                missing_index += 1;
            }
            let Some(&text_index) = missing_text_indices.get(missing_index) else {
                break;
            };
            if text_index >= grapheme_end {
                continue;
            }

            while font_run_end <= text_index && font_run_index + 1 < font_runs.len() {
                font_run_index += 1;
                let Some(font_run) = font_runs.get(font_run_index) else {
                    break;
                };
                font_run_end += font_run.len;
            }
            let font_class = self.fallback_font_class(
                font_runs
                    .get(font_run_index)
                    .or_else(|| font_runs.last())
                    .map(|font_run| font_run.font_id),
            );
            missing_glyphs.push(MissingGlyph::new(grapheme.into(), font_class));
            while missing_text_indices
                .get(missing_index)
                .is_some_and(|text_index| *text_index < grapheme_end)
            {
                missing_index += 1;
            }
        }
        missing_glyphs
    }

    fn fallback_font_class(&self, font_id: Option<FontId>) -> FallbackFontClass {
        let Some(font_id) = font_id else {
            return FallbackFontClass::Proportional;
        };
        let loaded_font = self.loaded_font(font_id);
        let is_monospace = self
            .font_system
            .db()
            .face(loaded_font.font.id())
            .is_some_and(|face| face.monospaced);
        if is_monospace {
            FallbackFontClass::Monospace
        } else {
            FallbackFontClass::Proportional
        }
    }
}

#[inline(always)]
fn is_paragraph_separator(character: char) -> bool {
    unicode_bidi::bidi_class(character) == unicode_bidi::BidiClass::B
}

fn contains_paragraph_separator(text: &str) -> bool {
    if text
        .bytes()
        .any(|byte| matches!(byte, b'\n' | b'\r' | 0x1c | 0x1d | 0x1e))
    {
        return true;
    }

    !text.is_ascii() && text.chars().any(is_paragraph_separator)
}

fn clip_font_runs(font_runs: &[FontRun], range: Range<usize>) -> SmallVec<[FontRun; 4]> {
    let mut clipped = SmallVec::new();
    let mut offs = 0;
    for run in font_runs {
        let run_start = offs;
        offs += run.len;
        if offs <= range.start {
            continue;
        }
        if run_start >= range.end {
            break;
        }
        let start = run_start.max(range.start);
        let end = offs.min(range.end);
        if start < end {
            clipped.push(FontRun {
                len: end - start,
                font_id: run.font_id,
            });
        }
    }
    clipped
}

#[cfg(feature = "font-kit")]
fn find_best_match(
    font: &Font,
    candidates: &[FontId],
    state: &CosmicTextSystemState,
) -> Result<usize> {
    let candidate_properties = candidates
        .iter()
        .map(|font_id| {
            let database_id = state.loaded_font(*font_id).font.id();
            let face_info = state
                .font_system
                .db()
                .face(database_id)
                .context("font face not found in database")?;
            Ok(face_info_into_properties(face_info))
        })
        .collect::<Result<SmallVec<[_; 4]>>>()?;

    let ix =
        font_kit::matching::find_best_match(&candidate_properties, &font_into_properties(font))
            .context("requested font family contains no font matching the other parameters")?;

    Ok(ix)
}

#[cfg(not(feature = "font-kit"))]
fn find_best_match(
    font: &Font,
    candidates: &[FontId],
    state: &CosmicTextSystemState,
) -> Result<usize> {
    if candidates.is_empty() {
        anyhow::bail!("requested font family contains no font matching the other parameters");
    }
    if candidates.len() == 1 {
        return Ok(0);
    }

    let target_weight = font.weight.0;
    let target_italic = matches!(
        font.style,
        gpui::FontStyle::Italic | gpui::FontStyle::Oblique
    );

    let mut best_index = 0;
    let mut best_score = u32::MAX;

    for (index, font_id) in candidates.iter().enumerate() {
        let database_id = state.loaded_font(*font_id).font.id();
        let face_info = state
            .font_system
            .db()
            .face(database_id)
            .context("font face not found in database")?;

        let is_italic = matches!(
            face_info.style,
            cosmic_text::Style::Italic | cosmic_text::Style::Oblique
        );
        let style_penalty: u32 = if is_italic == target_italic { 0 } else { 1000 };
        let weight_diff = (face_info.weight.0 as i32 - target_weight as i32).unsigned_abs();
        let score = style_penalty + weight_diff;

        if score < best_score {
            best_score = score;
            best_index = index;
        }
    }

    Ok(best_index)
}

/// one contiguous slice of a `FontRun` that maps to a single slot. `slot` is
/// `None` for the primary font and `Some(ix)` for `fallback_chain[ix]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunSpan {
    start: usize,
    end: usize,
    slot: Option<usize>,
    font_id: FontId,
}

/// walks `text[run_offset..run_offset + run_len]` and groups codepoints into
/// spans. inheriting codepoints stay in the current span so shaping clusters
/// like emoji zwj sequences and combining marks are not torn apart.
fn compute_run_spans(
    text: &str,
    run_offset: usize,
    run_len: usize,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
    colour: &impl Fn(FontId) -> bool,
) -> SmallVec<[RunSpan; 4]> {
    let mut spans = SmallVec::new();
    let run_end = run_offset + run_len;
    if run_end <= run_offset {
        return spans;
    }
    if fallback_chain.is_empty() {
        spans.push(RunSpan {
            start: run_offset,
            end: run_end,
            slot: None,
            font_id: primary,
        });
        return spans;
    }
    let run_text = &text[run_offset..run_end];
    let mut span_start = run_offset;
    let mut span_slot: Option<usize> = None;
    let mut span_font_id = primary;
    for (grapheme_idx, grapheme) in run_text.grapheme_indices(true) {
        let abs = run_offset + grapheme_idx;
        let next_slot =
            pick_covering_slot(grapheme, span_slot, primary, fallback_chain, covers, colour);
        if next_slot == span_slot {
            continue;
        }
        if abs > span_start {
            spans.push(RunSpan {
                start: span_start,
                end: abs,
                slot: span_slot,
                font_id: span_font_id,
            });
        }
        span_start = abs;
        span_slot = next_slot;
        span_font_id = slot_font_id(next_slot, primary, fallback_chain);
    }
    if span_start < run_end {
        spans.push(RunSpan {
            start: span_start,
            end: run_end,
            slot: span_slot,
            font_id: span_font_id,
        });
    }
    spans
}

/// Aspen fork: `attrs` shaped at `adjust` times `font_size`, as a face drawn larger than the text
/// around it is (`LazyFont::size_adjust`).
fn sized(attrs: Attrs<'_>, font_size: Pixels, adjust: f32) -> Attrs<'_> {
    if adjust == 1. {
        return attrs;
    }
    let size = f32::from(font_size) * adjust;
    attrs.metrics(cosmic_text::Metrics::new(size, size))
}

fn slot_font_id(
    slot: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
) -> FontId {
    match slot {
        None => primary,
        Some(ix) => fallback_chain[ix].0,
    }
}

/// Aspen fork: the face of the chain that draws `grapheme` as cosmic-text's coverage shaping
/// chooses one (`cosmic_text::face_draws`): the whole grapheme, not its first character alone,
/// in a colour face where it asks for an emoji and in another where it asks for text. The
/// primary face is tried first (but for a narrow no-break space the face the run is in has), then
/// the face the run is in, then the chain in order; `None` where the primary draws it, and where
/// none does, which leaves the system's faces to cosmic-text's fallback.
fn pick_covering_slot(
    grapheme: &str,
    current: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
    colour: &impl Fn(FontId) -> bool,
) -> Option<usize> {
    if grapheme.len() == 1 && grapheme.is_ascii() {
        return None;
    }
    let draws = |id: FontId| cosmic_text::face_draws(grapheme, |ch| covers(id, ch), colour(id));
    // A narrow no-break space stays in the face of the text before it where that face has one of
    // its own: Mongolian writes it between a word and its suffix and shapes the suffix by it, which
    // the primary face drawing it from its own space (`cosmic_text::face_has`) would cut off.
    if grapheme == "\u{202F}"
        && current.is_some_and(|slot| covers(fallback_chain[slot].0, '\u{202F}'))
    {
        return current;
    }
    if draws(primary) {
        return None;
    }
    if current.is_some() && draws(slot_font_id(current, primary, fallback_chain)) {
        return current;
    }
    if let Some(slot) = fallback_chain.iter().position(|(id, _)| draws(*id)) {
        return Some(slot);
    }
    // A grapheme that asks for an emoji or for text no face of the chain draws so is left to the
    // system's faces, as Chromium leaves it, rather than drawn in a face of the other kind.
    if cosmic_text::Presentation::of(grapheme) != cosmic_text::Presentation::Either {
        return None;
    }
    // Where no face has all of it, the first that has its first character.
    let first = grapheme.chars().next()?;
    if covers(primary, first) {
        return None;
    }
    fallback_chain
        .iter()
        .position(|(id, _)| covers(*id, first))
}

fn charmap_covers(loaded_fonts: &[LoadedFont], id: FontId, ch: char) -> bool {
    loaded_fonts.get(id.0).is_some_and(|loaded| {
        // Aspen fork: a lazy face draws only what its ranges hold, and the space a mark stands on
        // by itself (one between words is the primary face's, and is not asked about), which a
        // script's ranges leave out, so the mark would be in no face with its base.
        loaded.ranges.as_ref().is_none_or(|ranges| {
            ch == ' ' || ranges.iter().any(|range| range.contains(&u32::from(ch)))
        }) && loaded.font.as_swash().charmap().map(ch) != 0
    })
}

fn cosmic_font_features(features: &FontFeatures) -> Result<CosmicFontFeatures> {
    let mut result = CosmicFontFeatures::new();
    for feature in features.0.iter() {
        let name_bytes: [u8; 4] = feature
            .0
            .as_bytes()
            .try_into()
            .context("Incorrect feature flag format")?;

        let tag = cosmic_text::FeatureTag::new(&name_bytes);

        result.set(tag, feature.1);
    }
    Ok(result)
}

#[cfg(feature = "font-kit")]
fn font_into_properties(font: &gpui::Font) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match font.style {
            gpui::FontStyle::Normal => font_kit::properties::Style::Normal,
            gpui::FontStyle::Italic => font_kit::properties::Style::Italic,
            gpui::FontStyle::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(font.weight.0),
        stretch: Default::default(),
    }
}

#[cfg(feature = "font-kit")]
fn face_info_into_properties(
    face_info: &cosmic_text::fontdb::FaceInfo,
) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match face_info.style {
            cosmic_text::Style::Normal => font_kit::properties::Style::Normal,
            cosmic_text::Style::Italic => font_kit::properties::Style::Italic,
            cosmic_text::Style::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(face_info.weight.0.into()),
        stretch: match face_info.stretch {
            cosmic_text::Stretch::Condensed => font_kit::properties::Stretch::CONDENSED,
            cosmic_text::Stretch::Expanded => font_kit::properties::Stretch::EXPANDED,
            cosmic_text::Stretch::ExtraCondensed => font_kit::properties::Stretch::EXTRA_CONDENSED,
            cosmic_text::Stretch::ExtraExpanded => font_kit::properties::Stretch::EXTRA_EXPANDED,
            cosmic_text::Stretch::Normal => font_kit::properties::Stretch::NORMAL,
            cosmic_text::Stretch::SemiCondensed => font_kit::properties::Stretch::SEMI_CONDENSED,
            cosmic_text::Stretch::SemiExpanded => font_kit::properties::Stretch::SEMI_EXPANDED,
            cosmic_text::Stretch::UltraCondensed => font_kit::properties::Stretch::ULTRA_CONDENSED,
            cosmic_text::Stretch::UltraExpanded => font_kit::properties::Stretch::ULTRA_EXPANDED,
        },
    }
}

/// Aspen fork: what a family is loaded as, which decides the faces it gives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FaceRole {
    /// The font a run asks for. Its face must have 'm': the editor measures layout with the
    /// width of 'm' and would panic without it.
    Primary,
    /// A member of a user fallback chain, drawn only where it covers what the primary lacks, so
    /// it needs no Latin: emoji, Arabic, and Devanagari faces often have none.
    Fallback,
}

impl FaceRole {
    fn admits(self, font: &cosmic_text::Font, postscript_name: &str) -> bool {
        // HACK: To let the storybook run and render Windows caption icons. We should actually do
        // better font fallback.
        const ALLOWED_BAD_FONT_NAMES: [&str; 2] = [
            "SegoeFluentIcons", // NOTE: Segoe fluent icons postscript name is inconsistent
            "Segoe Fluent Icons",
        ];
        match self {
            // The face stays in the font database either way, so cosmic-text's own fallback can
            // still reach it.
            Self::Primary => {
                font.as_swash().charmap().map('m') != 0
                    || ALLOWED_BAD_FONT_NAMES.contains(&postscript_name)
            }
            Self::Fallback => true,
        }
    }
}

fn has_color_glyphs(db: &cosmic_text::fontdb::Database, id: cosmic_text::fontdb::ID) -> bool {
    db.with_face_data(id, |data, face_index| {
        ttf_parser::Face::parse(data, face_index)
            .map(|face| {
                let tables = face.tables();
                tables.colr.is_some() || tables.cbdt.is_some() || tables.sbix.is_some()
            })
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "test-support")]
    use std::{cell::RefCell, rc::Rc};
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn all_font_names_tracks_available_families() -> Result<()> {
        let text_system = gpui::TextSystem::new(Arc::new(
            CosmicTextSystem::new_without_system_fonts("IBM Plex Sans"),
        ));
        assert!(text_system.all_font_names().is_empty());

        text_system.add_fonts(vec![Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/lilex/Lilex-Regular.ttf"
        ))])?;
        assert_eq!(text_system.all_font_names(), ["Lilex"]);

        text_system.add_fonts(vec![
            Cow::Borrowed(IBM_PLEX),
            Cow::Borrowed(include_bytes!("../../../assets/fonts/lilex/Lilex-Bold.ttf")),
        ])?;
        assert_eq!(text_system.all_font_names(), ["IBM Plex Sans", "Lilex"]);
        Ok(())
    }

    #[test]
    fn color_glyph_support_is_detected_from_tables() -> Result<()> {
        let platform_text_system = Arc::new(CosmicTextSystem::new_without_system_fonts("Lilex"));
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system.clone()));
        text_system.add_fonts(vec![
            Cow::Borrowed(LILEX),
            Cow::Borrowed(include_bytes!("../../gpui/test_fonts/GpuiTestColor.ttf")),
        ])?;

        let monochrome_id = platform_text_system.font_id(&gpui::font("Lilex"))?;
        let color_id = platform_text_system.font_id(&gpui::font("GpuiTestColor"))?;
        assert!(
            !platform_text_system
                .0
                .read()
                .loaded_font(monochrome_id)
                .has_color_glyphs
        );
        assert!(
            platform_text_system
                .0
                .read()
                .loaded_font(color_id)
                .has_color_glyphs
        );

        let layout = platform_text_system.layout_line(
            "Am",
            gpui::px(16.0),
            &[gpui::FontRun {
                font_id: color_id,
                len: 2,
            }],
        );
        let glyphs = layout
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .collect::<Vec<_>>();
        // The fixture maps 'm' to glyph 3, not to a variation selector.
        assert_eq!(
            glyphs.iter().map(|glyph| glyph.id.0).collect::<Vec<_>>(),
            [1, 3]
        );
        assert!(glyphs.iter().all(|glyph| glyph.is_emoji));

        let bounds = |glyph_id| {
            platform_text_system.glyph_raster_bounds(&RenderGlyphParams {
                font_id: color_id,
                glyph_id: GlyphId(glyph_id),
                font_size: gpui::px(16.0),
                subpixel_variant: Default::default(),
                scale_factor: 1.0,
                is_emoji: true,
                subpixel_rendering: false,
                dilation: 0,
            })
        };
        assert!(!bounds(1)?.is_zero());
        assert!(bounds(3)?.is_zero());

        Ok(())
    }

    fn fid(i: usize) -> FontId {
        FontId(i)
    }

    fn chain(ids: &[usize]) -> SmallVec<[(FontId, SharedString); 4]> {
        ids.iter()
            .map(|&i| (fid(i), SharedString::from(format!("fb{i}"))))
            .collect()
    }

    fn no_colour(_: FontId) -> bool {
        false
    }

    /// Aspen fork: a keycap's digit is in the primary face, but the keycap asks for an emoji
    /// (its variation selector 16), so the whole grapheme goes to the colour face.
    #[test]
    fn a_keycap_is_drawn_whole_in_the_colour_face() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        // fb1 is a text face with the digit and the enclosing keycap; fb2 the colour face.
        let covers = |id: FontId, ch: char| match id.0 {
            0 => ch.is_ascii(),
            _ => ch == '1' || ch == '\u{20E3}',
        };
        let colour = |id: FontId| id == fid(2);
        assert_eq!(
            pick_covering_slot("1\u{FE0F}\u{20E3}", None, primary, &fb, &covers, &colour),
            Some(1)
        );
    }

    /// Aspen fork: variation selector 16 asks for an emoji though the primary face has the
    /// character as text.
    #[test]
    fn emoji_presentation_passes_over_a_text_face() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, ch: char| ch == '\u{A9}';
        let colour = |id: FontId| id == fid(1);
        assert_eq!(
            pick_covering_slot("\u{A9}\u{FE0F}", None, primary, &fb, &covers, &colour),
            Some(0)
        );
        assert_eq!(
            pick_covering_slot("\u{A9}", None, primary, &fb, &covers, &colour),
            None
        );
    }

    /// Aspen fork: variation selector 15 asks for text, which the chain's one face with the
    /// character, a colour face, does not draw; the system's faces are left to find one.
    #[test]
    fn text_presentation_passes_over_a_colour_face() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |id: FontId, ch: char| id == fid(1) && ch == '\u{263A}';
        let colour = |id: FontId| id == fid(1);
        assert_eq!(
            pick_covering_slot("\u{263A}\u{FE0E}", None, primary, &fb, &covers, &colour),
            None
        );
        assert_eq!(
            pick_covering_slot("\u{263A}", None, primary, &fb, &covers, &colour),
            Some(0)
        );
    }

    /// Aspen fork: a base the primary face has, with a mark it lacks, is drawn whole by the face
    /// that has both, rather than split from its mark.
    #[test]
    fn a_grapheme_goes_whole_to_the_face_that_has_all_of_it() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| id == fid(1) || ch.is_ascii();
        assert_eq!(
            pick_covering_slot("q\u{0303}", None, primary, &fb, &covers, &no_colour),
            Some(0)
        );
    }

    fn span(start: usize, end: usize, slot: Option<usize>, font_id: FontId) -> RunSpan {
        RunSpan {
            start,
            end,
            slot,
            font_id,
        }
    }

    const IBM_PLEX: &[u8] =
        include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
    const LILEX: &[u8] = include_bytes!("../../../assets/fonts/lilex/Lilex-Regular.ttf");

    /// Every code point of `Bidi_Class=B`, each of which starts a new bidi
    /// paragraph and so can split one line into mixed-direction paragraphs.
    const SEPARATORS: &[char] = &[
        '\u{000a}', '\u{000d}', '\u{001c}', '\u{001d}', '\u{001e}', '\u{0085}', '\u{2029}',
    ];

    fn text_system() -> Result<CosmicTextSystem> {
        let text_system = CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        text_system.add_fonts(vec![Cow::Borrowed(IBM_PLEX)])?;
        Ok(text_system)
    }

    #[test]
    fn cached_font_resolution_does_not_wait_for_cold_lookups() -> Result<()> {
        for family in [".ZedSans", "Missing Font"] {
            let platform_text_system = Arc::new(text_system()?);
            let text_system = gpui::TextSystem::new(platform_text_system.clone());
            let cached = gpui::font(family);
            let expected = platform_text_system.font_id(&gpui::font(".ZedSans"))?;
            assert_eq!(text_system.resolve_font(&cached), expected);
            let (sender, receiver) = mpsc::channel();

            thread::scope(|scope| {
                let backend = platform_text_system.0.read();
                let deadline = Instant::now() + Duration::from_secs(5);
                let cold = scope.spawn(|| text_system.resolve_font(&cached.clone().bold()));
                while !platform_text_system.0.is_locked_exclusive() && Instant::now() < deadline {
                    thread::yield_now();
                }
                let cold_waiting = platform_text_system.0.is_locked_exclusive();
                let warm = scope.spawn(|| sender.send(text_system.resolve_font(&cached)));
                let result =
                    receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                drop(backend);
                let cold_result = cold.join();
                let warm_result = warm.join();

                assert!(cold_waiting);
                assert_eq!(result.expect("cached lookup blocked"), expected);
                assert_eq!(cold_result.expect("cold lookup panicked"), expected);
                warm_result
                    .expect("warm lookup panicked")
                    .expect("receiver dropped");
            });
        }
        Ok(())
    }

    #[test]
    fn adding_fonts_retries_cached_font_failures() -> Result<()> {
        let platform_text_system = Arc::new(CosmicTextSystem::new_without_system_fonts("Lilex"));
        let text_system = gpui::TextSystem::new(platform_text_system.clone());
        text_system.add_fonts(vec![Cow::Borrowed(IBM_PLEX)])?;
        let original_fallback = platform_text_system.font_id(&gpui::font(".ZedSans"))?;
        let requests = [
            gpui::Font::default(),
            gpui::font("Lilex"),
            gpui::font("Missing Font"),
        ];
        for requested in &requests {
            assert_eq!(text_system.resolve_font(requested), original_fallback);
        }
        assert_eq!(
            text_system.get_font_for_id(original_fallback),
            Some(gpui::font(".ZedSans"))
        );

        text_system.add_fonts(vec![Cow::Borrowed(LILEX)])?;
        for (requested, resolved) in requests.iter().zip([".SystemUIFont", "Lilex", ".ZedMono"]) {
            let installed = platform_text_system.font_id(&gpui::font(resolved))?;
            assert_ne!(installed, original_fallback);
            assert_eq!(text_system.resolve_font(requested), installed);
        }
        Ok(())
    }

    #[test]
    fn font_properties_describe_the_selected_face() -> Result<()> {
        let text_system = text_system()?;
        let regular = gpui::font("IBM Plex Sans");
        let regular_id = text_system.font_id(&regular)?;
        for (weight, style) in [
            (gpui::FontWeight::MEDIUM, gpui::FontStyle::Normal),
            (gpui::FontWeight::BOLD, gpui::FontStyle::Italic),
            (gpui::FontWeight::NORMAL, gpui::FontStyle::Oblique),
        ] {
            let requested = Font {
                weight,
                style,
                ..regular.clone()
            };
            let font_id = text_system.font_id(&requested)?;
            assert_eq!(font_id, regular_id);
            assert_eq!(
                text_system.font_weight_and_style(font_id)?,
                (gpui::FontWeight::NORMAL, gpui::FontStyle::Normal)
            );
        }
        Ok(())
    }

    fn layout_text(text_system: &CosmicTextSystem, text: &str) -> Result<LineLayout> {
        let font_id = text_system.font_id(&gpui::font("IBM Plex Sans"))?;
        let runs = [FontRun {
            len: text.len(),
            font_id,
        }];
        Ok(text_system.layout_line(text, gpui::px(14.0), &runs))
    }

    #[test]
    fn combining_marks_are_positioned_over_their_base() -> Result<()> {
        let text_system = text_system()?;
        let layout = layout_text(&text_system, "v\u{0304}v")?;
        let glyphs = layout
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter())
            .collect::<Vec<_>>();
        assert_eq!(glyphs.len(), 3);
        let base = glyphs[0].position;
        let mark = glyphs[1].position;
        let next = glyphs[2].position;
        assert!(mark.x > base.x);
        assert!(
            mark.x < next.x,
            "combining mark positioned after its base: mark.x={:?}, next.x={:?}",
            mark.x,
            next.x
        );
        Ok(())
    }

    /// Mirrors the original crash: mixed-direction text reaching the shaper
    /// through `shape_text`, which only splits lines on `\n`.
    #[test]
    fn shape_text_with_mixed_direction_paragraphs() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system));
        let window_text_system = gpui::WindowTextSystem::new(text_system);

        let text: SharedString = "first line\n\u{05d0}\u{001c}A".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("IBM Plex Sans"),
            ..Default::default()
        }];

        let lines = window_text_system.shape_text(text, gpui::px(14.0), &runs, None, None)?;

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].len(), "\u{05d0}\u{001c}A".len());
        assert!(lines[1].width() > Pixels::ZERO);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn reports_graphemes_that_exhaust_font_fallback() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let dispatcher = gpui::TestDispatcher::new(0);
        let cx =
            gpui::TestAppContext::build_with_text_system(dispatcher, None, platform_text_system);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let observed = observed.clone();
            cx.on_missing_glyphs(move |missing_glyphs, _| {
                observed.borrow_mut().extend_from_slice(missing_glyphs);
            })
        });
        let text: SharedString = "界".into();

        cx.update(|cx| {
            let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
            let runs = [gpui::TextRun {
                len: text.len(),
                font: gpui::font("IBM Plex Sans"),
                ..Default::default()
            }];
            text_system.shape_line(text, gpui::px(14.0), &runs, None);
        });
        cx.run_until_parked();

        let observed = observed.borrow();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].grapheme(), "界");
        assert_eq!(
            observed[0].font_class(),
            gpui::FallbackFontClass::Proportional
        );
        Ok(())
    }

    #[test]
    fn combines_missing_glyphs_from_one_grapheme() -> Result<()> {
        let text_system = text_system()?;
        let font_id = text_system.font_id(&gpui::font("IBM Plex Sans"))?;
        let text = "x\u{0301}";
        let runs = [FontRun {
            len: text.len(),
            font_id,
        }];

        let missing_glyphs = text_system
            .0
            .read()
            .missing_glyphs(text, &runs, [0, "x".len()]);

        assert_eq!(missing_glyphs.len(), 1);
        assert_eq!(missing_glyphs[0].grapheme(), text);
        Ok(())
    }

    #[test]
    fn adding_fonts_invalidates_cached_line_layouts() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system.clone()));
        let window_text_system = gpui::WindowTextSystem::new(text_system.clone());
        let text: SharedString = "cached text".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("IBM Plex Sans"),
            ..Default::default()
        }];

        let first_layout = window_text_system.shape_line(text.clone(), gpui::px(14.0), &runs, None);
        let cached_layout =
            window_text_system.shape_line(text.clone(), gpui::px(14.0), &runs, None);
        assert!(std::ptr::eq::<LineLayout>(
            &**first_layout,
            &**cached_layout
        ));
        let loaded_font_count = platform_text_system.0.read().loaded_fonts.len();

        text_system.add_fonts(vec![Cow::Borrowed(LILEX)])?;

        let refreshed_layout = window_text_system.shape_line(text, gpui::px(14.0), &runs, None);
        assert!(!std::ptr::eq::<LineLayout>(
            &**first_layout,
            &**refreshed_layout
        ));
        assert_eq!(
            platform_text_system.0.read().loaded_fonts.len(),
            loaded_font_count
        );
        Ok(())
    }

    #[test]
    fn layout_line_with_mixed_direction_paragraphs() -> Result<()> {
        let text_system = text_system()?;

        for separator in SEPARATORS {
            for text in [
                format!("\u{05d0}{separator}A"),
                format!("A{separator}\u{05d0}"),
            ] {
                let layout = layout_text(&text_system, &text)?;

                assert_eq!(layout.len, text.len(), "{text:?}");
                assert!(layout.width > Pixels::ZERO, "{text:?}");
                assert!(
                    layout.runs.iter().any(|run| !run.glyphs.is_empty()),
                    "{text:?}"
                );
            }
        }

        Ok(())
    }

    #[test]
    fn layout_line_with_separators_at_line_edges() -> Result<()> {
        let text_system = text_system()?;

        for text in [
            "\u{001c}",
            "\u{001c}\u{001c}",
            "\u{001c}\u{05d0}",
            "\u{05d0}\u{001c}",
            "\u{05d0}\u{001c}\u{001c}A",
            "\u{001c}\u{05d0}\u{001c}A\u{001c}",
        ] {
            let layout = layout_text(&text_system, text)?;
            assert_eq!(layout.len, text.len(), "{text:?}");
        }

        Ok(())
    }

    /// Glyph indices must stay absolute and positions ordered across segment
    /// boundaries, otherwise cursor placement and hit testing desync. Uses
    /// single-direction text so visual order matches logical order.
    #[test]
    fn layout_line_keeps_indices_and_positions_ordered_across_paragraphs() -> Result<()> {
        let text_system = text_system()?;
        let text = "ab\u{001c}cd\u{2029}ef";
        let layout = layout_text(&text_system, text)?;

        let glyphs: Vec<_> = layout.runs.iter().flat_map(|run| &run.glyphs).collect();
        assert!(!glyphs.is_empty());

        for glyph in &glyphs {
            assert!(glyph.index < text.len(), "{:?}", glyph.index);
            assert!(text.is_char_boundary(glyph.index), "{:?}", glyph.index);
        }
        for pair in glyphs.windows(2) {
            assert!(pair[0].index < pair[1].index);
            assert!(pair[0].position.x <= pair[1].position.x);
        }

        // Every segment contributes width, so the whole line is wider than its
        // leading paragraph alone.
        assert!(layout.width > layout_text(&text_system, "ab")?.width);
        Ok(())
    }

    /// A font run boundary that does not line up with a paragraph boundary must
    /// still be clipped to the right segments.
    #[test]
    fn layout_line_with_font_run_straddling_a_separator() -> Result<()> {
        let text_system = text_system()?;
        let font_id = text_system.font_id(&gpui::font("IBM Plex Sans"))?;
        let text = "ab\u{001c}\u{05d0}\u{05d1}";

        // The run boundary falls inside the trailing RTL paragraph.
        let runs = [
            FontRun {
                len: "ab\u{001c}\u{05d0}".len(),
                font_id,
            },
            FontRun {
                len: "\u{05d1}".len(),
                font_id,
            },
        ];
        let layout = text_system.layout_line(text, gpui::px(14.0), &runs);

        assert_eq!(layout.len, text.len());
        assert!(layout.width > Pixels::ZERO);
        Ok(())
    }

    /// Lines with no separator take the fast path and must be shaped exactly as
    /// they were before paragraph splitting existed.
    #[test]
    fn layout_line_without_separators_takes_fast_path() -> Result<()> {
        let text_system = text_system()?;

        for text in [
            "hello world",
            "\u{05d0}\u{05d1}\u{05d2}",
            "mixed \u{05d0}\u{05d1}",
        ] {
            assert!(!contains_paragraph_separator(text), "{text:?}");
            let layout = layout_text(&text_system, text)?;
            assert_eq!(layout.len, text.len(), "{text:?}");
            assert!(layout.width > Pixels::ZERO, "{text:?}");
        }

        Ok(())
    }

    /// cosmic-text sums word widths to get a line's width but accumulates glyph
    /// advances to position glyphs, so a trailing zero-advance glyph (here a
    /// zero-width space) can land a few ulps past the width. When that glyph is a
    /// wrap boundary, the row before it extends past the line's width, and hit
    /// testing in that sliver used to panic (ZED-BW8, ZED-75K, ZED-81Z).
    #[test]
    #[ignore = "Aspen fork: gpui lays a line out from its clusters (`text_system/clusters.rs`), \
        placing each glyph at the sum of the advances before it, so the trailing zero-width space \
        lands at the line's width, not past it, and the sliver this looks for does not arise"]
    fn index_for_position_past_line_width() -> Result<()> {
        let text_system = Arc::new(gpui::TextSystem::new(Arc::new(text_system()?)));
        let window_text_system = gpui::WindowTextSystem::new(text_system);
        let text: SharedString = "Warning: this will delete files\u{200b}".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("IBM Plex Sans"),
            ..Default::default()
        }];
        let lines =
            window_text_system.shape_text(text, gpui::px(14.), &runs, Some(gpui::px(4.)), None)?;
        let line = &lines[0];
        let width = line.unwrapped_layout.width;
        let boundary_glyph = |row: usize| {
            let boundary = line.wrap_boundaries()[row];
            &line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix]
        };
        let row = (1..line.wrap_boundaries().len())
            .find(|row| boundary_glyph(*row).position.x > width)
            .expect("trailing zero-width space should be a wrap boundary past the line width");
        let row_start_x = f32::from(boundary_glyph(row - 1).position.x);
        let row_end = boundary_glyph(row);

        let mut x = f32::from(width) - row_start_x;
        while x + row_start_x < f32::from(width) {
            x = x.next_up();
        }
        assert!(gpui::px(x + row_start_x) < row_end.position.x);

        let line_height = gpui::px(20.);
        let position = gpui::point(gpui::px(x), line_height * row as f32 + gpui::px(1.));
        assert_eq!(
            line.index_for_position(position, line_height),
            Err(row_end.index)
        );
        Ok(())
    }

    #[test]
    fn paragraph_separator_detection() {
        for separator in SEPARATORS {
            assert!(is_paragraph_separator(*separator), "{separator:?}");
            assert!(contains_paragraph_separator(&format!("a{separator}b")));
        }

        for text in [
            "",
            "plain ascii",
            "\u{05d0}",
            "tab\there",
            "emoji \u{1f600}",
        ] {
            assert!(!contains_paragraph_separator(text), "{text:?}");
        }
    }

    #[test]
    fn font_runs_are_clipped_to_segment() {
        let runs = [
            FontRun {
                len: 3,
                font_id: fid(1),
            },
            FontRun {
                len: 4,
                font_id: fid(2),
            },
        ];

        assert_eq!(clip_font_runs(&runs, 0..7).as_slice(), &runs);
        assert_eq!(
            clip_font_runs(&runs, 2..5).as_slice(),
            &[
                FontRun {
                    len: 1,
                    font_id: fid(1)
                },
                FontRun {
                    len: 2,
                    font_id: fid(2)
                },
            ]
        );
        assert_eq!(
            clip_font_runs(&runs, 3..7).as_slice(),
            &[FontRun {
                len: 4,
                font_id: fid(2)
            }]
        );
        assert!(clip_font_runs(&runs, 5..5).is_empty());
    }

    #[test]
    fn primary_wins_over_current_fallback_when_primary_covers() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |id: FontId, _: char| id == fid(0) || id == fid(1);
        assert_eq!(
            pick_covering_slot("a", Some(0), primary, &fb, &covers, &no_colour),
            None
        );
    }

    #[test]
    fn primary_preferred_over_fallback_when_both_cover() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, _: char| true;
        assert_eq!(pick_covering_slot("a", None, primary, &fb, &covers, &no_colour), None);
    }

    #[test]
    fn falls_through_chain_in_order() {
        let primary = fid(0);
        let fb = chain(&[1, 2, 3]);
        // only fallback 2 at index 1 covers.
        let covers = |id: FontId, _: char| id == fid(2);
        assert_eq!(
            pick_covering_slot("字", None, primary, &fb, &covers, &no_colour),
            Some(1)
        );
    }

    #[test]
    fn no_coverage_returns_primary() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |_: FontId, _: char| false;
        // nothing covers. return `None` so the `cosmic-text` built in script
        // fallback can take over during shaping.
        assert_eq!(
            pick_covering_slot("\u{1F600}", Some(1), primary, &fb, &covers, &no_colour),
            None
        );
    }

    #[test]
    fn empty_chain_always_returns_primary() {
        let primary = fid(0);
        let fb: SmallVec<[(FontId, SharedString); 4]> = SmallVec::new();
        let covers = |_: FontId, _: char| false;
        assert_eq!(pick_covering_slot("a", None, primary, &fb, &covers, &no_colour), None);
    }

    #[test]
    fn slot_font_id_resolution() {
        let primary = fid(7);
        let fb = chain(&[10, 20]);
        assert_eq!(slot_font_id(None, primary, &fb), fid(7));
        assert_eq!(slot_font_id(Some(0), primary, &fb), fid(10));
        assert_eq!(slot_font_id(Some(1), primary, &fb), fid(20));
    }

    #[test]
    fn run_spans_with_no_chain_emit_one_primary_span() {
        let primary = fid(0);
        let fb: SmallVec<[(FontId, SharedString); 4]> = SmallVec::new();
        let covers = |_: FontId, _: char| false;
        let text = "hello";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_colour);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), None, primary)]);
    }

    #[test]
    fn run_spans_use_byte_offsets_for_multibyte_chars() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // primary covers ascii. fallback covers cjk.
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let text = "a字b";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_colour);
        // '字' is 3 bytes so split is at 1 then 4.
        assert_eq!(
            spans.as_slice(),
            &[
                span(0, 1, None, primary),
                span(1, 4, Some(0), fid(1)),
                span(4, 5, None, primary),
            ]
        );
    }

    #[test]
    fn run_spans_respect_run_offset() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        // outer text has a prefix that is not part of this run.
        let text = "xx字y";
        let run_offset = 2;
        let run_len = text.len() - run_offset;
        let spans = compute_run_spans(text, run_offset, run_len, primary, &fb, &covers, &no_colour);
        assert_eq!(
            spans.as_slice(),
            &[span(2, 5, Some(0), fid(1)), span(5, 6, None, primary)]
        );
    }

    #[test]
    fn run_spans_keep_combining_marks_with_base_in_fallback() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // primary covers ascii only. fallback covers the base char.
        // combining mark must stay in the fallback span even when fallback
        // does not advertise coverage of it.
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                ch == '\u{0905}'
            }
        };
        // \u{0905} devanagari short a + \u{0902} candrabindu mark.
        let text = "\u{0905}\u{0902}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_colour);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_keep_zwj_inside_emoji_cluster() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // only fallback covers the emoji codepoints. zwj must not split.
        let covers = |id: FontId, ch: char| id == fid(1) && ch != '\u{200D}';
        // family zwj sequence woman zwj girl.
        let text = "\u{1F469}\u{200D}\u{1F467}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_colour);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_collapse_adjacent_same_slot() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let text = "字字字";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_colour);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_empty_run_returns_no_spans() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, _: char| true;
        let spans = compute_run_spans("anything", 3, 0, primary, &fb, &covers, &no_colour);
        assert!(spans.is_empty());
    }
}
