//! Drives H.264's question, its Settings entry, and the players it feeds headlessly against a
//! running deployment, saving a PNG of each state and checking what the install keeps after each.
//! `cargo run -p aspen_gpui --example h264 -- http://127.0.0.1:19060 <directory> <cisco.so.bz2>`,
//! the last a copy of Cisco's release as Cisco serves it
//! (`libopenh264-2.7.0-linux64.8.so.bz2` from `ciscobinary.openh264.org`), which the drive serves
//! from a listener of its own in Cisco's place, so it never downloads from Cisco.
//!
//! One install declines: the question after the first sign-in, closed by its X; a pressed H.264
//! video opening in the browser with the notice pointing at Settings; Settings' entry downloading,
//! failing once (the listener refuses its first request), and trying again; the video playing in
//! place; Cisco's build removed; and the app opened again over the install, asking nothing.
//! Another accepts by Enter in the question, which shows the download through. Where this machine
//! has a system package at one of the paths the app looks in, Settings says it plays H.264. Each
//! install's system root is an empty directory of the drive's, so this machine's own package
//! does not stand in for the download. Registers its accounts, so the deployment must allow
//! registration without an invite, and needs a deployment that makes posters of H.264 videos.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the h264 example drives OpenH264's question, which is Linux's");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

/// The drive itself: OpenH264, its question, and its Settings entry are Linux's alone.
#[cfg(target_os = "linux")]
mod linux {
    use super::support;
    use aspen_client_api::operations::{self, CreateMessageAnswer};
    use aspen_client_core::i18n::tr;
    use aspen_client_core::media::h264::Question;
    use aspen_client_core::net::{Client, MemoryStorage, Storage};
    use aspen_client_core::preferences::{OPENH264_QUESTION, PreferenceStore};
    use aspen_client_io::{Io, Profile};
    use aspen_client_media::openh264::{self, CISCO_FILE};
    use aspen_gpui::h264::{self, Setup};
    use aspen_gpui::settings::Section;
    use aspen_wire::{AttachmentId, ChannelId};
    use futures::executor::block_on;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::*;
    use serde_json::json;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use support::drive::{
        Kept, WINDOW, click, click_label, linger, no_close_only_buttons, open, reveal_in_settings,
        save, settle, shows_box, sign_in_into,
    };
    use support::upload;

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let origin = args.next().expect("the deployment's origin");
        let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
        let release = std::fs::read(args.next().expect("a copy of Cisco's release, bzip2'd"))
            .expect("reading the copy of Cisco's release");
        std::fs::create_dir_all(&directory).unwrap();
        let scratch = directory.join("install");
        let _ = std::fs::remove_dir_all(&scratch);
        let io = Io::new().unwrap();
        let cisco = Cisco::serve(release);
        let empty_root = scratch.join("root");
        std::fs::create_dir_all(&empty_root).unwrap();
        let setup = |dir: &str| Setup {
            system_root: empty_root.clone(),
            dir: scratch.join(dir),
            release: Some((cisco.url.clone(), cisco.bytes)),
        };

