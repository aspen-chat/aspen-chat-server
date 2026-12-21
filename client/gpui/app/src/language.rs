//! The language the app shows (`I18nProvider.tsx`): the reader's choice, a catalogue or
//! [`AUTOMATIC`], which follows the system's languages (`sys-locale`). This install remembers
//! the choice last made, so the screens before signing in show it too; signed in, the account's
//! choice ([`LANGUAGE`]) replaces it once the account's preferences are read
//! (`FollowLanguagePreference`). Showing a language sets the catalogue every string is read from,
//! the languages every request asks servers to write in, and the direction the app is laid out
//! in, and has spelling checked in it (`spelling`).

use aspen_client_core::i18n::{self, AUTOMATIC, Direction, tr};
use aspen_client_core::net::Storage;
use aspen_client_core::preferences::LANGUAGE;
use aspen_client_core::sync::Sync;
use gpui_kit::base::LayoutDirection;
use gpui_kit::component::input::{TextMenuWords, set_text_menu_words};
use gpui_kit::*;
use std::rc::Rc;

/// Where this install remembers the choice, as the TypeScript client's `STORAGE_KEY`.
pub const STORAGE_KEY: &str = "aspen.language";

/// The choice shown, and where it is kept.
struct Chosen {
    choice: String,
    storage: Rc<dyn Storage>,
}

impl Global for Chosen {}

/// The system's languages, most preferred first.
pub fn platform() -> Vec<String> {
    sys_locale::get_locales().collect()
}

/// Shows the choice this install last made, or [`AUTOMATIC`].
pub fn install(storage: Rc<dyn Storage>, cx: &mut App) {
    let choice = storage
        .get(STORAGE_KEY)
        .unwrap_or_else(|| AUTOMATIC.to_owned());
    show(&choice, cx);
    cx.set_global(Chosen { choice, storage });
}

/// The choice shown: a catalogue's tag, or [`AUTOMATIC`].
pub fn choice(cx: &App) -> String {
    cx.try_global::<Chosen>()
        .map_or_else(|| AUTOMATIC.to_owned(), |chosen| chosen.choice.clone())
}

/// What [`AUTOMATIC`] comes to on this system.
pub fn automatic() -> i18n::Resolved {
    i18n::resolve(AUTOMATIC, &platform())
}

/// Shows `choice` from here on, remembers it on this install, and redraws every window.
pub fn choose(choice: &str, cx: &mut App) {
    if cx
        .try_global::<Chosen>()
        .is_some_and(|chosen| chosen.choice == choice)
    {
        return;
    }
    show(choice, cx);
    if cx.has_global::<Chosen>() {
        let chosen = cx.global_mut::<Chosen>();
        chosen.choice = choice.to_owned();
        chosen.storage.set(STORAGE_KEY, choice);
    }
    cx.refresh_windows();
    // The tray's words, which no window draws.
    crate::background::refresh(cx);
}

/// Calls `told` now and each time another language may have been shown since.
pub fn observe(cx: &mut App, told: impl Fn(&mut App) + 'static) {
    told(cx);
    cx.observe_global::<Chosen>(told).detach();
}

/// Shows the account's choice, once its preferences are read; until then this install's stays.
/// Answers whether they had been read.
pub fn follow_account(sync: &Sync, cx: &mut App) -> bool {
    let preferences = sync.preferences();
    if !preferences.account_loaded() {
        return false;
    }
    let chosen = preferences.account(&LANGUAGE);
    drop(preferences);
    choose(&chosen, cx);
    true
}

