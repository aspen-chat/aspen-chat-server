//! Aspen's text and code faces, bundled into every build, and the theme set to them, as the
//! TypeScript client sets `--font-sans` and `--font-mono`. The faces are google/fonts' whole
//! variable files (`client/gpui/fonts/`, fetched by `faces.py`), one per family and slant.
//!
//! What they do not draw falls back, where the build draws and credits them
//! ([`aspen_attributions::draws_fallback_fonts`]: Linux, FreeBSD, and macOS), to the faces the
//! TypeScript client ships, read as it reads them (`bundled`), and elsewhere to the system's Noto
//! faces; code to the system's monospace faces first ([`system_monospace`]). On Linux, FreeBSD,
//! and macOS, and in a browser, the reader may choose a family of their own for either (`library`,
//! `section`), drawn ahead of Aspen's face, which with the rest of the stack still draws what the
//! chosen family lacks ([`font_for`]).

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
pub mod bundled;
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod fontsource;
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "macos",
    target_family = "wasm"
))]
pub mod library;
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "macos",
    target_family = "wasm"
))]
pub mod section;

#[allow(
    dead_code,
    reason = "the web build has the listing, and the phones only its families' order"
)]
mod shipped;
#[cfg(target_family = "wasm")]
pub mod web;

pub use aspen_client_core::font_library::FontRole;
use aspen_client_core::plugin_view::FallbackFaces;
use aspen_embed_shell::Face;
use gpui_kit::component::Theme;
use gpui_kit::{
    App, Font, FontFallbacks, Global, SharedString, Styled, Subscription, Task,
    TextStyleRefinement, Window,
};
pub use shipped::Han;
use shipped::{FALLBACK_FONTS, Families};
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
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static BUNDLE: std::sync::OnceLock<(Families, Vec<gpui_kit::LazyFont>)> =
    std::sync::OnceLock::new();

impl Han {
    /// The family the face is drawn from: the one `bundled` registers where it does, else the
    /// system's, as Linux's `fonts-noto-cjk` names it.
    pub fn family(self) -> &'static str {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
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
}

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
/// build credits them ([`aspen_attributions::draws_fallback_fonts`], `bundled`), and sets the
/// theme's families to them. Called before any window opens: GPUI panics on the first line it
/// lays out in a family it cannot find. Fails where the faces to fall back to cannot all be found,
/// naming where it looked.
pub fn install(cx: &mut App) -> Result<(), String> {
    cx.text_system()
        .add_fonts(faces())
        .map_err(|error| format!("Aspen's fonts did not load: {error}"))?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if aspen_attributions::draws_fallback_fonts(target_os()) {
        #[cfg(target_family = "wasm")]
        web::tell(cx);
        add_bundled(|faces| cx.text_system().add_lazy_fonts(faces))?;
    }
    Theme::update(cx, |theme| {
        theme.font_family = TEXT_FAMILY.into();
        theme.mono_font_family = CODE_FAMILY.into();
    });
    Ok(())
}

/// The system this build is for, as Cargo names it, which names a browser `unknown` where
/// `std::env::consts::OS` names none.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn target_os() -> &'static str {
    if cfg!(target_family = "wasm") {
        "unknown"
    } else {
        std::env::consts::OS
    }
}

/// Gives a text system the faces the TypeScript client ships through `add` (its
/// `add_lazy_fonts`), reading them first where no text system was given them yet. Fails where
/// they cannot all be found, naming where it looked, and where the text system reads no lazy
/// faces, which would leave the faces credited but never drawn; [`font_for`] and [`fall_back`] name
/// them from then on.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn add_bundled(add: impl Fn(Vec<gpui_kit::LazyFont>) -> bool) -> Result<(), String> {
    if !add(Vec::new()) {
        return Err(format!(
            "{}'s text system reads no lazy faces, so it cannot draw the fallback faces this \
             build credits (aspen_attributions::draws_fallback_fonts)",
            target_os()
        ));
    }
    let (_, faces) = match BUNDLE.get() {
        Some(bundle) => bundle,
        None => {
            #[cfg(not(target_family = "wasm"))]
            let read = bundled::read(&bundled::Roots::find()?)?;
            #[cfg(target_family = "wasm")]
            let read = web::read()?;
            BUNDLE.get_or_init(|| read)
        }
    };
    add(faces.clone());
    Ok(())
}

/// The families the reader chose on this install, by the alias each is registered under
/// (`library`); `None` where Aspen's own face is used. Set before any window opens and whenever
/// the reader chooses (`library::choose`).
#[derive(Default)]
struct Chosen {
    text: Option<SharedString>,
    code: Option<SharedString>,
}

impl Global for Chosen {}

