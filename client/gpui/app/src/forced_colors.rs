//! Forced colours: the few colours a reader has the system draw every application in (Windows'
//! contrast themes, the web's `forced-colors: active`), drawn in place of the palette's for as long
//! as the system says so. The TypeScript client has the browser do it; GPUI draws its own pixels,
//! so here the palette's tokens are made from the system's ([`SystemColors::tokens`]), and what the
//! browser's fills would no longer show, the choice made and the focus, is outlined by the `gpui`
//! fork (`App::set_forced_highlight`).
//!
//! The web build reads the colours from the browser. No other platform reports them to GPUI.

use crate::theme::{self, Look, Scheme, Tokens, contrast, luminance};
use gpui_kit::*;

/// The colours of the system's that the app draws with, by their CSS names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemColors {
    /// `Canvas` and `CanvasText`: the ground, and the text on it.
    pub canvas: Rgba,
    pub canvas_text: Rgba,
    /// `Highlight` and `HighlightText`: the ground of what is selected, and the text on it.
    pub highlight: Rgba,
    pub highlight_text: Rgba,
}

/// [`SystemColors`] as the app draws them.
#[derive(Clone, Copy)]
pub struct Forced {
    colors: SystemColors,
    pub tokens: &'static Tokens,
    /// Whether the ground is nearer white or black, for what is drawn one way or the other.
    pub scheme: Scheme,
    /// What marks the choice made and the focus.
    pub highlight: Rgba,
}

/// What the system forces now; `None` while it lets applications draw their own colours.
#[derive(Clone, Copy)]
pub struct ForcedColors(pub Option<Forced>);

impl Global for ForcedColors {}

impl SystemColors {
    fn scheme(&self) -> Scheme {
        // The luminance black and white text have the same contrast on.
        if luminance(self.canvas) > 0.179 {
            Scheme::Light
        } else {
            Scheme::Dark
        }
    }

    /// The highlight, and what is read on it: the system's own pair, unless the highlight is too
    /// near the ground for the text and lines the accent also draws there.
    fn accent(&self) -> (Rgba, Rgba) {
        if contrast(self.highlight, self.canvas) >= 4.5 {
            (self.highlight, self.highlight_text)
        } else {
            (self.canvas_text, self.canvas)
        }
    }

    /// Every token in the system's colours: one ground, one ink, which also draws every line and
    /// every mark that is only a fill, and the highlight for what stands out. `chart` gives the
    /// series of a chart, which keep their colours, as drawings do in a browser.
    fn tokens(&self, chart: &Tokens) -> Tokens {
        let (ground, ink) = (self.canvas, self.canvas_text);
        let (accent, accent_contrast) = self.accent();
        Tokens {
            surface: ground,
            surface_raised: ground,
            surface_sunken: ground,
            surface_rail: ground,
            surface_hover: ground,
            ink,
            ink_muted: ink,
            ink_faint: ink,
            line: ink,
            accent,
            accent_strong: accent,
            accent_soft: ground,
            accent_contrast,
            danger: accent,
            danger_soft: ground,
            online: ink,
            away: ink,
            busy: ink,
            code_keyword: ink,
            code_string: ink,
            code_comment: ink,
            code_number: ink,
            code_type: ink,
            code_attr: ink,
            folder_accent: ground,
            folder_sky: ground,
            folder_violet: ground,
            folder_rose: ground,
            folder_amber: ground,
            folder_slate: ground,
            chart_1: chart.chart_1,
            chart_2: chart.chart_2,
            chart_3: chart.chart_3,
            poll_bar: ink,
            poll_bar_mine: ink,
        }
    }
}

/// Draws in `colors` from now on, or in the reader's palette again: what the platform says, or a
/// driver's choice where it says nothing.
pub fn set(colors: Option<SystemColors>, window: &mut Window, cx: &mut App) {
    let drawn = cx.try_global::<ForcedColors>().and_then(|forced| forced.0);
    if drawn.map(|forced| forced.colors) == colors {
        return;
    }
    let choices = cx.global::<Look>().choices;
    let forced = colors.map(|colors| {
        let scheme = colors.scheme();
        let chart = choices.palette.tokens(scheme, theme::Contrast::More);
        Forced {
            colors,
            // Views hold tokens for as long as they like, so each set is kept for good: one for
            // each time the reader gives the system another theme.
            tokens: Box::leak(Box::new(colors.tokens(chart))),
            scheme,
            highlight: colors.accent().0,
        }
    });
    cx.set_global(ForcedColors(forced));
    theme::apply(choices, window.appearance(), cx);
}

/// Follows the system's forced colours for as long as the task is held, drawing `window` again
/// whenever they change.
#[cfg(target_family = "wasm")]
pub fn follow<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Task<()> {
    use crate::web_page::MediaQuery;
    use futures::StreamExt as _;

    let Some(active) = MediaQuery::new("(forced-colors: active)") else {
        return Task::ready(());
    };
    // One contrast theme given for another changes the colours and not the query above; the ground
    // going from light to dark, or the other way, is what a page is told of it.
    let dark = MediaQuery::new("(prefers-color-scheme: dark)");
    cx.spawn_in(window, async move |_, cx| {
        let mut changes = futures::stream::select_all(
            std::iter::once(active.changes()).chain(dark.as_ref().map(MediaQuery::changes)),
        );
        loop {
            let colors = active.matches().then(browser::read).flatten();
            let told = cx.update(|window, cx| set(colors, window, cx));
            if told.is_err() || changes.next().await.is_none() {
                return;
            }
        }
    })
}

