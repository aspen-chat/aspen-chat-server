//! Drives sharing a screen through the desktop portal, headlessly against a running deployment and
//! its voice server, saving a PNG of each state:
//! `cargo run -p aspen_gpui --example share_portal -- <origin> <directory>`. The app joins a voice
//! channel's call and shares from the channel's header, as at a desk, on a D-Bus session bus of
//! the driver's own that starts no service and with no display named, so nothing reaches the
//! desktop it runs on. With no portal there, the app must say the device cannot share its screen,
//! under the header and under the call bar, until dismissed. Then a portal of the driver's own
//! (`webrtc/tests/support/fake_portal.rs`) opens a picker. While it is open both share controls
//! must say the user is choosing what to share, busy and taking no press, and nothing may read as
//! shared, to assistive technology either. One the user closes ends the share unsaid, and a share
//! the portal fails, or crashes during, must be said to have failed in both places, with sharing
//! offered again after each; leaving the call closes the share's session with the portal, and what
//! its picker answers afterwards shares nothing in the next call. A screen picked (a PipeWire of
//! the driver's own gives its picture, `webrtc/tests/support/test_screen.rs`) is shared, and
//! stopped. The deployment must allow registration without an invite. A development build only,
//! since the address is plain HTTP at this machine, and one with WebRTC.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(target_os = "linux")]
#[allow(
    dead_code,
    reason = "the WebRTC test waits on the picker outside an app, which this driver never does"
)]
#[path = "../../webrtc/tests/support/fake_portal.rs"]
mod fake_portal;
#[cfg(target_os = "linux")]
#[path = "../../webrtc/tests/support/private_bus.rs"]
mod private_bus;
#[cfg(target_os = "linux")]
#[path = "../../webrtc/tests/support/private_pipewire.rs"]
mod private_pipewire;
#[cfg(target_os = "linux")]
#[path = "../../webrtc/tests/support/test_screen.rs"]
mod test_screen;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the share_portal example shares through the desktop portal, which is Linux's");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

/// The drive itself: the portal, and the bus and PipeWire it is reached over, are Linux's alone.
#[cfg(target_os = "linux")]
mod linux {
    use super::fake_portal::{Answer, FakePortal};
    use super::support::drive::{
        accessibility, click_label, click_within, linger, lists, open_channel, save, settle,
        settle_on, shows_within, sign_in, write_accessibility,
    };
    use super::test_screen::TestScreen;
    use super::{private_bus, support};
    use aspen_client_core::i18n::tr;
    use aspen_client_io::Io;
    use aspen_wire::ChannelId;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::{AnyWindowHandle, HeadlessAppContext};
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::Duration;

    pub fn main() {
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
        let lounge = support::voice_community(&io, &origin, &first, &second);

        // No `CallScreen`: the app shares through the portal, as at a desk.
        let mut cx = support::drive::app();
        let window = sign_in(&mut cx, &io, &origin, &first);
        settle(&mut cx, window, |window| lists(window, lounge));
        write_accessibility(&mut cx, window);
        join(&mut cx, window, lounge);

        share(&mut cx, window);
        says_why(&mut cx, window, &tr::voice::share_unsupported());
        save(&mut cx, window, &screens, "01-share-unsupported");
        dismiss(&mut cx, window);
        save(&mut cx, window, &screens, "02-dismissed");

        let portal = FakePortal::start(&bus.address);
        share(&mut cx, window);
        choosing(&mut cx, window, &portal);
        save(&mut cx, window, &screens, "03-picking");
        portal.answer(Answer::Cancelled);
        offered(&mut cx, window);
        portal.wait_for_no_session();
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
        choosing(&mut cx, window, &portal);
        portal.answer(Answer::Failed);
        says_why(&mut cx, window, &tr::voice::share_failed());
        dismiss(&mut cx, window);

        share(&mut cx, window);
        choosing(&mut cx, window, &portal);
        leave(&mut cx, window);
        portal.wait_for_no_session();
        join(&mut cx, window, lounge);
        offered(&mut cx, window);
        portal.answer(Answer::Failed);
        linger(&mut cx, window, Duration::from_millis(500));
        offered(&mut cx, window);

        let screen = TestScreen::start(&screens.join("pipewire"));
        share(&mut cx, window);
        choosing(&mut cx, window, &portal);
        portal.pick(&screen.socket(), screen.node);
        screen.show();
        for place in CONTROLS {
            shows_within(&mut cx, window, place, &tr::voice::stop_sharing());
        }
        for shared in [tr::voice::your_screen(), tr::voice::sharing_mark()] {
            settle_on(&mut cx, window, &shared, |window| {
                !window.find_all_by_label(&shared).is_empty()
            });
        }
        save(&mut cx, window, &screens, "04-shared");
        click_within(&mut cx, window, "call-bar", &tr::voice::stop_sharing());
        offered(&mut cx, window);
        portal.wait_for_no_session();
        drop(screen);

        share(&mut cx, window);
        choosing(&mut cx, window, &portal);
        portal.crash();
        says_why(&mut cx, window, &tr::voice::share_failed());
        save(&mut cx, window, &screens, "05-portal-crashed");

        leave(&mut cx, window);
        println!("share portal driver passed");
    }

