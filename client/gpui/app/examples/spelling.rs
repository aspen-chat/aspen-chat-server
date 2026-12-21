//! Drives the spell checker headlessly against a running deployment, through the Hunspell this
//! machine has and the few words of `spelling/tests/fixtures`, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example spelling -- http://127.0.0.1:21140 <directory>`.
//!
//! In the message box a misspelled word beside a Japanese one is underlined and the Japanese is
//! not, once the caret leaves it; its menu, opened by the pointer and then by the keyboard,
//! corrects it and teaches it; and a person tagged by the same letters is left alone. Then
//! Settings' entry goes through its states: no checker, a file that is none refused, a library
//! chosen, a folder with no dictionary refused, one chosen and checked with at once and after a
//! restart, that folder gone, and back to the system's; and what the entry says in a Flatpak.
//! Registers its accounts, so the deployment must allow registration without an invite, and needs
//! Hunspell's library installed, though none of its dictionaries.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the spelling example drives Linux's checkers and their Settings entry");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use super::support;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::{MemoryStorage, Storage};
    use aspen_client_core::preferences::{PreferenceStore, SPELL_CHECKER};
    use aspen_client_core::spelling::{Chosen, language_name};
    use aspen_client_io::{Io, Profile};
    use aspen_gpui::settings::Section;
    use aspen_gpui::spelling::{self, Setup};
    use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt};
    use gpui_kit::*;
    use std::ops::Range;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use support::drive::{
        BoxOf, Kept, WINDOW, box_value, clear_box, click_label, click_menu_item, find_with_role,
        input, linger, menu_item, message_box, open, press, reveal_in_settings, save, settle_on,
        shows_box, sign_in_into, type_into_box,
    };

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let origin = args.next().expect("the deployment's origin");
        let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
        let scratch = directory.join("install");
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(scratch.join("empty")).unwrap();
        let io = Io::new().unwrap();
        let drive = Drive {
            name: support::register(&io, &origin),
            other: support::register(&io, &origin),
            io,
            origin,
            directory,
            scratch,
        };
        support::seed_community(&drive.io, &drive.origin, &drive.name, &drive.other);

        writing(&drive);
        card_without_a_checker(&drive);
        card_with_a_folder(&drive);
        card_in_a_flatpak(&drive);
        println!("spelling: every step passed");
    }

    struct Drive {
        io: Io,
        origin: String,
        name: String,
        other: String,
        directory: PathBuf,
        /// The files of each install the drive makes.
        scratch: PathBuf,
    }

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../spelling/tests/fixtures/dictionaries")
    }

    impl Drive {
        /// Hunspell alone, as the system has it, with the dictionaries of `folder`.
        fn hunspell(&self, folder: PathBuf) -> Setup {
            Setup {
                folders: vec![folder],
                learned: self.scratch.join("learned-words.txt"),
                enchant: Vec::new(),
                ..Setup::of_the_system(PathBuf::new())
            }
        }

        /// A computer with no spell checker, nor any dictionary.
        fn nothing(&self) -> Setup {
            Setup {
                hunspell: Vec::new(),
                ..self.hunspell(self.scratch.join("empty"))
            }
        }

        fn app(&self, setup: Setup, in_flatpak: bool, device: &Device) -> HeadlessAppContext {
            let mut cx = support::drive::app();
            let storage = device.storage.clone();
            cx.update(|cx| spelling::install(setup, in_flatpak, storage, cx));
            cx
        }

        fn sign_in(&self, cx: &mut HeadlessAppContext, device: &Device) -> AnyWindowHandle {
            let profile = device.profile();
            let window = sign_in_into(cx, &self.io, &self.origin, &self.name, profile, WINDOW);
            cx.update_window(window, |_, window, _| window.activate_window())
                .unwrap();
            window
        }

        fn save(&self, cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
            save(cx, window, &self.directory, name);
        }
    }

    /// What an install keeps, which the app may be opened over again.
    #[derive(Default)]
    struct Device {
        storage: Rc<MemoryStorage>,
        vault: Rc<Kept>,
    }

    impl Device {
        fn profile(&self) -> Profile {
            Profile {
                storage: self.storage.clone(),
                vault: Some(self.vault.clone()),
                page_origin: None,
            }
        }

        fn chosen(&self) -> Chosen {
            let storage: Rc<dyn Storage> = self.storage.clone();
            PreferenceStore::new(storage).device(&SPELL_CHECKER)
        }
    }

    const GENERAL: BoxOf<'static> = BoxOf::Channel("general");

    fn writing(drive: &Drive) {
        let device = Device::default();
        let mut cx = drive.app(drive.hunspell(fixtures()), false, &device);
        let cx = &mut cx;
        let window = drive.sign_in(cx, &device);
        open_general(cx, window);

        // The word being written is left alone until the caret leaves it.
        type_into_box(cx, window, GENERAL, "the gardne");
        linger(cx, window, std::time::Duration::from_millis(500));
        assert_eq!(underlined(cx, window), None, "a word still being typed");
        input(cx, window, " ");
        let alone = until_underlined(cx, window);
        input(cx, window, "日本語 hello ");
        linger(cx, window, std::time::Duration::from_millis(500));
        drive.save(cx, window, "underlined");
        assert_eq!(
            underlined(cx, window),
            Some(alone.clone()),
            "the misspelled word alone is underlined, beside the Japanese one"
        );

        // By the pointer.
        open_menu_at(cx, window, &alone);
        menu_is_of(cx, window, "gardne");
        drive.save(cx, window, "menu");
        click_menu_item(cx, window, "garden");
        holds(cx, window, "the garden 日本語 hello ");
        until_plain(cx, window);

        // By the keyboard: the caret put in the word by the arrows, its menu opened on its first
        // guess, which Enter takes.
        clear_box(cx, window, GENERAL);
        input(cx, window, "gardne hello");
        until_underlined(cx, window);
        press(cx, window, "home");
        press(cx, window, "right");
        press(cx, window, "shift-f10");
        menu_is_of(cx, window, "gardne");
        drive.save(cx, window, "menu-by-keyboard");
        press(cx, window, "enter");
        holds(cx, window, "garden hello");
        until_plain(cx, window);

        // Learned, a word is right wherever it is written, and stays so.
        clear_box(cx, window, GENERAL);
        input(cx, window, "wurble wurble ");
        let at = until_underlined(cx, window);
        open_menu_at(cx, window, &at);
        menu_is_of(cx, window, "wurble");
        click_menu_item(cx, window, &tr::spelling::learn());
        until_plain(cx, window);
        holds(cx, window, "wurble wurble ");
        assert_eq!(
            std::fs::read_to_string(drive.scratch.join("learned-words.txt")).unwrap(),
            "wurble\n"
        );

        // A person tagged is no word, though what is typed to find them was one.
        clear_box(cx, window, GENERAL);
        let letters: String = drive.other.chars().take(5).collect();
        input(cx, window, &format!("@{letters}"));
        settle_on(cx, window, "the person offered", |window| {
            !window.find_all_by_role(Role::ListBoxOption).is_empty()
        });
        press(cx, window, "enter");
        input(cx, window, "hello the ");
        linger(cx, window, std::time::Duration::from_millis(500));
        drive.save(cx, window, "tagged");
        assert_eq!(underlined(cx, window), None, "a tag is no word");
    }

    fn card_without_a_checker(drive: &Drive) {
        let device = Device::default();
        let mut cx = drive.app(drive.nothing(), false, &device);
        let cx = &mut cx;
        let window = drive.sign_in(cx, &device);
        open_card(cx, window);
        let none = tr::spelling::no_checker(LANGUAGES);
        says(cx, window, &none);
        drive.save(cx, window, "card-no-checker");

        // What is no spell checker is refused, and nothing is kept of it.
        let text = drive.scratch.join("notes.txt");
        std::fs::write(&text, "not a library").unwrap();
        choose_library(cx, window, &text);
        refuses(cx, window, |said| said.contains("notes.txt"));
        drive.save(cx, window, "card-refused");
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let libc = maps
            .lines()
            .filter_map(|line| line.split_whitespace().nth(5))
            .find(|path| path.contains("/libc.so") || path.contains("/ld-musl"))
            .expect("the C library is loaded");
        choose_library(cx, window, Path::new(libc));
        refuses(cx, window, |said| said == tr::spelling::not_checker(libc));
        says(cx, window, &none);
        assert_eq!(device.chosen(), Chosen::System);

        // A folder of dictionaries needs Hunspell, which this computer lacks.
        choose_folder(cx, window, &fixtures());
        refuses(cx, window, |said| said == tr::spelling::no_hunspell());

        // A library chosen by hand is used at once, and kept.
        choose_library(cx, window, &hunspell_itself(drive));
        says(
            cx,
            window,
            &tr::spelling::no_dictionary("Hunspell", LANGUAGES),
        );
        gone(cx, window, "spelling-refused");
        assert!(matches!(device.chosen(), Chosen::Library(_)));
        drive.save(cx, window, "card-library");
        click_label(cx, window, &tr::spelling::use_system());
        says(cx, window, &none);
        assert_eq!(device.chosen(), Chosen::System);
    }

    fn card_with_a_folder(drive: &Drive) {
        let device = Device::default();
        let setup = || drive.hunspell(drive.scratch.join("empty"));
        let mut cx = drive.app(setup(), false, &device);
        let window = drive.sign_in(&mut cx, &device);
        open_general(&mut cx, window);
        type_into_box(&mut cx, window, GENERAL, "gardne hello ");
        open_card(&mut cx, window);
        let none = tr::spelling::no_dictionary("Hunspell", LANGUAGES);
        says(&mut cx, window, &none);
        drive.save(&mut cx, window, "card-no-dictionary");
        choose_folder(&mut cx, window, &drive.scratch.join("empty"));
        refuses(&mut cx, window, |said| said.contains("empty"));

        // A folder chosen is checked with at once, what was already written too.
        let folder = drive.scratch.join("dictionaries");
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["en_US.aff", "en_US.dic"] {
            std::fs::copy(fixtures().join(name), folder.join(name)).unwrap();
        }
        choose_folder(&mut cx, window, &folder);
        let checking = tr::spelling::checking("Hunspell", language_name("en_US"));
        says(&mut cx, window, &checking);
        shows(&mut cx, window, &tr::spelling::folder(folder.display()));
        drive.save(&mut cx, window, "card-folder");
        close_settings(&mut cx, window);
        until_underlined(&mut cx, window);
        drive.save(&mut cx, window, "underlined-without-a-restart");

        // It is checked with in the next run too.
        drop(cx);
        let mut cx = drive.app(setup(), false, &device);
        let window = open(&mut cx, &drive.io, device.profile());
        open_card(&mut cx, window);
        says(&mut cx, window, &checking);

        // Gone, it is said to be, and the system's is used, until the reader lets it go.
        drop(cx);
        std::fs::remove_dir_all(&folder).unwrap();
        let mut cx = drive.app(setup(), false, &device);
        let window = open(&mut cx, &drive.io, device.profile());
        open_card(&mut cx, window);
        refuses(&mut cx, window, |said| {
            said == tr::spelling::gone(folder.display())
        });
        says(&mut cx, window, &none);
        assert!(matches!(device.chosen(), Chosen::Dictionaries(_)));
        drive.save(&mut cx, window, "card-gone");
        click_label(&mut cx, window, &tr::spelling::use_system());
        gone(&mut cx, window, "spelling-refused");
        assert_eq!(device.chosen(), Chosen::System);
    }

    fn card_in_a_flatpak(drive: &Drive) {
        let device = Device::default();
        let mut cx = drive.app(drive.hunspell(fixtures()), true, &device);
        let window = drive.sign_in(&mut cx, &device);
        open_card(&mut cx, window);
        shows(&mut cx, window, &tr::spelling::elsewhere_in_flatpak());
        drive.save(&mut cx, window, "card-flatpak");
        let offered = cx
            .update_window(window, |_, window, _| {
                window
                    .try_find_by_label(&tr::spelling::choose_library())
                    .is_some()
            })
            .unwrap();
        assert!(
            !offered,
            "the host's libraries cannot be loaded in a Flatpak"
        );
    }

    /// The library the system's Hunspell is loaded from.
    fn hunspell_itself(drive: &Drive) -> PathBuf {
        let opened = aspen_client_spelling::open(
            &drive.hunspell(fixtures()),
            &Chosen::System,
            &["en".to_owned()],
        )
        .expect("the system's is never refused")
        .expect("this machine has Hunspell's library");
        opened.found.library.expect("Hunspell is a library")
    }

    /// Stands for the languages in a sentence of the entry's that names this machine's.
    const LANGUAGES: &str = "\u{1}";

    fn open_general(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        settle_on(cx, window, "the conversation", |window| {
            shows_box(window, GENERAL)
        });
    }

    fn open_card(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        shows(cx, window, &tr::settings::title());
        click_label(cx, window, &tr::settings::title());
        reveal_in_settings(cx, window, Section::Language, &tr::spelling::look_again());
    }

    fn close_settings(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        press(cx, window, "escape");
        settle_on(cx, window, "Settings closed", |window| {
            window
                .try_find_by_label(&tr::spelling::look_again())
                .is_none()
        });
    }

    fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
        settle_on(cx, window, label, |window| {
            !window.find_all_by_label(label).is_empty()
        });
    }

    fn element(window: &Window, id: &str) -> Option<ElementSnapshot> {
        window
            .elements()
            .into_iter()
            .find(|element| support::drive::within(element, id))
    }

    fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &str) {
        settle_on(cx, window, &format!("{id} gone"), |window| {
            element(window, id).is_none()
        });
    }

    /// Waits for the entry to say `status`, whatever languages it names for [`LANGUAGES`].
    fn says(cx: &mut HeadlessAppContext, window: AnyWindowHandle, status: &str) {
        settle_on(cx, window, status, |window| {
            let said = element(window, "spelling-status");
            let said = said
                .as_ref()
                .and_then(|said| said.label())
                .unwrap_or_default();
            match status.split_once(LANGUAGES) {
                Some((before, after)) => said
                    .strip_prefix(before)
                    .and_then(|said| said.strip_suffix(after))
                    .is_some_and(|languages| !languages.is_empty()),
                None => said == status,
            }
        });
    }

    /// Waits for the entry to refuse what was chosen, as `said` knows the alert.
    fn refuses(cx: &mut HeadlessAppContext, window: AnyWindowHandle, said: impl Fn(&str) -> bool) {
        settle_on(cx, window, "the refusal", |window| {
            element(window, "spelling-refused")
                .is_some_and(|alert| alert.label().is_some_and(&said))
        });
    }

    fn choose_library(cx: &mut HeadlessAppContext, window: AnyWindowHandle, path: &Path) {
        pick(cx, window, &tr::spelling::choose_library(), path, false);
    }

    fn choose_folder(cx: &mut HeadlessAppContext, window: AnyWindowHandle, path: &Path) {
        pick(cx, window, &tr::spelling::choose_folder(), path, true);
    }

    fn pick(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        button: &str,
        path: &Path,
        folder: bool,
    ) {
        reveal_in_settings(cx, window, Section::Language, button);
        click_label(cx, window, button);
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths(), "{button} opens a file dialog");
        cx.simulate_path_prompt_response(|options| {
            assert_eq!(
                (options.files, options.directories, options.multiple),
                (!folder, folder, false)
            );
            Some(vec![path.to_owned()])
        });
        // The refusal and the buttons may move the rest of the entry.
        reveal_in_settings(cx, window, Section::Language, &tr::spelling::look_again());
    }

    fn holds(cx: &mut HeadlessAppContext, window: AnyWindowHandle, text: &str) {
        settle_on(cx, window, text, |window| {
            box_value(window, GENERAL) == text
        });
    }

    /// Where the message box has an underline of a misspelled word, from its start to its end
    /// across the window, as the screen shows it: the only red in it.
    fn underlined(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<Range<u32>> {
        let image = cx.capture_screenshot(window).unwrap();
        let bounds = cx
            .update_window(window, |_, window, _| {
                message_box(window, GENERAL).expect("the box").bounds()
            })
            .unwrap();
        let scale = image.width() as f32 / f32::from(WINDOW.width);
        let pixel = |at: Pixels| (f32::from(at) * scale) as u32;
        let red = |x: u32| {
            (pixel(bounds.top())..pixel(bounds.bottom())).any(|y| {
                let [r, g, b, _] = image.get_pixel(x, y).0;
                i32::from(r) - i32::from(g.max(b)) > 60
            })
        };
        let columns: Vec<u32> = (pixel(bounds.left())..pixel(bounds.right()))
            .filter(|&x| red(x))
            .collect();
        Some(*columns.first()?..*columns.last()?)
    }

    fn until_underlined(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Range<u32> {
        for _ in 0..100 {
            linger(cx, window, std::time::Duration::from_millis(50));
            if let Some(range) = underlined(cx, window) {
                assert!(
                    range.len() > 20,
                    "an underline as long as a word: {range:?}"
                );
                return range;
            }
        }
        panic!("the misspelled word was never underlined");
    }

    fn until_plain(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        for _ in 0..100 {
            linger(cx, window, std::time::Duration::from_millis(50));
            if underlined(cx, window).is_none() {
                return;
            }
        }
        panic!("the word is still underlined");
    }

    /// Right-clicks the underlined word at `word`.
    fn open_menu_at(cx: &mut HeadlessAppContext, window: AnyWindowHandle, word: &Range<u32>) {
        let width = cx.capture_screenshot(window).unwrap().width();
        let x = px((word.start + 10) as f32 * f32::from(WINDOW.width) / width as f32);
        cx.update_window(window, |_, window, cx| {
            let field = message_box(window, GENERAL).expect("the box").bounds();
            let at = point(x, field.center().y);
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Right, cx);
            window.pointer_up(at, MouseButton::Right, cx);
        })
        .unwrap();
    }

    /// Waits for the menu of the misspelled `word`: named by it, with what it may have been meant
    /// to be, Learn, and what every field's menu has, in that order.
    fn menu_is_of(cx: &mut HeadlessAppContext, window: AnyWindowHandle, word: &str) {
        let name = tr::spelling::misspelled(word);
        settle_on(cx, window, &name, |window| {
            !window.find_all_by_label(&name).is_empty()
                && menu_item(window, &tr::spelling::learn()).is_some()
        });
        cx.update_window(window, |_, window, _| {
            find_with_role(window, &name, Role::Menu);
            let top = |label: &str| {
                menu_item(window, label)
                    .unwrap_or_else(|| panic!("the menu has {label}"))
                    .bounds()
                    .top()
            };
            let order = [
                tr::spelling::learn(),
                tr::menu_bar::cut(),
                tr::menu_bar::copy(),
                tr::menu_bar::paste(),
            ];
            assert!(
                order.is_sorted_by(|a, b| top(a) < top(b)),
                "the menu's order"
            );
        })
        .unwrap();
    }
}
