//! Drives running in the background headlessly against a running deployment and its voice
//! server, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example background -- http://127.0.0.1:19900 <directory>`.
//! The app is given a shell that records what it is asked (`background::Shell`), as the desktop
//! shell's tray and files would take it. Closing the window hides it, telling the reader once;
//! the tray's menu shows and hides it, in the language shown and its direction, and mutes the
//! call under the account, greyed while a moderator's mute stands. Settings' Desktop app section
//! turns both choices, reading each back. While a message waits for its file to upload, a close
//! that hides asks nothing, the tray's Quit asks, staying ends the quit so the next close hides,
//! the system's quit (macOS's Quit from the Dock, logging out) asks and is held until staying ends
//! it, the system's SIGTERM quits at once without asking, after which a close asks rather than
//! hides, and with hiding off a close asks and leaving closes the window. The app's HTTP goes
//! through a proxy the driver runs, which passes an upload's bytes on slowly, so the message waits
//! for its file for as long as the driver asks about it (`slow_uploads`). The calls speak a tone
//! (`CallAudio`), so the machine's microphone is never opened. The deployment must allow
//! registration without an invite. A development build only, since the address is plain HTTP at
//! this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_gpui::background::{self, Keeper, Kept, Shell, Tray, TrayAction, TrayCall, TrayItem};
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use support::drive::{
    click_label, linger, message_box, press, reveal_in_settings, save, settle, shows_box, sign_in,
    type_into_box,
};

/// What the app asked of the shell.
struct Recording {
    kept: Cell<Kept>,
    trays: RefCell<Vec<Tray>>,
    opens_at_login: Cell<bool>,
}

impl Shell for Recording {
    fn kept(&self) -> Kept {
        self.kept.get()
    }

    fn keep(&self, kept: Kept) {
        self.kept.set(kept);
    }

    fn keeper(&self) -> Option<Keeper> {
        Some(Keeper::Tray)
    }

    fn show_tray(&self, tray: &Tray) {
        self.trays.borrow_mut().push(tray.clone());
    }

    fn opens_at_login(&self) -> Option<bool> {
        Some(self.opens_at_login.get())
    }

    fn set_opens_at_login(&self, open: bool) -> Result<(), String> {
        self.opens_at_login.set(open);
        Ok(())
    }
}

impl Recording {
    fn tray(&self) -> Tray {
        self.trays.borrow().last().cloned().expect("a tray shown")
    }
}

/// Waits until the tray shows what `done` looks for.
fn tray_shows(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    shell: &Recording,
    what: &str,
    done: impl Fn(&Tray) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        linger(cx, window, Duration::from_millis(50));
        if shell.trays.borrow().last().is_some_and(&done) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the tray never showed {what}: {:?}",
            shell.trays.borrow().last()
        );
    }
}

/// The tray for a window `shown` or hidden, during `call` or none, in the language shown.
fn expected(shown: bool, call: Option<TrayCall>) -> Vec<TrayItem> {
    background::tray(shown, call).items
}

fn shown(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.is_shown())
        .unwrap()
}

/// Asks to close the window, as the system or the title bar's X does, and answers whether it
/// closes.
fn close(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, cx| {
        background::close_requested(window, cx)
    })
    .unwrap()
}

fn act(cx: &mut HeadlessAppContext, window: AnyWindowHandle, action: TrayAction) {
    cx.update_window(window, |_, window, cx| background::act(action, window, cx))
        .unwrap();
}

fn has(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        !window.find_all_by_label(label).is_empty()
    })
    .unwrap()
}

/// Waits for something labelled `label`; a call's marks may show in the sidebar too.
fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        !window.find_all_by_label(label).is_empty()
    });
}

fn gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, |window| {
        window.find_all_by_label(label).is_empty()
    });
}

fn checked(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) -> Option<bool> {
    cx.update_window(window, |_, window, _| window.find_by_label(label).checked())
        .unwrap()
}

/// Chooses the language named `name` in Settings, which is open.
fn choose_language(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    let label = tr::settings::language_label();
    reveal_in_settings(cx, window, &label);
    click_label(cx, window, &label);
    shows(cx, window, name);
    click_label(cx, window, name);
    shows(cx, window, &tr::settings::language_label());
}

/// A file of `bytes` zeros, sparse on disk.
fn large_file(directory: &Path, bytes: u64) -> PathBuf {
    let path = directory.join("large.bin");
    std::fs::File::create(&path)
        .and_then(|file| file.set_len(bytes))
        .expect("making the large file");
    path
}

