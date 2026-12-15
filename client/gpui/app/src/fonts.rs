//! Aspen's text and code faces, bundled into every build, and the theme set to them, as the
//! TypeScript client sets `--font-sans` and `--font-mono`. The faces are google/fonts' whole
//! variable files (`client/gpui/fonts/`, fetched by `faces.py`), one per family and slant.

use gpui_kit::component::Theme;
use gpui_kit::{App, Font, FontFallbacks, TextStyleRefinement, Window};
use std::borrow::Cow;

/// The family of Aspen's text face.
pub const TEXT_FAMILY: &str = "Inclusive Sans";
/// The family of Aspen's code face.
pub const CODE_FAMILY: &str = "Intel One Mono";

/// The families drawing what Aspen's faces lack, in the order tried, as the TypeScript client's
/// `--font-sans` and `--font-mono` stacks do: Noto Sans, then the colour emoji face, then the
/// regional CJK faces in [`han_order`] for the language shown. A family the system does not have
/// is passed over. Where the platform's own fallback chooses instead, Linux draws emoji from the
/// first face covering them, DejaVu Sans's black outlines among them, ahead of Noto Color Emoji,
/// and Han characters from the regional face of the system's own language.
pub const FALLBACK_FAMILIES: [&str; 2] = ["Noto Sans", "Noto Color Emoji"];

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
    /// The family of the face, as Linux's `fonts-noto-cjk` names it.
    pub fn family(self) -> &'static str {
        match self {
            Han::Sc => "Noto Sans CJK SC",
            Han::Tc => "Noto Sans CJK TC",
            Han::Hk => "Noto Sans CJK HK",
            Han::Jp => "Noto Sans CJK JP",
            Han::Kr => "Noto Sans CJK KR",
        }
    }
}

/// The regional faces and the languages that put each first, read from the file the TypeScript
/// client's stylesheets are written from, so both clients choose alike.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct HanFaces {
    han: Vec<Han>,
    han_languages: std::collections::BTreeMap<Han, Vec<String>>,
}

static HAN_FACES: std::sync::LazyLock<HanFaces> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../packages/app/fallbackFonts.json"))
        .expect("fallbackFonts.json names its regional faces")
});

/// The regional CJK faces in the order tried for a reader of `locale` (a BCP 47 tag): the one
/// its language calls for first, then the rest in the order of a reader whose language calls for
/// none (Simplified Chinese first). A face's languages match as CSS's `:lang()` matches them,
/// whole subtags from the start, regardless of case; where several faces' do, the last in that
/// order wins, as the TypeScript client's later `:lang()` rule does.
pub fn han_order(locale: &str) -> Vec<Han> {
    let faces = &*HAN_FACES;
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
    include_bytes!("../../fonts/inclusivesans/InclusiveSans[wght].ttf"),
    include_bytes!("../../fonts/inclusivesans/InclusiveSans-Italic[wght].ttf"),
    include_bytes!("../../fonts/intelonemono/IntelOneMono[wght].ttf"),
    include_bytes!("../../fonts/intelonemono/IntelOneMono-Italic[wght].ttf"),
];

/// Both faces, upright and italic, as a text system's `add_fonts` takes them.
pub fn faces() -> Vec<Cow<'static, [u8]>> {
    FACES.iter().map(|face| Cow::Borrowed(*face)).collect()
}

/// Adds the faces to the text system and sets the theme's families to them. Called before any
/// window opens: GPUI panics on the first line it lays out in a family it cannot find.
pub fn install(cx: &mut App) -> Result<(), String> {
    cx.text_system()
        .add_fonts(faces())
        .map_err(|error| format!("Aspen's fonts did not load: {error}"))?;
    Theme::update(cx, |theme| {
        theme.font_family = TEXT_FAMILY.into();
        theme.mono_font_family = CODE_FAMILY.into();
    });
    Ok(())
}

/// Falls back to [`FALLBACK_FAMILIES`] and the regional CJK faces in all of `window`'s text, the
/// overlays gpui-kit draws beside the app's view included. Called as the window is drawn, so it
/// follows the language shown.
pub fn fall_back(window: &mut Window) {
    window.set_base_text_style(TextStyleRefinement {
        font_fallbacks: Some(fallbacks()),
        ..Default::default()
    });
}

/// `family` with [`FALLBACK_FAMILIES`] and the regional CJK faces behind it, for text whose runs
/// name their own font, which the window's base style (`fall_back`) does not reach.
pub fn face(family: &'static str) -> Font {
    face_for(family, &shown_locale())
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

fn fallbacks_for(locale: &str) -> FontFallbacks {
    FontFallbacks::from_fonts(
        FALLBACK_FAMILIES
            .into_iter()
            .chain(han_order(locale).into_iter().map(Han::family))
            .map(str::to_owned)
            .collect(),
    )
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

    /// Emoji are drawn in colour, by Noto Color Emoji through the chain, where Linux's own fallback would draw
    /// some of them in DejaVu Sans's outlines. CI installs the face (`fonts-noto-color-emoji`).
    #[test]
    fn emoji_fall_back_to_the_colour_face() {
        let text_system = CosmicTextSystem::new("Noto Sans");
        text_system.add_fonts(faces()).unwrap();
        assert!(
            text_system
                .all_font_names()
                .iter()
                .any(|name| name == FALLBACK_FAMILIES[1]),
            "Noto Color Emoji is installed (fonts-noto-color-emoji)"
        );
        let id = text_system.font_id(&face(TEXT_FAMILY)).unwrap();
        for text in ["😀", "🙂", "❤\u{fe0f}", "❤", "👍🏽"] {
            let line = text_system.layout_line(
                text,
                px(16.),
                &[FontRun {
                    len: text.len(),
                    font_id: id,
                }],
            );
            assert!(!line.runs.is_empty(), "{text:?} drew nothing");
            for glyph in line.runs.iter().flat_map(|run| &run.glyphs) {
                assert!(glyph.is_emoji, "{text:?} was drawn in a monochrome face");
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
