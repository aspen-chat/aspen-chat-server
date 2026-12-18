//! The page that stands in for the app once it cannot go on (`failure.js`), kept in the language
//! and colours the app shows, so it reads as the app did whenever it is needed.

use aspen_client_core::i18n::{self, Direction, tr};
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{App, Hsla, Rgba};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(raw_module = "./failure.js")]
extern "C" {
    fn speak(lang: &str, rtl: bool, words: &str);
    fn paint(surface: &str, ink: &str, accent: &str, accent_ink: &str);
    fn fail(reason: &str);
}

/// Why the app cannot go on: each a string of the catalogue's `failure`.
#[derive(Debug, Clone, Copy)]
pub enum Reason {
    /// It panicked.
    Stopped,
    /// The browser gave it nothing to draw with.
    NoGraphics,
    /// It could not be set up.
    NotLoaded,
}

/// Replaces the page, for good: the first call is shown, and later ones are not.
pub fn show(reason: Reason) {
    fail(match reason {
        Reason::Stopped => "stopped",
        Reason::NoGraphics => "noGraphics",
        Reason::NotLoaded => "notLoaded",
    });
}

/// Shows the page at a panic, after the hook already set has logged it.
pub fn show_panics() {
    let log = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log(panic);
        show(Reason::Stopped);
    }));
}

/// Hands the page the app's language and colours, now and whenever either changes.
pub fn follow(cx: &mut App) {
    aspen_gpui::language::observe(cx, |_| {
        let shown = i18n::shown();
        let words = serde_json::json!({
            "title": tr::failure::title(),
            "stopped": tr::failure::stopped(),
            "noGraphics": tr::failure::no_graphics(),
            "notLoaded": tr::failure::not_loaded(),
            "reload": tr::new_release::reload(),
        });
        speak(
            shown.language,
            shown.direction == Direction::RightToLeft,
            &words.to_string(),
        );
    });
    colours(cx);
    cx.observe_global::<Theme>(colours).detach();
}

fn colours(cx: &mut App) {
    let theme = cx.theme();
    paint(
        &css(theme.background),
        &css(theme.foreground),
        &css(theme.primary),
        &css(theme.primary_foreground),
    );
}

fn css(colour: Hsla) -> String {
    let Rgba { r, g, b, a } = colour.to_rgb();
    let channel = |part: f32| (part * 255.).round();
    format!("rgb({} {} {} / {a})", channel(r), channel(g), channel(b))
}

/// Closes every connection the app holds open, which no panic does.
#[wasm_bindgen]
pub fn hang_up() {
    aspen_client_io::hang_up();
}
