//! Aspen's text and code faces, bundled into every build, and the theme set to them, as the
//! TypeScript client sets `--font-sans` and `--font-mono`. The faces are google/fonts' whole
//! variable files (`client/gpui/fonts/`, fetched by `faces.py`), one per family and slant.
//!
//! What they do not draw falls back, where the platform's text system reads lazy faces (Linux and
//! macOS), to the faces the TypeScript client ships, read as it reads them (`bundled`), and
//! elsewhere to the system's Noto faces.

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
pub mod bundled;
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod fontsource;

use gpui_kit::component::Theme;
use gpui_kit::{App, Font, FontFallbacks, TextStyleRefinement, Window};
use std::borrow::Cow;

/// The family of Aspen's text face.
pub const TEXT_FAMILY: &str = "Inclusive Sans";
/// The family of Aspen's code face.
pub const CODE_FAMILY: &str = "Intel One Mono";

/// The system's families drawing what Aspen's faces lack where the faces the TypeScript client
/// ships are not read (`bundled`), in the order tried, as its `--font-sans` stack tries them:
/// Noto Sans, then the colour emoji face, then the regional CJK faces in [`han_order`] for the
/// language shown. A family the system does not have is passed over.
pub const FALLBACK_FAMILIES: [&str; 2] = ["Noto Sans", "Noto Color Emoji"];

/// The faces the TypeScript client ships and their families, once read (`add_bundled`).
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
static BUNDLE: std::sync::OnceLock<(bundled::Bundle, Vec<gpui_kit::LazyFont>)> =
    std::sync::OnceLock::new();

/// A regional CJK face, by its Fontsource id, as `client/packages/app/fallbackFonts.json` names
/// them.
#[derive(serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Han {
    Sc,
    Tc,
    Hk,
    Jp,
    Kr,
}

impl Han {
    /// The family the face is drawn from: the one `bundled` registers where it does, else the
    /// system's, as Linux's `fonts-noto-cjk` names it.
    pub fn family(self) -> &'static str {
        #[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
        if let Some(family) = BUNDLE.get().and_then(|(bundle, _)| bundle.han.get(&self)) {
            return family;
        }
        match self {
            Han::Sc => "Noto Sans CJK SC",
            Han::Tc => "Noto Sans CJK TC",
            Han::Hk => "Noto Sans CJK HK",
            Han::Jp => "Noto Sans CJK JP",
            Han::Kr => "Noto Sans CJK KR",
        }
    }

    /// Its Fontsource id, after `noto-sans-`.
    pub fn id(self) -> &'static str {
        match self {
            Han::Sc => "sc",
            Han::Tc => "tc",
            Han::Hk => "hk",
            Han::Jp => "jp",
            Han::Kr => "kr",
        }
    }
}

/// The faces the TypeScript client falls back to, read from the file its stylesheets are written
/// from (`fallbackFonts.ts`), so both clients choose alike: see the file's own comment.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    any(target_family = "wasm", target_os = "android", target_os = "ios"),
    allow(dead_code, reason = "only the desktop reads the faces themselves")
)]
struct FallbackFonts {
    variable: Vec<String>,
    r#static: Vec<String>,
    serif_variable: Vec<String>,
    han: Vec<Han>,
    han_languages: std::collections::BTreeMap<Han, Vec<String>>,
    shared_subsets: Vec<String>,
    emoji_scale: f32,
}

static FALLBACK_FONTS: std::sync::LazyLock<FallbackFonts> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../packages/app/fallbackFonts.json"))
        .expect("fallbackFonts.json names the faces")
});

/// The regional CJK faces in the order tried for a reader of `locale` (a BCP 47 tag): the one
/// its language calls for first, then the rest in the order of a reader whose language calls for
/// none (Simplified Chinese first). A face's languages match as CSS's `:lang()` matches them,
/// whole subtags from the start, regardless of case; where several faces' do, the last in that
/// order wins, as the TypeScript client's later `:lang()` rule does.
pub fn han_order(locale: &str) -> Vec<Han> {
    let faces = &*FALLBACK_FONTS;
    let matches = |range: &str| {
        let (range, locale) = (range.to_ascii_lowercase(), locale.to_ascii_lowercase());
        locale == range
            || locale
                .strip_prefix(&range)
                .is_some_and(|rest| rest.starts_with('-'))
    };
    let first = faces.han.iter().copied().rev().find(|han| {
        faces
            .han_languages
            .get(han)
            .is_some_and(|ranges| ranges.iter().any(|range| matches(range)))
    });
    first
        .into_iter()
        .chain(faces.han.iter().copied().filter(|han| Some(*han) != first))
        .collect()
}

