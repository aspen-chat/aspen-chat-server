//! Drives the platform's back gesture headlessly against a running deployment, sent to the window
//! as Android sends it: on a phone's one pane it goes back through the places the reader came by,
//! those the browser's Back returns to in the web build (`web/drive`'s `going_back`), and is left
//! to the platform where they end; with several accounts it brings back the one that was in front.
//! Checks the address the web build's page would show at each, and saves a PNG of some:
//! `cargo run -p aspen_gpui --example back -- http://127.0.0.1:19460 <directory>`.
//! Registers accounts who share a community, so the deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::accounts::AccountRegistry;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::MemoryStorage;
use aspen_client_io::Io;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    WINDOW, answer_yes, click, click_label, linger, open_at, open_channel, press, reveal, save,
    settle_on, shown_path, sign_in_at, sign_in_over, type_into,
};

const PHONE: Size<Pixels> = size(px(390.), px(844.));

/// The back gesture made whole, as Android tells of it; whether the app claimed it, without which
/// Android leaves the app.
fn back(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> bool {
    let claimed = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let mut told = |phase| {
                let event = BackGestureEvent {
                    phase,
                    start_position: Bounds::new(point(px(0.), px(0.)), window.viewport_size())
                        .center(),
                    progress: 0.,
                };
                window
                    .dispatch_event(event.to_platform_input(), cx)
                    .default_prevented
            };
            told(BackGesturePhase::Started) && told(BackGesturePhase::Committed)
        })
        .unwrap();
    linger(cx, window, Duration::from_millis(500));
    claimed
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Clicks the first control drawn labelled `label`, once one is.
fn press_first(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle_on(cx, window, label, |window| shows(window, label));
    cx.update_window(window, |_, window, cx| {
        let found = window.find_all_by_label(label);
        click(window, &found[0], cx);
    })
    .unwrap();
}

/// Waits until what is shown is at another address than `from`, and answers it.
fn moved_from(cx: &mut HeadlessAppContext, window: AnyWindowHandle, from: &str) -> String {
    for _ in 0..200 {
        linger(cx, window, Duration::from_millis(50));
        if let Some(path) = shown_path(cx, window).filter(|path| path != from) {
            // What the app settles on from there is in its place a moment later.
            linger(cx, window, Duration::from_millis(500));
            return shown_path(cx, window).unwrap_or(path);
        }
    }
    panic!("the app stayed at {from}");
}

fn at(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
    shown_path(cx, window).expect("a screen with an address")
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [origin, directory] = arguments.as_slice() else {
        panic!("usage: back <origin> <directory>");
    };
    let directory = Path::new(directory);
    std::fs::create_dir_all(directory).unwrap();
    let io = Io::new().unwrap();
    let (me, other) = (
        support::register(&io, origin),
        support::register(&io, origin),
    );
    let seeded = support::seed_community(&io, origin, &me, &other);

    let mut cx = support::drive::app();
    through_the_places(&mut cx, &io, origin, directory, &me, &seeded);
    from_a_page_signed_out(&mut cx, &io, origin);
    between_accounts(&mut cx, &io, origin, directory, &me, &other, &seeded);
    println!("back: every step went where it should");
}

fn through_the_places(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    directory: &Path,
    me: &str,
    seeded: &support::Seeded,
) {
    let window = sign_in_at(cx, io, origin, me, PHONE);
    settle_on(cx, window, "the channel list", |window| {
        !window
            .find_all(support::drive::channel_row(seeded.channel))
            .is_empty()
    });
    linger(cx, window, Duration::from_millis(500));
    let list = at(cx, window);
    assert_eq!(list, format!("/communities/{}", seeded.community.0));
    assert!(!back(cx, window), "nothing came before the channel list");
    assert_eq!(at(cx, window), list);

    open_channel(cx, window, seeded.channel);
    let channel = moved_from(cx, window, &list);
    // The emoji keyboard over it goes first, alone.
    press_first(cx, window, &tr::emoji::insert());
    let keyboard = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, _| {
            !window.find_all("emoji-keyboard").is_empty()
        })
        .unwrap()
    };
    settle_on(cx, window, "the emoji keyboard", |window| {
        !window.find_all("emoji-keyboard").is_empty()
    });
    assert!(back(cx, window));
    assert!(!keyboard(cx));
    assert_eq!(at(cx, window), channel);
    assert!(back(cx, window));
    assert_eq!(at(cx, window), list);
    save(cx, window, directory, "back-at-the-list");
    assert!(!back(cx, window), "the channel list came first");

    // The app's own way back is a move of the reader's, which this one undoes.
    open_channel(cx, window, seeded.channel);
    assert_eq!(moved_from(cx, window, &list), channel);
    cx.update_window(window, |_, window, cx| {
        let arrow = window.find("pane-back");
        click(window, &arrow, cx);
    })
    .unwrap();
    assert_eq!(moved_from(cx, window, &channel), list);
    assert!(back(cx, window));
    assert_eq!(at(cx, window), channel);
    assert!(back(cx, window));
    assert_eq!(at(cx, window), list);

    // The reader's own pages, and one in place of every screen.
    press_first(cx, window, &tr::activity::open());
    assert_eq!(moved_from(cx, window, &list), "/activity");
    press_first(cx, window, &tr::saved::heading());
    assert_eq!(moved_from(cx, window, "/activity"), "/saved");
    assert!(back(cx, window));
    assert_eq!(at(cx, window), "/activity");
    assert!(back(cx, window));
    assert_eq!(at(cx, window), list);
    open_attributions(cx, window);
    save(cx, window, directory, "attributions");
    assert!(back(cx, window));
    settle_on(cx, window, "the channel list again", |window| {
        !shows(window, &tr::back_home())
    });
    assert_eq!(at(cx, window), list);
    assert!(!back(cx, window));
}