/// The family chosen for `role`, by its alias, where one is.
pub fn chosen(role: FontRole, cx: &App) -> Option<SharedString> {
    let chosen = cx.try_global::<Chosen>()?;
    match role {
        FontRole::Text => chosen.text.clone(),
        FontRole::Code => chosen.code.clone(),
    }
}

/// Runs `changed` whenever a family is chosen, or Aspen's own again.
pub fn observe_chosen(cx: &mut App, changed: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<Chosen>(changed)
}

/// The files of the faces the reader chose for text and for code, read off the main thread, for a
/// page that cannot read the library (a plugin's view); none where this build keeps no library.
pub fn chosen_faces(cx: &App) -> Task<Vec<Face>> {
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos",
        target_family = "wasm"
    ))]
    {
        let aliases: Vec<_> = FontRole::ALL
            .into_iter()
            .filter_map(|role| chosen(role, cx))
            .collect();
        library::faces_under(&aliases, cx)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos",
        target_family = "wasm"
    )))]
    {
        let _ = cx;
        Task::ready(Vec::new())
    }
}

/// Draws `role`'s text in the family registered as `alias`, or in Aspen's own face where `None`,
/// and redraws every window. The theme's families follow, so gpui-kit's own text does too.
pub fn set_chosen(role: FontRole, alias: Option<SharedString>, cx: &mut App) {
    let chosen = cx.default_global::<Chosen>();
    let slot = match role {
        FontRole::Text => &mut chosen.text,
        FontRole::Code => &mut chosen.code,
    };
    if *slot == alias {
        return;
    }
    *slot = alias.clone();
    let family = alias.unwrap_or_else(|| own_family(role).into());
    Theme::update(cx, |theme| match role {
        FontRole::Text => theme.font_family = family,
        FontRole::Code => theme.mono_font_family = family,
    });
    cx.refresh_windows();
}

/// Aspen's own family for `role`.
pub fn own_family(role: FontRole) -> &'static str {
    match role {
        FontRole::Text => TEXT_FAMILY,
        FontRole::Code => CODE_FAMILY,
    }
}

/// Falls back, in all of `window`'s text, to what [`text`] falls back to: the overlays gpui-kit
/// draws beside the app's view included. Called as the window is drawn, so it follows the
/// language shown and the family chosen.
pub fn fall_back(window: &mut Window, cx: &App) {
    window.set_base_text_style(TextStyleRefinement {
        font_fallbacks: text(cx).fallbacks,
        ..Default::default()
    });
}

/// The font of text: the family chosen for it, or Aspen's text face, with what it lacks drawn by
/// the faces [`font_for`] names. For runs that name their own font, which the window's base style
/// (`fall_back`) does not reach.
pub fn text(cx: &App) -> Font {
    font_for(
        FontRole::Text,
        chosen(FontRole::Text, cx).as_deref(),
        &shown_locale(),
    )
}

/// The font of code, as [`text`] is of text.
pub fn code(cx: &App) -> Font {
    font_for(
        FontRole::Code,
        chosen(FontRole::Code, cx).as_deref(),
        &shown_locale(),
    )
}

/// Sets an element's text in the code font ([`code`]), keeping the weight and slant it inherits.
pub trait CodeFont: Styled + Sized {
    fn code_font(mut self, cx: &App) -> Self {
        let Font {
            family, fallbacks, ..
        } = code(cx);
        let style = self.text_style();
        style.font_family = Some(family);
        style.font_fallbacks = fallbacks;
        self
    }
}

impl<E: Styled> CodeFont for E {}

/// Spaces an element's letters apart as the TypeScript client's Tailwind classes do, by the share
/// of the text's size each letter takes after it (the gpui fork's `Styled::letter_spacing`).
pub trait Tracking: Styled + Sized {
    /// `tracking-wide`: small capitals' labels and headings.
    fn tracking_wide(self) -> Self {
        self.letter_spacing(0.025)
    }

    /// `tracking-widest`: a code read or typed a character at a time.
    fn tracking_widest(self) -> Self {
        self.letter_spacing(0.1)
    }
}

impl<E: Styled> Tracking for E {}

