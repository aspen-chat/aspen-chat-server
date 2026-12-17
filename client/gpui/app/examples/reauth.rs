//! Drives verifying again before a security change headlessly against a running deployment, as
//! a sign-in whose last verification has gone stale meets it (`security::reauth::with_reauth`):
//! `cargo run -p aspen_gpui --example reauth -- http://127.0.0.1:20420 <directory>`.
//!
//! - Signing out everywhere else asks to confirm it's them; closing the dialog declines, which
//!   says no failure and leaves the other sign-in as it was.
//! - Asked again and given the password, the change is made: the other sign-in is ended, and
//!   nothing failed.
//!
//! The sign-in waits out the deployment's `[auth] reverify_seconds` before it asks: ten minutes
//! unless `ASPEN_REVERIFY_SECONDS` names the deployment's own. The deployment must allow
//! registration without an invite. Saves a screen of each state.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use support::PASSWORD;
use support::drive::{
    click, click_label, find_with_role, linger, press, reveal, save, settle_on, sign_in, type_into,
};

/// The deployment's `[auth] reverify_seconds` when `ASPEN_REVERIFY_SECONDS` does not say.
const REVERIFY_SECONDS: u64 = 600;

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let reverify = std::env::var("ASPEN_REVERIFY_SECONDS")
        .map(|seconds| seconds.parse().expect("ASPEN_REVERIFY_SECONDS is a number"))
        .unwrap_or(REVERIFY_SECONDS);
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let elsewhere = support::signed_in(&io, &origin, &name);

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &name);
    let signed_in = Instant::now();
    settle_on(&mut cx, window, "the home", |window| {
        window.try_find_by_label(&tr::settings::title()).is_some()
    });
    tap(&mut cx, window, &tr::settings::title());
    settle_on(&mut cx, window, "Settings", |window| {
        window.try_find_by_label(&tr::security::open()).is_some()
    });
    tap(&mut cx, window, &tr::security::open());
    let sign_out = tr::security::sign_out_everywhere();
    settle_on(&mut cx, window, "Sign-in and security", |window| {
        window.try_find_by_label(&sign_out).is_some()
    });
    save(&mut cx, window, &directory, "security");
    let stale = Duration::from_secs(reverify + 2);
    println!("waiting {stale:?} for the sign-in's verification to go stale");
    // A wait is a minute at most (`settle_on`), so the app runs a few seconds at a time.
    while signed_in.elapsed() < stale {
        linger(&mut cx, window, Duration::from_secs(5));
    }
    assert!(
        holds(&elsewhere),
        "the other sign-in holds before any change"
    );

    // Declined: the dialog closed, no failure said, the other sign-in kept.
    tap(&mut cx, window, &sign_out);
    let asked = tr::security::reauth_heading();
    settle_on(&mut cx, window, "the question", |window| {
        window.try_find_by_label(&asked).is_some()
    });
    save(&mut cx, window, &directory, "reauth-asked");
    press(&mut cx, window, "escape");
    settle_on(&mut cx, window, "the question closing", |window| {
        window.try_find_by_label(&asked).is_none()
            && find_with_role(window, &sign_out, Role::Button).disabled() != Some(true)
    });
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "reauth-declined");
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("security-sign-ins-error").is_none(),
            "declining says no failure"
        );
    })
    .unwrap();
    assert!(holds(&elsewhere), "declining changes nothing");
    println!("declined: nothing changed and nothing failed");

    // Confirmed with the password: the change is made.
    tap(&mut cx, window, &sign_out);
    settle_on(&mut cx, window, "the question again", |window| {
        window.try_find_by_label(&tr::password_label()).is_some()
    });
    type_into(&mut cx, window, &tr::password_label(), PASSWORD);
    cx.update_window(window, |_, window, cx| {
        let confirm = find_with_role(window, &tr::security::confirm(), Role::Button);
        click(window, &confirm, cx);
    })
    .unwrap();
    settle_on(&mut cx, window, "the question answered", |window| {
        window.try_find_by_label(&asked).is_none()
    });
    let started = Instant::now();
    while holds(&elsewhere) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "confirming ends the other sign-in"
        );
        linger(&mut cx, window, Duration::from_millis(500));
    }
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "reauth-confirmed");
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("security-sign-ins-error").is_none(),
            "confirming says no failure"
        );
    })
    .unwrap();
    println!("confirmed: the other sign-in ended");
    println!("reauth: every check passed");
}

/// Whether the sign-in `client` holds is still good.
fn holds(client: &Client) -> bool {
    block_on(client.security_settings()).is_ok()
}

/// Clicks the control labelled `label`, scrolled into the window first.
fn tap(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    reveal(cx, window, label);
    click_label(cx, window, label);
}