/// How fast the proxy passes an upload's bytes on: a 64 MiB file takes a minute, longer than
/// the driver asks about it.
const UPLOAD_BYTES_PER_SECOND: usize = 1024 * 1024;

/// Runs an HTTP proxy on this machine that the app's requests (reqwest, which follows
/// `HTTP_PROXY`) go through, passing each `PUT`'s body on at [`UPLOAD_BYTES_PER_SECOND`] and the
/// rest as it comes, and answers its address. The event stream's WebSocket goes direct. Each
/// request is sent on with `Connection: close`, so every request is one connection here and
/// none follows a slow one unseen.
fn slow_uploads() -> String {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind("127.0.0.1:0").expect("the proxy's port");
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(client.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let mut parts = line.split_whitespace();
                let (Some(method), Some(target), Some(version)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return;
                };
                let url = url::Url::parse(target).expect("an absolute URL, as a proxy is sent");
                let host = format!(
                    "{}:{}",
                    url.host_str().unwrap(),
                    url.port_or_known_default().unwrap()
                );
                let path = &url[url::Position::BeforePath..];
                let mut head = format!("{method} {path} {version}\r\n");
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header == "\r\n" || header.is_empty() {
                        break;
                    }
                    let name = header.split(':').next().unwrap_or("").to_ascii_lowercase();
                    if name != "connection" && name != "proxy-connection" {
                        head.push_str(&header);
                    }
                }
                head.push_str("Connection: close\r\n\r\n");
                let Ok(mut upstream) = TcpStream::connect(&host) else {
                    return;
                };
                upstream.write_all(head.as_bytes()).unwrap();
                let mut answer = upstream.try_clone().unwrap();
                let mut client = client;
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut answer, &mut client);
                    let _ = client.shutdown(std::net::Shutdown::Both);
                });
                let slow = method == "PUT";
                let mut piece = vec![
                    0;
                    if slow {
                        UPLOAD_BYTES_PER_SECOND / 10
                    } else {
                        64 * 1024
                    }
                ];
                loop {
                    let Ok(read) = reader.read(&mut piece) else {
                        return;
                    };
                    if read == 0 || upstream.write_all(&piece[..read]).is_err() {
                        return;
                    }
                    if slow {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            });
        }
    });
    address
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let proxy = slow_uploads();
    // SAFETY: set before the app starts a thread that reads the environment.
    unsafe {
        std::env::set_var("HTTP_PROXY", &proxy);
        std::env::remove_var("NO_PROXY");
    }

    let io = aspen_client_io::Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let name = support::register(&io, &origin);
    let lounge = support::voice_community(&io, &origin, &owner_name, &name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    // A text channel beside the call, for the message that waits on its file.
    let community = block_on(owner.call(operations::get_channel(&lounge)))
        .expect("reading the voice channel")
        .community
        .expect("a community's channel");
    block_on(
        owner.call(operations::create_channel(
            &serde_json::from_value(json!({
                "community": community, "name": "uploads", "sortIndex": 2, "ty": "text",
            }))
            .unwrap(),
        )),
    )
    .expect("making the text channel");
    let me = support::signed_in(&io, &origin, &name)
        .session()
        .expect("a session")
        .user_id;

    let shell = Rc::new(Recording {
        kept: Cell::new(Kept::default()),
        trays: RefCell::new(Vec::new()),
        opens_at_login: Cell::new(false),
    });
    let mut cx = support::drive::app();
    cx.update(|cx| background::install(shell.clone(), cx));
    let window = sign_in(&mut cx, &io, &origin, &name);
    cx.update_window(window, |_, window, cx| background::attach(window, cx))
        .unwrap();
    shows(&mut cx, window, "Lounge");

    // Shown, the tray offers to hide it, and to quit.
    tray_shows(&mut cx, window, &shell, "Hide", |tray| {
        tray.items == expected(true, None)
    });
    let tray = shell.tray();
    assert_eq!(tray.tooltip, tr::desktop_background::tooltip());
    assert!(!tray.right_to_left);
    assert_eq!(
        tray.items,
        [
            TrayItem::ShowOrHide(tr::desktop_background::hide()),
            TrayItem::Separator,
            TrayItem::Quit(tr::desktop_background::quit()),
        ]
    );

    // Closed, the window hides rather than closing, and the reader is told once.
    assert!(!close(&mut cx, window), "a close hides the window");
    assert!(!shown(&mut cx, window));
    assert!(
        shell.kept().told,
        "the first hide is told, and kept as told"
    );
    tray_shows(&mut cx, window, &shell, "Show", |tray| {
        tray.items == expected(false, None)
    });
    act(&mut cx, window, TrayAction::ShowOrHide);
    assert!(shown(&mut cx, window));
    tray_shows(&mut cx, window, &shell, "Hide", |tray| {
        tray.items == expected(true, None)
    });
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "shown-again");
    act(&mut cx, window, TrayAction::ShowOrHide);
    assert!(!shown(&mut cx, window), "the tray's Hide hides it");
    act(&mut cx, window, TrayAction::Activate);
    assert!(shown(&mut cx, window), "clicking the icon shows it");

    // Settings' Desktop app section turns opening at sign-in, read back from the shell.
    click_label(&mut cx, window, &tr::settings::title());
    let hide_on_close = tr::desktop_background::hide_on_close();
    let open_at_login = tr::desktop_background::open_at_login();
    shows(&mut cx, window, &hide_on_close);
    reveal_in_settings(&mut cx, window, &open_at_login);
    assert_eq!(checked(&mut cx, window, &hide_on_close), Some(true));
    assert_eq!(checked(&mut cx, window, &open_at_login), Some(false));
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "settings");
    click_label(&mut cx, window, &open_at_login);
    settle(&mut cx, window, |window| {
        window.find_by_label(&open_at_login).checked() == Some(true)
    });
    assert!(shell.opens_at_login.get());
    click_label(&mut cx, window, &open_at_login);
    settle(&mut cx, window, |window| {
        window.find_by_label(&open_at_login).checked() == Some(false)
    });
    assert!(!shell.opens_at_login.get());

    // The tray speaks the language shown, and reads right to left where it does.
    let english = shell.tray();
    choose_language(&mut cx, window, &tr::settings::pseudo_mirrored());
    tray_shows(&mut cx, window, &shell, "right to left", |tray| {
        tray.right_to_left && tray.items == expected(true, None)
    });
    assert_ne!(
        shell.tray().items,
        english.items,
        "the words are the language's"
    );
    choose_language(&mut cx, window, "English");
    tray_shows(&mut cx, window, &shell, "English", |tray| *tray == english);
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &hide_on_close);

    // In a call, the tray mutes it: ticked while muted, greyed while a moderator's mute stands,
    // and gone with the call.
    click_label(&mut cx, window, "Lounge");
    shows(&mut cx, window, &tr::voice::connected());
    let unmuted = TrayCall {
        muted: false,
        can_mute: true,
    };
    tray_shows(&mut cx, window, &shell, "Mute", |tray| {
        tray.items == expected(true, Some(unmuted))
    });
    act(&mut cx, window, TrayAction::ToggleMute);
    shows(&mut cx, window, &tr::voice::unmute());
    tray_shows(&mut cx, window, &shell, "Mute ticked", |tray| {
        tray.items
            == expected(
                true,
                Some(TrayCall {
                    muted: true,
                    can_mute: true,
                }),
            )
    });
    act(&mut cx, window, TrayAction::ToggleMute);
    shows(&mut cx, window, &tr::voice::mute());
    tray_shows(&mut cx, window, &shell, "Mute unticked", |tray| {
        tray.items == expected(true, Some(unmuted))
    });
    save(&mut cx, window, &directory, "in-call");
    block_on(owner.call(operations::moderate_voice_participant(
        &lounge,
        &me,
        &serde_json::from_value(json!({ "muted": true })).unwrap(),
    )))
    .expect("muting the app's user");
    shows(&mut cx, window, &tr::voice::server_muted_you());
    tray_shows(&mut cx, window, &shell, "Mute greyed", |tray| {
        tray.items
            .iter()
            .any(|item| matches!(item, TrayItem::Mute { enabled: false, .. }))
    });
    act(&mut cx, window, TrayAction::ToggleMute);
    linger(&mut cx, window, Duration::from_millis(300));
    assert!(
        shell
            .tray()
            .items
            .iter()
            .any(|item| matches!(item, TrayItem::Mute { enabled: false, .. })),
        "a moderator's mute stands"
    );
    click_label(&mut cx, window, &tr::voice::leave_call_button());
    gone(&mut cx, window, &tr::voice::connected());
    tray_shows(&mut cx, window, &shell, "no Mute", |tray| {
        tray.items == expected(true, None)
    });

    // While a message waits for its file, a close that hides asks nothing.
    click_label(&mut cx, window, "uploads");
    settle(&mut cx, window, |window| shows_box(window, "uploads"));
    let large = large_file(&directory, 64 * 1024 * 1024);
    let over = cx
        .update_window(window, |_, window, _| {
            let composer = message_box(window, "uploads").unwrap().bounds();
            point(composer.center().x, composer.origin.y - px(200.))
        })
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Entered {
                position: over,
                paths: ExternalPaths(vec![large.clone()].into()),
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::FileDrop(FileDropEvent::Submit { position: over }),
            cx,
        );
    })
    .unwrap();
    shows(&mut cx, window, &tr::remove_attachment("large.bin"));
    type_into_box(&mut cx, window, "uploads", "Sent while it uploads");
    press(&mut cx, window, "enter");
    // Held for its file, it waits under the conversation.
    shows(&mut cx, window, &tr::pending::label());
    assert!(!close(&mut cx, window), "a close hides the window");
    assert!(!shown(&mut cx, window));
    assert!(
        !has(&mut cx, window, &tr::pending::leave_question()),
        "hiding asks nothing"
    );

    // The tray's Quit shows the window to ask; staying ends the quit, so a close hides again.
    act(&mut cx, window, TrayAction::Quit);
    assert!(
        shown(&mut cx, window),
        "the question is asked in the window"
    );
    shows(&mut cx, window, &tr::pending::leave_question());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "quit-while-sending");
    click_label(&mut cx, window, &tr::pending::leave_stay());
    gone(&mut cx, window, &tr::pending::leave_question());
    assert!(!close(&mut cx, window), "staying ended the quit");
    assert!(!shown(&mut cx, window));

    // The system's quit (macOS's Quit from the Dock, logging out) asks as the tray's does, holding
    // the quit until the reader answers; staying ends it, and the app runs on.
    assert!(
        !cx.simulate_quit_request(),
        "the system's quit waits for the reader"
    );
    assert!(cx.quit_is_held());
    assert!(
        shown(&mut cx, window),
        "the question is asked in the window"
    );
    shows(&mut cx, window, &tr::pending::leave_question());
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "system-quit-while-sending");
    click_label(&mut cx, window, &tr::pending::leave_stay());
    gone(&mut cx, window, &tr::pending::leave_question());
    assert!(!cx.quit_is_held(), "staying ended the system's quit");
    assert_eq!(cx.quit_count(), 0, "staying quit nothing");

    // The system's SIGTERM (the session ending, the machine shutting down) waits for no answer:
    // the app quits at once, though a message still sends, and a close after it closes.
    cx.update(background::terminated);
    assert_eq!(cx.quit_count(), 1, "SIGTERM quit the app");
    linger(&mut cx, window, Duration::from_millis(300));
    assert!(
        !has(&mut cx, window, &tr::pending::leave_question()),
        "SIGTERM asked nothing"
    );
    act(&mut cx, window, TrayAction::Activate);
    assert!(
        !close(&mut cx, window),
        "a close while quitting asks the sending guard"
    );
    assert!(
        shown(&mut cx, window),
        "a close while quitting does not hide"
    );
    shows(&mut cx, window, &tr::pending::leave_question());
    click_label(&mut cx, window, &tr::pending::leave_stay());
    gone(&mut cx, window, &tr::pending::leave_question());
    act(&mut cx, window, TrayAction::Activate);

    // With hiding turned off, a close asks, and leaving closes the window.
    click_label(&mut cx, window, &tr::settings::title());
    shows(&mut cx, window, &hide_on_close);
    reveal_in_settings(&mut cx, window, &hide_on_close);
    click_label(&mut cx, window, &hide_on_close);
    settle(&mut cx, window, |window| {
        window.find_by_label(&hide_on_close).checked() == Some(false)
    });
    assert!(!shell.kept().hide_on_close, "the choice is kept");
    press(&mut cx, window, "escape");
    gone(&mut cx, window, &hide_on_close);
    assert!(!close(&mut cx, window), "a close waits for the answer");
    assert!(
        shown(&mut cx, window),
        "a close that does not hide leaves it shown to ask"
    );
    shows(&mut cx, window, &tr::pending::leave_question());
    save(&mut cx, window, &directory, "close-while-sending");
    click_label(&mut cx, window, &tr::pending::leave_quit());
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.update_window(window, |_, _, _| ()).is_ok() {
        assert!(Instant::now() < deadline, "leaving closed the window");
        cx.run_until_parked();
    }
    std::fs::remove_file(&large).expect("removing the large file");
    println!("background: every check passed");
}
