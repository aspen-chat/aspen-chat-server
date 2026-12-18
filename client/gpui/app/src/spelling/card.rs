//! Settings' entry for the spell checker on Linux, where the system may have none: which is used,
//! where it is, and the languages it checks, or what to install; and, for a checker or
//! dictionaries somewhere the app does not look, choosing a library or a folder of dictionaries.
//!
//! The choice is this device's ([`SPELL_CHECKER`]), since it names files of this computer's, and
//! is kept only once it was used: a file that is no spell checker is refused, saying so, and the
//! one in use stays. A choice of an earlier run that no longer works is kept, saying why, while
//! the system's is used. Only what the reader picked in the file dialog is ever loaded, beside the
//! system's own libraries.
//!
//! In the Flatpak the checker is its runtime's and the system's libraries cannot be reached, so the
//! entry says so and offers only a folder of dictionaries.

use super::Spelling;
use crate::manage::failed;
use crate::spoken::said;
use aspen_client_core::i18n::{self, ListPart, tr};
use aspen_client_core::net::Storage;
use aspen_client_core::preferences::{PreferenceStore, SPELL_CHECKER};
use aspen_client_core::spelling::{Chosen, language_name};
use aspen_client_spelling::{Checker, Found, Refusal};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

/// What the entry says, and the choice it is of.
pub(super) struct State {
    in_flatpak: bool,
    /// This install's, which keep the choice.
    preferences: PreferenceStore,
    /// What the thread was asked to open and has not answered, the oldest first.
    opening: VecDeque<Opening>,
    /// What it last answered; `None` before it has.
    standing: Option<Standing>,
    /// Why the file dialog did not open, as last tried.
    unopened: Option<String>,
}

struct Opening {
    chosen: Chosen,
    /// Whether the reader is waiting to hear how it went.
    asked: bool,
}

/// How the checker stands.
#[derive(Clone, PartialEq, Eq)]
struct Standing {
    found: Option<Found>,
    /// What was chosen and is not used, and why.
    refused: Option<(Chosen, Refusal)>,
}

impl State {
    pub(super) fn new(in_flatpak: bool, storage: Rc<dyn Storage>) -> State {
        State {
            in_flatpak,
            preferences: PreferenceStore::new(storage),
            opening: VecDeque::new(),
            standing: None,
            unopened: None,
        }
    }
}

impl Spelling {
    /// Opens the checker kept as chosen, or the system's where it no longer works.
    pub(super) fn reopen(&mut self, asked: bool) {
        let chosen = self.card.preferences.device(&SPELL_CHECKER);
        self.open(chosen, true, asked);
    }

    fn open(&mut self, chosen: Chosen, kept: bool, asked: bool) {
        self.shared
            .speller
            .open(chosen.clone(), self.languages.clone(), kept);
        self.card.opening.push_back(Opening { chosen, asked });
    }
}

/// Uses `chosen` from here on, where it may be.
fn choose(chosen: Chosen, cx: &mut App) {
    let spelling = cx.global_mut::<Spelling>();
    spelling.card.unopened = None;
    spelling.open(chosen, false, true);
}

/// Takes in what the thread says of what it was first asked to open.
pub(super) fn opened(found: Option<Found>, refused: Option<Refusal>, cx: &mut App) {
    let spelling = cx.global_mut::<Spelling>();
    let Some(Opening { chosen, asked }) = spelling.card.opening.pop_front() else {
        log::error!("the spell checker's thread opened what it was not asked to");
        return;
    };
    let card = &mut spelling.card;
    if refused.is_none() {
        card.preferences.set_device(&SPELL_CHECKER, &chosen);
    }
    let standing = Standing {
        found,
        refused: refused.map(|why| (chosen, why)),
    };
    let before = card.standing.replace(standing.clone());
    // Assistive technology reads what the entry says as it changes; a try that changed nothing is
    // said of.
    if asked && before.as_ref() == Some(&standing) {
        let said = match &standing.refused {
            Some((chosen, why)) => refusal(chosen, why, &spelling.languages),
            None => status(&standing, card.in_flatpak, &spelling.languages),
        };
        crate::announce::announce(said, cx);
    }
    cx.refresh_windows();
}