        declining(&origin, &directory, &io, &cisco, setup("declining"));
        accepting(&origin, &directory, &io, &cisco, setup("accepting"));
        println!("h264: every step passed");
    }

    /// An install that declines, then downloads from Settings, plays, removes, and opens again.
    fn declining(origin: &str, directory: &Path, io: &Io, cisco: &Cisco, setup: Setup) {
        let name = support::register(io, origin);
        let me = support::signed_in(io, origin, &name);
        let channel = community(&me);
        let storage: Rc<MemoryStorage> = Rc::new(MemoryStorage::default());
        let vault = Rc::new(Kept::default());
        let profile = || Profile {
            storage: storage.clone(),
            vault: Some(vault.clone()),
            page_origin: None,
        };
        let kept = setup.dir.join(CISCO_FILE);

        let mut cx = support::drive::app();
        install(&mut cx, &setup, io, storage.clone());
        let window = sign_in_into(&mut cx, io, origin, &name, profile(), WINDOW);
        // Asked once the sign-in completes, kept asked as it shows.
        shows(&mut cx, window, &tr::openh264::accept());
        assert_eq!(question(&storage), Question::Asked);
        no_close_only_buttons(&mut cx, window);
        save(&mut cx, window, directory, "question");
        close_dialog(&mut cx, window);
        gone(&mut cx, window, &tr::openh264::accept());
        assert_eq!(question(&storage), Question::Declined);

        // A pressed H.264 video opens in the browser, and the notice says where Settings offers it.
        let first = video(&me, io, channel, "first.mp4");
        shows(&mut cx, window, &tr::play_video("first.mp4"));
        click_label(&mut cx, window, &tr::play_video("first.mp4"));
        let handed = download_url(&me, first);
        let started = Instant::now();
        while cx.opened_url().as_deref() != Some(handed.as_str()) {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the video was not handed to the browser: {:?}",
                cx.opened_url()
            );
            linger(&mut cx, window, Duration::from_millis(100));
        }
        while cx
            .update_window(window, |_, window, cx| window.notifications(cx).is_empty())
            .unwrap()
        {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "no notice pointed at Settings"
            );
            linger(&mut cx, window, Duration::from_millis(100));
        }
        save(&mut cx, window, directory, "handed-off");

        // Settings downloads it: the first try is refused, the second kept.
        click_label(&mut cx, window, &tr::settings::title());
        reveal_in_settings(&mut cx, window, Section::Audio, &tr::openh264::accept());
        save(&mut cx, window, directory, "settings-offer");
        let asked = cisco.asked.load(Ordering::SeqCst);
        cisco.refusing.store(true, Ordering::SeqCst);
        click_label(&mut cx, window, &tr::openh264::accept());
        shows(&mut cx, window, &tr::openh264::refused(503));
        assert!(!kept.exists(), "a refused download was kept");
        // Why it failed takes room of its own, and is brought into view with the button below it.
        in_view(&mut cx, window, &tr::openh264::try_again());
        in_view(&mut cx, window, &tr::openh264::refused(503));
        save(&mut cx, window, directory, "settings-failed");
        click_label(&mut cx, window, &tr::openh264::try_again());
        shows(&mut cx, window, &tr::openh264::remove());
        assert!(kept.exists(), "the download was not kept");
        assert_eq!(cisco.asked.load(Ordering::SeqCst), asked + 2);
        assert_eq!(question(&storage), Question::Accepted);
        save(&mut cx, window, directory, "settings-cisco");
        close_dialog(&mut cx, window);

        // An H.264 video plays in place now, in the browser no more.
        video(&me, io, channel, "second.mp4");
        shows(&mut cx, window, &tr::play_video("second.mp4"));
        click_label(&mut cx, window, &tr::play_video("second.mp4"));
        shows(&mut cx, window, &tr::audio::pause("second.mp4"));
        linger(&mut cx, window, Duration::from_millis(800));
        assert_eq!(cx.opened_url().as_deref(), Some(handed.as_str()));
        save(&mut cx, window, directory, "playing");

        // Removed, it is offered again.
        click_label(&mut cx, window, &tr::settings::title());
        reveal_in_settings(&mut cx, window, Section::Audio, &tr::openh264::remove());
        click_label(&mut cx, window, &tr::openh264::remove());
        shows(&mut cx, window, &tr::openh264::accept());
        assert!(!kept.exists(), "Cisco's build stayed");
        save(&mut cx, window, directory, "settings-removed");
        drop(cx);

        // Opened again over the install, signed in: nothing is asked.
        let mut cx = support::drive::app();
        install(&mut cx, &setup, io, storage.clone());
        let window = open(&mut cx, io, profile());
        // The age answer is kept in the same storage, so it is not asked again either.
        until(&mut cx, window, "general's message box", |window| {
            shows_box(window, "general")
        });
        linger(&mut cx, window, Duration::from_secs(2));
        cx.update_window(window, |_, window, _| {
            assert!(
                window.try_find_by_label(&tr::openh264::accept()).is_none(),
                "the question was asked again"
            );
        })
        .unwrap();
        assert_eq!(question(&storage), Question::Accepted);
        save(&mut cx, window, directory, "reopened");
    }

    /// An install that accepts by Enter in the question, then sees the system's package where this
    /// machine has one.
    fn accepting(origin: &str, directory: &Path, io: &Io, cisco: &Cisco, setup: Setup) {
        let name = support::register(io, origin);
        let me = support::signed_in(io, origin, &name);
        let channel = community(&me);
        let storage: Rc<MemoryStorage> = Rc::new(MemoryStorage::default());
        let profile = Profile {
            storage: storage.clone(),
            vault: Some(Rc::new(Kept::default())),
            page_origin: None,
        };
        let kept = setup.dir.join(CISCO_FILE);
        let asked = cisco.asked.load(Ordering::SeqCst);

        let mut cx = support::drive::app();
        install(&mut cx, &setup, io, storage.clone());
        let window = sign_in_into(&mut cx, io, origin, &name, profile, WINDOW);
        shows(&mut cx, window, &tr::openh264::accept());
        // Accept is the default: Enter downloads.
        cx.update_window(window, |_, window, cx| window.press("enter", cx))
            .unwrap();
        shows(&mut cx, window, &tr::openh264::done());
        assert_eq!(cisco.asked.load(Ordering::SeqCst), asked + 1);
        assert!(kept.exists(), "the download was not kept");
        assert_eq!(question(&storage), Question::Accepted);
        save(&mut cx, window, directory, "question-done");
        close_dialog(&mut cx, window);
        gone(&mut cx, window, &tr::openh264::done());
        assert_eq!(question(&storage), Question::Accepted);

        video(&me, io, channel, "third.mp4");
        shows(&mut cx, window, &tr::play_video("third.mp4"));
        click_label(&mut cx, window, &tr::play_video("third.mp4"));
        shows(&mut cx, window, &tr::audio::pause("third.mp4"));
        assert_eq!(cx.opened_url(), None, "a video went to the browser");

        // The system's package, where this machine has one, comes before Cisco's build.
        let system = Path::new("/");
        match openh264::find(system, &kept) {
            Some(found) if found.origin == openh264::Origin::System => {
                let setup = Setup {
                    system_root: system.to_owned(),
                    ..setup
                };
                install(&mut cx, &setup, io, storage.clone());
                click_label(&mut cx, window, &tr::settings::title());
                let from_system = tr::openh264::from_system(found.version.to_string());
                reveal_in_settings(&mut cx, window, Section::Audio, &from_system);
                cx.update_window(window, |_, window, _| {
                    assert!(
                        window.try_find_by_label(&tr::openh264::remove()).is_none(),
                        "the system's package is offered for removal"
                    );
                    assert!(
                        window.try_find_by_label(&tr::openh264::accept()).is_none(),
                        "a download is offered beside the system's package"
                    );
                })
                .unwrap();
                save(&mut cx, window, directory, "settings-system");
                println!(
                    "the system's OpenH264 {} at {}",
                    found.version,
                    found.path.display()
                );
            }
            _ => println!("no system package of OpenH264 here, so Settings is not checked for one"),
        }
    }

    /// Looks for OpenH264 as the app does at its start, by `setup`.
    fn install(cx: &mut HeadlessAppContext, setup: &Setup, io: &Io, storage: Rc<MemoryStorage>) {
        let setup = setup.clone();
        let io = io.clone();
        cx.update(|cx| h264::install(setup, io, storage, cx));
    }

    fn question(storage: &Rc<MemoryStorage>) -> Question {
        let storage: Rc<dyn Storage> = storage.clone();
        PreferenceStore::new(storage).device(&OPENH264_QUESTION)
    }

    /// Closes the dialog on top by its X, and waits until it has gone, so no later press lands on
    /// it.
    fn close_dialog(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        let layer = cx
            .update_window(window, |_, window, cx| {
                // Within the dialog's layer: a notice's X, over it or not, is labelled Close too.
                let dialog = window
                    .find_all_by_role(Role::Dialog)
                    .pop()
                    .expect("a dialog");
                let layer = dialog.path().last().expect("the dialog's layer").clone();
                let close = window.within(layer.clone()).find_by_label(&tr::close());
                click(window, &close, cx);
                layer
            })
            .unwrap();
        until(cx, window, "the dialog closed", |window| {
            window
                .find_all_by_role(Role::Dialog)
                .iter()
                .all(|dialog| dialog.path().last() != Some(&layer))
        });
    }

    /// Cisco's server, as the drive stands it in: a listener on this machine serving `release` a
    /// piece at a time, refusing a request with 503 while `refusing` is set, so a failure and
    /// trying again are seen.
    struct Cisco {
        url: String,
        bytes: u64,
        asked: Arc<AtomicUsize>,
        refusing: Arc<AtomicBool>,
    }

    impl Cisco {
        fn serve(release: Vec<u8>) -> Cisco {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!(
                "http://{}/libopenh264-2.7.0-linux64.8.so.bz2",
                listener.local_addr().unwrap()
            );
            let asked = Arc::new(AtomicUsize::new(0));
            let bytes = release.len() as u64;
            let refusing = Arc::new(AtomicBool::new(false));
            let (counted, refused) = (asked.clone(), refusing.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut request = Vec::new();
                    let mut buffer = [0; 1024];
                    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                        match stream.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(read) => request.extend_from_slice(&buffer[..read]),
                        }
                    }
                    counted.fetch_add(1, Ordering::SeqCst);
                    if refused.swap(false, Ordering::SeqCst) {
                        let _ = stream.write_all(
                            b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        );
                        continue;
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/x-bzip2\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        release.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    // In pieces, a little apart, as a download over the network arrives.
                    for piece in release.chunks(release.len().div_ceil(8)) {
                        if stream.write_all(piece).is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(120));
                    }
                }
            });
            Cisco {
                url,
                bytes,
                asked,
                refusing,
            }
        }
    }

    /// Makes a community of the reader's own, returning the text channel it starts with.
    fn community(me: &Client) -> ChannelId {
        let name = format!("H.264 {}", fastrand::u16(..));
        let community = block_on(me.call(operations::create_community(
            &Default::default(),
            &support::request(json!({ "name": name })),
        )))
        .expect("making the community")
        .record;
        support::default_channel(&community)
    }

    /// Posts the H.264 fixture as `name` in `channel`, once the deployment has made its poster.
    fn video(me: &Client, io: &Io, channel: ChannelId, name: &str) -> AttachmentId {
        let bytes = include_bytes!("../../media/tests/fixtures/sync-h264.mp4").to_vec();
        let attachment = upload(me, io, bytes, name, "video/mp4", json!({}));
        let started = Instant::now();
        loop {
            let record =
                block_on(me.call(operations::get_attachment(&attachment))).expect("reading it");
            if record.preview.is_some() {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(90),
                "no poster of {name} was made"
            );
            std::thread::sleep(Duration::from_millis(250));
        }
        let posted = block_on(me.call(operations::create_message(
            &channel,
            &support::request(json!({ "content": name, "attachments": [attachment] })),
        )))
        .expect("posting");
        if let CreateMessageAnswer::Status202(held) = posted {
            panic!("{name} was held: {held:?}");
        }
        attachment
    }

    /// Where the attachment's file is read from, which a hand-off opens.
    fn download_url(me: &Client, attachment: AttachmentId) -> String {
        block_on(me.call(operations::get_attachment(&attachment)))
            .expect("reading it")
            .download_url
    }

    /// Runs the app until something labelled `label` is drawn.
    fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
        until(cx, window, &format!("{label:?} drawn"), |window| {
            !window.find_all_by_label(label).is_empty()
        });
    }

    /// Fails unless what is labelled `label` lies whole within Settings' section shown.
    fn in_view(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
        linger(cx, window, Duration::from_millis(100));
        cx.update_window(window, |_, window, _| {
            let (at, panel) = (
                window.find_by_label(label).bounds(),
                window.find("settings").bounds(),
            );
            assert!(
                at.top() >= panel.top() && at.bottom() <= panel.bottom(),
                "{label:?} at {at:?} is out of {panel:?}"
            );
        })
        .unwrap();
    }

    /// Runs the app until nothing labelled `label` is drawn.
    fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
        until(cx, window, &format!("{label:?} gone"), |window| {
            window.find_all_by_label(label).is_empty()
        });
    }

    /// Runs the app until `done` holds, naming what it holds when it does not within half a minute.
    fn until(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        what: &str,
        mut done: impl FnMut(&mut Window) -> bool,
    ) {
        let started = Instant::now();
        let mut held = false;
        settle(cx, window, |window| {
            held = done(window);
            held || started.elapsed() > Duration::from_secs(30)
        });
        if !held {
            cx.update_window(window, |_, window, _| {
                for element in window.elements() {
                    if let Some(label) = element.label() {
                        println!("{:?} {label:?} {:?}", element.role(), element.value());
                    }
                }
            })
            .unwrap();
            panic!("waited in vain for {what}");
        }
    }
}