#[cfg(not(target_family = "wasm"))]
pub fn follow<V: 'static>(_: &mut Window, _: &mut Context<V>) -> Task<()> {
    Task::ready(())
}

#[cfg(target_family = "wasm")]
mod browser {
    use super::SystemColors;
    use gpui_kit::Rgba;

    /// The system's colours as the browser draws them, read off an element given each in turn.
    /// `None`, and logged, where the page cannot say one.
    pub fn read() -> Option<SystemColors> {
        let colors = SystemColors {
            canvas: color("Canvas")?,
            canvas_text: color("CanvasText")?,
            highlight: color("Highlight")?,
            highlight_text: color("HighlightText")?,
        };
        Some(colors)
    }

    fn color(name: &str) -> Option<Rgba> {
        let said = computed(name);
        let color = said.as_deref().and_then(super::parse);
        if color.is_none() {
            log::warn!("the browser says {name} is {said:?}");
        }
        color
    }

    fn computed(name: &str) -> Option<String> {
        use wasm_bindgen::JsCast as _;

        let window = web_sys::window()?;
        let document = window.document()?;
        let probe = document.create_element("span").ok()?;
        let probe: web_sys::HtmlElement = probe.dyn_into().ok()?;
        let style = probe.style();
        style.set_property("display", "none").ok()?;
        style.set_property("forced-color-adjust", "none").ok()?;
        style.set_property("color", name).ok()?;
        document.body()?.append_child(&probe).ok()?;
        let said = window
            .get_computed_style(&probe)
            .ok()
            .flatten()
            .and_then(|style| style.get_property_value("color").ok());
        probe.remove();
        said
    }
}

/// The opaque colour a computed style writes as `rgb(r, g, b)` or `rgba(r, g, b, a)`, its alpha
/// left out: what is drawn over the whole window has nothing beneath it to show.
#[cfg(any(target_family = "wasm", test))]
fn parse(said: &str) -> Option<Rgba> {
    let inside = said
        .strip_prefix("rgba(")
        .or_else(|| said.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<f32> = inside
        .split(',')
        .map(|part| part.trim().parse().ok())
        .collect::<Option<_>>()?;
    let ([r, g, b] | [r, g, b, _]) = parts[..] else {
        return None;
    };
    Some(Rgba {
        r: r / 255.,
        g: g / 255.,
        b: b / 255.,
        a: 1.,
    })
}

#[cfg(test)]
mod tests {
    use super::{SystemColors, parse};
    use crate::theme::{Contrast, Palette, Scheme, contrast, selection};
    use gpui_kit::rgb;

    /// Windows 11's four contrast themes: Aquatic, Desert, Dusk, and Night sky.
    fn themes() -> [(&'static str, SystemColors, Scheme); 4] {
        let theme = |canvas, canvas_text, highlight, highlight_text| SystemColors {
            canvas: rgb(canvas),
            canvas_text: rgb(canvas_text),
            highlight: rgb(highlight),
            highlight_text: rgb(highlight_text),
        };
        [
            (
                "Aquatic",
                theme(0x202020, 0xffffff, 0x8ee3f0, 0x263b50),
                Scheme::Dark,
            ),
            (
                "Desert",
                theme(0xfffaef, 0x3d3d3d, 0x903909, 0xfff5e3),
                Scheme::Light,
            ),
            (
                "Dusk",
                theme(0x2d3236, 0xffffff, 0xa1bfde, 0x212d3b),
                Scheme::Dark,
            ),
            (
                "Night sky",
                theme(0x000000, 0xffffff, 0xd6b4fd, 0x2b2b2b),
                Scheme::Dark,
            ),
        ]
    }

    #[test]
    fn everything_read_under_a_contrast_theme_is_read_easily() {
        let chart = Palette::DEFAULT.tokens(Scheme::Dark, Contrast::More);
        // And one whose highlight is close to its ground, which a reader may make.
        let close = SystemColors {
            highlight: rgb(0x303030),
            ..themes()[0].1
        };
        let themes = themes().map(|(name, colors, _)| (name, colors));
        for (name, colors) in themes.into_iter().chain([("close", close)]) {
            let tokens = colors.tokens(chart);
            for (ink, ground) in [
                (tokens.ink, tokens.surface),
                (tokens.accent, tokens.surface),
                (tokens.accent_contrast, tokens.accent),
                (selection(&tokens).ink, selection(&tokens).ground),
            ] {
                let ratio = contrast(ink, ground);
                assert!(
                    ratio >= 4.5,
                    "{name}: {ink:?} on {ground:?} is {ratio:.2}:1"
                );
            }
            assert_ne!(selection(&tokens).ground, tokens.surface, "{name}");
        }
    }

    #[test]
    fn a_contrast_theme_is_light_or_dark_by_its_ground() {
        for (name, colors, scheme) in themes() {
            assert_eq!(colors.scheme(), scheme, "{name}");
        }
    }

    #[test]
    fn a_computed_colour_is_read() {
        assert_eq!(parse("rgb(142, 227, 240)"), Some(rgb(0x8ee3f0)));
        assert_eq!(parse("rgba(0, 0, 0, 0.5)"), Some(rgb(0x000000)));
        assert_eq!(parse("Canvas"), None);
        assert_eq!(parse("rgb(1, 2)"), None);
    }
}
