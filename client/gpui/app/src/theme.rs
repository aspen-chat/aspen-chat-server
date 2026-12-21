//! Aspen's colours. The palettes and their tokens are `styles.css`'s, read from the TypeScript
//! client at build time (`build.rs`), so both clients offer the same palettes in the same colours.
//! The reader's choices are stored under the TypeScript client's keys and names
//! (`theme/palettes.ts`).
//!
//! Views draw Aspen's own tokens through [`ActiveTokens`]; gpui-kit's components draw the theme
//! [`apply`] builds from the same tokens.

use crate::forced_colors::ForcedColors;
use aspen_client_core::net::Storage;
use gpui_kit::component::{Theme, ThemeConfig, ThemeConfigColors, ThemeMode};
use gpui_kit::{Anchor, App, Global, Rgba, SharedString, WindowAppearance};
use std::rc::Rc;

/// Whether a palette is drawn light or dark: the two halves of each `light-dark()` pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Light = 0,
    Dark = 1,
}

/// The palette's own contrast, or `data-contrast="more"`'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contrast {
    Standard = 0,
    More = 1,
}

include!(concat!(env!("OUT_DIR"), "/palettes.rs"));

impl Palette {
    pub fn named(name: &str) -> Option<Palette> {
        Palette::ALL
            .into_iter()
            .find(|palette| palette.name() == name)
    }
}

pub const PALETTE_KEY: &str = "aspen.palette";
pub const SCHEME_KEY: &str = "aspen.themeMode";
pub const CONTRAST_KEY: &str = "aspen.contrast";

/// Whether palettes are drawn light, dark, or as the system prefers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemeChoice {
    System,
    Light,
    Dark,
}

impl SchemeChoice {
    pub fn name(self) -> &'static str {
        match self {
            SchemeChoice::System => "system",
            SchemeChoice::Light => "light",
            SchemeChoice::Dark => "dark",
        }
    }

    fn named(name: &str) -> Option<SchemeChoice> {
        [
            SchemeChoice::System,
            SchemeChoice::Light,
            SchemeChoice::Dark,
        ]
        .into_iter()
        .find(|choice| choice.name() == name)
    }
}

/// Whether colours are drawn at their palette's contrast, at more, or as the system prefers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContrastChoice {
    System,
    Standard,
    More,
}

impl ContrastChoice {
    pub fn name(self) -> &'static str {
        match self {
            ContrastChoice::System => "system",
            ContrastChoice::Standard => "standard",
            ContrastChoice::More => "more",
        }
    }

    fn named(name: &str) -> Option<ContrastChoice> {
        [
            ContrastChoice::System,
            ContrastChoice::Standard,
            ContrastChoice::More,
        ]
        .into_iter()
        .find(|choice| choice.name() == name)
    }
}

/// What the reader chose. A stored value this build does not know reads as the default, as in
/// the TypeScript client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choices {
    pub palette: Palette,
    pub scheme: SchemeChoice,
    pub contrast: ContrastChoice,
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
            palette: Palette::DEFAULT,
            scheme: SchemeChoice::System,
            contrast: ContrastChoice::System,
        }
    }
}

impl Choices {
    pub fn stored(storage: &dyn Storage) -> Choices {
        let default = Choices::default();
        Choices {
            palette: storage
                .get(PALETTE_KEY)
                .and_then(|name| Palette::named(&name))
                .unwrap_or(default.palette),
            scheme: storage
                .get(SCHEME_KEY)
                .and_then(|name| SchemeChoice::named(&name))
                .unwrap_or(default.scheme),
            contrast: storage
                .get(CONTRAST_KEY)
                .and_then(|name| ContrastChoice::named(&name))
                .unwrap_or(default.contrast),
        }
    }

    pub fn store(&self, storage: &dyn Storage) {
        storage.set(PALETTE_KEY, self.palette.name());
        storage.set(SCHEME_KEY, self.scheme.name());
        storage.set(CONTRAST_KEY, self.contrast.name());
    }

    /// The scheme drawn in a window of this appearance.
    pub fn scheme(&self, appearance: WindowAppearance) -> Scheme {
        match self.scheme {
            SchemeChoice::Light => Scheme::Light,
            SchemeChoice::Dark => Scheme::Dark,
            SchemeChoice::System => match appearance {
                WindowAppearance::Light | WindowAppearance::VibrantLight => Scheme::Light,
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Scheme::Dark,
            },
        }
    }

