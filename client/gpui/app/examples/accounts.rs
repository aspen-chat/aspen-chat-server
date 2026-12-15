//! Drives other deployments headlessly against two running deployments that federate, checking
//! what each holds after each step and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example accounts -- <home origin> <other origin> <directory>`.
//!
//! The account signs in at its home, adds the other server from the rail's add dialog with an
//! invite to a community there, joins it, and finds it on the rail beside the home's, marked
//! as another deployment's; it posts there, goes home and back, and leaves the server from
//! Settings. Both deployments must allow registration without an invite, let their users sign
//! in at each other (`aspen-ul settings set --users-emigration open --users-immigration open`),
//! and be reached over HTTPS: run the driver with `SSL_CERT_FILE` naming a bundle that trusts
//! their certificates.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use aspen_wire::message_enum::Community;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{click_label, linger, reveal, save, sign_in, type_into};

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

fn request<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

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

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Whether the rail's row named `name` (followed by its marks, if any) is the one shown.
fn chosen(window: &Window, name: &str) -> bool {
    let marked = format!("{name}, ");
    window
        .find_all_by_role(Role::ListBoxOption)
        .into_iter()
        .any(|row| {
            row.label()
                .is_some_and(|label| label == name || label.starts_with(&marked))
                && row.selected() == Some(true)
        })
}

/// Waits until something labelled `label` is drawn.
fn wait_for(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| shows(window, label));
}

/// Waits until a control labelled `label` is drawn, then clicks it.
fn press_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    wait_for(cx, window, label);
    click_label(cx, window, label);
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
            panic!("the deployments never held {what}");
        }
    }
}

/// The domains the account's home lists as the other deployments it signs in to.
fn foreign_domains(home: &Client) -> Vec<String> {
    block_on(home.call(operations::list_foreign_deployments()))
        .expect("listing the other deployments")
        .data
        .into_iter()
        .map(|deployment| deployment.domain)
        .collect()
}

/// A community made by `owner`, with an invite to it.
fn community_with_invite(owner: &Client, name: &str) -> (Community, String) {
    let community = block_on(owner.call(operations::create_community(&request(json!({
        "name": name,
    })))))
    .expect("making the community");
    let invite = block_on(owner.call(operations::create_invite(
        &community.id,
        &request(json!({})),
    )))
    .expect("inviting")
    .code;
    (community, invite)
}

/// The host and port of `origin`, as deployments name each other.
fn domain_of(origin: &str) -> String {
    let url = url::Url::parse(origin).expect("an origin");
    match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap()),
        None => url.host_str().unwrap().to_owned(),
    }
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

    let me = support::register(&io, &home_origin);
    let home = support::signed_in(&io, &home_origin, &me);
    let home_name = format!("Home base {}", fastrand::u16(..));
    let (_, _) = community_with_invite(&home, &home_name);
    let host = support::register(&io, &other_origin);
    let host = support::signed_in(&io, &other_origin, &host);
    let abroad_name = format!("Over there {}", fastrand::u16(..));
    let (abroad, invite) = community_with_invite(&host, &abroad_name);
    let abroad_channel = support::default_channel(&abroad);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &home_origin, &me);
    wait_for(&mut cx, window, &tr::message_placeholder("general"));
    save(&mut cx, window, &directory, "home");

    // The add dialog's last option signs in at another server, at the invite given there.
    press_label(&mut cx, window, &tr::add_community());
    press_label(&mut cx, window, &tr::deployments::use_other());
    wait_for(&mut cx, window, &tr::deployments::domain());
    type_into(&mut cx, window, &tr::deployments::domain(), &other_domain);
    type_into(
        &mut cx,
        window,
        &tr::deployments::community_invite(),
        &invite,
    );
    save(&mut cx, window, &directory, "add-server");
    click_label(&mut cx, window, &tr::deployments::sign_in());
    wait_for(&mut cx, window, &tr::invited_to(&abroad_name));
    save(&mut cx, window, &directory, "invite-abroad");
    let listed = until_held(
        &mut cx,
        window,
        "the other server among the home's",
        || foreign_domains(&home),
        |listed| listed.contains(&other_domain),
    );
    assert_eq!(listed, vec![other_domain.clone()]);

    // Joining opens the community, which stands on the rail named with its deployment.
    click_label(&mut cx, window, &tr::join());
    wait_for(&mut cx, window, &tr::message_placeholder("general"));
    let foreign_row = tr::deployments::community_at(&abroad_name, &other_domain);
    wait_for(&mut cx, window, &foreign_row);
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "joined-abroad");

    // What is posted there is posted on that deployment.
    let text = format!("Hello from home {}", fastrand::u16(..));
    type_into(&mut cx, window, &tr::message_placeholder("general"), &text);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    until_held(
        &mut cx,
        window,
        "the message posted abroad",
        || support::newest_messages(&host, abroad_channel, 5),
        |messages| messages.iter().any(|message| message.content == text),
    );
    save(&mut cx, window, &directory, "posted-abroad");

    // The home's community shows the home again, and the rail goes back.
    assert!(
        cx.update_window(window, |_, window, _| chosen(window, &foreign_row))
            .unwrap()
    );
    click_label(&mut cx, window, &home_name);
    settle(&mut cx, window, "the home's community", |window| {
        chosen(window, &home_name) && shows(window, &tr::message_placeholder("general"))
    });
    save(&mut cx, window, &directory, "back-home");
    click_label(&mut cx, window, &foreign_row);
    settle(&mut cx, window, "the other server's community", |window| {
        chosen(window, &foreign_row) && shows(window, &tr::message_placeholder("general"))
    });
    save(&mut cx, window, &directory, "abroad-again");

    // Settings lists the server, and leaving it, pressed twice, signs out there and off the
    // home's list; its community leaves the rail.
    press_label(&mut cx, window, &tr::settings::title());
    let leave = tr::deployments::leave_label(&other_domain);
    wait_for(&mut cx, window, &leave);
    reveal(&mut cx, window, &leave);
    save(&mut cx, window, &directory, "other-servers");
    click_label(&mut cx, window, &leave);
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "leave-confirm");
    click_label(&mut cx, window, &leave);
    until_held(
        &mut cx,
        window,
        "the home forgetting the other server",
        || foreign_domains(&home),
        Vec::is_empty,
    );
    settle(
        &mut cx,
        window,
        "the rail without the other server",
        |window| !shows(window, &foreign_row),
    );
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "left");
    println!("other deployments: every step held");
}
