//! Drives Settings' sections headlessly against a running deployment, by the keyboard as someone
//! using a screen reader does, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example settings -- <origin> <directory>`.
//!
//! Settings opens at its list, which is one Tab stop: the arrows, Home, End, and a letter move
//! through it and show each section, whose tab says its name, that it is chosen, and its place.
//! Tab goes on into the section and Shift+Tab back; no section takes more than [`MOST_STOPS`]
//! stops, and [`STOPS_TO_THE_LAST`] keys reach a control of the last one. The dialog is as large
//! whichever section it shows. Every hint is its control's description, one sentence long, and
//! drawn without being said again. The search takes the reader to a setting's control in its
//! section, Settings opens again where it was, and closing it gives the focus back to what opened
//! it. A sign-out half confirmed is still so after another section was shown. In a narrow window
//! the list comes first, the section picked takes its place and the focus, and the way back returns
//! to the section's tab.
//! The same screens right to left. The deployment
//! must allow registration without an invite. A development build only, since the address is plain
//! HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::{self, tr};
use aspen_client_io::Io;
use aspen_gpui::settings::Section;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use support::drive::{
    click, click_label, click_menu_item, input, press, reveal_in_settings, save, settle_on,
    show_section, sign_in_at, within,
};

const WIDE: Size<Pixels> = size(px(1180.), px(820.));
/// Narrower than the layout's breakpoint, as a small window on a desktop is.
const NARROW: Size<Pixels> = size(px(420.), px(820.));

/// The most Tab stops a section may have, however it grows: a section past this is one to split,
/// or to give a composite control of its own.
const MOST_STOPS: usize = 12;

/// The keys from Settings opening to the first control of its last section: End, then Tab.
const STOPS_TO_THE_LAST: usize = 1;

/// The element that holds the keyboard's focus.
fn focused(window: &Window) -> Option<ElementSnapshot> {
    window
        .elements()
        .into_iter()
        .filter(|element| element.try_focused().ok().flatten() == Some(true))
        .max_by_key(|element| element.path().len())
}

/// The id at the end of `element`'s path.
fn id_of(element: &ElementSnapshot) -> String {
    match element.path().last() {
        Some(ElementId::Name(name)) => name.to_string(),
        other => format!("{other:?}"),
    }
}

struct Drive {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    directory: PathBuf,
}

impl Drive {
    fn read<T>(&mut self, read: impl FnOnce(&mut Window) -> T) -> T {
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                read(window)
            })
            .unwrap()
    }

    fn press(&mut self, key: &str) {
        press(&mut self.cx, self.window, key);
    }

    fn settle(&mut self, what: &str, done: impl FnMut(&mut Window) -> bool) {
        settle_on(&mut self.cx, self.window, what, done);
    }

    fn save(&mut self, name: &str) {
        save(&mut self.cx, self.window, &self.directory, name);
    }

    fn open(&mut self) {
        click_label(&mut self.cx, self.window, &tr::settings::title());
        self.settle("Settings", |window| {
            window.try_find(Section::Account.tab_id()).is_some()
        });
    }

    /// The sections listed, in order, by the ids of their tabs.
    fn listed(&mut self) -> Vec<Section> {
        use strum::VariantArray as _;
        self.read(|window| {
            Section::VARIANTS
                .iter()
                .copied()
                .filter(|section| window.try_find(section.tab_id()).is_some())
                .collect()
        })
    }

    /// Fails unless `section` is shown and its tab has the focus.
    fn at(&mut self, section: Section, after: &str) {
        self.read(|window| {
            let tab = window.find(section.tab_id());
            assert_eq!(tab.role(), Some(Role::Tab), "{after}");
            assert_eq!(tab.label(), Some(section.name().as_str()), "{after}");
            assert_eq!(
                tab.try_focused().ok().flatten(),
                Some(true),
                "{after}: {section:?}'s tab has no focus"
            );
            let panel = window.find("settings");
            assert_eq!(panel.role(), Some(Role::TabPanel), "{after}");
            assert_eq!(panel.label(), Some(section.name().as_str()), "{after}");
        });
    }

    /// The controls Tab passes from the list until it leaves the section shown, by their names,
    /// going back to the list afterwards.
    fn stops(&mut self, section: Section) -> Vec<String> {
        let mut stops = Vec::new();
        loop {
            self.press("tab");
            let stop = self.read(|window| {
                let focused = focused(window)?;
                within(&focused, "settings").then(|| {
                    let name = focused.label().unwrap_or_default().to_owned();
                    assert!(
                        !name.is_empty(),
                        "{section:?}: a stop without a name, {:?}",
                        focused.path()
                    );
                    name
                })
            });
            match stop {
                Some(name) => stops.push(name),
                None => break,
            }
            assert!(stops.len() <= 40, "{section:?} never ends: {stops:?}");
        }
        for _ in 0..=stops.len() {
            self.press("shift-tab");
        }
        stops
    }

    /// Where the dialog is.
    fn dialog(&mut self) -> Bounds<Pixels> {
        self.read(|window| {
            window
                .find_all_by_role(Role::Dialog)
                .into_iter()
                .next()
                .expect("Settings")
                .bounds()
        })
    }
}