    /// The contrast drawn where the system asks for `system` (`system_contrast`).
    pub fn contrast(&self, system: Contrast) -> Contrast {
        match self.contrast {
            ContrastChoice::System => system,
            ContrastChoice::Standard => Contrast::Standard,
            ContrastChoice::More => Contrast::More,
        }
    }
}

/// The colours being drawn.
pub struct Look {
    pub choices: Choices,
    pub scheme: Scheme,
    pub contrast: Contrast,
    /// The system's own colours, in place of the palette's (`forced_colors`).
    pub forced: Option<&'static Tokens>,
}

impl Global for Look {}

impl Look {
    pub fn tokens(&self) -> &'static Tokens {
        self.forced
            .unwrap_or_else(|| self.choices.palette.tokens(self.scheme, self.contrast))
    }

    /// Whether nothing is drawn faded, as what is not sent yet otherwise is: the reader asked for
    /// more contrast, or the system draws in its own colours.
    pub fn full_strength(&self) -> bool {
        self.contrast == Contrast::More || self.forced.is_some()
    }
}

/// Aspen's tokens for the colours being drawn, for views to draw with.
pub trait ActiveTokens {
    fn tokens(&self) -> &'static Tokens;
}

impl ActiveTokens for App {
    fn tokens(&self) -> &'static Tokens {
        self.global::<Look>().tokens()
    }
}

/// Draws `choices` in a window of `appearance`: sets the [`Look`] and gpui-kit's theme, and
/// redraws every window.
pub fn apply(choices: Choices, appearance: WindowAppearance, cx: &mut App) {
    let forced = cx.try_global::<ForcedColors>().and_then(|forced| forced.0);
    let look = Look {
        choices,
        scheme: match &forced {
            Some(forced) => forced.scheme,
            None => choices.scheme(appearance),
        },
        contrast: choices.contrast(
            cx.try_global::<crate::system_contrast::SystemContrast>()
                .map_or(Contrast::Standard, |system| system.0),
        ),
        forced: forced.map(|forced| forced.tokens),
    };
    cx.set_forced_highlight(forced.map(|forced| forced.highlight.into()));
    let config = Rc::new(kit_theme(
        look.tokens(),
        look.scheme,
        choices.palette,
        look.forced.is_some(),
    ));
    let chosen: gpui_kit::Hsla = look.tokens().accent_soft.into();
    cx.set_global(look);
    Theme::update(cx, |theme| {
        theme.apply_config(&config);
        // The kit draws a chosen row on a fifth of what a config gives.
        theme.list_active = chosen;
        theme.tokens.list_active = chosen.into();
        // Toasts drop in at the top of what shows them, in its middle (`Toasts.tsx`).
        theme.notification.placement = Anchor::TopCenter;
        // A sheet already stands below the title bar the app draws; the kit's own margin for
        // one would leave a strip above the sheet.
        theme.sheet.margin_top = gpui_kit::px(0.);
    });
}

fn hex(color: Rgba) -> Option<SharedString> {
    let channel = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(
        format!(
            "#{:02x}{:02x}{:02x}",
            channel(color.r),
            channel(color.g),
            channel(color.b)
        )
        .into(),
    )
}

/// How selected text is drawn, in the message box, in messages, and in every other field: on the
/// palette's full accent, in the ink accent buttons are drawn in, as a native text field draws
/// it. Links, tags, and code in a selection take that ink too. Under forced colours the accent
/// and its ink are the system's `Highlight` and `HighlightText` (`forced_colors`).
/// A row or a cell chosen in a list is not selected text: it is drawn on `accent_soft`, the kit
/// theme's `list_active`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    /// What the selection is drawn on, over a run's own background.
    pub ground: Rgba,
    /// What the selected glyphs, underlines, and strikethroughs are drawn in where they lie on
    /// the ground. What of a glyph reaches past it keeps the text's own colour.
    pub ink: Rgba,
}

/// [`Selection`] in `tokens`.
pub fn selection(tokens: &Tokens) -> Selection {
    Selection {
        ground: tokens.accent,
        ink: tokens.accent_contrast,
    }
}