/// The names of `languages`, each once, as the reader's language lists things.
fn listed<'a>(languages: impl IntoIterator<Item = &'a String>) -> String {
    let mut names: Vec<String> = Vec::new();
    for language in languages {
        let name = language_name(language);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    i18n::list_parts(names.len())
        .into_iter()
        .map(|part| match part {
            ListPart::Item(at) => names[at].clone(),
            ListPart::Words(words) => words,
        })
        .collect()
}

/// What checks the spelling and in which languages, or what there is none of and what to do.
fn status(standing: &Standing, in_flatpak: bool, languages: &[String]) -> String {
    let Some(found) = &standing.found else {
        return if in_flatpak {
            tr::spelling::no_checker_in_flatpak()
        } else {
            tr::spelling::no_checker(listed(languages))
        };
    };
    let checker = match &found.checker {
        Checker::Enchant { version } => format!("Enchant {version}"),
        Checker::Hunspell => "Hunspell".to_owned(),
        Checker::MacOs => "macOS".to_owned(),
    };
    if !found.dictionaries.is_empty() {
        tr::spelling::checking(checker, listed(&found.dictionaries))
    } else if in_flatpak {
        tr::spelling::no_dictionary_in_flatpak(checker, listed(languages))
    } else {
        tr::spelling::no_dictionary(checker, listed(languages))
    }
}

/// Why `chosen` is not used, and what to do about it.
fn refusal(chosen: &Chosen, why: &Refusal, languages: &[String]) -> String {
    let path = match chosen {
        Chosen::System => String::new(),
        Chosen::Library(url) | Chosen::Dictionaries(url) => url::Url::parse(url)
            .ok()
            .and_then(|url| url.to_file_path().ok())
            .map_or_else(|| url.clone(), |path| path.display().to_string()),
    };
    match why {
        Refusal::Gone => tr::spelling::gone(path),
        Refusal::Unloadable(reason) => tr::spelling::unloadable(path, reason),
        Refusal::NotChecker => tr::spelling::not_checker(path),
        Refusal::NoDictionaries => tr::spelling::no_dictionaries(path),
        Refusal::NoneOfLanguages => tr::spelling::none_of_languages(path, listed(languages)),
        Refusal::NoHunspell => tr::spelling::no_hunspell(),
    }
}

/// Which of the two the reader chooses in the file dialog.
#[derive(Clone, Copy)]
enum Choosing {
    Library,
    Dictionaries,
}

impl Choosing {
    fn label(self) -> String {
        match self {
            Choosing::Library => tr::spelling::choose_library(),
            Choosing::Dictionaries => tr::spelling::choose_folder(),
        }
    }

    fn of(self, path: &Path) -> Option<Chosen> {
        let url = String::from(url::Url::from_file_path(path).ok()?);
        Some(match self {
            Choosing::Library => Chosen::Library(url),
            Choosing::Dictionaries => Chosen::Dictionaries(url),
        })
    }
}

fn pick(choosing: Choosing, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: matches!(choosing, Choosing::Library),
        directories: matches!(choosing, Choosing::Dictionaries),
        multiple: false,
        prompt: Some(choosing.label().into()),
    });
    cx.spawn(async move |cx| {
        let picked = match picked.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            // Closed without choosing.
            Ok(Ok(None)) | Err(_) => None,
            Ok(Err(error)) => {
                log::warn!("the file picker could not be opened: {error:#}");
                cx.update(|cx| {
                    cx.global_mut::<Spelling>().card.unopened =
                        Some(tr::spelling::picker_failed(error));
                    cx.refresh_windows();
                });
                None
            }
        };
        let Some(path) = picked else { return };
        match choosing.of(&path) {
            Some(chosen) => cx.update(|cx| choose(chosen, cx)),
            None => log::error!("the file picker gave {}, no whole path", path.display()),
        }
    })
    .detach();
}

/// The entry.
#[derive(IntoElement)]
pub struct Entry;

impl Entry {
    /// Settings' entry, where a checker is looked for (`install`).
    pub fn in_settings(cx: &App) -> Option<Entry> {
        cx.has_global::<Spelling>().then_some(Entry)
    }
}

impl RenderOnce for Entry {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Spelling {
            languages, card, ..
        } = cx.global::<Spelling>();
        let found = (card.standing.as_ref()).and_then(|standing| standing.found.as_ref());
        let stands = match &card.standing {
            None => tr::spelling::looking(),
            Some(standing) => status(standing, card.in_flatpak, languages),
        };
        let refused = (card.standing.as_ref())
            .and_then(|standing| standing.refused.as_ref())
            .map(|(chosen, why)| refusal(chosen, why, languages));
        let library = found.and_then(|found| found.library.as_ref());
        let folder = found.and_then(|found| found.folder.as_ref());
        let chosen = card.preferences.device(&SPELL_CHECKER) != Chosen::System;
        let button = |id: &'static str, label: String| Button::new(id).outline().label(label);
        v_flex()
            .gap_2()
            .child(
                div()
                    .id("spelling-status")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(stands.clone())
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(stands),
            )
            .children(
                library
                    .map(|path| line("spelling-from", tr::spelling::library(path.display()), cx)),
            )
            .children(
                folder.map(|path| line("spelling-words", tr::spelling::folder(path.display()), cx)),
            )
            .children(failed("spelling-refused", refused, cx))
            .children(failed("spelling-unopened", card.unopened.clone(), cx))
            .child(line(
                "spelling-elsewhere",
                if card.in_flatpak {
                    tr::spelling::elsewhere_in_flatpak()
                } else {
                    tr::spelling::elsewhere()
                },
                cx,
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .when(!card.in_flatpak, |row| {
                        row.child(
                            button("spelling-library", Choosing::Library.label())
                                .on_click(|_, _, cx| pick(Choosing::Library, cx)),
                        )
                    })
                    .child(
                        button("spelling-folder", Choosing::Dictionaries.label())
                            .on_click(|_, _, cx| pick(Choosing::Dictionaries, cx)),
                    )
                    .when(chosen, |row| {
                        row.child(
                            button("spelling-system", tr::spelling::use_system())
                                .on_click(|_, _, cx| choose(Chosen::System, cx)),
                        )
                    })
                    .child(
                        button("spelling-again", tr::spelling::look_again())
                            .on_click(|_, _, cx| cx.global_mut::<Spelling>().reopen(true)),
                    ),
            )
    }
}

/// A muted line of the entry's, which assistive technology reads.
fn line(id: &'static str, text: String, cx: &App) -> impl IntoElement {
    said(id, text)
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .test_support()
}