/// The list's keys, each section's stops, and what stands after a section.
fn keyboard(drive: &mut Drive) {
    drive.open();
    let listed = drive.listed();
    println!("listed: {listed:?}");
    let (first, last) = (listed[0], *listed.last().unwrap());
    drive.at(first, "on opening");
    drive.save("wide-account");

    // The dialog and the list stay where they are, whichever section is shown.
    let dialog = drive.dialog();
    let mut table = Vec::new();
    for (at, section) in listed.iter().enumerate() {
        if at > 0 {
            drive.press("down");
        }
        drive.at(*section, "down");
        assert_eq!(drive.dialog(), dialog, "{section:?} moved the dialog");
        let stops = drive.stops(*section);
        assert!(
            (1..=MOST_STOPS).contains(&stops.len()),
            "{section:?} has {} stops: {stops:?}",
            stops.len()
        );
        drive.at(*section, "shift-tab back to the list");
        println!("{section:?}: {} stops {stops:?}", stops.len());
        table.push(stops.len());
        drive.save(&format!("section-{}", at + 1));
    }
    println!("stops of every section: {}", table.iter().sum::<usize>());

    drive.press("down");
    drive.at(first, "down from the last");
    drive.press("up");
    drive.at(last, "up from the first");
    drive.press("home");
    drive.at(first, "home");
    // The next name that begins with the letter, whichever it is in the language shown.
    drive.press("p");
    drive.at(Section::Privacy, "p");
    drive.press("home");

    // The last section's first control, and what comes after its last.
    drive.press("end");
    for _ in 0..STOPS_TO_THE_LAST {
        drive.press("tab");
    }
    let id = drive.read(|window| {
        let focused = focused(window).expect("a focus");
        assert!(within(&focused, "settings"), "{:?}", focused.path());
        id_of(&focused)
    });
    assert_eq!(id, "settings-developer-mode");
    let mut after = Vec::new();
    for _ in 0..table[listed.len() - 1] + 2 {
        drive.press("tab");
        after.push(drive.read(|window| {
            let focused = focused(window).expect("a focus");
            (within(&focused, "settings"), id_of(&focused))
        }));
    }
    let after: Vec<String> = after
        .into_iter()
        .filter(|(inside, _)| !inside)
        .map(|(_, id)| id)
        .collect();
    assert_eq!(after, ["settings-about", "sign-out", "close"]);
}

/// Every description in Settings is one sentence, and what is drawn of it is not said again.
fn hints(drive: &mut Drive) {
    let mut described = 0;
    for section in drive.listed() {
        show_section(&mut drive.cx, drive.window, section);
        described += drive.read(|window| {
            let hints: Vec<(String, String)> = window
                .elements()
                .into_iter()
                .filter(|element| within(element, "settings"))
                .filter_map(|element| Some((id_of(&element), element.description()?.to_owned())))
                .collect();
            for (id, hint) in &hints {
                // A sentence ends once; a full stop inside a word (a version) ends none.
                let ends = hint.matches(". ").count() + usize::from(hint.ends_with('.'));
                assert!(
                    ends <= 1,
                    "{section:?}: {id}'s description runs on: {hint:?}"
                );
                assert!(
                    window.find_all_by_label(hint).is_empty(),
                    "{section:?}: {hint:?} is said twice"
                );
            }
            hints.len()
        });
    }
    assert!(described >= 12, "only {described} controls are described");
}

/// Settings opens where it was, the search goes to a control, and closing gives the focus back.
fn coming_and_going(drive: &mut Drive) {
    show_section(&mut drive.cx, drive.window, Section::Appearance);
    drive.press("escape");
    drive.settle("Settings closed", |window| {
        window.try_find(Section::Account.tab_id()).is_none()
    });
    let opener =
        drive.read(|window| focused(window).map(|focused| focused.label().map(str::to_owned)));
    assert_eq!(
        opener,
        Some(Some(tr::settings::title())),
        "the focus after closing"
    );
    drive.open();
    drive.at(Section::Appearance, "opening again");
    drive.save("wide-appearance");

    click_label(&mut drive.cx, drive.window, &tr::setting_search::label());
    input(
        &mut drive.cx,
        drive.window,
        &tr::settings::announce_messages(),
    );
    drive.settle("the result", |window| {
        window
            .try_find("setting-go-user.accessibility.announce")
            .is_some()
    });
    drive.save("wide-search");
    drive.press("tab");
    // The field's clear button stands between it and what it found.
    if drive.read(|window| {
        focused(window).is_none_or(|focused| !id_of(&focused).starts_with("setting-go"))
    }) {
        drive.press("tab");
    }
    drive.press("enter");
    drive.settle("the setting's focus", |window| {
        focused(window).is_some_and(|focused| id_of(&focused) == "settings-announce-messages")
    });
    drive.read(|window| {
        assert_eq!(
            window.find("settings").label(),
            Some(tr::settings::accessibility().as_str())
        );
    });
    drive.save("wide-found");
}