/// The font of `role`'s text where `chosen` (an alias) is chosen, for a reader of `locale`, as
/// the TypeScript client's `--font-sans` and `--font-mono` stacks list them: the chosen family,
/// then Aspen's own face, so a chosen family never changes which face draws what it lacks; for
/// text, then [`before_han`]; for code, the colour emoji face, then the system's monospace faces
/// ([`system_monospace`]) before the proportional Noto faces of [`before_han`]; then the regional
/// CJK faces in [`han_order`].
pub fn font_for(role: FontRole, chosen: Option<&str>, locale: &str) -> Font {
    let own = own_family(role);
    let before_han = before_han();
    let emoji = emoji_family();
    let middle: Vec<String> = match role {
        FontRole::Text => before_han,
        FontRole::Code => std::iter::once(emoji.to_owned())
            .chain(system_monospace().iter().cloned())
            .chain(before_han.into_iter().filter(|family| family != emoji))
            .collect(),
    };
    let fallbacks = chosen
        .map(|_| own.to_owned())
        .into_iter()
        .chain(middle)
        .chain(
            han_order(locale)
                .into_iter()
                .map(|han| han.family().to_owned()),
        )
        .collect();
    Font {
        fallbacks: Some(FontFallbacks::from_fonts(fallbacks)),
        ..gpui_kit::font(SharedString::from(chosen.unwrap_or(own).to_owned()))
    }
}

/// [`text`] with emoji drawn at the text's own size rather than larger, as among words, for what
/// is sized for the glyph as drawn at its font size: the emoji picker's cells and a reaction's
/// emoji.
pub fn emoji_unscaled(cx: &App) -> Font {
    unscaled(text(cx))
}

/// `font` with the colour emoji face drawn at the text's own size first among its fallbacks,
/// where the bundle registers that face.
fn unscaled(font: Font) -> Font {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if BUNDLE.get().is_some()
        && let Some(fallbacks) = &font.fallbacks
    {
        return Font {
            fallbacks: Some(FontFallbacks::from_fonts(
                std::iter::once(shipped::EMOJI_UNSCALED_FAMILY.to_owned())
                    .chain(fallbacks.fallback_list().iter().cloned())
                    .collect(),
            )),
            ..font
        };
    }
    font
}

/// The faces a plugin's view draws each script in, which its deployment's `view-fonts.css` names as
/// Fontsource does: those this build registers, so none where it reads the system's.
pub fn view_fallbacks() -> FallbackFaces {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some((bundle, _)) = BUNDLE.get() {
        return served_names(bundle, &shown_locale());
    }
    FallbackFaces::default()
}

/// `families` by Fontsource's names, for a reader of `locale`, without Noto Sans and the emoji
/// face, which have places of their own in a view's stacks.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn served_names(families: &Families, locale: &str) -> FallbackFaces {
    let served = |family: &String| {
        family
            .strip_prefix(shipped::REGISTERED)
            .unwrap_or(family)
            .to_owned()
    };
    FallbackFaces {
        scripts: families
            .before_han
            .iter()
            .filter(|family| *family != shipped::EMOJI_FAMILY)
            .map(served)
            .filter(|family| family != "Noto Sans Variable")
            .collect(),
        han: han_order(locale)
            .iter()
            .filter_map(|han| families.han.get(han))
            .map(served)
            .collect(),
    }
}

/// How many times the text's size emoji among words are drawn at, which a community's own emoji
/// among them grow by too (`custom_emoji`), as the TypeScript client's `--emoji-scale`.
pub fn emoji_scale() -> f32 {
    FALLBACK_FONTS.emoji_scale
}

fn shown_locale() -> String {
    aspen_client_core::i18n::shown().locale
}

/// The colour emoji face's family: the one `bundled` registers where it does, else the
/// system's.
pub fn emoji_family() -> &'static str {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if BUNDLE.get().is_some() {
        return shipped::EMOJI_FAMILY;
    }
    FALLBACK_FAMILIES[1]
}

/// The system's monospace families, which code falls back to before the proportional Noto faces,
/// as the TypeScript client's `ui-monospace, SFMono-Regular, Menlo, Consolas` do where a browser
/// knows them. On Linux and FreeBSD, the family fontconfig resolves `monospace` to, as the
/// desktop's settings choose it; elsewhere the platform's own, which a system without passes over.
/// On Apple's systems that is SF Mono as the system's monospaced face (what
/// `NSFont.monospacedSystemFont` gives, and what a browser draws `ui-monospace` in), whose file
/// (`SFNSMono.ttf`) names its family `.SF NS Mono`, since SF Mono is installed under its own name
/// only beside Xcode or Terminal, and then Menlo.
pub fn system_monospace() -> &'static [String] {
    static FAMILIES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FAMILIES.get_or_init(|| {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            fontconfig_monospace().into_iter().collect()
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            vec![".SF NS Mono".to_owned(), "Menlo".to_owned()]
        }
        #[cfg(target_os = "windows")]
        {
            vec!["Consolas".to_owned()]
        }
        #[cfg(target_os = "android")]
        {
            vec!["Droid Sans Mono".to_owned()]
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "freebsd",
            target_os = "macos",
            target_os = "ios",
            target_os = "windows",
            target_os = "android"
        )))]
        {
            Vec::new()
        }
    })
}