/// WCAG's relative luminance of an sRGB colour.
pub(crate) fn luminance(color: Rgba) -> f32 {
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// WCAG's contrast ratio between two colours.
pub(crate) fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// gpui-kit's theme in Aspen's tokens, each component colour the token the TypeScript client
/// draws the same part with. Colours left unset take gpui-kit's derivations from these.
fn kit_theme(tokens: &Tokens, scheme: Scheme, palette: Palette, forced: bool) -> ThemeConfig {
    let mut colors = ThemeConfigColors::default();
    colors.background = hex(tokens.surface);
    colors.foreground = hex(tokens.ink);
    colors.border = hex(tokens.line);
    colors.input = hex(tokens.line);
    colors.input_background = hex(tokens.surface_raised);
    colors.ring = hex(tokens.accent);
    colors.caret = hex(tokens.ink);
    colors.selection = hex(selection(tokens).ground);
    colors.selection_foreground = hex(selection(tokens).ink);
    colors.link = hex(tokens.accent);
    colors.link_hover = hex(tokens.accent_strong);
    colors.link_active = hex(tokens.accent_strong);

    colors.primary = hex(tokens.accent);
    colors.primary_hover = hex(tokens.accent_strong);
    colors.primary_active = hex(tokens.accent_strong);
    colors.primary_foreground = hex(tokens.accent_contrast);
    colors.secondary = hex(tokens.surface_raised);
    colors.secondary_hover = hex(tokens.surface_hover);
    colors.secondary_active = hex(tokens.surface_hover);
    colors.secondary_foreground = hex(tokens.ink);
    // A button of no variant is a select's, and an outlined one any other plain button.
    colors.button = hex(tokens.surface);
    colors.button_hover = hex(tokens.surface);
    colors.button_active = hex(tokens.surface);
    // A danger button is filled, for what is about to be deleted or ended; one that would only
    // ask first is outlined, its label in the danger colour. The kit fades either's fill while
    // it is pointed at.
    colors.button_danger = hex(tokens.danger);
    colors.button_danger_hover = hex(tokens.danger);
    colors.button_danger_active = hex(tokens.danger);
    colors.button_danger_foreground = hex(tokens.accent_contrast);
    colors.danger = hex(tokens.danger);
    colors.danger_hover = hex(tokens.danger);
    colors.danger_active = hex(tokens.danger);
    colors.danger_foreground = hex(tokens.accent_contrast);
    colors.success = hex(tokens.online);
    colors.warning = hex(tokens.away);

    colors.muted = hex(tokens.surface_sunken);
    colors.muted_foreground = hex(tokens.ink_muted);
    colors.accent = hex(tokens.surface_hover);
    colors.accent_foreground = hex(tokens.ink);
    colors.popover = hex(tokens.surface_raised);
    colors.popover_foreground = hex(tokens.ink);
    // What dims the page beneath a dialog, a sheet, or a drawer.
    colors.overlay = Some("#00000066".into());
    colors.list = hex(tokens.surface_raised);
    colors.list_hover = hex(tokens.surface_hover);
    colors.list_active = hex(tokens.accent_soft);
    colors.list_active_border = hex(tokens.accent);
    colors.sidebar = hex(tokens.surface_raised);
    colors.sidebar_foreground = hex(tokens.ink);
    colors.sidebar_border = hex(tokens.line);
    colors.sidebar_accent = hex(tokens.surface_hover);
    colors.sidebar_accent_foreground = hex(tokens.ink);
    colors.sidebar_primary = hex(tokens.accent);
    colors.sidebar_primary_foreground = hex(tokens.accent_contrast);
    colors.skeleton = hex(tokens.surface_hover);
    colors.scrollbar_thumb = hex(tokens.ink_faint);
    colors.chart_1 = hex(tokens.chart_1);
    colors.chart_2 = hex(tokens.chart_2);
    colors.chart_3 = hex(tokens.chart_3);

    let mut config = ThemeConfig::default();
    config.name = palette.name().into();
    config.mode = match scheme {
        // The kit mixes greys for parts of a dark theme, which forced colours have none of.
        _ if forced => ThemeMode::Light,
        Scheme::Light => ThemeMode::Light,
        Scheme::Dark => ThemeMode::Dark,
    };
    config.colors = colors;
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_client_core::net::MemoryStorage;

    /// `styles.css` promises every ink 4.5:1 on each surface text is drawn on, in every palette,
    /// scheme, and contrast. Held here too, since the more-contrast colours are mixed by this
    /// crate's build rather than the browser.
    #[test]
    fn every_ink_reaches_small_text_contrast_on_every_surface() {
        for palette in Palette::ALL {
            for scheme in [Scheme::Light, Scheme::Dark] {
                for level in [Contrast::Standard, Contrast::More] {
                    let tokens = palette.tokens(scheme, level);
                    for (ink_name, ink) in [
                        ("ink", tokens.ink),
                        ("ink-muted", tokens.ink_muted),
                        ("ink-faint", tokens.ink_faint),
                    ] {
                        for (surface_name, surface) in [
                            ("surface", tokens.surface),
                            ("surface-raised", tokens.surface_raised),
                            ("surface-sunken", tokens.surface_sunken),
                        ] {
                            let ratio = contrast(ink, surface);
                            assert!(
                                ratio >= 4.5,
                                "{} {scheme:?} {level:?}: {ink_name} on {surface_name} is \
                                 {ratio:.2}:1",
                                palette.name()
                            );
                        }
                    }
                }
            }
        }
    }

    /// Selected text is drawn in [`selection`]'s ink, which reaches 4.5:1 on its ground, and
    /// the ground stands apart from every surface text is selected on by 3:1, as WCAG asks of
    /// what tells a part of the page from its neighbours.
    #[test]
    fn selected_text_keeps_small_text_contrast_and_the_selection_shows() {
        let mut failures = Vec::new();
        for palette in Palette::ALL {
            for scheme in [Scheme::Light, Scheme::Dark] {
                for level in [Contrast::Standard, Contrast::More] {
                    let tokens = palette.tokens(scheme, level);
                    let Selection { ground, ink } = selection(tokens);
                    let ratio = contrast(ink, ground);
                    if ratio < 4.5 {
                        failures.push(format!(
                            "{} {scheme:?} {level:?}: the ink on the selection is {ratio:.2}:1",
                            palette.name()
                        ));
                    }
                    for (surface_name, surface) in [
                        ("surface", tokens.surface),
                        ("surface-raised", tokens.surface_raised),
                        ("surface-sunken", tokens.surface_sunken),
                    ] {
                        let apart = contrast(ground, surface);
                        if apart < 3. {
                            failures.push(format!(
                                "{} {scheme:?} {level:?}: the selection on {surface_name} is \
                                 {apart:.2}:1",
                                palette.name()
                            ));
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// Why a pair of colours the client draws text in is left short of 4.5:1.
    #[derive(Debug, Clone, Copy)]
    enum Short {
        /// The fill behind a poll answer's share, for the reader's own choice, is `accent-soft`,
        /// under the choice's note (`ink-faint`) and voters (`ink-muted`), in `styles.css` as in
        /// the web client (`PollCard.tsx`); in Aspen's dark scheme the fill is too light for
        /// either. (The tint behind a message a link led to starts from it too, and fades in a
        /// moment.)
        OwnPollShare,
    }

    /// Text colours on the grounds the client draws them on, beyond the inks on the surfaces
    /// above, each with where; and those left short, with why.
    #[allow(clippy::type_complexity)]
    const DRAWN: &[(
        &str,
        fn(&Tokens) -> Rgba,
        &str,
        fn(&Tokens) -> Rgba,
        Option<Short>,
    )] = &[
        // A row or button under the pointer.
        ("ink", |t| t.ink, "surface-hover", |t| t.surface_hover, None),
        (
            "ink-muted",
            |t| t.ink_muted,
            "surface-hover",
            |t| t.surface_hover,
            None,
        ),
        (
            "ink-faint",
            |t| t.ink_faint,
            "surface-hover",
            |t| t.surface_hover,
            None,
        ),
        // The rail's tiles and folders.
        ("ink", |t| t.ink, "surface-rail", |t| t.surface_rail, None),
        (
            "ink-muted",
            |t| t.ink_muted,
            "surface-rail",
            |t| t.surface_rail,
            None,
        ),
        // A role chip, a person chip, a mention, the home's chosen tab.
        ("ink", |t| t.ink, "accent-soft", |t| t.accent_soft, None),
        (
            "accent",
            |t| t.accent,
            "accent-soft",
            |t| t.accent_soft,
            None,
        ),
        (
            "accent-strong",
            |t| t.accent_strong,
            "accent-soft",
            |t| t.accent_soft,
            None,
        ),
        (
            "ink-muted",
            |t| t.ink_muted,
            "accent-soft",
            |t| t.accent_soft,
            Some(Short::OwnPollShare),
        ),
        (
            "ink-faint",
            |t| t.ink_faint,
            "accent-soft",
            |t| t.accent_soft,
            Some(Short::OwnPollShare),
        ),
        // Links and the accent's text.
        ("accent", |t| t.accent, "surface", |t| t.surface, None),
        (
            "accent",
            |t| t.accent,
            "surface-raised",
            |t| t.surface_raised,
            None,
        ),
        (
            "accent",
            |t| t.accent,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
        (
            "accent",
            |t| t.accent,
            "surface-hover",
            |t| t.surface_hover,
            None,
        ),
        (
            "accent-strong",
            |t| t.accent_strong,
            "surface",
            |t| t.surface,
            None,
        ),
        // Errors, and irreversible actions.
        ("danger", |t| t.danger, "surface", |t| t.surface, None),
        (
            "danger",
            |t| t.danger,
            "surface-hover",
            |t| t.surface_hover,
            None,
        ),
        (
            "danger",
            |t| t.danger,
            "surface-raised",
            |t| t.surface_raised,
            None,
        ),
        (
            "danger",
            |t| t.danger,
            "danger-soft",
            |t| t.danger_soft,
            None,
        ),
        ("ink", |t| t.ink, "danger-soft", |t| t.danger_soft, None),
        // Primary and danger buttons (gpui-kit's `primary_foreground`, `danger_foreground`).
        (
            "accent-contrast",
            |t| t.accent_contrast,
            "accent",
            |t| t.accent,
            None,
        ),
        (
            "accent-contrast",
            |t| t.accent_contrast,
            "accent-strong",
            |t| t.accent_strong,
            None,
        ),
        (
            "accent-contrast",
            |t| t.accent_contrast,
            "danger",
            |t| t.danger,
            None,
        ),
        // Code blocks.
        (
            "code-keyword",
            |t| t.code_keyword,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
        (
            "code-string",
            |t| t.code_string,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
        (
            "code-comment",
            |t| t.code_comment,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
        (
            "code-number",
            |t| t.code_number,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
        (
            "code-type",
            |t| t.code_type,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
        (
            "code-attr",
            |t| t.code_attr,
            "surface-sunken",
            |t| t.surface_sunken,
            None,
        ),
    ];

    /// WCAG's 4.5:1 for small text, held for every pair in [`DRAWN`] in every palette, scheme,
    /// and contrast, as the web client's axe audit holds what it draws. A pair left short must
    /// still be short somewhere, so a palette that mends it takes it off the list.
    #[test]
    fn text_reaches_small_text_contrast_on_every_ground_it_is_drawn_on() {
        let mut failures = Vec::new();
        for (ink_name, ink, ground_name, ground, short) in DRAWN {
            let mut short_somewhere = false;
            for palette in Palette::ALL {
                for scheme in [Scheme::Light, Scheme::Dark] {
                    for level in [Contrast::Standard, Contrast::More] {
                        let tokens = palette.tokens(scheme, level);
                        let ratio = contrast(ink(tokens), ground(tokens));
                        if ratio < 4.5 {
                            short_somewhere = true;
                            if short.is_none() {
                                failures.push(format!(
                                    "{} {scheme:?} {level:?}: {ink_name} on {ground_name} is \
                                     {ratio:.2}:1",
                                    palette.name()
                                ));
                            }
                        }
                    }
                }
            }
            if let Some(short) = short
                && !short_somewhere
            {
                failures.push(format!(
                    "{ink_name} on {ground_name} reaches 4.5:1 everywhere: take {short:?} off"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The strips that show how far each poll answer's share reaches (`polls::PollCard`), the
    /// reader's own choice's and the others', reach WCAG 1.4.11's 3:1 for graphics on what they
    /// end on: the card's raised surface, and the hover beneath the row under the pointer. The
    /// TypeScript client holds the same tokens to the same in `pollBar.test.ts`.
    #[test]
    fn poll_bars_reach_graphics_contrast_on_the_card() {
        type Named = (&'static str, fn(&Tokens) -> Rgba);
        let bars: [Named; 2] = [
            ("poll-bar", |t| t.poll_bar),
            ("poll-bar-mine", |t| t.poll_bar_mine),
        ];
        let grounds: [Named; 2] = [
            ("surface-raised", |t| t.surface_raised),
            ("surface-hover", |t| t.surface_hover),
        ];
        let mut failures = Vec::new();
        for palette in Palette::ALL {
            for scheme in [Scheme::Light, Scheme::Dark] {
                for level in [Contrast::Standard, Contrast::More] {
                    let tokens = palette.tokens(scheme, level);
                    for (bar_name, bar) in bars {
                        for (ground_name, ground) in grounds {
                            let ratio = contrast(bar(tokens), ground(tokens));
                            if ratio < 3.0 {
                                failures.push(format!(
                                    "{} {scheme:?} {level:?}: {bar_name} on {ground_name} is \
                                     {ratio:.2}:1",
                                    palette.name()
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// Colours mixed in Oklab, as Chromium draws them from the TypeScript client's stylesheet
    /// (read back from a canvas, `ClaudeDrawer/gpui-client/scripts/palette-colours.cjs`). Every
    /// token of every palette matched when this was written; these hold the arithmetic to it.
    #[test]
    fn colour_mixes_are_drawn_as_the_browser_draws_them() {
        let drawn = |palette: Palette, scheme, contrast, token: fn(&Tokens) -> Rgba| {
            hex(token(palette.tokens(scheme, contrast))).unwrap()
        };
        let rail = |tokens: &Tokens| tokens.surface_rail;
        let faint = |tokens: &Tokens| tokens.ink_faint;
        let folder = |tokens: &Tokens| tokens.folder_accent;
        let line = |tokens: &Tokens| tokens.line;
        assert_eq!(
            drawn(Palette::Aspen, Scheme::Light, Contrast::Standard, rail),
            "#fafafa"
        );
        assert_eq!(
            drawn(Palette::Sakura, Scheme::Light, Contrast::Standard, rail),
            "#fdf8fa"
        );
        assert_eq!(
            drawn(Palette::Aspen, Scheme::Dark, Contrast::More, faint),
            "#bababa"
        );
        assert_eq!(
            drawn(Palette::Aspen, Scheme::Light, Contrast::Standard, folder),
            "#dbe9e2"
        );
        assert_eq!(
            drawn(Palette::Aspen, Scheme::Light, Contrast::More, line),
            "#686868"
        );
    }

    #[test]
    fn more_contrast_draws_secondary_ink_nearer_the_ink() {
        let standard = Palette::DEFAULT.tokens(Scheme::Dark, Contrast::Standard);
        let more = Palette::DEFAULT.tokens(Scheme::Dark, Contrast::More);
        assert_eq!(standard.ink, more.ink);
        assert!(
            contrast(more.ink_muted, more.surface) > contrast(standard.ink_muted, standard.surface)
        );
        assert!(contrast(more.line, more.surface) >= 3.0);
    }

    #[test]
    fn choices_round_trip_through_storage_and_unknown_names_read_as_the_default() {
        let storage = MemoryStorage::default();
        assert_eq!(Choices::stored(&storage), Choices::default());
        let chosen = Choices {
            palette: Palette::ALL[Palette::ALL.len() - 1],
            scheme: SchemeChoice::Dark,
            contrast: ContrastChoice::More,
        };
        chosen.store(&storage);
        assert_eq!(Choices::stored(&storage), chosen);
        storage.set(PALETTE_KEY, "a-palette-from-a-newer-build");
        storage.set(SCHEME_KEY, "sepia");
        assert_eq!(Choices::stored(&storage).palette, Palette::DEFAULT);
        assert_eq!(Choices::stored(&storage).scheme, SchemeChoice::System);
    }

    #[test]
    fn every_palette_is_named_as_styles_css_names_it() {
        for palette in Palette::ALL {
            assert_eq!(Palette::named(palette.name()), Some(palette));
        }
        assert_eq!(Palette::DEFAULT.name(), "aspen");
    }
}