/// What a section was in the middle of is kept while another is shown.
fn kept(drive: &mut Drive) {
    let several = tr::accounts::use_several();
    reveal_in_settings(&mut drive.cx, drive.window, Section::Accounts, &several);
    click_label(&mut drive.cx, drive.window, &several);
    drive.settle("several accounts on", |window| {
        window.find_by_label(&several).checked() == Some(true)
    });
    show_section(&mut drive.cx, drive.window, Section::Messages);
    show_section(&mut drive.cx, drive.window, Section::Accounts);
    drive.read(|window| {
        assert_eq!(window.find_by_label(&several).checked(), Some(true));
    });
    drive.press("escape");
}

/// One pane: the list, then a section in its place and the way back to it; and a window narrowed
/// around someone in a section, who stays there.
fn one_pane(drive: &mut Drive, language: &str) {
    drive.cx.simulate_window_resize(drive.window, NARROW);
    drive.open();
    drive.read(|window| {
        assert!(
            window.try_find("settings").is_none(),
            "a section with the list"
        );
    });
    drive.save(&format!("narrow-list-{language}"));
    // The arrows only move here, since showing a section takes the list away.
    drive.press("home");
    drive.press("down");
    drive.press("down");
    drive.read(|window| {
        assert!(
            window.try_find("settings").is_none(),
            "an arrow opened a section"
        );
        let focused = focused(window).expect("a focus");
        assert_eq!(id_of(&focused), Section::Notifications.tab_id().as_ref());
        assert_ne!(
            focused.selected(),
            Some(true),
            "nothing is chosen in a list alone"
        );
    });
    drive.press("enter");
    drive.settle("the section", |window| {
        focused(window).is_some_and(|focused| {
            id_of(&focused) == "settings"
                && focused.label() == Some(tr::notifications::settings().as_str())
        })
    });
    drive.save(&format!("narrow-section-{language}"));
    drive.press("tab");
    drive.read(|window| {
        let focused = focused(window).expect("a focus");
        assert!(within(&focused, "settings") && id_of(&focused) != "settings");
    });
    drive.press("shift-tab");
    drive.read(|window| {
        assert_eq!(id_of(&focused(window).expect("a focus")), "settings-back");
    });
    drive.press("enter");
    drive.settle("the list again", |window| {
        focused(window)
            .is_some_and(|focused| id_of(&focused) == Section::Notifications.tab_id().as_ref())
    });

    drive.cx.simulate_window_resize(drive.window, WIDE);
    show_section(&mut drive.cx, drive.window, Section::Messages);
    drive.press("tab");
    drive.cx.simulate_window_resize(drive.window, NARROW);
    drive.settle("the section kept as the window narrowed", |window| {
        window.try_find("settings-back").is_some()
            && focused(window).is_some_and(|focused| within(&focused, "settings"))
    });
    drive.press("escape");
    drive.cx.simulate_window_resize(drive.window, WIDE);
    drive.settle("Settings closed", |window| {
        window.try_find(Section::Account.tab_id()).is_none()
            && window.try_find("settings").is_none()
    });
}

fn click_id(drive: &mut Drive, id: &'static str) {
    drive
        .cx
        .update_window(drive.window, |_, window, cx| {
            let element = window.find(id);
            click(window, &element, cx);
        })
        .unwrap();
}

/// The list and the section stand the other way round right to left, and the list's keys are the
/// same ones.
fn mirrored(drive: &mut Drive) {
    drive.open();
    show_section(&mut drive.cx, drive.window, Section::Language);
    drive.read(|window| {
        let language = window.find("settings-language-choice");
        let label = language.label().unwrap_or_default();
        assert!(
            label.starts_with(&format!("{}, ", tr::settings::language_label())),
            "the language chosen is not said: {label}"
        );
    });
    click_id(drive, "settings-language-choice");
    click_menu_item(
        &mut drive.cx,
        drive.window,
        &tr::settings::pseudo_mirrored(),
    );
    drive.settle("the mirrored language", |_| {
        i18n::shown().direction == i18n::Direction::RightToLeft
    });
    show_section(&mut drive.cx, drive.window, Section::Account);
    drive.save("wide-account-rtl");
    drive.read(|window| {
        let (list, panel) = (
            window.find(Section::Account.tab_id()).bounds(),
            window.find("settings").bounds(),
        );
        assert!(
            list.left() > panel.right(),
            "the list stands after the section"
        );
    });
    show_section(&mut drive.cx, drive.window, Section::Appearance);
    drive.save("wide-appearance-rtl");
    drive.press("escape");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &name, WIDE);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let mut drive = Drive {
        cx,
        window,
        directory,
    };
    keyboard(&mut drive);
    hints(&mut drive);
    coming_and_going(&mut drive);
    kept(&mut drive);
    one_pane(&mut drive, "en");
    mirrored(&mut drive);
    one_pane(&mut drive, "rtl");
}