/// From Settings' About, where they are listed.
fn open_attributions(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    press_first(cx, window, &tr::settings::title());
    let about = tr::about::heading();
    settle_on(cx, window, "Settings", |window| shows(window, &about));
    reveal(cx, window, &about);
    click_label(cx, window, &about);
    let link = tr::about::attributions();
    settle_on(cx, window, "About", |window| shows(window, &link));
    reveal(cx, window, &link);
    click_label(cx, window, &link);
    settle_on(cx, window, "the attributions", |window| {
        shows(window, &tr::back_home())
    });
}

/// A document opened over the sign-in screen leads back to it, and it to nowhere.
fn from_a_page_signed_out(cx: &mut HeadlessAppContext, io: &Io, origin: &str) {
    let window = open_at(cx, io, support::drive::fresh_profile(), PHONE);
    answer_yes(cx, window);
    let server = tr::deployment_url_label();
    settle_on(cx, window, "the server's address", |window| {
        shows(window, &server)
    });
    type_into(cx, window, &server, origin);
    click_label(cx, window, &tr::r#continue());
    let asks = tr::username_label();
    settle_on(cx, window, "the sign-in screen", |window| {
        shows(window, &asks)
    });
    assert!(!back(cx, window));
    let link = tr::documents::privacy_policy();
    reveal(cx, window, &link);
    click_label(cx, window, &link);
    settle_on(cx, window, "the document", |window| !shows(window, &asks));
    assert!(back(cx, window));
    settle_on(cx, window, "the sign-in screen again", |window| {
        shows(window, &asks)
    });
    assert!(!back(cx, window));
}

/// Another account added and brought to the front leads back to the first, in its own channel.
fn between_accounts(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    directory: &Path,
    me: &str,
    other: &str,
    seeded: &support::Seeded,
) {
    let storage = Rc::new(MemoryStorage::default());
    AccountRegistry::new(storage.clone()).enable("");
    let window = sign_in_over(cx, io, origin, me, storage, WINDOW);
    open_channel(cx, window, seeded.channel);
    linger(cx, window, Duration::from_millis(500));
    let mine = at(cx, window);

    press_first(cx, window, &tr::settings::title());
    let add = tr::accounts::add();
    settle_on(cx, window, "Settings", |window| shows(window, &add));
    reveal(cx, window, &add);
    click_label(cx, window, &add);
    settle_on(cx, window, "the sign-in form", |window| {
        shows(window, &tr::username_label()) || shows(window, &tr::deployment_url_label())
    });
    let asks_server = cx
        .update_window(window, |_, window, _| {
            shows(window, &tr::deployment_url_label())
        })
        .unwrap();
    if asks_server {
        type_into(cx, window, &tr::deployment_url_label(), origin);
        click_label(cx, window, &tr::r#continue());
        settle_on(cx, window, "the sign-in form", |window| {
            shows(window, &tr::username_label())
        });
    }
    type_into(cx, window, &tr::username_label(), other);
    type_into(cx, window, &tr::password_label(), support::PASSWORD);
    press(cx, window, "enter");
    let acting = |name: &str| tr::accounts::acting_as(name);
    settle_on(cx, window, "the added account in front", |window| {
        shows(window, &acting(other))
    });
    linger(cx, window, Duration::from_secs(1));
    save(cx, window, directory, "another-account");
    assert!(back(cx, window));
    settle_on(cx, window, "the first account in front again", |window| {
        shows(window, &acting(me))
    });
    assert_eq!(at(cx, window), mine);
    save(cx, window, directory, "the-first-account");
}