/// Both faces, upright and italic.
const FACES: [&[u8]; 4] = [
    include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf"),
    include_bytes!("../../../fonts/inclusivesans/InclusiveSans-Italic[wght].ttf"),
    include_bytes!("../../../fonts/intelonemono/IntelOneMono[wght].ttf"),
    include_bytes!("../../../fonts/intelonemono/IntelOneMono-Italic[wght].ttf"),
];

/// Both faces, upright and italic, as a text system's `add_fonts` takes them.
pub fn faces() -> Vec<Cow<'static, [u8]>> {
    FACES.iter().map(|face| Cow::Borrowed(*face)).collect()
}

/// Adds the faces to the text system, and the faces the TypeScript client falls back to where the
/// text system reads them (`bundled`), and sets the theme's families to them. Called before any
/// window opens: GPUI panics on the first line it lays out in a family it cannot find. Fails
/// where the faces to fall back to cannot all be found, naming where it looked.
pub fn install(cx: &mut App) -> Result<(), String> {
    cx.text_system()
        .add_fonts(faces())
        .map_err(|error| format!("Aspen's fonts did not load: {error}"))?;
    #[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
    add_bundled(|faces| cx.text_system().add_lazy_fonts(faces))?;
    Theme::update(cx, |theme| {
        theme.font_family = TEXT_FAMILY.into();
        theme.mono_font_family = CODE_FAMILY.into();
    });
    Ok(())
}

/// Gives a text system the faces the TypeScript client ships through `add` (its
/// `add_lazy_fonts`), where it reads faces so, reading them first where no text system was given
/// them yet. Fails where they cannot all be found, naming where it looked; [`face`] and
/// [`fall_back`] name them from then on.
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
pub fn add_bundled(add: impl Fn(Vec<gpui_kit::LazyFont>) -> bool) -> Result<(), String> {
    if !add(Vec::new()) {
        return Ok(());
    }
    let (_, faces) = match BUNDLE.get() {
        Some(bundle) => bundle,
        None => {
            let read = bundled::read(&bundled::Roots::find()?)?;
            BUNDLE.get_or_init(|| read)
        }
    };
    add(faces.clone());
    Ok(())
}

/// Falls back to the families of [`before_han`] and the regional CJK faces in all of `window`'s
/// text, the overlays gpui-kit draws beside the app's view included. Called as the window is
/// drawn, so it follows the language shown.
pub fn fall_back(window: &mut Window) {
    window.set_base_text_style(TextStyleRefinement {
        font_fallbacks: Some(fallbacks()),
        ..Default::default()
    });
}

/// `family` with the families of [`before_han`] and the regional CJK faces behind it, for text
/// whose runs name their own font, which the window's base style (`fall_back`) does not reach.
pub fn face(family: &'static str) -> Font {
    face_for(family, &shown_locale())
}

/// Aspen's text face with emoji drawn at the text's own size rather than larger, as among words,
/// for what is sized for the glyph as drawn at its font size: the emoji picker's cells and a
/// reaction's emoji.
pub fn emoji_unscaled() -> Font {
    let font = face(TEXT_FAMILY);
    #[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
    if BUNDLE.get().is_some()
        && let Some(fallbacks) = &font.fallbacks
    {
        return Font {
            fallbacks: Some(FontFallbacks::from_fonts(
                std::iter::once(bundled::EMOJI_UNSCALED_FAMILY.to_owned())
                    .chain(fallbacks.fallback_list().iter().cloned())
                    .collect(),
            )),
            ..font
        };
    }
    font
}

/// [`face`] for a reader of `locale` rather than the language Aspen is shown in.
pub fn face_for(family: &'static str, locale: &str) -> Font {
    Font {
        fallbacks: Some(fallbacks_for(locale)),
        ..gpui_kit::font(family)
    }
}

fn shown_locale() -> String {
    aspen_client_core::i18n::shown().locale
}

