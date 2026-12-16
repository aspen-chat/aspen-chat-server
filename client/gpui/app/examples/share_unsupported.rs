//! Drives sharing a screen on a desktop with no portal to share it through, headlessly against a
//! running deployment and its voice server, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example share_unsupported -- <origin> <directory>`. The app joins
//! a voice channel's call and shares from the channel's header through the portal, as at a desk,
//! on a D-Bus session bus of the driver's own that starts no service and with no display named,
//! so no portal answers and nothing reaches the desktop it runs on. The app must say the device
//! cannot share its screen, under the header and under the call bar, until dismissed, with no
//! share started. The deployment must allow registration without an invite. A development build
//! only, since the address is plain HTTP at this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[path = "../../webrtc/tests/support/private_bus.rs"]
mod private_bus;

use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use gpui_kit::test::TestQueryExt;
use std::path::PathBuf;
use support::drive::{click_label, click_within, in_scope, save, settle, shows_within, sign_in};

fn main() {
    // SAFETY: first, before the driver starts any thread.
    let _bus = unsafe { private_bus::Bus::start_as_session() };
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

    let unsupported = tr::voice::share_unsupported();
    click_within(&mut cx, window, "voice-share", &tr::voice::share_screen());
    shows_within(&mut cx, window, "voice-share-problem", &unsupported);
    shows_within(&mut cx, window, "call-share-problem", &unsupported);
    // Nothing was shared: both controls still offer to share.
    shows_within(&mut cx, window, "voice-share", &tr::voice::share_screen());
    shows_within(&mut cx, window, "call-bar", &tr::voice::share_screen());
    save(&mut cx, window, &screens, "01-share-unsupported");

    click_within(
        &mut cx,
        window,
        "voice-share-problem",
        &tr::files::dismiss(),
    );
    settle(&mut cx, window, |window| {
        in_scope(window, "voice-share-problem", &unsupported).is_none()
            && in_scope(window, "call-share-problem", &unsupported).is_none()
    });
    save(&mut cx, window, &screens, "02-dismissed");

    click_label(&mut cx, window, &tr::voice::leave());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::voice::call_bar_label())
            .is_none()
    });
    println!("share unsupported driver passed");
}