    /// Where a share that failed is said: under the channel's header, and under the call bar.
    const PROBLEMS: [&str; 2] = ["voice-share-problem", "call-share-problem"];

    /// Where the share control is: the channel's header, and the call bar.
    const CONTROLS: [&str; 2] = ["voice-share", "call-bar"];

    fn join(cx: &mut HeadlessAppContext, window: AnyWindowHandle, lounge: ChannelId) {
        open_channel(cx, window, lounge);
        settle(cx, window, |window| {
            window.try_find_by_label(&tr::voice::connected()).is_some()
        });
    }

    fn leave(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        click_label(cx, window, &tr::voice::leave());
        settle(cx, window, |window| {
            window
                .try_find_by_label(&tr::voice::call_bar_label())
                .is_none()
        });
    }

    fn share(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        click_within(cx, window, "voice-share", &tr::voice::share_screen());
    }

    /// Both controls offer to share, and take a press.
    fn offered(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        let label = tr::voice::share_screen();
        for place in CONTROLS {
            shows_within(cx, window, place, &label);
        }
        for control in controls(cx, window, &label) {
            assert_eq!(control["disabled"], json!(null), "{control}");
            assert_eq!(control["busy"], json!(null), "{control}");
        }
    }

    /// `portal`'s picker is open, and until it is answered both controls say the user is choosing,
    /// busy and taking no press, and nothing says anything is shared.
    fn choosing(cx: &mut HeadlessAppContext, window: AnyWindowHandle, portal: &FakePortal) {
        let label = tr::voice::choosing_share();
        settle_on(cx, window, "the portal's picker", |_| portal.picking());
        for place in CONTROLS {
            shows_within(cx, window, place, &label);
            click_within(cx, window, place, &label);
        }
        linger(cx, window, Duration::from_millis(300));
        assert_eq!(portal.pickers(), 1, "a press while choosing asks again");
        for control in controls(cx, window, &label) {
            assert_eq!(control["disabled"], json!(true), "{control}");
            assert_eq!(control["busy"], json!(true), "{control}");
            assert_eq!(control["toggled"], json!(null), "{control}");
        }
        cx.update_window(window, |_, window, _| {
            for shared in [
                tr::voice::stop_sharing(),
                tr::voice::your_screen(),
                tr::voice::sharing_mark(),
            ] {
                assert!(window.find_all_by_label(&shared).is_empty(), "{shared}");
            }
        })
        .unwrap();
    }

    /// What assistive technology is told of the two controls, both named `label`.
    fn controls(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        label: &str,
    ) -> Vec<serde_json::Value> {
        let tree = cx
            .update_window(window, |_, window, _| accessibility(window))
            .unwrap();
        let nodes = tree["nodes"].as_object().expect("the tree has nodes");
        let found: Vec<_> = nodes
            .values()
            .map(|node| node["aria"].clone())
            .filter(|aria| aria["role"] == json!("Button") && aria["label"] == json!(label))
            .collect();
        assert_eq!(found.len(), CONTROLS.len(), "{label}: {found:?}");
        found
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
}
