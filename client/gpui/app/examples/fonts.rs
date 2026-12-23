//! Drives Settings' Fonts headlessly against a running deployment, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example fonts -- <origin> <directory>`. The font library is kept in
//! `<directory>/library`, emptied as the driver starts.
//!
//! Registers an account and signs in. In Settings, adds Inclusive Sans's two files, Intel One
//! Mono as a WOFF file the driver makes, a WOFF2 file, and a text file: the two families are
//! listed with their files' counts, and the last two are refused, each by its file's name.
//! Chooses Intel One Mono for text and Inclusive Sans for code from menus that show each family
//! in itself, and finds the window's text drawn under the alias Intel One Mono is registered as.
//! Doubles the system's text size: text in rems grows and the layout's widths do not. Removes
//! Intel One Mono: text falls back to Aspen's own and the choice is forgotten. Then opens the
//! app again over the same install before anyone signs in, with a family the library no longer
//! holds chosen for text: code is drawn in Inclusive Sans at once, and the stale choice is
//! forgotten. Then signs in again over the install three times: with the library's index no longer
//! readable, code is drawn in Aspen's own, Inclusive Sans stays remembered, and Settings says the
//! library could not be read; with the index back, Inclusive Sans is drawn again; and with none of
//! its files a font any more, Aspen's own is drawn and the choice forgotten. Linux, FreeBSD, and
//! macOS only, where the app keeps a library. The deployment must allow registration without an
//! invite.

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
fn main() {
    drive::main();
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
fn main() {
    eprintln!("the font library is kept on Linux, FreeBSD, and macOS only");
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "macos"))]
mod drive {
    use crate::support;
    use aspen_client_core::font_library::FontRole;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::{MemoryStorage, Storage};
    use aspen_client_io::{Io, Profile};
    use aspen_gpui::settings::Section;
    use aspen_gpui::{fonts, system_text_size};
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::*;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use support::admin::{SCREENS, press_role, settle, shows};
    use support::drive::{WINDOW, answer_yes, chosen, click, open_at, reveal_in_settings, save};

    const FONTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../fonts");

    /// Wraps the TrueType or OpenType file `sfnt` as WOFF 1, each table stored as it is, which
    /// WOFF allows where a table's compressed length equals its length.
    fn woff(sfnt: &[u8]) -> Vec<u8> {
        let be16 = |at: usize| u16::from_be_bytes([sfnt[at], sfnt[at + 1]]);
        let be32 = |at: usize| u32::from_be_bytes(sfnt[at..at + 4].try_into().unwrap());
        let count = usize::from(be16(4));
        let padded = |length: usize| length.div_ceil(4) * 4;
        let mut directory = Vec::new();
        let mut data = Vec::new();
        let mut at = 44 + 20 * count;
        let mut sfnt_size = 12 + 16 * count;
        for table in 0..count {
            let record = 12 + 16 * table;
            let (offset, length) = (be32(record + 8) as usize, be32(record + 12) as usize);
            directory.extend_from_slice(&sfnt[record..record + 4]);
            directory.extend_from_slice(&u32::try_from(at).unwrap().to_be_bytes());
            directory.extend_from_slice(&be32(record + 12).to_be_bytes());
            directory.extend_from_slice(&be32(record + 12).to_be_bytes());
            directory.extend_from_slice(&be32(record + 4).to_be_bytes());
            data.extend_from_slice(&sfnt[offset..offset + length]);
            data.resize(data.len() + padded(length) - length, 0);
            at += padded(length);
            sfnt_size += padded(length);
        }
        let mut file = Vec::new();
        file.extend_from_slice(b"wOFF");
        file.extend_from_slice(&sfnt[0..4]);
        file.extend_from_slice(&u32::try_from(at).unwrap().to_be_bytes());
        file.extend_from_slice(&be16(4).to_be_bytes());
        file.extend_from_slice(&0u16.to_be_bytes());
        file.extend_from_slice(&u32::try_from(sfnt_size).unwrap().to_be_bytes());
        file.extend_from_slice(&1u16.to_be_bytes());
        file.extend_from_slice(&0u16.to_be_bytes());
        // No metadata and no private data: their offsets and lengths are zero.
        file.extend_from_slice(&[0; 20]);
        file.extend_from_slice(&directory);
        file.extend_from_slice(&data);
        file
    }

