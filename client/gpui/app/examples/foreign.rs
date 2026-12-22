//! Drives a link to a deployment the account is not yet signed in to, headlessly, against two
//! running deployments that federate, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example foreign -- <home origin> <other origin> <directory>`.
//!
//! An invite of the other deployment handed to the app (`aspen://app/invite/{code}?at=…`) opens
//! on a screen naming that deployment, which offers to sign in there, as `ForeignScope` does;
//! signing in there with the account from home goes on to the invite, shown on that deployment,
//! and joining it shows its community there. A route under `/at/{domain}` of a deployment the
//! account is signed in to by then opens at once.
//!
//! Both deployments must allow registration without an invite, let their users sign in at each
//! other (`aspen-ul settings set --users-emigration open --users-immigration open`), and be
//! reached over HTTPS: run the driver with `SSL_CERT_FILE` naming a bundle that trusts their
//! certificates.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{linger, open_app_link, save, sign_in};
use support::request;

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times out
/// saves the screen as `failed.png` and names every labelled element, to show where it stopped.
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
            let labels = cx
                .update_window(window, |_, window, _| {
                    window
                        .elements()
                        .iter()
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            panic!("{what} never showed; the screen's labels are {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn shows(window: &Window, label: &str) -> bool {
    !window.find_all_by_label(label).is_empty()
}

/// Whether an element of `role` is labelled `label`.
fn shows_role(window: &Window, role: Role, label: &str) -> bool {
    window
        .find_all_by_role(role)
        .iter()
        .any(|element| element.label() == Some(label))
}

/// A deployment's domain as its origin names it, with `:port` when it has one.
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
    let host = support::register(&io, &other_origin);
    let host_far = support::signed_in(&io, &other_origin, &host);
    let far_name = format!("Far away {}", fastrand::u16(..));
    let far = block_on(host_far.call(operations::create_community(
        &Default::default(),
        &request(json!({
            "name": far_name,
        })),
    )))
    .expect("making the other deployment's community")
    .record;
    let code = block_on(host_far.call(operations::create_invite(&far.id, &request(json!({})))))
        .expect("inviting")
        .code;

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &home_origin, &me);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let far_row = tr::deployments::community_at(&far_name, &other_domain);
    assert!(
        !cx.update_window(window, |_, window, _| shows(window, &far_row))
            .unwrap(),
        "the account is not in the other deployment's community yet"
    );

    // The other deployment's invite waits on a screen of its own until signed in there.
    open_app_link(
        &mut cx,
        window,
        &format!("aspen://app/invite/{code}?at={other_domain}"),
    );
    settle(&mut cx, window, "the other deployment's screen", |window| {
        shows_role(window, Role::Heading, &other_domain)
            && shows(window, &tr::deployments::not_signed_in(&other_domain))
            && shows_role(window, Role::Button, &tr::deployments::sign_in())
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "foreign-not-signed-in");
    assert_eq!(
        cx.opened_url(),
        None,
        "the invite opens in the app, not on the other deployment's web client"
    );

    // Signing in there goes on to the invite, shown on that deployment.
    support::drive::click_label(&mut cx, window, &tr::deployments::sign_in());
    settle(
        &mut cx,
        window,
        "the invite of the other deployment",
        |window| shows(window, &tr::invited_to(&far_name)),
    );
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "foreign-invite");
    let joined = tr::join();
    support::drive::click_label(&mut cx, window, &joined);
    settle(&mut cx, window, "the community joined there", |window| {
        shows(window, &far_row) && !shows(window, &tr::invited_to(&far_name))
    });
    linger(&mut cx, window, Duration::from_millis(500));
    save(&mut cx, window, &directory, "foreign-joined");
    let me_far = block_on(host_far.call(operations::list_community_members(
        &far.id,
        &Default::default(),
    )))
    .expect("listing the members")
    .data;
    assert_eq!(
        me_far.len(),
        2,
        "the account joined the other deployment's community"
    );
    println!("an invite of a deployment not signed in to signed in there and joined");
}