fn show(choice: &str, cx: &mut App) {
    let resolved = i18n::resolve(choice, &platform());
    let direction = match resolved.direction {
        Direction::LeftToRight => LayoutDirection::Ltr,
        Direction::RightToLeft => LayoutDirection::Rtl,
    };
    i18n::show(resolved);
    // gpui-kit takes the direction from the system's otherwise.
    direction.set_global(cx);
    // What the kit's own dialogs, sheets, and notifications name their Close buttons.
    gpui_kit::component::set_close_label(tr::close(), cx);
    set_text_menu_words(
        TextMenuWords {
            cut: tr::menu_bar::cut().into(),
            copy: tr::menu_bar::copy().into(),
            paste: tr::menu_bar::paste().into(),
            select_all: tr::menu_bar::select_all().into(),
            no_guesses: tr::spelling::no_guesses().into(),
            learn_spelling: tr::spelling::learn().into(),
            misspelled: Rc::new(|word| tr::spelling::misspelled(word).into()),
        },
        cx,
    );
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    crate::spelling::follow_language(cx);
    // The menu bar's words, which no window draws.
    crate::menu_bar::refresh(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::{self, Enter};
    use crate::selectable::tests::headless_with;
    use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
    use gpui_kit::component::tooltip::Tooltip;
    use gpui_kit::component::{Root, v_flex};
    use gpui_renderer_wgpu::CosmicTextSystem;
    use std::borrow::Cow;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    /// The client's text system, and every text it was given to shape.
    struct Shaped {
        text_system: CosmicTextSystem,
        texts: Arc<Mutex<Vec<String>>>,
    }

    impl PlatformTextSystem for Shaped {
        fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
            self.text_system.add_fonts(fonts)
        }

        fn add_lazy_fonts(&self, fonts: Vec<LazyFont>) -> bool {
            self.text_system.add_lazy_fonts(fonts)
        }

        fn add_fonts_as(&self, family: &str, fonts: Vec<Vec<u8>>) -> usize {
            self.text_system.add_fonts_as(family, fonts)
        }

        fn all_font_names(&self) -> Vec<String> {
            self.text_system.all_font_names()
        }

        fn font_id(&self, descriptor: &Font) -> Result<FontId> {
            self.text_system.font_id(descriptor)
        }

        fn font_metrics(&self, font_id: FontId) -> FontMetrics {
            self.text_system.font_metrics(font_id)
        }

        fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
            self.text_system.typographic_bounds(font_id, glyph_id)
        }

        fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
            self.text_system.advance(font_id, glyph_id)
        }

        fn glyph_for_char(&self, font_id: FontId, character: char) -> Option<GlyphId> {
            self.text_system.glyph_for_char(font_id, character)
        }

        fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
            self.text_system.glyph_raster_bounds(params)
        }

        fn rasterize_glyph(
            &self,
            params: &RenderGlyphParams,
            raster_bounds: Bounds<DevicePixels>,
        ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
            self.text_system.rasterize_glyph(params, raster_bounds)
        }

        fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
            self.texts.lock().unwrap().push(text.to_owned());
            self.text_system.layout_line(text, font_size, runs)
        }

        fn recommended_rendering_mode(&self, font_id: FontId, size: Pixels) -> TextRenderingMode {
            self.text_system.recommended_rendering_mode(font_id, size)
        }
    }

    /// A sentence of the catalogue's that begins with `word`.
    fn sentence(word: &str) -> String {
        tr::settings::hints::zoom_keys(word)
    }

    struct Page {
        layout: Rc<RefCell<Option<TextLayout>>>,
        menu: Entity<PopupMenu>,
        tooltip: AnyView,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let words = StyledText::new(sentence("Page"));
            *self.layout.borrow_mut() = Some(words.layout().clone());
            v_flex()
                .size_full()
                .child(div().w_full().child(words))
                .child(self.menu.clone())
                .child(self.tooltip.clone())
        }
    }

    /// The app's own sentence that begins with a Latin word is drawn from the right in a
    /// right-to-left interface, in a page, a dialog, a menu, and a tooltip.
    #[::core::prelude::v1::test]
    fn a_sentence_that_begins_with_a_latin_word_reads_right_to_left() {
        let texts = Arc::default();
        let mut cx = headless_with(Arc::new(Shaped {
            text_system: CosmicTextSystem::new("Noto Sans"),
            texts: Arc::clone(&texts),
        }));
        cx.update(|cx| show(i18n::MIRRORED, cx));
        let layout = Rc::new(RefCell::new(None));
        let kept = layout.clone();
        let window = cx
            .open_window(size(px(900.), px(700.)), move |window, cx| {
                let menu = PopupMenu::build(window, cx, |menu, _, _| {
                    menu.item(PopupMenuItem::new(sentence("Menu")))
                });
                let tooltip = Tooltip::new(sentence("Tooltip")).build(window, cx);
                let page = cx.new(|_| Page {
                    layout: kept,
                    menu,
                    tooltip,
                });
                cx.new(|cx| Root::new(page, window, cx))
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            dialogs::open(window, cx, Enter::Nothing, |dialog, _, _| {
                dialog.title(sentence("Title")).child(sentence("Dialog"))
            });
            for _ in 0..2 {
                let _ = window.draw(cx);
            }
        })
        .unwrap();
        cx.update(|cx| show("en", cx));

        let texts = texts.lock().unwrap();
        for word in ["Page", "Menu", "Tooltip", "Title", "Dialog"] {
            let drawn: Vec<&String> = texts.iter().filter(|text| text.contains(word)).collect();
            assert!(!drawn.is_empty(), "{word} is not drawn");
            for text in drawn {
                assert!(
                    i18n::reads_right_to_left(text),
                    "{text:?} reads left to right"
                );
            }
        }

        let layout = layout.borrow().clone().unwrap();
        let text = layout.text();
        let bounds = layout.bounds();
        let at = |index: usize| layout.position_for_index(index).unwrap().x;
        let first = text.find("Page").unwrap();
        assert!(
            at(first) < at(first + 1),
            "a Latin word reads left to right"
        );
        assert!(
            bounds.right() - at(first) < px(60.),
            "the first word is not at the right, but begins at {:?} in {bounds:?}",
            at(first)
        );
        assert!(
            at(text.len()) < at(first),
            "the sentence does not end at the left"
        );
    }
}