    /// The files the driver adds: Inclusive Sans's two, Intel One Mono as WOFF, a WOFF2 file,
    /// and a text file.
    fn files(directory: &Path) -> Vec<PathBuf> {
        let picked = directory.join("picked");
        std::fs::create_dir_all(&picked).unwrap();
        let intel = std::fs::read(format!("{FONTS}/intelonemono/IntelOneMono[wght].ttf")).unwrap();
        std::fs::write(picked.join("IntelOneMono.woff"), woff(&intel)).unwrap();
        std::fs::write(picked.join("Packed.woff2"), b"wOF2\0\x01\0\0 and the rest").unwrap();
        std::fs::write(picked.join("notes.txt"), "not a font").unwrap();
        vec![
            PathBuf::from(format!("{FONTS}/inclusivesans/InclusiveSans[wght].ttf")),
            PathBuf::from(format!(
                "{FONTS}/inclusivesans/InclusiveSans-Italic[wght].ttf"
            )),
            picked.join("IntelOneMono.woff"),
            picked.join("Packed.woff2"),
            picked.join("notes.txt"),
        ]
    }

    /// Chooses `family` for `role` from its menu, which shows `now`, and waits for the window to
    /// draw that role's text under the family's alias.
    fn choose(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        role: FontRole,
        now: &str,
        family: &str,
        directory: &Path,
    ) {
        let label = match role {
            FontRole::Text => tr::fonts::text(),
            FontRole::Code => tr::fonts::code(),
        };
        reveal_in_settings(cx, window, Section::Fonts, &label);
        chosen(cx, window, &label, now);
        press_role(cx, window, &label, Role::Button);
        settle(cx, window, "the family in the menu", |window| {
            window
                .find_all_by_role(Role::MenuItem)
                .iter()
                .any(|item| item.label() == Some(family))
        });
        // Each choice is drawn in itself: Aspen's own beside the library's families.
        save(
            cx,
            window,
            directory,
            &format!("menu-{label}").to_lowercase(),
        );
        cx.update_window(window, |_, window, cx| {
            let item = window
                .find_all_by_role(Role::MenuItem)
                .into_iter()
                .find(|item| item.label() == Some(family))
                .unwrap();
            click(window, &item, cx);
        })
        .unwrap();
        chosen(cx, window, &label, family);
        let alias = cx
            .update(|cx| fonts::library::alias_of(family, cx))
            .expect("the family registered");
        cx.update(|cx| {
            assert_eq!(fonts::chosen(role, cx).as_ref(), Some(&alias));
            let drawn = match role {
                FontRole::Text => fonts::text(cx),
                FontRole::Code => fonts::code(cx),
            };
            assert_eq!(drawn.family, alias);
            assert_eq!(
                cx.theme().font_family,
                fonts::text(cx).family,
                "the window's text is drawn in the text font"
            );
        });
    }