fn fallbacks() -> FontFallbacks {
    fallbacks_for(&shown_locale())
}

/// The families text falls back to for a reader of `locale`: the ones `bundled` registers where
/// it does, else [`FALLBACK_FAMILIES`], then the regional CJK faces in [`han_order`].
fn fallbacks_for(locale: &str) -> FontFallbacks {
    let before_han: Vec<String> = before_han();
    FontFallbacks::from_fonts(
        before_han
            .into_iter()
            .chain(
                han_order(locale)
                    .into_iter()
                    .map(|han| han.family().to_owned()),
            )
            .collect(),
    )
}

/// The faces the TypeScript client ships, as [`add_bundled`] gave them to a text system; none
/// before it has.
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
pub fn bundled_faces() -> &'static [gpui_kit::LazyFont] {
    BUNDLE.get().map_or(&[], |(_, faces)| faces)
}

/// The families tried before the regional CJK faces.
pub fn before_han() -> Vec<String> {
    #[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
    if let Some((bundle, _)) = BUNDLE.get() {
        return bundle.before_han.clone();
    }
    FALLBACK_FAMILIES.map(str::to_owned).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{FontRun, PlatformTextSystem, font, px};
    use gpui_renderer_wgpu::CosmicTextSystem;
    use std::path::Path;

    /// Without the system's fonts, as on the web, where a missing family is a panic.
    #[test]
    fn both_families_draw_from_the_bundled_faces_alone() {
        draws(CosmicTextSystem::new_without_system_fonts(TEXT_FAMILY));
    }

    /// With the system's fonts, as on Linux, where text a family's face cannot draw is drawn in
    /// another family without a word.
    #[test]
    fn both_families_draw_beside_the_systems_fonts() {
        draws(CosmicTextSystem::new("Noto Sans"));
    }

    /// Emoji are drawn in colour, by the COLRv1 face the TypeScript client ships, where Linux's
    /// own fallback would draw some of them in DejaVu Sans's outlines.
    #[test]
    fn emoji_fall_back_to_the_colour_face() {
        let text_system = bundled_text_system();
        let id = text_system.font_id(&face(TEXT_FAMILY)).unwrap();
        for text in ["😀", "🙂", "❤\u{fe0f}", "❤", "👍🏽", "👩\u{200d}👩\u{200d}👧"]
        {
            let line = text_system.layout_line(
                text,
                px(16.),
                &[FontRun {
                    len: text.len(),
                    font_id: id,
                }],
            );
            assert!(!line.runs.is_empty(), "{text:?} drew nothing");
            for run in &line.runs {
                assert_eq!(
                    text_system.face_source(run.font_id).unwrap().family,
                    bundled::EMOJI_FAMILY,
                    "{text:?}"
                );
                for glyph in &run.glyphs {
                    assert!(glyph.is_emoji, "{text:?} was drawn in a monochrome face");
                }
            }
        }
    }

    /// Emoji among words are drawn `emojiScale` times the text's size, and those in a box sized
    /// for the glyph (`emoji_unscaled`) at the text's own, from the same colour face.
    #[test]
    fn emoji_in_a_box_of_their_own_are_drawn_at_the_texts_size() {
        let text_system = bundled_text_system();
        let width = |font: &Font, family: &str| {
            let id = text_system.font_id(font).unwrap();
            let line = text_system.layout_line(
                "😀",
                px(16.),
                &[FontRun {
                    len: "😀".len(),
                    font_id: id,
                }],
            );
            assert_eq!(line.runs.len(), 1);
            assert_eq!(
                text_system
                    .face_source(line.runs[0].font_id)
                    .unwrap()
                    .family,
                family
            );
            assert!(line.runs[0].glyphs[0].is_emoji);
            line.width
        };
        let among_words = width(&face(TEXT_FAMILY), bundled::EMOJI_FAMILY);
        let unscaled = width(&emoji_unscaled(), bundled::EMOJI_UNSCALED_FAMILY);
        let scale = FALLBACK_FONTS.emoji_scale;
        assert!(scale > 1.);
        assert!(
            (among_words / unscaled - scale).abs() < 0.01,
            "{among_words:?} among words against {unscaled:?} in a box of their own"
        );
    }

    /// A text system over the system's faces, as on Linux, given Aspen's own and the bundle's.
    fn bundled_text_system() -> CosmicTextSystem {
        let text_system = CosmicTextSystem::new("IBM Plex Sans");
        text_system.add_fonts(faces()).unwrap();
        add_bundled(|faces| text_system.add_lazy_fonts(faces))
            .expect("run `pnpm install` in client/");
        text_system
    }

    /// Each script is drawn from the slice of the face the TypeScript client draws it from, read
    /// once the text needs it, never from the system's face of the same name.
    #[test]
    fn scripts_are_drawn_from_the_bundled_slices() {
        let text_system = bundled_text_system();
        for (text, locale, family) in [
            ("Привет", "en", "Aspen Noto Sans Variable"),
            ("Hello", "en", TEXT_FAMILY),
            ("नमस्ते", "en", "Aspen Noto Sans Variable"),
            ("مرحبا", "en", "Aspen Noto Sans Arabic Variable"),
            ("สวัสดี", "en", "Aspen Noto Sans Thai Variable"),
            ("ᠮᠣᠩᠭᠣᠯ", "en", "Aspen Noto Sans Mongolian"),
            ("བོད", "en", "Aspen Noto Serif Tibetan Variable"),
            ("漢字", "en", "Aspen Noto Sans SC Variable"),
            ("漢字", "ja", "Aspen Noto Sans JP Variable"),
            ("한국어", "en", "Aspen Noto Sans KR Variable"),
        ] {
            let id = text_system.font_id(&face_for(TEXT_FAMILY, locale)).unwrap();
            let line = text_system.layout_line(
                text,
                px(16.),
                &[FontRun {
                    len: text.len(),
                    font_id: id,
                }],
            );
            assert!(!line.runs.is_empty(), "{text:?} drew nothing");
            for run in &line.runs {
                assert_eq!(
                    text_system.face_source(run.font_id).unwrap().family,
                    family,
                    "{text:?} for {locale}"
                );
                for glyph in &run.glyphs {
                    assert_ne!(glyph.id.0, 0, "{text:?} drew .notdef");
                }
            }
        }
    }

    /// Text in each family, Latin with its diacritics and Vietnamese among it, is shaped by that
    /// family's own face, never a fallback.
    fn draws(text_system: CosmicTextSystem) {
        text_system.add_fonts(faces()).unwrap();
        let text = "Sign in 0O1lI Māori Łódź Tiếng Việt";
        for family in [TEXT_FAMILY, CODE_FAMILY] {
            let id = text_system.font_id(&font(family)).unwrap();
            let line = text_system.layout_line(
                text,
                px(16.),
                &[FontRun {
                    len: text.len(),
                    font_id: id,
                }],
            );
            for run in &line.runs {
                assert_eq!(
                    run.font_id, id,
                    "{family} drew part of {text:?} in another face"
                );
            }
        }
    }

    /// The TypeScript client draws the same releases, from Fontsource's slices of google/fonts'
    /// files; a bumped Fontsource package fails here until `faces.py` fetches its release.
    #[test]
    fn the_faces_are_the_release_the_typescript_client_bundles() {
        let fontsource = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/app/node_modules/@fontsource-variable");
        let slices = [
            "inclusive-sans/files/inclusive-sans-latin-wght-normal.woff2",
            "inclusive-sans/files/inclusive-sans-latin-wght-italic.woff2",
            "intel-one-mono/files/intel-one-mono-latin-wght-normal.woff2",
            "intel-one-mono/files/intel-one-mono-latin-wght-italic.woff2",
        ];
        for (face, slice) in FACES.iter().zip(slices) {
            let woff2 = std::fs::read(fontsource.join(slice))
                .unwrap_or_else(|e| panic!("{slice}: {e}. Run `pnpm install` in client/."));
            let slice_face = wuff::decompress_woff2(&woff2).unwrap();
            assert_eq!(version(face), version(&slice_face), "{slice}");
        }
    }

    /// The face's version string (name ID 5).
    fn version(face: &[u8]) -> String {
        let face = ttf_parser::Face::parse(face, 0).unwrap();
        face.names()
            .into_iter()
            .find(|name| name.name_id == ttf_parser::name_id::VERSION && name.is_unicode())
            .and_then(|name| name.to_string())
            .expect("a version string")
    }
}
