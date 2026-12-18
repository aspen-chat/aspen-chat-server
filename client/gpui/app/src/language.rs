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