    /// The bounds of the element labelled `label` with `role`.
    fn bounds_of(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        label: &str,
        role: Role,
    ) -> Bounds<Pixels> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            support::drive::find_with_role(window, label, role).bounds()
        })
        .unwrap()
    }

    /// Text grows with the system's text size.
    fn system_size(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
        // A line of the section, sized in rems as all text is.
        let line = tr::fonts::files(2);
        reveal_in_settings(cx, window, Section::Fonts, &line);
        let before = bounds_of(cx, window, &line, Role::Label).size.height;
        cx.update(|cx| system_text_size::set(2., cx));
        settle(cx, window, "text drawn larger", |window| {
            support::drive::find_with_role(window, &line, Role::Label)
                .bounds()
                .size
                .height
                > before * 1.8
        });
        reveal_in_settings(cx, window, Section::Fonts, &line);
        save(cx, window, directory, "system-size-double");
        cx.update(|cx| system_text_size::set(1., cx));
        settle(cx, window, "text drawn at its size", |window| {
            support::drive::find_with_role(window, &line, Role::Label)
                .bounds()
                .size
                .height
                == before
        });
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let origin = args.next().expect("the deployment's origin");
        let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
        let library = directory.join("library");
        if library.exists() {
            std::fs::remove_dir_all(&library).unwrap();
        }
        std::fs::create_dir_all(&directory).unwrap();
        SCREENS.set(directory.clone()).unwrap();
        let io = Io::new().unwrap();
        let name = support::register(&io, &origin);

        let mut cx = support::drive::app();
        cx.update(|cx| fonts::library::install(library.clone(), cx));
        let storage = Rc::new(MemoryStorage::default());
        let window =
            support::drive::sign_in_over(&mut cx, &io, &origin, &name, storage.clone(), WINDOW);
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        press_role(&mut cx, window, &tr::settings::title(), Role::Button);
        reveal_in_settings(&mut cx, window, Section::Fonts, &tr::fonts::add());
        shows(&mut cx, window, &tr::fonts::no_fonts());
        save(&mut cx, window, &directory, "empty");

        press_role(&mut cx, window, &tr::fonts::add(), Role::Button);
        settle(&mut cx, window, "the file picker", |_| true);
        assert!(
            cx.did_prompt_for_paths(),
            "Add font files opens a file picker"
        );
        let picked = files(&directory);
        cx.simulate_path_prompt_response(|options| {
            assert!(options.files && options.multiple && !options.directories);
            Some(picked)
        });
        for family in ["Inclusive Sans", "Intel One Mono"] {
            shows(&mut cx, window, &tr::fonts::remove_family(family));
        }
        shows(&mut cx, window, &tr::fonts::files(2));
        shows(&mut cx, window, &tr::fonts::files(1));
        shows(&mut cx, window, &tr::fonts::woff2("Packed.woff2"));
        shows(&mut cx, window, &tr::fonts::unrecognized("notes.txt"));
        reveal_in_settings(&mut cx, window, Section::Fonts, &tr::fonts::add());
        save(&mut cx, window, &directory, "added");
        choose(
            &mut cx,
            window,
            FontRole::Text,
            &tr::fonts::text_default(),
            "Intel One Mono",
            &directory,
        );
        choose(
            &mut cx,
            window,
            FontRole::Code,
            &tr::fonts::code_default(),
            "Inclusive Sans",
            &directory,
        );
        assert_eq!(
            storage.get(FontRole::Text.storage_key()).as_deref(),
            Some("Intel One Mono")
        );
        assert_eq!(
            storage.get(FontRole::Code.storage_key()).as_deref(),
            Some("Inclusive Sans")
        );
        reveal_in_settings(&mut cx, window, Section::Fonts, &tr::fonts::add());
        save(&mut cx, window, &directory, "chosen");

        system_size(&mut cx, window, &directory);

        let remove = tr::fonts::remove_family("Intel One Mono");
        reveal_in_settings(&mut cx, window, Section::Fonts, &remove);
        press_role(&mut cx, window, &remove, Role::Button);
        chosen(
            &mut cx,
            window,
            &tr::fonts::text(),
            &tr::fonts::text_default(),
        );
        cx.update(|cx| {
            assert_eq!(fonts::chosen(FontRole::Text, cx), None);
            assert_eq!(
                cx.theme().font_family.as_ref(),
                fonts::own_family(FontRole::Text)
            );
        });
        assert_eq!(storage.get(FontRole::Text.storage_key()), None);
        assert_eq!(
            std::fs::read_dir(library.join("files")).unwrap().count(),
            2,
            "Intel One Mono's file is deleted and Inclusive Sans's two are kept"
        );
        reveal_in_settings(&mut cx, window, Section::Fonts, &tr::fonts::add());
        save(&mut cx, window, &directory, "removed");
        drop(cx);

        // The app opened again over the install, before anyone signs in.
        let reopened: Rc<MemoryStorage> = Rc::new(MemoryStorage::default());
        reopened.set(FontRole::Text.storage_key(), "Intel One Mono");
        reopened.set(FontRole::Code.storage_key(), "Inclusive Sans");
        let mut cx = support::drive::app();
        cx.update(|cx| fonts::library::install(library.clone(), cx));
        let window = open_at(
            &mut cx,
            &io,
            Profile {
                storage: reopened.clone(),
                vault: None,
                page_origin: None,
            },
            WINDOW,
        );
        shows(&mut cx, window, &tr::age_gate::question());
        cx.update(|cx| {
            let alias = fonts::library::alias_of("Inclusive Sans", cx)
                .expect("the chosen family registered as the app opens");
            assert_eq!(fonts::chosen(FontRole::Code, cx), Some(alias));
            assert_eq!(fonts::chosen(FontRole::Text, cx), None);
        });
        assert_eq!(reopened.get(FontRole::Text.storage_key()), None);
        assert_eq!(
            reopened.get(FontRole::Code.storage_key()).as_deref(),
            Some("Inclusive Sans")
        );
        save(&mut cx, window, &directory, "reopened");
        answer_yes(&mut cx, window);
        drop(cx);
        unusable(&io, &origin, &name, &library, &directory);
        println!("the fonts driver passed");
    }

    /// The app opened again over the install and signed in afresh, with `storage` remembering
    /// Inclusive Sans for code as the app opens.
    fn reopened(
        io: &Io,
        origin: &str,
        name: &str,
        library: &Path,
    ) -> (HeadlessAppContext, AnyWindowHandle, Rc<MemoryStorage>) {
        let storage = Rc::new(MemoryStorage::default());
        storage.set(FontRole::Code.storage_key(), "Inclusive Sans");
        let mut cx = support::drive::app();
        cx.update(|cx| fonts::library::install(library.to_path_buf(), cx));
        let window =
            support::drive::sign_in_over(&mut cx, io, origin, name, storage.clone(), WINDOW);
        (cx, window, storage)
    }

    /// Opens the app over the install with its index unreadable: code is drawn in Aspen's own,
    /// Inclusive Sans stays remembered, and Settings says the library could not be read. With the
    /// index back, the next launch draws Inclusive Sans. With none of Inclusive Sans's files a
    /// font, the next draws Aspen's own and forgets the choice.
    fn unusable(io: &Io, origin: &str, name: &str, library: &Path, directory: &Path) {
        let index = library.join("faces.json");
        let kept = std::fs::read(&index).unwrap();
        std::fs::write(&index, b"not an index").unwrap();
        let (mut cx, window, storage) = reopened(io, origin, name, library);
        cx.update(|cx| assert_eq!(fonts::chosen(FontRole::Code, cx), None));
        assert_eq!(
            storage.get(FontRole::Code.storage_key()).as_deref(),
            Some("Inclusive Sans"),
            "a library that cannot be read keeps the choice"
        );
        press_role(&mut cx, window, &tr::settings::title(), Role::Button);
        reveal_in_settings(
            &mut cx,
            window,
            Section::Fonts,
            &tr::fonts::read_failed_app(),
        );
        save(&mut cx, window, directory, "library-unreadable");
        drop(cx);

        std::fs::write(&index, kept).unwrap();
        let (mut cx, _, _) = reopened(io, origin, name, library);
        cx.update(|cx| {
            let alias = fonts::library::alias_of("Inclusive Sans", cx)
                .expect("the kept choice registered once the library reads again");
            assert_eq!(fonts::chosen(FontRole::Code, cx), Some(alias));
        });
        drop(cx);

        let files = std::fs::read_dir(library.join("files")).unwrap();
        for file in files {
            std::fs::write(file.unwrap().path(), b"no font").unwrap();
        }
        let (mut cx, window, storage) = reopened(io, origin, name, library);
        cx.update(|cx| {
            assert_eq!(fonts::chosen(FontRole::Code, cx), None);
            assert_eq!(fonts::library::alias_of("Inclusive Sans", cx), None);
        });
        assert_eq!(
            storage.get(FontRole::Code.storage_key()),
            None,
            "a family none of whose files can be drawn is forgotten"
        );
        press_role(&mut cx, window, &tr::settings::title(), Role::Button);
        reveal_in_settings(&mut cx, window, Section::Fonts, &tr::fonts::add());
        chosen(
            &mut cx,
            window,
            &tr::fonts::code(),
            &tr::fonts::code_default(),
        );
        save(&mut cx, window, directory, "family-undrawable");
    }
}
