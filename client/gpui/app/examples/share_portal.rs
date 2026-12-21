//! Drives sharing a screen through the desktop portal, headlessly against a running deployment and
//! its voice server, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example share_portal -- <origin> <directory>`. The app joins a voice
//! channel's call and shares from the channel's header, as at a desk, on a D-Bus session bus of
//! the driver's own that starts no service and with no display named, so nothing reaches the
//! desktop it runs on. With no portal there, the app must say the device cannot share its screen,
//! under the header and under the call bar, until dismissed. Then a portal of the driver's own
//! (`webrtc/tests/support/fake_portal.rs`) opens a picker: one the user closes ends the share
//! unsaid, and a share the portal fails, or crashes during, must be said to have failed in both
//! places, with sharing offered again after each. The deployment must allow registration without an
//! invite. A development build only, since the address is plain HTTP at this machine, and one with
//! WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[allow(
    dead_code,
    reason = "the WebRTC test waits on the picker outside an app, which this driver never does"
)]
#[path = "../../webrtc/tests/support/fake_portal.rs"]
mod fake_portal;
#[path = "../../webrtc/tests/support/private_bus.rs"]
mod private_bus;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use fake_portal::{Answer, FakePortal};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
use std::path::PathBuf;
use support::drive::{click_label, click_within, save, settle, shows_within, sign_in};

fn main() {
    // SAFETY: first, before the driver starts any thread.
    let bus = unsafe { private_bus::Bus::start_as_session() };
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let screens = PathBuf::from(args.next().expect("a directory for the screens"));
    std::fs::create_dir_all(&screens).unwrap();
    let io = Io::new().unwrap();
    let (first, second) = (
        support::register(&io, &origin),
        support::register(&io, &origin),
    );
    support::voice_community(&io, &origin, &first, &second);

    // No `CallScreen`: the app shares through the portal, as at a desk.
    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &first);
    settle(&mut cx, window, |window| {
        window.try_find_by_label("Lounge").is_some()
    });
    click_label(&mut cx, window, "Lounge");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::voice::connected()).is_some()
    });

    share(&mut cx, window);
    says_why(&mut cx, window, &tr::voice::share_unsupported());
    save(&mut cx, window, &screens, "01-share-unsupported");
    dismiss(&mut cx, window);
    save(&mut cx, window, &screens, "02-dismissed");

    let portal = FakePortal::start(&bus.address);
    share(&mut cx, window);
    settle(&mut cx, window, |_| portal.picking());
    save(&mut cx, window, &screens, "03-picking");
    portal.answer(Answer::Cancelled);
    offered(&mut cx, window);
    cx.update_window(window, |_, window, _| {
        for place in PROBLEMS {
            assert!(
                window.try_find(place).is_none(),
                "a closed picker is unsaid"
            );
        }
    })
    .unwrap();

    share(&mut cx, window);
    settle(&mut cx, window, |_| portal.picking());
    portal.answer(Answer::Failed);
    says_why(&mut cx, window, &tr::voice::share_failed());
    dismiss(&mut cx, window);

    share(&mut cx, window);
    settle(&mut cx, window, |_| portal.picking());
    portal.crash();
    says_why(&mut cx, window, &tr::voice::share_failed());
    save(&mut cx, window, &screens, "04-portal-crashed");

    click_label(&mut cx, window, &tr::voice::leave());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::voice::call_bar_label())
            .is_none()
    });
    println!("share portal driver passed");
}

/// Where a share that failed is said: under the channel's header, and under the call bar.
const PROBLEMS: [&str; 2] = ["voice-share-problem", "call-share-problem"];

fn share(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    click_within(cx, window, "voice-share", &tr::voice::share_screen());
}

/// Both controls offer to share.
fn offered(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    for place in ["voice-share", "call-bar"] {
        shows_within(cx, window, place, &tr::voice::share_screen());
    }
}

/// `why` nothing is shared is said in both places, and sharing offered again.
fn says_why(cx: &mut HeadlessAppContext, window: AnyWindowHandle, why: &str) {
    for place in PROBLEMS {
        shows_within(cx, window, place, why);
    }
    settle(cx, window, |window| {
        PROBLEMS
            .iter()
            .all(|&place| window.try_find(place).is_some())
    });
    offered(cx, window);
}

/// Dismissing it in one place dismisses it in both.
fn dismiss(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    click_within(cx, window, PROBLEMS[0], &tr::files::dismiss());
    settle(cx, window, |window| {
        PROBLEMS
            .iter()
            .all(|&place| window.try_find(place).is_none())
    });
}