/// The family of the face fontconfig matches `monospace` to, named as the text system names it
/// (`family_name`); `None` where fontconfig matches nothing or the face cannot be read.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn fontconfig_monospace() -> Option<String> {
    use font_kit::handle::Handle;
    let source = font_kit::sources::fontconfig::FontconfigSource::new();
    let family = source.select_family_by_name("monospace").ok()?;
    family.fonts().iter().find_map(|handle| match handle {
        Handle::Path { path, font_index } => {
            let bytes = std::fs::read(path).ok()?;
            family_name(&ttf_parser::Face::parse(&bytes, *font_index).ok()?)
        }
        Handle::Memory { bytes, font_index } => {
            family_name(&ttf_parser::Face::parse(bytes, *font_index).ok()?)
        }
        Handle::Native { .. } => None,
    })
}

/// A face's family as the desktop's text system (fontdb) names it: its typographic family (name
/// ID 16) where it has one, else its family (name ID 1), in US English where written so.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn family_name(face: &ttf_parser::Face) -> Option<String> {
    use ttf_parser::{PlatformId, name_id};
    let names = face.names();
    let of = |id: u16| {
        let named: Vec<_> = names
            .into_iter()
            .filter(|name| name.name_id == id && name.is_unicode())
            .collect();
        let english = named
            .iter()
            .find(|name| name.platform_id == PlatformId::Windows && name.language_id == 0x0409);
        english
            .or(named.first())
            .and_then(|name| name.to_string())
            .filter(|name| !name.trim().is_empty())
    };
    of(name_id::TYPOGRAPHIC_FAMILY).or_else(|| of(name_id::FAMILY))
}

/// The faces the TypeScript client ships, as [`add_bundled`] gave them to a text system; none
/// before it has.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn bundled_faces() -> &'static [gpui_kit::LazyFont] {
    BUNDLE.get().map_or(&[], |(_, faces)| faces)
}

/// The families tried before the regional CJK faces.
pub fn before_han() -> Vec<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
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

    /// A name no `@font-face` of the deployment's stylesheet has is passed over by a browser without
    /// a word, its script then drawn in whatever the system has.
    #[test]
    fn a_view_falls_back_to_every_script_by_fontsources_names() {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app");
        let shipped::Shipped { families, .. } = shipped::read(
            &app.join("node_modules"),
            &app.join("fonts/noto-color-emoji"),
        )
        .expect("run `pnpm install` in client/");
        // `fallbackFonts.json` names a family by its script's part of Fontsource's id, which is the
        // family's name in lower case with no word for variable files.
        let id = |name: &String| {
            let name = name.strip_suffix(" Variable").unwrap_or(name);
            name.trim_start_matches("Noto Sans ")
                .trim_start_matches("Noto Serif ")
                .to_lowercase()
                .replace(' ', "-")
        };
        let faces = &*FALLBACK_FONTS;
        let told = served_names(&families, "ja");
        assert_eq!(
            told.scripts.iter().map(id).collect::<Vec<_>>(),
            [&faces.variable, &faces.r#static, &faces.serif_variable]
                .into_iter()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
        );
        assert_eq!(told.han.len(), faces.han.len());
        assert_eq!(
            told.han[..2],
            ["Noto Sans JP Variable", "Noto Sans SC Variable"]
        );
    }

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
        let id = text_system.font_id(&text_font("en")).unwrap();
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
                    shipped::EMOJI_FAMILY,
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
        let among_words = width(&text_font("en"), shipped::EMOJI_FAMILY);
        let unscaled = width(&unscaled(text_font("en")), shipped::EMOJI_UNSCALED_FAMILY);
        let scale = FALLBACK_FONTS.emoji_scale;
        assert!(scale > 1.);
        assert!(
            (among_words / unscaled - scale).abs() < 0.01,
            "{among_words:?} among words against {unscaled:?} in a box of their own"
        );
    }

    /// Aspen's text face, none chosen, for a reader of `locale`.
    fn text_font(locale: &str) -> Font {
        font_for(FontRole::Text, None, locale)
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
            // A mark on a space, which the slice's range leaves out.
            (" \u{6db}", "en", "Aspen Noto Sans Arabic Variable"),
            ("สวัสดี", "en", "Aspen Noto Sans Thai Variable"),
            ("ᠮᠣᠩᠭᠣᠯ", "en", "Aspen Noto Sans Mongolian"),
            ("བོད", "en", "Aspen Noto Serif Tibetan Variable"),
            ("漢字", "en", "Aspen Noto Sans SC Variable"),
            ("漢字", "ja", "Aspen Noto Sans JP Variable"),
            ("한국어", "en", "Aspen Noto Sans KR Variable"),
        ] {
            let id = text_system.font_id(&text_font(locale)).unwrap();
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
