//! Drives what another deployment's community on the rail says of a message that arrives in its
//! open channel: `cargo run -p aspen_gpui --example unread_abroad -- <home origin> <other origin>
//! <directory>`.
//!
//! The account signs in at its home, adds the other server from the rail's add dialog with an
//! invite to a community there, and joins it, its channel open. A message posted there while the
//! window is not looked at (a headless window is not active until activated) leaves the
//! community unread on the rail and the account's position there where it was, as the TypeScript
//! client leaves a page without focus. Looked at, the window marks it read: the row loses its
//! unread mark and the other deployment holds the new position. A message posted there while the
//! window is looked at is read as it arrives. Both deployments must allow registration without an
//! invite, let their users sign in at each other
//! (`aspen-ul settings set --users-emigration open --users-immigration open`), and be reached over
//! HTTPS: run the driver with `SSL_CERT_FILE` naming a bundle that trusts their certificates.
//! What it registers and makes is named `fixes5-…`.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::CreateMessageAnswer;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::{ChannelId, MessageId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{WINDOW, click_label, linger, save, shows_box, sign_in_at, type_into};
use support::request;

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and says what it waited for.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .unwrap();
        if ready {
            return;
        }
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the screen never showed {what}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs the app, real time passing, until what `read` reads holds, as `holds` judges it.
fn until_held<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut read: impl FnMut() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(200));
        let value = read();
        if holds(&value) {
            return value;
        }
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the deployment never held {what}");
        }
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// The rail's row of the community named `name`, by its whole label: `name` alone, or marked
/// unread.
fn rail_row(window: &Window, name: &str) -> Option<String> {
    let unread = tr::unread_label(name);
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .filter_map(|row| row.label().map(str::to_owned))
        .find(|label| label == name || *label == unread)
}

/// Registers an account named `fixes5-…` at `origin` and answers its name.
fn register(io: &Io, origin: &str) -> String {
    let name = format!("fixes5-{}", fastrand::u32(..));
    block_on(support::client(io, origin).call(operations::create_user(
        &Default::default(),
        &request(json!({ "name": name, "password": support::PASSWORD })),
    )))
    .expect("registering");
    name
}

/// The host and port of `origin`, as deployments name each other.
fn domain_of(origin: &str) -> String {
    let url = url::Url::parse(origin).expect("an origin");
    match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap()),
        None => url.host_str().unwrap().to_owned(),
    }
}

/// Posts `content` as `host` in `channel`, answering the message's id.
fn post(host: &Client, channel: ChannelId, content: &str) -> MessageId {
    match block_on(host.call(operations::create_message(
        &channel,
        &request(json!({ "content": content })),
    )))
    .expect("posting")
    {
        CreateMessageAnswer::Status201(message) => message.id,
        CreateMessageAnswer::Status202(_) => panic!("the message was held"),
    }
}

/// Where the account's position in `channel` stands on the deployment `abroad` is a session of.
fn read_up_to(abroad: &Client, channel: ChannelId) -> MessageId {
    block_on(abroad.call(operations::get_read_state(&channel)))
        .expect("reading the position there")
        .last_read
}

fn main() {
    let mut args = std::env::args().skip(1);
    let home_origin = args.next().expect("the home deployment's origin");
    let other_origin = args.next().expect("the other deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let other_domain = domain_of(&other_origin);

    let me = register(&io, &home_origin);
    let home = support::signed_in(&io, &home_origin, &me);
    // A community at home, whose channel open says the home is synced, and so whether it takes
    // part in federation, which the add dialog's other server option waits on.
    block_on(home.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": format!("fixes5-home {}", fastrand::u16(..)),
        })),
    )))
    .expect("making the home's community");
    let host_name = register(&io, &other_origin);
    let host = support::signed_in(&io, &other_origin, &host_name);
    let abroad_name = format!("fixes5-unread {}", fastrand::u16(..));
    let abroad = block_on(host.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": abroad_name,
        })),
    )))
    .expect("making the community")
    .record;
    let invite = block_on(host.call(operations::create_invite(&abroad.id, &request(json!({})))))
        .expect("inviting")
        .code;
    let channel = support::default_channel(&abroad);

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &home_origin, &me, WINDOW);
    settle(&mut cx, window, "the home's channel open", |window| {
        shows_box(window, "general")
    });
    click_label(&mut cx, window, &tr::add_community());
    settle(&mut cx, window, "the other server's option", |window| {
        shows(window, &tr::deployments::use_other())
    });
    click_label(&mut cx, window, &tr::deployments::use_other());
    settle(&mut cx, window, "the other server's form", |window| {
        shows(window, &tr::deployments::domain())
    });
    type_into(&mut cx, window, &tr::deployments::domain(), &other_domain);
    type_into(
        &mut cx,
        window,
        &tr::deployments::community_invite(),
        &invite,
    );
    click_label(&mut cx, window, &tr::deployments::sign_in());
    settle(&mut cx, window, "the invite there", |window| {
        shows(window, &tr::invited_to(&abroad_name))
    });
    click_label(&mut cx, window, &tr::join());
    settle(&mut cx, window, "its channel open", |window| {
        shows_box(window, "general")
    });
    let row = tr::deployments::community_at(&abroad_name, &other_domain);
    settle(&mut cx, window, "its row on the rail", |window| {
        rail_row(window, &row).is_some()
    });
    // The account, signed in there as the app signs in, reads where its position stands.
    let abroad = support::client(&io, &other_origin);
    let issued = block_on(home.issue_assertion(&other_domain, false)).expect("an assertion");
    block_on(abroad.sign_in_with_assertion(issued.assertion, None)).expect("signing in there");
    save(&mut cx, window, &directory, "joined");

    // Not looked at, the window reads nothing: the message leaves the community unread.
    assert!(
        !cx.update_window(window, |_, window, _| window.is_window_active())
            .unwrap(),
        "a headless window is not looked at until activated"
    );
    let away = post(&host, channel, "Posted while the window is not looked at");
    let unread = tr::unread_label(&row);
    settle(&mut cx, window, "the row marked unread", |window| {
        rail_row(window, &row).as_ref() == Some(&unread)
    });
    // Longer than the sync waits to report what was read (`READ_REPORT`).
    linger(&mut cx, window, Duration::from_secs(3));
    assert!(
        cx.update_window(window, |_, window, _| rail_row(window, &row).as_ref()
            == Some(&unread))
            .unwrap(),
        "the row stays unread while the window is not looked at"
    );
    assert!(
        read_up_to(&abroad, channel) < away,
        "nothing is reported read while the window is not looked at"
    );
    save(&mut cx, window, &directory, "unread-while-away");

    // Looked at, the message on screen is read, there as on the rail.
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    until_held(
        &mut cx,
        window,
        "the position at the message seen",
        || read_up_to(&abroad, channel),
        |read| *read == away,
    );
    settle(&mut cx, window, "the row read", |window| {
        rail_row(window, &row).as_ref() == Some(&row)
    });
    save(&mut cx, window, &directory, "read-when-looked-at");

    // A message arriving while the window is looked at is read as it arrives.
    let seen = post(&host, channel, "Posted while the window is looked at");
    until_held(
        &mut cx,
        window,
        "the position at the message that arrived",
        || read_up_to(&abroad, channel),
        |read| *read == seen,
    );
    settle(&mut cx, window, "the row read", |window| {
        rail_row(window, &row).as_ref() == Some(&row)
    });
    save(&mut cx, window, &directory, "read-as-it-arrives");
    println!("unread abroad: every step held");
}
